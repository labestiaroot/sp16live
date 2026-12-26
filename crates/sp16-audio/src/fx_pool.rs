//! Pooled Track FX (`ActiveTrackFxPool`, 64 pooled slots across `16x16x3`) and
//! fixed Rack/Send/Master FX chains supporting both M1 Stock FX (`7`) and M2 Studio FX (`6`)
//! via [`FxSlotProcessor`], plus clickless 441-sample (`10 ms`) `EqualPowerCrossfade`
//! slot reordering (`WF-07` / `WF-08`, `INV-V3-08`).

use sp16_core::{RackId, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_dsp::{
    peak_abs, scrub_stereo_block, EqualPowerCrossfade, FxParams, FxProcessor, StockFxInstance,
    StockFxKind, StudioFxInstance, StudioFxKind, TailState, BLOCK_FRAMES, SILENCE_THRESHOLD_LINEAR,
};

/// Maximum concurrently instantiated Track FX processors across all 256 tracks (`PRD §3.2`).
pub const TRACK_FX_POOL_CAPACITY: usize = 64;

/// Independent FX slots per Track (`FX1`, `FX2`, `FX3`).
pub const TRACK_FX_SLOTS: usize = 3;

/// Independent FX slots per Rack bus (`FX1`, `FX2`, `FX3`).
pub const RACK_FX_SLOTS: usize = 3;

/// Independent FX slots per Global Send bus (`Send A`, `Send B`).
pub const SEND_FX_SLOTS: usize = 3;

/// Independent FX slots on Master bus (`FX1..FX4`).
pub const MASTER_FX_SLOTS: usize = 4;

/// Number of simultaneous clickless 441-sample track-FX reorder crossfades supported.
const REORDER_XFADE_LANES: usize = 4;

/// Bounded index into [`ActiveTrackFxPool`] (`0..64`).
#[repr(transparent)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct PoolIdx(u8);

impl PoolIdx {
    #[inline]
    pub const fn new(raw: u8) -> Option<Self> {
        if (raw as usize) < TRACK_FX_POOL_CAPACITY {
            Some(Self(raw))
        } else {
            None
        }
    }

    #[inline]
    pub const fn get(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// Failure modes for [`ActiveTrackFxPool`] mutations.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum FxPoolError {
    /// Slot index exceeded `0..=2` (`FX1..FX3`).
    InvalidSlotIndex,
    /// All 64 pooled Track FX slots are already allocated.
    PoolExhausted,
    /// Swap requested identical indices (`slot_a == slot_b`).
    SameSlot,
}

/// Lightweight discriminator for any Stock or Studio FX processor bound to a slot.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum FxSlotKind {
    Stock(StockFxKind),
    Studio(StudioFxKind),
}

/// Zero-allocation inline FX processor supporting both M1 Stock FX (`7`) and M2 Studio FX (`6`).
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum FxSlotProcessor {
    Stock(StockFxInstance),
    Studio(StudioFxInstance),
}

impl FxSlotProcessor {
    pub fn new_stock(kind: StockFxKind) -> Self {
        Self::Stock(StockFxInstance::new(kind))
    }

    pub fn new_studio(kind: StudioFxKind) -> Self {
        Self::Studio(StudioFxInstance::new(kind))
    }

    #[inline]
    pub const fn stock_kind(&self) -> Option<StockFxKind> {
        match self {
            Self::Stock(fx) => Some(fx.kind()),
            Self::Studio(_) => None,
        }
    }

    #[inline]
    pub const fn studio_kind(&self) -> Option<StudioFxKind> {
        match self {
            Self::Stock(_) => None,
            Self::Studio(fx) => Some(fx.kind()),
        }
    }

    #[inline]
    pub const fn kind(&self) -> FxSlotKind {
        match self {
            Self::Stock(fx) => FxSlotKind::Stock(fx.kind()),
            Self::Studio(fx) => FxSlotKind::Studio(fx.kind()),
        }
    }

    /// Return the latest 32-bin Hann-windowed FFT spectrum if this processor is [`StudioFxInstance::Eq`].
    #[inline]
    pub const fn eq_spectrum(&self) -> Option<&[f32; 32]> {
        match self {
            Self::Studio(StudioFxInstance::Eq(eq)) => Some(eq.last_spectrum()),
            _ => None,
        }
    }

    /// Process a stereo block with an external sidechain key `(sc_left, sc_right)` when
    /// supported (`StudioCompFx` / `StudioDuckerFx`), otherwise running standard `process_block`.
    pub fn process_block_sidechain(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sc_left: &[f32; BLOCK_FRAMES],
        sc_right: &[f32; BLOCK_FRAMES],
    ) {
        match self {
            Self::Stock(fx) => fx.process_block(left, right),
            Self::Studio(fx) => fx.process_block_sidechain(left, right, sc_left, sc_right),
        }
    }
}

impl FxProcessor for FxSlotProcessor {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        match self {
            Self::Stock(fx) => fx.process_block(left, right),
            Self::Studio(fx) => fx.process_block(left, right),
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        match self {
            Self::Stock(fx) => fx.tail_state(),
            Self::Studio(fx) => fx.tail_state(),
        }
    }

    fn set_params(&mut self, p: FxParams) {
        match self {
            Self::Stock(fx) => fx.set_params(p),
            Self::Studio(fx) => fx.set_params(p),
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Stock(fx) => fx.reset(),
            Self::Studio(fx) => fx.reset(),
        }
    }
}

#[derive(Clone, Debug)]
struct PoolSlotEntry {
    occupied: bool,
    bypassed: bool,
    rack: RackId,
    track: TrackId,
    slot: u8,
    params: FxParams,
    instance: Option<FxSlotProcessor>,
}

impl PoolSlotEntry {
    const fn empty() -> Self {
        Self {
            occupied: false,
            bypassed: false,
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            slot: 0,
            params: FxParams([0.5, 0.25, 0.0, 0.0, 0.5, 1.0]),
            instance: None,
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        if !self.occupied || self.bypassed {
            return TailState::Sleeping;
        }
        match &self.instance {
            Some(fx) => fx.tail_state(),
            None => TailState::Sleeping,
        }
    }
}

/// Pre-allocated zero-heap crossfade lane for clickless 441-sample FX slot swaps (`WF-08`).
#[derive(Clone, Debug)]
struct ReorderXfadeLane {
    target: Option<(RackId, TrackId)>,
    crossfade: EqualPowerCrossfade,
    old_chain: [Option<FxSlotProcessor>; TRACK_FX_SLOTS],
}

impl ReorderXfadeLane {
    const fn empty() -> Self {
        Self {
            target: None,
            crossfade: EqualPowerCrossfade::new(),
            old_chain: [None, None, None],
        }
    }

    #[inline]
    fn is_active(&self) -> bool {
        self.target.is_some() && self.crossfade.is_active()
    }
}

/// Copy a `StockFxInstance` into a pre-allocated slot without any heap allocation.
///
/// `#[inline(never)]` keeps the stack frame bounded when copying inline delay rings.
#[inline(never)]
fn assign_stock_fx_noalloc(dst: &mut Option<FxSlotProcessor>, kind: StockFxKind) {
    *dst = Some(FxSlotProcessor::new_stock(kind));
}

/// Copy a `StudioFxInstance` into a pre-allocated slot without any heap allocation.
#[inline(never)]
fn assign_studio_fx_noalloc(dst: &mut Option<FxSlotProcessor>, kind: StudioFxKind) {
    *dst = Some(FxSlotProcessor::new_studio(kind));
}

#[inline(never)]
fn clone_fx_processor_noalloc(dst: &mut Option<FxSlotProcessor>, src: &FxSlotProcessor) {
    *dst = Some(src.clone());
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

/// Fixed 64-slot Track FX pool serving all `16 Racks x 16 Tracks x 3 Slots` (`FX1..FX3`).
///
/// Allocated once at engine startup (`new()`) and strictly zero-allocation during
/// real-time audio processing, parameter updates, bypass toggles, and 441-sample
/// clickless slot reordering.
#[derive(Clone, Debug)]
pub struct ActiveTrackFxPool {
    pool: Box<[PoolSlotEntry]>,
    bindings: [[[Option<PoolIdx>; TRACK_FX_SLOTS]; TRACK_COUNT]; RACK_COUNT],
    xfade_lanes: Box<[ReorderXfadeLane]>,
    active_count: usize,
    last_eq_spectrum: [f32; 32],
}

impl ActiveTrackFxPool {
    /// Allocate the fixed 64-slot FX pool and clickless crossfade lanes once off-RT.
    pub fn new() -> Self {
        let mut pool = Vec::with_capacity(TRACK_FX_POOL_CAPACITY);
        for _ in 0..TRACK_FX_POOL_CAPACITY {
            pool.push(PoolSlotEntry::empty());
        }
        let mut xfade_lanes = Vec::with_capacity(REORDER_XFADE_LANES);
        for _ in 0..REORDER_XFADE_LANES {
            xfade_lanes.push(ReorderXfadeLane::empty());
        }
        Self {
            pool: pool.into_boxed_slice(),
            bindings: [[[None; TRACK_FX_SLOTS]; TRACK_COUNT]; RACK_COUNT],
            xfade_lanes: xfade_lanes.into_boxed_slice(),
            active_count: 0,
            last_eq_spectrum: [0.0; 32],
        }
    }

    #[inline]
    pub const fn capacity(&self) -> usize {
        TRACK_FX_POOL_CAPACITY
    }

    #[inline]
    pub const fn active_count(&self) -> usize {
        self.active_count
    }

    #[inline]
    pub const fn last_eq_spectrum(&self) -> &[f32; 32] {
        &self.last_eq_spectrum
    }

    #[inline]
    pub fn slot_pool_idx(&self, rack: RackId, track: TrackId, slot: u8) -> Option<PoolIdx> {
        let s = usize::from(slot);
        if s >= TRACK_FX_SLOTS {
            return None;
        }
        self.bindings[rack.index()][track.index()][s]
    }

    #[inline]
    pub fn slot_kind(&self, rack: RackId, track: TrackId, slot: u8) -> Option<StockFxKind> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        self.pool[idx.index()]
            .instance
            .as_ref()
            .and_then(FxSlotProcessor::stock_kind)
    }

    #[inline]
    pub fn slot_studio_kind(&self, rack: RackId, track: TrackId, slot: u8) -> Option<StudioFxKind> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        self.pool[idx.index()]
            .instance
            .as_ref()
            .and_then(FxSlotProcessor::studio_kind)
    }

    #[inline]
    pub fn slot_processor_kind(
        &self,
        rack: RackId,
        track: TrackId,
        slot: u8,
    ) -> Option<FxSlotKind> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        self.pool[idx.index()]
            .instance
            .as_ref()
            .map(FxSlotProcessor::kind)
    }

    #[inline]
    pub fn slot_eq_spectrum(&self, rack: RackId, track: TrackId, slot: u8) -> Option<[f32; 32]> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        self.pool[idx.index()]
            .instance
            .as_ref()
            .and_then(FxSlotProcessor::eq_spectrum)
            .copied()
    }

    #[inline]
    pub fn slot_params(&self, rack: RackId, track: TrackId, slot: u8) -> Option<FxParams> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        Some(self.pool[idx.index()].params)
    }

    #[inline]
    pub fn slot_bypassed(&self, rack: RackId, track: TrackId, slot: u8) -> Option<bool> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        Some(self.pool[idx.index()].bypassed)
    }

    #[inline]
    pub fn slot_tail_state(&self, rack: RackId, track: TrackId, slot: u8) -> TailState {
        match self.slot_pool_idx(rack, track, slot) {
            Some(idx) => self.pool[idx.index()].tail_state(),
            None => TailState::Sleeping,
        }
    }

    #[inline]
    pub fn is_track_reordering(&self, rack: RackId, track: TrackId) -> bool {
        self.xfade_lanes
            .iter()
            .any(|lane| lane.target == Some((rack, track)) && lane.crossfade.is_active())
    }

    fn acquire_or_reuse_slot(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
    ) -> Result<(PoolIdx, bool), FxPoolError> {
        let s = usize::from(slot);
        if s >= TRACK_FX_SLOTS {
            return Err(FxPoolError::InvalidSlotIndex);
        }
        let r = rack.index();
        let t = track.index();

        if let Some(existing) = self.bindings[r][t][s] {
            return Ok((existing, true));
        }

        let mut free_idx: Option<PoolIdx> = None;
        for (i, entry) in self.pool.iter().enumerate() {
            if !entry.occupied {
                free_idx = PoolIdx::new(i as u8);
                break;
            }
        }
        let Some(pool_idx) = free_idx else {
            return Err(FxPoolError::PoolExhausted);
        };
        Ok((pool_idx, false))
    }

    /// Assign (or replace) a single Track FX slot (`0..=2`) with a Stock FX processor
    /// without ever touching sibling slots.
    pub fn assign_slot(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        kind: StockFxKind,
    ) -> Result<PoolIdx, FxPoolError> {
        let (pool_idx, reused) = self.acquire_or_reuse_slot(rack, track, slot)?;
        let entry = &mut self.pool[pool_idx.index()];
        entry.occupied = true;
        entry.bypassed = false;
        entry.rack = rack;
        entry.track = track;
        entry.slot = slot;
        entry.params = FxParams::default();
        assign_stock_fx_noalloc(&mut entry.instance, kind);
        if let Some(fx) = entry.instance.as_mut() {
            fx.set_params(entry.params);
        }
        if !reused {
            self.bindings[rack.index()][track.index()][usize::from(slot)] = Some(pool_idx);
            self.active_count += 1;
        }
        Ok(pool_idx)
    }

    /// Assign (or replace) a single Track FX slot (`0..=2`) with an M2 Studio FX processor
    /// without ever touching sibling slots.
    pub fn assign_studio_slot(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        kind: StudioFxKind,
    ) -> Result<PoolIdx, FxPoolError> {
        let (pool_idx, reused) = self.acquire_or_reuse_slot(rack, track, slot)?;
        let entry = &mut self.pool[pool_idx.index()];
        entry.occupied = true;
        entry.bypassed = false;
        entry.rack = rack;
        entry.track = track;
        entry.slot = slot;
        entry.params = FxParams([0.5, 0.5, 0.5, 0.5, 0.5, 1.0]);
        assign_studio_fx_noalloc(&mut entry.instance, kind);
        if !reused {
            self.bindings[rack.index()][track.index()][usize::from(slot)] = Some(pool_idx);
            self.active_count += 1;
        }
        Ok(pool_idx)
    }

    /// Update normalized `K1..K6` parameters on a specific Track FX slot (`0..=2`).
    pub fn set_slot_params(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        params: FxParams,
    ) -> bool {
        let Some(idx) = self.slot_pool_idx(rack, track, slot) else {
            return false;
        };
        let entry = &mut self.pool[idx.index()];
        let clean = FxParams::normalized(params.0);
        entry.params = clean;
        if let Some(fx) = entry.instance.as_mut() {
            fx.set_params(clean);
            true
        } else {
            false
        }
    }

    /// Temporarily apply modulated `K1..K6` parameters to the live DSP instance without
    /// overwriting the track's base `entry.params`.
    pub fn apply_modulated_params(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        deltas: &[f32; 6],
    ) {
        let Some(idx) = self.slot_pool_idx(rack, track, slot) else {
            return;
        };
        let entry = &mut self.pool[idx.index()];
        let mut effective = entry.params.0;
        for (dst, &delta) in effective.iter_mut().zip(deltas.iter()) {
            *dst = (*dst + delta).clamp(0.0, 1.0);
        }
        if let Some(fx) = entry.instance.as_mut() {
            fx.set_params(FxParams::normalized(effective));
        }
    }

    /// Toggle bypass on a specific Track FX slot (`0..=2`) without affecting sibling slots.
    pub fn set_slot_bypass(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        bypassed: bool,
    ) -> bool {
        let Some(idx) = self.slot_pool_idx(rack, track, slot) else {
            return false;
        };
        self.pool[idx.index()].bypassed = bypassed;
        true
    }

    /// Remove a specific Track FX slot (`0..=2`) and return its pool slot to the free pool.
    pub fn remove_slot(&mut self, rack: RackId, track: TrackId, slot: u8) -> bool {
        let s = usize::from(slot);
        if s >= TRACK_FX_SLOTS {
            return false;
        }
        let r = rack.index();
        let t = track.index();
        let Some(idx) = self.bindings[r][t][s].take() else {
            return false;
        };
        let entry = &mut self.pool[idx.index()];
        entry.occupied = false;
        entry.bypassed = false;
        entry.instance = None;
        self.active_count = self.active_count.saturating_sub(1);
        true
    }

    /// Clicklessly swap two Track FX slots (`slot_a`, `slot_b` in `0..=2`) on `(rack, track)`
    /// using a `441`-sample (`10 ms` @ `44.1 kHz`) `EqualPowerCrossfade` (`WF-07`/`WF-08`).
    pub fn swap_track_fx_slots(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot_a: u8,
        slot_b: u8,
    ) -> Result<(), FxPoolError> {
        let a = usize::from(slot_a);
        let b = usize::from(slot_b);
        if a >= TRACK_FX_SLOTS || b >= TRACK_FX_SLOTS {
            return Err(FxPoolError::InvalidSlotIndex);
        }
        if a == b {
            return Err(FxPoolError::SameSlot);
        }

        let r = rack.index();
        let t = track.index();
        let old_bindings = self.bindings[r][t];

        // Pick an existing lane for this track, an idle lane, or the lane closest to completion.
        let mut lane_idx = 0usize;
        let mut found = false;
        for (i, lane) in self.xfade_lanes.iter().enumerate() {
            if lane.target == Some((rack, track)) {
                lane_idx = i;
                found = true;
                break;
            }
        }
        if !found {
            let mut min_rem = usize::MAX;
            for (i, lane) in self.xfade_lanes.iter().enumerate() {
                if !lane.is_active() {
                    lane_idx = i;
                    break;
                }
                let rem = lane.crossfade.remaining_samples();
                if rem < min_rem {
                    min_rem = rem;
                    lane_idx = i;
                }
            }
        }

        // Snapshot pre-swap stateful FX instances into the pre-allocated lane (0 heap allocs).
        let lane = &mut self.xfade_lanes[lane_idx];
        lane.target = Some((rack, track));
        for s in 0..TRACK_FX_SLOTS {
            lane.old_chain[s] = None;
            if let Some(pool_idx) = old_bindings[s] {
                let entry = &self.pool[pool_idx.index()];
                if entry.occupied && !entry.bypassed {
                    if let Some(inst) = entry.instance.as_ref() {
                        clone_fx_processor_noalloc(&mut lane.old_chain[s], inst);
                    }
                }
            }
        }
        lane.crossfade = EqualPowerCrossfade::new();
        lane.crossfade.start();

        // Commit swapped slot order in bindings and update slot metadata.
        self.bindings[r][t].swap(a, b);
        if let Some(idx_a) = self.bindings[r][t][a] {
            self.pool[idx_a.index()].slot = slot_a;
        }
        if let Some(idx_b) = self.bindings[r][t][b] {
            self.pool[idx_b.index()].slot = slot_b;
        }

        Ok(())
    }

    /// Process a 64-frame stereo block through Track `(rack, track)`'s `FX1 -> FX2 -> FX3`
    /// chain, auto-skipping sleeping silent tails and blending active 441-sample swaps.
    pub fn process_track_block(
        &mut self,
        rack: RackId,
        track: TrackId,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
    ) {
        self.process_track_block_with_sidechain(rack, track, left, right, None);
    }

    /// Process a 64-frame stereo block through Track `(rack, track)`'s `FX1 -> FX2 -> FX3`
    /// chain with optional external sidechain key `(sc_left, sc_right)`.
    pub fn process_track_block_with_sidechain(
        &mut self,
        rack: RackId,
        track: TrackId,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sidechain: Option<(&[f32; BLOCK_FRAMES], &[f32; BLOCK_FRAMES])>,
    ) {
        let r = rack.index();
        let t = track.index();

        // Check if a clickless 441-sample slot reorder crossfade is active for this track.
        let mut active_lane_idx: Option<usize> = None;
        for (i, lane) in self.xfade_lanes.iter().enumerate() {
            if lane.target == Some((rack, track)) && lane.crossfade.is_active() {
                active_lane_idx = Some(i);
                break;
            }
        }

        if let Some(lane_idx) = active_lane_idx {
            let mut old_l = *left;
            let mut old_r = *right;

            // Branch A: pre-swap FX order running on snapshotted instances.
            for inst_opt in &mut self.xfade_lanes[lane_idx].old_chain {
                if let Some(fx) = inst_opt.as_mut() {
                    if !(fx.tail_state().is_sleeping()
                        && stereo_peak(&old_l, &old_r) < SILENCE_THRESHOLD_LINEAR)
                    {
                        if let Some((sc_l, sc_r)) = sidechain {
                            fx.process_block_sidechain(&mut old_l, &mut old_r, sc_l, sc_r);
                        } else {
                            fx.process_block(&mut old_l, &mut old_r);
                        }
                    }
                }
            }

            // Branch B: live post-swap FX order.
            self.process_live_chain(r, t, left, right, sidechain);

            // Blend Branch A -> Branch B over 441 samples (equal-power).
            let mut blend_l = [0.0f32; BLOCK_FRAMES];
            let mut blend_r = [0.0f32; BLOCK_FRAMES];
            let lane = &mut self.xfade_lanes[lane_idx];
            lane.crossfade.process_block_stereo(
                &old_l,
                &old_r,
                left,
                right,
                &mut blend_l,
                &mut blend_r,
            );
            *left = blend_l;
            *right = blend_r;

            if !lane.crossfade.is_active() {
                lane.target = None;
                lane.old_chain.fill(None);
            }
            let _ = scrub_stereo_block(left, right);
            return;
        }

        self.process_live_chain(r, t, left, right, sidechain);
        let _ = scrub_stereo_block(left, right);
    }

    fn process_live_chain(
        &mut self,
        r: usize,
        t: usize,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sidechain: Option<(&[f32; BLOCK_FRAMES], &[f32; BLOCK_FRAMES])>,
    ) {
        let slots = self.bindings[r][t];
        for pool_idx in slots.into_iter().flatten() {
            let entry = &mut self.pool[pool_idx.index()];
            if !entry.occupied || entry.bypassed {
                continue;
            }
            if let Some(fx) = entry.instance.as_mut() {
                let sc_active = sidechain
                    .is_some_and(|(sl, sr)| stereo_peak(sl, sr) >= SILENCE_THRESHOLD_LINEAR);
                if fx.tail_state().is_sleeping()
                    && !sc_active
                    && stereo_peak(left, right) < SILENCE_THRESHOLD_LINEAR
                {
                    continue;
                }
                if let Some((sc_l, sc_r)) = sidechain {
                    fx.process_block_sidechain(left, right, sc_l, sc_r);
                } else {
                    fx.process_block(left, right);
                }
                if let Some(spec) = fx.eq_spectrum() {
                    self.last_eq_spectrum = *spec;
                }
            }
        }
    }

    /// Returns `true` iff every active Track FX on `rack` has transitioned to `TailState::Sleeping`
    /// and no reorder crossfade is active for `rack`.
    pub fn all_rack_tails_sleeping(&self, rack: RackId) -> bool {
        if self.xfade_lanes.iter().any(
            |lane| matches!(lane.target, Some((r, _)) if r == rack && lane.crossfade.is_active()),
        ) {
            return false;
        }
        let r = rack.index();
        for t in 0..TRACK_COUNT {
            for pool_idx in self.bindings[r][t].into_iter().flatten() {
                if !self.pool[pool_idx.index()].tail_state().is_sleeping() {
                    return false;
                }
            }
        }
        true
    }

    /// Reset all active Track FX tails immediately (used by Panic / GlobalPanic).
    pub fn reset_all_tails(&mut self) {
        for entry in &mut self.pool {
            if entry.occupied {
                if let Some(fx) = entry.instance.as_mut() {
                    fx.reset();
                }
            }
        }
        for lane in &mut self.xfade_lanes {
            lane.target = None;
            lane.crossfade.reset();
            lane.old_chain.fill(None);
        }
        self.last_eq_spectrum.fill(0.0);
    }

    /// Gracefully put one decaying (`TailRemaining`) FX tail to sleep (`DspBudgetGovernor` `Guard`).
    pub fn shed_one_decaying_tail(&mut self) -> bool {
        for entry in &mut self.pool {
            if entry.occupied && !entry.bypassed {
                if let Some(fx) = entry.instance.as_mut() {
                    if matches!(fx.tail_state(), TailState::TailRemaining(_)) {
                        fx.reset();
                        return true;
                    }
                }
            }
        }
        false
    }
}

impl Default for ActiveTrackFxPool {
    fn default() -> Self {
        Self::new()
    }
}

/// Fixed bus FX slot used by Rack FX (`3`/rack), Send A (`3`), Send B (`3`), and Master (`4`).
#[derive(Clone, Debug)]
pub struct BusFxSlot {
    bypassed: bool,
    params: FxParams,
    instance: Option<FxSlotProcessor>,
}

impl BusFxSlot {
    pub const fn empty() -> Self {
        Self {
            bypassed: false,
            params: FxParams([0.5, 0.25, 0.0, 0.0, 0.5, 1.0]),
            instance: None,
        }
    }

    #[inline]
    pub fn is_occupied(&self) -> bool {
        self.instance.is_some()
    }

    #[inline]
    pub fn kind(&self) -> Option<StockFxKind> {
        self.instance.as_ref().and_then(FxSlotProcessor::stock_kind)
    }

    #[inline]
    pub fn studio_kind(&self) -> Option<StudioFxKind> {
        self.instance
            .as_ref()
            .and_then(FxSlotProcessor::studio_kind)
    }

    #[inline]
    pub fn processor_kind(&self) -> Option<FxSlotKind> {
        self.instance.as_ref().map(FxSlotProcessor::kind)
    }

    #[inline]
    pub fn eq_spectrum(&self) -> Option<&[f32; 32]> {
        self.instance
            .as_ref()
            .and_then(FxSlotProcessor::eq_spectrum)
    }

    #[inline]
    pub const fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    #[inline]
    pub fn tail_state(&self) -> TailState {
        if self.bypassed {
            return TailState::Sleeping;
        }
        match &self.instance {
            Some(fx) => fx.tail_state(),
            None => TailState::Sleeping,
        }
    }

    pub fn assign(&mut self, kind: StockFxKind) {
        assign_stock_fx_noalloc(&mut self.instance, kind);
        self.bypassed = false;
        self.params = FxParams::default();
        if let Some(fx) = self.instance.as_mut() {
            fx.set_params(self.params);
        }
    }

    pub fn assign_studio(&mut self, kind: StudioFxKind) {
        assign_studio_fx_noalloc(&mut self.instance, kind);
        self.bypassed = false;
        self.params = FxParams([0.5, 0.5, 0.5, 0.5, 0.5, 1.0]);
    }

    pub fn set_params(&mut self, params: FxParams) -> bool {
        let clean = FxParams::normalized(params.0);
        self.params = clean;
        if let Some(fx) = self.instance.as_mut() {
            fx.set_params(clean);
            true
        } else {
            false
        }
    }

    pub fn set_bypass(&mut self, bypassed: bool) -> bool {
        if self.instance.is_some() {
            self.bypassed = bypassed;
            true
        } else {
            false
        }
    }

    pub fn remove(&mut self) -> bool {
        let was_some = self.instance.is_some();
        self.instance = None;
        self.bypassed = false;
        was_some
    }

    pub fn reset(&mut self) {
        if let Some(fx) = self.instance.as_mut() {
            fx.reset();
        }
    }

    pub fn process_block(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
    ) {
        if self.bypassed {
            return;
        }
        if let Some(fx) = self.instance.as_mut() {
            if fx.tail_state().is_sleeping() && stereo_peak(left, right) < SILENCE_THRESHOLD_LINEAR
            {
                return;
            }
            fx.process_block(left, right);
        }
    }

    pub fn process_block_sidechain(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sc_left: &[f32; BLOCK_FRAMES],
        sc_right: &[f32; BLOCK_FRAMES],
    ) {
        if self.bypassed {
            return;
        }
        if let Some(fx) = self.instance.as_mut() {
            let sc_active = stereo_peak(sc_left, sc_right) >= SILENCE_THRESHOLD_LINEAR;
            if fx.tail_state().is_sleeping()
                && !sc_active
                && stereo_peak(left, right) < SILENCE_THRESHOLD_LINEAR
            {
                return;
            }
            fx.process_block_sidechain(left, right, sc_left, sc_right);
        }
    }
}

impl Default for BusFxSlot {
    fn default() -> Self {
        Self::empty()
    }
}

/// Allocate a heap-backed slice of `count` empty [`BusFxSlot`]s once off-RT without
/// ever constructing a multi-megabyte array on the stack.
pub fn alloc_bus_fx_slots(count: usize) -> Box<[BusFxSlot]> {
    let mut v = Vec::with_capacity(count);
    for _ in 0..count {
        v.push(BusFxSlot::empty());
    }
    v.into_boxed_slice()
}
