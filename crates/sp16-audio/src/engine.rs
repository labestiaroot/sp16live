//! Lock-free `16x16` Real-Time Audio Engine (`AudioEngine`).
//!
//! Coordinates:
//! - Lock-free SPSC `RtRing<RtCommand, 256>` (UI -> RT) and `RtRing<RtTelemetry, 64>` (RT -> UI)
//! - Phase-locked `sp16_seq::SequencerGrid` (`960 PPQ` across all `16x16` cells)
//! - 64-voice [`GlobalVoicePool`] (per-rack ChokeGroup `1..=8`, 4-tier anti-click stealing)
//! - Muted-Rack Zero-Cost Gate (`active_racks_mask`, `4` silent blocks `< -90 dBFS`)
//! - Core 1 lazy-wake [`ForkJoinPool`] (`FORK_THRESHOLD = 4`, `100 us` bounded inline fallback)
//! - 64-slot [`ActiveTrackFxPool`] (`16x16x3`, Stock + M2 Studio FX, 441-sample clickless swap)
//! - Rack FX (`3`/rack), Send A (`3`), Send B (`3`), Master (`4`) buses + `StudioEqFx` 32-bin FFT
//! - Cycle-guarded [`SidechainGraph`] (`INV-V3-15`) & sparse 2D [`ModMatrixGrid`] (`16x16x16`)
//! - Exclusive [`Prophet6Arbiter`] (`maxActive = 1`, `pin133_locked_zero = true`, `256`-sample handoff)
//! - 2D [`OutputRouter`] (`[[OutputRoute; 16]; 16]` + `SelectorFade`) -> 16ch TDM + Stereo Main/Cue
//! - [`DspBudgetGovernor`] (80% Warn, 85% Guard shedding, <75% Nominal hysteresis)
//! - `RtCommand::GlobalPanic` (`SHIFT + STOP`) 16-sample anti-click silence + trigger/launch reset
//! - Zero heap allocations in `process_block*` (enforced under `--features rt-audit`).

use std::sync::{Arc, Mutex};
use std::time::Instant;

use sp16_core::{FxSlotId, FxSlotTarget, RackId, SendBusId, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_dsp::{
    equal_power_gains, mix_add_gain, peak_abs, scrub_f32, scrub_stereo_block, AhdsrParams,
    Block64Stereo, FxParams, ModDest, ModEvalOutput, ModMatrixGrid, ModSource, ModSourcesInput,
    PlaybackMode, SidechainCycleError, SidechainGraph, SidechainNode, StockFxKind, StudioFxKind,
    SvfMode, BLOCK_FRAMES, SAMPLE_RATE_HZ, SIDECHAIN_NODE_COUNT,
};
use sp16_seq::{SeqTrigger, SequencerGrid};

use crate::commands::{RtCommand, RtTelemetry, VuMeter};
use crate::fork_join::{ForkJoinPool, ForkJoinStats, ForkJoinTask};
use crate::fx_pool::{
    alloc_bus_fx_slots, ActiveTrackFxPool, BusFxSlot, FxPoolError, FxSlotKind, MASTER_FX_SLOTS,
    RACK_FX_SLOTS, SEND_FX_SLOTS, TRACK_FX_SLOTS,
};
use crate::governor::{BudgetGovernorState, DspBudgetGovernor};
use crate::prophet6::{Prophet6Arbiter, Prophet6Owner, Prophet6PingReport};
use crate::router::{BlockOutput, OutputRouter, TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R};
use crate::rt_ring::RtRing;
use crate::stream_ring::AudioIoSink;
use crate::voice::{
    GlobalVoicePool, SampleBank, SampleBuffer, VoiceAllocation, VoiceTriggerParams, MAX_CHOKE_GROUP,
};

/// Muted-Rack Zero-Cost Gate silence threshold (`-90 dBFS` ~= `3.1622777e-5` linear).
pub const MUTED_RACK_SILENCE_THRESHOLD: f32 = 3.162_277_7e-5;

/// Consecutive silent 64-frame blocks required before clearing a muted rack's active bit (`INV-V3-02`).
pub const MUTED_RACK_SILENT_BLOCKS_REQUIRED: u8 = 4;

/// Command ring capacity (UI/Model -> Audio RT).
pub const CMD_RING_CAPACITY: usize = 256;

/// Telemetry ring capacity (Audio RT -> UI/Model).
pub const TELEMETRY_RING_CAPACITY: usize = 64;

const MAX_TRIGGERS_PER_BLOCK: usize = 128;
const MAX_SIDECHAIN_SOURCES_PER_NODE: usize = 16;

/// Errors returned by direct engine configuration calls.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum AudioEngineError {
    FxPool(FxPoolError),
    InvalidFxSlot,
    InvalidSendBus,
    InvalidSampleSlot,
    DspBudgetGuard,
    SidechainCycle(SidechainCycleError),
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

/// Per-track DSP & mix settings for one cell of the `16x16` grid.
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
    // Normalize equal-power curve so center pan (0.0) delivers unity gain (1.0, 1.0).
    let norm = core::f32::consts::SQRT_2;
    let gl = (pl * norm).min(core::f32::consts::SQRT_2);
    let gr = (pr * norm).min(core::f32::consts::SQRT_2);
    (scrub_f32(gain * gl), scrub_f32(gain * gr))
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

/// Disjoint per-rack DSP unit executed across Core 3 & Core 1 `ForkJoin` worker.
struct RackDspUnit {
    fx: Box<[BusFxSlot]>,
    buf_l: [f32; BLOCK_FRAMES],
    buf_r: [f32; BLOCK_FRAMES],
    sc_l: [f32; BLOCK_FRAMES],
    sc_r: [f32; BLOCK_FRAMES],
    has_sidechain: bool,
    gain: f32,
    pan: f32,
    vu: VuMeter,
    last_eq_spectrum: Option<[f32; 32]>,
}

impl RackDspUnit {
    fn new() -> Self {
        Self {
            fx: alloc_bus_fx_slots(RACK_FX_SLOTS),
            buf_l: [0.0; BLOCK_FRAMES],
            buf_r: [0.0; BLOCK_FRAMES],
            sc_l: [0.0; BLOCK_FRAMES],
            sc_r: [0.0; BLOCK_FRAMES],
            has_sidechain: false,
            gain: 1.0,
            pan: 0.0,
            vu: VuMeter::SILENT,
            last_eq_spectrum: None,
        }
    }
}

struct RackParallelTask {
    units: Box<[Mutex<RackDspUnit>]>,
}

impl RackParallelTask {
    fn new() -> Self {
        let mut units = Vec::with_capacity(RACK_COUNT);
        for _ in 0..RACK_COUNT {
            units.push(Mutex::new(RackDspUnit::new()));
        }
        Self {
            units: units.into_boxed_slice(),
        }
    }
}

impl ForkJoinTask for RackParallelTask {
    fn execute_rack(&self, rack_index: u8, _on_worker: bool) {
        let r = usize::from(rack_index);
        if r >= self.units.len() {
            return;
        }
        let mut unit = match self.units[r].lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };

        let RackDspUnit {
            fx,
            buf_l,
            buf_r,
            sc_l,
            sc_r,
            has_sidechain,
            gain,
            pan,
            vu,
            last_eq_spectrum,
        } = &mut *unit;

        *last_eq_spectrum = None;
        for slot in fx.iter_mut() {
            if *has_sidechain {
                slot.process_block_sidechain(buf_l, buf_r, sc_l, sc_r);
            } else {
                slot.process_block(buf_l, buf_r);
            }
            if let Some(spec) = slot.eq_spectrum() {
                *last_eq_spectrum = Some(*spec);
            }
        }

        let (rgl, rgr) = stereo_pan_gains(*gain, *pan);
        for i in 0..BLOCK_FRAMES {
            buf_l[i] = scrub_f32(buf_l[i] * rgl);
            buf_r[i] = scrub_f32(buf_r[i] * rgr);
        }
        let _ = scrub_stereo_block(buf_l, buf_r);
        *vu = VuMeter::from_stereo_block(buf_l, buf_r);
    }
}

/// Complete lock-free `16x16` Real-Time Audio Engine (`SP16:LIVE v3` M1 + M2).
pub struct AudioEngine {
    pub cmd_ring: RtRing<RtCommand, CMD_RING_CAPACITY>,
    pub telemetry_ring: RtRing<RtTelemetry, TELEMETRY_RING_CAPACITY>,
    pub seq: SequencerGrid,
    pub samples: SampleBank,
    pub voices: GlobalVoicePool,
    pub track_fx: ActiveTrackFxPool,
    rack_parallel: Arc<RackParallelTask>,
    fork_join: ForkJoinPool<RackParallelTask>,
    send_a_fx: Box<[BusFxSlot]>,
    send_b_fx: Box<[BusFxSlot]>,
    master_fx: Box<[BusFxSlot]>,
    pub sidechain: Box<SidechainGraph>,
    pub mod_matrix: Box<ModMatrixGrid>,
    pub prophet6: Prophet6Arbiter,
    pub router: OutputRouter,
    pub governor: DspBudgetGovernor,

    tracks: [[TrackAudioConfig; TRACK_COUNT]; RACK_COUNT],
    racks: [RackAudioConfig; RACK_COUNT],
    mod_sources: Box<[[ModSourcesInput; TRACK_COUNT]; RACK_COUNT]>,
    last_mod_eval: Box<[[ModEvalOutput; TRACK_COUNT]; RACK_COUNT]>,
    sidechain_taps: Box<[Block64Stereo]>,
    send_a_return_gain: f32,
    send_b_return_gain: f32,
    master_gain: f32,
    cue_gain: f32,

    focused_rack: RackId,
    active_racks_mask: u16,
    silent_blocks: [u8; RACK_COUNT],
    blocks_processed: u64,
    racks_processed_blocks: u64,
    mod_eval_count: u64,
    global_panic_count: u64,
    suppress_triggers_this_block: bool,
    last_eq_spectrum: [f32; 32],

    // Pre-allocated RT scratch buffers (zero heap allocations inside process_block).
    trigger_scratch: [SeqTrigger; MAX_TRIGGERS_PER_BLOCK],
    sc_sources_scratch: [SidechainNode; MAX_SIDECHAIN_SOURCES_PER_NODE],
    track_l: [f32; BLOCK_FRAMES],
    track_r: [f32; BLOCK_FRAMES],
    rack_l: [f32; BLOCK_FRAMES],
    rack_r: [f32; BLOCK_FRAMES],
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

impl AudioEngine {
    /// Construct the complete `16x16` audio engine and allocate all fixed pools once off-RT.
    pub fn new() -> Self {
        let tracks = core::array::from_fn(|r| {
            core::array::from_fn(|t| {
                TrackAudioConfig::with_default_slot((r * TRACK_COUNT + t) as u16)
            })
        });

        let rack_parallel = Arc::new(RackParallelTask::new());
        let fork_join = ForkJoinPool::new(Arc::clone(&rack_parallel));

        let mut sc_taps = Vec::with_capacity(SIDECHAIN_NODE_COUNT);
        for _ in 0..SIDECHAIN_NODE_COUNT {
            sc_taps.push(Block64Stereo::silent());
        }

        Self {
            cmd_ring: RtRing::new(),
            telemetry_ring: RtRing::new(),
            seq: SequencerGrid::new(),
            samples: SampleBank::new(),
            voices: GlobalVoicePool::new(),
            track_fx: ActiveTrackFxPool::new(),
            rack_parallel,
            fork_join,
            send_a_fx: alloc_bus_fx_slots(SEND_FX_SLOTS),
            send_b_fx: alloc_bus_fx_slots(SEND_FX_SLOTS),
            master_fx: alloc_bus_fx_slots(MASTER_FX_SLOTS),
            sidechain: Box::new(SidechainGraph::new()),
            mod_matrix: Box::new(ModMatrixGrid::new()),
            prophet6: Prophet6Arbiter::new(),
            router: OutputRouter::new(),
            governor: DspBudgetGovernor::new(),

            tracks,
            racks: [RackAudioConfig::default(); RACK_COUNT],
            mod_sources: Box::new([[ModSourcesInput::ZERO; TRACK_COUNT]; RACK_COUNT]),
            last_mod_eval: Box::new([[ModEvalOutput::ZERO; TRACK_COUNT]; RACK_COUNT]),
            sidechain_taps: sc_taps.into_boxed_slice(),
            send_a_return_gain: 1.0,
            send_b_return_gain: 1.0,
            master_gain: 1.0,
            cue_gain: 1.0,

            focused_rack: RackId::ZERO,
            active_racks_mask: 0xFFFF,
            silent_blocks: [0; RACK_COUNT],
            blocks_processed: 0,
            racks_processed_blocks: 0,
            mod_eval_count: 0,
            global_panic_count: 0,
            suppress_triggers_this_block: false,
            last_eq_spectrum: [0.0; 32],

            trigger_scratch: [SeqTrigger::empty(); MAX_TRIGGERS_PER_BLOCK],
            sc_sources_scratch: [SidechainNode::Master; MAX_SIDECHAIN_SOURCES_PER_NODE],
            track_l: [0.0; BLOCK_FRAMES],
            track_r: [0.0; BLOCK_FRAMES],
            rack_l: [0.0; BLOCK_FRAMES],
            rack_r: [0.0; BLOCK_FRAMES],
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

    #[inline]
    pub const fn last_telemetry(&self) -> &RtTelemetry {
        &self.last_telemetry
    }

    #[inline]
    pub const fn last_output(&self) -> &BlockOutput {
        &self.output
    }

    #[inline]
    pub const fn last_eq_spectrum(&self) -> &[f32; 32] {
        &self.last_eq_spectrum
    }

    #[inline]
    pub const fn active_racks_mask(&self) -> u16 {
        self.active_racks_mask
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

    /// Deterministic Chaos Domain 5 test hook: inject a stall into the engine's Core 1 ForkJoin worker.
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

    /// Connect a directed sidechain route `src -> dst` validated by [`SidechainGraph`] (`INV-V3-15`).
    ///
    /// Rejects self-loops and multi-hop cycles cleanly without mutating the graph.
    pub fn connect_sidechain(
        &mut self,
        src: SidechainNode,
        dst: SidechainNode,
    ) -> Result<(), AudioEngineError> {
        self.sidechain.connect(src, dst)?;
        Ok(())
    }

    /// Remove a directed sidechain route `src -> dst`.
    pub fn disconnect_sidechain(&mut self, src: SidechainNode, dst: SidechainNode) -> bool {
        self.sidechain.disconnect(src, dst)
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
        self.mod_matrix
            .set_slot(rack, track, slot_idx, source, dest, depth, enabled)
    }

    /// Clear one slot (`0..16`) of `(rack, track)`'s `ModMatrixGrid`.
    pub fn clear_mod_slot(&mut self, rack: RackId, track: TrackId, slot_idx: usize) {
        self.mod_matrix.clear_slot(rack, track, slot_idx);
    }

    /// Set the real-time modulation source sample values for `(rack, track)`.
    #[inline]
    pub fn set_track_mod_sources(&mut self, rack: RackId, track: TrackId, inputs: ModSourcesInput) {
        self.mod_sources[rack.index()][track.index()] = inputs;
    }

    /// Inspect the last evaluated modulation deltas for `(rack, track)`.
    #[inline]
    pub fn last_mod_eval(&self, rack: RackId, track: TrackId) -> ModEvalOutput {
        self.last_mod_eval[rack.index()][track.index()]
    }

    /// Claim exclusive Prophet-6 AFS ownership (`maxActive = 1`, `256`-sample handoff fade).
    pub fn claim_prophet6(&mut self, owner: Prophet6Owner) {
        self.prophet6.claim(owner);
        match owner {
            Prophet6Owner::Rack(r) | Prophet6Owner::Track(r, _) => self.wake_rack(r),
            Prophet6Owner::Master | Prophet6Owner::None => {}
        }
    }

    /// Release exclusive Prophet-6 AFS ownership back to [`Prophet6Owner::None`].
    pub fn release_prophet6(&mut self) {
        self.prophet6.release();
    }

    /// Toggle digital bypass on Prophet-6 AFS (never touches `GPIO5_IO05` pin `133`, `ERR-11`).
    pub fn set_prophet6_bypass(&mut self, bypassed: bool) {
        self.prophet6.set_bypass(bypassed);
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

    /// Load a mono PCM buffer into `slot` (off-RT setup).
    pub fn load_sample_mono(&mut self, slot: u16, samples: &[f32]) -> Result<(), AudioEngineError> {
        if self.samples.insert(slot, SampleBuffer::from_mono(samples)) {
            Ok(())
        } else {
            Err(AudioEngineError::InvalidSampleSlot)
        }
    }

    /// Load a stereo PCM buffer into `slot` (off-RT setup).
    pub fn load_sample_stereo(
        &mut self,
        slot: u16,
        left: &[f32],
        right: &[f32],
    ) -> Result<(), AudioEngineError> {
        if self
            .samples
            .insert(slot, SampleBuffer::from_stereo(left, right))
        {
            Ok(())
        } else {
            Err(AudioEngineError::InvalidSampleSlot)
        }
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
        Ok(slot)
    }

    /// Count total instantiated FX slots across Track, Rack, Send A/B, and Master buses.
    pub fn active_fx_count(&self) -> u16 {
        let mut rack_count = 0usize;
        for unit_mtx in self.rack_parallel.units.iter() {
            let unit = match unit_mtx.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            rack_count += unit.fx.iter().filter(|s| s.is_occupied()).count();
        }
        let bus_count = rack_count
            + self.send_a_fx.iter().filter(|s| s.is_occupied()).count()
            + self.send_b_fx.iter().filter(|s| s.is_occupied()).count()
            + self.master_fx.iter().filter(|s| s.is_occupied()).count();
        (self.track_fx.active_count() + bus_count).min(u16::MAX as usize) as u16
    }

    fn with_bus_fx_slot_mut<R>(
        &mut self,
        target: FxSlotTarget,
        f: impl FnOnce(&mut BusFxSlot) -> R,
    ) -> Result<R, AudioEngineError> {
        match target {
            FxSlotTarget::Track { .. } => Err(AudioEngineError::InvalidFxSlot),
            FxSlotTarget::RackBus { rack, slot } => {
                let s = slot.index();
                if s >= RACK_FX_SLOTS {
                    return Err(AudioEngineError::InvalidFxSlot);
                }
                let mut unit = match self.rack_parallel.units[rack.index()].lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                Ok(f(&mut unit.fx[s]))
            }
            FxSlotTarget::SendBus { bus, slot } => {
                let s = slot.index();
                if s >= SEND_FX_SLOTS {
                    return Err(AudioEngineError::InvalidFxSlot);
                }
                match bus.get() {
                    0 => Ok(f(&mut self.send_a_fx[s])),
                    1 => Ok(f(&mut self.send_b_fx[s])),
                    _ => Err(AudioEngineError::InvalidSendBus),
                }
            }
            FxSlotTarget::Master { slot } => {
                let s = slot.index();
                if s >= MASTER_FX_SLOTS {
                    return Err(AudioEngineError::InvalidFxSlot);
                }
                Ok(f(&mut self.master_fx[s]))
            }
        }
    }

    /// Assign a stock FX processor to any Track/Rack/Send/Master slot without disturbing siblings.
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
                self.wake_rack(rack);
                Ok(())
            }
            other => {
                self.with_bus_fx_slot_mut(other, |slot_ref| slot_ref.assign(kind))?;
                if let FxSlotTarget::RackBus { rack, .. } = other {
                    self.wake_rack(rack);
                }
                Ok(())
            }
        }
    }

    /// Assign an M2 Studio FX processor (`Eq`, `Compressor`, `Ducker`, `MultiDelay`, `MultiReverb`,
    /// `Saturator`) to any Track/Rack/Send/Master slot without disturbing siblings.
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
                self.wake_rack(rack);
                Ok(())
            }
            other => {
                self.with_bus_fx_slot_mut(other, |slot_ref| slot_ref.assign_studio(kind))?;
                if let FxSlotTarget::RackBus { rack, .. } = other {
                    self.wake_rack(rack);
                }
                Ok(())
            }
        }
    }

    /// Update normalized `K1..K6` parameters on a bound FX slot.
    pub fn set_fx_params(&mut self, target: FxSlotTarget, params: FxParams) -> bool {
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx
                    .set_slot_params(rack, track, slot.get(), params)
            }
            other => self
                .with_bus_fx_slot_mut(other, |slot_ref| slot_ref.set_params(params))
                .unwrap_or(false),
        }
    }

    /// Bypass or re-enable a specific FX slot without touching sibling slots.
    pub fn set_fx_bypass(&mut self, target: FxSlotTarget, bypassed: bool) -> bool {
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx
                    .set_slot_bypass(rack, track, slot.get(), bypassed)
            }
            other => self
                .with_bus_fx_slot_mut(other, |slot_ref| slot_ref.set_bypass(bypassed))
                .unwrap_or(false),
        }
    }

    /// Remove a specific FX slot without touching sibling slots.
    pub fn remove_fx(&mut self, target: FxSlotTarget) -> bool {
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx.remove_slot(rack, track, slot.get())
            }
            other => self
                .with_bus_fx_slot_mut(other, BusFxSlot::remove)
                .unwrap_or(false),
        }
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
        self.wake_rack(rack);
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
                let unit = match self.rack_parallel.units[rack.index()].lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                unit.fx[s].processor_kind()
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
    fn wake_rack(&mut self, rack: RackId) {
        let r = rack.index();
        self.active_racks_mask |= 1u16 << r;
        self.silent_blocks[r] = 0;
    }

    #[inline]
    fn all_rack_bus_fx_sleeping(&self, r: usize) -> bool {
        let unit = match self.rack_parallel.units[r].lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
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
            }
        }
    }

    fn reset_all_fx_and_tails(&mut self) {
        self.track_fx.reset_all_tails();
        for unit_mtx in self.rack_parallel.units.iter() {
            let mut unit = match unit_mtx.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            for slot in unit.fx.iter_mut() {
                slot.reset();
            }
            unit.last_eq_spectrum = None;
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
        self.last_eq_spectrum.fill(0.0);
    }

    fn execute_global_panic(&mut self) {
        self.seq.stop();
        self.seq.arm_mute.cancel();
        for r in 0..RACK_COUNT {
            let rack = RackId::clamped(r as u8);
            for t in 0..TRACK_COUNT {
                let track = TrackId::clamped(t as u8);
                self.seq.track_mut(rack, track).queued_pattern = None;
            }
        }
        self.voices.panic_fade_all();
        self.reset_all_fx_and_tails();
        self.trigger_scratch.fill(SeqTrigger::empty());
        self.suppress_triggers_this_block = true;
        self.global_panic_count = self.global_panic_count.saturating_add(1);
    }

    /// Collect summed external sidechain taps for `dst` into `(self.sc_l, self.sc_r)`.
    /// Returns `true` if `dst` has at least one incoming sidechain edge.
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
            let tap = &self.sidechain_taps[src.index()];
            mix_add_gain(&mut self.sc_l, &tap.left, 1.0);
            mix_add_gain(&mut self.sc_r, &tap.right, 1.0);
        }
        let _ = scrub_stereo_block(&mut self.sc_l, &mut self.sc_r);
        true
    }

    /// Trigger a voice on `(rack, track)` immediately using its current `TrackAudioConfig`.
    pub fn trigger_track_voice(
        &mut self,
        rack: RackId,
        track: TrackId,
        velocity: u8,
        pitch_offset_semitones: i8,
        sample_offset: u16,
    ) -> Option<VoiceAllocation> {
        let cfg = self.tracks[rack.index()][track.index()];
        let sample_slot = cfg.sample_slot?;
        let sample_len = self.samples.get(sample_slot).map(SampleBuffer::len)?;
        if sample_len == 0 {
            return None;
        }

        self.wake_rack(rack);

        let vel = (f32::from(velocity.clamp(1, 127))) / 127.0;
        let pitch = cfg.pitch_semitones + f32::from(pitch_offset_semitones);
        let seq_ref = &self.seq;

        let alloc = self.voices.trigger_voice(
            VoiceTriggerParams {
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
            |vr, vt| !seq_ref.is_rack_audible(vr) || !seq_ref.is_track_audible(vr, vt),
        );
        Some(alloc)
    }

    /// Apply a single [`RtCommand`] immediately on the RT thread (zero allocations).
    pub fn apply_command(&mut self, cmd: RtCommand) {
        match cmd {
            RtCommand::Play => self.seq.play(),
            RtCommand::Stop => self.seq.stop(),
            RtCommand::SetBpmX100(bpm) => self.seq.set_bpm_x100(bpm),
            RtCommand::Panic => {
                self.seq.stop();
                self.voices.panic_fade_all();
                self.reset_all_fx_and_tails();
            }
            RtCommand::GlobalPanic => {
                self.execute_global_panic();
            }
            RtCommand::SetFocusedRack(rack) => {
                self.focused_rack = rack;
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
                self.voices.release_track(rack, track);
            }
            RtCommand::SetTrackGain { rack, track, gain } => {
                self.tracks[rack.index()][track.index()].gain = clean_gain(gain, 2.0);
            }
            RtCommand::SetTrackPan { rack, track, pan } => {
                self.tracks[rack.index()][track.index()].pan = clean_pan(pan);
            }
            RtCommand::SetTrackMute { rack, track, muted } => {
                self.seq.set_track_muted(rack, track, muted);
                if muted {
                    self.voices.fade_out_track(rack, track);
                }
            }
            RtCommand::SetTrackSolo { rack, track, solo } => {
                self.seq.set_track_solo(rack, track, solo);
            }
            RtCommand::SetTrackChokeGroup { rack, track, group } => {
                let g = group.min(MAX_CHOKE_GROUP);
                self.tracks[rack.index()][track.index()].choke_group = g;
                self.seq.set_track_choke_group(rack, track, g);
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
            }
            RtCommand::SetTrackOutputRoute { rack, track, route } => {
                self.router.set_route(rack, track, route);
            }
            RtCommand::SetTrackEnv {
                rack,
                track,
                params,
            } => {
                self.tracks[rack.index()][track.index()].env_params = params;
            }
            RtCommand::SetTrackFilter {
                rack,
                track,
                mode,
                cutoff_hz,
                resonance,
            } => {
                let cfg = &mut self.tracks[rack.index()][track.index()];
                cfg.filter_mode = mode;
                cfg.filter_cutoff_hz = scrub_f32(cutoff_hz).clamp(20.0, 20_000.0);
                cfg.filter_resonance = scrub_f32(resonance).clamp(0.0, 0.98);
            }
            RtCommand::SetTrackPlaybackMode { rack, track, mode } => {
                self.tracks[rack.index()][track.index()].playback_mode = mode;
            }
            RtCommand::SetTrackPitch {
                rack,
                track,
                semitones,
                fine_cents,
            } => {
                let cfg = &mut self.tracks[rack.index()][track.index()];
                cfg.pitch_semitones = scrub_f32(semitones).clamp(-48.0, 48.0);
                cfg.fine_cents = scrub_f32(fine_cents).clamp(-100.0, 100.0);
            }
            RtCommand::SetTrackSampleSlot {
                rack,
                track,
                sample_slot,
            } => {
                self.tracks[rack.index()][track.index()].sample_slot = sample_slot;
            }
            RtCommand::SetRackGain { rack, gain } => {
                self.racks[rack.index()].gain = clean_gain(gain, 2.0);
            }
            RtCommand::SetRackPan { rack, pan } => {
                self.racks[rack.index()].pan = clean_pan(pan);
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
            RtCommand::ClaimProphet6(owner) => {
                self.claim_prophet6(owner);
            }
            RtCommand::ReleaseProphet6 => {
                self.release_prophet6();
            }
            RtCommand::SetProphet6Bypass(bypassed) => {
                self.set_prophet6_bypass(bypassed);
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
            RtCommand::ToggleStep { rack, track, step } => {
                self.seq.track_mut(rack, track).toggle_step(step);
            }
            RtCommand::SetPatternLength {
                rack,
                track,
                length_steps,
            } => {
                self.seq
                    .track_mut(rack, track)
                    .set_length_steps(length_steps);
            }
            RtCommand::QueuePatternLaunch {
                scope,
                pattern,
                quantize,
            } => {
                self.seq.queue_pattern_launch(scope, pattern, quantize);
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

    /// Process one 64-frame real-time audio block, measuring actual wall-clock block duration
    /// for [`DspBudgetGovernor`] and returning the scrubbed [`BlockOutput`].
    pub fn process_block(&mut self) -> &BlockOutput {
        let start = Instant::now();
        self.process_block_core(None, Some(start))
    }

    /// Process one 64-frame real-time audio block with an explicit synthetic execution time
    /// in microseconds (`elapsed_us`), enabling deterministic [`DspBudgetGovernor`] and chaos testing.
    pub fn process_block_with_elapsed_us(&mut self, elapsed_us: f32) -> &BlockOutput {
        self.process_block_core(Some(elapsed_us), None)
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

    fn process_block_core(
        &mut self,
        explicit_elapsed_us: Option<f32>,
        wall_start: Option<Instant>,
    ) -> &BlockOutput {
        #[cfg(feature = "rt-audit")]
        let _rt_guard = crate::rt_audit::RtScopeGuard::enter();

        self.suppress_triggers_this_block = false;

        // 1. Drain lock-free UI/Model -> Audio RT command ring.
        self.drain_command_ring();

        // 2. Advance 16x16 phase-locked 960-PPQ sequencer (advances ALL 16 racks, even muted!).
        let audible_before = self.rack_audibility_mask();
        let trigger_count = self.seq.advance_block(
            BLOCK_FRAMES as u32,
            SAMPLE_RATE_HZ,
            &mut self.trigger_scratch,
        );
        let audible_after = self.rack_audibility_mask();
        self.sync_rack_audibility_transitions(audible_before, audible_after);

        // 3. Dispatch sample-accurate sequencer triggers into GlobalVoicePool (unless GlobalPanic).
        if !self.suppress_triggers_this_block {
            for idx in 0..trigger_count {
                let trig = self.trigger_scratch[idx];
                if !trig.audible {
                    continue;
                }
                let _ = self.trigger_track_voice(
                    trig.rack,
                    trig.track,
                    trig.velocity,
                    trig.pitch_semitones,
                    trig.sample_offset,
                );
            }
        }

        // 4. Clear pre-allocated bus and output buffers.
        self.output.clear();
        self.send_a_l.fill(0.0);
        self.send_a_r.fill(0.0);
        self.send_b_l.fill(0.0);
        self.send_b_r.fill(0.0);
        self.master_l.fill(0.0);
        self.master_r.fill(0.0);

        let mut rack_vus = [VuMeter::SILENT; RACK_COUNT];
        let mut active_rack_track_vus = [VuMeter::SILENT; TRACK_COUNT];
        let mut max_track_peaks = [0.0f32; RACK_COUNT];
        let has_sidechain_edges = self.sidechain.edge_count() > 0;
        let dispatch_mask = self.active_racks_mask;
        let mut eq_spectrum_updated = false;

        // 5A. Render active Racks' Tracks on Core 3 (skipping zero-cost muted racks!).
        for (r, max_track_peak_slot) in max_track_peaks.iter_mut().enumerate() {
            let rack_bit = 1u16 << r;
            if (dispatch_mask & rack_bit) == 0 {
                // Muted-Rack Zero-Cost Gate: 0% voice/track/FX/ModMatrix DSP work!
                continue;
            }

            self.racks_processed_blocks = self.racks_processed_blocks.saturating_add(1);
            let rack_id = RackId::clamped(r as u8);
            self.rack_l.fill(0.0);
            self.rack_r.fill(0.0);

            let mut max_track_peak = 0.0f32;

            for t in 0..TRACK_COUNT {
                let track_id = TrackId::clamped(t as u8);
                let tcfg = self.tracks[r][t];

                // Sparse 2D ModMatrix evaluation: iterate ONLY active_mask bits (`O(1)` skip when 0!).
                let mod_mask = self.mod_matrix.active_mask(rack_id, track_id);
                let (eff_gain, eff_pan, eff_send_a, eff_send_b) = if mod_mask != 0 {
                    let mods =
                        self.mod_matrix
                            .evaluate_track(rack_id, track_id, &self.mod_sources[r][t]);
                    self.last_mod_eval[r][t] = mods;
                    self.mod_eval_count = self.mod_eval_count.saturating_add(1);

                    if mods.cutoff != 0.0 || mods.resonance != 0.0 || mods.pitch != 0.0 {
                        self.voices.apply_track_modulation(
                            rack_id,
                            track_id,
                            tcfg.filter_mode,
                            tcfg.filter_cutoff_hz,
                            tcfg.filter_resonance,
                            tcfg.pitch_semitones,
                            tcfg.fine_cents,
                            mods.cutoff,
                            mods.resonance,
                            mods.pitch,
                        );
                    }

                    // Apply FX parameter modulation deltas (slots 0..3, knobs 0..6) when non-zero.
                    for slot in 0..TRACK_FX_SLOTS {
                        let base = slot * 6;
                        let deltas = [
                            mods.fx_params[base],
                            mods.fx_params[base + 1],
                            mods.fx_params[base + 2],
                            mods.fx_params[base + 3],
                            mods.fx_params[base + 4],
                            mods.fx_params[base + 5],
                        ];
                        if deltas.iter().any(|&d| d != 0.0) {
                            self.track_fx
                                .apply_modulated_params(rack_id, track_id, slot as u8, &deltas);
                        }
                    }

                    (
                        clean_gain(tcfg.gain + mods.level, 2.0),
                        clean_pan(tcfg.pan + mods.pan),
                        clean_gain(tcfg.send_a + mods.send_a, 1.0),
                        clean_gain(tcfg.send_b + mods.send_b, 1.0),
                    )
                } else {
                    self.last_mod_eval[r][t] = ModEvalOutput::ZERO;
                    (tcfg.gain, tcfg.pan, tcfg.send_a, tcfg.send_b)
                };

                let (tgl, tgr) = stereo_pan_gains(eff_gain, eff_pan);

                self.track_l.fill(0.0);
                self.track_r.fill(0.0);

                let _mixed = self.voices.render_track_voices(
                    rack_id,
                    track_id,
                    &self.samples,
                    (&mut self.track_l, &mut self.track_r),
                    (tgl, tgr),
                );

                // Resolve external sidechain key for this track if any edge targets it.
                let track_node = SidechainNode::Track {
                    rack: rack_id,
                    track: track_id,
                };
                let track_has_sc = has_sidechain_edges && self.fill_sidechain_key(track_node);

                // Track FX1 -> FX2 -> FX3 (Stock + Studio FX + 441-sample clickless swap).
                if track_has_sc {
                    self.track_fx.process_track_block_with_sidechain(
                        rack_id,
                        track_id,
                        &mut self.track_l,
                        &mut self.track_r,
                        Some((&self.sc_l, &self.sc_r)),
                    );
                } else {
                    self.track_fx.process_track_block(
                        rack_id,
                        track_id,
                        &mut self.track_l,
                        &mut self.track_r,
                    );
                }

                // Capture StudioEqFx 32-bin FFT spectrum from track slots if present.
                for s in 0..TRACK_FX_SLOTS as u8 {
                    if let Some(spec) = self.track_fx.slot_eq_spectrum(rack_id, track_id, s) {
                        if rack_id == self.focused_rack || !eq_spectrum_updated {
                            self.last_eq_spectrum = spec;
                            eq_spectrum_updated = true;
                        }
                    }
                }

                // Exclusive Prophet-6 AFS processing when owned by this Track.
                let track_p6 = Prophet6Owner::Track(rack_id, track_id);
                if self.prophet6.owner() == track_p6 {
                    self.prophet6.process_owner_block_in_place(
                        track_p6,
                        &mut self.track_l,
                        &mut self.track_r,
                    );
                }

                let _ = scrub_stereo_block(&mut self.track_l, &mut self.track_r);

                // Publish track post-FX tap to SidechainGraph tap pool when sidechain links exist.
                if has_sidechain_edges {
                    self.sidechain_taps[track_node.index()] = Block64Stereo {
                        left: self.track_l,
                        right: self.track_r,
                    };
                }

                let t_peak = stereo_peak(&self.track_l, &self.track_r);
                if t_peak > max_track_peak {
                    max_track_peak = t_peak;
                }

                if rack_id == self.focused_rack {
                    active_rack_track_vus[t] =
                        VuMeter::from_stereo_block(&self.track_l, &self.track_r);
                }

                // Track post-FX sends -> Send A / Send B.
                if eff_send_a > 0.0 && t_peak > 0.0 {
                    mix_add_gain(&mut self.send_a_l, &self.track_l, eff_send_a);
                    mix_add_gain(&mut self.send_a_r, &self.track_r, eff_send_a);
                }
                if eff_send_b > 0.0 && t_peak > 0.0 {
                    mix_add_gain(&mut self.send_b_l, &self.track_l, eff_send_b);
                    mix_add_gain(&mut self.send_b_r, &self.track_r, eff_send_b);
                }

                // Route through 2D OutputRouter (with 64-sample SelectorFade on route switches).
                self.router.route_track_block(
                    rack_id,
                    track_id,
                    (&self.track_l, &self.track_r),
                    (&mut self.rack_l, &mut self.rack_r),
                    &mut self.output,
                );
            }

            *max_track_peak_slot = max_track_peak;

            // Stage per-rack bus buffer & sidechain key for Core 3 / Core 1 ForkJoin execution.
            let rack_node = SidechainNode::Rack(rack_id);
            let rack_has_sc = has_sidechain_edges && self.fill_sidechain_key(rack_node);
            let rcfg = self.racks[r];
            let mut unit = match self.rack_parallel.units[r].lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            unit.buf_l = self.rack_l;
            unit.buf_r = self.rack_r;
            unit.has_sidechain = rack_has_sc;
            if rack_has_sc {
                unit.sc_l = self.sc_l;
                unit.sc_r = self.sc_r;
            }
            unit.gain = rcfg.gain;
            unit.pan = rcfg.pan;
        }

        // 5B. Execute active Rack Bus FX1..FX3 + Gain/Pan + VU via Core 1 lazy-wake ForkJoin:
        //     - `< 4` active racks: 100% inline on Core 3 (`worker_wakes` unchanged!).
        //     - `>= 4` active racks: splits across Core 3 + Core 1 with 100 us bounded fallback.
        let _fj_report = self.fork_join.dispatch_mask(dispatch_mask);

        // 5C. Deterministically collect active Rack outputs in order `0..16` on Core 3.
        for (r, &max_track_peak) in max_track_peaks.iter().enumerate() {
            let rack_bit = 1u16 << r;
            if (dispatch_mask & rack_bit) == 0 {
                continue;
            }
            let rack_id = RackId::clamped(r as u8);
            let (mut buf_l, mut buf_r, mut rack_vu, rack_eq_spec) = {
                let unit = match self.rack_parallel.units[r].lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                (unit.buf_l, unit.buf_r, unit.vu, unit.last_eq_spectrum)
            };

            if let Some(spec) = rack_eq_spec {
                if rack_id == self.focused_rack || !eq_spectrum_updated {
                    self.last_eq_spectrum = spec;
                    eq_spectrum_updated = true;
                }
            }

            // Exclusive Prophet-6 AFS processing when owned by this Rack bus.
            let rack_p6 = Prophet6Owner::Rack(rack_id);
            if self.prophet6.owner() == rack_p6 {
                self.prophet6
                    .process_owner_block_in_place(rack_p6, &mut buf_l, &mut buf_r);
                rack_vu = VuMeter::from_stereo_block(&buf_l, &buf_r);
            }

            if has_sidechain_edges {
                self.sidechain_taps[SidechainNode::Rack(rack_id).index()] = Block64Stereo {
                    left: buf_l,
                    right: buf_r,
                };
            }

            rack_vus[r] = rack_vu;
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

            // Muted-Rack Zero-Cost Gate state update (INV-V3-02 / WF-05 / WF-10).
            if !self.seq.is_rack_audible(rack_id) {
                let quiet_enough = rack_energy_peak < MUTED_RACK_SILENCE_THRESHOLD;
                let voices_done = !self.voices.has_active_voice_for_rack(rack_id);
                let track_tails_sleeping = self.track_fx.all_rack_tails_sleeping(rack_id);
                let rack_tails_sleeping = self.all_rack_bus_fx_sleeping(r);

                if quiet_enough && voices_done && track_tails_sleeping && rack_tails_sleeping {
                    self.silent_blocks[r] = self.silent_blocks[r].saturating_add(1);
                    if self.silent_blocks[r] >= MUTED_RACK_SILENT_BLOCKS_REQUIRED {
                        self.active_racks_mask &= !rack_bit;
                    }
                } else {
                    self.silent_blocks[r] = 0;
                }
            } else {
                self.silent_blocks[r] = 0;
            }
        }

        // 6. Process Send A (3 slots) & Send B (3 slots) and return into Master bus.
        let send_a_sc = has_sidechain_edges
            && self.fill_sidechain_key(SidechainNode::Send(SendBusId::from_const(0)));
        for s in 0..SEND_FX_SLOTS {
            if send_a_sc {
                self.send_a_fx[s].process_block_sidechain(
                    &mut self.send_a_l,
                    &mut self.send_a_r,
                    &self.sc_l,
                    &self.sc_r,
                );
            } else {
                self.send_a_fx[s].process_block(&mut self.send_a_l, &mut self.send_a_r);
            }
            if let Some(spec) = self.send_a_fx[s].eq_spectrum() {
                if !eq_spectrum_updated {
                    self.last_eq_spectrum = *spec;
                    eq_spectrum_updated = true;
                }
            }
        }

        let send_b_sc = has_sidechain_edges
            && self.fill_sidechain_key(SidechainNode::Send(SendBusId::from_const(1)));
        for s in 0..SEND_FX_SLOTS {
            if send_b_sc {
                self.send_b_fx[s].process_block_sidechain(
                    &mut self.send_b_l,
                    &mut self.send_b_r,
                    &self.sc_l,
                    &self.sc_r,
                );
            } else {
                self.send_b_fx[s].process_block(&mut self.send_b_l, &mut self.send_b_r);
            }
            if let Some(spec) = self.send_b_fx[s].eq_spectrum() {
                if !eq_spectrum_updated {
                    self.last_eq_spectrum = *spec;
                    eq_spectrum_updated = true;
                }
            }
        }
        let _ = scrub_stereo_block(&mut self.send_a_l, &mut self.send_a_r);
        let _ = scrub_stereo_block(&mut self.send_b_l, &mut self.send_b_r);

        if has_sidechain_edges {
            self.sidechain_taps[SidechainNode::Send(SendBusId::from_const(0)).index()] =
                Block64Stereo {
                    left: self.send_a_l,
                    right: self.send_a_r,
                };
            self.sidechain_taps[SidechainNode::Send(SendBusId::from_const(1)).index()] =
                Block64Stereo {
                    left: self.send_b_l,
                    right: self.send_b_r,
                };
        }

        if self.send_a_return_gain > 0.0 {
            mix_add_gain(&mut self.master_l, &self.send_a_l, self.send_a_return_gain);
            mix_add_gain(&mut self.master_r, &self.send_a_r, self.send_a_return_gain);
        }
        if self.send_b_return_gain > 0.0 {
            mix_add_gain(&mut self.master_l, &self.send_b_l, self.send_b_return_gain);
            mix_add_gain(&mut self.master_r, &self.send_b_r, self.send_b_return_gain);
        }

        // 7. Process Master FX (4 slots), exclusive Prophet-6 (when Master-owned), & Master gain.
        let master_sc = has_sidechain_edges && self.fill_sidechain_key(SidechainNode::Master);
        for s in 0..MASTER_FX_SLOTS {
            if master_sc {
                self.master_fx[s].process_block_sidechain(
                    &mut self.master_l,
                    &mut self.master_r,
                    &self.sc_l,
                    &self.sc_r,
                );
            } else {
                self.master_fx[s].process_block(&mut self.master_l, &mut self.master_r);
            }
            if let Some(spec) = self.master_fx[s].eq_spectrum() {
                if !eq_spectrum_updated {
                    self.last_eq_spectrum = *spec;
                    eq_spectrum_updated = true;
                }
            }
        }
        if self.prophet6.owner() == Prophet6Owner::Master {
            self.prophet6.process_owner_block_in_place(
                Prophet6Owner::Master,
                &mut self.master_l,
                &mut self.master_r,
            );
        }
        for i in 0..BLOCK_FRAMES {
            self.master_l[i] = scrub_f32(self.master_l[i] * self.master_gain);
            self.master_r[i] = scrub_f32(self.master_r[i] * self.master_gain);
        }

        if has_sidechain_edges {
            self.sidechain_taps[SidechainNode::Master.index()] = Block64Stereo {
                left: self.master_l,
                right: self.master_r,
            };
        }

        // 8. Mix Master bus into TDM 12/14 & Main monitor L/R, scale Cue bus, and scrub ALL outputs.
        mix_add_gain(&mut self.output.tdm[TDM_SLOT_MAIN_L], &self.master_l, 1.0);
        mix_add_gain(&mut self.output.tdm[TDM_SLOT_MAIN_R], &self.master_r, 1.0);
        mix_add_gain(&mut self.output.main_l, &self.master_l, 1.0);
        mix_add_gain(&mut self.output.main_r, &self.master_r, 1.0);

        for i in 0..BLOCK_FRAMES {
            self.output.cue_l[i] = scrub_f32(self.output.cue_l[i] * self.cue_gain);
            self.output.cue_r[i] = scrub_f32(self.output.cue_r[i] * self.cue_gain);
        }

        let _ = self.output.scrub_all();

        let master_vu = VuMeter::from_stereo_block(&self.output.main_l, &self.output.main_r);
        self.blocks_processed = self.blocks_processed.saturating_add(1);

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
        let telemetry = RtTelemetry {
            focused_rack: self.focused_rack,
            rack_vu: rack_vus,
            active_rack_track_vu: active_rack_track_vus,
            master_vu,
            active_voices: self.voices.active_voice_count().min(u16::MAX as usize) as u16,
            active_fx_count: self.active_fx_count(),
            active_racks_mask: self.active_racks_mask,
            dsp_load_pct: self.governor.dsp_load_pct(),
            xrun_count: self.governor.xrun_count(),
            budget_state: self.governor.state(),
            blocks_processed: self.blocks_processed,
            racks_processed_blocks: self.racks_processed_blocks,
            last_eq_spectrum: self.last_eq_spectrum,
        };
        self.last_telemetry = telemetry;
        if self.telemetry_ring.try_push(telemetry).is_err() {
            let _ = self.telemetry_ring.try_pop();
            let _ = self.telemetry_ring.try_push(telemetry);
        }

        &self.output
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
