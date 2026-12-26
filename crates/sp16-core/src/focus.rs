use core::sync::atomic::{AtomicU32, Ordering};

use crate::ids::{FxSlotId, PatternId, RackId, TrackId};
use crate::surface::FxSlotTarget;

pub const RACK_MASK: u32 = 0x0000_000F;
pub const TRACK_MASK: u32 = 0x0000_00F0;
pub const PAD_MODE_MASK: u32 = 0x0000_0700;
pub const RACK_LAYER_MASK: u32 = 0x0000_1800;
pub const PADS_CAPTURED_BIT: u32 = 0x0000_2000;
pub const PADS_SILENT_BIT: u32 = 0x0000_4000;
pub const EPOCH_MASK: u32 = 0xFFFF_8000;

pub const RACK_SHIFT: u32 = 0;
pub const TRACK_SHIFT: u32 = 4;
pub const PAD_MODE_SHIFT: u32 = 8;
pub const RACK_LAYER_SHIFT: u32 = 11;
pub const EPOCH_SHIFT: u32 = 15;
pub const EPOCH_MAX: u32 = 0x0001_FFFF;

const _: () = {
    let union = RACK_MASK
        | TRACK_MASK
        | PAD_MODE_MASK
        | RACK_LAYER_MASK
        | PADS_CAPTURED_BIT
        | PADS_SILENT_BIT
        | EPOCH_MASK;
    assert!(
        union == u32::MAX,
        "RtFocusWord masks must cover all 32 bits"
    );

    let bit_sum = RACK_MASK.count_ones()
        + TRACK_MASK.count_ones()
        + PAD_MODE_MASK.count_ones()
        + RACK_LAYER_MASK.count_ones()
        + PADS_CAPTURED_BIT.count_ones()
        + PADS_SILENT_BIT.count_ones()
        + EPOCH_MASK.count_ones();
    assert!(bit_sum == 32, "RtFocusWord masks must be pairwise disjoint");

    assert!((RACK_MASK & TRACK_MASK) == 0);
    assert!(((RACK_MASK | TRACK_MASK) & PAD_MODE_MASK) == 0);
    assert!(((RACK_MASK | TRACK_MASK | PAD_MODE_MASK) & RACK_LAYER_MASK) == 0);
    assert!(((RACK_MASK | TRACK_MASK | PAD_MODE_MASK | RACK_LAYER_MASK) & PADS_CAPTURED_BIT) == 0);
    assert!((0x0000_3FFF & PADS_SILENT_BIT) == 0);
    assert!((0x0000_7FFF & EPOCH_MASK) == 0);
    assert!((EPOCH_MAX << EPOCH_SHIFT) == EPOCH_MASK);
};

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum PadMode {
    #[default]
    TrackTrigger = 0,
    Mute = 1,
    Chromatic = 2,
    Slice = 3,
    StepSelect = 4,
    Scene = 5,
    Pattern = 6,
    RackSelect = 7,
}

impl PadMode {
    #[inline]
    pub const fn from_bits(raw: u8) -> Self {
        match raw & 0x07 {
            0 => Self::TrackTrigger,
            1 => Self::Mute,
            2 => Self::Chromatic,
            3 => Self::Slice,
            4 => Self::StepSelect,
            5 => Self::Scene,
            6 => Self::Pattern,
            _ => Self::RackSelect,
        }
    }

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum RackLayer {
    #[default]
    Sample = 0,
    Synth = 1,
    Fx = 2,
    Mod = 3,
}

impl RackLayer {
    #[inline]
    pub const fn from_bits(raw: u8) -> Self {
        match raw & 0x03 {
            0 => Self::Sample,
            1 => Self::Synth,
            2 => Self::Fx,
            _ => Self::Mod,
        }
    }

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct FocusContext {
    pub focused_rack: RackId,
    pub selected_track: TrackId,
    pub selected_pattern: PatternId,
    pub selected_fx_slot: FxSlotTarget,
    pub pad_mode: PadMode,
    pub rack_layer: RackLayer,
    pub pads_captured: bool,
    pub pads_silent: bool,
    pub epoch: u32,
}

impl FocusContext {
    #[inline]
    pub const fn new_default() -> Self {
        Self {
            focused_rack: RackId::ZERO,
            selected_track: TrackId::ZERO,
            selected_pattern: PatternId::ZERO,
            selected_fx_slot: FxSlotTarget::Track {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                slot: FxSlotId::ZERO,
            },
            pad_mode: PadMode::TrackTrigger,
            rack_layer: RackLayer::Sample,
            pads_captured: false,
            pads_silent: false,
            epoch: 0,
        }
    }

    #[inline]
    pub const fn to_rt_snapshot(&self) -> RtFocusSnapshot {
        RtFocusSnapshot {
            focused_rack: self.focused_rack,
            selected_track: self.selected_track,
            pad_mode: self.pad_mode,
            rack_layer: self.rack_layer,
            pads_captured: self.pads_captured,
            pads_silent: self.pads_silent,
            epoch: self.epoch & EPOCH_MAX,
        }
    }

    #[inline]
    pub const fn pack_rt(&self) -> u32 {
        self.to_rt_snapshot().pack()
    }
}

impl Default for FocusContext {
    fn default() -> Self {
        Self::new_default()
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct RtFocusSnapshot {
    pub focused_rack: RackId,
    pub selected_track: TrackId,
    pub pad_mode: PadMode,
    pub rack_layer: RackLayer,
    pub pads_captured: bool,
    pub pads_silent: bool,
    pub epoch: u32,
}

impl RtFocusSnapshot {
    #[inline]
    pub const fn pack(self) -> u32 {
        let rack = ((self.focused_rack.get() as u32) << RACK_SHIFT) & RACK_MASK;
        let track = ((self.selected_track.get() as u32) << TRACK_SHIFT) & TRACK_MASK;
        let mode = ((self.pad_mode.as_u8() as u32) << PAD_MODE_SHIFT) & PAD_MODE_MASK;
        let layer = ((self.rack_layer.as_u8() as u32) << RACK_LAYER_SHIFT) & RACK_LAYER_MASK;
        let captured = if self.pads_captured {
            PADS_CAPTURED_BIT
        } else {
            0
        };
        let silent = if self.pads_silent { PADS_SILENT_BIT } else { 0 };
        let epoch = ((self.epoch & EPOCH_MAX) << EPOCH_SHIFT) & EPOCH_MASK;
        rack | track | mode | layer | captured | silent | epoch
    }

    #[inline]
    pub const fn unpack(word: u32) -> Self {
        let rack_raw = ((word & RACK_MASK) >> RACK_SHIFT) as u8;
        let track_raw = ((word & TRACK_MASK) >> TRACK_SHIFT) as u8;
        let mode_raw = ((word & PAD_MODE_MASK) >> PAD_MODE_SHIFT) as u8;
        let layer_raw = ((word & RACK_LAYER_MASK) >> RACK_LAYER_SHIFT) as u8;
        let pads_captured = (word & PADS_CAPTURED_BIT) != 0;
        let pads_silent = (word & PADS_SILENT_BIT) != 0;
        let epoch = (word & EPOCH_MASK) >> EPOCH_SHIFT;

        Self {
            focused_rack: RackId::clamped(rack_raw),
            selected_track: TrackId::clamped(track_raw),
            pad_mode: PadMode::from_bits(mode_raw),
            rack_layer: RackLayer::from_bits(layer_raw),
            pads_captured,
            pads_silent,
            epoch,
        }
    }
}

#[repr(align(64))]
#[derive(Debug)]
pub struct RtFocusWord(AtomicU32);

impl RtFocusWord {
    #[inline]
    pub const fn new(initial: RtFocusSnapshot) -> Self {
        Self(AtomicU32::new(initial.pack()))
    }

    #[inline]
    pub fn store(&self, ctx: &FocusContext) {
        self.0.store(ctx.pack_rt(), Ordering::Release);
    }

    #[inline]
    pub fn store_snapshot(&self, snap: RtFocusSnapshot) {
        self.0.store(snap.pack(), Ordering::Release);
    }

    #[inline]
    pub fn load(&self) -> RtFocusSnapshot {
        RtFocusSnapshot::unpack(self.0.load(Ordering::Acquire))
    }

    #[inline]
    pub fn raw(&self) -> u32 {
        self.0.load(Ordering::Acquire)
    }

    pub fn publish_next_epoch(&self, ctx: &FocusContext) -> RtFocusSnapshot {
        let mut cur = self.0.load(Ordering::Acquire);
        loop {
            let next_epoch = (((cur & EPOCH_MASK) >> EPOCH_SHIFT).wrapping_add(1)) & EPOCH_MAX;
            let mut snap = ctx.to_rt_snapshot();
            snap.epoch = next_epoch;
            let packed = snap.pack();
            match self
                .0
                .compare_exchange_weak(cur, packed, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return snap,
                Err(observed) => cur = observed,
            }
        }
    }
}

impl Default for RtFocusWord {
    fn default() -> Self {
        Self::new(RtFocusSnapshot::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rt_focus_word_pack_unpack_round_trip() {
        let ctx = FocusContext {
            focused_rack: RackId::from_const(13),
            selected_track: TrackId::from_const(9),
            selected_pattern: PatternId::from_const(4),
            selected_fx_slot: FxSlotTarget::Master {
                slot: FxSlotId::from_const(2),
            },
            pad_mode: PadMode::Slice,
            rack_layer: RackLayer::Mod,
            pads_captured: true,
            pads_silent: true,
            epoch: EPOCH_MAX,
        };

        let word = RtFocusWord::default();
        word.store(&ctx);
        let loaded = word.load();

        assert_eq!(loaded.focused_rack.get(), 13);
        assert_eq!(loaded.selected_track.get(), 9);
        assert_eq!(loaded.pad_mode, PadMode::Slice);
        assert_eq!(loaded.rack_layer, RackLayer::Mod);
        assert!(loaded.pads_captured);
        assert!(loaded.pads_silent);
        assert_eq!(loaded.epoch, EPOCH_MAX);

        let wrapped = word.publish_next_epoch(&ctx);
        assert_eq!(wrapped.epoch, 0);
        let incremented = word.publish_next_epoch(&ctx);
        assert_eq!(incremented.epoch, 1);
    }

    #[test]
    fn all_pad_modes_and_layers_round_trip() {
        for mode_bits in 0u8..8u8 {
            let mode = PadMode::from_bits(mode_bits);
            assert_eq!(mode.as_u8(), mode_bits);
        }
        for layer_bits in 0u8..4u8 {
            let layer = RackLayer::from_bits(layer_bits);
            assert_eq!(layer.as_u8(), layer_bits);
        }
    }
}
