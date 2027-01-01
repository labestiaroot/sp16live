//! Pooled Track FX (`ActiveTrackFxPool`, 64 pooled slots across `16x16x3`) and
//! fixed Rack/Send/Master FX chains supporting ALL 20 built-in Stock + Flagship + Studio FX
//! via [`FxSlotProcessor`], pre-allocated `4,000 ms` [`DelayBuffer`] pool (0 RT heap allocs),
//! live BPM & beat-phase tempo synchronization, real-time [`FxVisualSnapshot`] telemetry,
//! lock-free per-rack parallel processing (`RackCell`), and clickless 441-sample (`10 ms`)
//! `EqualPowerCrossfade` slot reordering (`WF-07` / `WF-08`, `INV-V3-08`).

use std::sync::Arc;

use sp16_core::{RackId, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_dsp::{
    peak_abs, scrub_stereo_block, DelayBuffer, DelayMode, EqualPowerCrossfade, FxParams,
    FxProcessor, FxVisualSnapshot, StockFxInstance, StockFxKind, StudioFxInstance, StudioFxKind,
    TailState, TempoDivision, BLOCK_FRAMES, SILENCE_THRESHOLD_LINEAR,
};

use crate::rack_cell::{alloc_zeroed_delay_buffer, RackCell};

/// Maximum concurrently instantiated Track FX processors across all 256 tracks (`PRD §3.2`).
pub const TRACK_FX_POOL_CAPACITY: usize = 64;

/// Pre-allocated external `4,000 ms` stereo [`DelayBuffer`]s shared by Delay & BeatRepeat FX
/// (`8 * 1.41 MiB ~= 11.3 MiB`, well within `BudgetPool::Fx = 64 MiB`, `0` RT heap allocs).
pub const DELAY_4S_POOL_CAPACITY: usize = 8;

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
    /// All reorder crossfade lanes are busy or the target track already has an active crossfade.
    ReorderBusy,
    /// A disjoint `RackCell` remained contended beyond its bounded spin budget.
    LockBusy,
}

/// Pre-allocated lock-free pool of `4,000 ms` stereo [`DelayBuffer`]s (zero RT heap allocs).
pub struct DelayBufferPool {
    buffers: Box<[RackCell<Box<DelayBuffer>>]>,
    in_use_mask: std::sync::atomic::AtomicU8,
}

impl DelayBufferPool {
    /// Allocate `capacity` (`<= DELAY_4S_POOL_CAPACITY`) `4,000 ms` buffers once off-RT.
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.min(DELAY_4S_POOL_CAPACITY);
        let mut buffers = Vec::with_capacity(cap);
        for _ in 0..cap {
            buffers.push(RackCell::new(alloc_zeroed_delay_buffer()));
        }
        Self {
            buffers: buffers.into_boxed_slice(),
            in_use_mask: std::sync::atomic::AtomicU8::new(0),
        }
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.buffers.len()
    }

    /// Acquire a free `4,000 ms` buffer index and reset it (zero RT allocs).
    pub fn acquire(&self) -> Option<u8> {
        use std::sync::atomic::Ordering;
        let cap = self.buffers.len();
        let mut mask = self.in_use_mask.load(Ordering::Acquire);
        loop {
            let mut found = None;
            for i in 0..cap {
                if (mask & (1u8 << i)) == 0 {
                    found = Some(i);
                    break;
                }
            }
            let i = found?;
            let next = mask | (1u8 << i);
            match self.in_use_mask.compare_exchange_weak(
                mask,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    if let Some(mut buf) = self.buffers[i].borrow_mut_lockfree() {
                        buf.reset();
                    }
                    return Some(i as u8);
                }
                Err(obs) => mask = obs,
            }
        }
    }

    /// Release a previously acquired buffer index (zero RT allocs).
    pub fn release(&self, idx: u8) {
        use std::sync::atomic::Ordering;
        let i = usize::from(idx);
        if i < self.buffers.len() {
            if let Some(mut buf) = self.buffers[i].borrow_mut_lockfree() {
                buf.reset();
            }
            self.in_use_mask.fetch_and(!(1u8 << i), Ordering::AcqRel);
        }
    }

    /// Lock-free exclusive access to buffer `idx` for disjoint parallel racks.
    #[inline]
    pub fn with_buffer_lockfree<R>(
        &self,
        idx: u8,
        f: impl FnOnce(&mut DelayBuffer) -> R,
    ) -> Option<R> {
        let i = usize::from(idx);
        let cell = self.buffers.get(i)?;
        let mut guard = cell.try_borrow_mut()?;
        Some(f(&mut guard))
    }

    /// Reset all buffers cleanly (Panic / GlobalPanic).
    pub fn reset_all(&self) {
        for cell in self.buffers.iter() {
            if let Some(mut buf) = cell.borrow_mut_lockfree() {
                buf.reset();
            }
        }
    }
}

impl core::fmt::Debug for DelayBufferPool {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DelayBufferPool")
            .field("capacity", &self.buffers.len())
            .finish()
    }
}

/// Lightweight discriminator for any Stock, Flagship, or Studio FX processor bound to a slot.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum FxSlotKind {
    Stock(StockFxKind),
    Studio(StudioFxKind),
}

/// Zero-allocation inline FX processor supporting all 14 Stock + Flagship FX and 6 Studio FX.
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

    /// Returns `true` if this processor benefits from a `4,000 ms` external [`DelayBuffer`].
    #[inline]
    pub const fn uses_external_delay_buffer(&self) -> bool {
        matches!(
            self,
            Self::Stock(StockFxInstance::Delay(_))
                | Self::Stock(StockFxInstance::BeatRepeat(_))
                | Self::Studio(StudioFxInstance::MultiDelay(_))
        )
    }

    /// Return the latest 32-bin Hann-windowed FFT spectrum if this processor is [`StudioFxInstance::Eq`].
    #[inline]
    pub const fn eq_spectrum(&self) -> Option<&[f32; 32]> {
        match self {
            Self::Studio(StudioFxInstance::Eq(eq)) => Some(eq.last_spectrum()),
            _ => None,
        }
    }

    /// Enable or disable per-block 64-pt FFT spectrum computation on `StudioEqFx`.
    #[inline]
    pub fn set_eq_spectrum_enabled(&mut self, enabled: bool) {
        if let Self::Studio(StudioFxInstance::Eq(eq)) = self {
            eq.set_spectrum_enabled(enabled);
        }
    }

    /// Enable or disable full `4,000 ms` K1 delay-time range when an external `DelayBuffer`
    /// is attached (`StockDelayFx` / `StudioMultiDelayFx`).
    #[inline]
    pub fn set_external_buffer_attached(&mut self, attached: bool) {
        match self {
            Self::Stock(StockFxInstance::Delay(d)) => d.set_external_buffer_attached(attached),
            Self::Studio(StudioFxInstance::MultiDelay(md)) => {
                md.set_external_buffer_attached(attached)
            }
            _ => {}
        }
    }

    /// Configure `StudioCompFx` look-ahead time in milliseconds (`0.0..=2.0 ms`).
    #[inline]
    pub fn set_comp_lookahead_ms(&mut self, lookahead_ms: f32) -> bool {
        if let Self::Studio(StudioFxInstance::Compressor(comp)) = self {
            comp.set_lookahead_ms(lookahead_ms);
            true
        } else {
            false
        }
    }

    /// Query `StudioCompFx` look-ahead length in samples (`0..=88`).
    #[inline]
    pub const fn comp_lookahead_samples(&self) -> Option<usize> {
        if let Self::Studio(StudioFxInstance::Compressor(comp)) = self {
            Some(comp.lookahead_samples())
        } else {
            None
        }
    }

    /// Query active `DelayMode` (`Digital` or `Tape`) if this processor is a Delay.
    #[inline]
    pub const fn delay_mode(&self) -> Option<DelayMode> {
        match self {
            Self::Stock(StockFxInstance::Delay(d)) => Some(d.delay_mode()),
            Self::Studio(StudioFxInstance::MultiDelay(md)) => Some(md.delay_mode()),
            _ => None,
        }
    }

    /// Capture live [`FxVisualSnapshot`] for UI curves, meters, taps, and decay envelopes.
    #[inline]
    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        match self {
            Self::Stock(fx) => fx.visual_snapshot(),
            Self::Studio(fx) => fx.visual_snapshot(),
        }
    }

    /// Synchronize tempo-aware FX (`Delay`, `MultiDelay`, `Ducker`, `Flanger`, `Phaser`,
    /// `AutoFilter`, `BeatRepeat`) with current sequencer BPM and beat phase (`0.0..1.0`).
    ///
    /// Properly propagates `tempo_sync_enabled == false` so toggling tempo sync OFF
    /// immediately reverts FX back to free knob time/rate.
    pub fn sync_tempo(
        &mut self,
        bpm: f32,
        beat_phase: f32,
        tempo_sync_enabled: bool,
        division: TempoDivision,
    ) {
        match self {
            Self::Stock(StockFxInstance::Delay(d)) => {
                if tempo_sync_enabled || d.is_tempo_sync() {
                    d.set_tempo_sync(tempo_sync_enabled, bpm, division);
                }
            }
            Self::Stock(StockFxInstance::Flanger(fl)) => {
                if tempo_sync_enabled || fl.is_tempo_sync() {
                    fl.set_tempo_sync(tempo_sync_enabled, bpm, division);
                }
            }
            Self::Stock(StockFxInstance::Phaser(ph)) => {
                if tempo_sync_enabled || ph.is_tempo_sync() {
                    ph.set_tempo_sync(tempo_sync_enabled, bpm, division);
                }
            }
            Self::Stock(StockFxInstance::AutoFilter(af)) => {
                if tempo_sync_enabled || af.is_tempo_sync() {
                    af.set_tempo_sync(tempo_sync_enabled, bpm, division);
                }
            }
            Self::Stock(StockFxInstance::BeatRepeat(br)) => {
                br.set_bpm(bpm);
            }
            Self::Studio(StudioFxInstance::Ducker(dk)) => {
                dk.set_bpm(bpm);
                dk.sync_beat_phase(beat_phase);
            }
            Self::Studio(StudioFxInstance::MultiDelay(md))
                if tempo_sync_enabled || md.is_tempo_sync() =>
            {
                md.set_tempo_sync(tempo_sync_enabled, bpm, division);
            }
            _ => {}
        }
    }

    /// Configure delay topology (`DelayMode::Digital` or `DelayMode::Tape`) if applicable.
    pub fn set_delay_mode(&mut self, mode: DelayMode) {
        match self {
            Self::Stock(StockFxInstance::Delay(d)) => d.set_delay_mode(mode),
            Self::Studio(StudioFxInstance::MultiDelay(md)) => md.set_delay_mode(mode),
            _ => {}
        }
    }

    /// Process a stereo block with optional external `4,000 ms` [`DelayBuffer`] and optional
    /// sidechain key `(sc_left, sc_right)` (zero RT heap allocs).
    pub fn process_block_full(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sidechain: Option<(&[f32; BLOCK_FRAMES], &[f32; BLOCK_FRAMES])>,
        ext_delay: Option<&mut DelayBuffer>,
    ) {
        if let Some(delay_buf) = ext_delay {
            match self {
                Self::Stock(StockFxInstance::Delay(d)) => {
                    d.process_block_with_buffer(left, right, delay_buf);
                    return;
                }
                Self::Stock(StockFxInstance::BeatRepeat(br)) => {
                    br.process_block_with_buffer(left, right, delay_buf);
                    return;
                }
                Self::Studio(StudioFxInstance::MultiDelay(md)) => {
                    md.process_block_with_buffer(left, right, delay_buf);
                    return;
                }
                _ => {}
            }
        }
        if let Some((sc_l, sc_r)) = sidechain {
            self.process_block_sidechain(left, right, sc_l, sc_r);
        } else {
            self.process_block(left, right);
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

/// Allocate a pre-allocated heap box holding a tiny `Utility` FX once off-RT so RT slot
/// assignments and O(1) pointer swaps never allocate or copy `131 KiB` on the stack.
#[inline(never)]
fn alloc_preallocated_fx_box() -> Box<FxSlotProcessor> {
    Box::new(FxSlotProcessor::new_stock(StockFxKind::Utility))
}

#[derive(Clone, Debug)]
struct PoolSlotEntry {
    occupied: bool,
    bypassed: bool,
    rack: RackId,
    track: TrackId,
    slot: u8,
    params: FxParams,
    tempo_sync: bool,
    tempo_division: TempoDivision,
    delay_mode: DelayMode,
    delay_buf_idx: Option<u8>,
    mod_params_dirty: bool,
    /// Pre-allocated heap-backed FX storage (`0` RT heap allocs, O(1) pointer swap on reorder!).
    storage: Box<FxSlotProcessor>,
}

impl PoolSlotEntry {
    #[inline(never)]
    fn empty() -> Self {
        Self {
            occupied: false,
            bypassed: false,
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            slot: 0,
            params: FxParams([0.5, 0.25, 0.0, 0.0, 0.5, 1.0]),
            tempo_sync: false,
            tempo_division: TempoDivision::EighthDotted,
            delay_mode: DelayMode::Digital,
            delay_buf_idx: None,
            mod_params_dirty: false,
            storage: alloc_preallocated_fx_box(),
        }
    }

    #[inline]
    fn active_processor(&self) -> Option<&FxSlotProcessor> {
        if self.occupied {
            Some(&self.storage)
        } else {
            None
        }
    }

    #[inline]
    fn active_processor_mut(&mut self) -> Option<&mut FxSlotProcessor> {
        if self.occupied {
            Some(&mut self.storage)
        } else {
            None
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        if !self.occupied || self.bypassed {
            return TailState::Sleeping;
        }
        self.storage.tail_state()
    }
}

/// Pre-allocated zero-heap crossfade lane for clickless 441-sample FX slot swaps (`WF-08`).
///
/// Holds pre-allocated `Box<FxSlotProcessor>` boxes swapped in O(1) (`core::mem::swap`)
/// with live `PoolSlotEntry::storage`, eliminating `3 × 131 KiB = 393 KiB` Core 3 memcpy spikes!
#[derive(Clone, Debug)]
struct ReorderXfadeLane {
    target: Option<(RackId, TrackId)>,
    crossfade: EqualPowerCrossfade,
    old_active: [bool; TRACK_FX_SLOTS],
    old_chain: [Box<FxSlotProcessor>; TRACK_FX_SLOTS],
}

impl ReorderXfadeLane {
    #[inline(never)]
    fn new_empty() -> Self {
        Self {
            target: None,
            crossfade: EqualPowerCrossfade::new(),
            old_active: [false; TRACK_FX_SLOTS],
            old_chain: core::array::from_fn(|_| alloc_preallocated_fx_box()),
        }
    }

    #[inline]
    fn is_active(&self) -> bool {
        self.target.is_some() && self.crossfade.is_active()
    }
}

#[inline(never)]
fn push_empty_pool_entry(dst: &mut Vec<RackCell<PoolSlotEntry>>) {
    dst.push(RackCell::new(PoolSlotEntry::empty()));
}

/// Initialize a Stock/Flagship FX directly inside a pre-allocated heap box without any heap alloc.
#[inline(never)]
fn init_stock_fx_in_box(dst: &mut FxSlotProcessor, kind: StockFxKind) {
    if dst.stock_kind() == Some(kind) {
        dst.reset();
        return;
    }
    *dst = FxSlotProcessor::new_stock(kind);
}

/// Initialize a Studio FX directly inside a pre-allocated heap box without any heap alloc.
#[inline(never)]
fn init_studio_fx_in_box(dst: &mut FxSlotProcessor, kind: StudioFxKind) {
    if dst.studio_kind() == Some(kind) {
        dst.reset();
        return;
    }
    *dst = FxSlotProcessor::new_studio(kind);
}

#[inline(never)]
fn init_fx_kind_in_box(dst: &mut FxSlotProcessor, kind: FxSlotKind) {
    match kind {
        FxSlotKind::Stock(k) => init_stock_fx_in_box(dst, k),
        FxSlotKind::Studio(k) => init_studio_fx_in_box(dst, k),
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

const BINDING_NONE: u8 = 0xFF;

/// Lock-free internal storage shared by [`ActiveTrackFxPool`] so Core 3 and Core 1 can
/// execute Track FX chains for disjoint racks in parallel with zero `Mutex` locks!
pub(crate) struct TrackFxParallelStore {
    pool: Box<[RackCell<PoolSlotEntry>]>,
    xfade_lanes: Box<[RackCell<ReorderXfadeLane>]>,
    delay_pool: Box<DelayBufferPool>,
    bindings: [[[std::sync::atomic::AtomicU8; TRACK_FX_SLOTS]; TRACK_COUNT]; RACK_COUNT],
}

impl TrackFxParallelStore {
    #[inline(never)]
    fn new(delay_pool_capacity: usize) -> Self {
        let mut pool = Vec::with_capacity(TRACK_FX_POOL_CAPACITY);
        for _ in 0..TRACK_FX_POOL_CAPACITY {
            push_empty_pool_entry(&mut pool);
        }
        let mut xfade_lanes = Vec::with_capacity(REORDER_XFADE_LANES);
        for _ in 0..REORDER_XFADE_LANES {
            xfade_lanes.push(RackCell::new(ReorderXfadeLane::new_empty()));
        }
        Self {
            pool: pool.into_boxed_slice(),
            xfade_lanes: xfade_lanes.into_boxed_slice(),
            delay_pool: Box::new(DelayBufferPool::new(delay_pool_capacity)),
            bindings: core::array::from_fn(|_| {
                core::array::from_fn(|_| {
                    core::array::from_fn(|_| std::sync::atomic::AtomicU8::new(BINDING_NONE))
                })
            }),
        }
    }

    #[inline]
    fn load_binding(&self, r: usize, t: usize, s: usize) -> Option<PoolIdx> {
        let raw = self.bindings[r][t][s].load(std::sync::atomic::Ordering::Acquire);
        if raw == BINDING_NONE {
            None
        } else {
            PoolIdx::new(raw)
        }
    }

    #[inline]
    fn store_binding(&self, r: usize, t: usize, s: usize, val: Option<PoolIdx>) {
        let raw = val.map_or(BINDING_NONE, PoolIdx::get);
        self.bindings[r][t][s].store(raw, std::sync::atomic::Ordering::Release);
    }

    /// Lock-free per-track FX execution safe when Core 3 and Core 1 process disjoint racks!
    /// Returns `(optional_eq_spectrum, optional_focused_visual)`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn process_track_lockfree(
        &self,
        rack: RackId,
        track: TrackId,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sidechain: Option<(&[f32; BLOCK_FRAMES], &[f32; BLOCK_FRAMES])>,
        bpm: f32,
        beat_phase: f32,
        mod_deltas_per_slot: Option<&[[f32; 6]; TRACK_FX_SLOTS]>,
        capture_visual_slot: Option<u8>,
    ) -> (Option<[f32; 32]>, Option<FxVisualSnapshot>) {
        let r = rack.index();
        let t = track.index();

        // Check if a clickless 441-sample slot reorder crossfade lane targets this track.
        let mut active_lane_idx: Option<usize> = None;
        for (i, lane_cell) in self.xfade_lanes.iter().enumerate() {
            let Some(lane) = lane_cell.borrow_mut_lockfree() else {
                continue;
            };
            if lane.target == Some((rack, track)) && lane.crossfade.is_active() {
                active_lane_idx = Some(i);
                break;
            }
        }

        if let Some(lane_idx) = active_lane_idx {
            let mut old_l = *left;
            let mut old_r = *right;

            if let Some(mut lane) = self.xfade_lanes[lane_idx].borrow_mut_lockfree() {
                for s in 0..TRACK_FX_SLOTS {
                    if lane.old_active[s] {
                        let fx = &mut lane.old_chain[s];
                        fx.set_eq_spectrum_enabled(false);
                        if !(fx.tail_state().is_sleeping()
                            && stereo_peak(&old_l, &old_r) < SILENCE_THRESHOLD_LINEAR)
                        {
                            fx.process_block_full(&mut old_l, &mut old_r, sidechain, None);
                        }
                    }
                }
            }

            let res = self.process_live_chain_lockfree(
                r,
                t,
                left,
                right,
                sidechain,
                bpm,
                beat_phase,
                mod_deltas_per_slot,
                capture_visual_slot,
            );

            let mut blend_l = [0.0f32; BLOCK_FRAMES];
            let mut blend_r = [0.0f32; BLOCK_FRAMES];
            if let Some(mut lane) = self.xfade_lanes[lane_idx].borrow_mut_lockfree() {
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
                    lane.old_active = [false; TRACK_FX_SLOTS];
                }
            }
            let _ = scrub_stereo_block(left, right);
            return res;
        }

        let res = self.process_live_chain_lockfree(
            r,
            t,
            left,
            right,
            sidechain,
            bpm,
            beat_phase,
            mod_deltas_per_slot,
            capture_visual_slot,
        );
        let _ = scrub_stereo_block(left, right);
        res
    }

    #[allow(clippy::too_many_arguments)]
    fn process_live_chain_lockfree(
        &self,
        r: usize,
        t: usize,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sidechain: Option<(&[f32; BLOCK_FRAMES], &[f32; BLOCK_FRAMES])>,
        bpm: f32,
        beat_phase: f32,
        mod_deltas_per_slot: Option<&[[f32; 6]; TRACK_FX_SLOTS]>,
        capture_visual_slot: Option<u8>,
    ) -> (Option<[f32; 32]>, Option<FxVisualSnapshot>) {
        let mut eq_spec: Option<[f32; 32]> = None;
        let mut visual_snap: Option<FxVisualSnapshot> = None;

        for slot_i in 0..TRACK_FX_SLOTS {
            let Some(pool_idx) = self.load_binding(r, t, slot_i) else {
                continue;
            };
            let Some(mut entry) = self.pool[pool_idx.index()].borrow_mut_lockfree() else {
                continue;
            };
            if !entry.occupied || entry.bypassed {
                continue;
            }
            let tempo_sync = entry.tempo_sync;
            let tempo_div = entry.tempo_division;
            let delay_idx = entry.delay_buf_idx;
            let base_params = entry.params;
            let is_focused = capture_visual_slot == Some(slot_i as u8);

            let has_slot_mod =
                mod_deltas_per_slot.is_some_and(|all| all[slot_i].iter().any(|&d| d != 0.0));
            if has_slot_mod {
                if let Some(deltas_all) = mod_deltas_per_slot {
                    let deltas = &deltas_all[slot_i];
                    let mut effective = base_params.0;
                    for (dst, &delta) in effective.iter_mut().zip(deltas.iter()) {
                        *dst = (*dst + delta).clamp(0.0, 1.0);
                    }
                    entry.storage.set_params(FxParams::normalized(effective));
                    entry.mod_params_dirty = true;
                }
            } else if entry.mod_params_dirty {
                // Restore base parameters immediately when FX modulation returns to 0 / clears.
                entry.storage.set_params(base_params);
                entry.mod_params_dirty = false;
            }

            let fx = &mut entry.storage;
            // Gate 64-pt FFT strictly to the focused FX slot (saving Cortex-A9 CPU).
            fx.set_eq_spectrum_enabled(is_focused);
            fx.sync_tempo(bpm, beat_phase, tempo_sync, tempo_div);

            let sc_active =
                sidechain.is_some_and(|(sl, sr)| stereo_peak(sl, sr) >= SILENCE_THRESHOLD_LINEAR);
            let should_skip = fx.tail_state().is_sleeping()
                && !sc_active
                && stereo_peak(left, right) < SILENCE_THRESHOLD_LINEAR;

            if !should_skip {
                if let Some(db_idx) = delay_idx {
                    let _ = self.delay_pool.with_buffer_lockfree(db_idx, |delay_buf| {
                        fx.process_block_full(left, right, sidechain, Some(delay_buf));
                    });
                } else {
                    fx.process_block_full(left, right, sidechain, None);
                }
            }

            if is_focused {
                if let Some(spec) = fx.eq_spectrum() {
                    eq_spec = Some(*spec);
                }
                visual_snap = Some(fx.visual_snapshot());
            }
        }
        (eq_spec, visual_snap)
    }
}

/// Fixed 64-slot Track FX pool serving all `16 Racks x 16 Tracks x 3 Slots` (`FX1..FX3`).
///
/// Allocated once at engine startup (`new()`) and strictly zero-allocation during
/// real-time audio processing, parameter updates, bypass toggles, and 441-sample
/// clickless slot reordering.
pub struct ActiveTrackFxPool {
    store: Arc<TrackFxParallelStore>,
    active_count: usize,
    last_eq_spectrum: [f32; 32],
    last_bpm: f32,
    last_beat_phase: f32,
}

impl Clone for ActiveTrackFxPool {
    fn clone(&self) -> Self {
        let mut cloned = Self::new();
        cloned.active_count = self.active_count;
        cloned.last_eq_spectrum = self.last_eq_spectrum;
        cloned.last_bpm = self.last_bpm;
        cloned.last_beat_phase = self.last_beat_phase;
        for r in 0..RACK_COUNT {
            for t in 0..TRACK_COUNT {
                for s in 0..TRACK_FX_SLOTS {
                    cloned
                        .store
                        .store_binding(r, t, s, self.store.load_binding(r, t, s));
                }
            }
        }
        for i in 0..TRACK_FX_POOL_CAPACITY {
            if let Some(src) = self.store.pool[i].borrow_mut_lockfree() {
                let src_e = src.clone();
                drop(src);
                if let Some(mut dst) = cloned.store.pool[i].borrow_mut_lockfree() {
                    *dst = src_e;
                }
            }
        }
        cloned
    }
}

impl core::fmt::Debug for ActiveTrackFxPool {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ActiveTrackFxPool")
            .field("active_count", &self.active_count)
            .finish()
    }
}

impl ActiveTrackFxPool {
    /// Allocate the fixed 64-slot FX pool, `4,000 ms` `DelayBufferPool`, and clickless
    /// crossfade lanes once off-RT.
    pub fn new() -> Self {
        Self::with_delay_buffer_count(DELAY_4S_POOL_CAPACITY / 2)
    }

    /// Construct with an explicit number of pre-allocated `4,000 ms` stereo delay buffers.
    pub fn with_delay_buffer_count(delay_buf_count: usize) -> Self {
        Self {
            store: Arc::new(TrackFxParallelStore::new(delay_buf_count)),
            active_count: 0,
            last_eq_spectrum: [0.0; 32],
            last_bpm: 120.0,
            last_beat_phase: 0.0,
        }
    }

    #[inline]
    pub(crate) fn parallel_store(&self) -> Arc<TrackFxParallelStore> {
        Arc::clone(&self.store)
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
    pub fn set_transport_tempo(&mut self, bpm: f32, beat_phase: f32) {
        self.last_bpm = bpm;
        self.last_beat_phase = beat_phase;
    }

    #[inline]
    pub fn slot_pool_idx(&self, rack: RackId, track: TrackId, slot: u8) -> Option<PoolIdx> {
        let s = usize::from(slot);
        if s >= TRACK_FX_SLOTS {
            return None;
        }
        self.store.load_binding(rack.index(), track.index(), s)
    }

    #[inline]
    pub fn slot_kind(&self, rack: RackId, track: TrackId, slot: u8) -> Option<StockFxKind> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        let entry = self.store.pool[idx.index()].borrow_mut_lockfree()?;
        entry
            .active_processor()
            .and_then(FxSlotProcessor::stock_kind)
    }

    #[inline]
    pub fn slot_studio_kind(&self, rack: RackId, track: TrackId, slot: u8) -> Option<StudioFxKind> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        let entry = self.store.pool[idx.index()].borrow_mut_lockfree()?;
        entry
            .active_processor()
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
        let entry = self.store.pool[idx.index()].borrow_mut_lockfree()?;
        entry.active_processor().map(FxSlotProcessor::kind)
    }

    #[inline]
    pub fn slot_eq_spectrum(&self, rack: RackId, track: TrackId, slot: u8) -> Option<[f32; 32]> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        let entry = self.store.pool[idx.index()].borrow_mut_lockfree()?;
        entry
            .active_processor()
            .and_then(FxSlotProcessor::eq_spectrum)
            .copied()
    }

    /// Capture live [`FxVisualSnapshot`] from a specific Track FX slot (`0..=2`).
    #[inline]
    pub fn slot_visual_snapshot(
        &self,
        rack: RackId,
        track: TrackId,
        slot: u8,
    ) -> Option<FxVisualSnapshot> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        let entry = self.store.pool[idx.index()].borrow_mut_lockfree()?;
        entry
            .active_processor()
            .map(FxSlotProcessor::visual_snapshot)
    }

    #[inline]
    pub fn slot_params(&self, rack: RackId, track: TrackId, slot: u8) -> Option<FxParams> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        let entry = self.store.pool[idx.index()].borrow_mut_lockfree()?;
        Some(entry.params)
    }

    #[inline]
    pub fn slot_bypassed(&self, rack: RackId, track: TrackId, slot: u8) -> Option<bool> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        let entry = self.store.pool[idx.index()].borrow_mut_lockfree()?;
        Some(entry.bypassed)
    }

    #[inline]
    pub fn slot_has_4s_delay_buffer(&self, rack: RackId, track: TrackId, slot: u8) -> bool {
        let Some(idx) = self.slot_pool_idx(rack, track, slot) else {
            return false;
        };
        self.store.pool[idx.index()]
            .borrow_mut_lockfree()
            .is_some_and(|entry| entry.delay_buf_idx.is_some())
    }

    #[inline]
    pub fn slot_comp_lookahead_samples(
        &self,
        rack: RackId,
        track: TrackId,
        slot: u8,
    ) -> Option<usize> {
        let idx = self.slot_pool_idx(rack, track, slot)?;
        let entry = self.store.pool[idx.index()].borrow_mut_lockfree()?;
        entry
            .active_processor()
            .and_then(FxSlotProcessor::comp_lookahead_samples)
    }

    #[inline]
    pub fn slot_tail_state(&self, rack: RackId, track: TrackId, slot: u8) -> TailState {
        match self.slot_pool_idx(rack, track, slot) {
            Some(idx) => match self.store.pool[idx.index()].borrow_mut_lockfree() {
                Some(entry) => entry.tail_state(),
                None => TailState::TailRemaining(1),
            },
            None => TailState::Sleeping,
        }
    }

    #[inline]
    pub fn is_track_reordering(&self, rack: RackId, track: TrackId) -> bool {
        self.store.xfade_lanes.iter().any(|cell| {
            let Some(lane) = cell.borrow_mut_lockfree() else {
                return false;
            };
            lane.target == Some((rack, track)) && lane.crossfade.is_active()
        })
    }

    fn acquire_or_reuse_slot(
        &self,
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

        if let Some(existing) = self.store.load_binding(r, t, s) {
            return Ok((existing, true));
        }

        let mut free_idx: Option<PoolIdx> = None;
        for (i, cell) in self.store.pool.iter().enumerate() {
            if cell
                .borrow_mut_lockfree()
                .is_some_and(|entry| !entry.occupied)
            {
                free_idx = PoolIdx::new(i as u8);
                break;
            }
        }
        let Some(pool_idx) = free_idx else {
            return Err(FxPoolError::PoolExhausted);
        };
        Ok((pool_idx, false))
    }

    /// Assign (or replace) a single Track FX slot (`0..=2`) with a Stock or Flagship FX
    /// processor without ever touching sibling slots. Automatically binds a pre-allocated
    /// `4,000 ms` `DelayBuffer` for `Delay` and `BeatRepeat` with 0 RT allocs.
    pub fn assign_slot(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        kind: StockFxKind,
    ) -> Result<PoolIdx, FxPoolError> {
        let (pool_idx, reused) = self.acquire_or_reuse_slot(rack, track, slot)?;
        let old_db = self.store.pool[pool_idx.index()]
            .borrow_mut_lockfree()
            .and_then(|mut entry| entry.delay_buf_idx.take());
        if let Some(db) = old_db {
            self.store.delay_pool.release(db);
        }
        let needs_4s = matches!(kind, StockFxKind::Delay | StockFxKind::BeatRepeat);
        let new_db = if needs_4s {
            self.store.delay_pool.acquire()
        } else {
            None
        };

        {
            let Some(mut entry) = self.store.pool[pool_idx.index()].borrow_mut_lockfree() else {
                if let Some(db) = new_db {
                    self.store.delay_pool.release(db);
                }
                return Err(FxPoolError::LockBusy);
            };
            entry.occupied = true;
            entry.bypassed = false;
            entry.rack = rack;
            entry.track = track;
            entry.slot = slot;
            entry.params = FxParams::default();
            entry.tempo_sync = false;
            entry.tempo_division = TempoDivision::EighthDotted;
            entry.delay_mode = DelayMode::Digital;
            entry.delay_buf_idx = new_db;
            entry.mod_params_dirty = false;
            init_stock_fx_in_box(&mut entry.storage, kind);
            entry.storage.set_external_buffer_attached(new_db.is_some());
            let params = entry.params;
            entry.storage.set_params(params);
        }
        if !reused {
            self.store.store_binding(
                rack.index(),
                track.index(),
                usize::from(slot),
                Some(pool_idx),
            );
            self.active_count += 1;
        }
        Ok(pool_idx)
    }

    /// Assign (or replace) a single Track FX slot (`0..=2`) with a Studio FX processor
    /// without ever touching sibling slots. Automatically binds a `4,000 ms` `DelayBuffer`
    /// for `StudioFxKind::MultiDelay`.
    pub fn assign_studio_slot(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        kind: StudioFxKind,
    ) -> Result<PoolIdx, FxPoolError> {
        let (pool_idx, reused) = self.acquire_or_reuse_slot(rack, track, slot)?;
        let old_db = self.store.pool[pool_idx.index()]
            .borrow_mut_lockfree()
            .and_then(|mut entry| entry.delay_buf_idx.take());
        if let Some(db) = old_db {
            self.store.delay_pool.release(db);
        }
        let new_db = if matches!(kind, StudioFxKind::MultiDelay) {
            self.store.delay_pool.acquire()
        } else {
            None
        };

        {
            let Some(mut entry) = self.store.pool[pool_idx.index()].borrow_mut_lockfree() else {
                if let Some(db) = new_db {
                    self.store.delay_pool.release(db);
                }
                return Err(FxPoolError::LockBusy);
            };
            entry.occupied = true;
            entry.bypassed = false;
            entry.rack = rack;
            entry.track = track;
            entry.slot = slot;
            entry.params = FxParams([0.5, 0.5, 0.5, 0.5, 0.5, 1.0]);
            entry.tempo_sync = false;
            entry.tempo_division = TempoDivision::EighthDotted;
            entry.delay_mode = DelayMode::Digital;
            entry.delay_buf_idx = new_db;
            entry.mod_params_dirty = false;
            init_studio_fx_in_box(&mut entry.storage, kind);
            let params = entry.params;
            entry.storage.set_params(params);
            entry.storage.set_external_buffer_attached(new_db.is_some());
        }
        if !reused {
            self.store.store_binding(
                rack.index(),
                track.index(),
                usize::from(slot),
                Some(pool_idx),
            );
            self.active_count += 1;
        }
        Ok(pool_idx)
    }

    /// Configure tempo sync (`enabled`, `division`) on a Track FX slot (`0..=2`).
    pub fn set_slot_tempo_sync(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        enabled: bool,
        division: TempoDivision,
    ) -> bool {
        let Some(idx) = self.slot_pool_idx(rack, track, slot) else {
            return false;
        };
        let Some(mut entry) = self.store.pool[idx.index()].borrow_mut_lockfree() else {
            return false;
        };
        entry.tempo_sync = enabled;
        entry.tempo_division = division;
        let bpm = self.last_bpm;
        let phase = self.last_beat_phase;
        if let Some(fx) = entry.active_processor_mut() {
            fx.sync_tempo(bpm, phase, enabled, division);
            true
        } else {
            false
        }
    }

    /// Configure delay mode (`Digital` or `Tape`) on a Track FX slot (`0..=2`).
    pub fn set_slot_delay_mode(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        mode: DelayMode,
    ) -> bool {
        let Some(idx) = self.slot_pool_idx(rack, track, slot) else {
            return false;
        };
        let Some(mut entry) = self.store.pool[idx.index()].borrow_mut_lockfree() else {
            return false;
        };
        entry.delay_mode = mode;
        if let Some(fx) = entry.active_processor_mut() {
            fx.set_delay_mode(mode);
            true
        } else {
            false
        }
    }

    /// Configure `StudioCompFx` look-ahead time (`0.0..=2.0 ms`) on a Track FX slot (`0..=2`).
    pub fn set_slot_comp_lookahead_ms(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot: u8,
        lookahead_ms: f32,
    ) -> bool {
        let Some(idx) = self.slot_pool_idx(rack, track, slot) else {
            return false;
        };
        let Some(mut entry) = self.store.pool[idx.index()].borrow_mut_lockfree() else {
            return false;
        };
        entry
            .active_processor_mut()
            .is_some_and(|fx| fx.set_comp_lookahead_ms(lookahead_ms))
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
        let Some(mut entry) = self.store.pool[idx.index()].borrow_mut_lockfree() else {
            return false;
        };
        let clean = FxParams::normalized(params.0);
        entry.params = clean;
        entry.mod_params_dirty = false;
        if let Some(fx) = entry.active_processor_mut() {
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
        let Some(mut entry) = self.store.pool[idx.index()].borrow_mut_lockfree() else {
            return;
        };
        let mut effective = entry.params.0;
        for (dst, &delta) in effective.iter_mut().zip(deltas.iter()) {
            *dst = (*dst + delta).clamp(0.0, 1.0);
        }
        entry.mod_params_dirty = true;
        if let Some(fx) = entry.active_processor_mut() {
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
        let Some(mut entry) = self.store.pool[idx.index()].borrow_mut_lockfree() else {
            return false;
        };
        entry.bypassed = bypassed;
        true
    }

    /// Remove a specific Track FX slot (`0..=2`) and return its pool & 4s delay slots cleanly.
    pub fn remove_slot(&mut self, rack: RackId, track: TrackId, slot: u8) -> bool {
        let s = usize::from(slot);
        if s >= TRACK_FX_SLOTS {
            return false;
        }
        let r = rack.index();
        let t = track.index();
        let Some(idx) = self.store.load_binding(r, t, s) else {
            return false;
        };
        let Some(mut entry) = self.store.pool[idx.index()].borrow_mut_lockfree() else {
            return false;
        };
        self.store.store_binding(r, t, s, None);
        let old_db = entry.delay_buf_idx.take();
        if let Some(db) = old_db {
            self.store.delay_pool.release(db);
        }
        entry.occupied = false;
        entry.bypassed = false;
        entry.mod_params_dirty = false;
        entry.storage.reset();
        self.active_count = self.active_count.saturating_sub(1);
        true
    }

    /// Clicklessly swap two Track FX slots (`slot_a`, `slot_b` in `0..=2`) on `(rack, track)`
    /// using a `441`-sample (`10 ms` @ `44.1 kHz`) `EqualPowerCrossfade` (`WF-07`/`WF-08`).
    ///
    /// Moves the warm live `Box<FxSlotProcessor>` instances into the pre-allocated crossfade
    /// lane via **O(1) pointer swap (`core::mem::swap`)** (zero `393 KiB` memcpy, zero RT allocs!).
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
        let old_bindings: [Option<PoolIdx>; TRACK_FX_SLOTS] =
            core::array::from_fn(|s| self.store.load_binding(r, t, s));

        let mut lane_idx = None;
        for (i, lane_cell) in self.store.xfade_lanes.iter().enumerate() {
            let lane = lane_cell.try_borrow_mut().ok_or(FxPoolError::ReorderBusy)?;
            if lane.target == Some((rack, track)) && lane.crossfade.is_active() {
                return Err(FxPoolError::ReorderBusy);
            }
            if lane_idx.is_none() && !lane.is_active() {
                lane_idx = Some(i);
            }
        }
        let Some(lane_idx) = lane_idx else {
            return Err(FxPoolError::ReorderBusy);
        };

        let bpm = self.last_bpm;
        let beat_phase = self.last_beat_phase;
        {
            let Some(mut lane) = self.store.xfade_lanes[lane_idx].borrow_mut_lockfree() else {
                return Err(FxPoolError::LockBusy);
            };
            if lane.is_active() {
                return Err(FxPoolError::ReorderBusy);
            }
            lane.target = Some((rack, track));
            lane.old_active = [false; TRACK_FX_SLOTS];
            for s in 0..TRACK_FX_SLOTS {
                if let Some(pool_idx) = old_bindings[s] {
                    let Some(mut entry) = self.store.pool[pool_idx.index()].borrow_mut_lockfree()
                    else {
                        return Err(FxPoolError::LockBusy);
                    };
                    if entry.occupied && !entry.bypassed {
                        let kind = entry.storage.kind();
                        let params = entry.params;
                        let tempo_sync = entry.tempo_sync;
                        let tempo_div = entry.tempo_division;
                        let delay_mode = entry.delay_mode;
                        let has_ext_delay = entry.delay_buf_idx.is_some();

                        // O(1) pointer swap: warm live processor moves into crossfade old_chain
                        // (zero 131 KiB memcpy!) so the fade-out starts sample-accurately with
                        // zero click; pre-allocated spare box becomes the newly ordered live slot!
                        core::mem::swap(&mut entry.storage, &mut lane.old_chain[s]);
                        lane.old_active[s] = true;

                        init_fx_kind_in_box(&mut entry.storage, kind);
                        entry.storage.set_external_buffer_attached(has_ext_delay);
                        entry.storage.set_delay_mode(delay_mode);
                        entry.storage.set_params(params);
                        entry
                            .storage
                            .sync_tempo(bpm, beat_phase, tempo_sync, tempo_div);
                    }
                }
            }
            lane.crossfade = EqualPowerCrossfade::new();
            lane.crossfade.start();
        }

        self.store.store_binding(r, t, a, old_bindings[b]);
        self.store.store_binding(r, t, b, old_bindings[a]);
        if let Some(idx_a) = old_bindings[b] {
            if let Some(mut entry) = self.store.pool[idx_a.index()].borrow_mut_lockfree() {
                entry.slot = slot_a;
            }
        }
        if let Some(idx_b) = old_bindings[a] {
            if let Some(mut entry) = self.store.pool[idx_b.index()].borrow_mut_lockfree() {
                entry.slot = slot_b;
            }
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
        let (eq_spec, _) = self.store.process_track_lockfree(
            rack,
            track,
            left,
            right,
            sidechain,
            self.last_bpm,
            self.last_beat_phase,
            None,
            None,
        );
        if let Some(spec) = eq_spec {
            self.last_eq_spectrum = spec;
        }
    }

    /// Returns `true` iff every active Track FX on `rack` has transitioned to `TailState::Sleeping`
    /// and no reorder crossfade is active for `rack`.
    pub fn all_rack_tails_sleeping(&self, rack: RackId) -> bool {
        for cell in self.store.xfade_lanes.iter() {
            let Some(lane) = cell.borrow_mut_lockfree() else {
                return false;
            };
            if matches!(lane.target, Some((r, _)) if r == rack && lane.crossfade.is_active()) {
                return false;
            }
        }
        let r = rack.index();
        for t in 0..TRACK_COUNT {
            for s in 0..TRACK_FX_SLOTS {
                if let Some(pool_idx) = self.store.load_binding(r, t, s) {
                    let Some(entry) = self.store.pool[pool_idx.index()].borrow_mut_lockfree()
                    else {
                        return false;
                    };
                    if !entry.tail_state().is_sleeping() {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Returns `true` iff every active Track FX on `(rack, track)` has transitioned to
    /// `TailState::Sleeping` and no reorder crossfade is active for `(rack, track)`.
    pub fn all_track_tails_sleeping(&self, rack: RackId, track: TrackId) -> bool {
        for cell in self.store.xfade_lanes.iter() {
            let Some(lane) = cell.borrow_mut_lockfree() else {
                return false;
            };
            if matches!(
                lane.target,
                Some((r, t)) if r == rack && t == track && lane.crossfade.is_active()
            ) {
                return false;
            }
        }
        let r = rack.index();
        let t = track.index();
        for s in 0..TRACK_FX_SLOTS {
            if let Some(pool_idx) = self.store.load_binding(r, t, s) {
                let Some(entry) = self.store.pool[pool_idx.index()].borrow_mut_lockfree() else {
                    return false;
                };
                if !entry.tail_state().is_sleeping() {
                    return false;
                }
            }
        }
        true
    }

    /// Reset all active Track FX tails immediately (used by Panic / GlobalPanic).
    pub fn reset_all_tails(&mut self) {
        for cell in self.store.pool.iter() {
            if let Some(mut entry) = cell.borrow_mut_lockfree() {
                if entry.occupied {
                    entry.storage.reset();
                }
            }
        }
        for cell in self.store.xfade_lanes.iter() {
            if let Some(mut lane) = cell.borrow_mut_lockfree() {
                lane.target = None;
                lane.crossfade.reset();
                lane.old_active = [false; TRACK_FX_SLOTS];
            }
        }
        self.store.delay_pool.reset_all();
        self.last_eq_spectrum.fill(0.0);
    }

    /// Gracefully put one decaying (`TailRemaining`) FX tail to sleep (`DspBudgetGovernor` `Guard`).
    pub fn shed_one_decaying_tail(&mut self) -> bool {
        for cell in self.store.pool.iter() {
            let Some(mut entry) = cell.borrow_mut_lockfree() else {
                continue;
            };
            if entry.occupied
                && !entry.bypassed
                && matches!(entry.storage.tail_state(), TailState::TailRemaining(_))
            {
                entry.storage.reset();
                return true;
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
///
/// Backed by a pre-allocated `Box<FxSlotProcessor>` (allocated once off-RT via
/// [`alloc_bus_fx_slots`]) so assignments and swaps never stage `131 KiB` on the RT stack.
#[derive(Clone, Debug)]
pub struct BusFxSlot {
    occupied: bool,
    bypassed: bool,
    params: FxParams,
    tempo_sync: bool,
    tempo_division: TempoDivision,
    delay_buf_idx: Option<u8>,
    storage: Option<Box<FxSlotProcessor>>,
}

impl BusFxSlot {
    pub const fn empty() -> Self {
        Self {
            occupied: false,
            bypassed: false,
            params: FxParams([0.5, 0.25, 0.0, 0.0, 0.5, 1.0]),
            tempo_sync: false,
            tempo_division: TempoDivision::EighthDotted,
            delay_buf_idx: None,
            storage: None,
        }
    }

    /// Construct with a pre-allocated heap `Box<FxSlotProcessor>` (off-RT) so subsequent RT
    /// `assign`/`assign_studio` calls perform `0` heap allocations.
    #[inline(never)]
    pub fn new_preallocated() -> Self {
        Self {
            occupied: false,
            bypassed: false,
            params: FxParams([0.5, 0.25, 0.0, 0.0, 0.5, 1.0]),
            tempo_sync: false,
            tempo_division: TempoDivision::EighthDotted,
            delay_buf_idx: None,
            storage: Some(alloc_preallocated_fx_box()),
        }
    }

    #[inline]
    fn active_ref(&self) -> Option<&FxSlotProcessor> {
        if self.occupied {
            self.storage.as_deref()
        } else {
            None
        }
    }

    #[inline]
    fn active_mut(&mut self) -> Option<&mut FxSlotProcessor> {
        if self.occupied {
            self.storage.as_deref_mut()
        } else {
            None
        }
    }

    #[inline]
    pub fn is_occupied(&self) -> bool {
        self.occupied && self.storage.is_some()
    }

    #[inline]
    pub fn kind(&self) -> Option<StockFxKind> {
        self.active_ref().and_then(FxSlotProcessor::stock_kind)
    }

    #[inline]
    pub fn studio_kind(&self) -> Option<StudioFxKind> {
        self.active_ref().and_then(FxSlotProcessor::studio_kind)
    }

    #[inline]
    pub fn processor_kind(&self) -> Option<FxSlotKind> {
        self.active_ref().map(FxSlotProcessor::kind)
    }

    #[inline]
    pub fn eq_spectrum(&self) -> Option<&[f32; 32]> {
        self.active_ref().and_then(FxSlotProcessor::eq_spectrum)
    }

    #[inline]
    pub fn visual_snapshot(&self) -> Option<FxVisualSnapshot> {
        self.active_ref().map(FxSlotProcessor::visual_snapshot)
    }

    #[inline]
    pub const fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    #[inline]
    pub const fn delay_buf_idx(&self) -> Option<u8> {
        self.delay_buf_idx
    }

    #[inline]
    pub fn set_delay_buf_idx(&mut self, idx: Option<u8>) {
        self.delay_buf_idx = idx;
        if let Some(fx) = self.active_mut() {
            fx.set_external_buffer_attached(idx.is_some());
        }
    }

    #[inline]
    pub fn set_eq_spectrum_enabled(&mut self, enabled: bool) {
        if let Some(fx) = self.active_mut() {
            fx.set_eq_spectrum_enabled(enabled);
        }
    }

    #[inline]
    pub fn set_comp_lookahead_ms(&mut self, lookahead_ms: f32) -> bool {
        self.active_mut()
            .is_some_and(|fx| fx.set_comp_lookahead_ms(lookahead_ms))
    }

    #[inline]
    pub fn comp_lookahead_samples(&self) -> Option<usize> {
        self.active_ref()
            .and_then(FxSlotProcessor::comp_lookahead_samples)
    }

    #[inline]
    pub fn tail_state(&self) -> TailState {
        if self.bypassed {
            return TailState::Sleeping;
        }
        match self.active_ref() {
            Some(fx) => fx.tail_state(),
            None => TailState::Sleeping,
        }
    }

    pub fn assign(&mut self, kind: StockFxKind) {
        let storage = self.storage.get_or_insert_with(alloc_preallocated_fx_box);
        init_stock_fx_in_box(storage, kind);
        self.occupied = true;
        self.bypassed = false;
        self.tempo_sync = false;
        self.tempo_division = TempoDivision::EighthDotted;
        self.params = FxParams::default();
        storage.set_external_buffer_attached(self.delay_buf_idx.is_some());
        storage.set_params(self.params);
    }

    pub fn assign_studio(&mut self, kind: StudioFxKind) {
        let storage = self.storage.get_or_insert_with(alloc_preallocated_fx_box);
        init_studio_fx_in_box(storage, kind);
        self.occupied = true;
        self.bypassed = false;
        self.tempo_sync = false;
        self.tempo_division = TempoDivision::EighthDotted;
        self.params = FxParams([0.5, 0.5, 0.5, 0.5, 0.5, 1.0]);
        storage.set_external_buffer_attached(self.delay_buf_idx.is_some());
        storage.set_params(self.params);
    }

    pub fn set_tempo_sync(&mut self, enabled: bool, division: TempoDivision, bpm: f32, phase: f32) {
        self.tempo_sync = enabled;
        self.tempo_division = division;
        if let Some(fx) = self.active_mut() {
            fx.sync_tempo(bpm, phase, enabled, division);
        }
    }

    pub fn set_delay_mode(&mut self, mode: DelayMode) {
        if let Some(fx) = self.active_mut() {
            fx.set_delay_mode(mode);
        }
    }

    pub fn sync_tempo(&mut self, bpm: f32, beat_phase: f32) {
        let ts = self.tempo_sync;
        let td = self.tempo_division;
        if let Some(fx) = self.active_mut() {
            fx.sync_tempo(bpm, beat_phase, ts, td);
        }
    }

    pub fn set_params(&mut self, params: FxParams) -> bool {
        let clean = FxParams::normalized(params.0);
        self.params = clean;
        if let Some(fx) = self.active_mut() {
            fx.set_params(clean);
            true
        } else {
            false
        }
    }

    pub fn set_bypass(&mut self, bypassed: bool) -> bool {
        if self.is_occupied() {
            self.bypassed = bypassed;
            true
        } else {
            false
        }
    }

    pub fn remove(&mut self) -> bool {
        let was_some = self.occupied;
        self.occupied = false;
        self.bypassed = false;
        self.delay_buf_idx = None;
        if let Some(fx) = self.storage.as_deref_mut() {
            fx.reset();
        }
        was_some
    }

    pub fn reset(&mut self) {
        if let Some(fx) = self.active_mut() {
            fx.reset();
        }
    }

    pub fn process_block(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
    ) {
        self.process_block_with_delay_pool(left, right, None, None);
    }

    pub fn process_block_sidechain(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sc_left: &[f32; BLOCK_FRAMES],
        sc_right: &[f32; BLOCK_FRAMES],
    ) {
        self.process_block_with_delay_pool(left, right, Some((sc_left, sc_right)), None);
    }

    /// Process with optional sidechain and optional shared `4,000 ms` [`DelayBufferPool`].
    pub fn process_block_with_delay_pool(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sidechain: Option<(&[f32; BLOCK_FRAMES], &[f32; BLOCK_FRAMES])>,
        delay_pool: Option<&DelayBufferPool>,
    ) {
        if self.bypassed || !self.occupied {
            return;
        }
        let db_idx = self.delay_buf_idx;
        if let Some(fx) = self.storage.as_deref_mut() {
            let sc_active =
                sidechain.is_some_and(|(sl, sr)| stereo_peak(sl, sr) >= SILENCE_THRESHOLD_LINEAR);
            if fx.tail_state().is_sleeping()
                && !sc_active
                && stereo_peak(left, right) < SILENCE_THRESHOLD_LINEAR
            {
                return;
            }
            if let (Some(pool), Some(idx)) = (delay_pool, db_idx) {
                let _ = pool.with_buffer_lockfree(idx, |delay_buf| {
                    fx.process_block_full(left, right, sidechain, Some(delay_buf));
                });
            } else {
                fx.process_block_full(left, right, sidechain, None);
            }
        }
    }
}

impl Default for BusFxSlot {
    fn default() -> Self {
        Self::empty()
    }
}

/// Allocate a heap-backed slice of `count` pre-allocated empty [`BusFxSlot`]s once off-RT
/// without ever constructing multi-megabyte arrays on the stack or allocating on RT.
pub fn alloc_bus_fx_slots(count: usize) -> Box<[BusFxSlot]> {
    let mut v = Vec::with_capacity(count);
    for _ in 0..count {
        v.push(BusFxSlot::new_preallocated());
    }
    v.into_boxed_slice()
}
