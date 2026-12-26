//! Fixed-size 64-voice `GlobalVoicePool` (`PRD §3.2`, `INV-V3-12`, `INV-V3-13`).
//!
//! - Uses `sp16_dsp::HermiteSamplerVoice` + `AhdsrEnvelope` + `SvfFilter` per voice.
//! - Zero heap allocations during trigger, choke, steal, and audio rendering.
//! - Per-Rack isolated `ChokeGroup` (`1..=8`): triggering `(rack, choke_group)`
//!   chokes ONLY voices in the exact same `rack` and `choke_group`.
//! - 4-tier deterministic voice stealing with 16-sample anti-click `fade_out_16`
//!   dying tails:
//!   1. Idle voice
//!   2. Releasing voice with lowest amplitude
//!   3. Oldest voice on a muted rack or muted track
//!   4. Oldest active voice with lowest envelope

use sp16_core::{RackId, TrackId};
use sp16_dsp::{
    scrub_f32, scrub_stereo_block, AhdsrEnvelope, AhdsrParams, AhdsrStage, HermiteSamplerVoice,
    PlaybackMode, SvfFilter, SvfMode, BLOCK_FRAMES, SAMPLE_RATE_F32,
};

/// Global polyphony ceiling across all `16x16` Racks x Tracks.
pub const GLOBAL_VOICE_COUNT: usize = 64;

/// Fixed pool of 16-sample anti-click dying tails for stolen voices (zero heap).
pub const DYING_TAIL_COUNT: usize = 16;

/// Maximum pre-loaded sample buffers addressable by `sample_slot`.
pub const MAX_SAMPLE_SLOTS: usize = 256;

/// Maximum valid per-rack choke group (`0` = disabled, `1..=8` = isolated per rack).
pub const MAX_CHOKE_GROUP: u8 = 8;

/// Immutable pre-loaded stereo sample asset (allocated strictly off-RT).
#[derive(Clone, Debug)]
pub struct SampleBuffer {
    left: Box<[f32]>,
    right: Box<[f32]>,
}

impl SampleBuffer {
    /// Create a mono sample asset duplicated cleanly to L/R slices (off-RT).
    pub fn from_mono(samples: &[f32]) -> Self {
        let mut clean = Vec::with_capacity(samples.len());
        for &s in samples {
            clean.push(scrub_f32(s));
        }
        let left = clean.clone().into_boxed_slice();
        let right = clean.into_boxed_slice();
        Self { left, right }
    }

    /// Create a stereo sample asset truncated to the shorter channel length (off-RT).
    pub fn from_stereo(left_src: &[f32], right_src: &[f32]) -> Self {
        let len = left_src.len().min(right_src.len());
        let mut left = Vec::with_capacity(len);
        let mut right = Vec::with_capacity(len);
        for i in 0..len {
            left.push(scrub_f32(left_src[i]));
            right.push(scrub_f32(right_src[i]));
        }
        Self {
            left: left.into_boxed_slice(),
            right: right.into_boxed_slice(),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.left.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.left.is_empty()
    }

    #[inline]
    pub fn left(&self) -> &[f32] {
        &self.left
    }

    #[inline]
    pub fn right(&self) -> &[f32] {
        &self.right
    }
}

/// Fixed 256-slot sample library read lock-free by `GlobalVoicePool`.
#[derive(Clone, Debug)]
pub struct SampleBank {
    slots: Box<[Option<SampleBuffer>]>,
}

impl SampleBank {
    pub fn new() -> Self {
        let mut slots = Vec::with_capacity(MAX_SAMPLE_SLOTS);
        for _ in 0..MAX_SAMPLE_SLOTS {
            slots.push(None);
        }
        Self {
            slots: slots.into_boxed_slice(),
        }
    }

    /// Register or replace a pre-loaded sample buffer at `slot` (off-RT).
    pub fn insert(&mut self, slot: u16, sample: SampleBuffer) -> bool {
        let idx = usize::from(slot);
        if idx < self.slots.len() {
            self.slots[idx] = Some(sample);
            true
        } else {
            false
        }
    }

    /// Remove a sample buffer at `slot` (off-RT).
    pub fn remove(&mut self, slot: u16) {
        let idx = usize::from(slot);
        if idx < self.slots.len() {
            self.slots[idx] = None;
        }
    }

    #[inline]
    pub fn get(&self, slot: u16) -> Option<&SampleBuffer> {
        self.slots.get(usize::from(slot)).and_then(Option::as_ref)
    }
}

impl Default for SampleBank {
    fn default() -> Self {
        Self::new()
    }
}

/// Deterministic voice allocation/stealing tier recorded on every trigger.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum StealTier {
    /// Tier 1: Free/idle slot acquired with zero stealing.
    Idle = 1,
    /// Tier 2: Releasing (or fading-out) voice with lowest amplitude stolen.
    ReleasingLowest = 2,
    /// Tier 3: Oldest voice belonging to a muted rack or muted track stolen.
    MutedOldest = 3,
    /// Tier 4: Active voice with lowest envelope (oldest tie-breaker) stolen.
    ActiveLowestOldest = 4,
}

/// Parameters required to trigger a voice in [`GlobalVoicePool`].
#[derive(Copy, Clone, Debug)]
pub struct VoiceTriggerParams {
    pub rack: RackId,
    pub track: TrackId,
    pub sample_slot: u16,
    pub sample_len: usize,
    pub playback_mode: PlaybackMode,
    pub velocity: f32,
    pub pitch_semitones: f32,
    pub fine_cents: f32,
    pub choke_group: u8,
    pub env_params: AhdsrParams,
    pub filter_mode: SvfMode,
    pub filter_cutoff_hz: f32,
    pub filter_resonance: f32,
    pub sample_offset: u16,
}

/// Outcome returned by [`GlobalVoicePool::trigger_voice`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct VoiceAllocation {
    pub voice_index: usize,
    pub tier: StealTier,
    pub choked_count: usize,
}

/// Single fixed voice combining Hermite sampler, AHDSR envelope, and stereo ZDF SVF.
#[derive(Copy, Clone, Debug)]
pub struct VoiceSlot {
    pub sampler: HermiteSamplerVoice,
    pub env: AhdsrEnvelope,
    pub filter_l: SvfFilter,
    pub filter_r: SvfFilter,
    pub rack: RackId,
    pub track: TrackId,
    pub choke_group: u8,
    pub sample_slot: u16,
    pub trigger_seq: u64,
    pub start_delay_samples: u16,
    pub active: bool,
}

impl VoiceSlot {
    pub fn new() -> Self {
        Self {
            sampler: HermiteSamplerVoice::new(),
            env: AhdsrEnvelope::new(AhdsrParams::default()),
            filter_l: SvfFilter::new(SAMPLE_RATE_F32),
            filter_r: SvfFilter::new(SAMPLE_RATE_F32),
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            choke_group: 0,
            sample_slot: 0,
            trigger_seq: 0,
            start_delay_samples: 0,
            active: false,
        }
    }

    #[inline]
    pub fn is_idle(&self) -> bool {
        !self.active || !self.sampler.is_active() || self.env.is_idle()
    }

    #[inline]
    pub fn is_releasing(&self) -> bool {
        self.active && (self.env.stage() == AhdsrStage::Release || self.sampler.is_fading_out())
    }

    /// Effective current amplitude estimate for stealing priority ordering.
    #[inline]
    pub fn current_amplitude(&self) -> f32 {
        if self.is_idle() {
            0.0
        } else {
            scrub_f32(self.env.current_level() * self.sampler.gain())
        }
    }
}

impl Default for VoiceSlot {
    fn default() -> Self {
        Self::new()
    }
}

/// Lightweight 16-sample anti-click fade-out tail holding a stolen voice's sampler
/// so its release ramp finishes cleanly without occupying a primary voice slot.
#[derive(Copy, Clone, Debug)]
struct DyingVoiceTail {
    sampler: HermiteSamplerVoice,
    rack: RackId,
    track: TrackId,
    sample_slot: u16,
    amp_scale: f32,
    active: bool,
}

impl DyingVoiceTail {
    const fn empty() -> Self {
        Self {
            sampler: HermiteSamplerVoice::new(),
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            sample_slot: 0,
            amp_scale: 0.0,
            active: false,
        }
    }
}

/// Fixed 64-voice zero-allocation global voice pool shared across all `16x16` cells.
#[derive(Clone, Debug)]
pub struct GlobalVoicePool {
    voices: [VoiceSlot; GLOBAL_VOICE_COUNT],
    dying_tails: [DyingVoiceTail; DYING_TAIL_COUNT],
    next_seq: u64,
    steal_count: u64,
    choke_events: u64,
    last_steal_tier: Option<StealTier>,
}

impl GlobalVoicePool {
    pub fn new() -> Self {
        Self {
            voices: core::array::from_fn(|_| VoiceSlot::new()),
            dying_tails: [DyingVoiceTail::empty(); DYING_TAIL_COUNT],
            next_seq: 1,
            steal_count: 0,
            choke_events: 0,
            last_steal_tier: None,
        }
    }

    #[inline]
    pub fn voices(&self) -> &[VoiceSlot; GLOBAL_VOICE_COUNT] {
        &self.voices
    }

    #[inline]
    pub fn voice(&self, index: usize) -> Option<&VoiceSlot> {
        self.voices.get(index)
    }

    #[inline]
    pub fn voice_mut(&mut self, index: usize) -> Option<&mut VoiceSlot> {
        self.voices.get_mut(index)
    }

    #[inline]
    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|v| !v.is_idle()).count()
    }

    #[inline]
    pub fn active_dying_tail_count(&self) -> usize {
        self.dying_tails
            .iter()
            .filter(|t| t.active && t.sampler.is_active())
            .count()
    }

    #[inline]
    pub const fn steal_count(&self) -> u64 {
        self.steal_count
    }

    #[inline]
    pub const fn choke_events(&self) -> u64 {
        self.choke_events
    }

    #[inline]
    pub const fn last_steal_tier(&self) -> Option<StealTier> {
        self.last_steal_tier
    }

    #[inline]
    pub fn has_active_voice_for_rack(&self, rack: RackId) -> bool {
        self.voices.iter().any(|v| !v.is_idle() && v.rack == rack)
            || self
                .dying_tails
                .iter()
                .any(|t| t.active && t.sampler.is_active() && t.rack == rack)
    }

    #[inline]
    fn park_stolen_voice(&mut self, slot: &VoiceSlot) {
        if slot.is_idle() {
            return;
        }
        let mut fading_sampler = slot.sampler;
        fading_sampler.fade_out_16();
        if !fading_sampler.is_active() {
            return;
        }
        let amp_scale = scrub_f32(slot.env.current_level());
        if amp_scale <= 1e-6 {
            return;
        }

        // Prefer an inactive dying tail slot; otherwise evict the quietest dying tail.
        let mut target_idx = 0usize;
        let mut best_amp = f32::MAX;
        for (i, tail) in self.dying_tails.iter().enumerate() {
            if !tail.active || !tail.sampler.is_active() {
                target_idx = i;
                break;
            }
            if tail.amp_scale < best_amp {
                best_amp = tail.amp_scale;
                target_idx = i;
            }
        }

        self.dying_tails[target_idx] = DyingVoiceTail {
            sampler: fading_sampler,
            rack: slot.rack,
            track: slot.track,
            sample_slot: slot.sample_slot,
            amp_scale,
            active: true,
        };
    }

    /// Select a voice slot using the canonical 4-tier deterministic stealing hierarchy.
    fn select_slot<F>(&self, is_muted: F) -> (usize, StealTier)
    where
        F: Fn(RackId, TrackId) -> bool,
    {
        // Tier 1: First idle voice.
        for (i, v) in self.voices.iter().enumerate() {
            if v.is_idle() {
                return (i, StealTier::Idle);
            }
        }

        // Tier 2: Releasing voice with lowest amplitude (oldest tie-breaker).
        let mut best_rel: Option<(usize, f32, u64)> = None;
        for (i, v) in self.voices.iter().enumerate() {
            if v.is_releasing() {
                let amp = v.current_amplitude();
                let seq = v.trigger_seq;
                let better = match best_rel {
                    None => true,
                    Some((_, b_amp, b_seq)) => {
                        amp + 1e-6 < b_amp || ((amp - b_amp).abs() <= 1e-6 && seq < b_seq)
                    }
                };
                if better {
                    best_rel = Some((i, amp, seq));
                }
            }
        }
        if let Some((idx, _, _)) = best_rel {
            return (idx, StealTier::ReleasingLowest);
        }

        // Tier 3: Oldest voice on a muted rack or muted track.
        let mut best_muted: Option<(usize, u64)> = None;
        for (i, v) in self.voices.iter().enumerate() {
            if is_muted(v.rack, v.track) {
                let seq = v.trigger_seq;
                if best_muted.is_none() || matches!(best_muted, Some((_, b_seq)) if seq < b_seq) {
                    best_muted = Some((i, seq));
                }
            }
        }
        if let Some((idx, _)) = best_muted {
            return (idx, StealTier::MutedOldest);
        }

        // Tier 4: Oldest active voice with lowest envelope level.
        let mut best_active = (0usize, f32::MAX, u64::MAX);
        for (i, v) in self.voices.iter().enumerate() {
            let level = scrub_f32(v.env.current_level());
            let seq = v.trigger_seq;
            if level + 1e-6 < best_active.1
                || ((level - best_active.1).abs() <= 1e-6 && seq < best_active.2)
            {
                best_active = (i, level, seq);
            }
        }
        (best_active.0, StealTier::ActiveLowestOldest)
    }

    /// Trigger a voice in the 64-voice pool:
    /// 1. Enforces per-rack isolated `ChokeGroup` (`1..=8`, `INV-V3-12`) with `fade_out_16()`.
    /// 2. Allocates or steals a voice slot via the 4-tier priority policy.
    /// 3. Parks any stolen active voice into a 16-sample anti-click dying tail.
    pub fn trigger_voice<F>(&mut self, params: VoiceTriggerParams, is_muted: F) -> VoiceAllocation
    where
        F: Fn(RackId, TrackId) -> bool,
    {
        let choke = params.choke_group.min(MAX_CHOKE_GROUP);
        let mut choked_count = 0usize;

        // Per-Rack isolated ChokeGroup (INV-V3-12): choke ONLY same rack & same non-zero group!
        if choke > 0 {
            for v in &mut self.voices {
                if !v.is_idle() && v.rack == params.rack && v.choke_group == choke {
                    v.sampler.fade_out_16();
                    v.env.release();
                    choked_count += 1;
                }
            }
            if choked_count > 0 {
                self.choke_events = self.choke_events.saturating_add(choked_count as u64);
            }
        }

        let (idx, tier) = self.select_slot(is_muted);
        if tier != StealTier::Idle {
            let displaced = self.voices[idx];
            self.park_stolen_voice(&displaced);
            self.steal_count = self.steal_count.saturating_add(1);
        }
        self.last_steal_tier = Some(tier);

        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);

        let vel = scrub_f32(params.velocity).clamp(0.0, 1.0);
        let slot = &mut self.voices[idx];
        slot.rack = params.rack;
        slot.track = params.track;
        slot.choke_group = choke;
        slot.sample_slot = params.sample_slot;
        slot.trigger_seq = seq;
        slot.start_delay_samples = params.sample_offset.min((BLOCK_FRAMES - 1) as u16);

        slot.sampler.set_owner(params.rack, params.track);
        slot.sampler
            .set_pitch(params.pitch_semitones, params.fine_cents);
        slot.sampler
            .trigger(params.sample_len, params.playback_mode, 1.0);

        slot.env.reset();
        slot.env.set_params(params.env_params);
        slot.env.trigger(vel);

        slot.filter_l.reset();
        slot.filter_r.reset();
        slot.filter_l.set_params(
            params.filter_mode,
            params.filter_cutoff_hz,
            params.filter_resonance,
        );
        slot.filter_r.set_params(
            params.filter_mode,
            params.filter_cutoff_hz,
            params.filter_resonance,
        );

        slot.active = slot.sampler.is_active() && !slot.env.is_idle();

        VoiceAllocation {
            voice_index: idx,
            tier,
            choked_count,
        }
    }

    /// Move all active voices belonging to `(rack, track)` into their envelope Release stage.
    pub fn release_track(&mut self, rack: RackId, track: TrackId) {
        for v in &mut self.voices {
            if v.active && v.rack == rack && v.track == track {
                v.env.release();
            }
        }
    }

    /// Clicklessly ramp down all voices owned by `rack` over 16 samples (`fade_out_16`).
    pub fn fade_out_rack(&mut self, rack: RackId) {
        for v in &mut self.voices {
            if v.active && v.rack == rack {
                v.sampler.fade_out_16();
            }
        }
    }

    /// Clicklessly ramp down all voices owned by `(rack, track)` over 16 samples.
    pub fn fade_out_track(&mut self, rack: RackId, track: TrackId) {
        for v in &mut self.voices {
            if v.active && v.rack == rack && v.track == track {
                v.sampler.fade_out_16();
            }
        }
    }

    /// Immediate Panic fade (`SHIFT + STOP`): 16-sample anti-click fade on all voices.
    pub fn panic_fade_all(&mut self) {
        for v in &mut self.voices {
            if v.active {
                v.sampler.fade_out_16();
            }
        }
        for t in &mut self.dying_tails {
            if t.active {
                t.sampler.fade_out_16();
            }
        }
    }

    /// Apply real-time `ModMatrixGrid` bipolar modulation deltas (`[-1.0, 1.0]`) to active
    /// voices owned by `(rack, track)` without allocating.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_track_modulation(
        &mut self,
        rack: RackId,
        track: TrackId,
        filter_mode: SvfMode,
        base_cutoff_hz: f32,
        base_resonance: f32,
        base_pitch_semitones: f32,
        fine_cents: f32,
        cutoff_delta: f32,
        res_delta: f32,
        pitch_delta: f32,
    ) {
        let mod_cutoff = (scrub_f32(base_cutoff_hz)
            * 2.0_f32.powf(scrub_f32(cutoff_delta).clamp(-1.0, 1.0) * 4.0))
        .clamp(20.0, 20_000.0);
        let mod_res = (scrub_f32(base_resonance) + scrub_f32(res_delta) * 0.5).clamp(0.0, 0.98);
        let mod_pitch =
            (scrub_f32(base_pitch_semitones) + scrub_f32(pitch_delta) * 12.0).clamp(-48.0, 48.0);

        for v in &mut self.voices {
            if !v.active || v.rack != rack || v.track != track {
                continue;
            }
            if cutoff_delta != 0.0 || res_delta != 0.0 {
                v.filter_l.set_params(filter_mode, mod_cutoff, mod_res);
                v.filter_r.set_params(filter_mode, mod_cutoff, mod_res);
            }
            if pitch_delta != 0.0 {
                v.sampler.set_pitch(mod_pitch, fine_cents);
            }
        }
    }

    /// Gracefully shed one lowest-priority voice (`DspBudgetGovernor` `Guard` shedding).
    ///
    /// Prefers the quietest releasing voice not already fading; otherwise fades out
    /// the oldest lowest-envelope active voice. Returns `true` if a voice was shed.
    pub fn shed_lowest_priority_voice(&mut self) -> bool {
        let mut candidate: Option<(usize, bool, f32, u64)> = None;
        for (i, v) in self.voices.iter().enumerate() {
            if v.is_idle() || v.sampler.is_fading_out() {
                continue;
            }
            let is_rel = v.env.stage() == AhdsrStage::Release;
            let level = v.current_amplitude();
            let seq = v.trigger_seq;
            let better = match candidate {
                None => true,
                Some((_, b_rel, b_lvl, b_seq)) => {
                    (is_rel && !b_rel)
                        || (is_rel == b_rel
                            && (level + 1e-6 < b_lvl
                                || ((level - b_lvl).abs() <= 1e-6 && seq < b_seq)))
                }
            };
            if better {
                candidate = Some((i, is_rel, level, seq));
            }
        }

        if let Some((idx, _, _, _)) = candidate {
            self.voices[idx].sampler.fade_out_16();
            true
        } else {
            false
        }
    }

    /// Render all active voices and dying 16-sample steal tails for `(rack, track)`
    /// into `out = (out_l, out_r)` with track `gains = (gain_l, gain_r)`.
    ///
    /// Returns the number of active voice/tail streams mixed for this track.
    pub fn render_track_voices(
        &mut self,
        rack: RackId,
        track: TrackId,
        samples: &SampleBank,
        out: (&mut [f32; BLOCK_FRAMES], &mut [f32; BLOCK_FRAMES]),
        gains: (f32, f32),
    ) -> usize {
        let (out_l, out_r) = out;
        let (gain_l, gain_r) = gains;
        let gl = scrub_f32(gain_l).clamp(0.0, 4.0);
        let gr = scrub_f32(gain_r).clamp(0.0, 4.0);
        let mut mixed_count = 0usize;

        for v in &mut self.voices {
            if !v.active || v.rack != rack || v.track != track {
                continue;
            }
            let Some(buf) = samples.get(v.sample_slot) else {
                v.active = false;
                v.sampler.stop();
                v.env.reset();
                continue;
            };
            if buf.is_empty() {
                v.active = false;
                v.sampler.stop();
                v.env.reset();
                continue;
            }

            let start_i = usize::from(v.start_delay_samples).min(BLOCK_FRAMES);
            v.start_delay_samples = 0;

            let src_l = buf.left();
            let src_r = buf.right();
            let mut rendered_any = false;

            for i in start_i..BLOCK_FRAMES {
                if !v.sampler.is_active() || v.env.is_idle() {
                    v.active = false;
                    break;
                }

                // Snapshot sampler state so L and R interpolate at identical phase & fade step.
                let mut right_probe = v.sampler;
                let Some(sl) = v.sampler.next_sample(src_l) else {
                    v.active = false;
                    break;
                };
                let sr = right_probe.next_sample(src_r).unwrap_or(0.0);

                let env_v = v.env.next_sample();
                let fl = v.filter_l.process_sample(sl) * env_v;
                let fr = v.filter_r.process_sample(sr) * env_v;

                out_l[i] = scrub_f32(out_l[i] + fl * gl);
                out_r[i] = scrub_f32(out_r[i] + fr * gr);
                rendered_any = true;
            }

            if !v.sampler.is_active() || v.env.is_idle() {
                v.active = false;
            }
            if rendered_any {
                mixed_count += 1;
            }
        }

        // Mix any 16-sample anti-click dying tails belonging to this (rack, track).
        for tail in &mut self.dying_tails {
            if !tail.active || tail.rack != rack || tail.track != track {
                continue;
            }
            let Some(buf) = samples.get(tail.sample_slot) else {
                tail.active = false;
                continue;
            };
            if buf.is_empty() {
                tail.active = false;
                continue;
            }
            let n = tail.sampler.render_block_stereo_add(
                buf.left(),
                buf.right(),
                out_l,
                out_r,
                gl * tail.amp_scale,
                gr * tail.amp_scale,
            );
            if !tail.sampler.is_active() {
                tail.active = false;
            }
            if n > 0 {
                mixed_count += 1;
            }
        }

        let _ = scrub_stereo_block(out_l, out_r);
        mixed_count
    }
}

impl Default for GlobalVoicePool {
    fn default() -> Self {
        Self::new()
    }
}
