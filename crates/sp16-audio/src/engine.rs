//! Lock-free `16x16` Real-Time Audio Engine (`AudioEngine`).
//!
//! Coordinates:
//! - Lock-free SPSC `RtRing<RtCommand, 256>` (UI -> RT), `RtRing<RtTelemetry, 64>` (RT -> UI),
//!   and `RtRing<MidiOutEvent, 256>` (RT -> Core 2 MIDI Out: NoteOn/Off, Chords, CC, Clock, SPP)
//! - Phase-locked `sp16_seq::SequencerGrid` (`960 PPQ`) wired via `advance_block_with_patterns`
//!   to real `PatternData` slots (velocity, probability, microtiming, ratchets, pitch,
//!   `StepKind::ParamOnly`, `TrigCondition`, 6 P-locks, motion lanes) + `NoteOffScheduler` (256 slots)
//!   + `ArrangerRtState` + `ScaleEngine` (16 scales + 4-voice chords) + `LiveRecState`
//! - 64-voice [`GlobalVoicePool`] (64-slice `trigger_region`, block NEON `Hermite4`/`Sinc16`,
//!   `WsolaStretcher`, `PvocStretcher`, `ScratchScrubber`, per-rack ChokeGroup `1..=8`, 4-tier steal)
//! - Live per-track 8-shape tempo-synced `Lfo`s + voice AHDSR + Velocity + Touch Strip -> `ModMatrixGrid`
//! - **100% Lock-Free (`0` `Mutex`)** Core 1 lazy-wake [`ForkJoinPool`] (`FORK_THRESHOLD = 4`,
//!   `sys_futex_wait`/`wake`, `100 us` bounded inline fallback) parallelizing **full per-rack rendering
//!   (voices + LFOs + ModMatrix + Track CLAP Instrument + Track Insert FX + Track CLAP FX +
//!   OutputRouter + Rack Bus FX + Rack CLAP FX + Gain/Pan + VU)** across Core 3 & Core 1
//! - 64-slot [`ActiveTrackFxPool`] + Rack/Send/Master FX supporting all 20 Stock/Flagship/Studio FX
//!   + pre-allocated `4,000 ms` `DelayBufferPool` + BPM/beat-phase sync + live [`FxVisualSnapshot`]
//! - Real CLAP 1.2 dynamic plugin hosting ([`ClapHostPool`]) on Track Instruments & Track/Rack/Send/Master FX
//! - 5-stream Triple-SSI `process_block_io` + real Prophet-6 hardware loop & live ping calibration
//! - Real-time [`LiveSampler`] (Line In / Master Resample / threshold+pre-roll / retro / Overdub / live `BpmDetector`)
//! - Zero heap allocations in `process_block*` (enforced under `--features rt-audit`).

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;

use sp16_core::{
    FxSlotId, FxSlotTarget, MemoryBudget, PatternId, RackId, SendBusId, StepIdx, TrackId,
    XyFxParams, XyFxTarget, PATTERN_COUNT, RACK_COUNT, TRACK_COUNT,
};
use sp16_dsp::{
    equal_power_gains, mix_add_gain, peak_abs, scrub_f32, scrub_stereo_block, AhdsrParams,
    Block64Stereo, DelayMode, FxParams, FxVisualSnapshot, Lfo, LfoMode, LfoShape, ModDest,
    ModEvalOutput, ModMatrixGrid, ModSource, ModSourcesInput, PlaybackMode, SamplerQuality,
    ScratchScrubber, SelectorFade, SidechainCycleError, SidechainGraph, SidechainNode, StockFxKind,
    StudioFxKind, SvfMode, TempoDivision, XyFxProcessor, BLOCK_FRAMES, SAMPLE_RATE_HZ,
    SIDECHAIN_NODE_COUNT,
};
use sp16_seq::{
    gate_ticks_to_samples, ArrangerAdvanceEvent, ArrangerRtSection, NoteOffEvent, NoteOffScheduler,
    PatternData, RecPhase, RecordHitInput, ScaleEngine, SeqTrigger, SequencerGrid, StepEvent,
    TrigCondition, DEFAULT_BAR_LENGTH_TICKS, MAX_PENDING_NOTE_OFFS, MOTION_LANE_COUNT, PPQ,
};

use crate::clap::{ClapHostPool, ClapQuarantineLedger, ClapSlotBinding, ClapSlotRuntime};
use crate::commands::{MidiOutEvent, RtCommand, RtTelemetry, VuMeter};
use crate::fork_join::{ForkJoinPool, ForkJoinStats, ForkJoinTask};
use crate::fx_pool::{
    alloc_bus_fx_slots, ActiveTrackFxPool, BusFxSlot, DelayBufferPool, FxPoolError, FxSlotKind,
    TrackFxParallelStore, DELAY_4S_POOL_CAPACITY, MASTER_FX_SLOTS, RACK_FX_SLOTS, SEND_FX_SLOTS,
    TRACK_FX_SLOTS,
};
use crate::governor::{BudgetGovernorState, DspBudgetGovernor};
use crate::live_sampler::{
    LiveSampler, LiveSamplerSource, BPM_ANALYSIS_SAMPLE_RATE_HZ, BPM_BLOCK_DOWNSAMPLED_SAMPLES,
    BPM_DOWNSAMPLE_FACTOR,
};
use crate::prophet6::{Prophet6Arbiter, Prophet6Owner, Prophet6PingReport};
use crate::rack_cell::{RackCell, ScopedReadPtr};
use crate::router::{
    BlockOutput, LocalDirectOutputs, OutputRouter, TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R,
};
use crate::rt_ring::{RetiredObject, RtRing, RETIRED_RING_CAPACITY};
use crate::stream_ring::AudioIoSink;
use crate::voice::{
    pack_voice_tag, render_dying_tail_into, render_voice_slot_into, unpack_voice_tag,
    DyingVoiceTail, GlobalVoicePool, SampleBank, SampleBuffer, SliceRegion, StretchEnginePool,
    StretchMode, VoiceAllocation, VoiceRegionTriggerParams, VoiceSlot, VoiceTriggerParams,
    DYING_TAIL_COUNT, GLOBAL_VOICE_COUNT, MAX_CHOKE_GROUP,
};

/// Muted-Rack Zero-Cost Gate silence threshold (`-90 dBFS` ~= `3.1622777e-5` linear).
pub const MUTED_RACK_SILENCE_THRESHOLD: f32 = 3.162_277_7e-5;

/// Consecutive silent 64-frame blocks required before clearing a muted rack's active bit (`INV-V3-02`).
pub const MUTED_RACK_SILENT_BLOCKS_REQUIRED: u8 = 4;

/// Command ring capacity (UI/Model -> Audio RT).
pub const CMD_RING_CAPACITY: usize = 256;

/// Telemetry ring capacity (Audio RT -> UI/Model).
pub const TELEMETRY_RING_CAPACITY: usize = 64;

/// MIDI output event ring capacity (Audio RT -> Core 2 MIDI Out).
pub const MIDI_OUT_RING_CAPACITY: usize = 256;

/// Lock-free off-RT BPM analysis ring capacity in 16-sample downsampled chunks
/// (`256 * 16 = 4,096` mono samples @ `11,025 Hz` ~= `371 ms` buffering).
pub const BPM_ANALYSIS_RING_CHUNKS: usize = 256;

const MAX_TRIGGERS_PER_BLOCK: usize = 128;
const MAX_DUE_NOTE_OFFS: usize = MAX_PENDING_NOTE_OFFS;
const MAX_SIDECHAIN_SOURCES_PER_NODE: usize = 16;
const MIDI_CLOCK_DIV_TICKS: u64 = (PPQ as u64) / 24; // 960 / 24 = 40 ticks per 24-PPQN MIDI Clock pulse
const SPARSE_PATTERN_TABLE_LEN: usize = RACK_COUNT * TRACK_COUNT * PATTERN_COUNT;
const RT_PATTERN_FREE_POOL_CAPACITY: usize = 256;
static EMPTY_PATTERN_DATA: PatternData = PatternData::new();

#[inline]
const fn pat3_idx(r: usize, t: usize, p: usize) -> usize {
    (r * TRACK_COUNT + t) * PATTERN_COUNT + p
}

/// Errors returned by direct engine configuration calls.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum AudioEngineError {
    FxPool(FxPoolError),
    InvalidFxSlot,
    InvalidSendBus,
    InvalidSampleSlot,
    DspBudgetGuard,
    SidechainCycle(SidechainCycleError),
    ClapPoolExhausted,
}

impl From<FxPoolError> for AudioEngineError {
    fn from(err: FxPoolError) -> Self {
        Self::FxPool(err)
    }
}

impl From<SidechainCycleError> for AudioEngineError {
    fn from(err: SidechainCycleError) -> Self {
        Self::SidechainCycle(err)
    }
}

/// Per-track DSP, slice, stretch, and mix settings for one cell of the `16x16` grid.
#[derive(Copy, Clone, Debug)]
pub struct TrackAudioConfig {
    pub gain: f32,
    pub pan: f32,
    pub send_a: f32,
    pub send_b: f32,
    pub choke_group: u8,
    pub playback_mode: PlaybackMode,
    pub pitch_semitones: f32,
    pub fine_cents: f32,
    pub env_params: AhdsrParams,
    pub filter_mode: SvfMode,
    pub filter_cutoff_hz: f32,
    pub filter_resonance: f32,
    pub sample_slot: Option<u16>,
    pub slice_region: SliceRegion,
    pub sampler_quality: SamplerQuality,
    pub stretch_mode: StretchMode,
    pub time_stretch_ratio: f32,
    pub midi_channel: u8,
    pub midi_base_note: u8,
}

impl TrackAudioConfig {
    pub fn with_default_slot(slot: u16) -> Self {
        Self {
            gain: 1.0,
            pan: 0.0,
            send_a: 0.0,
            send_b: 0.0,
            choke_group: 0,
            playback_mode: PlaybackMode::OneShot,
            pitch_semitones: 0.0,
            fine_cents: 0.0,
            env_params: AhdsrParams::new(0, 0, 0, 1.0, 64),
            filter_mode: SvfMode::LowPass,
            filter_cutoff_hz: 20_000.0,
            filter_resonance: 0.0,
            sample_slot: Some(slot),
            slice_region: SliceRegion::FULL,
            sampler_quality: SamplerQuality::Hermite4,
            stretch_mode: StretchMode::Off,
            time_stretch_ratio: 1.0,
            midi_channel: (slot % 16) as u8,
            midi_base_note: 60,
        }
    }
}

/// Per-rack bus mix settings for one of the 16 concurrent Racks.
#[derive(Copy, Clone, Debug)]
pub struct RackAudioConfig {
    pub gain: f32,
    pub pan: f32,
    pub send_a: f32,
    pub send_b: f32,
}

impl Default for RackAudioConfig {
    fn default() -> Self {
        Self {
            gain: 1.0,
            pan: 0.0,
            send_a: 0.0,
            send_b: 0.0,
        }
    }
}

#[inline]
fn clean_gain(v: f32, max_gain: f32) -> f32 {
    scrub_f32(v).clamp(0.0, max_gain)
}

#[inline]
fn clean_pan(v: f32) -> f32 {
    scrub_f32(v).clamp(-1.0, 1.0)
}

#[inline]
fn stereo_pan_gains(gain: f32, pan: f32) -> (f32, f32) {
    let t = (clean_pan(pan) + 1.0) * 0.5;
    let (pl, pr) = equal_power_gains(t);
    let norm = core::f32::consts::SQRT_2;
    let gl = (pl * norm).min(core::f32::consts::SQRT_2);
    let gr = (pr * norm).min(core::f32::consts::SQRT_2);
    (scrub_f32(gain * gl), scrub_f32(gain * gr))
}

/// Per-track deterministic motion-lane interpolation state (fixed-size, zero heap allocations).
#[derive(Copy, Clone, Debug)]
struct MotionLaneState {
    current: [f32; MOTION_LANE_COUNT],
    from: [f32; MOTION_LANE_COUNT],
    target: [f32; MOTION_LANE_COUNT],
    remaining: [u32; MOTION_LANE_COUNT],
    total: [u32; MOTION_LANE_COUNT],
    active_mask: u8,
}

impl MotionLaneState {
    const fn new() -> Self {
        Self {
            current: [0.0; MOTION_LANE_COUNT],
            from: [0.0; MOTION_LANE_COUNT],
            target: [0.0; MOTION_LANE_COUNT],
            remaining: [0; MOTION_LANE_COUNT],
            total: [0; MOTION_LANE_COUNT],
            active_mask: 0,
        }
    }
}

#[inline]
fn apply_motion_lane_norm(cfg: &mut TrackAudioConfig, lane: usize, norm: f32) {
    let v = scrub_f32(norm).clamp(0.0, 1.0);
    match lane {
        0 => cfg.filter_cutoff_hz = (20.0 * 1000.0_f32.powf(v)).clamp(20.0, 20_000.0),
        1 => cfg.filter_resonance = (v * 0.98).clamp(0.0, 0.98),
        2 => cfg.gain = clean_gain(v * 2.0, 2.0),
        3 => cfg.pan = clean_pan(v * 2.0 - 1.0),
        4 => cfg.send_a = clean_gain(v, 1.0),
        5 => cfg.send_b = clean_gain(v, 1.0),
        _ => {}
    }
}

#[inline]
fn current_motion_lane_norm(cfg: &TrackAudioConfig, lane: usize) -> f32 {
    match lane {
        0 => {
            let hz = scrub_f32(cfg.filter_cutoff_hz).clamp(20.0, 20_000.0);
            ((hz / 20.0).ln() / 1000.0_f32.ln()).clamp(0.0, 1.0)
        }
        1 => (scrub_f32(cfg.filter_resonance).clamp(0.0, 0.98)) / 0.98,
        2 => scrub_f32(cfg.gain).clamp(0.0, 2.0) * 0.5,
        3 => (clean_pan(cfg.pan) + 1.0) * 0.5,
        4 => clean_gain(cfg.send_a, 1.0),
        5 => clean_gain(cfg.send_b, 1.0),
        _ => 0.0,
    }
}

#[inline]
fn stereo_peak(left: &[f32; BLOCK_FRAMES], right: &[f32; BLOCK_FRAMES]) -> f32 {
    let pl = peak_abs(left);
    let pr = peak_abs(right);
    if pl >= pr {
        pl
    } else {
        pr
    }
}

/// Per-track live modulation state (two 8-shape tempo-synced LFOs + velocity + touch strip).
#[derive(Copy, Clone, Debug)]
struct TrackLiveModState {
    lfo1: Lfo,
    lfo2: Lfo,
    last_velocity: f32,
    touch_strip: f32,
    manual_override: bool,
    manual_inputs: ModSourcesInput,
}

impl TrackLiveModState {
    fn new() -> Self {
        let mut lfo1 = Lfo::new_44k1();
        lfo1.set_shape(LfoShape::Sine);
        lfo1.set_rate_hz(1.0);
        let mut lfo2 = Lfo::new_44k1();
        lfo2.set_shape(LfoShape::Triangle);
        lfo2.set_rate_hz(0.5);
        Self {
            lfo1,
            lfo2,
            last_velocity: 0.0,
            touch_strip: 0.0,
            manual_override: false,
            manual_inputs: ModSourcesInput::ZERO,
        }
    }
}

/// Disjoint per-rack full DSP unit executed lock-free across Core 3 & Core 1 `ForkJoin` worker!
///
/// Owns all per-rack track scratch, LFOs, staged voices/tails, direct route accumulators,
/// send accumulators, and Rack Bus FX so ZERO `Mutex` locks ever occur on Core 3 or Core 1!
struct RackDspUnit {
    rack_id: RackId,
    // Staged snapshots populated by Core 3 before dispatch and synced back after dispatch.
    active_tracks_mask: u16,
    tracks_cfg: [TrackAudioConfig; TRACK_COUNT],
    route_fades: [SelectorFade; TRACK_COUNT],
    staged_voices: [VoiceSlot; GLOBAL_VOICE_COUNT],
    staged_voice_orig_idx: [u8; GLOBAL_VOICE_COUNT],
    staged_voice_count: usize,
    staged_tails: [DyingVoiceTail; DYING_TAIL_COUNT],
    staged_tail_orig_idx: [u8; DYING_TAIL_COUNT],
    staged_tail_count: usize,
    // Persistent per-rack live modulation LFOs & scratch scrubber.
    live_mods: [TrackLiveModState; TRACK_COUNT],
    last_mod_eval: [ModEvalOutput; TRACK_COUNT],
    mod_evals_this_block: u64,
    scratch: ScratchScrubber,
    scratch_track: Option<u8>,
    scratch_active: bool,
    // Rack bus FX chain (3 slots).
    fx: Box<[BusFxSlot]>,
    // Track & Rack scratch buffers.
    track_l: [f32; BLOCK_FRAMES],
    track_r: [f32; BLOCK_FRAMES],
    track_pre_l: [f32; BLOCK_FRAMES],
    track_pre_r: [f32; BLOCK_FRAMES],
    sc_l: [f32; BLOCK_FRAMES],
    sc_r: [f32; BLOCK_FRAMES],
    sc_sources_scratch: [SidechainNode; MAX_SIDECHAIN_SOURCES_PER_NODE],
    track_taps: Box<[Block64Stereo]>,
    track_taps_pre: Box<[Block64Stereo]>,
    track_taps_postinsert: Box<[Block64Stereo]>,
    track_vus: [VuMeter; TRACK_COUNT],
    local_send_a_l: [f32; BLOCK_FRAMES],
    local_send_a_r: [f32; BLOCK_FRAMES],
    local_send_b_l: [f32; BLOCK_FRAMES],
    local_send_b_r: [f32; BLOCK_FRAMES],
    local_direct: LocalDirectOutputs,
    send_a_post: bool,
    send_b_post: bool,
    // Track-owned Prophet-6 staging slot (non-None only for the 1 track owning Prophet-6).
    p6_track_idx: Option<u8>,
    p6_track_l: [f32; BLOCK_FRAMES],
    p6_track_r: [f32; BLOCK_FRAMES],
    p6_track_send_a: f32,
    p6_track_send_b: f32,
    // Rack bus output buffers & telemetry.
    buf_l: [f32; BLOCK_FRAMES],
    buf_r: [f32; BLOCK_FRAMES],
    gain: f32,
    pan: f32,
    track_peaks: [f32; TRACK_COUNT],
    max_track_peak: f32,
    vu: VuMeter,
    last_eq_spectrum: Option<[f32; 32]>,
    focused_visual: Option<FxVisualSnapshot>,
}

impl RackDspUnit {
    fn new(rack_id: RackId) -> Self {
        Self {
            rack_id,
            active_tracks_mask: 0xFFFF,
            tracks_cfg: core::array::from_fn(|t| {
                TrackAudioConfig::with_default_slot((rack_id.index() * TRACK_COUNT + t) as u16)
            }),
            route_fades: [SelectorFade::with_route(0); TRACK_COUNT],
            staged_voices: core::array::from_fn(|_| VoiceSlot::new()),
            staged_voice_orig_idx: [0; GLOBAL_VOICE_COUNT],
            staged_voice_count: 0,
            staged_tails: [DyingVoiceTail::empty(); DYING_TAIL_COUNT],
            staged_tail_orig_idx: [0; DYING_TAIL_COUNT],
            staged_tail_count: 0,
            live_mods: core::array::from_fn(|_| TrackLiveModState::new()),
            last_mod_eval: [ModEvalOutput::ZERO; TRACK_COUNT],
            mod_evals_this_block: 0,
            scratch: ScratchScrubber::new_44k1(),
            scratch_track: None,
            scratch_active: false,
            fx: alloc_bus_fx_slots(RACK_FX_SLOTS),
            track_l: [0.0; BLOCK_FRAMES],
            track_r: [0.0; BLOCK_FRAMES],
            track_pre_l: [0.0; BLOCK_FRAMES],
            track_pre_r: [0.0; BLOCK_FRAMES],
            sc_l: [0.0; BLOCK_FRAMES],
            sc_r: [0.0; BLOCK_FRAMES],
            sc_sources_scratch: [SidechainNode::Master; MAX_SIDECHAIN_SOURCES_PER_NODE],
            track_taps: vec![Block64Stereo::silent(); TRACK_COUNT].into_boxed_slice(),
            track_taps_pre: vec![Block64Stereo::silent(); TRACK_COUNT].into_boxed_slice(),
            track_taps_postinsert: vec![Block64Stereo::silent(); TRACK_COUNT].into_boxed_slice(),
            track_vus: [VuMeter::SILENT; TRACK_COUNT],
            local_send_a_l: [0.0; BLOCK_FRAMES],
            local_send_a_r: [0.0; BLOCK_FRAMES],
            local_send_b_l: [0.0; BLOCK_FRAMES],
            local_send_b_r: [0.0; BLOCK_FRAMES],
            local_direct: LocalDirectOutputs::silent(),
            send_a_post: true,
            send_b_post: true,
            p6_track_idx: None,
            p6_track_l: [0.0; BLOCK_FRAMES],
            p6_track_r: [0.0; BLOCK_FRAMES],
            p6_track_send_a: 0.0,
            p6_track_send_b: 0.0,
            buf_l: [0.0; BLOCK_FRAMES],
            buf_r: [0.0; BLOCK_FRAMES],
            gain: 1.0,
            pan: 0.0,
            track_peaks: [0.0; TRACK_COUNT],
            max_track_peak: 0.0,
            vu: VuMeter::SILENT,
            last_eq_spectrum: None,
            focused_visual: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_rack_bus_fx(
        &mut self,
        has_sidechain: bool,
        sc_graph: Option<&SidechainGraph>,
        global_sc_taps_post: Option<&[Block64Stereo]>,
        global_sc_taps_pre: Option<&[Block64Stereo]>,
        global_sc_taps_postinsert: Option<&[Block64Stereo]>,
        bus_delay_pool: &DelayBufferPool,
        clap_pool: &ClapHostPool,
        bpm: f32,
        beat_phase: f32,
        transport_playing: bool,
        transport_beats: f64,
        focused_rack_fx_slot: Option<u8>,
    ) {
        let rack_has_sc =
            if let (true, Some(graph), Some(taps_post), Some(taps_pre), Some(taps_postinsert)) = (
                has_sidechain,
                sc_graph,
                global_sc_taps_post,
                global_sc_taps_pre,
                global_sc_taps_postinsert,
            ) {
                self.fill_sidechain_key(
                    SidechainNode::Rack(self.rack_id),
                    graph,
                    taps_post,
                    taps_pre,
                    taps_postinsert,
                )
            } else {
                false
            };

        for s in 0..RACK_FX_SLOTS {
            let is_focused = focused_rack_fx_slot == Some(s as u8);
            self.fx[s].set_eq_spectrum_enabled(is_focused);
            self.fx[s].sync_tempo(bpm, beat_phase);
            let sc = if rack_has_sc {
                Some((&self.sc_l, &self.sc_r))
            } else {
                None
            };
            self.fx[s].process_block_with_delay_pool(
                &mut self.buf_l,
                &mut self.buf_r,
                sc,
                Some(bus_delay_pool),
            );
            if is_focused {
                if let Some(spec) = self.fx[s].eq_spectrum() {
                    self.last_eq_spectrum = Some(*spec);
                }
                if let Some(vis) = self.fx[s].visual_snapshot() {
                    self.focused_visual = Some(vis);
                }
            }

            // Live Rack CLAP FX slot if loaded on this Rack bus slot.
            if let Some(slot_id) = FxSlotId::new(s as u8) {
                let target = FxSlotTarget::RackBus {
                    rack: self.rack_id,
                    slot: slot_id,
                };
                let _ = clap_pool.with_slot_lockfree(ClapSlotBinding::Fx(target), |rt| {
                    rt.set_transport(f64::from(bpm), transport_playing, transport_beats);
                    let _ = rt.process_block(&mut self.buf_l, &mut self.buf_r);
                });
            }
        }

        let (rgl, rgr) = stereo_pan_gains(self.gain, self.pan);
        for i in 0..BLOCK_FRAMES {
            self.buf_l[i] = scrub_f32(self.buf_l[i] * rgl);
            self.buf_r[i] = scrub_f32(self.buf_r[i] * rgr);
        }
        let _ = scrub_stereo_block(&mut self.buf_l, &mut self.buf_r);
        self.vu = VuMeter::from_stereo_block(&self.buf_l, &self.buf_r);
    }

    fn fill_sidechain_key(
        &mut self,
        dst: SidechainNode,
        graph: &SidechainGraph,
        global_taps_post: &[Block64Stereo],
        global_taps_pre: &[Block64Stereo],
        global_taps_postinsert: &[Block64Stereo],
    ) -> bool {
        if graph.edge_count() == 0 {
            return false;
        }
        let n = graph.sources_for(dst, &mut self.sc_sources_scratch);
        if n == 0 {
            return false;
        }
        self.sc_l.fill(0.0);
        self.sc_r.fill(0.0);
        for i in 0..n {
            let src = self.sc_sources_scratch[i];
            let tap_point = graph.tap_for(src, dst);
            let taps = match tap_point {
                sp16_dsp::SidechainTapPoint::PreFader => global_taps_pre,
                sp16_dsp::SidechainTapPoint::PostInsert => global_taps_postinsert,
                sp16_dsp::SidechainTapPoint::PostFader => global_taps_post,
            };
            let tap = &taps[src.index()];
            mix_add_gain(&mut self.sc_l, &tap.left, 1.0);
            mix_add_gain(&mut self.sc_r, &tap.right, 1.0);
        }
        let _ = scrub_stereo_block(&mut self.sc_l, &mut self.sc_r);
        true
    }
}

/// Lock-free parallel task shared with `ForkJoinPool` (`0` `Mutex`, `0` heap allocs on RT).
struct RackParallelTask {
    units: Box<[RackCell<RackDspUnit>]>,
    track_fx: Arc<TrackFxParallelStore>,
    stretchers: Arc<StretchEnginePool>,
    bus_delay_pool: Arc<DelayBufferPool>,
    clap_pool: Arc<ClapHostPool>,
    // Scoped read-only bridges valid strictly during `ForkJoinPool::dispatch_mask`.
    samples_ref: ScopedReadPtr<SampleBank>,
    mod_matrix_ref: ScopedReadPtr<ModMatrixGrid>,
    sidechain_ref: ScopedReadPtr<SidechainGraph>,
    sidechain_taps_ref: ScopedReadPtr<[Block64Stereo]>,
    sidechain_taps_pre_ref: ScopedReadPtr<[Block64Stereo]>,
    sidechain_taps_postinsert_ref: ScopedReadPtr<[Block64Stereo]>,
    // Block-scoped atomic scalar parameters (zero locks).
    bpm_bits: AtomicU32,
    beat_phase_bits: AtomicU32,
    transport_playing: AtomicBool,
    transport_beats_bits: AtomicU64,
    focused_rack_idx: AtomicU8,
    has_sidechain_edges: AtomicBool,
    // Encoded focused FxSlotTarget for live FxVisualSnapshot capture inside parallel racks:
    // tag: 0=none/send/master, 1=Track(r,t,s), 2=RackBus(r,s).
    focused_fx_tag: AtomicU8,
    focused_fx_rack: AtomicU8,
    focused_fx_track: AtomicU8,
    focused_fx_slot: AtomicU8,
    total_mod_evals: AtomicU64,
    active_p6_track_rack: AtomicU16, // 0xFFFF = none, else (r << 8) | t
    send_a_post: AtomicBool,
    send_b_post: AtomicBool,
}

impl RackParallelTask {
    fn new(
        track_fx: Arc<TrackFxParallelStore>,
        stretchers: Arc<StretchEnginePool>,
        bus_delay_pool: Arc<DelayBufferPool>,
        clap_pool: Arc<ClapHostPool>,
    ) -> Self {
        let mut units = Vec::with_capacity(RACK_COUNT);
        for r in 0..RACK_COUNT {
            units.push(RackCell::new(RackDspUnit::new(RackId::clamped(r as u8))));
        }
        Self {
            units: units.into_boxed_slice(),
            track_fx,
            stretchers,
            bus_delay_pool,
            clap_pool,
            samples_ref: ScopedReadPtr::null(),
            mod_matrix_ref: ScopedReadPtr::null(),
            sidechain_ref: ScopedReadPtr::null(),
            sidechain_taps_ref: ScopedReadPtr::null_slice(),
            sidechain_taps_pre_ref: ScopedReadPtr::null_slice(),
            sidechain_taps_postinsert_ref: ScopedReadPtr::null_slice(),
            bpm_bits: AtomicU32::new(120.0f32.to_bits()),
            beat_phase_bits: AtomicU32::new(0.0f32.to_bits()),
            transport_playing: AtomicBool::new(false),
            transport_beats_bits: AtomicU64::new(0.0f64.to_bits()),
            focused_rack_idx: AtomicU8::new(0),
            has_sidechain_edges: AtomicBool::new(false),
            focused_fx_tag: AtomicU8::new(0),
            focused_fx_rack: AtomicU8::new(0),
            focused_fx_track: AtomicU8::new(0),
            focused_fx_slot: AtomicU8::new(0),
            total_mod_evals: AtomicU64::new(0),
            active_p6_track_rack: AtomicU16::new(0xFFFF),
            send_a_post: AtomicBool::new(true),
            send_b_post: AtomicBool::new(true),
        }
    }
}

impl ForkJoinTask for RackParallelTask {
    fn execute_rack(&self, rack_index: u8, _on_worker: bool) {
        let r = usize::from(rack_index);
        if r >= self.units.len() {
            return;
        }
        let Some(mut unit_guard) = self.units[r].borrow_mut_lockfree() else {
            return;
        };
        let unit: &mut RackDspUnit = &mut unit_guard;
        let rack_id = unit.rack_id;
        let bpm = f32::from_bits(self.bpm_bits.load(Ordering::Acquire));
        let beat_phase = f32::from_bits(self.beat_phase_bits.load(Ordering::Acquire));
        let transport_playing = self.transport_playing.load(Ordering::Acquire);
        let transport_beats = f64::from_bits(self.transport_beats_bits.load(Ordering::Acquire));
        let is_focused_rack = usize::from(self.focused_rack_idx.load(Ordering::Acquire)) == r;
        let has_sc = self.has_sidechain_edges.load(Ordering::Acquire);
        let send_a_post = self.send_a_post.load(Ordering::Acquire);
        let send_b_post = self.send_b_post.load(Ordering::Acquire);

        let f_tag = self.focused_fx_tag.load(Ordering::Acquire);
        let f_rack = self.focused_fx_rack.load(Ordering::Acquire);
        let f_track = self.focused_fx_track.load(Ordering::Acquire);
        let f_slot = self.focused_fx_slot.load(Ordering::Acquire);

        let p6_code = self.active_p6_track_rack.load(Ordering::Acquire);
        let p6_track_in_this_rack = if p6_code != 0xFFFF && ((p6_code >> 8) as usize) == r {
            Some((p6_code & 0xFF) as u8)
        } else {
            None
        };

        unit.buf_l.fill(0.0);
        unit.buf_r.fill(0.0);
        unit.local_send_a_l.fill(0.0);
        unit.local_send_a_r.fill(0.0);
        unit.local_send_b_l.fill(0.0);
        unit.local_send_b_r.fill(0.0);
        unit.local_direct.clear();
        unit.track_peaks = [0.0; TRACK_COUNT];
        unit.max_track_peak = 0.0;
        unit.mod_evals_this_block = 0;
        unit.last_eq_spectrum = None;
        unit.focused_visual = None;
        unit.p6_track_idx = p6_track_in_this_rack;
        unit.send_a_post = send_a_post;
        unit.send_b_post = send_b_post;

        let _ = self.samples_ref.with_ref(|samples| {
            let _ = self.mod_matrix_ref.with_ref(|mod_matrix| {
                let _ = self.sidechain_ref.with_ref(|sc_graph| {
                    let _ = self.sidechain_taps_ref.with_slice(|global_sc_taps_post| {
                        let _ = self
                            .sidechain_taps_pre_ref
                            .with_slice(|global_sc_taps_pre| {
                                let _ = self.sidechain_taps_postinsert_ref.with_slice(
                                    |global_sc_taps_postinsert| {
                                        for t in 0..TRACK_COUNT {
                                            // 2D Idle-Sleep: skip sleeping tracks cleanly (zero stale taps/VUs).
                                            if (unit.active_tracks_mask & (1u16 << t)) == 0
                                                && p6_track_in_this_rack != Some(t as u8)
                                            {
                                                unit.last_mod_eval[t] = ModEvalOutput::ZERO;
                                                if is_focused_rack {
                                                    unit.track_vus[t] = VuMeter::SILENT;
                                                }
                                                if has_sc {
                                                    unit.track_taps[t] = Block64Stereo::silent();
                                                    unit.track_taps_pre[t] =
                                                        Block64Stereo::silent();
                                                    unit.track_taps_postinsert[t] =
                                                        Block64Stereo::silent();
                                                }
                                                continue;
                                            }
                                            let track_id = TrackId::clamped(t as u8);
                                            let tcfg = unit.tracks_cfg[t];

                                            // Advance live per-track 8-shape tempo-synced LFOs cleanly.
                                            let (
                                                lfo1_val,
                                                lfo2_val,
                                                manual_override,
                                                manual_inputs,
                                                last_velocity,
                                                touch_strip,
                                            ) = {
                                                let lm = &mut unit.live_mods[t];
                                                lm.lfo1.set_bpm(bpm);
                                                lm.lfo2.set_bpm(bpm);
                                                let mut v1 = 0.0f32;
                                                let mut v2 = 0.0f32;
                                                for _ in 0..BLOCK_FRAMES {
                                                    v1 = lm.lfo1.next_sample();
                                                    v2 = lm.lfo2.next_sample();
                                                }
                                                (
                                                    v1,
                                                    v2,
                                                    lm.manual_override,
                                                    lm.manual_inputs,
                                                    lm.last_velocity,
                                                    lm.touch_strip,
                                                )
                                            };

                                            // Sparse 2D ModMatrix evaluation (O(1) skip when active_mask == 0!).
                                            let mod_mask =
                                                mod_matrix.active_mask(rack_id, track_id);
                                            let mut fx_mod_deltas = [[0.0f32; 6]; TRACK_FX_SLOTS];
                                            let mut has_fx_mod = false;

                                            let (eff_gain, eff_pan, eff_send_a, eff_send_b) =
                                                if mod_mask != 0 {
                                                    let inputs = if manual_override {
                                                        manual_inputs
                                                    } else {
                                                        // Compute live max AHDSR envelope across active voices on this track.
                                                        let mut env_lvl = 0.0f32;
                                                        for v in unit
                                                            .staged_voices
                                                            .iter()
                                                            .take(unit.staged_voice_count)
                                                        {
                                                            if v.active && v.track == track_id {
                                                                let el = scrub_f32(
                                                                    v.env.current_level(),
                                                                );
                                                                if el > env_lvl {
                                                                    env_lvl = el;
                                                                }
                                                            }
                                                        }
                                                        ModSourcesInput {
                                                            lfo1: lfo1_val,
                                                            lfo2: lfo2_val,
                                                            ahdsr: env_lvl,
                                                            velocity: last_velocity,
                                                            touch_strip,
                                                            macro1: manual_inputs.macro1,
                                                            macro2: manual_inputs.macro2,
                                                            macro3: manual_inputs.macro3,
                                                            pitch_bend: 0.0,
                                                            motion: 0.0,
                                                            ribbon: 0.0,
                                                        }
                                                    };

                                                    let mods = mod_matrix
                                                        .evaluate_track(rack_id, track_id, &inputs);
                                                    unit.last_mod_eval[t] = mods;
                                                    unit.mod_evals_this_block =
                                                        unit.mod_evals_this_block.saturating_add(1);

                                                    // Apply cutoff/resonance/pitch modulation to staged voices (varispeed + stretched).
                                                    if mods.cutoff != 0.0
                                                        || mods.resonance != 0.0
                                                        || mods.pitch != 0.0
                                                    {
                                                        let mod_cutoff =
                                                            (scrub_f32(tcfg.filter_cutoff_hz)
                                                                * 2.0_f32.powf(
                                                                    scrub_f32(mods.cutoff)
                                                                        .clamp(-1.0, 1.0)
                                                                        * 4.0,
                                                                ))
                                                            .clamp(20.0, 20_000.0);
                                                        let mod_res =
                                                            (scrub_f32(tcfg.filter_resonance)
                                                                + scrub_f32(mods.resonance) * 0.5)
                                                                .clamp(0.0, 0.98);
                                                        let mod_pitch =
                                                            (scrub_f32(tcfg.pitch_semitones)
                                                                + scrub_f32(mods.pitch) * 12.0)
                                                                .clamp(-48.0, 48.0);
                                                        let mod_pitch_total = scrub_f32(
                                                            mod_pitch + tcfg.fine_cents * 0.01,
                                                        );
                                                        for v in unit
                                                            .staged_voices
                                                            .iter_mut()
                                                            .take(unit.staged_voice_count)
                                                        {
                                                            if v.active && v.track == track_id {
                                                                if mods.cutoff != 0.0
                                                                    || mods.resonance != 0.0
                                                                {
                                                                    v.filter_l.set_params(
                                                                        tcfg.filter_mode,
                                                                        mod_cutoff,
                                                                        mod_res,
                                                                    );
                                                                    v.filter_r.set_params(
                                                                        tcfg.filter_mode,
                                                                        mod_cutoff,
                                                                        mod_res,
                                                                    );
                                                                }
                                                                if mods.pitch != 0.0 {
                                                                    v.sampler.set_pitch(
                                                                        mod_pitch,
                                                                        tcfg.fine_cents,
                                                                    );
                                                                    if v.stretch_mode
                                                                        != StretchMode::Off
                                                                    {
                                                                        if let Some(st_slot) =
                                                                            v.stretch_slot
                                                                        {
                                                                            self.stretchers
                                                                                .set_slot_pitch(
                                                                                    v.stretch_mode,
                                                                                    st_slot,
                                                                                    mod_pitch_total,
                                                                                );
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }

                                                    for (slot, slot_deltas) in fx_mod_deltas
                                                        .iter_mut()
                                                        .enumerate()
                                                        .take(TRACK_FX_SLOTS)
                                                    {
                                                        let base = slot * 6;
                                                        for (k, dst_d) in
                                                            slot_deltas.iter_mut().enumerate()
                                                        {
                                                            let d = mods.fx_params[base + k];
                                                            if d != 0.0 {
                                                                *dst_d = d;
                                                                has_fx_mod = true;
                                                            }
                                                        }
                                                    }

                                                    (
                                                        clean_gain(tcfg.gain + mods.level, 2.0),
                                                        clean_pan(tcfg.pan + mods.pan),
                                                        clean_gain(tcfg.send_a + mods.send_a, 1.0),
                                                        clean_gain(tcfg.send_b + mods.send_b, 1.0),
                                                    )
                                                } else {
                                                    unit.last_mod_eval[t] = ModEvalOutput::ZERO;
                                                    (tcfg.gain, tcfg.pan, tcfg.send_a, tcfg.send_b)
                                                };

                                            let (tgl, tgr) = stereo_pan_gains(eff_gain, eff_pan);
                                            let (pgl, pgr) = stereo_pan_gains(1.0, eff_pan);

                                            unit.track_l.fill(0.0);
                                            unit.track_r.fill(0.0);
                                            unit.track_pre_l.fill(0.0);
                                            unit.track_pre_r.fill(0.0);

                                            // Render staged active voices & dying tails for (rack_id, track_id) into pre-fader buffer.
                                            let v_count = unit.staged_voice_count;
                                            for vi in 0..v_count {
                                                if unit.staged_voices[vi].active
                                                    && unit.staged_voices[vi].track == track_id
                                                {
                                                    let orig_idx =
                                                        usize::from(unit.staged_voice_orig_idx[vi]);
                                                    let _ = render_voice_slot_into(
                                                        &mut unit.staged_voices[vi],
                                                        orig_idx,
                                                        samples,
                                                        &self.stretchers,
                                                        &mut unit.track_pre_l,
                                                        &mut unit.track_pre_r,
                                                        pgl,
                                                        pgr,
                                                    );
                                                }
                                            }
                                            let t_count = unit.staged_tail_count;
                                            for ti in 0..t_count {
                                                if unit.staged_tails[ti].active
                                                    && unit.staged_tails[ti].track == track_id
                                                {
                                                    let _ = render_dying_tail_into(
                                                        &mut unit.staged_tails[ti],
                                                        samples,
                                                        &mut unit.track_pre_l,
                                                        &mut unit.track_pre_r,
                                                        pgl,
                                                        pgr,
                                                    );
                                                }
                                            }
                                            // Apply fader gain to produce post-fader track signal.
                                            for i in 0..BLOCK_FRAMES {
                                                unit.track_l[i] =
                                                    scrub_f32(unit.track_pre_l[i] * eff_gain);
                                                unit.track_r[i] =
                                                    scrub_f32(unit.track_pre_r[i] * eff_gain);
                                            }

                                            // Touch-strip vinyl ScratchScrubber overlay when active on this track.
                                            if unit.scratch_active
                                                && unit.scratch_track == Some(t as u8)
                                            {
                                                if let Some(slot) = tcfg.sample_slot {
                                                    if let Some(buf) = samples.get(slot) {
                                                        let mut scr_l = [0.0f32; BLOCK_FRAMES];
                                                        let mut scr_r = [0.0f32; BLOCK_FRAMES];
                                                        unit.scratch.process_block(
                                                            buf.left(),
                                                            buf.right(),
                                                            &mut scr_l,
                                                            &mut scr_r,
                                                        );
                                                        mix_add_gain(
                                                            &mut unit.track_l,
                                                            &scr_l,
                                                            tgl,
                                                        );
                                                        mix_add_gain(
                                                            &mut unit.track_r,
                                                            &scr_r,
                                                            tgr,
                                                        );
                                                    }
                                                }
                                            }

                                            // Live Track CLAP Instrument rendering (if bound on this track).
                                            let inst_binding = ClapSlotBinding::TrackInstrument {
                                                rack: rack_id,
                                                track: track_id,
                                            };
                                            let _ = self.clap_pool.with_slot_lockfree(
                                                inst_binding,
                                                |rt| {
                                                    rt.set_transport(
                                                        f64::from(bpm),
                                                        transport_playing,
                                                        transport_beats,
                                                    );
                                                    let mut cl = [0.0f32; BLOCK_FRAMES];
                                                    let mut cr = [0.0f32; BLOCK_FRAMES];
                                                    let _ = rt.process_block(&mut cl, &mut cr);
                                                    mix_add_gain(&mut unit.track_l, &cl, tgl);
                                                    mix_add_gain(&mut unit.track_r, &cr, tgr);
                                                },
                                            );

                                            // Resolve external sidechain key (same-rack or global).
                                            let track_node = SidechainNode::Track {
                                                rack: rack_id,
                                                track: track_id,
                                            };
                                            let track_has_sc = has_sc
                                                && unit.fill_sidechain_key(
                                                    track_node,
                                                    sc_graph,
                                                    global_sc_taps_post,
                                                    global_sc_taps_pre,
                                                    global_sc_taps_postinsert,
                                                );

                                            let capture_slot = if f_tag == 1
                                                && usize::from(f_rack) == r
                                                && usize::from(f_track) == t
                                            {
                                                Some(f_slot)
                                            } else {
                                                None
                                            };

                                            // Track Insert FX1 -> FX2 -> FX3 (lock-free, 4s DelayBuffer, tempo-synced).
                                            let (eq_spec, vis_opt) = {
                                                let RackDspUnit {
                                                    track_l,
                                                    track_r,
                                                    sc_l,
                                                    sc_r,
                                                    ..
                                                } = &mut *unit;
                                                let sc = if track_has_sc {
                                                    Some((&*sc_l, &*sc_r))
                                                } else {
                                                    None
                                                };
                                                self.track_fx.process_track_lockfree(
                                                    rack_id,
                                                    track_id,
                                                    track_l,
                                                    track_r,
                                                    sc,
                                                    bpm,
                                                    beat_phase,
                                                    if has_fx_mod {
                                                        Some(&fx_mod_deltas)
                                                    } else {
                                                        None
                                                    },
                                                    capture_slot,
                                                )
                                            };
                                            if let Some(spec) = eq_spec {
                                                unit.last_eq_spectrum = Some(spec);
                                            }
                                            if let Some(vis) = vis_opt {
                                                unit.focused_visual = Some(vis);
                                            }

                                            // Track CLAP FX slots (`FX1..FX3`) if any bound on this track.
                                            for s in 0..TRACK_FX_SLOTS as u8 {
                                                if let Some(slot_id) = FxSlotId::new(s) {
                                                    let fx_target = FxSlotTarget::Track {
                                                        rack: rack_id,
                                                        track: track_id,
                                                        slot: slot_id,
                                                    };
                                                    let _ = self.clap_pool.with_slot_lockfree(
                                                        ClapSlotBinding::Fx(fx_target),
                                                        |rt| {
                                                            rt.set_transport(
                                                                f64::from(bpm),
                                                                transport_playing,
                                                                transport_beats,
                                                            );
                                                            let _ = rt.process_block(
                                                                &mut unit.track_l,
                                                                &mut unit.track_r,
                                                            );
                                                        },
                                                    );
                                                }
                                            }

                                            let _ = scrub_stereo_block(
                                                &mut unit.track_l,
                                                &mut unit.track_r,
                                            );
                                            // Post-insert tap (before fader application in routing stage).
                                            unit.track_taps_postinsert[t] = Block64Stereo {
                                                left: unit.track_l,
                                                right: unit.track_r,
                                            };

                                            unit.track_taps_pre[t] = Block64Stereo {
                                                left: unit.track_pre_l,
                                                right: unit.track_pre_r,
                                            };

                                            // If this single track owns Prophet-6 AFS, defer its routing + Rack Bus FX
                                            // to Step 5C on Core 3 so Prophet-6 runs with exclusive hardware I/O!
                                            if p6_track_in_this_rack == Some(t as u8) {
                                                // Apply sends now (pre/post) then stash post-fader dry for P6 routing.
                                                if eff_send_a > 0.0 {
                                                    if unit.send_a_post {
                                                        mix_add_gain(
                                                            &mut unit.local_send_a_l,
                                                            &unit.track_l,
                                                            eff_send_a,
                                                        );
                                                        mix_add_gain(
                                                            &mut unit.local_send_a_r,
                                                            &unit.track_r,
                                                            eff_send_a,
                                                        );
                                                    } else {
                                                        for i in 0..BLOCK_FRAMES {
                                                            unit.local_send_a_l[i] = scrub_f32(
                                                                unit.local_send_a_l[i]
                                                                    + unit.track_pre_l[i]
                                                                        * eff_send_a,
                                                            );
                                                            unit.local_send_a_r[i] = scrub_f32(
                                                                unit.local_send_a_r[i]
                                                                    + unit.track_pre_r[i]
                                                                        * eff_send_a,
                                                            );
                                                        }
                                                    }
                                                }
                                                if eff_send_b > 0.0 {
                                                    if unit.send_b_post {
                                                        mix_add_gain(
                                                            &mut unit.local_send_b_l,
                                                            &unit.track_l,
                                                            eff_send_b,
                                                        );
                                                        mix_add_gain(
                                                            &mut unit.local_send_b_r,
                                                            &unit.track_r,
                                                            eff_send_b,
                                                        );
                                                    } else {
                                                        for i in 0..BLOCK_FRAMES {
                                                            unit.local_send_b_l[i] = scrub_f32(
                                                                unit.local_send_b_l[i]
                                                                    + unit.track_pre_l[i]
                                                                        * eff_send_b,
                                                            );
                                                            unit.local_send_b_r[i] = scrub_f32(
                                                                unit.local_send_b_r[i]
                                                                    + unit.track_pre_r[i]
                                                                        * eff_send_b,
                                                            );
                                                        }
                                                    }
                                                }
                                                unit.p6_track_l = unit.track_l;
                                                unit.p6_track_r = unit.track_r;
                                                unit.p6_track_send_a = 0.0;
                                                unit.p6_track_send_b = 0.0;
                                                continue;
                                            }

                                            if has_sc {
                                                unit.track_taps_pre[t] = Block64Stereo {
                                                    left: unit.track_pre_l,
                                                    right: unit.track_pre_r,
                                                };
                                                unit.track_taps_postinsert[t] = Block64Stereo {
                                                    left: unit.track_l,
                                                    right: unit.track_r,
                                                };
                                                unit.track_taps[t] = Block64Stereo {
                                                    left: unit.track_l,
                                                    right: unit.track_r,
                                                };
                                            }

                                            let t_peak = stereo_peak(&unit.track_l, &unit.track_r);
                                            unit.track_peaks[t] = t_peak;
                                            if t_peak > unit.max_track_peak {
                                                unit.max_track_peak = t_peak;
                                            }

                                            if is_focused_rack {
                                                unit.track_vus[t] = VuMeter::from_stereo_block(
                                                    &unit.track_l,
                                                    &unit.track_r,
                                                );
                                            }

                                            let pre_peak =
                                                stereo_peak(&unit.track_pre_l, &unit.track_pre_r);
                                            if eff_send_a > 0.0
                                                && (if unit.send_a_post {
                                                    t_peak
                                                } else {
                                                    pre_peak
                                                }) > 0.0
                                            {
                                                if unit.send_a_post {
                                                    mix_add_gain(
                                                        &mut unit.local_send_a_l,
                                                        &unit.track_l,
                                                        eff_send_a,
                                                    );
                                                    mix_add_gain(
                                                        &mut unit.local_send_a_r,
                                                        &unit.track_r,
                                                        eff_send_a,
                                                    );
                                                } else {
                                                    for i in 0..BLOCK_FRAMES {
                                                        unit.local_send_a_l[i] = scrub_f32(
                                                            unit.local_send_a_l[i]
                                                                + unit.track_pre_l[i] * eff_send_a,
                                                        );
                                                        unit.local_send_a_r[i] = scrub_f32(
                                                            unit.local_send_a_r[i]
                                                                + unit.track_pre_r[i] * eff_send_a,
                                                        );
                                                    }
                                                }
                                            }
                                            if eff_send_b > 0.0
                                                && (if unit.send_b_post {
                                                    t_peak
                                                } else {
                                                    pre_peak
                                                }) > 0.0
                                            {
                                                if unit.send_b_post {
                                                    mix_add_gain(
                                                        &mut unit.local_send_b_l,
                                                        &unit.track_l,
                                                        eff_send_b,
                                                    );
                                                    mix_add_gain(
                                                        &mut unit.local_send_b_r,
                                                        &unit.track_r,
                                                        eff_send_b,
                                                    );
                                                } else {
                                                    for i in 0..BLOCK_FRAMES {
                                                        unit.local_send_b_l[i] = scrub_f32(
                                                            unit.local_send_b_l[i]
                                                                + unit.track_pre_l[i] * eff_send_b,
                                                        );
                                                        unit.local_send_b_r[i] = scrub_f32(
                                                            unit.local_send_b_r[i]
                                                                + unit.track_pre_r[i] * eff_send_b,
                                                        );
                                                    }
                                                }
                                            }

                                            // Lock-free per-rack OutputRouter (SelectorFade -> rack bus or local direct out).
                                            let RackDspUnit {
                                                route_fades,
                                                track_l,
                                                track_r,
                                                buf_l,
                                                buf_r,
                                                local_direct,
                                                ..
                                            } = &mut *unit;
                                            local_direct.route_track_with_fade(
                                                &mut route_fades[t],
                                                track_l,
                                                track_r,
                                                buf_l,
                                                buf_r,
                                            );
                                        }

                                        // If no track inside this rack owns Prophet-6, finish Rack Bus FX + Gain/Pan + VU
                                        // RIGHT HERE in parallel on Core 3 / Core 1!
                                        if p6_track_in_this_rack.is_none() {
                                            let focused_rack_slot =
                                                if f_tag == 2 && usize::from(f_rack) == r {
                                                    Some(f_slot)
                                                } else {
                                                    None
                                                };
                                            unit.finish_rack_bus_fx(
                                                has_sc,
                                                Some(sc_graph),
                                                Some(global_sc_taps_post),
                                                Some(global_sc_taps_pre),
                                                Some(global_sc_taps_postinsert),
                                                &self.bus_delay_pool,
                                                &self.clap_pool,
                                                bpm,
                                                beat_phase,
                                                transport_playing,
                                                transport_beats,
                                                focused_rack_slot,
                                            );
                                        }
                                    },
                                );
                            });
                    });
                });
            });
        });

        if unit.mod_evals_this_block > 0 {
            self.total_mod_evals
                .fetch_add(unit.mod_evals_this_block, Ordering::Relaxed);
        }
    }
}

/// Complete lock-free `16x16` Real-Time Audio Engine (`SP16:LIVE v3`).
/// Fixed-size zero-allocation polyphony tracker for MIDI / AS-1 tracks.
pub type MidiPolyTracker = [[[Option<u8>; 4]; TRACK_COUNT]; RACK_COUNT];

pub struct AudioEngine {
    pub cmd_ring: RtRing<RtCommand, CMD_RING_CAPACITY>,
    pub telemetry_ring: RtRing<RtTelemetry, TELEMETRY_RING_CAPACITY>,
    pub midi_out_ring: RtRing<MidiOutEvent, MIDI_OUT_RING_CAPACITY>,
    /// Zero-drop RT retirement ring: Core 3 pushes replaced `SampleBuffer` / `PatternData` /
    /// `ClapSlotRuntime` / `ArrangerRtSection` objects here so Core 0 drops them off-RT!
    pub retired_ring: RtRing<RetiredObject, RETIRED_RING_CAPACITY>,
    /// Lock-free SPSC downsampled (`11,025 Hz`) mono audio chunks pushed by Core 3 and drained
    /// by Core 0/1 `OffRtBpmAnalyzer` (`0` autocorrelation / `BpmDetector` CPU cost on Core 3!).
    pub bpm_analysis_ring: RtRing<[f32; BPM_BLOCK_DOWNSAMPLED_SAMPLES], BPM_ANALYSIS_RING_CHUNKS>,
    pub seq: SequencerGrid,
    pub scale: ScaleEngine,
    pub note_off_scheduler: NoteOffScheduler,
    pub samples: SampleBank,
    pub voices: GlobalVoicePool,
    pub track_fx: ActiveTrackFxPool,
    pub clap_pool: Arc<ClapHostPool>,
    pub live_sampler: LiveSampler,
    rack_parallel: Arc<RackParallelTask>,
    fork_join: ForkJoinPool<RackParallelTask>,
    bus_delay_pool: Arc<DelayBufferPool>,
    send_a_fx: Box<[BusFxSlot]>,
    send_b_fx: Box<[BusFxSlot]>,
    master_fx: Box<[BusFxSlot]>,
    pub sidechain: Box<SidechainGraph>,
    pub mod_matrix: Box<ModMatrixGrid>,
    pub prophet6: Prophet6Arbiter,
    pub router: OutputRouter,
    pub governor: DspBudgetGovernor,
    pub xy_fx: Box<XyFxProcessor>,
    pub xy_fx_params: XyFxParams,
    pub midi_poly_tracker: MidiPolyTracker,

    // Sparse full `16 x 16 x 16 = 4,096` PatternData table + pre-allocated RT free pool
    // (`256` zero-alloc `Box<PatternData>` spare nodes so Core 3 NEVER calls malloc on edit!).
    patterns: Box<[Option<Box<PatternData>>]>,
    #[allow(clippy::vec_box)]
    rt_pattern_free_pool: Vec<Box<PatternData>>,

    tracks: [[TrackAudioConfig; TRACK_COUNT]; RACK_COUNT],
    motion_lanes: Box<[MotionLaneState]>,
    racks: [RackAudioConfig; RACK_COUNT],
    prev_sidechain_taps: Box<[Block64Stereo]>,
    next_sidechain_taps: Box<[Block64Stereo]>,
    prev_sidechain_taps_pre: Box<[Block64Stereo]>,
    next_sidechain_taps_pre: Box<[Block64Stereo]>,
    prev_sidechain_taps_postinsert: Box<[Block64Stereo]>,
    next_sidechain_taps_postinsert: Box<[Block64Stereo]>,
    last_rack_blocks: Box<[Block64Stereo]>,
    send_a_return_gain: f32,
    send_b_return_gain: f32,
    send_a_post: bool,
    send_b_post: bool,
    master_gain: f32,
    cue_gain: f32,
    cue_mix_gain: f32,

    focused_rack: RackId,
    focused_fx_target: FxSlotTarget,
    active_racks_mask: u16,
    silent_blocks: [u8; RACK_COUNT],
    active_tracks_mask: [u16; RACK_COUNT],
    track_silent_blocks: [[u8; TRACK_COUNT]; RACK_COUNT],
    blocks_processed: u64,
    sample_clock: u64,
    pattern_launches_committed: u32,
    racks_processed_blocks: u64,
    mod_eval_count: u64,
    global_panic_count: u64,
    suppress_triggers_this_block: bool,
    last_eq_spectrum: [f32; 32],
    last_fx_visual: FxVisualSnapshot,
    detected_input_bpm: Option<f32>,

    // Pre-allocated RT scratch buffers (zero heap allocations inside process_block).
    trigger_scratch: [SeqTrigger; MAX_TRIGGERS_PER_BLOCK],
    due_note_offs_scratch: Box<[NoteOffEvent]>,
    sc_sources_scratch: [SidechainNode; MAX_SIDECHAIN_SOURCES_PER_NODE],
    sc_l: [f32; BLOCK_FRAMES],
    sc_r: [f32; BLOCK_FRAMES],
    send_a_l: [f32; BLOCK_FRAMES],
    send_a_r: [f32; BLOCK_FRAMES],
    send_b_l: [f32; BLOCK_FRAMES],
    send_b_r: [f32; BLOCK_FRAMES],
    master_l: [f32; BLOCK_FRAMES],
    master_r: [f32; BLOCK_FRAMES],
    interleaved_scratch: [f32; BLOCK_FRAMES * 2],

    output: BlockOutput,
    last_telemetry: RtTelemetry,
}

#[inline(never)]
fn alloc_sparse_pattern_table() -> Box<[Option<Box<PatternData>>]> {
    let mut pat_vec = Vec::with_capacity(SPARSE_PATTERN_TABLE_LEN);
    for _ in 0..SPARSE_PATTERN_TABLE_LEN {
        pat_vec.push(None);
    }
    pat_vec.into_boxed_slice()
}

#[inline(never)]
#[allow(clippy::vec_box)]
fn alloc_rt_pattern_free_pool() -> Vec<Box<PatternData>> {
    let mut pool = Vec::with_capacity(RT_PATTERN_FREE_POOL_CAPACITY);
    for _ in 0..RT_PATTERN_FREE_POOL_CAPACITY {
        pool.push(Box::new(PatternData::new()));
    }
    pool
}

#[inline(never)]
fn alloc_motion_lanes() -> Box<[MotionLaneState]> {
    let mut lanes = Vec::with_capacity(RACK_COUNT * TRACK_COUNT);
    for _ in 0..RACK_COUNT * TRACK_COUNT {
        lanes.push(MotionLaneState::new());
    }
    lanes.into_boxed_slice()
}

#[inline(never)]
fn alloc_sidechain_taps() -> Box<[Block64Stereo]> {
    let mut taps = Vec::with_capacity(SIDECHAIN_NODE_COUNT);
    for _ in 0..SIDECHAIN_NODE_COUNT {
        taps.push(Block64Stereo::silent());
    }
    taps.into_boxed_slice()
}

#[inline(never)]
fn alloc_due_note_offs_scratch() -> Box<[NoteOffEvent]> {
    let mut scratch = Vec::with_capacity(MAX_DUE_NOTE_OFFS);
    for _ in 0..MAX_DUE_NOTE_OFFS {
        scratch.push(NoteOffEvent::empty());
    }
    scratch.into_boxed_slice()
}

impl AudioEngine {
    /// Construct the complete `16x16` audio engine and allocate all fixed pools once off-RT.
    #[inline(never)]
    pub fn new() -> Self {
        let tracks = core::array::from_fn(|r| {
            core::array::from_fn(|t| {
                TrackAudioConfig::with_default_slot((r * TRACK_COUNT + t) as u16)
            })
        });

        let voices = GlobalVoicePool::new();
        let track_fx = ActiveTrackFxPool::new();
        let bus_delay_pool = Arc::new(DelayBufferPool::new(DELAY_4S_POOL_CAPACITY / 2));
        let clap_pool = Arc::new(ClapHostPool::new());

        let rack_parallel = Arc::new(RackParallelTask::new(
            track_fx.parallel_store(),
            voices.stretchers_arc(),
            Arc::clone(&bus_delay_pool),
            Arc::clone(&clap_pool),
        ));
        let fork_join = ForkJoinPool::new(Arc::clone(&rack_parallel));

        let prev_sidechain_taps = alloc_sidechain_taps();
        let next_sidechain_taps = alloc_sidechain_taps();
        let prev_sidechain_taps_pre = alloc_sidechain_taps();
        let next_sidechain_taps_pre = alloc_sidechain_taps();
        let prev_sidechain_taps_postinsert = alloc_sidechain_taps();
        let next_sidechain_taps_postinsert = alloc_sidechain_taps();

        let mut last_racks = Vec::with_capacity(RACK_COUNT);
        for _ in 0..RACK_COUNT {
            last_racks.push(Block64Stereo::silent());
        }

        let patterns = alloc_sparse_pattern_table();
        let rt_pattern_free_pool = alloc_rt_pattern_free_pool();

        Self {
            cmd_ring: RtRing::new(),
            telemetry_ring: RtRing::new(),
            midi_out_ring: RtRing::new(),
            retired_ring: RtRing::new(),
            bpm_analysis_ring: RtRing::new(),
            seq: SequencerGrid::new(),
            scale: ScaleEngine::new(),
            note_off_scheduler: NoteOffScheduler::new(),
            samples: SampleBank::new(),
            voices,
            track_fx,
            clap_pool,
            live_sampler: LiveSampler::new(),
            rack_parallel,
            fork_join,
            bus_delay_pool,
            send_a_fx: alloc_bus_fx_slots(SEND_FX_SLOTS),
            send_b_fx: alloc_bus_fx_slots(SEND_FX_SLOTS),
            master_fx: alloc_bus_fx_slots(MASTER_FX_SLOTS),
            sidechain: Box::new(SidechainGraph::new()),
            mod_matrix: Box::new(ModMatrixGrid::new()),
            prophet6: Prophet6Arbiter::new(),
            router: OutputRouter::new(),
            governor: DspBudgetGovernor::new(),
            xy_fx: Box::new(XyFxProcessor::new()),
            xy_fx_params: XyFxParams::default(),
            midi_poly_tracker: [[[None; 4]; TRACK_COUNT]; RACK_COUNT],

            patterns,
            rt_pattern_free_pool,

            tracks,
            motion_lanes: alloc_motion_lanes(),
            racks: [RackAudioConfig::default(); RACK_COUNT],
            prev_sidechain_taps,
            next_sidechain_taps,
            prev_sidechain_taps_pre,
            next_sidechain_taps_pre,
            prev_sidechain_taps_postinsert,
            next_sidechain_taps_postinsert,
            last_rack_blocks: last_racks.into_boxed_slice(),
            send_a_return_gain: 1.0,
            send_b_return_gain: 1.0,
            send_a_post: true,
            send_b_post: true,
            master_gain: 1.0,
            cue_gain: 1.0,
            cue_mix_gain: 1.0,

            focused_rack: RackId::ZERO,
            focused_fx_target: FxSlotTarget::Track {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                slot: FxSlotId::ZERO,
            },
            active_racks_mask: 0xFFFF,
            silent_blocks: [0; RACK_COUNT],
            active_tracks_mask: [0xFFFF; RACK_COUNT],
            track_silent_blocks: [[0; TRACK_COUNT]; RACK_COUNT],
            blocks_processed: 0,
            sample_clock: 0,
            pattern_launches_committed: 0,
            racks_processed_blocks: 0,
            mod_eval_count: 0,
            global_panic_count: 0,
            suppress_triggers_this_block: false,
            last_eq_spectrum: [0.0; 32],
            last_fx_visual: FxVisualSnapshot::empty(),
            detected_input_bpm: None,

            trigger_scratch: [SeqTrigger::empty(); MAX_TRIGGERS_PER_BLOCK],
            due_note_offs_scratch: alloc_due_note_offs_scratch(),
            sc_sources_scratch: [SidechainNode::Master; MAX_SIDECHAIN_SOURCES_PER_NODE],
            sc_l: [0.0; BLOCK_FRAMES],
            sc_r: [0.0; BLOCK_FRAMES],
            send_a_l: [0.0; BLOCK_FRAMES],
            send_a_r: [0.0; BLOCK_FRAMES],
            send_b_l: [0.0; BLOCK_FRAMES],
            send_b_r: [0.0; BLOCK_FRAMES],
            master_l: [0.0; BLOCK_FRAMES],
            master_r: [0.0; BLOCK_FRAMES],
            interleaved_scratch: [0.0; BLOCK_FRAMES * 2],

            output: BlockOutput::silent(),
            last_telemetry: RtTelemetry::default(),
        }
    }

    /// Push a UI/Model command into the lock-free SPSC command ring.
    #[inline]
    pub fn push_command(&self, cmd: RtCommand) -> Result<(), RtCommand> {
        self.cmd_ring.try_push(cmd)
    }

    /// Pop the next telemetry snapshot from the lock-free SPSC telemetry ring.
    #[inline]
    pub fn pop_telemetry(&self) -> Option<RtTelemetry> {
        self.telemetry_ring.try_pop()
    }

    /// Pop the next RT MIDI output event from `midi_out_ring`.
    #[inline]
    pub fn pop_midi_out(&self) -> Option<MidiOutEvent> {
        self.midi_out_ring.try_pop()
    }

    /// Pop the next retired resource from `retired_ring` for off-RT deallocation on Core 0.
    #[inline]
    pub fn pop_retired(&self) -> Option<RetiredObject> {
        self.retired_ring.try_pop()
    }

    /// Drain all currently queued retired objects on Core 0 (off-RT). Returns count drained.
    pub fn drain_retired(&self) -> usize {
        let mut count = 0usize;
        while let Some(obj) = self.retired_ring.try_pop() {
            drop(obj);
            count += 1;
        }
        count
    }

    #[inline]
    fn retire_object(&self, obj: RetiredObject) {
        if let Err(returned) = self.retired_ring.try_push(obj) {
            // Only falls back to drop if Core 0 completely failed to drain 128 retired items.
            drop(returned);
        }
    }

    /// Pop the next downsampled (`11,025 Hz`) 16-sample mono BPM analysis chunk from Core 3
    /// for off-RT [`crate::live_sampler::OffRtBpmAnalyzer`] processing on Core 0/1.
    #[inline]
    pub fn pop_bpm_analysis_chunk(&self) -> Option<[f32; BPM_BLOCK_DOWNSAMPLED_SAMPLES]> {
        self.bpm_analysis_ring.try_pop()
    }

    /// Drain up to `dst.len()` downsampled (`11,025 Hz`) mono BPM samples off-RT.
    pub fn pop_bpm_analysis_samples(&self, dst: &mut Vec<f32>, max_chunks: usize) -> usize {
        let mut total = 0usize;
        for _ in 0..max_chunks {
            let Some(chunk) = self.bpm_analysis_ring.try_pop() else {
                break;
            };
            dst.extend_from_slice(&chunk);
            total += chunk.len();
        }
        total
    }

    /// Sample rate of chunks popped from [`Self::pop_bpm_analysis_chunk`] (`11,025 Hz`).
    #[inline]
    pub const fn bpm_analysis_sample_rate_hz(&self) -> u32 {
        BPM_ANALYSIS_SAMPLE_RATE_HZ
    }

    /// Pump pending `on_main_thread()` callbacks across all hosted CLAP plugins (strictly off-RT!).
    pub fn pump_clap_main_thread_callbacks(&self) -> usize {
        self.clap_pool.pump_all_main_thread_callbacks()
    }

    /// Set Master-to-Headphones Cue mix gain (`0.0..=1.0`; `1.0` = full Master in headphones,
    /// `0.0` = isolated Cue-routed tracks only).
    #[inline]
    pub fn set_cue_mix_gain(&mut self, gain: f32) {
        self.cue_mix_gain = clean_gain(gain, 1.0);
    }

    #[inline]
    pub const fn cue_mix_gain(&self) -> f32 {
        self.cue_mix_gain
    }

    #[inline]
    fn emit_midi(&self, ev: MidiOutEvent) {
        if self.midi_out_ring.try_push(ev).is_err() {
            let _ = self.midi_out_ring.try_pop();
            let _ = self.midi_out_ring.try_push(ev);
        }
    }

    /// Emit MIDI NoteOff + CLAP `note_off` and clear `midi_poly_tracker` slots for every
    /// NoteOff cancelled by choke/mute, preventing stuck external MIDI/CLAP notes.
    fn emit_cancelled_note_offs(&mut self, count: usize) {
        let n = count.min(self.due_note_offs_scratch.len());
        for i in 0..n {
            let ev = self.due_note_offs_scratch[i];
            let ch = self.tracks[ev.rack.index()][ev.track.index()].midi_channel;
            self.emit_midi(MidiOutEvent::NoteOff {
                channel: ch,
                note: ev.note,
                sample_offset: 0,
            });
            let _ = self.clap_pool.with_slot_lockfree(
                ClapSlotBinding::TrackInstrument {
                    rack: ev.rack,
                    track: ev.track,
                },
                |rt| rt.note_off(ev.note),
            );
            let slots = &mut self.midi_poly_tracker[ev.rack.index()][ev.track.index()];
            for slot in slots.iter_mut() {
                if *slot == Some(ev.note) {
                    *slot = None;
                }
            }
        }
    }

    /// Release an evicted `NoteOffScheduler` entry immediately (voice + CLAP + MIDI +
    /// poly-tracker) so scheduler overflow never leaves stuck external MIDI/CLAP notes.
    fn release_evicted_note_off(&mut self, ev: NoteOffEvent) {
        if let Some((v_idx, seq_26)) = unpack_voice_tag(ev.voice_tag) {
            let _ = self
                .voices
                .release_voice_checked(v_idx, ev.rack, ev.track, seq_26);
        } else {
            self.voices.release_track_note(ev.rack, ev.track, ev.note);
        }
        let _ = self.clap_pool.with_slot_lockfree(
            ClapSlotBinding::TrackInstrument {
                rack: ev.rack,
                track: ev.track,
            },
            |rt| rt.note_off(ev.note),
        );
        let ch = self.tracks[ev.rack.index()][ev.track.index()].midi_channel;
        self.emit_midi(MidiOutEvent::NoteOff {
            channel: ch,
            note: ev.note,
            sample_offset: 0,
        });
        let slots = &mut self.midi_poly_tracker[ev.rack.index()][ev.track.index()];
        for slot in slots.iter_mut() {
            if *slot == Some(ev.note) {
                *slot = None;
            }
        }
    }

    #[inline]
    pub const fn last_telemetry(&self) -> &RtTelemetry {
        &self.last_telemetry
    }

    #[inline]
    pub const fn last_output(&self) -> &BlockOutput {
        &self.output
    }

    /// Return the most recently rendered 64-frame stereo block for `rack` (used by offline stem export).
    #[inline]
    pub fn last_rack_block(&self, rack: RackId) -> (&[f32; BLOCK_FRAMES], &[f32; BLOCK_FRAMES]) {
        let b = &self.last_rack_blocks[rack.index()];
        (&b.left, &b.right)
    }

    #[inline]
    pub const fn last_eq_spectrum(&self) -> &[f32; 32] {
        &self.last_eq_spectrum
    }

    #[inline]
    pub const fn last_fx_visual(&self) -> &FxVisualSnapshot {
        &self.last_fx_visual
    }

    #[inline]
    pub const fn detected_input_bpm(&self) -> Option<f32> {
        self.detected_input_bpm
    }

    #[inline]
    pub const fn active_racks_mask(&self) -> u16 {
        self.active_racks_mask
    }

    #[inline]
    pub const fn active_tracks_mask(&self, rack: RackId) -> u16 {
        self.active_tracks_mask[rack.index()]
    }

    /// Bitmask (`bit r`) of racks that are genuinely non-audible (`!is_rack_audible(r)`)
    /// AND currently sleeping (`(active_racks_mask & (1 << r)) == 0`).
    #[inline]
    pub fn muted_zero_cost_mask(&self) -> u16 {
        let mut mask = 0u16;
        for r in 0..RACK_COUNT {
            let bit = 1u16 << r;
            if (self.active_racks_mask & bit) == 0
                && !self.seq.is_rack_audible(RackId::clamped(r as u8))
            {
                mask |= bit;
            }
        }
        mask
    }

    #[inline]
    pub const fn silent_blocks(&self) -> &[u8; RACK_COUNT] {
        &self.silent_blocks
    }

    #[inline]
    pub const fn blocks_processed(&self) -> u64 {
        self.blocks_processed
    }

    #[inline]
    pub const fn sample_clock(&self) -> u64 {
        self.sample_clock
    }

    #[inline]
    pub const fn racks_processed_blocks(&self) -> u64 {
        self.racks_processed_blocks
    }

    #[inline]
    pub const fn mod_eval_count(&self) -> u64 {
        self.mod_eval_count
    }

    #[inline]
    pub const fn global_panic_count(&self) -> u64 {
        self.global_panic_count
    }

    #[inline]
    pub fn inject_fork_join_stall_us(&self, stall_us: u64) {
        self.fork_join.inject_worker_stall_us(stall_us);
    }

    #[inline]
    pub fn fork_join_stats(&self) -> ForkJoinStats {
        self.fork_join.stats()
    }

    #[inline]
    pub fn fork_join_worker_wakes(&self) -> u64 {
        self.fork_join.worker_wakes()
    }

    #[inline]
    pub fn fork_join_fallback_count(&self) -> u64 {
        self.fork_join.fallback_count()
    }

    #[inline]
    pub fn track_config(&self, rack: RackId, track: TrackId) -> &TrackAudioConfig {
        &self.tracks[rack.index()][track.index()]
    }

    #[inline]
    pub fn track_config_mut(&mut self, rack: RackId, track: TrackId) -> &mut TrackAudioConfig {
        &mut self.tracks[rack.index()][track.index()]
    }

    #[inline]
    pub fn rack_config(&self, rack: RackId) -> &RackAudioConfig {
        &self.racks[rack.index()]
    }

    #[inline]
    pub fn rack_config_mut(&mut self, rack: RackId) -> &mut RackAudioConfig {
        &mut self.racks[rack.index()]
    }

    // ========================================================================
    // Sparse Full `16x16x16` `PatternData` Accessors (`advance_block_with_patterns`)
    // ========================================================================

    #[inline]
    fn current_pattern_index(&self, rack: RackId, track: TrackId) -> usize {
        usize::from(
            self.seq
                .track(rack, track)
                .pattern_index
                .min(PatternId::MAX),
        )
    }

    /// Acquire or seed a mutable `PatternData` slot for `(rack, track, pattern)` using the
    /// pre-allocated `rt_pattern_free_pool` (`0` RT heap allocations!).
    fn ensure_pattern_slot_mut(
        &mut self,
        rack: RackId,
        track: TrackId,
        pattern_idx: usize,
        seed_from_active_mask: bool,
    ) -> Option<&mut PatternData> {
        let p = pattern_idx.min(PATTERN_COUNT - 1);
        let idx = pat3_idx(rack.index(), track.index(), p);
        if self.patterns[idx].is_none() {
            let mut boxed = self.rt_pattern_free_pool.pop()?;
            *boxed = PatternData::new();
            if seed_from_active_mask {
                let st = *self.seq.track(rack, track);
                boxed.set_length_steps(st.length_steps);
                boxed.set_swing_pct(st.swing_pct);
                for s in 0..64u8 {
                    if ((st.steps_mask >> s) & 1) != 0 {
                        boxed.set_step(StepIdx::clamped(s), StepEvent::trigger(100));
                    }
                }
            }
            self.patterns[idx] = Some(boxed);
        }
        self.patterns[idx].as_deref_mut()
    }

    /// Install a full [`PatternData`] for `(rack, track, pattern)` (`pattern` in `0..16`),
    /// retiring any replaced `Box<PatternData>` onto `retired_ring` (zero Core 3 drops!).
    pub fn set_pattern_data_for(
        &mut self,
        rack: RackId,
        track: TrackId,
        pattern: PatternId,
        data: PatternData,
    ) {
        let idx = pat3_idx(rack.index(), track.index(), pattern.index());
        if let Some(existing) = self.patterns[idx].as_deref_mut() {
            *existing = data;
        } else {
            let boxed = match self.rt_pattern_free_pool.pop() {
                Some(mut b) => {
                    *b = data;
                    b
                }
                None => Box::new(data),
            };
            if let Some(old) = self.patterns[idx].replace(boxed) {
                self.retire_object(RetiredObject::Pattern(old));
            }
        }
        if usize::from(self.seq.track(rack, track).pattern_index) == pattern.index() {
            self.seq.track_mut(rack, track).apply_pattern_meta(&data);
        }
    }

    /// Install a full [`PatternData`] for `(rack, track)`'s currently active pattern slot
    /// and synchronize `SequencerGrid` metadata.
    pub fn set_pattern_data(&mut self, rack: RackId, track: TrackId, data: PatternData) {
        let pat_id = PatternId::clamped(self.current_pattern_index(rack, track) as u8);
        self.set_pattern_data_for(rack, track, pat_id, data);
    }

    /// Inspect `(rack, track, pattern)`'s rich [`PatternData`] (`EMPTY_PATTERN_DATA` if unset).
    #[inline]
    pub fn pattern_data_for(
        &self,
        rack: RackId,
        track: TrackId,
        pattern: PatternId,
    ) -> &PatternData {
        self.patterns[pat3_idx(rack.index(), track.index(), pattern.index())]
            .as_deref()
            .unwrap_or(&EMPTY_PATTERN_DATA)
    }

    /// Inspect `(rack, track)`'s active pattern slot's rich [`PatternData`].
    #[inline]
    pub fn pattern_data(&self, rack: RackId, track: TrackId) -> &PatternData {
        let p = self.current_pattern_index(rack, track);
        self.patterns[pat3_idx(rack.index(), track.index(), p)]
            .as_deref()
            .unwrap_or(&EMPTY_PATTERN_DATA)
    }

    /// Edit a single [`StepEvent`] inside `(rack, track)`'s active pattern slot (zero RT allocs).
    pub fn set_step_event(
        &mut self,
        rack: RackId,
        track: TrackId,
        step: StepIdx,
        event: StepEvent,
    ) {
        let p = self.current_pattern_index(rack, track);
        let clean = event.sanitized();
        if let Some(pat) = self.ensure_pattern_slot_mut(rack, track, p, true) {
            pat.set_step(step, clean);
            let meta_pat = *pat;
            self.seq
                .track_mut(rack, track)
                .apply_pattern_meta(&meta_pat);
        }
    }

    // ========================================================================
    // Live CLAP 1.2 Plugin Hosting (`ClapHostPool` Integration)
    // ========================================================================

    /// Load a live [`ClapSlotRuntime`] onto a Track/Rack/Send/Master FX slot (off-RT),
    /// retiring any displaced previous runtime onto `retired_ring`.
    pub fn load_clap_fx(
        &mut self,
        target: FxSlotTarget,
        runtime: ClapSlotRuntime,
    ) -> Result<usize, AudioEngineError> {
        let (pool_idx, old_opt) = match self
            .clap_pool
            .insert_replacing(ClapSlotBinding::Fx(target), runtime)
        {
            Ok(pair) => pair,
            Err(rejected) => {
                self.retire_object(RetiredObject::ClapSlot(rejected));
                return Err(AudioEngineError::ClapPoolExhausted);
            }
        };
        if let Some(old) = old_opt {
            self.retire_object(RetiredObject::ClapSlot(old));
        }
        self.wake_fx_target(target);
        Ok(pool_idx)
    }

    /// Load a live [`ClapSlotRuntime`] Instrument onto `(rack, track)` (off-RT),
    /// retiring any displaced previous runtime onto `retired_ring`.
    pub fn load_clap_instrument(
        &mut self,
        rack: RackId,
        track: TrackId,
        runtime: ClapSlotRuntime,
    ) -> Result<usize, AudioEngineError> {
        let (pool_idx, old_opt) = match self
            .clap_pool
            .insert_replacing(ClapSlotBinding::TrackInstrument { rack, track }, runtime)
        {
            Ok(pair) => pair,
            Err(rejected) => {
                self.retire_object(RetiredObject::ClapSlot(rejected));
                return Err(AudioEngineError::ClapPoolExhausted);
            }
        };
        if let Some(old) = old_opt {
            self.retire_object(RetiredObject::ClapSlot(old));
        }
        self.wake_track(rack, track);
        Ok(pool_idx)
    }

    /// Remove a hosted CLAP FX plugin from `target` (off-RT).
    pub fn remove_clap_fx(&mut self, target: FxSlotTarget) -> Option<ClapSlotRuntime> {
        self.wake_fx_target(target);
        self.clap_pool.remove(ClapSlotBinding::Fx(target))
    }

    /// Remove a hosted CLAP Instrument plugin from `(rack, track)` (off-RT).
    pub fn remove_clap_instrument(
        &mut self,
        rack: RackId,
        track: TrackId,
    ) -> Option<ClapSlotRuntime> {
        self.wake_track(rack, track);
        self.clap_pool
            .remove(ClapSlotBinding::TrackInstrument { rack, track })
    }

    /// Transfer any auto-quarantined CLAP slots into `ledger`'s immortal `ManuallyDrop` store (off-RT).
    pub fn quarantine_faulted_clap_slots(
        &mut self,
        ledger: &mut ClapQuarantineLedger,
        budget: &MemoryBudget,
        default_footprint_bytes: usize,
    ) -> usize {
        self.clap_pool
            .sweep_quarantined(ledger, budget, default_footprint_bytes)
    }

    /// Connect a directed sidechain route `src -> dst` validated by [`SidechainGraph`] (`INV-V3-15`).
    pub fn connect_sidechain(
        &mut self,
        src: SidechainNode,
        dst: SidechainNode,
    ) -> Result<(), AudioEngineError> {
        self.sidechain.connect(src, dst)?;
        self.wake_sidechain_node(src);
        self.wake_sidechain_node(dst);
        Ok(())
    }

    /// Remove a directed sidechain route `src -> dst`.
    pub fn disconnect_sidechain(&mut self, src: SidechainNode, dst: SidechainNode) -> bool {
        let removed = self.sidechain.disconnect(src, dst);
        if removed {
            self.wake_sidechain_node(src);
            self.wake_sidechain_node(dst);
        }
        removed
    }

    #[inline]
    pub fn sidechain_graph(&self) -> &SidechainGraph {
        &self.sidechain
    }

    /// Configure one slot (`0..16`) of `(rack, track)`'s sparse 2D `ModMatrixGrid`.
    #[allow(clippy::too_many_arguments)]
    pub fn set_mod_slot(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot_idx: usize,
        source: ModSource,
        dest: ModDest,
        depth: f32,
        enabled: bool,
    ) -> bool {
        let ok = self
            .mod_matrix
            .set_slot(rack, track, slot_idx, source, dest, depth, enabled);
        if ok {
            self.wake_track(rack, track);
        }
        ok
    }

    /// Clear one slot (`0..16`) of `(rack, track)`'s `ModMatrixGrid`.
    pub fn clear_mod_slot(&mut self, rack: RackId, track: TrackId, slot_idx: usize) {
        self.mod_matrix.clear_slot(rack, track, slot_idx);
        self.wake_track(rack, track);
    }

    /// Set explicit modulation source sample values for `(rack, track)` (enables deterministic
    /// override mode so unit tests can assert exact source values alongside live LFO mode).
    #[inline]
    pub fn set_track_mod_sources(&mut self, rack: RackId, track: TrackId, inputs: ModSourcesInput) {
        if let Some(mut unit) = self.rack_parallel.units[rack.index()].borrow_mut_lockfree() {
            let lm = &mut unit.live_mods[track.index()];
            lm.manual_override = true;
            lm.manual_inputs = inputs;
        }
        self.wake_track(rack, track);
    }

    /// Update live pad aftertouch / poly-pressure (`0.0..=1.0` -> `Macro1`) WITHOUT toggling
    /// `manual_override`, keeping live LFO1, LFO2, AHDSR, Velocity, and TouchStrip active!
    #[inline]
    pub fn set_track_aftertouch(&mut self, rack: RackId, track: TrackId, pressure: f32) {
        if let Some(mut unit) = self.rack_parallel.units[rack.index()].borrow_mut_lockfree() {
            let lm = &mut unit.live_mods[track.index()];
            lm.manual_inputs.macro1 = scrub_f32(pressure).clamp(0.0, 1.0);
        }
        self.wake_track(rack, track);
    }

    /// Configure one of the two live per-track 8-shape tempo-synced `Lfo`s (`lfo_index` `0` or `1`)
    /// and switch `(rack, track)` back to live LFO/AHDSR/Velocity/TouchStrip modulation.
    #[allow(clippy::too_many_arguments)]
    pub fn set_track_lfo(
        &mut self,
        rack: RackId,
        track: TrackId,
        lfo_index: u8,
        shape: LfoShape,
        mode: LfoMode,
        rate_hz: f32,
        tempo_sync: bool,
        beats_per_cycle: f32,
    ) {
        let bpm = (self.seq.effective_bpm_x100() as f32) * 0.01;
        if let Some(mut unit) = self.rack_parallel.units[rack.index()].borrow_mut_lockfree() {
            let lm = &mut unit.live_mods[track.index()];
            lm.manual_override = false;
            let lfo = if lfo_index == 0 {
                &mut lm.lfo1
            } else {
                &mut lm.lfo2
            };
            lfo.set_shape(shape);
            lfo.set_mode(mode);
            lfo.set_rate_hz(rate_hz);
            lfo.set_tempo_sync(tempo_sync, bpm, beats_per_cycle);
        }
        self.wake_track(rack, track);
    }

    /// Inspect the last evaluated modulation deltas for `(rack, track)`.
    #[inline]
    pub fn last_mod_eval(&self, rack: RackId, track: TrackId) -> ModEvalOutput {
        self.rack_parallel.units[rack.index()]
            .borrow_mut_lockfree()
            .map(|unit| unit.last_mod_eval[track.index()])
            .unwrap_or(ModEvalOutput::ZERO)
    }

    /// Claim exclusive Prophet-6 AFS ownership (`maxActive = 1`, `256`-sample handoff fade).
    pub fn claim_prophet6(&mut self, owner: Prophet6Owner) {
        let prev = self.prophet6.owner();
        self.prophet6.claim(owner);
        self.wake_prophet6_owner(prev);
        self.wake_prophet6_owner(owner);
    }

    /// Release exclusive Prophet-6 AFS ownership back to [`Prophet6Owner::None`].
    pub fn release_prophet6(&mut self) {
        let prev = self.prophet6.owner();
        self.prophet6.release();
        self.wake_prophet6_owner(prev);
    }

    /// Toggle digital bypass on Prophet-6 AFS (never touches `GPIO5_IO05` pin `133`, `ERR-11`).
    pub fn set_prophet6_bypass(&mut self, bypassed: bool) {
        self.prophet6.set_bypass(bypassed);
        self.wake_prophet6_owner(self.prophet6.owner());
    }

    /// Set normalized physical Prophet-6 `DRIVE` pot (`0.0..=1.0` -> `1.0..=4.0` send gain).
    pub fn set_prophet6_drive(&mut self, norm: f32) {
        self.prophet6.set_drive(norm);
        self.wake_prophet6_owner(self.prophet6.owner());
    }

    /// Start live real-time hardware ping calibration on the `p6_send`/`p6_ret` streams.
    pub fn start_prophet6_ping_cal(&mut self) {
        self.prophet6.start_hardware_ping_cal();
    }

    /// Run strictly signed Prophet-6 ping calibration (`RED-01`: NEVER `abs()`).
    pub fn calibrate_prophet6_ping(
        &mut self,
        send: &[f32],
        ret: &[f32],
        max_lag: usize,
    ) -> Prophet6PingReport {
        self.prophet6.apply_ping_calibration(send, ret, max_lag)
    }

    /// Replace a [`SampleBuffer`] at `slot` without dropping the old buffer inline
    /// (retiring it onto `retired_ring` for off-RT deallocation on Core 0).
    pub fn replace_sample_buffer(
        &mut self,
        slot: u16,
        sample: SampleBuffer,
    ) -> Result<(), AudioEngineError> {
        match self.samples.replace(slot, sample) {
            Ok(Some(old)) => {
                self.retire_object(RetiredObject::Sample(old));
                self.wake_tracks_bound_to_sample(slot);
                Ok(())
            }
            Ok(None) => {
                self.wake_tracks_bound_to_sample(slot);
                Ok(())
            }
            Err(returned) => {
                self.retire_object(RetiredObject::Sample(returned));
                Err(AudioEngineError::InvalidSampleSlot)
            }
        }
    }

    /// Load a mono PCM buffer into `slot` (off-RT setup).
    pub fn load_sample_mono(&mut self, slot: u16, samples: &[f32]) -> Result<(), AudioEngineError> {
        self.replace_sample_buffer(slot, SampleBuffer::from_mono(samples))
    }

    /// Load a stereo PCM buffer into `slot` (off-RT setup).
    pub fn load_sample_stereo(
        &mut self,
        slot: u16,
        left: &[f32],
        right: &[f32],
    ) -> Result<(), AudioEngineError> {
        self.replace_sample_buffer(slot, SampleBuffer::from_stereo(left, right))
    }

    /// Convenience off-RT loader that stores a mono sample in `(rack, track)`'s canonical slot
    /// (`rack * 16 + track`) and binds that track to it.
    pub fn load_track_sample_mono(
        &mut self,
        rack: RackId,
        track: TrackId,
        samples: &[f32],
    ) -> Result<u16, AudioEngineError> {
        let slot = (rack.index() * TRACK_COUNT + track.index()) as u16;
        self.load_sample_mono(slot, samples)?;
        self.tracks[rack.index()][track.index()].sample_slot = Some(slot);
        self.wake_track(rack, track);
        Ok(slot)
    }

    /// Count total instantiated FX slots across Track, Rack, Send A/B, Master, and CLAP pools.
    pub fn active_fx_count(&self) -> u16 {
        let mut rack_count = 0usize;
        for unit_cell in self.rack_parallel.units.iter() {
            if let Some(unit) = unit_cell.borrow_mut_lockfree() {
                rack_count += unit.fx.iter().filter(|s| s.is_occupied()).count();
            }
        }
        let bus_count = rack_count
            + self.send_a_fx.iter().filter(|s| s.is_occupied()).count()
            + self.send_b_fx.iter().filter(|s| s.is_occupied()).count()
            + self.master_fx.iter().filter(|s| s.is_occupied()).count();
        (self.track_fx.active_count() + bus_count + self.clap_pool.active_count())
            .min(u16::MAX as usize) as u16
    }

    fn with_bus_fx_slot_mut<R>(
        &mut self,
        target: FxSlotTarget,
        f: impl FnOnce(&mut BusFxSlot, &DelayBufferPool) -> R,
    ) -> Result<R, AudioEngineError> {
        let delay_pool = &*self.bus_delay_pool;
        match target {
            FxSlotTarget::Track { .. } => Err(AudioEngineError::InvalidFxSlot),
            FxSlotTarget::RackBus { rack, slot } => {
                let s = slot.index();
                if s >= RACK_FX_SLOTS {
                    return Err(AudioEngineError::InvalidFxSlot);
                }
                let Some(mut unit) = self.rack_parallel.units[rack.index()].borrow_mut_lockfree()
                else {
                    return Err(AudioEngineError::FxPool(FxPoolError::LockBusy));
                };
                Ok(f(&mut unit.fx[s], delay_pool))
            }
            FxSlotTarget::SendBus { bus, slot } => {
                let s = slot.index();
                if s >= SEND_FX_SLOTS {
                    return Err(AudioEngineError::InvalidFxSlot);
                }
                match bus.get() {
                    0 => Ok(f(&mut self.send_a_fx[s], delay_pool)),
                    1 => Ok(f(&mut self.send_b_fx[s], delay_pool)),
                    _ => Err(AudioEngineError::InvalidSendBus),
                }
            }
            FxSlotTarget::Master { slot } => {
                let s = slot.index();
                if s >= MASTER_FX_SLOTS {
                    return Err(AudioEngineError::InvalidFxSlot);
                }
                Ok(f(&mut self.master_fx[s], delay_pool))
            }
        }
    }

    /// Assign a Stock or Flagship FX processor to any Track/Rack/Send/Master slot.
    pub fn assign_fx(
        &mut self,
        target: FxSlotTarget,
        kind: StockFxKind,
    ) -> Result<(), AudioEngineError> {
        if !self.governor.allows_new_heavy_fx() {
            return Err(AudioEngineError::DspBudgetGuard);
        }
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx.assign_slot(rack, track, slot.get(), kind)?;
                self.wake_track(rack, track);
                Ok(())
            }
            other => {
                self.with_bus_fx_slot_mut(other, |slot_ref, delay_pool| {
                    if let Some(old_db) = slot_ref.delay_buf_idx() {
                        delay_pool.release(old_db);
                        slot_ref.set_delay_buf_idx(None);
                    }
                    slot_ref.assign(kind);
                    if matches!(kind, StockFxKind::Delay | StockFxKind::BeatRepeat) {
                        slot_ref.set_delay_buf_idx(delay_pool.acquire());
                    }
                })?;
                if let FxSlotTarget::RackBus { rack, .. } = other {
                    self.wake_rack(rack);
                }
                Ok(())
            }
        }
    }

    /// Assign a Studio FX processor to any Track/Rack/Send/Master slot.
    pub fn assign_studio_fx(
        &mut self,
        target: FxSlotTarget,
        kind: StudioFxKind,
    ) -> Result<(), AudioEngineError> {
        if !self.governor.allows_new_heavy_fx() {
            return Err(AudioEngineError::DspBudgetGuard);
        }
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx
                    .assign_studio_slot(rack, track, slot.get(), kind)?;
                self.wake_track(rack, track);
                Ok(())
            }
            other => {
                self.with_bus_fx_slot_mut(other, |slot_ref, delay_pool| {
                    if let Some(old_db) = slot_ref.delay_buf_idx() {
                        delay_pool.release(old_db);
                        slot_ref.set_delay_buf_idx(None);
                    }
                    slot_ref.assign_studio(kind);
                    if matches!(kind, StudioFxKind::MultiDelay) {
                        slot_ref.set_delay_buf_idx(delay_pool.acquire());
                    }
                })?;
                if let FxSlotTarget::RackBus { rack, .. } = other {
                    self.wake_rack(rack);
                }
                Ok(())
            }
        }
    }

    /// Update normalized `K1..K6` parameters on a bound FX slot.
    pub fn set_fx_params(&mut self, target: FxSlotTarget, params: FxParams) -> bool {
        let ok = match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx
                    .set_slot_params(rack, track, slot.get(), params)
            }
            other => self
                .with_bus_fx_slot_mut(other, |slot_ref, _| slot_ref.set_params(params))
                .unwrap_or(false),
        };
        if ok {
            self.wake_fx_target(target);
        }
        ok
    }

    /// Configure tempo sync (`enabled`, `division`) on any FX slot.
    pub fn set_fx_tempo_sync(
        &mut self,
        target: FxSlotTarget,
        enabled: bool,
        division: TempoDivision,
    ) -> bool {
        let bpm = (self.seq.effective_bpm_x100() as f32) * 0.01;
        let phase = ((self.seq.global_tick % u64::from(PPQ)) as f32) / (PPQ as f32);
        let ok = match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx
                    .set_slot_tempo_sync(rack, track, slot.get(), enabled, division)
            }
            other => self
                .with_bus_fx_slot_mut(other, |slot_ref, _| {
                    slot_ref.set_tempo_sync(enabled, division, bpm, phase);
                    true
                })
                .unwrap_or(false),
        };
        if ok {
            self.wake_fx_target(target);
        }
        ok
    }

    /// Configure delay topology (`Digital` or `Tape`) on any FX slot.
    pub fn set_fx_delay_mode(&mut self, target: FxSlotTarget, mode: DelayMode) -> bool {
        let ok = match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx
                    .set_slot_delay_mode(rack, track, slot.get(), mode)
            }
            other => self
                .with_bus_fx_slot_mut(other, |slot_ref, _| {
                    slot_ref.set_delay_mode(mode);
                    true
                })
                .unwrap_or(false),
        };
        if ok {
            self.wake_fx_target(target);
        }
        ok
    }

    /// Configure `StudioCompFx` look-ahead time (`0.0..=2.0 ms`, up to `88` samples @ `44.1 kHz`).
    pub fn set_fx_comp_lookahead_ms(&mut self, target: FxSlotTarget, lookahead_ms: f32) -> bool {
        let ok = match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx
                    .set_slot_comp_lookahead_ms(rack, track, slot.get(), lookahead_ms)
            }
            other => self
                .with_bus_fx_slot_mut(other, |slot_ref, _| {
                    slot_ref.set_comp_lookahead_ms(lookahead_ms)
                })
                .unwrap_or(false),
        };
        if ok {
            self.wake_fx_target(target);
        }
        ok
    }

    /// Bypass or re-enable a specific FX slot without touching sibling slots.
    pub fn set_fx_bypass(&mut self, target: FxSlotTarget, bypassed: bool) -> bool {
        let ok = match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx
                    .set_slot_bypass(rack, track, slot.get(), bypassed)
            }
            other => self
                .with_bus_fx_slot_mut(other, |slot_ref, _| slot_ref.set_bypass(bypassed))
                .unwrap_or(false),
        };
        if ok {
            self.wake_fx_target(target);
        }
        ok
    }

    /// Remove a specific FX slot without touching sibling slots.
    pub fn remove_fx(&mut self, target: FxSlotTarget) -> bool {
        let ok = match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx.remove_slot(rack, track, slot.get())
            }
            other => self
                .with_bus_fx_slot_mut(other, |slot_ref, delay_pool| {
                    if let Some(old_db) = slot_ref.delay_buf_idx() {
                        delay_pool.release(old_db);
                    }
                    slot_ref.remove()
                })
                .unwrap_or(false),
        };
        if ok {
            self.wake_fx_target(target);
        }
        ok
    }

    /// Clicklessly swap two Track FX slots (`0..=2`) over a 441-sample (`10 ms`) equal-power fade.
    pub fn swap_track_fx_slots(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot_a: u8,
        slot_b: u8,
    ) -> Result<(), AudioEngineError> {
        self.track_fx
            .swap_track_fx_slots(rack, track, slot_a, slot_b)?;
        self.wake_track(rack, track);
        Ok(())
    }

    /// Query the `StockFxKind` bound to any FX slot (`Track`, `RackBus`, `SendBus`, `Master`).
    pub fn bus_fx_kind(&self, target: FxSlotTarget) -> Option<StockFxKind> {
        match self.fx_slot_kind(target) {
            Some(FxSlotKind::Stock(k)) => Some(k),
            _ => None,
        }
    }

    /// Query the `StudioFxKind` bound to any FX slot (`Track`, `RackBus`, `SendBus`, `Master`).
    pub fn bus_studio_fx_kind(&self, target: FxSlotTarget) -> Option<StudioFxKind> {
        match self.fx_slot_kind(target) {
            Some(FxSlotKind::Studio(k)) => Some(k),
            _ => None,
        }
    }

    /// Query the unified [`FxSlotKind`] (`Stock` or `Studio`) bound to any FX slot.
    pub fn fx_slot_kind(&self, target: FxSlotTarget) -> Option<FxSlotKind> {
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx.slot_processor_kind(rack, track, slot.get())
            }
            FxSlotTarget::RackBus { rack, slot } => {
                let s = slot.index();
                if s >= RACK_FX_SLOTS {
                    return None;
                }
                self.rack_parallel.units[rack.index()]
                    .borrow_mut_lockfree()
                    .and_then(|unit| unit.fx[s].processor_kind())
            }
            FxSlotTarget::SendBus { bus, slot } => {
                let s = slot.index();
                if s >= SEND_FX_SLOTS {
                    return None;
                }
                match bus.get() {
                    0 => self.send_a_fx[s].processor_kind(),
                    1 => self.send_b_fx[s].processor_kind(),
                    _ => None,
                }
            }
            FxSlotTarget::Master { slot } => {
                let s = slot.index();
                if s < MASTER_FX_SLOTS {
                    self.master_fx[s].processor_kind()
                } else {
                    None
                }
            }
        }
    }

    #[inline]
    fn wake_track(&mut self, rack: RackId, track: TrackId) {
        let r = rack.index();
        let t = track.index();
        self.active_tracks_mask[r] |= 1u16 << t;
        self.active_racks_mask |= 1u16 << r;
        self.track_silent_blocks[r][t] = 0;
        self.silent_blocks[r] = 0;
    }

    #[inline]
    fn wake_rack(&mut self, rack: RackId) {
        let r = rack.index();
        self.active_tracks_mask[r] = 0xFFFF;
        self.active_racks_mask |= 1u16 << r;
        self.track_silent_blocks[r] = [0; TRACK_COUNT];
        self.silent_blocks[r] = 0;
    }

    #[inline]
    fn wake_fx_target(&mut self, target: FxSlotTarget) {
        match target {
            FxSlotTarget::Track { rack, track, .. } => self.wake_track(rack, track),
            FxSlotTarget::RackBus { rack, .. } => self.wake_rack(rack),
            FxSlotTarget::SendBus { .. } | FxSlotTarget::Master { .. } => {}
        }
    }

    #[inline]
    fn wake_sidechain_node(&mut self, node: SidechainNode) {
        match node {
            SidechainNode::Track { rack, track } => self.wake_track(rack, track),
            SidechainNode::Rack(rack) => self.wake_rack(rack),
            SidechainNode::Send(_) | SidechainNode::Master => {}
        }
    }

    #[inline]
    fn wake_prophet6_owner(&mut self, owner: Prophet6Owner) {
        match owner {
            Prophet6Owner::Track(r, t) => self.wake_track(r, t),
            Prophet6Owner::Rack(r) => self.wake_rack(r),
            Prophet6Owner::Master | Prophet6Owner::None => {}
        }
    }

    #[inline]
    fn wake_tracks_bound_to_sample(&mut self, slot: u16) {
        for r in 0..RACK_COUNT {
            for t in 0..TRACK_COUNT {
                if self.tracks[r][t].sample_slot == Some(slot) {
                    self.wake_track(RackId::clamped(r as u8), TrackId::clamped(t as u8));
                }
            }
        }
    }

    #[inline]
    fn all_rack_bus_fx_sleeping(&self, r: usize) -> bool {
        let Some(unit) = self.rack_parallel.units[r].borrow_mut_lockfree() else {
            return false;
        };
        for s in 0..RACK_FX_SLOTS {
            if !unit.fx[s].tail_state().is_sleeping() {
                return false;
            }
        }
        true
    }

    #[inline]
    fn rack_audibility_mask(&self) -> u16 {
        let mut mask = 0u16;
        for r in 0..RACK_COUNT {
            if self.seq.is_rack_audible(RackId::clamped(r as u8)) {
                mask |= 1u16 << r;
            }
        }
        mask
    }

    fn sync_rack_audibility_transitions(&mut self, before_mask: u16, after_mask: u16) {
        let turned_on = after_mask & !before_mask;
        let turned_off = before_mask & !after_mask;
        for r in 0..RACK_COUNT {
            let bit = 1u16 << r;
            let rack = RackId::clamped(r as u8);
            if (turned_on & bit) != 0 {
                self.wake_rack(rack);
            } else if (turned_off & bit) != 0 {
                self.voices.fade_out_rack(rack);
                let cancelled = self
                    .note_off_scheduler
                    .cancel_rack(rack, &mut self.due_note_offs_scratch);
                self.emit_cancelled_note_offs(cancelled);
            }
        }
    }

    fn reset_all_fx_and_tails(&mut self) {
        self.track_fx.reset_all_tails();
        for unit_cell in self.rack_parallel.units.iter() {
            if let Some(mut unit) = unit_cell.borrow_mut_lockfree() {
                for slot in unit.fx.iter_mut() {
                    slot.reset();
                }
                unit.last_eq_spectrum = None;
                unit.scratch_active = false;
                unit.scratch.reset();
            }
        }
        for s in &mut self.send_a_fx {
            s.reset();
        }
        for s in &mut self.send_b_fx {
            s.reset();
        }
        for s in &mut self.master_fx {
            s.reset();
        }
        self.bus_delay_pool.reset_all();
        self.last_eq_spectrum.fill(0.0);
        self.last_fx_visual = FxVisualSnapshot::empty();
    }

    /// Reset transient voices, dying tails, FX tails, sidechain taps, and MIDI poly tracking
    /// between offline stem render passes so every stem starts deterministic (off-RT only).
    /// Restore the live `sample_clock` / `blocks_processed` counters snapshotted before an
    /// offline bounce so deterministic rendering never perturbs the live transport counters.
    pub(crate) fn restore_offline_render_clocks(
        &mut self,
        sample_clock: u64,
        blocks_processed: u64,
    ) {
        self.sample_clock = sample_clock;
        self.blocks_processed = blocks_processed;
    }

    pub(crate) fn reset_offline_render_state(&mut self) {
        self.voices.reset_all_voices();
        self.reset_all_fx_and_tails();
        let n_off = self
            .note_off_scheduler
            .drain_all(&mut self.due_note_offs_scratch);
        self.emit_cancelled_note_offs(n_off);
        self.midi_poly_tracker = [[[None; 4]; TRACK_COUNT]; RACK_COUNT];
        self.trigger_scratch.fill(SeqTrigger::empty());
        self.suppress_triggers_this_block = false;
        for tap in self.prev_sidechain_taps.iter_mut() {
            *tap = Block64Stereo::silent();
        }
        for tap in self.next_sidechain_taps.iter_mut() {
            *tap = Block64Stereo::silent();
        }
        for tap in self.prev_sidechain_taps_pre.iter_mut() {
            *tap = Block64Stereo::silent();
        }
        for tap in self.next_sidechain_taps_pre.iter_mut() {
            *tap = Block64Stereo::silent();
        }
        for tap in self.prev_sidechain_taps_postinsert.iter_mut() {
            *tap = Block64Stereo::silent();
        }
        for tap in self.next_sidechain_taps_postinsert.iter_mut() {
            *tap = Block64Stereo::silent();
        }
        for block in self.last_rack_blocks.iter_mut() {
            *block = Block64Stereo::silent();
        }
        for unit_cell in self.rack_parallel.units.iter() {
            if let Some(mut unit) = unit_cell.borrow_mut_lockfree() {
                unit.live_mods = core::array::from_fn(|_| TrackLiveModState::new());
                unit.last_mod_eval = [ModEvalOutput::ZERO; TRACK_COUNT];
                unit.track_l.fill(0.0);
                unit.track_r.fill(0.0);
                unit.mod_evals_this_block = 0;
            }
        }
        for lane in self.motion_lanes.iter_mut() {
            *lane = MotionLaneState::new();
        }
        self.sample_clock = 0;
        self.blocks_processed = 0;
        self.racks_processed_blocks = 0;
        self.mod_eval_count = 0;
        self.governor.reset();
    }

    fn execute_global_panic(&mut self) {
        self.seq.stop();
        self.seq.arm_mute.cancel();
        let n_off = self
            .note_off_scheduler
            .drain_all(&mut self.due_note_offs_scratch);
        self.emit_cancelled_note_offs(n_off);
        for r in 0..RACK_COUNT {
            let rack = RackId::clamped(r as u8);
            for t in 0..TRACK_COUNT {
                let track = TrackId::clamped(t as u8);
                self.seq.track_mut(rack, track).queued_pattern = None;
                let _ = self.clap_pool.with_slot_lockfree(
                    ClapSlotBinding::TrackInstrument { rack, track },
                    ClapSlotRuntime::reset,
                );
            }
        }
        self.voices.panic_fade_all();
        self.midi_poly_tracker = [[[None; 4]; TRACK_COUNT]; RACK_COUNT];
        self.reset_all_fx_and_tails();
        self.trigger_scratch.fill(SeqTrigger::empty());
        self.suppress_triggers_this_block = true;
        self.global_panic_count = self.global_panic_count.saturating_add(1);
        self.emit_midi(MidiOutEvent::Stop);
    }

    fn fill_sidechain_key(&mut self, dst: SidechainNode) -> bool {
        if self.sidechain.edge_count() == 0 {
            return false;
        }
        let n = self
            .sidechain
            .sources_for(dst, &mut self.sc_sources_scratch);
        if n == 0 {
            return false;
        }
        self.sc_l.fill(0.0);
        self.sc_r.fill(0.0);
        for i in 0..n {
            let src = self.sc_sources_scratch[i];
            let tap_point = self.sidechain.tap_for(src, dst);
            let taps = match tap_point {
                sp16_dsp::SidechainTapPoint::PreFader => &self.prev_sidechain_taps_pre,
                sp16_dsp::SidechainTapPoint::PostInsert => &self.prev_sidechain_taps_postinsert,
                sp16_dsp::SidechainTapPoint::PostFader => &self.prev_sidechain_taps,
            };
            let tap = &taps[src.index()];
            mix_add_gain(&mut self.sc_l, &tap.left, 1.0);
            mix_add_gain(&mut self.sc_r, &tap.right, 1.0);
        }
        let _ = scrub_stereo_block(&mut self.sc_l, &mut self.sc_r);
        true
    }

    /// Trigger a voice on `(rack, track)` immediately using its full `TrackAudioConfig`
    /// (including 64-slice `SliceRegion`, `SamplerQuality`, `StretchMode`, CLAP Instrument,
    /// live LFO retrigger, and `MidiOutEvent::NoteOn`).
    pub fn trigger_track_voice(
        &mut self,
        rack: RackId,
        track: TrackId,
        velocity: u8,
        pitch_offset_semitones: i8,
        sample_offset: u16,
    ) -> Option<VoiceAllocation> {
        let cfg = self.tracks[rack.index()][track.index()];
        let vel_u8 = velocity.clamp(1, 127);
        let vel = f32::from(vel_u8) / 127.0;
        let midi_note =
            (i16::from(cfg.midi_base_note) + i16::from(pitch_offset_semitones)).clamp(0, 127) as u8;

        self.wake_track(rack, track);

        // Update track's live ModSource::Velocity & trigger Trigger/OneShot LFOs.
        if let Some(mut unit) = self.rack_parallel.units[rack.index()].borrow_mut_lockfree() {
            let lm = &mut unit.live_mods[track.index()];
            lm.last_velocity = vel;
            lm.lfo1.trigger();
            lm.lfo2.trigger();
        }

        // Forward note-on to a hosted Track CLAP Instrument if present.
        let _ = self
            .clap_pool
            .with_slot_lockfree(ClapSlotBinding::TrackInstrument { rack, track }, |rt| {
                rt.note_on(midi_note, vel)
            });

        // Enforce 4-note polyphony for MIDI / AS-1 tracks: steal oldest note if at cap.
        let track_slots = &mut self.midi_poly_tracker[rack.index()][track.index()];
        let mut stolen: Option<u8> = None;
        if track_slots.iter().all(|s| s.is_some()) {
            stolen = track_slots[0];
            track_slots[0] = track_slots[1];
            track_slots[1] = track_slots[2];
            track_slots[2] = track_slots[3];
            track_slots[3] = Some(midi_note);
        } else if let Some(idx) = track_slots.iter().position(|s| s.is_none()) {
            track_slots[idx] = Some(midi_note);
        }
        if let Some(note) = stolen {
            self.emit_midi(MidiOutEvent::NoteOff {
                channel: cfg.midi_channel,
                note,
                sample_offset: 0,
            });
        }

        // Emit MIDI NoteOn onto lock-free MIDI out ring.
        self.emit_midi(MidiOutEvent::NoteOn {
            channel: cfg.midi_channel,
            note: midi_note,
            velocity: vel_u8,
            sample_offset,
        });

        // Cancel pending note-offs for choked peers in the same rack & choke group.
        if cfg.choke_group > 0 {
            let cancelled = self.note_off_scheduler.cancel_choke_group(
                rack,
                track,
                cfg.choke_group,
                &mut self.due_note_offs_scratch,
            );
            self.emit_cancelled_note_offs(cancelled);
        }

        let sample_resolved = cfg.sample_slot.and_then(|slot| {
            self.samples
                .get(slot)
                .filter(|b| !b.is_empty())
                .map(|b| (slot, b))
        });
        let Some((sample_slot, sample_buf)) = sample_resolved else {
            if cfg.choke_group > 0 {
                let _ = self.voices.choke_group_in_rack(rack, cfg.choke_group);
            }
            return None;
        };
        let sample_len = sample_buf.len();

        let pitch = cfg.pitch_semitones + f32::from(pitch_offset_semitones);
        let seq_ref = &self.seq;

        let alloc = self.voices.trigger_voice_with_sample(
            VoiceRegionTriggerParams {
                base: VoiceTriggerParams {
                    rack,
                    track,
                    sample_slot,
                    sample_len,
                    playback_mode: cfg.playback_mode,
                    velocity: vel,
                    pitch_semitones: pitch,
                    fine_cents: cfg.fine_cents,
                    choke_group: cfg.choke_group,
                    env_params: cfg.env_params,
                    filter_mode: cfg.filter_mode,
                    filter_cutoff_hz: cfg.filter_cutoff_hz,
                    filter_resonance: cfg.filter_resonance,
                    sample_offset,
                },
                region: cfg.slice_region,
                quality: cfg.sampler_quality,
                stretch_mode: cfg.stretch_mode,
                time_stretch_ratio: cfg.time_stretch_ratio,
                midi_note,
            },
            sample_buf,
            |vr, vt| !seq_ref.is_rack_audible(vr) || !seq_ref.is_track_audible(vr, vt),
        );
        Some(alloc)
    }

    /// Apply P-locks (6 params) & active motion lanes from a `SeqTrigger` onto `(rack, track)`.
    ///
    /// Mapping:
    /// - `plock[0]` -> track gain (`0.0..=2.0`)
    /// - `plock[1]` -> track pan (`-1.0..=1.0`)
    /// - `plock[2]` -> filter cutoff Hz (`20.0..=20000.0`)
    /// - `plock[3]` -> filter resonance (`0.0..=0.98`)
    /// - `plock[4]` -> Send A (`0.0..=1.0`)
    /// - `plock[5]` -> Send B (`0.0..=1.0`)
    ///
    /// Motion lanes (`0..=5`) map to cutoff (log), resonance, gain, pan, send A, send B and are
    /// linearly interpolated across one sequencer step in [`Self::advance_motion_smoothing`].
    fn apply_step_plocks_and_motion(&mut self, trig: &SeqTrigger) {
        let r = trig.rack.index();
        let t = trig.track.index();
        if trig.plock_mask != 0 || trig.motion_values.iter().any(|&v| v > 0) {
            self.wake_track(trig.rack, trig.track);
        }
        let cfg = &mut self.tracks[r][t];
        let mask = trig.plock_mask;
        if mask != 0 {
            if (mask & (1 << 0)) != 0 {
                let v = scrub_f32(trig.plock_values[0]).clamp(0.0, 1.0);
                cfg.gain = clean_gain(v * 2.0, 2.0);
            }
            if (mask & (1 << 1)) != 0 {
                let v = scrub_f32(trig.plock_values[1]).clamp(0.0, 1.0);
                cfg.pan = clean_pan(v * 2.0 - 1.0);
            }
            if (mask & (1 << 2)) != 0 {
                let v = scrub_f32(trig.plock_values[2]).clamp(0.0, 1.0);
                cfg.filter_cutoff_hz = (20.0 * 1000.0_f32.powf(v)).clamp(20.0, 20_000.0);
            }
            if (mask & (1 << 3)) != 0 {
                let v = scrub_f32(trig.plock_values[3]).clamp(0.0, 1.0);
                cfg.filter_resonance = (v * 0.98).clamp(0.0, 0.98);
            }
            if (mask & (1 << 4)) != 0 {
                let v = scrub_f32(trig.plock_values[4]).clamp(0.0, 1.0);
                cfg.send_a = clean_gain(v, 1.0);
            }
            if (mask & (1 << 5)) != 0 {
                let v = scrub_f32(trig.plock_values[5]).clamp(0.0, 1.0);
                cfg.send_b = clean_gain(v, 1.0);
            }
        }
        let step_div = self
            .seq
            .track(trig.rack, trig.track)
            .effective_step_div()
            .clamp(1, i64::from(u16::MAX)) as u16;
        let ramp_samples =
            gate_ticks_to_samples(step_div, self.seq.effective_bpm_x100(), SAMPLE_RATE_HZ)
                .clamp(1, u64::from(u32::MAX)) as u32;
        let state = &mut self.motion_lanes[r * TRACK_COUNT + t];
        for lane in 0..MOTION_LANE_COUNT {
            let val = trig.motion_values[lane];
            if val == 0 {
                continue;
            }
            let bit = 1u8 << lane;
            if (state.active_mask & bit) == 0 {
                state.current[lane] = current_motion_lane_norm(cfg, lane);
            }
            let target = (f32::from(val) / 255.0).clamp(0.0, 1.0);
            state.from[lane] = state.current[lane];
            state.target[lane] = target;
            state.total[lane] = ramp_samples;
            state.remaining[lane] = ramp_samples;
            state.active_mask |= bit;
            apply_motion_lane_norm(cfg, lane, target);
        }
        // Emit non-zero motion lanes as MIDI CCs (CC 20..25) for external hardware/DAW sync.
        let ch = cfg.midi_channel;
        for (lane, &val) in trig.motion_values.iter().enumerate() {
            if val > 0 {
                self.emit_midi(MidiOutEvent::ControlChange {
                    channel: ch,
                    cc: 20 + (lane as u8),
                    value: (val >> 1).min(127),
                    sample_offset: trig.sample_offset,
                });
            }
        }
    }

    /// Deterministically advances all active motion-lane interpolators by one audio block.
    /// Fixed-size arrays only (`0` heap allocations on RT).
    fn advance_motion_smoothing(&mut self) {
        for r in 0..RACK_COUNT {
            for t in 0..TRACK_COUNT {
                let state = &mut self.motion_lanes[r * TRACK_COUNT + t];
                if state.active_mask == 0 {
                    continue;
                }
                let cfg = &mut self.tracks[r][t];
                for lane in 0..MOTION_LANE_COUNT {
                    let bit = 1u8 << lane;
                    if (state.active_mask & bit) == 0 {
                        continue;
                    }
                    if state.remaining[lane] == 0 {
                        state.active_mask &= !bit;
                        continue;
                    }
                    let advance = (BLOCK_FRAMES as u32).min(state.remaining[lane]);
                    state.remaining[lane] = state.remaining[lane].saturating_sub(advance);
                    let total = state.total[lane].max(1) as f32;
                    let progress = 1.0 - (state.remaining[lane] as f32 / total);
                    let value =
                        state.from[lane] + (state.target[lane] - state.from[lane]) * progress;
                    state.current[lane] = scrub_f32(value).clamp(0.0, 1.0);
                    apply_motion_lane_norm(cfg, lane, state.current[lane]);
                    if state.remaining[lane] == 0 {
                        state.active_mask &= !bit;
                    }
                }
            }
        }
    }

    /// Sums gate duration of consecutive `StepKind::Tie` steps immediately after `trig`.
    fn tie_sustain_lookahead_samples(&self, trig: &SeqTrigger, bpm_x100: u32) -> u64 {
        let step_div = self
            .seq
            .track(trig.rack, trig.track)
            .effective_step_div()
            .clamp(1, i64::from(u16::MAX)) as u16;
        let step_samples = gate_ticks_to_samples(step_div, bpm_x100, SAMPLE_RATE_HZ).max(1);
        let pat = self.pattern_data_for(trig.rack, trig.track, trig.pattern);
        let len = usize::from(pat.clamped_length()).max(1);
        let cur = trig.step.index();
        let mut last_tie_end = 0u64;
        for offset in 1..=len {
            let idx = (cur + offset) % len;
            let ev = pat.steps[idx];
            if !ev.effective_kind().is_tie() {
                break;
            }
            if ev.condition != TrigCondition::Always || ev.clamped_probability() < 100 {
                break;
            }
            let tie_gate = if ev.gate_ticks > 0 {
                ev.gate_ticks
            } else {
                step_div
            };
            let tie_samples = gate_ticks_to_samples(tie_gate, bpm_x100, SAMPLE_RATE_HZ).max(1);
            let tie_start = (offset as u64).saturating_mul(step_samples);
            last_tie_end = last_tie_end.max(tie_start.saturating_add(tie_samples));
        }
        last_tie_end
    }

    /// Apply a single [`RtCommand`] immediately on the RT thread (zero allocations).
    /// Syncs Song Arranger sections from off-RT control queue while preserving live Song
    /// playback continuity: keeps `playing`, `current_section`, `current_bar` (clamped to the
    /// updated section bounds) and reapplies the active rack mask, patterns and BPM override.
    pub fn sync_arranger_sections(&mut self, sections: &[ArrangerRtSection]) {
        let before = self.rack_audibility_mask();
        let pre_song_state = if self.seq.arranger.has_saved_pre_song_state {
            Some((
                self.seq.arranger.pre_song_racks_mask,
                self.seq.arranger.pre_song_bpm_x100,
            ))
        } else {
            None
        };
        if sections.is_empty() {
            self.seq.arranger.clear_sections();
            if let Some((pre_song_racks_mask, pre_song_bpm_x100)) = pre_song_state {
                self.seq.rack_muted_mask = !pre_song_racks_mask;
                self.seq.bpm_x100 = pre_song_bpm_x100;
            }
            self.seq.arranger.has_saved_pre_song_state = false;
        } else if self.seq.arranger.replace_sections(sections) {
            let patterns_ref = &self.patterns;
            self.seq.reapply_current_arranger_section(|r, t, p| {
                let p_idx = usize::from(p.min(PatternId::MAX));
                patterns_ref[pat3_idx(r.index(), t.index(), p_idx)].as_deref()
            });
        }
        let after = self.rack_audibility_mask();
        self.sync_rack_audibility_transitions(before, after);
    }

    pub fn apply_command(&mut self, cmd: RtCommand) {
        match cmd {
            RtCommand::Play => {
                self.seq.reset_transport();
                self.seq.play();
                let beats_16th = ((self.seq.global_tick / (u64::from(PPQ) / 4)) & 0x3FFF) as u16;
                self.emit_midi(MidiOutEvent::SongPositionPointer { beats_16th });
                self.emit_midi(MidiOutEvent::Start);
            }
            RtCommand::Continue => {
                if !self.seq.playing {
                    self.seq.play();
                }
                self.emit_midi(MidiOutEvent::Continue);
            }
            RtCommand::Stop => {
                self.seq.stop();
                self.seq.reset_transport();
                let n_off = self
                    .note_off_scheduler
                    .drain_all(&mut self.due_note_offs_scratch);
                self.emit_cancelled_note_offs(n_off);
                for r in 0..RACK_COUNT {
                    self.voices.fade_out_rack(RackId::clamped(r as u8));
                }
                self.emit_midi(MidiOutEvent::Stop);
            }
            RtCommand::SetSongPosition { beats_16th } => {
                let ticks = u64::from(beats_16th.min(0x3FFF)) * (u64::from(PPQ) / 4);
                let was_playing = self.seq.playing;
                self.seq.reset_transport();
                self.seq.global_tick = ticks;
                self.seq.playing = was_playing;
            }
            RtCommand::SetBpmX100(bpm) => self.seq.set_bpm_x100(bpm),
            RtCommand::Panic => {
                self.seq.stop();
                self.voices.panic_fade_all();
                self.reset_all_fx_and_tails();
                let n_off = self
                    .note_off_scheduler
                    .drain_all(&mut self.due_note_offs_scratch);
                self.emit_cancelled_note_offs(n_off);
                self.emit_midi(MidiOutEvent::Stop);
            }
            RtCommand::GlobalPanic => {
                self.execute_global_panic();
            }
            RtCommand::SetFocusedRack(rack) => {
                self.focused_rack = rack;
            }
            RtCommand::SetFocusedFxTarget(target) => {
                self.focused_fx_target = target;
            }
            RtCommand::TriggerTrack {
                rack,
                track,
                velocity,
                pitch_semitones,
                sample_offset,
            } => {
                if !self.suppress_triggers_this_block {
                    let _ = self.trigger_track_voice(
                        rack,
                        track,
                        velocity,
                        pitch_semitones,
                        sample_offset,
                    );
                }
            }
            RtCommand::ReleaseTrack { rack, track } => {
                self.wake_track(rack, track);
                self.voices.release_track(rack, track);
                let cfg = self.tracks[rack.index()][track.index()];
                let mut notes = [0u8; 4];
                let mut note_count = 0usize;
                {
                    let slots = &mut self.midi_poly_tracker[rack.index()][track.index()];
                    for slot in slots.iter_mut() {
                        if let Some(note) = slot.take() {
                            if !notes[..note_count].contains(&note) && note_count < notes.len() {
                                notes[note_count] = note;
                                note_count += 1;
                            }
                        }
                    }
                }
                if note_count == 0 {
                    notes[0] = cfg.midi_base_note;
                    note_count = 1;
                }
                for &note in &notes[..note_count] {
                    let _ = self.clap_pool.with_slot_lockfree(
                        ClapSlotBinding::TrackInstrument { rack, track },
                        |rt| rt.note_off(note),
                    );
                    self.emit_midi(MidiOutEvent::NoteOff {
                        channel: cfg.midi_channel,
                        note,
                        sample_offset: 0,
                    });
                }
            }
            RtCommand::SetTrackGain { rack, track, gain } => {
                self.tracks[rack.index()][track.index()].gain = clean_gain(gain, 2.0);
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackPan { rack, track, pan } => {
                self.tracks[rack.index()][track.index()].pan = clean_pan(pan);
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackMute { rack, track, muted } => {
                self.seq.set_track_muted(rack, track, muted);
                self.wake_track(rack, track);
                if muted {
                    self.voices.fade_out_track(rack, track);
                    let cancelled = self.note_off_scheduler.cancel_track(
                        rack,
                        track,
                        &mut self.due_note_offs_scratch,
                    );
                    self.emit_cancelled_note_offs(cancelled);
                }
            }
            RtCommand::SetTrackSolo { rack, track, solo } => {
                self.seq.set_track_solo(rack, track, solo);
                self.wake_rack(rack);
            }
            RtCommand::SetTrackChokeGroup { rack, track, group } => {
                let g = group.min(MAX_CHOKE_GROUP);
                self.tracks[rack.index()][track.index()].choke_group = g;
                self.seq.set_track_choke_group(rack, track, g);
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackSends {
                rack,
                track,
                send_a,
                send_b,
            } => {
                let cfg = &mut self.tracks[rack.index()][track.index()];
                cfg.send_a = clean_gain(send_a, 1.0);
                cfg.send_b = clean_gain(send_b, 1.0);
                self.wake_track(rack, track);
            }
            RtCommand::SetSendPrePost {
                send_a_post,
                send_b_post,
            } => {
                self.send_a_post = send_a_post;
                self.send_b_post = send_b_post;
            }
            RtCommand::SetTrackOutputRoute { rack, track, route } => {
                self.router.set_route(rack, track, route);
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackEnv {
                rack,
                track,
                params,
            } => {
                self.tracks[rack.index()][track.index()].env_params = params;
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackFilter {
                rack,
                track,
                mode,
                cutoff_hz,
                resonance,
            } => {
                let cutoff = scrub_f32(cutoff_hz).clamp(20.0, 20_000.0);
                let res = scrub_f32(resonance).clamp(0.0, 0.98);
                let cfg = &mut self.tracks[rack.index()][track.index()];
                cfg.filter_mode = mode;
                cfg.filter_cutoff_hz = cutoff;
                cfg.filter_resonance = res;
                // Propagate live filter sweep immediately to all currently sounding voices!
                self.voices
                    .update_track_filter(rack, track, mode, cutoff, res);
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackPlaybackMode { rack, track, mode } => {
                self.tracks[rack.index()][track.index()].playback_mode = mode;
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackPitch {
                rack,
                track,
                semitones,
                fine_cents,
            } => {
                let st = scrub_f32(semitones).clamp(-48.0, 48.0);
                let fc = scrub_f32(fine_cents).clamp(-100.0, 100.0);
                let cfg = &mut self.tracks[rack.index()][track.index()];
                cfg.pitch_semitones = st;
                cfg.fine_cents = fc;
                // Propagate live pitch sweep immediately to all currently sounding voices!
                self.voices.update_track_pitch(rack, track, st, fc);
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackSampleSlot {
                rack,
                track,
                sample_slot,
            } => {
                self.tracks[rack.index()][track.index()].sample_slot = sample_slot;
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackRegion {
                rack,
                track,
                region,
            } => {
                self.tracks[rack.index()][track.index()].slice_region = region;
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackSamplerQuality {
                rack,
                track,
                quality,
            } => {
                self.tracks[rack.index()][track.index()].sampler_quality = quality;
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackStretch {
                rack,
                track,
                mode,
                ratio,
            } => {
                let cfg = &mut self.tracks[rack.index()][track.index()];
                cfg.stretch_mode = mode;
                cfg.time_stretch_ratio = scrub_f32(ratio).clamp(0.25, 4.0);
                self.wake_track(rack, track);
            }
            RtCommand::SetTrackLfo {
                rack,
                track,
                lfo_index,
                shape,
                mode,
                rate_hz,
                tempo_sync,
                beats_per_cycle,
            } => {
                self.set_track_lfo(
                    rack,
                    track,
                    lfo_index,
                    shape,
                    mode,
                    rate_hz,
                    tempo_sync,
                    beats_per_cycle,
                );
            }
            RtCommand::SetTrackTouchStrip { rack, track, value } => {
                if let Some(mut unit) = self.rack_parallel.units[rack.index()].borrow_mut_lockfree()
                {
                    unit.live_mods[track.index()].touch_strip = scrub_f32(value).clamp(-1.0, 1.0);
                }
                self.wake_track(rack, track);
            }
            RtCommand::ScratchTouchDown {
                rack,
                track,
                norm_pos,
            } => {
                let cfg = self.tracks[rack.index()][track.index()];
                if let Some(slot) = cfg.sample_slot {
                    if let Some(buf) = self.samples.get(slot) {
                        let (s, e, _) =
                            cfg.slice_region
                                .clamp_to_len(buf.len())
                                .unwrap_or((0, buf.len(), 0));
                        if let Some(mut unit) =
                            self.rack_parallel.units[rack.index()].borrow_mut_lockfree()
                        {
                            unit.scratch.set_region(s, e, true);
                            unit.scratch.touch_down(norm_pos);
                            unit.scratch_track = Some(track.get());
                            unit.scratch_active = true;
                        }
                        self.wake_track(rack, track);
                    }
                }
            }
            RtCommand::ScratchTouchMove {
                rack,
                track,
                norm_pos,
            } => {
                if let Some(mut unit) = self.rack_parallel.units[rack.index()].borrow_mut_lockfree()
                {
                    if unit.scratch_track == Some(track.get()) {
                        unit.scratch.touch_move(norm_pos, BLOCK_FRAMES as f32);
                    }
                }
                self.wake_track(rack, track);
            }
            RtCommand::ScratchTouchRelease { rack, track } => {
                if let Some(mut unit) = self.rack_parallel.units[rack.index()].borrow_mut_lockfree()
                {
                    if unit.scratch_track == Some(track.get()) {
                        unit.scratch.touch_release();
                        unit.scratch_active = false;
                    }
                }
                self.wake_track(rack, track);
            }
            RtCommand::SetRackGain { rack, gain } => {
                self.racks[rack.index()].gain = clean_gain(gain, 2.0);
                self.wake_rack(rack);
            }
            RtCommand::SetRackPan { rack, pan } => {
                self.racks[rack.index()].pan = clean_pan(pan);
                self.wake_rack(rack);
            }
            RtCommand::SetRackMute { rack, muted } => {
                let before = self.rack_audibility_mask();
                self.seq.set_rack_muted(rack, muted);
                let after = self.rack_audibility_mask();
                self.sync_rack_audibility_transitions(before, after);
            }
            RtCommand::SetRackSolo { rack, solo } => {
                let before = self.rack_audibility_mask();
                self.seq.set_rack_solo(rack, solo);
                let after = self.rack_audibility_mask();
                self.sync_rack_audibility_transitions(before, after);
            }
            RtCommand::SetRackSends {
                rack,
                send_a,
                send_b,
            } => {
                let cfg = &mut self.racks[rack.index()];
                cfg.send_a = clean_gain(send_a, 1.0);
                cfg.send_b = clean_gain(send_b, 1.0);
                self.wake_rack(rack);
            }
            RtCommand::AssignFx { target, kind } => {
                let _ = self.assign_fx(target, kind);
            }
            RtCommand::AssignStudioFx { target, kind } => {
                let _ = self.assign_studio_fx(target, kind);
            }
            RtCommand::SetFxParams { target, params } => {
                let _ = self.set_fx_params(target, params);
            }
            RtCommand::SetFxTempoSync {
                target,
                enabled,
                division,
            } => {
                let _ = self.set_fx_tempo_sync(target, enabled, division);
            }
            RtCommand::SetFxDelayMode { target, mode } => {
                let _ = self.set_fx_delay_mode(target, mode);
            }
            RtCommand::SetFxCompLookaheadMs {
                target,
                lookahead_ms,
            } => {
                let _ = self.set_fx_comp_lookahead_ms(target, lookahead_ms);
            }
            RtCommand::SetFxBypass { target, bypassed } => {
                let _ = self.set_fx_bypass(target, bypassed);
            }
            RtCommand::RemoveFx { target } => {
                let _ = self.remove_fx(target);
            }
            RtCommand::SwapTrackFxSlots {
                rack,
                track,
                slot_a,
                slot_b,
            } => {
                let _ = self.swap_track_fx_slots(rack, track, slot_a, slot_b);
            }
            RtCommand::SetClapParam {
                target,
                knob,
                value,
            } => {
                let _ = self
                    .clap_pool
                    .set_param(ClapSlotBinding::Fx(target), knob, value);
                self.wake_fx_target(target);
            }
            RtCommand::SetClapParams { target, values } => {
                let _ = self
                    .clap_pool
                    .set_params(ClapSlotBinding::Fx(target), values);
                self.wake_fx_target(target);
            }
            RtCommand::SetClapBypass { target, bypassed } => {
                let _ = self
                    .clap_pool
                    .set_bypass(ClapSlotBinding::Fx(target), bypassed);
                self.wake_fx_target(target);
            }
            RtCommand::SetClapInstrumentParam {
                rack,
                track,
                knob,
                value,
            } => {
                let _ = self.clap_pool.set_param(
                    ClapSlotBinding::TrackInstrument { rack, track },
                    knob,
                    value,
                );
                self.wake_track(rack, track);
            }
            RtCommand::SetClapInstrumentBypass {
                rack,
                track,
                bypassed,
            } => {
                let _ = self
                    .clap_pool
                    .set_bypass(ClapSlotBinding::TrackInstrument { rack, track }, bypassed);
                self.wake_track(rack, track);
            }
            RtCommand::ConnectSidechain { src, dst } => {
                let _ = self.connect_sidechain(src, dst);
            }
            RtCommand::DisconnectSidechain { src, dst } => {
                let _ = self.disconnect_sidechain(src, dst);
            }
            RtCommand::SetModSlot {
                rack,
                track,
                slot_idx,
                source,
                dest,
                depth,
                enabled,
            } => {
                let _ = self.set_mod_slot(
                    rack,
                    track,
                    usize::from(slot_idx),
                    source,
                    dest,
                    depth,
                    enabled,
                );
            }
            RtCommand::ClearModSlot {
                rack,
                track,
                slot_idx,
            } => {
                self.clear_mod_slot(rack, track, usize::from(slot_idx));
            }
            RtCommand::SetTrackModSources {
                rack,
                track,
                inputs,
            } => {
                self.set_track_mod_sources(rack, track, inputs);
            }
            RtCommand::SetTrackAftertouch {
                rack,
                track,
                pressure,
            } => {
                self.set_track_aftertouch(rack, track, pressure);
            }
            RtCommand::ClaimProphet6(owner) => {
                self.claim_prophet6(owner);
            }
            RtCommand::ReleaseProphet6 => {
                self.release_prophet6();
            }
            RtCommand::SetProphet6Bypass(bypassed) => {
                self.set_prophet6_bypass(bypassed);
            }
            RtCommand::SetProphet6Drive(norm) => {
                self.set_prophet6_drive(norm);
            }
            RtCommand::StartProphet6PingCal => {
                self.start_prophet6_ping_cal();
            }
            RtCommand::SetSendReturnGain { bus, gain } => match bus.get() {
                0 => self.send_a_return_gain = clean_gain(gain, 2.0),
                1 => self.send_b_return_gain = clean_gain(gain, 2.0),
                _ => {}
            },
            RtCommand::SetMasterGain { gain } => {
                self.master_gain = clean_gain(gain, 2.0);
            }
            RtCommand::SetCueGain { gain } => {
                self.cue_gain = clean_gain(gain, 2.0);
            }
            RtCommand::SetCueMixGain { gain } => {
                self.cue_mix_gain = clean_gain(gain, 1.0);
            }
            RtCommand::SetDetectedInputBpm(bpm_opt) => {
                self.detected_input_bpm = bpm_opt.map(|b| scrub_f32(b).clamp(20.0, 300.0));
            }
            RtCommand::SetXyFx(params) => {
                self.xy_fx_params = params;
                self.xy_fx.set_params(params);
                match params.target {
                    XyFxTarget::Rack(rr) if usize::from(rr) < RACK_COUNT => {
                        self.wake_rack(RackId::clamped(rr));
                    }
                    XyFxTarget::Track {
                        rack: rr,
                        track: tt,
                    } if usize::from(rr) < RACK_COUNT && usize::from(tt) < TRACK_COUNT => {
                        self.wake_track(RackId::clamped(rr), TrackId::clamped(tt));
                    }
                    _ => {}
                }
            }
            RtCommand::ToggleStep { rack, track, step } => {
                let p = self.current_pattern_index(rack, track);
                let idx = pat3_idx(rack.index(), track.index(), p);
                if let Some(pat) = self.patterns[idx].as_deref_mut() {
                    let cur = pat.step(step);
                    if cur.active {
                        pat.set_step(step, StepEvent::empty());
                    } else {
                        pat.set_step(step, StepEvent::trigger(100));
                    }
                    let meta_pat = *pat;
                    self.seq
                        .track_mut(rack, track)
                        .apply_pattern_meta(&meta_pat);
                } else {
                    self.seq.track_mut(rack, track).toggle_step(step);
                }
            }
            RtCommand::SetStepEvent {
                rack,
                track,
                step,
                event,
            } => {
                self.set_step_event(rack, track, step, event);
            }
            RtCommand::ApplyEuclidean {
                rack,
                track,
                pulses,
                rotation,
            } => {
                let p = self.current_pattern_index(rack, track);
                let len = self.seq.track(rack, track).length_steps;
                if let Some(pat) = self.ensure_pattern_slot_mut(rack, track, p, false) {
                    pat.set_length_steps(len);
                    let _ = pat.apply_euclidean(pulses, rotation, 100);
                    let meta_pat = *pat;
                    self.seq
                        .track_mut(rack, track)
                        .apply_pattern_meta(&meta_pat);
                }
            }
            RtCommand::RotatePatternSteps { rack, track, delta } => {
                let p = self.current_pattern_index(rack, track);
                let idx = pat3_idx(rack.index(), track.index(), p);
                if let Some(pat) = self.patterns[idx].as_deref_mut() {
                    pat.rotate_steps(delta);
                    let meta_pat = *pat;
                    self.seq
                        .track_mut(rack, track)
                        .apply_pattern_meta(&meta_pat);
                } else {
                    self.seq.track_mut(rack, track).rotate_steps(delta);
                }
            }
            RtCommand::SetPatternLength {
                rack,
                track,
                length_steps,
            } => {
                let p = self.current_pattern_index(rack, track);
                self.seq
                    .track_mut(rack, track)
                    .set_length_steps(length_steps);
                if let Some(pat) =
                    self.patterns[pat3_idx(rack.index(), track.index(), p)].as_deref_mut()
                {
                    pat.set_length_steps(length_steps);
                }
            }
            RtCommand::SetPatternSwing {
                rack,
                track,
                swing_pct,
            } => {
                let p = self.current_pattern_index(rack, track);
                self.seq.track_mut(rack, track).set_swing_pct(swing_pct);
                if let Some(pat) =
                    self.patterns[pat3_idx(rack.index(), track.index(), p)].as_deref_mut()
                {
                    pat.set_swing_pct(swing_pct);
                }
            }
            RtCommand::QueuePatternLaunch {
                scope,
                pattern,
                quantize,
            } => {
                self.seq.queue_pattern_launch(scope, pattern, quantize);
            }
            RtCommand::SetFillActive(active) => {
                self.seq.fill_active = active;
            }
            RtCommand::StartSongFromSection(sec_idx) => {
                let before = self.rack_audibility_mask();
                let patterns_ref = &self.patterns;
                let _ = self
                    .seq
                    .start_song_from_with_patterns(usize::from(sec_idx), |r, t, p| {
                        let p_idx = usize::from(p.min(PatternId::MAX));
                        patterns_ref[pat3_idx(r.index(), t.index(), p_idx)].as_deref()
                    });
                let after = self.rack_audibility_mask();
                self.sync_rack_audibility_transitions(before, after);
            }
            RtCommand::StopSong => {
                let before = self.rack_audibility_mask();
                let _ = self.seq.stop_song();
                let after = self.rack_audibility_mask();
                self.sync_rack_audibility_transitions(before, after);
            }
            RtCommand::SetArrangerLoop(loop_song) => {
                self.seq.arranger.loop_song = loop_song;
            }
            RtCommand::SetScale {
                kind,
                root,
                octave_shift,
                chord,
                inversion,
            } => {
                self.scale.set_scale(kind);
                self.scale.set_root(root);
                self.scale.set_octave_shift(octave_shift);
                self.scale.set_chord(chord);
                self.scale.set_inversion(inversion);
            }
            RtCommand::TriggerScalePad {
                rack,
                track,
                pad_index,
                velocity,
            } => {
                if !self.suppress_triggers_this_block {
                    let voicing = self.scale.pad_chord_voicing(pad_index);
                    for &semitone_off in voicing.offsets_slice() {
                        let _ = self.trigger_track_voice(rack, track, velocity, semitone_off, 0);
                    }
                }
            }
            RtCommand::SetLiveRecArmed(armed) => {
                if armed {
                    if self.seq.live_rec.pre_count_bars > 0 && !self.seq.playing {
                        let bar_ticks =
                            u64::from(self.seq.bar_length_ticks.max(DEFAULT_BAR_LENGTH_TICKS));
                        self.seq.live_rec.begin_session(bar_ticks);
                    } else {
                        self.seq.live_rec.arm();
                    }
                } else {
                    self.seq.live_rec.disarm();
                }
            }
            RtCommand::SetLiveRecQuantize(q) => {
                self.seq.live_rec.set_quantize(q);
            }
            RtCommand::SetLiveRecPreCount(bars) => {
                self.seq.live_rec.set_pre_count_bars(bars);
            }
            RtCommand::SetLiveRecEraseHeld(held) => {
                self.seq.live_rec.set_erase_held(held);
            }
            RtCommand::RecordPadHit {
                rack,
                track,
                velocity,
                pitch_semitones,
            } => {
                let p = self.current_pattern_index(rack, track);
                let mut input = RecordHitInput::new(velocity);
                input.pitch_semitones = pitch_semitones;
                if self.ensure_pattern_slot_mut(rack, track, p, true).is_some() {
                    let idx = pat3_idx(rack.index(), track.index(), p);
                    let pat_opt = self.patterns[idx].as_deref_mut();
                    let _ = self.seq.record_pad_hit(rack, track, input, pat_opt);
                } else {
                    let _ = self.seq.record_pad_hit(rack, track, input, None);
                }
                if !self.suppress_triggers_this_block {
                    let _ = self.trigger_track_voice(rack, track, velocity, pitch_semitones, 0);
                }
            }
            RtCommand::ArmMuteLatch { armed } => {
                if armed {
                    self.seq.arm_mute.arm();
                } else {
                    self.seq.arm_mute.cancel();
                }
            }
            RtCommand::StageRackMute { rack } => {
                self.seq.arm_mute.stage_rack_toggle(rack);
            }
            RtCommand::StageTrackMute { rack, track } => {
                self.seq.arm_mute.stage_track_toggle(rack, track);
            }
            RtCommand::CommitArmMuteNow => {
                let before = self.rack_audibility_mask();
                let _ = self.seq.commit_arm_mute_now();
                let after = self.rack_audibility_mask();
                self.sync_rack_audibility_transitions(before, after);
            }
            RtCommand::SetLiveSamplerSource(src) => {
                self.live_sampler.set_source(src);
            }
            RtCommand::ArmLiveSamplerThreshold {
                threshold,
                target_frames,
            } => {
                self.live_sampler
                    .arm_threshold(threshold, target_frames.map(|n| n as usize));
            }
            RtCommand::ArmLiveSamplerQuantized { target_frames } => {
                self.live_sampler
                    .arm_quantized(target_frames.map(|n| n as usize));
            }
            RtCommand::StartLiveSamplerNow { target_frames } => {
                self.live_sampler
                    .start_recording_now(target_frames.map(|n| n as usize));
            }
            RtCommand::StartLiveSamplerOverdub => {
                let _ = self.live_sampler.start_overdub();
            }
            RtCommand::StopLiveSampler => {
                self.live_sampler.stop();
            }
        }
    }

    fn drain_command_ring(&mut self) {
        let mut drained = 0usize;
        while drained < CMD_RING_CAPACITY {
            let Some(cmd) = self.cmd_ring.try_pop() else {
                break;
            };
            self.apply_command(cmd);
            drained += 1;
        }
    }

    /// Process one 64-frame real-time audio block (with silent Line In & simulated Prophet-6
    /// unity analog loopback), 100% compatible with M1/M2/M3 callers and tests.
    pub fn process_block(&mut self) -> &BlockOutput {
        let start = Instant::now();
        self.process_block_core(None, Some(start), None)
    }

    /// Process one 64-frame real-time audio block with full 5-stream Triple-SSI hardware I/O:
    /// - `line_in_l/r`: `hw:ak4452audio,0c` Line In -> `LiveSampler` + live `BpmDetector`
    /// - `p6_ret_l/r`: `hw:ak4452audio,1c` FilterReturn -> `Prophet6Arbiter::process_hardware_block`
    ///   (or live hardware ping calibration when armed!)
    ///
    /// Returns [`BlockOutput`] with `tdm` (16ch), `main_l/r`, `cue_l/r`, and `p6_send_l/r`!
    pub fn process_block_io(
        &mut self,
        line_in_l: &[f32; BLOCK_FRAMES],
        line_in_r: &[f32; BLOCK_FRAMES],
        p6_ret_l: &[f32; BLOCK_FRAMES],
        p6_ret_r: &[f32; BLOCK_FRAMES],
    ) -> &BlockOutput {
        let start = Instant::now();
        self.process_block_core(
            None,
            Some(start),
            Some((line_in_l, line_in_r, p6_ret_l, p6_ret_r)),
        )
    }

    /// Process one 64-frame real-time audio block with an explicit synthetic execution time
    /// in microseconds (`elapsed_us`), enabling deterministic [`DspBudgetGovernor`] and chaos testing.
    pub fn process_block_with_elapsed_us(&mut self, elapsed_us: f32) -> &BlockOutput {
        self.process_block_core(Some(elapsed_us), None, None)
    }

    /// Process one 64-frame real-time audio block and write interleaved Main L/R stereo frames
    /// to `sink`.
    pub fn process_block_into_sink<S: AudioIoSink>(
        &mut self,
        sink: &mut S,
    ) -> Result<usize, S::Error> {
        let _ = self.process_block();
        self.output
            .copy_main_interleaved(&mut self.interleaved_scratch);
        sink.write_interleaved_f32(&self.interleaved_scratch)
    }

    #[allow(clippy::type_complexity)]
    fn process_block_core(
        &mut self,
        explicit_elapsed_us: Option<f32>,
        wall_start: Option<Instant>,
        hw_io: Option<(
            &[f32; BLOCK_FRAMES],
            &[f32; BLOCK_FRAMES],
            &[f32; BLOCK_FRAMES],
            &[f32; BLOCK_FRAMES],
        )>,
    ) -> &BlockOutput {
        #[cfg(feature = "rt-audit")]
        let _rt_guard = crate::rt_audit::RtScopeGuard::enter();

        self.suppress_triggers_this_block = false;
        let block_start_sample = self.sample_clock;
        let block_end_sample = block_start_sample.saturating_add(BLOCK_FRAMES as u64);

        // 1. Drain lock-free UI/Model -> Audio RT command ring.
        self.drain_command_ring();

        // 2. Advance LiveRec pre-count phase if active; when pre-count completes, start playback!
        if self.seq.live_rec.phase == RecPhase::PreCount {
            let pre_bpm = self.seq.effective_bpm_x100();
            let bar_len = u64::from(self.seq.bar_length_ticks.max(DEFAULT_BAR_LENGTH_TICKS));
            let res = self.seq.live_rec.advance_precount_frames(
                BLOCK_FRAMES as u32,
                SAMPLE_RATE_HZ,
                pre_bpm,
                bar_len,
            );
            if res.recording_started {
                self.seq.play();
                self.emit_midi(MidiOutEvent::Start);
            }
        }

        // 3. Advance 16x16 phase-locked 960-PPQ sequencer with sparse `16x16x16` `PatternData`!
        let audible_before = self.rack_audibility_mask();
        let prev_tick = self.seq.global_tick;
        let patterns_ref = &self.patterns;
        let advance_report = self.seq.advance_block_with_patterns(
            BLOCK_FRAMES as u32,
            SAMPLE_RATE_HZ,
            |r, t, p| {
                let p_idx = usize::from(p.min(PatternId::MAX));
                patterns_ref[pat3_idx(r.index(), t.index(), p_idx)].as_deref()
            },
            &mut self.trigger_scratch,
        );
        let audible_after = self.rack_audibility_mask();
        self.sync_rack_audibility_transitions(audible_before, audible_after);
        if advance_report.patterns_switched > 0 {
            self.pattern_launches_committed = self
                .pattern_launches_committed
                .saturating_add(u32::from(advance_report.patterns_switched));
        }

        // If LiveRec hold-ERASE is active while playing, erase steps passing under focused rack playhead.
        if self.seq.playing && self.seq.live_rec.erase_held {
            let fr = self.focused_rack;
            for t in 0..TRACK_COUNT {
                let tr = TrackId::clamped(t as u8);
                let p = self.current_pattern_index(fr, tr);
                let idx = pat3_idx(fr.index(), t, p);
                let pat_opt = self.patterns[idx].as_deref_mut();
                let _ = self.seq.erase_playhead_step(fr, tr, pat_opt);
            }
        }

        let bpm_x100 = self.seq.effective_bpm_x100();

        // 3B. Extend the previous note's scheduled NoteOff for any `StepKind::Tie` trigger
        //     BEFORE popping due NoteOffs so ties sustain across the exact gate boundary.
        if !self.suppress_triggers_this_block {
            for idx in 0..advance_report.triggers_emitted {
                let trig = self.trigger_scratch[idx];
                if !trig.audible || !trig.is_tie() {
                    continue;
                }
                let tie_gate = if trig.gate_ticks > 0 {
                    trig.gate_ticks
                } else {
                    self.seq
                        .track(trig.rack, trig.track)
                        .effective_step_div()
                        .clamp(1, i64::from(u16::MAX)) as u16
                };
                let tie_samples = gate_ticks_to_samples(tie_gate, bpm_x100, SAMPLE_RATE_HZ).max(1);
                let tie_end = block_start_sample
                    .saturating_add(u64::from(trig.sample_offset))
                    .saturating_add(tie_samples);
                let _ = self
                    .note_off_scheduler
                    .extend_track_due(trig.rack, trig.track, tie_end);
            }
        }

        // 3C. Pop due gate note-offs from 256-slot `NoteOffScheduler` min-heap with generation-checked
        //     voice tags so a stale Note-Off NEVER kills a stolen voice!
        let due_count = self
            .note_off_scheduler
            .pop_due(block_end_sample, &mut self.due_note_offs_scratch);
        for i in 0..due_count {
            let ev = self.due_note_offs_scratch[i];
            self.wake_track(ev.rack, ev.track);
            if let Some((v_idx, seq_26)) = unpack_voice_tag(ev.voice_tag) {
                let _ = self
                    .voices
                    .release_voice_checked(v_idx, ev.rack, ev.track, seq_26);
            } else {
                self.voices.release_track_note(ev.rack, ev.track, ev.note);
            }
            let _ = self.clap_pool.with_slot_lockfree(
                ClapSlotBinding::TrackInstrument {
                    rack: ev.rack,
                    track: ev.track,
                },
                |rt| rt.note_off(ev.note),
            );
            let ch = self.tracks[ev.rack.index()][ev.track.index()].midi_channel;
            let sample_offset = ev
                .due_sample
                .saturating_sub(block_start_sample)
                .min((BLOCK_FRAMES - 1) as u64) as u16;
            self.emit_midi(MidiOutEvent::NoteOff {
                channel: ch,
                note: ev.note,
                sample_offset,
            });
            let slots = &mut self.midi_poly_tracker[ev.rack.index()][ev.track.index()];
            for slot in slots.iter_mut() {
                if *slot == Some(ev.note) {
                    *slot = None;
                }
            }
        }

        // Emit 24-PPQN MIDI Clock Out pulses (`0xF8`) across `[start_tick, end_tick)`.
        let mut bar_boundary_crossed = false;
        if self.seq.playing && advance_report.end_tick > advance_report.start_tick {
            let first_pulse = (advance_report.start_tick / MIDI_CLOCK_DIV_TICKS)
                .saturating_mul(MIDI_CLOCK_DIV_TICKS);
            let mut pulse_tick = if first_pulse < advance_report.start_tick {
                first_pulse.saturating_add(MIDI_CLOCK_DIV_TICKS)
            } else {
                first_pulse
            };
            let span = advance_report
                .end_tick
                .saturating_sub(advance_report.start_tick)
                .max(1);
            while pulse_tick < advance_report.end_tick {
                let rel = pulse_tick.saturating_sub(advance_report.start_tick);
                let sample_offset = ((rel.saturating_mul(BLOCK_FRAMES as u64)) / span)
                    .min((BLOCK_FRAMES - 1) as u64) as u16;
                self.emit_midi(MidiOutEvent::Clock { sample_offset });
                pulse_tick = pulse_tick.saturating_add(MIDI_CLOCK_DIV_TICKS);
            }
            let bar_len = u64::from(self.seq.bar_length_ticks.max(DEFAULT_BAR_LENGTH_TICKS));
            if (prev_tick / bar_len) != (advance_report.end_tick / bar_len) {
                bar_boundary_crossed = true;
            }
        }
        if matches!(
            advance_report.arranger_event,
            ArrangerAdvanceEvent::SongEnded { .. }
        ) {
            self.emit_midi(MidiOutEvent::Stop);
        }

        // 4. Dispatch sample-accurate sequencer triggers (honoring `StepKind::ParamOnly`/`Tie`,
        //    P-locks, motion lanes, ratchets, pitch, velocity, and `gate_ticks` -> `NoteOffScheduler`).
        let bpm_f32 = (bpm_x100 as f32) * 0.01;
        let beat_phase = ((self.seq.global_tick % u64::from(PPQ)) as f32) / (PPQ as f32);
        let transport_playing = self.seq.playing;
        let transport_beats = (self.seq.global_tick as f64) / f64::from(PPQ);

        if !self.suppress_triggers_this_block {
            for idx in 0..advance_report.triggers_emitted {
                let trig = self.trigger_scratch[idx];
                if !trig.audible {
                    continue;
                }
                self.apply_step_plocks_and_motion(&trig);
                if trig.is_param_only() || trig.is_tie() || !trig.retriggers_voice() {
                    // `StepKind::ParamOnly` / `StepKind::Tie`: apply P-locks/motion WITHOUT
                    // retriggering the voice (Tie already extended its scheduled NoteOff above).
                    continue;
                }
                let alloc = self.trigger_track_voice(
                    trig.rack,
                    trig.track,
                    trig.velocity,
                    trig.pitch_semitones,
                    trig.sample_offset,
                );
                if trig.gate_ticks > 0 {
                    let gate_samples =
                        gate_ticks_to_samples(trig.gate_ticks, bpm_x100, SAMPLE_RATE_HZ).max(1);
                    let base_sample =
                        block_start_sample.saturating_add(u64::from(trig.sample_offset));
                    let mut due_sample = base_sample.saturating_add(gate_samples);
                    let tie_sustain = self.tie_sustain_lookahead_samples(&trig, bpm_x100);
                    if tie_sustain > 0 {
                        due_sample = due_sample.max(base_sample.saturating_add(tie_sustain));
                    }
                    let cfg = self.tracks[trig.rack.index()][trig.track.index()];
                    let note = (i16::from(cfg.midi_base_note) + i16::from(trig.pitch_semitones))
                        .clamp(0, 127) as u8;
                    let voice_tag = alloc.map_or(u32::MAX, |a| {
                        let seq = self
                            .voices
                            .voice(a.voice_index)
                            .map_or(0, |v| v.trigger_seq);
                        pack_voice_tag(a.voice_index, seq)
                    });
                    if let Some(evicted) = self.note_off_scheduler.schedule(NoteOffEvent {
                        due_sample,
                        rack: trig.rack,
                        track: trig.track,
                        note,
                        voice_tag,
                        choke_group: cfg.choke_group,
                    }) {
                        self.release_evicted_note_off(evicted);
                    }
                }
            }
        }

        // 4B. Advance deterministic motion-lane smoothing across this audio block.
        self.advance_motion_smoothing();

        // 5. Clear pre-allocated bus and output buffers.
        self.output.clear();
        self.send_a_l.fill(0.0);
        self.send_a_r.fill(0.0);
        self.send_b_l.fill(0.0);
        self.send_b_r.fill(0.0);
        self.master_l.fill(0.0);
        self.master_r.fill(0.0);

        let mut rack_vus = [VuMeter::SILENT; RACK_COUNT];
        let mut active_rack_track_vus = [VuMeter::SILENT; TRACK_COUNT];
        let has_sidechain_edges = self.sidechain.edge_count() > 0;
        let dispatch_mask = self.active_racks_mask;
        let mut eq_spectrum_updated = false;
        let mut focused_visual_updated = false;

        // Publish block-level scalar parameters onto lock-free `RackParallelTask`.
        self.track_fx.set_transport_tempo(bpm_f32, beat_phase);
        self.rack_parallel
            .bpm_bits
            .store(bpm_f32.to_bits(), Ordering::Release);
        self.rack_parallel
            .beat_phase_bits
            .store(beat_phase.to_bits(), Ordering::Release);
        self.rack_parallel
            .transport_playing
            .store(transport_playing, Ordering::Release);
        self.rack_parallel
            .transport_beats_bits
            .store(transport_beats.to_bits(), Ordering::Release);
        self.rack_parallel
            .focused_rack_idx
            .store(self.focused_rack.get(), Ordering::Release);
        self.rack_parallel
            .has_sidechain_edges
            .store(has_sidechain_edges, Ordering::Release);
        self.rack_parallel
            .send_a_post
            .store(self.send_a_post, Ordering::Release);
        self.rack_parallel
            .send_b_post
            .store(self.send_b_post, Ordering::Release);
        self.rack_parallel
            .total_mod_evals
            .store(0, Ordering::Release);

        match self.focused_fx_target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.rack_parallel
                    .focused_fx_tag
                    .store(1, Ordering::Release);
                self.rack_parallel
                    .focused_fx_rack
                    .store(rack.get(), Ordering::Release);
                self.rack_parallel
                    .focused_fx_track
                    .store(track.get(), Ordering::Release);
                self.rack_parallel
                    .focused_fx_slot
                    .store(slot.get(), Ordering::Release);
            }
            FxSlotTarget::RackBus { rack, slot } => {
                self.rack_parallel
                    .focused_fx_tag
                    .store(2, Ordering::Release);
                self.rack_parallel
                    .focused_fx_rack
                    .store(rack.get(), Ordering::Release);
                self.rack_parallel
                    .focused_fx_slot
                    .store(slot.get(), Ordering::Release);
            }
            _ => {
                self.rack_parallel
                    .focused_fx_tag
                    .store(0, Ordering::Release);
            }
        }

        let p6_track_code = match self.prophet6.owner() {
            Prophet6Owner::Track(pr, pt) => ((u16::from(pr.get())) << 8) | u16::from(pt.get()),
            _ => 0xFFFF,
        };
        self.rack_parallel
            .active_p6_track_rack
            .store(p6_track_code, Ordering::Release);

        // 5A. Stage active racks' configs, route fades, and active voices/tails into disjoint
        //     lock-free `RackCell<RackDspUnit>`s (0 Mutex, 0 heap allocs!).
        for r in 0..RACK_COUNT {
            let rack_bit = 1u16 << r;
            if (dispatch_mask & rack_bit) == 0 {
                continue;
            }
            self.racks_processed_blocks = self.racks_processed_blocks.saturating_add(1);
            let Some(mut unit) = self.rack_parallel.units[r].borrow_mut_lockfree() else {
                continue;
            };
            unit.active_tracks_mask = self.active_tracks_mask[r];
            unit.tracks_cfg = self.tracks[r];
            unit.route_fades = self.router.rack_fades(r);
            unit.gain = self.racks[r].gain;
            unit.pan = self.racks[r].pan;
            unit.staged_voice_count = 0;
            unit.staged_tail_count = 0;
        }

        // Partition active voices and dying tails into their owning active racks in a single O(64) pass.
        for (vi, v) in self.voices.voices().iter().enumerate() {
            if !v.active {
                continue;
            }
            let r = v.rack.index();
            if (dispatch_mask & (1u16 << r)) == 0 {
                continue;
            }
            let Some(mut unit) = self.rack_parallel.units[r].borrow_mut_lockfree() else {
                continue;
            };
            let k = unit.staged_voice_count;
            if k < GLOBAL_VOICE_COUNT {
                unit.staged_voices[k] = *v;
                unit.staged_voice_orig_idx[k] = vi as u8;
                unit.staged_voice_count = k + 1;
            }
        }
        for (ti, tail) in self.voices.dying_tails().iter().enumerate() {
            if !tail.active {
                continue;
            }
            let r = tail.rack.index();
            if (dispatch_mask & (1u16 << r)) == 0 {
                continue;
            }
            let Some(mut unit) = self.rack_parallel.units[r].borrow_mut_lockfree() else {
                continue;
            };
            let k = unit.staged_tail_count;
            if k < DYING_TAIL_COUNT {
                unit.staged_tails[k] = *tail;
                unit.staged_tail_orig_idx[k] = ti as u8;
                unit.staged_tail_count = k + 1;
            }
        }

        // 5B. Full Per-Rack Parallel Execution across Core 3 & Core 1 via lock-free futex ForkJoin
        //     inside closure-scoped SeqCst `ScopedReadPtr::scope` barriers (zero UB / zero UAF!).
        if dispatch_mask != 0 {
            let fork_join = &self.fork_join;
            let rp = &self.rack_parallel;
            rp.samples_ref.scope(&self.samples, || {
                rp.mod_matrix_ref.scope(&self.mod_matrix, || {
                    rp.sidechain_ref.scope(&self.sidechain, || {
                        rp.sidechain_taps_ref
                            .scope_slice(&self.prev_sidechain_taps, || {
                                rp.sidechain_taps_pre_ref.scope_slice(
                                    &self.prev_sidechain_taps_pre,
                                    || {
                                        rp.sidechain_taps_postinsert_ref.scope_slice(
                                            &self.prev_sidechain_taps_postinsert,
                                            || {
                                                let _fj_report =
                                                    fork_join.dispatch_mask(dispatch_mask);
                                            },
                                        );
                                    },
                                );
                            });
                    });
                });
            });
        }

        // 5C. Deterministically collect all active racks in order `0..16` on Core 3!
        let hw_p6_ret = hw_io.map(|(_, _, p6l, p6r)| (p6l, p6r));
        let ping_cal_active = self.prophet6.is_ping_cal_active();
        if ping_cal_active {
            if let Some((p6_ret_l, p6_ret_r)) = hw_p6_ret {
                let _ = self.prophet6.process_ping_cal_block(
                    p6_ret_l,
                    p6_ret_r,
                    &mut self.output.p6_send_l,
                    &mut self.output.p6_send_r,
                );
            } else {
                let _ = self.prophet6.process_ping_cal_block_silent(
                    &mut self.output.p6_send_l,
                    &mut self.output.p6_send_r,
                );
            }
        }

        for (r, rack_vu_slot) in rack_vus.iter_mut().enumerate() {
            let rack_bit = 1u16 << r;
            if (dispatch_mask & rack_bit) == 0 {
                self.last_rack_blocks[r] = Block64Stereo::silent();
                if has_sidechain_edges {
                    let rack_id = RackId::clamped(r as u8);
                    let rack_idx = SidechainNode::Rack(rack_id).index();
                    self.next_sidechain_taps[rack_idx] = Block64Stereo::silent();
                    self.next_sidechain_taps_pre[rack_idx] = Block64Stereo::silent();
                    self.next_sidechain_taps_postinsert[rack_idx] = Block64Stereo::silent();
                    for t in 0..TRACK_COUNT {
                        let track_node = SidechainNode::Track {
                            rack: rack_id,
                            track: TrackId::clamped(t as u8),
                        };
                        let idx = track_node.index();
                        self.next_sidechain_taps[idx] = Block64Stereo::silent();
                        self.next_sidechain_taps_pre[idx] = Block64Stereo::silent();
                        self.next_sidechain_taps_postinsert[idx] = Block64Stereo::silent();
                    }
                }
                continue;
            }
            let rack_id = RackId::clamped(r as u8);

            let (
                mut buf_l,
                mut buf_r,
                mut rack_vu,
                rack_eq_spec,
                rack_vis,
                max_track_peak,
                track_peaks,
                rack_scratch_active,
                rack_scratch_track,
            ) = {
                let Some(mut unit) = self.rack_parallel.units[r].borrow_mut_lockfree() else {
                    self.last_rack_blocks[r] = Block64Stereo::silent();
                    continue;
                };

                // Sync back updated voices, dying tails, and output route fades.
                for k in 0..unit.staged_voice_count {
                    let orig = usize::from(unit.staged_voice_orig_idx[k]);
                    self.voices.voices_mut()[orig] = unit.staged_voices[k];
                }
                for k in 0..unit.staged_tail_count {
                    let orig = usize::from(unit.staged_tail_orig_idx[k]);
                    self.voices.dying_tails_mut()[orig] = unit.staged_tails[k];
                }

                self.mod_eval_count = self
                    .mod_eval_count
                    .saturating_add(unit.mod_evals_this_block);

                // If a single track in this rack owns Prophet-6 AFS, process Prophet-6 now and
                // finish its routing + Rack Bus FX deterministically on Core 3!
                if let Some(p6_t) = unit.p6_track_idx {
                    let t_idx = usize::from(p6_t);
                    let track_id = TrackId::clamped(p6_t);
                    let mut tl = unit.p6_track_l;
                    let mut tr = unit.p6_track_r;
                    if !ping_cal_active {
                        if let Some((p6_ret_l, p6_ret_r)) = hw_p6_ret {
                            let dry_l = tl;
                            let dry_r = tr;
                            self.prophet6.process_hardware_block(
                                &dry_l,
                                &dry_r,
                                p6_ret_l,
                                p6_ret_r,
                                &mut self.output.p6_send_l,
                                &mut self.output.p6_send_r,
                                &mut tl,
                                &mut tr,
                            );
                        } else {
                            self.prophet6.process_owner_block_in_place(
                                Prophet6Owner::Track(rack_id, track_id),
                                &mut tl,
                                &mut tr,
                            );
                        }
                    }
                    let _ = scrub_stereo_block(&mut tl, &mut tr);
                    if has_sidechain_edges {
                        unit.track_taps[t_idx] = Block64Stereo {
                            left: tl,
                            right: tr,
                        };
                    }
                    let tp = stereo_peak(&tl, &tr);
                    unit.track_peaks[t_idx] = tp;
                    if tp > unit.max_track_peak {
                        unit.max_track_peak = tp;
                    }
                    if rack_id == self.focused_rack {
                        unit.track_vus[t_idx] = VuMeter::from_stereo_block(&tl, &tr);
                    }
                    let sa = unit.p6_track_send_a;
                    let sb = unit.p6_track_send_b;
                    if sa > 0.0 && tp > 0.0 {
                        mix_add_gain(&mut unit.local_send_a_l, &tl, sa);
                        mix_add_gain(&mut unit.local_send_a_r, &tr, sa);
                    }
                    if sb > 0.0 && tp > 0.0 {
                        mix_add_gain(&mut unit.local_send_b_l, &tl, sb);
                        mix_add_gain(&mut unit.local_send_b_r, &tr, sb);
                    }
                    let RackDspUnit {
                        route_fades,
                        buf_l,
                        buf_r,
                        local_direct,
                        ..
                    } = &mut *unit;
                    local_direct.route_track_with_fade(
                        &mut route_fades[t_idx],
                        &tl,
                        &tr,
                        buf_l,
                        buf_r,
                    );

                    let focused_rack_slot = match self.focused_fx_target {
                        FxSlotTarget::RackBus { rack: fr, slot } if fr == rack_id => {
                            Some(slot.get())
                        }
                        _ => None,
                    };
                    unit.finish_rack_bus_fx(
                        has_sidechain_edges,
                        Some(&self.sidechain),
                        Some(&self.prev_sidechain_taps),
                        Some(&self.prev_sidechain_taps_pre),
                        Some(&self.prev_sidechain_taps_postinsert),
                        &self.bus_delay_pool,
                        &self.clap_pool,
                        bpm_f32,
                        beat_phase,
                        transport_playing,
                        transport_beats,
                        focused_rack_slot,
                    );
                }

                self.router.set_rack_fades(r, unit.route_fades);
                self.output.merge_local_direct(&unit.local_direct);

                // Merge track sends from this rack into Send A / Send B.
                mix_add_gain(&mut self.send_a_l, &unit.local_send_a_l, 1.0);
                mix_add_gain(&mut self.send_a_r, &unit.local_send_a_r, 1.0);
                mix_add_gain(&mut self.send_b_l, &unit.local_send_b_l, 1.0);
                mix_add_gain(&mut self.send_b_r, &unit.local_send_b_r, 1.0);

                if rack_id == self.focused_rack {
                    active_rack_track_vus = unit.track_vus;
                }
                if has_sidechain_edges {
                    for t in 0..TRACK_COUNT {
                        let track_node = SidechainNode::Track {
                            rack: rack_id,
                            track: TrackId::clamped(t as u8),
                        };
                        let idx = track_node.index();
                        self.next_sidechain_taps[idx] = unit.track_taps[t];
                        self.next_sidechain_taps_pre[idx] = unit.track_taps_pre[t];
                        self.next_sidechain_taps_postinsert[idx] = unit.track_taps_postinsert[t];
                    }
                }

                (
                    unit.buf_l,
                    unit.buf_r,
                    unit.vu,
                    unit.last_eq_spectrum,
                    unit.focused_visual,
                    unit.max_track_peak,
                    unit.track_peaks,
                    unit.scratch_active,
                    unit.scratch_track,
                )
            };

            if let Some(spec) = rack_eq_spec {
                if rack_id == self.focused_rack || !eq_spectrum_updated {
                    self.last_eq_spectrum = spec;
                    eq_spectrum_updated = true;
                }
            }
            if let Some(vis) = rack_vis {
                self.last_fx_visual = vis;
                focused_visual_updated = true;
            }

            // Exclusive Prophet-6 AFS processing when owned by this Rack bus.
            let rack_p6 = Prophet6Owner::Rack(rack_id);
            if self.prophet6.owner() == rack_p6 && !ping_cal_active {
                if let Some((p6_ret_l, p6_ret_r)) = hw_p6_ret {
                    let dry_l = buf_l;
                    let dry_r = buf_r;
                    self.prophet6.process_hardware_block(
                        &dry_l,
                        &dry_r,
                        p6_ret_l,
                        p6_ret_r,
                        &mut self.output.p6_send_l,
                        &mut self.output.p6_send_r,
                        &mut buf_l,
                        &mut buf_r,
                    );
                } else {
                    self.prophet6
                        .process_owner_block_in_place(rack_p6, &mut buf_l, &mut buf_r);
                }
                rack_vu = VuMeter::from_stereo_block(&buf_l, &buf_r);
            }

            // XY FX performance pad on selected Rack/Track target.
            let apply_xy = match self.xy_fx_params.target {
                XyFxTarget::Rack(rr) => rr == rack_id.get() && self.xy_fx_params.track_mask != 0,
                XyFxTarget::Track {
                    rack: rr,
                    track: tt,
                } => {
                    rr == rack_id.get()
                        && tt < 16
                        && (self.xy_fx_params.track_mask >> usize::from(tt)) & 1 != 0
                }
                _ => false,
            };
            if apply_xy && !self.xy_fx.is_idle() {
                self.xy_fx
                    .process_block(&mut buf_l, &mut buf_r, bpm_f32, SAMPLE_RATE_HZ as f32);
            }

            self.last_rack_blocks[r] = Block64Stereo {
                left: buf_l,
                right: buf_r,
            };

            if has_sidechain_edges {
                let rack_idx = SidechainNode::Rack(rack_id).index();
                let tap = Block64Stereo {
                    left: buf_l,
                    right: buf_r,
                };
                self.next_sidechain_taps[rack_idx] = tap;
                self.next_sidechain_taps_pre[rack_idx] = tap;
                self.next_sidechain_taps_postinsert[rack_idx] = tap;
            }

            *rack_vu_slot = rack_vu;
            let rack_energy_peak = rack_vu.max_peak().max(max_track_peak);

            // Rack sends -> Send A / Send B.
            let rcfg = self.racks[r];
            if rcfg.send_a > 0.0 && rack_vu.max_peak() > 0.0 {
                mix_add_gain(&mut self.send_a_l, &buf_l, rcfg.send_a);
                mix_add_gain(&mut self.send_a_r, &buf_r, rcfg.send_a);
            }
            if rcfg.send_b > 0.0 && rack_vu.max_peak() > 0.0 {
                mix_add_gain(&mut self.send_b_l, &buf_l, rcfg.send_b);
                mix_add_gain(&mut self.send_b_r, &buf_r, rcfg.send_b);
            }

            // Sum Rack bus into Master bus.
            mix_add_gain(&mut self.master_l, &buf_l, 1.0);
            mix_add_gain(&mut self.master_r, &buf_r, 1.0);

            // 2D Idle-Sleep & Muted-Rack Zero-Cost Gate state update (BM-01 / INV-V3-02 / WF-05 / WF-10),
            // covering BOTH muted and unmuted silent racks/tracks while preserving ringing FX/CLAP tails,
            // active voices, scratch scrubber, selector fades, XY FX, and Prophet-6 AFS ownership.
            if !self.seq.is_rack_audible(rack_id) && has_sidechain_edges {
                self.next_sidechain_taps[SidechainNode::Rack(rack_id).index()] =
                    Block64Stereo::silent();
                for t in 0..TRACK_COUNT {
                    let track_node = SidechainNode::Track {
                        rack: rack_id,
                        track: TrackId::clamped(t as u8),
                    };
                    let idx = track_node.index();
                    self.next_sidechain_taps[idx] = Block64Stereo::silent();
                    self.next_sidechain_taps_pre[idx] = Block64Stereo::silent();
                    self.next_sidechain_taps_postinsert[idx] = Block64Stereo::silent();
                }
            }

            let p6_owner = self.prophet6.owner();
            let mut rack_has_active_fades = false;
            for t in 0..TRACK_COUNT {
                let track_id = TrackId::clamped(t as u8);
                let is_fading = self.router.is_fading(rack_id, track_id);
                if is_fading {
                    rack_has_active_fades = true;
                }
                let track_bit = 1u16 << t;
                if (self.active_tracks_mask[r] & track_bit) == 0 {
                    continue;
                }
                let track_quiet = track_peaks[t] < MUTED_RACK_SILENCE_THRESHOLD;
                let track_voices_done = !self.voices.has_active_voice_for_track(rack_id, track_id);
                let track_fx_sleeping = self.track_fx.all_track_tails_sleeping(rack_id, track_id);
                let track_clap_sleeping =
                    self.clap_pool.all_track_tails_sleeping(rack_id, track_id);
                let track_scratch_busy = rack_scratch_active && rack_scratch_track == Some(t as u8);
                let track_owns_p6 = p6_owner == Prophet6Owner::Track(rack_id, track_id);

                if track_quiet
                    && track_voices_done
                    && track_fx_sleeping
                    && track_clap_sleeping
                    && !track_scratch_busy
                    && !is_fading
                    && !track_owns_p6
                {
                    self.track_silent_blocks[r][t] =
                        self.track_silent_blocks[r][t].saturating_add(1);
                    if self.track_silent_blocks[r][t] >= MUTED_RACK_SILENT_BLOCKS_REQUIRED {
                        self.active_tracks_mask[r] &= !track_bit;
                    }
                } else {
                    self.track_silent_blocks[r][t] = 0;
                }
            }

            let quiet_enough = rack_energy_peak < MUTED_RACK_SILENCE_THRESHOLD;
            let voices_done = !self.voices.has_active_voice_for_rack(rack_id);
            let track_tails_sleeping = self.track_fx.all_rack_tails_sleeping(rack_id);
            let rack_tails_sleeping = self.all_rack_bus_fx_sleeping(r);
            let clap_tails_sleeping = self.clap_pool.all_rack_tails_sleeping(rack_id);
            let rack_owns_p6 = matches!(
                p6_owner,
                Prophet6Owner::Rack(pr) | Prophet6Owner::Track(pr, _) if pr == rack_id
            );
            let xy_active_on_rack =
                apply_xy && self.seq.is_rack_audible(rack_id) && !self.xy_fx.is_idle();

            if quiet_enough
                && voices_done
                && track_tails_sleeping
                && rack_tails_sleeping
                && clap_tails_sleeping
                && !rack_scratch_active
                && !rack_has_active_fades
                && !rack_owns_p6
                && !xy_active_on_rack
            {
                self.silent_blocks[r] = self.silent_blocks[r].saturating_add(1);
                if self.silent_blocks[r] >= MUTED_RACK_SILENT_BLOCKS_REQUIRED
                    && self.active_tracks_mask[r] == 0
                {
                    self.active_racks_mask &= !rack_bit;
                }
            } else {
                self.silent_blocks[r] = 0;
            }
        }

        // 6. Process Send A (3 slots) & Send B (3 slots) + 4s DelayBuffer + CLAP FX.
        let send_a_sc = has_sidechain_edges
            && self.fill_sidechain_key(SidechainNode::Send(SendBusId::from_const(0)));
        for s in 0..SEND_FX_SLOTS {
            let target_opt = FxSlotId::new(s as u8).map(|slot| FxSlotTarget::SendBus {
                bus: SendBusId::from_const(0),
                slot,
            });
            let is_focused = target_opt == Some(self.focused_fx_target);
            self.send_a_fx[s].set_eq_spectrum_enabled(is_focused);
            self.send_a_fx[s].sync_tempo(bpm_f32, beat_phase);
            let sc = if send_a_sc {
                Some((&self.sc_l, &self.sc_r))
            } else {
                None
            };
            self.send_a_fx[s].process_block_with_delay_pool(
                &mut self.send_a_l,
                &mut self.send_a_r,
                sc,
                Some(&self.bus_delay_pool),
            );
            if let Some(target) = target_opt {
                let _ = self
                    .clap_pool
                    .with_slot_lockfree(ClapSlotBinding::Fx(target), |rt| {
                        rt.set_transport(f64::from(bpm_f32), transport_playing, transport_beats);
                        let _ = rt.process_block(&mut self.send_a_l, &mut self.send_a_r);
                    });
                if is_focused {
                    if let Some(vis) = self.send_a_fx[s].visual_snapshot() {
                        self.last_fx_visual = vis;
                        focused_visual_updated = true;
                    }
                    if let Some(spec) = self.send_a_fx[s].eq_spectrum() {
                        self.last_eq_spectrum = *spec;
                        eq_spectrum_updated = true;
                    }
                }
            }
        }

        let send_b_sc = has_sidechain_edges
            && self.fill_sidechain_key(SidechainNode::Send(SendBusId::from_const(1)));
        for s in 0..SEND_FX_SLOTS {
            let target_opt = FxSlotId::new(s as u8).map(|slot| FxSlotTarget::SendBus {
                bus: SendBusId::from_const(1),
                slot,
            });
            let is_focused = target_opt == Some(self.focused_fx_target);
            self.send_b_fx[s].set_eq_spectrum_enabled(is_focused);
            self.send_b_fx[s].sync_tempo(bpm_f32, beat_phase);
            let sc = if send_b_sc {
                Some((&self.sc_l, &self.sc_r))
            } else {
                None
            };
            self.send_b_fx[s].process_block_with_delay_pool(
                &mut self.send_b_l,
                &mut self.send_b_r,
                sc,
                Some(&self.bus_delay_pool),
            );
            if let Some(target) = target_opt {
                let _ = self
                    .clap_pool
                    .with_slot_lockfree(ClapSlotBinding::Fx(target), |rt| {
                        rt.set_transport(f64::from(bpm_f32), transport_playing, transport_beats);
                        let _ = rt.process_block(&mut self.send_b_l, &mut self.send_b_r);
                    });
                if is_focused {
                    if let Some(vis) = self.send_b_fx[s].visual_snapshot() {
                        self.last_fx_visual = vis;
                        focused_visual_updated = true;
                    }
                    if let Some(spec) = self.send_b_fx[s].eq_spectrum() {
                        self.last_eq_spectrum = *spec;
                        eq_spectrum_updated = true;
                    }
                }
            }
        }
        let _ = scrub_stereo_block(&mut self.send_a_l, &mut self.send_a_r);
        let _ = scrub_stereo_block(&mut self.send_b_l, &mut self.send_b_r);

        if matches!(self.xy_fx_params.target, XyFxTarget::SendA) && !self.xy_fx.is_idle() {
            self.xy_fx.process_block(
                &mut self.send_a_l,
                &mut self.send_a_r,
                bpm_f32,
                SAMPLE_RATE_HZ as f32,
            );
        }
        if matches!(self.xy_fx_params.target, XyFxTarget::SendB) && !self.xy_fx.is_idle() {
            self.xy_fx.process_block(
                &mut self.send_b_l,
                &mut self.send_b_r,
                bpm_f32,
                SAMPLE_RATE_HZ as f32,
            );
        }

        if has_sidechain_edges {
            let sa = Block64Stereo {
                left: self.send_a_l,
                right: self.send_a_r,
            };
            let sb = Block64Stereo {
                left: self.send_b_l,
                right: self.send_b_r,
            };
            let ia = SidechainNode::Send(SendBusId::from_const(0)).index();
            let ib = SidechainNode::Send(SendBusId::from_const(1)).index();
            self.next_sidechain_taps[ia] = sa;
            self.next_sidechain_taps_pre[ia] = sa;
            self.next_sidechain_taps_postinsert[ia] = sa;
            self.next_sidechain_taps[ib] = sb;
            self.next_sidechain_taps_pre[ib] = sb;
            self.next_sidechain_taps_postinsert[ib] = sb;
        }

        if self.send_a_return_gain > 0.0 {
            mix_add_gain(&mut self.master_l, &self.send_a_l, self.send_a_return_gain);
            mix_add_gain(&mut self.master_r, &self.send_a_r, self.send_a_return_gain);
        }
        if self.send_b_return_gain > 0.0 {
            mix_add_gain(&mut self.master_l, &self.send_b_l, self.send_b_return_gain);
            mix_add_gain(&mut self.master_r, &self.send_b_r, self.send_b_return_gain);
        }

        // 7. Process Master FX (4 slots) + 4s DelayBuffer + Master CLAP FX + Master Prophet-6.
        let master_sc = has_sidechain_edges && self.fill_sidechain_key(SidechainNode::Master);
        for s in 0..MASTER_FX_SLOTS {
            let target_opt = FxSlotId::new(s as u8).map(|slot| FxSlotTarget::Master { slot });
            let is_focused = target_opt == Some(self.focused_fx_target);
            // Master EQ spectrum runs when focused OR when no Track/Rack/Send EQ updated yet
            // (preserving Master EQ telemetry while gating all unfocused Track/Rack EQs!).
            let enable_spec = is_focused || (!eq_spectrum_updated && s == 0);
            self.master_fx[s].set_eq_spectrum_enabled(enable_spec);
            self.master_fx[s].sync_tempo(bpm_f32, beat_phase);
            let sc = if master_sc {
                Some((&self.sc_l, &self.sc_r))
            } else {
                None
            };
            self.master_fx[s].process_block_with_delay_pool(
                &mut self.master_l,
                &mut self.master_r,
                sc,
                Some(&self.bus_delay_pool),
            );
            if let Some(target) = target_opt {
                let _ = self
                    .clap_pool
                    .with_slot_lockfree(ClapSlotBinding::Fx(target), |rt| {
                        rt.set_transport(f64::from(bpm_f32), transport_playing, transport_beats);
                        let _ = rt.process_block(&mut self.master_l, &mut self.master_r);
                    });
                if is_focused {
                    if let Some(vis) = self.master_fx[s].visual_snapshot() {
                        self.last_fx_visual = vis;
                        focused_visual_updated = true;
                    }
                }
            }
            if enable_spec {
                if let Some(spec) = self.master_fx[s].eq_spectrum() {
                    if is_focused || !eq_spectrum_updated {
                        self.last_eq_spectrum = *spec;
                        eq_spectrum_updated = true;
                    }
                }
            }
        }
        if self.prophet6.owner() == Prophet6Owner::Master && !ping_cal_active {
            if let Some((p6_ret_l, p6_ret_r)) = hw_p6_ret {
                let dry_l = self.master_l;
                let dry_r = self.master_r;
                self.prophet6.process_hardware_block(
                    &dry_l,
                    &dry_r,
                    p6_ret_l,
                    p6_ret_r,
                    &mut self.output.p6_send_l,
                    &mut self.output.p6_send_r,
                    &mut self.master_l,
                    &mut self.master_r,
                );
            } else {
                self.prophet6.process_owner_block_in_place(
                    Prophet6Owner::Master,
                    &mut self.master_l,
                    &mut self.master_r,
                );
            }
        }
        if matches!(self.xy_fx_params.target, XyFxTarget::Master) && !self.xy_fx.is_idle() {
            self.xy_fx.process_block(
                &mut self.master_l,
                &mut self.master_r,
                bpm_f32,
                SAMPLE_RATE_HZ as f32,
            );
        }

        for i in 0..BLOCK_FRAMES {
            self.master_l[i] = scrub_f32(self.master_l[i] * self.master_gain);
            self.master_r[i] = scrub_f32(self.master_r[i] * self.master_gain);
        }

        if has_sidechain_edges {
            let m = Block64Stereo {
                left: self.master_l,
                right: self.master_r,
            };
            let mi = SidechainNode::Master.index();
            self.next_sidechain_taps[mi] = m;
            self.next_sidechain_taps_pre[mi] = m;
            self.next_sidechain_taps_postinsert[mi] = m;
            core::mem::swap(&mut self.prev_sidechain_taps, &mut self.next_sidechain_taps);
            core::mem::swap(
                &mut self.prev_sidechain_taps_pre,
                &mut self.next_sidechain_taps_pre,
            );
            core::mem::swap(
                &mut self.prev_sidechain_taps_postinsert,
                &mut self.next_sidechain_taps_postinsert,
            );
            self.next_sidechain_taps.fill(Block64Stereo::silent());
            self.next_sidechain_taps_pre.fill(Block64Stereo::silent());
            self.next_sidechain_taps_postinsert
                .fill(Block64Stereo::silent());
        }

        // Fallback: if focused FX slot is empty/inactive, keep visual clean if never updated.
        if !focused_visual_updated {
            if let Some(vis) = self.capture_focused_fx_visual_fallback() {
                self.last_fx_visual = vis;
            }
        }

        // 8. Mix Master bus into TDM 12/14, Main monitor L/R, and Headphones Cue bus (`cue_mix_gain`),
        //    scale Cue bus (`cue_gain`), scrub ALL outputs, feed `LiveSampler`, and push `11,025 Hz`
        //    downsampled mono chunks onto `bpm_analysis_ring` for off-RT `OffRtBpmAnalyzer`
        //    (ZERO `BpmDetector` autocorrelation on Core 3!).
        mix_add_gain(&mut self.output.tdm[TDM_SLOT_MAIN_L], &self.master_l, 1.0);
        mix_add_gain(&mut self.output.tdm[TDM_SLOT_MAIN_R], &self.master_r, 1.0);
        mix_add_gain(&mut self.output.main_l, &self.master_l, 1.0);
        mix_add_gain(&mut self.output.main_r, &self.master_r, 1.0);

        if self.cue_mix_gain > 0.0 {
            mix_add_gain(&mut self.output.cue_l, &self.master_l, self.cue_mix_gain);
            mix_add_gain(&mut self.output.cue_r, &self.master_r, self.cue_mix_gain);
        }
        for i in 0..BLOCK_FRAMES {
            self.output.cue_l[i] = scrub_f32(self.output.cue_l[i] * self.cue_gain);
            self.output.cue_r[i] = scrub_f32(self.output.cue_r[i] * self.cue_gain);
        }

        let _ = self.output.scrub_all();

        let silent_block = [0.0f32; BLOCK_FRAMES];
        let (line_l, line_r) = match hw_io {
            Some((ll, lr, _, _)) => (ll, lr),
            None => (&silent_block, &silent_block),
        };
        self.live_sampler.process_block(
            line_l,
            line_r,
            &self.output.main_l,
            &self.output.main_r,
            bar_boundary_crossed,
        );
        if hw_io.is_some() && self.live_sampler.source() == LiveSamplerSource::LineIn {
            let mut ds_chunk = [0.0f32; BPM_BLOCK_DOWNSAMPLED_SAMPLES];
            let inv_2k = 0.5 / (BPM_DOWNSAMPLE_FACTOR as f32);
            for (di, slot) in ds_chunk.iter_mut().enumerate() {
                let base = di * BPM_DOWNSAMPLE_FACTOR;
                let mut acc = 0.0f32;
                for k in 0..BPM_DOWNSAMPLE_FACTOR {
                    acc += scrub_f32(line_l[base + k]) + scrub_f32(line_r[base + k]);
                }
                *slot = scrub_f32(acc * inv_2k);
            }
            if self.bpm_analysis_ring.try_push(ds_chunk).is_err() {
                let _ = self.bpm_analysis_ring.try_pop();
                let _ = self.bpm_analysis_ring.try_push(ds_chunk);
            }
        }

        let master_vu = VuMeter::from_stereo_block(&self.output.main_l, &self.output.main_r);
        self.blocks_processed = self.blocks_processed.saturating_add(1);
        self.sample_clock = block_end_sample;

        // 9. Update DspBudgetGovernor and perform graceful load shedding in Guard state.
        let elapsed_us = match explicit_elapsed_us {
            Some(us) => us,
            None => match wall_start {
                Some(t0) => t0.elapsed().as_secs_f32() * 1_000_000.0,
                None => 0.0,
            },
        };
        let gov_state = self.governor.observe_block_us(elapsed_us);
        if gov_state == BudgetGovernorState::Guard {
            let shed_tail = self.track_fx.shed_one_decaying_tail();
            let shed_voice = if !shed_tail {
                self.voices.shed_lowest_priority_voice()
            } else {
                false
            };
            if shed_tail || shed_voice {
                self.governor.record_shed_event();
            }
        }

        // 10. Publish lock-free telemetry snapshot (non-blocking drop-oldest on full ring).
        let arranger_section = if self.seq.arranger.playing {
            Some(self.seq.arranger.current_section)
        } else {
            None
        };
        let telemetry = RtTelemetry {
            focused_rack: self.focused_rack,
            rack_vu: rack_vus,
            active_rack_track_vu: active_rack_track_vus,
            master_vu,
            active_voices: self.voices.active_voice_count().min(u16::MAX as usize) as u16,
            active_fx_count: self.active_fx_count(),
            active_racks_mask: self.active_racks_mask,
            muted_zero_cost_mask: self.muted_zero_cost_mask(),
            dsp_load_pct: self.governor.dsp_load_pct(),
            xrun_count: self.governor.xrun_count(),
            budget_state: self.governor.state(),
            blocks_processed: self.blocks_processed,
            global_tick: self.seq.global_tick,
            pattern_launches_committed: self.pattern_launches_committed,
            racks_processed_blocks: self.racks_processed_blocks,
            last_eq_spectrum: self.last_eq_spectrum,
            focused_fx_visual: self.last_fx_visual,
            detected_input_bpm: self.detected_input_bpm,
            live_rec_active: self.seq.live_rec.is_recording_now(),
            arranger_section,
            sampler_state: self.live_sampler.state(),
            sampler_captured_frames: self.live_sampler.captured_frames().min(u32::MAX as usize)
                as u32,
        };
        self.last_telemetry = telemetry;
        if self.telemetry_ring.try_push(telemetry).is_err() {
            let _ = self.telemetry_ring.try_pop();
            let _ = self.telemetry_ring.try_push(telemetry);
        }

        &self.output
    }

    fn capture_focused_fx_visual_fallback(&self) -> Option<FxVisualSnapshot> {
        match self.focused_fx_target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx.slot_visual_snapshot(rack, track, slot.get())
            }
            FxSlotTarget::RackBus { rack, slot } => {
                let s = slot.index();
                if s < RACK_FX_SLOTS {
                    self.rack_parallel.units[rack.index()]
                        .borrow_mut_lockfree()
                        .and_then(|unit| unit.fx[s].visual_snapshot())
                } else {
                    None
                }
            }
            FxSlotTarget::SendBus { bus, slot } => {
                let s = slot.index();
                if s >= SEND_FX_SLOTS {
                    return None;
                }
                match bus.get() {
                    0 => self.send_a_fx[s].visual_snapshot(),
                    1 => self.send_b_fx[s].visual_snapshot(),
                    _ => None,
                }
            }
            FxSlotTarget::Master { slot } => {
                let s = slot.index();
                if s < MASTER_FX_SLOTS {
                    self.master_fx[s].visual_snapshot()
                } else {
                    None
                }
            }
        }
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Helper for creating a track FX slot target without boilerplate.
#[inline]
pub const fn track_fx_target(rack: RackId, track: TrackId, slot: u8) -> Option<FxSlotTarget> {
    if slot >= 3 {
        return None;
    }
    match FxSlotId::new(slot) {
        Some(slot_id) => Some(FxSlotTarget::Track {
            rack,
            track,
            slot: slot_id,
        }),
        None => None,
    }
}

/// Helper for creating a Send A (`0`) or Send B (`1`) FX slot target.
#[inline]
pub const fn send_fx_target(bus: u8, slot: u8) -> Option<FxSlotTarget> {
    if bus >= 2 || slot >= 3 {
        return None;
    }
    match (SendBusId::new(bus), FxSlotId::new(slot)) {
        (Some(bus_id), Some(slot_id)) => Some(FxSlotTarget::SendBus {
            bus: bus_id,
            slot: slot_id,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod b4b_tests {
    use super::*;
    use sp16_core::RackId;

    #[test]
    fn arm_mute_latch_bar_downbeat_toggle() {
        let mut engine = AudioEngine::new();
        engine.seq.play();
        engine.apply_command(RtCommand::ArmMuteLatch { armed: true });
        engine.apply_command(RtCommand::StageRackMute { rack: RackId::ZERO });
        let before = engine.seq.rack_muted_mask;
        let mut changed = false;
        for _ in 0..10_000 {
            let _ = engine.process_block();
            if engine.seq.rack_muted_mask != before {
                changed = true;
                break;
            }
        }
        assert!(changed, "ArmMuteLatch did not commit on bar downbeat");
        assert!((engine.seq.rack_muted_mask & 1) != 0);
    }

    #[test]
    fn midi_polyphony_steals_oldest_note() {
        let mut engine = AudioEngine::new();
        for i in 0..5u8 {
            engine.trigger_track_voice(RackId::ZERO, TrackId::ZERO, 100, 0, 0);
            // vary midi base note by setting? base note fixed 60; simulate distinct by direct?
            let _ = i;
        }
        // Count NoteOff events in midi_out_ring
        let mut note_offs = 0usize;
        while let Some(ev) = engine.midi_out_ring.try_pop() {
            if matches!(ev, MidiOutEvent::NoteOff { .. }) {
                note_offs += 1;
            }
        }
        assert!(note_offs >= 1, "expected oldest-note steal NoteOff");
    }

    #[test]
    fn xy_track_mask_default_all() {
        let engine = AudioEngine::new();
        assert_eq!(engine.xy_fx_params.track_mask, 0xFFFF);
    }

    #[test]
    fn plock_normalized_values_scale_to_cutoff_pan_and_target_domains() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let mut trig = SeqTrigger::empty();
        trig.rack = r0;
        trig.track = t0;
        trig.plock_mask = 0b0001_1111;
        trig.plock_values[0] = 0.5; // gain -> 1.0
        trig.plock_values[1] = 0.0; // pan -> -1.0
        trig.plock_values[2] = 0.5; // cutoff -> 20 * 1000^0.5 ~= 632.46 Hz
        trig.plock_values[3] = 0.5; // resonance -> 0.49
        trig.plock_values[4] = 0.25; // send A -> 0.25

        engine.apply_step_plocks_and_motion(&trig);
        let cfg = engine.track_config(r0, t0);
        assert!((cfg.filter_cutoff_hz - 632.4555).abs() < 1.0);
        assert!(cfg.filter_cutoff_hz > 20.0);
        assert!((cfg.pan - (-1.0)).abs() < 1e-6);
        assert!((cfg.gain - 1.0).abs() < 1e-6);
        assert!((cfg.filter_resonance - 0.49).abs() < 1e-6);
        assert!((cfg.send_a - 0.25).abs() < 1e-6);
    }

    #[test]
    fn motion_lanes_modulate_internal_track_params_and_interpolate() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let before_cutoff = engine.track_config(r0, t0).filter_cutoff_hz;
        let mut trig = SeqTrigger::empty();
        trig.rack = r0;
        trig.track = t0;
        trig.motion_values = [128, 64, 200, 0, 255, 64];
        engine.apply_step_plocks_and_motion(&trig);
        let cfg = *engine.track_config(r0, t0);
        let expected_cutoff = 20.0 * 1000.0_f32.powf(128.0 / 255.0);
        assert!((cfg.filter_cutoff_hz - expected_cutoff).abs() < 1.0);
        assert!((cfg.filter_resonance - (64.0 / 255.0) * 0.98).abs() < 1e-4);
        assert!((cfg.gain - (200.0 / 255.0) * 2.0).abs() < 1e-4);
        assert!(cfg.pan.abs() < 1e-6, "zero lane value must stay inactive");
        assert!((cfg.send_a - 1.0).abs() < 1e-4);
        assert!((cfg.send_b - (64.0 / 255.0)).abs() < 1e-3);

        engine.advance_motion_smoothing();
        let smoothed = *engine.track_config(r0, t0);
        assert!(
            smoothed.filter_cutoff_hz > expected_cutoff
                && smoothed.filter_cutoff_hz < before_cutoff,
            "motion lane must interpolate between previous and target value"
        );
    }

    #[test]
    fn note_followed_by_tie_sustains_across_both_steps() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let mut pat = PatternData::new();
        pat.set_length_steps(2);
        let mut note = StepEvent::trigger(100);
        note.gate_ticks = 240;
        let mut tie = StepEvent::tie();
        tie.gate_ticks = 240;
        pat.set_step(StepIdx::from_const(0), note);
        pat.set_step(StepIdx::from_const(1), tie);
        engine.set_pattern_data(r0, t0, pat);
        engine.apply_command(RtCommand::Play);

        let mut note_ons = 0usize;
        let mut note_offs_before_tie_end = 0usize;
        let mut note_offs_total = 0usize;
        for block in 0..220u32 {
            let _ = engine.process_block();
            while let Some(ev) = engine.pop_midi_out() {
                match ev {
                    MidiOutEvent::NoteOn { .. } => note_ons += 1,
                    MidiOutEvent::NoteOff { .. } => {
                        note_offs_total += 1;
                        if block < 165 {
                            note_offs_before_tie_end += 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        assert!(note_ons >= 1, "note step must trigger NoteOn");
        assert_eq!(
            note_offs_before_tie_end, 0,
            "tie step must sustain the note past the first step gate boundary"
        );
        assert!(
            note_offs_total >= 1,
            "note must still release after the tied step finishes"
        );
    }

    #[test]
    fn conditional_or_zero_probability_tie_does_not_extend_note() {
        for (label, cond, prob) in [
            ("zero_prob", TrigCondition::Always, 0u8),
            ("fill_inactive", TrigCondition::Fill, 100u8),
        ] {
            let mut engine = AudioEngine::new();
            let r0 = RackId::ZERO;
            let t0 = TrackId::ZERO;
            let mut pat = PatternData::new();
            pat.set_length_steps(2);
            let mut note = StepEvent::trigger(100);
            note.gate_ticks = 240;
            let mut tie = StepEvent::tie();
            tie.gate_ticks = 240;
            tie.condition = cond;
            tie.probability = prob;
            pat.set_step(StepIdx::from_const(0), note);
            pat.set_step(StepIdx::from_const(1), tie);
            engine.set_pattern_data(r0, t0, pat);
            engine.apply_command(RtCommand::Play);

            let mut note_offs_before_tie_end = 0usize;
            let mut note_offs_total = 0usize;
            for block in 0..220u32 {
                let _ = engine.process_block();
                while let Some(ev) = engine.pop_midi_out() {
                    if matches!(ev, MidiOutEvent::NoteOff { .. }) {
                        note_offs_total += 1;
                        if block < 165 {
                            note_offs_before_tie_end += 1;
                        }
                    }
                }
            }
            assert!(
                note_offs_before_tie_end >= 1,
                "{label}: conditional/probabilistic tie must not extend initial note"
            );
            assert!(note_offs_total >= 1, "{label}: note must still release");
        }
    }

    #[test]
    fn choke_and_mute_emit_midi_note_off_and_clear_pending_external_notes() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let t1 = TrackId::from_const(1);
        engine.apply_command(RtCommand::SetTrackChokeGroup {
            rack: r0,
            track: t0,
            group: 1,
        });
        engine.apply_command(RtCommand::SetTrackChokeGroup {
            rack: r0,
            track: t1,
            group: 1,
        });
        engine.tracks[0][0].midi_base_note = 60;
        engine.tracks[0][0].midi_channel = 3;

        engine.midi_poly_tracker[0][0][0] = Some(60);
        let _ = engine.note_off_scheduler.schedule(NoteOffEvent {
            due_sample: 1_000_000,
            rack: r0,
            track: t0,
            note: 60,
            voice_tag: u32::MAX,
            choke_group: 1,
        });
        while engine.pop_midi_out().is_some() {}

        // Trigger peer track in same choke group: cancels t0 pending note-off and emits NoteOff.
        engine.apply_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t1,
            velocity: 100,
            pitch_semitones: 0,
            sample_offset: 0,
        });
        let mut got_choke_note_off = false;
        while let Some(ev) = engine.pop_midi_out() {
            if let MidiOutEvent::NoteOff { channel, note, .. } = ev {
                if channel == 3 && note == 60 {
                    got_choke_note_off = true;
                }
            }
        }
        assert!(got_choke_note_off, "choke did not emit MIDI NoteOff");
        assert_eq!(engine.midi_poly_tracker[0][0][0], None);
        assert_eq!(engine.note_off_scheduler.len(), 0);

        // Mute path cancels pending note-offs too.
        engine.midi_poly_tracker[0][0][0] = Some(60);
        let _ = engine.note_off_scheduler.schedule(NoteOffEvent {
            due_sample: 1_000_001,
            rack: r0,
            track: t0,
            note: 60,
            voice_tag: u32::MAX,
            choke_group: 1,
        });
        while engine.pop_midi_out().is_some() {}
        engine.apply_command(RtCommand::SetTrackMute {
            rack: r0,
            track: t0,
            muted: true,
        });
        let mut got_mute_note_off = false;
        while let Some(ev) = engine.pop_midi_out() {
            if let MidiOutEvent::NoteOff { channel, note, .. } = ev {
                if channel == 3 && note == 60 {
                    got_mute_note_off = true;
                }
            }
        }
        assert!(got_mute_note_off, "mute did not emit MIDI NoteOff");
        assert_eq!(engine.midi_poly_tracker[0][0][0], None);
        assert_eq!(engine.note_off_scheduler.len(), 0);
    }

    #[test]
    fn cross_track_sidechain_is_order_independent_previous_block_snapshot() {
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let t1 = TrackId::from_const(1);
        let n0 = SidechainNode::Track {
            rack: r0,
            track: t0,
        };
        let n1 = SidechainNode::Track {
            rack: r0,
            track: t1,
        };
        let mut global = vec![Block64Stereo::silent(); SIDECHAIN_NODE_COUNT];
        global[n0.index()] = Block64Stereo {
            left: [0.10; BLOCK_FRAMES],
            right: [0.10; BLOCK_FRAMES],
        };
        global[n1.index()] = Block64Stereo {
            left: [0.20; BLOCK_FRAMES],
            right: [0.20; BLOCK_FRAMES],
        };

        let mut graph_0_to_1 = SidechainGraph::new();
        assert_eq!(graph_0_to_1.connect(n0, n1), Ok(()));
        let mut unit_a = RackDspUnit::new(r0);
        unit_a.track_taps[0] = Block64Stereo {
            left: [9.0; BLOCK_FRAMES],
            right: [9.0; BLOCK_FRAMES],
        };
        unit_a.track_taps[1] = Block64Stereo {
            left: [9.0; BLOCK_FRAMES],
            right: [9.0; BLOCK_FRAMES],
        };
        assert!(unit_a.fill_sidechain_key(n1, &graph_0_to_1, &global, &global, &global));
        assert!((unit_a.sc_l[0] - 0.10).abs() < 1e-5);

        let mut graph_1_to_0 = SidechainGraph::new();
        assert_eq!(graph_1_to_0.connect(n1, n0), Ok(()));
        let mut unit_b = RackDspUnit::new(r0);
        unit_b.track_taps[0] = Block64Stereo {
            left: [9.0; BLOCK_FRAMES],
            right: [9.0; BLOCK_FRAMES],
        };
        unit_b.track_taps[1] = Block64Stereo {
            left: [9.0; BLOCK_FRAMES],
            right: [9.0; BLOCK_FRAMES],
        };
        assert!(unit_b.fill_sidechain_key(n0, &graph_1_to_0, &global, &global, &global));
        assert!((unit_b.sc_l[0] - 0.20).abs() < 1e-5);
    }

    #[test]
    fn set_pattern_swing_updates_rt_sequencer_and_active_pattern() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let mut pat = PatternData::new();
        pat.set_swing_pct(50);
        engine.set_pattern_data(r0, t0, pat);

        engine.apply_command(RtCommand::SetPatternSwing {
            rack: r0,
            track: t0,
            swing_pct: 67,
        });
        assert_eq!(engine.seq.track(r0, t0).swing_pct, 67);
        assert_eq!(engine.pattern_data(r0, t0).swing_pct, 67);
    }
}

#[cfg(test)]
mod pr25_tests {
    use super::*;
    use sp16_core::{RackId, TrackId};

    #[test]
    fn sync_arranger_sections_preserves_playing_and_reapplies_mask_and_patterns() {
        let mut engine = AudioEngine::new();
        let mut patterns = [0u8; RACK_COUNT];
        patterns[1] = 3;
        let first = [ArrangerRtSection::with_config(8, 1, 0b0001, patterns, None)];
        engine.sync_arranger_sections(&first);
        engine.apply_command(RtCommand::StartSongFromSection(0));
        assert!(engine.seq.arranger.playing);
        assert_eq!(engine.seq.rack_muted_mask, !0b0001);
        engine.seq.arranger.current_bar = 3;

        let mut updated_patterns = [0u8; RACK_COUNT];
        updated_patterns[1] = 3;
        let updated = [ArrangerRtSection::with_config(
            2,
            1,
            0b0010,
            updated_patterns,
            None,
        )];
        engine.sync_arranger_sections(&updated);
        assert!(engine.seq.arranger.playing);
        assert_eq!(engine.seq.arranger.current_section, 0);
        assert_eq!(engine.seq.arranger.current_bar, 1);
        assert_eq!(engine.seq.rack_muted_mask, !0b0010);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::ZERO;
        assert_eq!(engine.seq.track(r1, t0).pattern_index, 3);
    }

    #[test]
    fn sync_empty_arranger_restores_pre_song_mask_bpm_and_clears_saved_state() {
        let mut engine = AudioEngine::new();
        engine.seq.rack_muted_mask = 0b0001;
        engine.seq.bpm_x100 = 11_500;
        let sections = [ArrangerRtSection::with_config(
            2,
            1,
            0b0100,
            [0u8; RACK_COUNT],
            Some(14_000),
        )];
        engine.sync_arranger_sections(&sections);
        engine.apply_command(RtCommand::StartSongFromSection(0));
        assert_eq!(engine.seq.bpm_x100, 14_000);
        assert_eq!(engine.seq.rack_muted_mask, !0b0100);
        assert!(engine.seq.arranger.has_saved_pre_song_state);

        engine.sync_arranger_sections(&[]);
        assert!(!engine.seq.arranger.playing);
        assert_eq!(engine.seq.rack_muted_mask, 0b0001);
        assert_eq!(engine.seq.bpm_x100, 11_500);
        assert!(!engine.seq.arranger.has_saved_pre_song_state);
    }

    #[test]
    fn stop_panic_and_global_panic_drain_all_note_offs_past_old_64_scratch_limit() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        engine.tracks[0][0].midi_channel = 5;
        assert!(engine.due_note_offs_scratch.len() >= MAX_PENDING_NOTE_OFFS);

        for cmd in [RtCommand::Stop, RtCommand::Panic, RtCommand::GlobalPanic] {
            for i in 0..100u32 {
                engine.midi_poly_tracker[0][0][0] = Some(60);
                let _ = engine.note_off_scheduler.schedule(NoteOffEvent {
                    due_sample: 1_000_000 + u64::from(i),
                    rack: r0,
                    track: t0,
                    note: 60 + (i % 12) as u8,
                    voice_tag: u32::MAX,
                    choke_group: 0,
                });
            }
            assert_eq!(engine.note_off_scheduler.len(), 100);
            while engine.pop_midi_out().is_some() {}
            engine.apply_command(cmd);
            let mut note_offs = 0usize;
            while let Some(ev) = engine.pop_midi_out() {
                if let MidiOutEvent::NoteOff { channel, .. } = ev {
                    assert_eq!(channel, 5);
                    note_offs += 1;
                }
            }
            assert_eq!(note_offs, 100);
            assert_eq!(engine.note_off_scheduler.len(), 0);
            assert_eq!(engine.midi_poly_tracker[0][0][0], None);
        }
    }

    #[test]
    fn sidechain_taps_double_buffer_zeros_skipped_racks_and_swaps() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let node = SidechainNode::Track {
            rack: r0,
            track: t0,
        };
        assert_eq!(
            engine.sidechain.connect(node, SidechainNode::Master),
            Ok(())
        );
        engine.active_racks_mask = 0;
        engine.next_sidechain_taps[node.index()] = Block64Stereo {
            left: [0.5; BLOCK_FRAMES],
            right: [0.5; BLOCK_FRAMES],
        };
        engine.process_block();
        assert!(engine.prev_sidechain_taps[node.index()]
            .left
            .iter()
            .all(|&v| v == 0.0));
        assert!(engine.prev_sidechain_taps[node.index()]
            .right
            .iter()
            .all(|&v| v == 0.0));
    }
}

#[cfg(test)]
mod convergence_c37_empty_trigger_tests {
    use super::*;

    #[test]
    fn empty_pad_in_choke_group_chokes_internal_voice_and_emits_midi() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let t1 = TrackId::from_const(1);

        engine.tracks[0][0].choke_group = 1;
        engine.tracks[0][0].midi_channel = 3;
        engine.tracks[0][0].midi_base_note = 60;
        engine.tracks[0][0].sample_slot = Some(0);
        assert!(engine
            .samples
            .insert(0, SampleBuffer::from_mono(&[0.5; 64])));

        engine.tracks[0][1].choke_group = 1;
        engine.tracks[0][1].midi_channel = 4;
        engine.tracks[0][1].midi_base_note = 67;
        engine.tracks[0][1].sample_slot = None;

        let sample_alloc = engine.trigger_track_voice(r0, t0, 100, 0, 0);
        assert!(sample_alloc.is_some());
        let Some(alloc) = sample_alloc else {
            return;
        };
        while engine.pop_midi_out().is_some() {}

        let _ = engine.note_off_scheduler.schedule(NoteOffEvent {
            due_sample: 1_000_000,
            rack: r0,
            track: t0,
            note: 60,
            voice_tag: u32::MAX,
            choke_group: 1,
        });
        engine.midi_poly_tracker[0][0][0] = Some(60);
        assert_eq!(engine.note_off_scheduler.len(), 1);
        while engine.pop_midi_out().is_some() {}

        assert!(engine.trigger_track_voice(r0, t1, 100, 0, 0).is_none());
        assert_eq!(engine.note_off_scheduler.len(), 0);
        assert_eq!(engine.midi_poly_tracker[0][0][0], None);
        assert_eq!(engine.midi_poly_tracker[0][1][0], Some(67));
        assert_eq!(engine.voices.choke_events(), 1);

        let choked = engine.voices.voice(alloc.voice_index);
        assert!(choked.is_some());
        if let Some(voice) = choked {
            assert!(voice.active);
            assert_eq!(voice.fade_out_16_rem, 16);
            assert!(voice.is_releasing());
        }

        let mut saw_note_on_t1 = false;
        let mut saw_cancelled_note_off_t0 = false;
        while let Some(ev) = engine.pop_midi_out() {
            match ev {
                MidiOutEvent::NoteOn { channel, note, .. } if channel == 4 && note == 67 => {
                    saw_note_on_t1 = true
                }
                MidiOutEvent::NoteOff { channel, note, .. } if channel == 3 && note == 60 => {
                    saw_cancelled_note_off_t0 = true
                }
                _ => {}
            }
        }
        assert!(saw_note_on_t1);
        assert!(saw_cancelled_note_off_t0);

        let _ = engine.process_block();
        assert_eq!(engine.voices.active_voice_count(), 0);
    }
}

#[cfg(test)]
mod bm01_idle_sleep_tests {
    use super::*;

    #[test]
    fn idle_unmuted_engine_sleeps_all_racks_and_separates_muted_zero_cost_mask() {
        let mut engine = AudioEngine::new();
        assert_eq!(engine.active_racks_mask(), 0xFFFF);

        // Run up to 8 idle blocks (transport stopped, 0 voices, 0 FX).
        for _ in 0..8 {
            let _ = engine.process_block();
        }
        assert_eq!(
            engine.active_racks_mask(),
            0,
            "all 16 idle unmuted racks must enter 2D Idle-Sleep within <= 8 blocks"
        );
        for r in 0..RACK_COUNT {
            assert_eq!(
                engine.active_tracks_mask(RackId::clamped(r as u8)),
                0,
                "all 16 tracks on idle rack {r} must sleep"
            );
        }
        // Unmuted silent racks must NOT set muted_zero_cost_mask!
        assert_eq!(engine.muted_zero_cost_mask(), 0);
        assert_eq!(engine.last_telemetry().muted_zero_cost_mask, 0);

        // ForkJoin worker wakes and racks_processed_blocks must completely stop incrementing!
        let wakes_before = engine.fork_join_worker_wakes();
        let racks_before = engine.racks_processed_blocks();
        for _ in 0..32 {
            let _ = engine.process_block();
        }
        assert_eq!(
            engine.fork_join_worker_wakes(),
            wakes_before,
            "ForkJoin Core 1 worker must not wake when all racks are sleeping"
        );
        assert_eq!(
            engine.racks_processed_blocks(),
            racks_before,
            "no rack DSP blocks may run when all racks are sleeping"
        );

        // Now mute racks 2 and 5 while silent -> muted_zero_cost_mask must reflect ONLY muted sleeping racks!
        let r2 = RackId::from_const(2);
        let r5 = RackId::from_const(5);
        assert!(engine
            .push_command(RtCommand::SetRackMute {
                rack: r2,
                muted: true,
            })
            .is_ok());
        assert!(engine
            .push_command(RtCommand::SetRackMute {
                rack: r5,
                muted: true,
            })
            .is_ok());
        let _ = engine.process_block();
        let expected_muted = (1u16 << 2) | (1u16 << 5);
        assert_eq!(engine.active_racks_mask(), 0);
        assert_eq!(engine.muted_zero_cost_mask(), expected_muted);
        assert_eq!(engine.last_telemetry().muted_zero_cost_mask, expected_muted);
    }

    #[test]
    fn trigger_track_from_all_sleep_wakes_only_target_rack_and_track_and_renders_audio() {
        let mut engine = AudioEngine::new();
        let target_rack = RackId::from_const(3);
        let target_track = TrackId::from_const(7);

        let tone = [0.6f32; 256];
        assert!(engine
            .load_track_sample_mono(target_rack, target_track, &tone)
            .is_ok());

        // Settle completely into all-sleep.
        for _ in 0..8 {
            let _ = engine.process_block();
        }
        assert_eq!(engine.active_racks_mask(), 0);
        assert_eq!(engine.active_tracks_mask(target_rack), 0);

        // Trigger ONLY (target_rack, target_track) via RtCommand::TriggerTrack.
        assert!(engine
            .push_command(RtCommand::TriggerTrack {
                rack: target_rack,
                track: target_track,
                velocity: 127,
                pitch_semitones: 0,
                sample_offset: 0,
            })
            .is_ok());

        let out = engine.process_block();
        let main_peak = stereo_peak(&out.main_l, &out.main_r);
        assert!(
            main_peak > 0.1,
            "TriggerTrack from all-sleep must render audible signal in block 1, got peak={main_peak}"
        );
        assert_eq!(
            engine.active_racks_mask(),
            1u16 << target_rack.index(),
            "only the triggered rack may wake"
        );
        assert_eq!(
            engine.active_tracks_mask(target_rack),
            1u16 << target_track.index(),
            "only the triggered track on the target rack may wake"
        );
        for r in 0..RACK_COUNT {
            if r != target_rack.index() {
                assert_eq!(
                    engine.active_tracks_mask(RackId::clamped(r as u8)),
                    0,
                    "unrelated rack {r} must stay completely asleep"
                );
            }
        }

        // After sample finishes (4 blocks) + 4 silent blocks, engine returns cleanly to all-sleep.
        for _ in 0..12 {
            let _ = engine.process_block();
        }
        assert_eq!(engine.active_racks_mask(), 0);
        assert_eq!(engine.active_tracks_mask(target_rack), 0);
        assert_eq!(engine.muted_zero_cost_mask(), 0);
    }

    #[test]
    fn bm01_wake_helpers_cover_fx_sidechain_prophet6_and_sample_bindings() {
        let mut engine = AudioEngine::new();
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert_eq!(engine.active_racks_mask(), 0);

        let rack = RackId::from_const(3);
        let track = TrackId::from_const(5);
        let slot = FxSlotId::from_const(0);

        engine.wake_fx_target(FxSlotTarget::Track { rack, track, slot });
        assert_ne!(engine.active_racks_mask() & (1u16 << rack.index()), 0);
        assert_ne!(engine.active_tracks_mask(rack) & (1u16 << track.index()), 0);
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert_eq!(engine.active_racks_mask(), 0);

        engine.wake_fx_target(FxSlotTarget::RackBus { rack, slot });
        assert_ne!(engine.active_racks_mask() & (1u16 << rack.index()), 0);
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert_eq!(engine.active_racks_mask(), 0);

        engine.wake_fx_target(FxSlotTarget::SendBus {
            bus: SendBusId::from_const(0),
            slot,
        });
        engine.wake_fx_target(FxSlotTarget::Master { slot });
        assert_eq!(engine.active_racks_mask(), 0);

        engine.wake_sidechain_node(SidechainNode::Track { rack, track });
        assert_ne!(engine.active_racks_mask() & (1u16 << rack.index()), 0);
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert_eq!(engine.active_racks_mask(), 0);

        engine.wake_sidechain_node(SidechainNode::Rack(rack));
        assert_ne!(engine.active_racks_mask() & (1u16 << rack.index()), 0);
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert_eq!(engine.active_racks_mask(), 0);

        engine.wake_sidechain_node(SidechainNode::Send(SendBusId::from_const(1)));
        engine.wake_sidechain_node(SidechainNode::Master);
        assert_eq!(engine.active_racks_mask(), 0);

        engine.wake_prophet6_owner(Prophet6Owner::Track(rack, track));
        assert_ne!(engine.active_racks_mask() & (1u16 << rack.index()), 0);
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert_eq!(engine.active_racks_mask(), 0);

        engine.wake_prophet6_owner(Prophet6Owner::Rack(rack));
        assert_ne!(engine.active_racks_mask() & (1u16 << rack.index()), 0);
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert_eq!(engine.active_racks_mask(), 0);

        engine.wake_prophet6_owner(Prophet6Owner::Master);
        engine.wake_prophet6_owner(Prophet6Owner::None);
        assert_eq!(engine.active_racks_mask(), 0);

        let sample_rack = RackId::from_const(2);
        let sample_track = TrackId::from_const(1);
        let sample_slot = match engine.load_track_sample_mono(
            sample_rack,
            sample_track,
            &[0.0, 0.1, -0.1, 0.0],
        ) {
            Ok(slot) => slot,
            Err(_) => unreachable!(),
        };
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert_eq!(engine.active_racks_mask(), 0);

        engine.wake_tracks_bound_to_sample(sample_slot);
        assert_ne!(
            engine.active_racks_mask() & (1u16 << sample_rack.index()),
            0
        );
        assert_ne!(
            engine.active_tracks_mask(sample_rack) & (1u16 << sample_track.index()),
            0
        );
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert_eq!(engine.active_racks_mask(), 0);

        engine.apply_command(RtCommand::SetRackSends {
            rack: sample_rack,
            send_a: 0.25,
            send_b: 0.5,
        });
        assert_ne!(
            engine.active_racks_mask() & (1u16 << sample_rack.index()),
            0
        );
    }
}
