//! Lock-free `16x16` Real-Time Audio Engine (`AudioEngine`).
//!
//! Coordinates:
//! - Lock-free SPSC `RtRing<RtCommand, 256>` (UI -> RT) and `RtRing<RtTelemetry, 64>` (RT -> UI)
//! - Phase-locked `sp16_seq::SequencerGrid` (`960 PPQ` across all `16x16` cells)
//! - 64-voice [`GlobalVoicePool`] (per-rack ChokeGroup `1..=8`, 4-tier anti-click stealing)
//! - Muted-Rack Zero-Cost Gate (`active_racks_mask`, `4` silent blocks `< -90 dBFS`)
//! - 64-slot [`ActiveTrackFxPool`] (`16x16x3` + 441-sample clickless swap)
//! - Rack FX (`3`/rack), Send A (`3`), Send B (`3`), Master (`4`) buses
//! - 2D [`OutputRouter`] (`[[OutputRoute; 16]; 16]` + `SelectorFade`) -> 16ch TDM + Stereo Main/Cue
//! - [`DspBudgetGovernor`] (80% Warn, 85% Guard shedding, <75% Nominal hysteresis)
//! - Zero heap allocations in `process_block*` (enforced under `--features rt-audit`).

use std::time::Instant;

use sp16_core::{FxSlotId, FxSlotTarget, RackId, SendBusId, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_dsp::{
    equal_power_gains, mix_add_gain, peak_abs, scrub_f32, scrub_stereo_block, AhdsrParams,
    FxParams, PlaybackMode, StockFxKind, SvfMode, BLOCK_FRAMES, SAMPLE_RATE_HZ,
};
use sp16_seq::{SeqTrigger, SequencerGrid};

use crate::commands::{RtCommand, RtTelemetry, VuMeter};
use crate::fx_pool::{
    alloc_bus_fx_slots, ActiveTrackFxPool, BusFxSlot, FxPoolError, MASTER_FX_SLOTS, RACK_FX_SLOTS,
    SEND_FX_SLOTS,
};
use crate::governor::{BudgetGovernorState, DspBudgetGovernor};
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

/// Errors returned by direct engine configuration calls.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum AudioEngineError {
    FxPool(FxPoolError),
    InvalidFxSlot,
    InvalidSendBus,
    InvalidSampleSlot,
    DspBudgetGuard,
}

impl From<FxPoolError> for AudioEngineError {
    fn from(err: FxPoolError) -> Self {
        Self::FxPool(err)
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

/// Complete lock-free `16x16` Real-Time Audio Engine (`SP16:LIVE v3` M1).
pub struct AudioEngine {
    pub cmd_ring: RtRing<RtCommand, CMD_RING_CAPACITY>,
    pub telemetry_ring: RtRing<RtTelemetry, TELEMETRY_RING_CAPACITY>,
    pub seq: SequencerGrid,
    pub samples: SampleBank,
    pub voices: GlobalVoicePool,
    pub track_fx: ActiveTrackFxPool,
    rack_fx: Box<[BusFxSlot]>,
    send_a_fx: Box<[BusFxSlot]>,
    send_b_fx: Box<[BusFxSlot]>,
    master_fx: Box<[BusFxSlot]>,
    pub router: OutputRouter,
    pub governor: DspBudgetGovernor,

    tracks: [[TrackAudioConfig; TRACK_COUNT]; RACK_COUNT],
    racks: [RackAudioConfig; RACK_COUNT],
    send_a_return_gain: f32,
    send_b_return_gain: f32,
    master_gain: f32,
    cue_gain: f32,

    focused_rack: RackId,
    active_racks_mask: u16,
    silent_blocks: [u8; RACK_COUNT],
    blocks_processed: u64,
    racks_processed_blocks: u64,

    // Pre-allocated RT scratch buffers (zero heap allocations inside process_block).
    trigger_scratch: [SeqTrigger; MAX_TRIGGERS_PER_BLOCK],
    track_l: [f32; BLOCK_FRAMES],
    track_r: [f32; BLOCK_FRAMES],
    rack_l: [f32; BLOCK_FRAMES],
    rack_r: [f32; BLOCK_FRAMES],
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

        Self {
            cmd_ring: RtRing::new(),
            telemetry_ring: RtRing::new(),
            seq: SequencerGrid::new(),
            samples: SampleBank::new(),
            voices: GlobalVoicePool::new(),
            track_fx: ActiveTrackFxPool::new(),
            rack_fx: alloc_bus_fx_slots(RACK_COUNT * RACK_FX_SLOTS),
            send_a_fx: alloc_bus_fx_slots(SEND_FX_SLOTS),
            send_b_fx: alloc_bus_fx_slots(SEND_FX_SLOTS),
            master_fx: alloc_bus_fx_slots(MASTER_FX_SLOTS),
            router: OutputRouter::new(),
            governor: DspBudgetGovernor::new(),

            tracks,
            racks: [RackAudioConfig::default(); RACK_COUNT],
            send_a_return_gain: 1.0,
            send_b_return_gain: 1.0,
            master_gain: 1.0,
            cue_gain: 1.0,

            focused_rack: RackId::ZERO,
            active_racks_mask: 0xFFFF,
            silent_blocks: [0; RACK_COUNT],
            blocks_processed: 0,
            racks_processed_blocks: 0,

            trigger_scratch: [SeqTrigger::empty(); MAX_TRIGGERS_PER_BLOCK],
            track_l: [0.0; BLOCK_FRAMES],
            track_r: [0.0; BLOCK_FRAMES],
            rack_l: [0.0; BLOCK_FRAMES],
            rack_r: [0.0; BLOCK_FRAMES],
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
        let bus_count = self.rack_fx.iter().filter(|s| s.is_occupied()).count()
            + self.send_a_fx.iter().filter(|s| s.is_occupied()).count()
            + self.send_b_fx.iter().filter(|s| s.is_occupied()).count()
            + self.master_fx.iter().filter(|s| s.is_occupied()).count();
        (self.track_fx.active_count() + bus_count).min(u16::MAX as usize) as u16
    }

    fn bus_fx_slot_mut(
        &mut self,
        target: FxSlotTarget,
    ) -> Result<&mut BusFxSlot, AudioEngineError> {
        match target {
            FxSlotTarget::Track { .. } => Err(AudioEngineError::InvalidFxSlot),
            FxSlotTarget::RackBus { rack, slot } => {
                let s = slot.index();
                if s >= RACK_FX_SLOTS {
                    return Err(AudioEngineError::InvalidFxSlot);
                }
                Ok(&mut self.rack_fx[rack.index() * RACK_FX_SLOTS + s])
            }
            FxSlotTarget::SendBus { bus, slot } => {
                let s = slot.index();
                if s >= SEND_FX_SLOTS {
                    return Err(AudioEngineError::InvalidFxSlot);
                }
                match bus.get() {
                    0 => Ok(&mut self.send_a_fx[s]),
                    1 => Ok(&mut self.send_b_fx[s]),
                    _ => Err(AudioEngineError::InvalidSendBus),
                }
            }
            FxSlotTarget::Master { slot } => {
                let s = slot.index();
                if s >= MASTER_FX_SLOTS {
                    return Err(AudioEngineError::InvalidFxSlot);
                }
                Ok(&mut self.master_fx[s])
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
                let slot_ref = self.bus_fx_slot_mut(other)?;
                slot_ref.assign(kind);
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
            other => match self.bus_fx_slot_mut(other) {
                Ok(slot_ref) => slot_ref.set_params(params),
                Err(_) => false,
            },
        }
    }

    /// Bypass or re-enable a specific FX slot without touching sibling slots.
    pub fn set_fx_bypass(&mut self, target: FxSlotTarget, bypassed: bool) -> bool {
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx
                    .set_slot_bypass(rack, track, slot.get(), bypassed)
            }
            other => match self.bus_fx_slot_mut(other) {
                Ok(slot_ref) => slot_ref.set_bypass(bypassed),
                Err(_) => false,
            },
        }
    }

    /// Remove a specific FX slot without touching sibling slots.
    pub fn remove_fx(&mut self, target: FxSlotTarget) -> bool {
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx.remove_slot(rack, track, slot.get())
            }
            other => match self.bus_fx_slot_mut(other) {
                Ok(slot_ref) => slot_ref.remove(),
                Err(_) => false,
            },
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

    /// Query the `StockFxKind` bound to a bus FX slot (`RackBus`, `SendBus`, `Master`).
    pub fn bus_fx_kind(&self, target: FxSlotTarget) -> Option<StockFxKind> {
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                self.track_fx.slot_kind(rack, track, slot.get())
            }
            FxSlotTarget::RackBus { rack, slot } => {
                let s = slot.index();
                if s < RACK_FX_SLOTS {
                    self.rack_fx[rack.index() * RACK_FX_SLOTS + s].kind()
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
                    0 => self.send_a_fx[s].kind(),
                    1 => self.send_b_fx[s].kind(),
                    _ => None,
                }
            }
            FxSlotTarget::Master { slot } => {
                let s = slot.index();
                if s < MASTER_FX_SLOTS {
                    self.master_fx[s].kind()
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
        let base = r * RACK_FX_SLOTS;
        for s in 0..RACK_FX_SLOTS {
            if !self.rack_fx[base + s].tail_state().is_sleeping() {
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
                self.track_fx.reset_all_tails();
                for s in &mut self.rack_fx {
                    s.reset();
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
                let _ =
                    self.trigger_track_voice(rack, track, velocity, pitch_semitones, sample_offset);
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

        // 3. Dispatch sample-accurate sequencer triggers into GlobalVoicePool.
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

        // 5. Render each Rack (skipping muted racks cleared by the Zero-Cost Gate!).
        for r in 0..RACK_COUNT {
            let rack_bit = 1u16 << r;
            if (self.active_racks_mask & rack_bit) == 0 {
                // Muted-Rack Zero-Cost Gate: 0% voice/track/FX DSP work!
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
                let (tgl, tgr) = stereo_pan_gains(tcfg.gain, tcfg.pan);

                self.track_l.fill(0.0);
                self.track_r.fill(0.0);

                let _mixed = self.voices.render_track_voices(
                    rack_id,
                    track_id,
                    &self.samples,
                    (&mut self.track_l, &mut self.track_r),
                    (tgl, tgr),
                );

                // Track FX1 -> FX2 -> FX3 (with 441-sample clickless reorder crossfade).
                self.track_fx.process_track_block(
                    rack_id,
                    track_id,
                    &mut self.track_l,
                    &mut self.track_r,
                );
                let _ = scrub_stereo_block(&mut self.track_l, &mut self.track_r);

                let t_peak = stereo_peak(&self.track_l, &self.track_r);
                if t_peak > max_track_peak {
                    max_track_peak = t_peak;
                }

                if rack_id == self.focused_rack {
                    active_rack_track_vus[t] =
                        VuMeter::from_stereo_block(&self.track_l, &self.track_r);
                }

                // Track post-FX sends -> Send A / Send B.
                if tcfg.send_a > 0.0 && t_peak > 0.0 {
                    mix_add_gain(&mut self.send_a_l, &self.track_l, tcfg.send_a);
                    mix_add_gain(&mut self.send_a_r, &self.track_r, tcfg.send_a);
                }
                if tcfg.send_b > 0.0 && t_peak > 0.0 {
                    mix_add_gain(&mut self.send_b_l, &self.track_l, tcfg.send_b);
                    mix_add_gain(&mut self.send_b_r, &self.track_r, tcfg.send_b);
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

            // Process Rack Bus FX1..FX3.
            let rack_fx_base = r * RACK_FX_SLOTS;
            for s in 0..RACK_FX_SLOTS {
                self.rack_fx[rack_fx_base + s].process_block(&mut self.rack_l, &mut self.rack_r);
            }

            // Apply Rack gain & pan.
            let rcfg = self.racks[r];
            let (rgl, rgr) = stereo_pan_gains(rcfg.gain, rcfg.pan);
            for i in 0..BLOCK_FRAMES {
                self.rack_l[i] = scrub_f32(self.rack_l[i] * rgl);
                self.rack_r[i] = scrub_f32(self.rack_r[i] * rgr);
            }
            let _ = scrub_stereo_block(&mut self.rack_l, &mut self.rack_r);

            let rack_vu = VuMeter::from_stereo_block(&self.rack_l, &self.rack_r);
            rack_vus[r] = rack_vu;
            let rack_energy_peak = rack_vu.max_peak().max(max_track_peak);

            // Rack sends -> Send A / Send B.
            if rcfg.send_a > 0.0 && rack_vu.max_peak() > 0.0 {
                mix_add_gain(&mut self.send_a_l, &self.rack_l, rcfg.send_a);
                mix_add_gain(&mut self.send_a_r, &self.rack_r, rcfg.send_a);
            }
            if rcfg.send_b > 0.0 && rack_vu.max_peak() > 0.0 {
                mix_add_gain(&mut self.send_b_l, &self.rack_l, rcfg.send_b);
                mix_add_gain(&mut self.send_b_r, &self.rack_r, rcfg.send_b);
            }

            // Sum Rack bus into Master bus.
            mix_add_gain(&mut self.master_l, &self.rack_l, 1.0);
            mix_add_gain(&mut self.master_r, &self.rack_r, 1.0);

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
        for s in 0..SEND_FX_SLOTS {
            self.send_a_fx[s].process_block(&mut self.send_a_l, &mut self.send_a_r);
            self.send_b_fx[s].process_block(&mut self.send_b_l, &mut self.send_b_r);
        }
        let _ = scrub_stereo_block(&mut self.send_a_l, &mut self.send_a_r);
        let _ = scrub_stereo_block(&mut self.send_b_l, &mut self.send_b_r);

        if self.send_a_return_gain > 0.0 {
            mix_add_gain(&mut self.master_l, &self.send_a_l, self.send_a_return_gain);
            mix_add_gain(&mut self.master_r, &self.send_a_r, self.send_a_return_gain);
        }
        if self.send_b_return_gain > 0.0 {
            mix_add_gain(&mut self.master_l, &self.send_b_l, self.send_b_return_gain);
            mix_add_gain(&mut self.master_r, &self.send_b_r, self.send_b_return_gain);
        }

        // 7. Process Master FX (4 slots) & Master gain.
        for s in 0..MASTER_FX_SLOTS {
            self.master_fx[s].process_block(&mut self.master_l, &mut self.master_r);
        }
        for i in 0..BLOCK_FRAMES {
            self.master_l[i] = scrub_f32(self.master_l[i] * self.master_gain);
            self.master_r[i] = scrub_f32(self.master_r[i] * self.master_gain);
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
