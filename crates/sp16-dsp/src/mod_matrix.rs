//! Zero-allocation `#![no_std]` 2D Modulation Matrix (`16 Racks x 16 Tracks x 16 Slots`).
//!
//! Each [`TrackModMatrix`] maintains a `u16` `active_mask` bitmask so the Core 3 RT audio
//! loop iterates strictly over active slots via `mask.trailing_zeros()` — spending zero CPU
//! cycles on unassigned or zero-depth modulation routes.

use sp16_core::{RackId, TrackId, RACK_COUNT, TRACK_COUNT};

use crate::math::{abs_f32, clamp_f32, scrub_f32};

/// Fixed number of modulation routing slots per Track (`16`).
pub const MOD_SLOTS_PER_TRACK: usize = 16;

/// Number of addressable FX parameters across `FX1..FX3` (`3 slots x 6 knobs = 18`).
pub const MOD_FX_PARAM_COUNT: usize = 18;

/// Canonical modulation source selector for [`ModSlot`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ModSource {
    #[default]
    Lfo1 = 0,
    Lfo2 = 1,
    Ahdsr = 2,
    Velocity = 3,
    TouchStrip = 4,
    Macro1 = 5,
    Macro2 = 6,
    PitchBend = 7,
    Motion = 8,
    Ribbon = 9,
}

impl ModSource {
    /// Total number of canonical modulation sources (`10`).
    pub const COUNT: usize = 10;

    /// All canonical modulation sources in enum order.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Lfo1,
        Self::Lfo2,
        Self::Ahdsr,
        Self::Velocity,
        Self::TouchStrip,
        Self::Macro1,
        Self::Macro2,
        Self::PitchBend,
        Self::Motion,
        Self::Ribbon,
    ];

    /// Convert a raw discriminant (`0..10`) into a [`ModSource`].
    #[inline]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Lfo1),
            1 => Some(Self::Lfo2),
            2 => Some(Self::Ahdsr),
            3 => Some(Self::Velocity),
            4 => Some(Self::TouchStrip),
            5 => Some(Self::Macro1),
            6 => Some(Self::Macro2),
            7 => Some(Self::PitchBend),
            8 => Some(Self::Motion),
            9 => Some(Self::Ribbon),
            _ => None,
        }
    }

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Kind of modulation contribution for [`ModSlot`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ModSlotKind {
    /// Additive contribution (default).
    #[default]
    Offset = 0,
    /// Override/replace contribution (lerp/replace by amount).
    Override = 1,
}

/// Canonical modulation destination target for [`ModSlot`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ModDest {
    #[default]
    Pitch,
    Cutoff,
    Resonance,
    Level,
    Pan,
    SendA,
    SendB,
    FxParam(u8),
}

/// Compact per-slot modulation route (`<= 16 bytes`).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct ModSlot {
    pub source: ModSource,
    pub dest: ModDest,
    pub depth: f32,
    pub enabled: bool,
    pub kind: ModSlotKind,
}

impl ModSlot {
    /// Empty disabled slot (`Lfo1 -> Pitch`, depth `0.0`).
    pub const EMPTY: Self = Self {
        source: ModSource::Lfo1,
        dest: ModDest::Pitch,
        depth: 0.0,
        enabled: false,
        kind: ModSlotKind::Offset,
    };

    /// Construct a slot with bipolar depth strictly clamped to `[-1.0, 1.0]` and NaN-scrubbed.
    #[inline]
    pub fn new(source: ModSource, dest: ModDest, depth: f32, enabled: bool) -> Self {
        Self {
            source,
            dest,
            depth: clamp_f32(depth, -1.0, 1.0),
            enabled,
            kind: ModSlotKind::Offset,
        }
    }

    /// Construct a slot with an explicit [`ModSlotKind`].
    #[inline]
    pub fn new_with_kind(
        source: ModSource,
        dest: ModDest,
        depth: f32,
        enabled: bool,
        kind: ModSlotKind,
    ) -> Self {
        Self {
            source,
            dest,
            depth: clamp_f32(depth, -1.0, 1.0),
            enabled,
            kind,
        }
    }

    /// Returns `true` when this slot contributes non-zero modulation.
    #[inline]
    pub fn is_active(&self) -> bool {
        self.enabled && abs_f32(self.depth) > 0.0
    }
}

impl Default for ModSlot {
    fn default() -> Self {
        Self::EMPTY
    }
}

const _: () = {
    assert!(core::mem::size_of::<ModSlot>() <= 16);
};

/// Real-time modulation source sample values passed into [`TrackModMatrix::evaluate`].
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct ModSourcesInput {
    pub lfo1: f32,
    pub lfo2: f32,
    pub ahdsr: f32,
    pub velocity: f32,
    pub touch_strip: f32,
    pub macro1: f32,
    pub macro2: f32,
    pub macro3: f32,
    pub pitch_bend: f32,
    pub motion: f32,
    pub ribbon: f32,
}

impl ModSourcesInput {
    pub const ZERO: Self = Self {
        lfo1: 0.0,
        lfo2: 0.0,
        ahdsr: 0.0,
        velocity: 0.0,
        touch_strip: 0.0,
        macro1: 0.0,
        macro2: 0.0,
        macro3: 0.0,
        pitch_bend: 0.0,
        motion: 0.0,
        ribbon: 0.0,
    };

    /// Construct from a 10-element array ordered by [`ModSource::ALL`].
    #[inline]
    pub const fn from_array(values: [f32; ModSource::COUNT]) -> Self {
        Self {
            lfo1: values[0],
            lfo2: values[1],
            ahdsr: values[2],
            velocity: values[3],
            touch_strip: values[4],
            macro1: values[5],
            macro2: values[6],
            macro3: 0.0,
            pitch_bend: values[7],
            motion: values[8],
            ribbon: values[9],
        }
    }

    /// Fetch a NaN-scrubbed modulation source value clamped to `[-1.0, 1.0]`.
    #[inline]
    pub fn get(&self, source: ModSource) -> f32 {
        let raw = match source {
            ModSource::Lfo1 => self.lfo1,
            ModSource::Lfo2 => self.lfo2,
            ModSource::Ahdsr => self.ahdsr,
            ModSource::Velocity => self.velocity,
            ModSource::TouchStrip => self.touch_strip,
            ModSource::Macro1 => self.macro1,
            ModSource::Macro2 => self.macro2,
            ModSource::PitchBend => self.pitch_bend,
            ModSource::Motion => self.motion,
            ModSource::Ribbon => self.ribbon,
        };
        clamp_f32(raw, -1.0, 1.0)
    }
}

/// Evaluated bipolar modulation deltas (`[-1.0, 1.0]`) produced by [`TrackModMatrix::evaluate`].
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct ModEvalOutput {
    pub pitch: f32,
    pub cutoff: f32,
    pub resonance: f32,
    pub level: f32,
    pub pan: f32,
    pub send_a: f32,
    pub send_b: f32,
    pub fx_params: [f32; MOD_FX_PARAM_COUNT],
}

impl ModEvalOutput {
    pub const ZERO: Self = Self {
        pitch: 0.0,
        cutoff: 0.0,
        resonance: 0.0,
        level: 0.0,
        pan: 0.0,
        send_a: 0.0,
        send_b: 0.0,
        fx_params: [0.0; MOD_FX_PARAM_COUNT],
    };

    /// Read the evaluated bipolar delta for any [`ModDest`].
    #[inline]
    pub fn get(&self, dest: ModDest) -> f32 {
        match dest {
            ModDest::Pitch => self.pitch,
            ModDest::Cutoff => self.cutoff,
            ModDest::Resonance => self.resonance,
            ModDest::Level => self.level,
            ModDest::Pan => self.pan,
            ModDest::SendA => self.send_a,
            ModDest::SendB => self.send_b,
            ModDest::FxParam(idx) => {
                let i = idx as usize;
                if i < MOD_FX_PARAM_COUNT {
                    self.fx_params[i]
                } else {
                    0.0
                }
            }
        }
    }

    #[inline]
    fn accumulate(&mut self, dest: ModDest, delta: f32) {
        let d = scrub_f32(delta);
        match dest {
            ModDest::Pitch => self.pitch += d,
            ModDest::Cutoff => self.cutoff += d,
            ModDest::Resonance => self.resonance += d,
            ModDest::Level => self.level += d,
            ModDest::Pan => self.pan += d,
            ModDest::SendA => self.send_a += d,
            ModDest::SendB => self.send_b += d,
            ModDest::FxParam(idx) => {
                let i = idx as usize;
                if i < MOD_FX_PARAM_COUNT {
                    self.fx_params[i] += d;
                }
            }
        }
    }

    #[inline]
    fn set(&mut self, dest: ModDest, value: f32) {
        let v = scrub_f32(value);
        match dest {
            ModDest::Pitch => self.pitch = v,
            ModDest::Cutoff => self.cutoff = v,
            ModDest::Resonance => self.resonance = v,
            ModDest::Level => self.level = v,
            ModDest::Pan => self.pan = v,
            ModDest::SendA => self.send_a = v,
            ModDest::SendB => self.send_b = v,
            ModDest::FxParam(idx) => {
                let i = idx as usize;
                if i < MOD_FX_PARAM_COUNT {
                    self.fx_params[i] = v;
                }
            }
        }
    }

    #[inline]
    fn finalize(&mut self) {
        self.pitch = clamp_f32(self.pitch, -1.0, 1.0);
        self.cutoff = clamp_f32(self.cutoff, -1.0, 1.0);
        self.resonance = clamp_f32(self.resonance, -1.0, 1.0);
        self.level = clamp_f32(self.level, -1.0, 1.0);
        self.pan = clamp_f32(self.pan, -1.0, 1.0);
        self.send_a = clamp_f32(self.send_a, -1.0, 1.0);
        self.send_b = clamp_f32(self.send_b, -1.0, 1.0);
        for val in &mut self.fx_params {
            *val = clamp_f32(*val, -1.0, 1.0);
        }
    }
}

impl Default for ModEvalOutput {
    fn default() -> Self {
        Self::ZERO
    }
}

/// Per-track sparse 16-slot modulation matrix with a `u16` `active_mask`.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct TrackModMatrix {
    slots: [ModSlot; MOD_SLOTS_PER_TRACK],
    active_mask: u16,
}

impl TrackModMatrix {
    /// Construct an empty track modulation matrix with `active_mask == 0`.
    #[inline]
    pub const fn new() -> Self {
        Self {
            slots: [ModSlot::EMPTY; MOD_SLOTS_PER_TRACK],
            active_mask: 0,
        }
    }

    /// Configure slot `slot_idx` (`0..16`), clamping `depth` strictly into `[-1.0, 1.0]`
    /// and updating `active_mask` atomically. Returns `false` if `slot_idx >= 16`.
    #[inline]
    pub fn set_slot(
        &mut self,
        slot_idx: usize,
        source: ModSource,
        dest: ModDest,
        depth: f32,
        enabled: bool,
    ) -> bool {
        if slot_idx >= MOD_SLOTS_PER_TRACK {
            return false;
        }
        let slot = ModSlot::new(source, dest, depth, enabled);
        self.slots[slot_idx] = slot;
        let bit = 1u16 << slot_idx;
        if slot.is_active() {
            self.active_mask |= bit;
        } else {
            self.active_mask &= !bit;
        }
        true
    }

    /// Configure slot with explicit [`ModSlotKind`].
    #[inline]
    pub fn set_slot_with_kind(
        &mut self,
        slot_idx: usize,
        source: ModSource,
        dest: ModDest,
        depth: f32,
        enabled: bool,
        kind: ModSlotKind,
    ) -> bool {
        if slot_idx >= MOD_SLOTS_PER_TRACK {
            return false;
        }
        let slot = ModSlot::new_with_kind(source, dest, depth, enabled, kind);
        self.slots[slot_idx] = slot;
        let bit = 1u16 << slot_idx;
        if slot.is_active() {
            self.active_mask |= bit;
        } else {
            self.active_mask &= !bit;
        }
        true
    }

    /// Update only the bipolar depth (`[-1.0, 1.0]`) of an existing slot.
    #[inline]
    pub fn set_slot_depth(&mut self, slot_idx: usize, depth: f32) -> bool {
        if slot_idx >= MOD_SLOTS_PER_TRACK {
            return false;
        }
        let clamped = clamp_f32(depth, -1.0, 1.0);
        self.slots[slot_idx].depth = clamped;
        let bit = 1u16 << slot_idx;
        if self.slots[slot_idx].is_active() {
            self.active_mask |= bit;
        } else {
            self.active_mask &= !bit;
        }
        true
    }

    /// Enable or disable an existing slot without losing its configured source/dest/depth.
    #[inline]
    pub fn set_slot_enabled(&mut self, slot_idx: usize, enabled: bool) -> bool {
        if slot_idx >= MOD_SLOTS_PER_TRACK {
            return false;
        }
        self.slots[slot_idx].enabled = enabled;
        let bit = 1u16 << slot_idx;
        if self.slots[slot_idx].is_active() {
            self.active_mask |= bit;
        } else {
            self.active_mask &= !bit;
        }
        true
    }

    /// Clear a single slot (`0..16`) and unset its `active_mask` bit.
    #[inline]
    pub fn clear_slot(&mut self, slot_idx: usize) {
        if slot_idx < MOD_SLOTS_PER_TRACK {
            self.slots[slot_idx] = ModSlot::EMPTY;
            self.active_mask &= !(1u16 << slot_idx);
        }
    }

    /// Clear all 16 modulation slots.
    #[inline]
    pub fn clear_all(&mut self) {
        self.slots = [ModSlot::EMPTY; MOD_SLOTS_PER_TRACK];
        self.active_mask = 0;
    }

    /// Read the sparse bitmask of active modulation slots.
    #[inline]
    pub const fn active_mask(&self) -> u16 {
        self.active_mask
    }

    /// Number of active slots (`active_mask.count_ones()`).
    #[inline]
    pub const fn active_count(&self) -> u32 {
        self.active_mask.count_ones()
    }

    /// Inspect a modulation slot by index (`0..16`).
    #[inline]
    pub fn slot(&self, slot_idx: usize) -> Option<&ModSlot> {
        self.slots.get(slot_idx)
    }

    /// Evaluate ONLY active modulation slots by iterating `active_mask.trailing_zeros()`.
    ///
    /// Returns [`ModEvalOutput::ZERO`] immediately in O(1) when `active_mask == 0`.
    /// All inputs and outputs are NaN/Inf/subnormal-scrubbed and clamped to `[-1.0, 1.0]`.
    #[inline]
    pub fn evaluate(&self, inputs: &ModSourcesInput) -> ModEvalOutput {
        let mut mask = self.active_mask;
        if mask == 0 {
            return ModEvalOutput::ZERO;
        }

        let mut out = ModEvalOutput::ZERO;
        while mask != 0 {
            let idx = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let slot = &self.slots[idx];
            let src_val = inputs.get(slot.source);
            let depth = clamp_f32(slot.depth, -1.0, 1.0);
            let delta = scrub_f32(src_val * depth);
            match slot.kind {
                ModSlotKind::Offset => out.accumulate(slot.dest, delta),
                ModSlotKind::Override => out.set(slot.dest, delta),
            }
        }
        out.finalize();
        out
    }

    /// Evaluate with an explicit array of source values ordered by [`ModSource::ALL`].
    #[inline]
    pub fn evaluate_array(&self, values: &[f32; ModSource::COUNT]) -> ModEvalOutput {
        let input = ModSourcesInput::from_array(*values);
        self.evaluate(&input)
    }
}

impl Default for TrackModMatrix {
    fn default() -> Self {
        Self::new()
    }
}

/// Complete `16 Racks x 16 Tracks` 2D Modulation Matrix container (`<= 64.5 KiB` inline).
#[derive(Clone, PartialEq, Debug)]
pub struct ModMatrixGrid {
    tracks: [[TrackModMatrix; TRACK_COUNT]; RACK_COUNT],
}

impl ModMatrixGrid {
    /// Construct an empty `16 x 16` modulation grid with zero active slots.
    #[inline]
    pub const fn new() -> Self {
        Self {
            tracks: [[TrackModMatrix::new(); TRACK_COUNT]; RACK_COUNT],
        }
    }

    /// Immutable reference to a Track's [`TrackModMatrix`].
    #[inline]
    pub const fn track(&self, rack: RackId, track: TrackId) -> &TrackModMatrix {
        &self.tracks[rack.index()][track.index()]
    }

    /// Mutable reference to a Track's [`TrackModMatrix`].
    #[inline]
    pub fn track_mut(&mut self, rack: RackId, track: TrackId) -> &mut TrackModMatrix {
        &mut self.tracks[rack.index()][track.index()]
    }

    /// Configure a single slot on `(rack, track)`.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn set_slot(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot_idx: usize,
        source: ModSource,
        dest: ModDest,
        depth: f32,
        enabled: bool,
    ) -> bool {
        self.track_mut(rack, track)
            .set_slot(slot_idx, source, dest, depth, enabled)
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn set_slot_with_kind(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot_idx: usize,
        source: ModSource,
        dest: ModDest,
        depth: f32,
        enabled: bool,
        kind: ModSlotKind,
    ) -> bool {
        self.track_mut(rack, track)
            .set_slot_with_kind(slot_idx, source, dest, depth, enabled, kind)
    }

    /// Configure a single slot on `(rack, track)` from a [`ModSlot`] descriptor.
    #[inline]
    pub fn set_slot_entry(
        &mut self,
        rack: RackId,
        track: TrackId,
        slot_idx: usize,
        slot: ModSlot,
    ) -> bool {
        self.track_mut(rack, track).set_slot_with_kind(
            slot_idx,
            slot.source,
            slot.dest,
            slot.depth,
            slot.enabled,
            slot.kind,
        )
    }

    /// Clear a single slot on `(rack, track)`.
    #[inline]
    pub fn clear_slot(&mut self, rack: RackId, track: TrackId, slot_idx: usize) {
        self.track_mut(rack, track).clear_slot(slot_idx);
    }

    /// Clear every slot across all 256 Tracks.
    pub fn clear_all(&mut self) {
        for rack in &mut self.tracks {
            for track in rack {
                track.clear_all();
            }
        }
    }

    /// Active slot bitmask for `(rack, track)`.
    #[inline]
    pub const fn active_mask(&self, rack: RackId, track: TrackId) -> u16 {
        self.track(rack, track).active_mask()
    }

    /// Evaluate modulation for `(rack, track)` using sparse `trailing_zeros()` iteration.
    #[inline]
    pub fn evaluate_track(
        &self,
        rack: RackId,
        track: TrackId,
        inputs: &ModSourcesInput,
    ) -> ModEvalOutput {
        self.track(rack, track).evaluate(inputs)
    }

    /// Total number of active modulation slots across the entire `16 x 16` grid.
    pub fn total_active_slots(&self) -> u32 {
        let mut total = 0u32;
        for rack in &self.tracks {
            for track in rack {
                total += track.active_count();
            }
        }
        total
    }
}

impl Default for ModMatrixGrid {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = {
    // ADR budget invariant: complete 16x16x16 2D ModMatrix fits well within 64.5 KiB.
    assert!(core::mem::size_of::<ModMatrixGrid>() <= 66_048);
};
