//! Canonical `16×16×16` SP16:LIVE v3 domain model types (`PRD §3, §4, §7`).
//!
//! Covers:
//! - Full `16` Racks × `16` Tracks × `16` Patterns × `64` Steps state (`RackModel`, `TrackModel`,
//!   `TrackPatternData`, `StepData`, `TrigCondition`, `OutputRoute`).
//! - Independent 3-slot Track/Rack/Send FX & 4-slot Master FX with 26 built-in Stock/Studio/Flagship
//!   FX (`FxSlotState`, `FxSlotTarget`, `FxDescriptorId`, `FxPickerSheetState`).
//! - Per-track sound engine state: `AdsrConfig`, `LfoConfig` (8 shapes), `ModMatrixSlot` (4 slots),
//!   64-slice markers, 256-bin PCM waveform overview, loop/reverse/stretch (`Off | Wsola | Pvoc`),
//!   and `MidiTrackConfig`.
//! - Performance & utility state: `TouchStripConfig` (5 modes + 8 assignable targets + Hold),
//!   hierarchical `SampleBrowserState` (eMMC/USB, breadcrumbs, search, sort, preview volume),
//!   `ProjectBrowserState`, `OfflineRenderConfig`, 2-Level Mixer (`MixerLevel`),
//!   3-Scope Pattern Launch (`PatternLaunchScope`), and Atomic Arm Mute Latch (`ArmMuteLatchState`).

use core::array;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use sp16_core::{
    FxSlotId, LockSlot, RackId, SendBusId, TrackId, PATTERN_COUNT, RACK_COUNT, TRACK_COUNT,
};
use sp16_seq::LockChange;

use crate::cbor::CborValue;
use crate::sync::MidiTrackConfig;
use crate::wave_edit::StretchMode;

pub const TRACK_FX_SLOT_COUNT: usize = 3;
pub const RACK_FX_SLOT_COUNT: usize = 3;
pub const SEND_FX_SLOT_COUNT: usize = 3;
pub const MASTER_FX_SLOT_COUNT: usize = 4;
pub const FX_PARAM_COUNT: usize = 6;

pub const STEPS_PER_PATTERN: usize = 64;
pub const PLOCK_COUNT: usize = 6;
pub const MOTION_LANE_COUNT: usize = 6;
pub const MOD_MATRIX_SLOT_COUNT: usize = 4;
pub const TOUCH_STRIP_USER_TARGET_COUNT: usize = 8;

pub const MIN_PATTERN_LENGTH: u8 = 1;
pub const MAX_PATTERN_LENGTH: u8 = 64;
pub const DEFAULT_PATTERN_LENGTH: u8 = 16;
pub const MAX_PATTERN_INDEX: u8 = (PATTERN_COUNT as u8) - 1;
pub const MAX_CHOKE_GROUP: u8 = 8;

pub const MIN_VOLUME: f32 = 0.0;
pub const MAX_VOLUME: f32 = 2.0;
pub const DEFAULT_VOLUME: f32 = 1.0;
pub const DEFAULT_BUS_VOL: u8 = 100;
pub const MAX_BUS_VOL: u8 = 127;
pub const MIN_PAN: f32 = -1.0;
pub const MAX_PAN: f32 = 1.0;
pub const DEFAULT_PAN: f32 = 0.0;
pub const MIN_SEND: f32 = 0.0;
pub const MAX_SEND: f32 = 1.0;
pub const DEFAULT_SEND: f32 = 0.0;
pub const DEFAULT_FX_PARAM: f32 = 0.5;
pub const MIN_STRETCH_RATIO: f32 = 0.25;
pub const MAX_STRETCH_RATIO: f32 = 4.0;
pub const DEFAULT_STRETCH_RATIO: f32 = 1.0;
pub const DEFAULT_SOURCE_BPM_X100: u16 = 12_000;
pub const DEFAULT_PROJECT_NAME: &str = "Untitled";

/// NaN/Inf-safe clamp (Threat Model §3.3: never call `f32::clamp(NaN, ...)`).
#[inline]
pub fn finite_clamp(v: f32, min: f32, max: f32, default: f32) -> f32 {
    if !v.is_finite() {
        return default;
    }
    if v < min {
        min
    } else if v > max {
        max
    } else {
        v
    }
}

/// Truncates `value` to at most `max_bytes` bytes on a valid UTF-8 character boundary.
pub(crate) fn truncate_utf8_bytes(value: &mut String, max_bytes: usize) {
    if value.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
}

/// Converts a `0..=127` global bus volume (`100` = `0.0 dB` unity) to linear gain (`0.0..=1.27`).
#[inline]
pub fn bus_vol_u8_to_linear(vol: u8) -> f32 {
    let clamped = vol.min(MAX_BUS_VOL);
    (f32::from(clamped) / 100.0).clamp(MIN_VOLUME, MAX_VOLUME)
}

/// Converts a linear bus gain (`0.0..=2.0`) to a clamped `0..=127` global bus volume (`1.0` -> `100`).
#[inline]
pub fn linear_to_bus_vol_u8(linear: f32) -> u8 {
    let clamped = finite_clamp(linear, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
    (clamped * 100.0).round().clamp(0.0, f32::from(MAX_BUS_VOL)) as u8
}

/// Canonical per-track audio output routing destination (`WF-05`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum OutputRoute {
    #[default]
    Main,
    Out12,
    Out34,
    Out56,
    Out78,
    Cue,
}

impl OutputRoute {
    pub const ALL: [Self; 6] = [
        Self::Main,
        Self::Out12,
        Self::Out34,
        Self::Out56,
        Self::Out78,
        Self::Cue,
    ];

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Out12 => "out12",
            Self::Out34 => "out34",
            Self::Out56 => "out56",
            Self::Out78 => "out78",
            Self::Cue => "cue",
        }
    }

    #[inline]
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "main" => Some(Self::Main),
            "out12" => Some(Self::Out12),
            "out34" => Some(Self::Out34),
            "out56" => Some(Self::Out56),
            "out78" => Some(Self::Out78),
            "cue" => Some(Self::Cue),
            _ => None,
        }
    }
}

/// Stable identifier for any built-in Stock/Studio/Flagship FX or discovered CLAP FX plugin.
#[repr(transparent)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct FxDescriptorId(pub u32);

impl FxDescriptorId {
    // Stock & Flagship FX (0x0000_0001..=0x0000_00FF)
    pub const STOCK_FILTER: Self = Self(1);
    pub const STOCK_DELAY: Self = Self(2);
    pub const STOCK_REVERB: Self = Self(3);
    pub const STOCK_DRIVE: Self = Self(4);
    pub const STOCK_BITCRUSHER: Self = Self(5);
    pub const STOCK_CHORUS: Self = Self(6);
    pub const STOCK_STEREO_WIDTH: Self = Self(7);
    pub const STOCK_PHASER: Self = Self(8);
    pub const STOCK_FLANGER: Self = Self(9);
    // Legacy compatibility IDs retained for existing callers/bundles (not advertised in BUILTIN_FX_CATALOG)
    pub const STOCK_RING_MOD: Self = Self(10);
    pub const STOCK_TREMOLO: Self = Self(11);
    pub const STOCK_ISOLATOR: Self = Self(12);
    pub const STOCK_LOFI_VINYL: Self = Self(13);
    pub const STOCK_LIMITER: Self = Self(14);
    pub const STOCK_TRANSIENT_SHAPER: Self = Self(15);
    pub const STOCK_MULTIBAND_COMP: Self = Self(16);
    pub const STOCK_TAPE_ECHO: Self = Self(17);
    /// Canonical honest Tape Delay descriptor (`StockFxKind::Delay` with `DelayMode::Tape`).
    pub const STOCK_TAPE_DELAY: Self = Self::STOCK_TAPE_ECHO;
    pub const STOCK_SHIMMER_REVERB: Self = Self(18);
    pub const STOCK_FORMANT_FILTER: Self = Self(19);
    pub const STOCK_MID_SIDE_EQ: Self = Self(20);
    /// Honest 1:1 Stock/Flagship DSP descriptors (`sp16-dsp::StockFxKind`).
    pub const STOCK_VINTAGE_PITCH: Self = Self(21);
    pub const STOCK_AUTO_FILTER: Self = Self(22);
    pub const STOCK_BEAT_REPEAT: Self = Self(23);
    pub const STOCK_UTILITY: Self = Self(24);

    // Studio FX (0x0000_0100..=0x0000_01FF)
    pub const STUDIO_EQ: Self = Self(0x0101);
    pub const STUDIO_COMP: Self = Self(0x0102);
    pub const STUDIO_MULTI_DELAY: Self = Self(0x0103);
    pub const STUDIO_REVERB: Self = Self(0x0104);
    pub const STUDIO_MULTI_REVERB: Self = Self::STUDIO_REVERB;
    pub const STUDIO_SATURATOR: Self = Self(0x0105);
    // Legacy compatibility IDs retained for existing callers/bundles (not advertised in BUILTIN_FX_CATALOG)
    pub const STUDIO_LIMITER: Self = Self(0x0106);
    pub const STUDIO_DUCKER: Self = Self(0x0107);
    pub const STUDIO_TRANSIENT_SHAPER: Self = Self(0x0108);
    pub const STUDIO_MULTIBAND_COMP: Self = Self(0x0109);
    pub const STUDIO_TAPE_ECHO: Self = Self(0x010A);
    pub const STUDIO_SHIMMER_REVERB: Self = Self(0x010B);
    pub const STUDIO_FORMANT_FILTER: Self = Self(0x010C);
    pub const STUDIO_MID_SIDE_EQ: Self = Self(0x010D);

    // External CLAP plugin IDs start at 0x1000_0000.
    pub const PLUGIN_ID_BASE: u32 = 0x1000_0000;

    #[inline]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    #[inline]
    pub const fn is_stock(self) -> bool {
        self.0 >= 1 && self.0 <= 0x00FF
    }

    #[inline]
    pub const fn is_studio(self) -> bool {
        self.0 >= 0x0100 && self.0 <= 0x01FF
    }

    #[inline]
    pub const fn is_plugin(self) -> bool {
        self.0 >= Self::PLUGIN_ID_BASE
    }
}

/// Source tab filter for unified `FxPickerSheet` (`INV-V3-09`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum FxPickerTab {
    #[default]
    All,
    Stock,
    Studio,
    Plugin,
}

impl FxPickerTab {
    pub const ALL: [Self; 4] = [Self::All, Self::Stock, Self::Studio, Self::Plugin];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Stock => "STOCK",
            Self::Studio => "STUDIO",
            Self::Plugin => "PLUGIN",
        }
    }
}

/// Category filter chip for unified `FxPickerSheet` (`INV-V3-09`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum FxCategoryChip {
    #[default]
    All,
    Filter,
    Delay,
    Reverb,
    Dynamics,
    Drive,
    Mod,
    Utility,
}

impl FxCategoryChip {
    pub const ALL: [Self; 8] = [
        Self::All,
        Self::Filter,
        Self::Delay,
        Self::Reverb,
        Self::Dynamics,
        Self::Drive,
        Self::Mod,
        Self::Utility,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Filter => "FILTER",
            Self::Delay => "DELAY",
            Self::Reverb => "REVERB",
            Self::Dynamics => "DYN",
            Self::Drive => "DRIVE",
            Self::Mod => "MOD",
            Self::Utility => "UTIL",
        }
    }
}

/// Descriptor metadata entry surfaced in `FxPickerSheet`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct FxCatalogEntry {
    pub id: FxDescriptorId,
    pub name: &'static str,
    pub source: FxPickerTab,
    pub category: FxCategoryChip,
}

/// 21 honest 1:1 built-in Stock, Flagship, and Studio FX descriptors backed directly by real
/// `sp16-dsp` processors (preserving the original 13 entries first in exact order so
/// deterministic index-0 filter bindings stay 100% stable; zero fake aliases).
pub const BUILTIN_FX_CATALOG: &[FxCatalogEntry] = &[
    // --- Core 7 Stock FX ---
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_FILTER,
        name: "SVF FILTER",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Filter,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_DELAY,
        name: "STEREO DELAY",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Delay,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_REVERB,
        name: "HALL REVERB",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Reverb,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_DRIVE,
        name: "WARM DRIVE",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Drive,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_BITCRUSHER,
        name: "BITCRUSHER",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Drive,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_CHORUS,
        name: "CHORUS",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Mod,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_STEREO_WIDTH,
        name: "STEREO WIDTH",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Utility,
    },
    // --- Core 6 Studio FX (1:1 with sp16-dsp::StudioFxKind) ---
    FxCatalogEntry {
        id: FxDescriptorId::STUDIO_EQ,
        name: "STUDIO EQ",
        source: FxPickerTab::Studio,
        category: FxCategoryChip::Filter,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STUDIO_COMP,
        name: "STUDIO COMP",
        source: FxPickerTab::Studio,
        category: FxCategoryChip::Dynamics,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STUDIO_DUCKER,
        name: "STUDIO DUCKER",
        source: FxPickerTab::Studio,
        category: FxCategoryChip::Dynamics,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STUDIO_MULTI_DELAY,
        name: "MULTI DELAY",
        source: FxPickerTab::Studio,
        category: FxCategoryChip::Delay,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STUDIO_MULTI_REVERB,
        name: "MULTI REVERB",
        source: FxPickerTab::Studio,
        category: FxCategoryChip::Reverb,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STUDIO_SATURATOR,
        name: "SATURATOR",
        source: FxPickerTab::Studio,
        category: FxCategoryChip::Drive,
    },
    // --- Additional 8 Real Stock/Flagship DSP Engines (15 Stock + 6 Studio = 21 total) ---
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_PHASER,
        name: "PHASER",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Mod,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_FLANGER,
        name: "FLANGER",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Mod,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_TAPE_DELAY,
        name: "TAPE DELAY",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Delay,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_VINTAGE_PITCH,
        name: "VINTAGE PITCH",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Mod,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_AUTO_FILTER,
        name: "AUTO FILTER",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Filter,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_LIMITER,
        name: "MASTER LIMITER",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Dynamics,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_BEAT_REPEAT,
        name: "BEAT REPEAT",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Delay,
    },
    FxCatalogEntry {
        id: FxDescriptorId::STOCK_UTILITY,
        name: "UTILITY",
        source: FxPickerTab::Stock,
        category: FxCategoryChip::Utility,
    },
];

/// Looks up the display name for any built-in Stock/Studio FX descriptor.
pub fn builtin_fx_name(id: FxDescriptorId) -> Option<&'static str> {
    if let Some(entry) = BUILTIN_FX_CATALOG.iter().find(|e| e.id == id) {
        return Some(entry.name);
    }
    if id == FxDescriptorId::STUDIO_LIMITER {
        return Some("MASTER LIMITER");
    }
    None
}

/// Returns all built-in FX catalog entries matching the given `(tab, category)` filter.
pub fn filter_builtin_fx_catalog(
    tab: FxPickerTab,
    category: FxCategoryChip,
) -> Vec<FxCatalogEntry> {
    BUILTIN_FX_CATALOG
        .iter()
        .copied()
        .filter(|entry| {
            let tab_ok = tab == FxPickerTab::All || entry.source == tab;
            let cat_ok = category == FxCategoryChip::All || entry.category == category;
            tab_ok && cat_ok
        })
        .collect()
}

/// Exact bit-preserving `Copy + Eq` snapshot of an `FxSlotState` for `UndoLog`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct FxSlotUndoBits {
    pub descriptor: Option<FxDescriptorId>,
    pub bypassed: bool,
    pub params_bits: [u32; FX_PARAM_COUNT],
    pub tempo_sync: bool,
    pub tape_mode: bool,
}

/// Independent FX slot state (Track `FX1..3`, Rack `FX1..3`, Send A/B `FX1..3`, Master `FX1..4`).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct FxSlotState {
    pub descriptor: Option<FxDescriptorId>,
    pub bypassed: bool,
    pub params: [f32; FX_PARAM_COUNT],
    pub tempo_sync: bool,
    pub tape_mode: bool,
}

impl FxSlotState {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            descriptor: None,
            bypassed: false,
            params: [DEFAULT_FX_PARAM; FX_PARAM_COUNT],
            tempo_sync: false,
            tape_mode: false,
        }
    }

    #[inline]
    pub const fn with_descriptor(id: FxDescriptorId) -> Self {
        Self {
            descriptor: Some(id),
            bypassed: false,
            params: [DEFAULT_FX_PARAM; FX_PARAM_COUNT],
            tempo_sync: false,
            tape_mode: id.raw() == FxDescriptorId::STOCK_TAPE_DELAY.raw(),
        }
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.descriptor.is_none()
    }

    #[inline]
    pub fn to_undo_bits(self) -> FxSlotUndoBits {
        let mut params_bits = [DEFAULT_FX_PARAM.to_bits(); FX_PARAM_COUNT];
        for (dst, &val) in params_bits.iter_mut().zip(self.params.iter()) {
            *dst = finite_clamp(val, 0.0, 1.0, DEFAULT_FX_PARAM).to_bits();
        }
        FxSlotUndoBits {
            descriptor: self.descriptor,
            bypassed: self.bypassed,
            params_bits,
            tempo_sync: self.tempo_sync,
            tape_mode: self.tape_mode,
        }
    }

    #[inline]
    pub fn from_undo_bits(bits: FxSlotUndoBits) -> Self {
        let mut params = [DEFAULT_FX_PARAM; FX_PARAM_COUNT];
        for (dst, &raw) in params.iter_mut().zip(bits.params_bits.iter()) {
            *dst = finite_clamp(f32::from_bits(raw), 0.0, 1.0, DEFAULT_FX_PARAM);
        }
        Self {
            descriptor: bits.descriptor,
            bypassed: bits.bypassed,
            params,
            tempo_sync: bits.tempo_sync,
            tape_mode: bits.tape_mode,
        }
    }
}

impl Default for FxSlotState {
    fn default() -> Self {
        Self::empty()
    }
}

/// Exact immutable target bound to `FxPickerSheet` or FX slot commands (`INV-V3-08`, `INV-V3-09`).
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub enum FxSlotTarget {
    Track {
        rack: RackId,
        track: TrackId,
        slot: u8,
    },
    Rack {
        rack: RackId,
        slot: u8,
    },
    SendA {
        slot: u8,
    },
    SendB {
        slot: u8,
    },
    Master {
        slot: u8,
    },
}

impl FxSlotTarget {
    #[inline]
    pub const fn slot_index(self) -> usize {
        match self {
            Self::Track { slot, .. }
            | Self::Rack { slot, .. }
            | Self::SendA { slot }
            | Self::SendB { slot }
            | Self::Master { slot } => slot as usize,
        }
    }

    #[inline]
    pub const fn max_slots(self) -> usize {
        match self {
            Self::Track { .. } => TRACK_FX_SLOT_COUNT,
            Self::Rack { .. } => RACK_FX_SLOT_COUNT,
            Self::SendA { .. } | Self::SendB { .. } => SEND_FX_SLOT_COUNT,
            Self::Master { .. } => MASTER_FX_SLOT_COUNT,
        }
    }

    #[inline]
    pub const fn is_valid_slot(self) -> bool {
        self.slot_index() < self.max_slots()
    }

    /// Formats the explicit target breadcrumb required by `PRD §7.3` / `INV-V3-09`
    /// (e.g. `R02·T04·FX2`, `R02·RACK·FX1`, `SEND A·FX1`, `SEND B·FX2`, `MASTER·FX3`).
    pub fn breadcrumb(self) -> String {
        match self {
            Self::Track { rack, track, slot } => format!(
                "R{:02}·T{:02}·FX{}",
                rack.get() + 1,
                track.get() + 1,
                slot + 1
            ),
            Self::Rack { rack, slot } => format!("R{:02}·RACK·FX{}", rack.get() + 1, slot + 1),
            Self::SendA { slot } => format!("SEND A·FX{}", slot + 1),
            Self::SendB { slot } => format!("SEND B·FX{}", slot + 1),
            Self::Master { slot } => format!("MASTER·FX{}", slot + 1),
        }
    }

    /// Converts to `sp16_core::FxSlotTarget` (clamping slot index to `FxSlotId` range `0..=3`).
    #[inline]
    pub const fn to_core_target(self) -> sp16_core::FxSlotTarget {
        match self {
            Self::Track { rack, track, slot } => sp16_core::FxSlotTarget::Track {
                rack,
                track,
                slot: FxSlotId::clamped(slot),
            },
            Self::Rack { rack, slot } => sp16_core::FxSlotTarget::RackBus {
                rack,
                slot: FxSlotId::clamped(slot),
            },
            Self::SendA { slot } => sp16_core::FxSlotTarget::SendBus {
                bus: SendBusId::from_const(0),
                slot: FxSlotId::clamped(slot),
            },
            Self::SendB { slot } => sp16_core::FxSlotTarget::SendBus {
                bus: SendBusId::from_const(1),
                slot: FxSlotId::clamped(slot),
            },
            Self::Master { slot } => sp16_core::FxSlotTarget::Master {
                slot: FxSlotId::clamped(slot),
            },
        }
    }
}

impl From<sp16_core::FxSlotTarget> for FxSlotTarget {
    fn from(value: sp16_core::FxSlotTarget) -> Self {
        match value {
            sp16_core::FxSlotTarget::Track { rack, track, slot } => Self::Track {
                rack,
                track,
                slot: slot.get(),
            },
            sp16_core::FxSlotTarget::RackBus { rack, slot } => Self::Rack {
                rack,
                slot: slot.get(),
            },
            sp16_core::FxSlotTarget::SendBus { bus, slot } => {
                if bus.get() == 0 {
                    Self::SendA { slot: slot.get() }
                } else {
                    Self::SendB { slot: slot.get() }
                }
            }
            sp16_core::FxSlotTarget::Master { slot } => Self::Master { slot: slot.get() },
        }
    }
}

impl Default for FxSlotTarget {
    fn default() -> Self {
        Self::Track {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            slot: 0,
        }
    }
}

/// Unified single-source `FxPickerSheet` state (`INV-V3-08`, `INV-V3-09`, `WF-06`/`WF-09`).
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct FxPickerSheetState {
    pub open: bool,
    pub target: FxSlotTarget,
    pub tab: FxPickerTab,
    pub category: FxCategoryChip,
    pub selected_index: usize,
}

// ===========================================================================
// 64-Step Pattern Grid, Param-Locks, Trig Conditions & Motion Lanes
// ===========================================================================

/// Trigger classification of a sequencer step.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum StepKind {
    #[default]
    Off,
    Trigger,
    Accent,
    Tie,
    Skip,
}

impl StepKind {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Trigger => 1,
            Self::Accent => 2,
            Self::Tie => 3,
            Self::Skip => 4,
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Trigger,
            2 => Self::Accent,
            3 => Self::Tie,
            4 => Self::Skip,
            _ => Self::Off,
        }
    }
}

/// Conditional trigger evaluation rule for a step.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum TrigCondition {
    #[default]
    Always,
    Fill,
    NotFill,
    Pre,
    NotPre,
    Nei,
    NotNei,
    First,
    /// Fires on loop iteration `num` out of every `den` loops (`1 <= num <= den <= 8`).
    Ratio {
        num: u8,
        den: u8,
    },
}

impl TrigCondition {
    #[inline]
    pub const fn sanitized(self) -> Self {
        match self {
            Self::Ratio { num, den } => {
                let d = if den < 1 {
                    1
                } else if den > 8 {
                    8
                } else {
                    den
                };
                let n = if num < 1 {
                    1
                } else if num > d {
                    d
                } else {
                    num
                };
                Self::Ratio { num: n, den: d }
            }
            other => other,
        }
    }

    pub fn to_code(self) -> (u8, u8, u8) {
        match self.sanitized() {
            Self::Always => (0, 1, 1),
            Self::Fill => (1, 1, 1),
            Self::NotFill => (2, 1, 1),
            Self::Pre => (3, 1, 1),
            Self::NotPre => (4, 1, 1),
            Self::Nei => (5, 1, 1),
            Self::NotNei => (6, 1, 1),
            Self::First => (7, 1, 1),
            Self::Ratio { num, den } => (8, num, den),
        }
    }

    pub const fn from_code(kind: u8, num: u8, den: u8) -> Self {
        match kind {
            1 => Self::Fill,
            2 => Self::NotFill,
            3 => Self::Pre,
            4 => Self::NotPre,
            5 => Self::Nei,
            6 => Self::NotNei,
            7 => Self::First,
            8 => Self::Ratio { num, den }.sanitized(),
            _ => Self::Always,
        }
    }
}

/// Authoritative per-step sequencer data inside [`TrackPatternData`].
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct StepData {
    pub active: bool,
    pub kind: StepKind,
    pub velocity: u8,
    pub probability: u8,
    pub micro_offset: i8,
    pub ratchet: u8,
    pub pitch: i8,
    pub gate_ticks: u16,
    pub p_locks: [Option<f32>; PLOCK_COUNT],
    pub condition: TrigCondition,
}

impl StepData {
    pub const fn empty() -> Self {
        Self {
            active: false,
            kind: StepKind::Off,
            velocity: 100,
            probability: 100,
            micro_offset: 0,
            ratchet: 1,
            pitch: 0,
            gate_ticks: 240,
            p_locks: [None; PLOCK_COUNT],
            condition: TrigCondition::Always,
        }
    }

    pub const fn trigger(velocity: u8) -> Self {
        let vel = if velocity < 1 {
            1
        } else if velocity > 127 {
            127
        } else {
            velocity
        };
        Self {
            active: true,
            kind: StepKind::Trigger,
            velocity: vel,
            probability: 100,
            micro_offset: 0,
            ratchet: 1,
            pitch: 0,
            gate_ticks: 240,
            p_locks: [None; PLOCK_COUNT],
            condition: TrigCondition::Always,
        }
    }

    pub fn sanitized(mut self) -> Self {
        if self.active && self.kind == StepKind::Off {
            self.kind = StepKind::Trigger;
        } else if !self.active && matches!(self.kind, StepKind::Trigger | StepKind::Accent) {
            self.kind = StepKind::Off;
        }
        self.velocity = self.velocity.clamp(1, 127);
        self.probability = self.probability.min(100);
        self.micro_offset = self.micro_offset.clamp(-24, 24);
        self.ratchet = self.ratchet.clamp(1, 8);
        self.pitch = self.pitch.clamp(-24, 24);
        self.gate_ticks = self.gate_ticks.clamp(1, 3_840);
        for slot in &mut self.p_locks {
            if let Some(val) = *slot {
                *slot = Some(finite_clamp(val, 0.0, 1.0, DEFAULT_FX_PARAM));
            }
        }
        self.condition = self.condition.sanitized();
        self
    }

    pub fn is_default_empty(&self) -> bool {
        !self.active
            && self.kind == StepKind::Off
            && self.velocity == 100
            && self.probability == 100
            && self.micro_offset == 0
            && self.ratchet == 1
            && self.pitch == 0
            && self.gate_ticks == 240
            && self.condition == TrigCondition::Always
            && self.p_locks.iter().all(Option::is_none)
    }
}

impl Default for StepData {
    fn default() -> Self {
        Self::empty()
    }
}

/// Sparse model-level step lock record (`step`, `slot`, `value`, `change`).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct ModelStepLock {
    pub step: u8,
    pub slot: LockSlot,
    pub value: f32,
    pub change: LockChange,
}

/// Complete 64-step pattern grid + 6 motion lanes + optional per-pattern swing for one
/// `(rack, track, pattern)` slot.
#[derive(Clone, PartialEq, Debug)]
pub struct TrackPatternData {
    pub steps: [StepData; STEPS_PER_PATTERN],
    pub motion_lanes: [[u8; STEPS_PER_PATTERN]; MOTION_LANE_COUNT],
    pub motion_enabled: [bool; MOTION_LANE_COUNT],
    pub swing_pct: Option<u8>,
    pub length: u8,
    pub step_locks: Vec<ModelStepLock>,
}

impl TrackPatternData {
    pub const fn new() -> Self {
        Self {
            steps: [StepData::empty(); STEPS_PER_PATTERN],
            motion_lanes: [[0u8; STEPS_PER_PATTERN]; MOTION_LANE_COUNT],
            motion_enabled: [false; MOTION_LANE_COUNT],
            swing_pct: None,
            length: DEFAULT_PATTERN_LENGTH,
            step_locks: Vec::new(),
        }
    }

    pub fn clear(&mut self) {
        self.steps = [StepData::empty(); STEPS_PER_PATTERN];
        self.motion_lanes = [[0u8; STEPS_PER_PATTERN]; MOTION_LANE_COUNT];
        self.motion_enabled = [false; MOTION_LANE_COUNT];
        self.swing_pct = None;
        self.step_locks.clear();
    }

    pub fn active_step_count(&self) -> usize {
        self.steps.iter().filter(|s| s.active).count()
    }

    pub fn set_step_lock(&mut self, lock: ModelStepLock) -> bool {
        let value = if lock.value.is_finite() {
            lock.value
        } else {
            0.0
        };
        let lock = ModelStepLock { value, ..lock };
        let key = (lock.step, lock.slot);
        for existing in &mut self.step_locks {
            if (existing.step, existing.slot) == key {
                *existing = lock;
                return true;
            }
        }
        let pos = self
            .step_locks
            .binary_search_by(|e| (e.step, e.slot).cmp(&key))
            .unwrap_or_else(|p| p);
        self.step_locks.insert(pos, lock);
        true
    }

    pub fn clear_step_lock(&mut self, step: u8, slot: LockSlot) -> bool {
        let before = self.step_locks.len();
        self.step_locks
            .retain(|e| !(e.step == step && e.slot == slot));
        self.step_locks.len() != before
    }

    pub fn clear_step_locks_for_step(&mut self, step: u8) {
        self.step_locks.retain(|e| e.step != step);
    }

    pub fn step_locks_for_step(&self, step: u8) -> Vec<ModelStepLock> {
        self.step_locks
            .iter()
            .copied()
            .filter(|e| e.step == step)
            .collect()
    }

    pub fn is_default_empty(&self) -> bool {
        self.length == DEFAULT_PATTERN_LENGTH
            && self.swing_pct.is_none()
            && self.motion_enabled.iter().all(|&e| !e)
            && self.steps.iter().all(StepData::is_default_empty)
            && self
                .motion_lanes
                .iter()
                .all(|lane| lane.iter().all(|&v| v == 0))
            && self.step_locks.is_empty()
    }

    /// Generates an exact Bjorklund Euclidean rhythm across `steps` (`1..=64`) with `pulses`
    /// active triggers rotated by `rotation` steps.
    pub fn apply_euclidean(&mut self, pulses: u8, steps: u8, rotation: u8, velocity: u8) {
        let n = usize::from(steps.clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH));
        let k = usize::from(pulses).min(n);
        let rot = usize::from(rotation) % n;
        let vel = velocity.clamp(1, 127);

        self.length = n as u8;
        for step in &mut self.steps {
            *step = StepData::empty();
        }
        if k == 0 {
            return;
        }
        // Deterministic Bresenham/Bjorklund pulse distribution.
        for i in 0..n {
            let prev = (i * k) / n;
            let curr = ((i + 1) * k) / n;
            if curr > prev {
                let idx = (i + rot) % n;
                self.steps[idx] = StepData::trigger(vel);
            }
        }
    }
}

impl Default for TrackPatternData {
    fn default() -> Self {
        Self::new()
    }
}

/// Shared read-only empty pattern returned by [`TrackModel::pattern_or_default`] with zero allocation.
pub static EMPTY_TRACK_PATTERN: TrackPatternData = TrackPatternData::new();

// ===========================================================================
// Per-Track Sound Engine: ADSR, 8-Shape LFO & 4-Slot Modulation Matrix
// ===========================================================================

/// Per-track Amplitude/Filter ADSR envelope configuration.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct AdsrConfig {
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub decay_ms: f32,
    pub sustain: f32,
    pub release_ms: f32,
    pub curve: f32,
    pub velocity_sensitive: bool,
    pub retrigger: bool,
    pub attack_curve: f32,
    pub release_curve: f32,
    pub tempo_sync: bool,
    pub bypass: bool,
}

impl AdsrConfig {
    pub const fn new() -> Self {
        Self {
            attack_ms: 0.0,
            hold_ms: 0.0,
            decay_ms: 250.0,
            sustain: 1.0,
            release_ms: 60.0,
            curve: 0.0,
            velocity_sensitive: true,
            retrigger: false,
            attack_curve: 0.0,
            release_curve: 0.0,
            tempo_sync: false,
            bypass: false,
        }
    }

    pub fn sanitized(self) -> Self {
        Self {
            attack_ms: finite_clamp(self.attack_ms, 0.0, 10_000.0, 0.0),
            hold_ms: finite_clamp(self.hold_ms, 0.0, 10_000.0, 0.0),
            decay_ms: finite_clamp(self.decay_ms, 0.0, 10_000.0, 250.0),
            sustain: finite_clamp(self.sustain, 0.0, 1.0, 1.0),
            release_ms: finite_clamp(self.release_ms, 0.0, 10_000.0, 60.0),
            curve: finite_clamp(self.curve, -1.0, 1.0, 0.0),
            velocity_sensitive: self.velocity_sensitive,
            retrigger: self.retrigger,
            attack_curve: finite_clamp(self.attack_curve, -1.0, 1.0, 0.0),
            release_curve: finite_clamp(self.release_curve, -1.0, 1.0, 0.0),
            tempo_sync: self.tempo_sync,
            bypass: self.bypass,
        }
    }
}

impl Default for AdsrConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// 8 LFO waveform shapes.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum LfoShape {
    #[default]
    Sine,
    Triangle,
    SawUp,
    SawDown,
    Square,
    SampleAndHold,
    RandomSmooth,
    Exponential,
}

impl LfoShape {
    pub const ALL: [Self; 8] = [
        Self::Sine,
        Self::Triangle,
        Self::SawUp,
        Self::SawDown,
        Self::Square,
        Self::SampleAndHold,
        Self::RandomSmooth,
        Self::Exponential,
    ];

    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Sine => 0,
            Self::Triangle => 1,
            Self::SawUp => 2,
            Self::SawDown => 3,
            Self::Square => 4,
            Self::SampleAndHold => 5,
            Self::RandomSmooth => 6,
            Self::Exponential => 7,
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Triangle,
            2 => Self::SawUp,
            3 => Self::SawDown,
            4 => Self::Square,
            5 => Self::SampleAndHold,
            6 => Self::RandomSmooth,
            7 => Self::Exponential,
            _ => Self::Sine,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Sine => "SINE",
            Self::Triangle => "TRI",
            Self::SawUp => "SAW UP",
            Self::SawDown => "SAW DN",
            Self::Square => "SQUARE",
            Self::SampleAndHold => "S&H",
            Self::RandomSmooth => "RND SM",
            Self::Exponential => "EXP",
        }
    }
}

/// LFO trigger/retrigger mode.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum LfoMode {
    #[default]
    Free,
    Trigger,
    OneShot,
    Sync,
}

impl LfoMode {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Free => 0,
            Self::Trigger => 1,
            Self::OneShot => 2,
            Self::Sync => 3,
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Trigger,
            2 => Self::OneShot,
            3 => Self::Sync,
            _ => Self::Free,
        }
    }
}

/// Modulation destination parameter for LFO and ModMatrix slots.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum LfoDest {
    #[default]
    None,
    Pitch,
    Cutoff,
    Resonance,
    Volume,
    Pan,
    SendA,
    SendB,
    SampleStart,
    Fx1Param1,
}

impl LfoDest {
    pub const ALL: [Self; 10] = [
        Self::None,
        Self::Pitch,
        Self::Cutoff,
        Self::Resonance,
        Self::Volume,
        Self::Pan,
        Self::SendA,
        Self::SendB,
        Self::SampleStart,
        Self::Fx1Param1,
    ];

    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Pitch => 1,
            Self::Cutoff => 2,
            Self::Resonance => 3,
            Self::Volume => 4,
            Self::Pan => 5,
            Self::SendA => 6,
            Self::SendB => 7,
            Self::SampleStart => 8,
            Self::Fx1Param1 => 9,
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Pitch,
            2 => Self::Cutoff,
            3 => Self::Resonance,
            4 => Self::Volume,
            5 => Self::Pan,
            6 => Self::SendA,
            7 => Self::SendB,
            8 => Self::SampleStart,
            9 => Self::Fx1Param1,
            _ => Self::None,
        }
    }
}

/// Per-track LFO state.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct LfoConfig {
    pub shape: LfoShape,
    pub mode: LfoMode,
    pub sync: bool,
    pub rate_hz: f32,
    /// Tempo-sync division index (`0..=15`, e.g. 1/16 .. 8 bars).
    pub sync_div: u8,
    pub depth: f32,
    pub dest: LfoDest,
    pub phase_deg: u16,
    pub extra_targets: [u8; 3],
    pub trigger_on: bool,
    pub random_seed_count: u8,
    pub bypass: bool,
    pub sync_table: u8,
}

impl LfoConfig {
    pub const fn new() -> Self {
        Self {
            shape: LfoShape::Sine,
            mode: LfoMode::Free,
            sync: false,
            rate_hz: 2.0,
            sync_div: 4,
            depth: 0.0,
            dest: LfoDest::None,
            phase_deg: 0,
            extra_targets: [0; 3],
            trigger_on: false,
            random_seed_count: 0,
            bypass: false,
            sync_table: 0,
        }
    }

    pub fn sanitized(self) -> Self {
        Self {
            shape: self.shape,
            mode: self.mode,
            sync: self.sync,
            rate_hz: finite_clamp(self.rate_hz, 0.01, 40.0, 2.0),
            sync_div: self.sync_div.min(15),
            depth: finite_clamp(self.depth, -1.0, 1.0, 0.0),
            dest: self.dest,
            phase_deg: self.phase_deg % 360,
            extra_targets: self.extra_targets,
            trigger_on: self.trigger_on,
            random_seed_count: self.random_seed_count,
            bypass: self.bypass,
            sync_table: self.sync_table,
        }
    }
}

impl Default for LfoConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// Modulation source for a per-track [`ModMatrixSlot`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ModSource {
    #[default]
    Lfo1,
    Env1,
    Velocity,
    Aftertouch,
    ModWheel,
    TouchStrip,
    KeyTrack,
    Random,
}

impl ModSource {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Lfo1 => 0,
            Self::Env1 => 1,
            Self::Velocity => 2,
            Self::Aftertouch => 3,
            Self::ModWheel => 4,
            Self::TouchStrip => 5,
            Self::KeyTrack => 6,
            Self::Random => 7,
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Env1,
            2 => Self::Velocity,
            3 => Self::Aftertouch,
            4 => Self::ModWheel,
            5 => Self::TouchStrip,
            6 => Self::KeyTrack,
            7 => Self::Random,
            _ => Self::Lfo1,
        }
    }
}

/// One modulation routing slot inside `TrackModel::mod_matrix`.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct ModMatrixSlot {
    pub source: ModSource,
    pub dest: LfoDest,
    pub amount: f32,
    pub enabled: bool,
}

impl ModMatrixSlot {
    pub const fn empty() -> Self {
        Self {
            source: ModSource::Lfo1,
            dest: LfoDest::None,
            amount: 0.0,
            enabled: false,
        }
    }

    pub fn sanitized(self) -> Self {
        Self {
            source: self.source,
            dest: self.dest,
            amount: finite_clamp(self.amount, -1.0, 1.0, 0.0),
            enabled: self.enabled,
        }
    }
}

impl Default for ModMatrixSlot {
    fn default() -> Self {
        Self::empty()
    }
}

// ===========================================================================
// Touch Strip (`AD7147`): 5 Modes + 8 Assignable User Targets + Hold
// ===========================================================================

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum TouchStripMode {
    #[default]
    Pitch,
    Repeat,
    Scratch,
    User1,
    User2,
}

impl TouchStripMode {
    pub const ALL: [Self; 5] = [
        Self::Pitch,
        Self::Repeat,
        Self::Scratch,
        Self::User1,
        Self::User2,
    ];

    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Pitch => 0,
            Self::Repeat => 1,
            Self::Scratch => 2,
            Self::User1 => 3,
            Self::User2 => 4,
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Repeat,
            2 => Self::Scratch,
            3 => Self::User1,
            4 => Self::User2,
            _ => Self::Pitch,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pitch => "PITCH",
            Self::Repeat => "REPEAT",
            Self::Scratch => "SCRATCH",
            Self::User1 => "USER 1",
            Self::User2 => "USER 2",
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct TouchStripTarget {
    pub enabled: bool,
    pub rack: RackId,
    pub track: TrackId,
    pub dest: LfoDest,
    pub min: f32,
    pub max: f32,
    pub label: String,
}

impl TouchStripTarget {
    pub fn empty(slot_idx: usize) -> Self {
        Self {
            enabled: false,
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            dest: LfoDest::Cutoff,
            min: 0.0,
            max: 1.0,
            label: format!("USER {}", slot_idx + 1),
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.min = finite_clamp(self.min, 0.0, 1.0, 0.0);
        self.max = finite_clamp(self.max, 0.0, 1.0, 1.0);
        truncate_utf8_bytes(&mut self.label, 32);
        self
    }
}

impl Default for TouchStripTarget {
    fn default() -> Self {
        Self::empty(0)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct TouchStripConfig {
    pub mode: TouchStripMode,
    pub hold: bool,
    pub position: f32,
    pub user_targets: [TouchStripTarget; TOUCH_STRIP_USER_TARGET_COUNT],
}

impl TouchStripConfig {
    pub fn new() -> Self {
        Self {
            mode: TouchStripMode::Pitch,
            hold: false,
            position: 0.5,
            user_targets: array::from_fn(TouchStripTarget::empty),
        }
    }
}

impl Default for TouchStripConfig {
    fn default() -> Self {
        Self::new()
    }
}

// ===========================================================================
// Project Browser & Offline Stem Render Configuration
// ===========================================================================

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ProjectFormat {
    #[default]
    SixteenV2,
    SixteenV1,
    PioneerPrj,
    PioneerSp16Zip,
}

impl ProjectFormat {
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SixteenV2 => ".sixteen v2",
            Self::SixteenV1 => ".sixteen v1",
            Self::PioneerPrj => ".prj",
            Self::PioneerSp16Zip => ".sp16",
        }
    }
}

#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct ProjectBrowserEntry {
    pub name: String,
    pub path: String,
    pub format: ProjectFormat,
    pub modified_unix_ms: u64,
    pub size_bytes: u64,
}

#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub enum ProjectBrowserAction {
    New(String),
    Open(String),
    SaveAs(String),
    Rename { from: String, to: String },
    Delete(String),
}

#[derive(Clone, Eq, PartialEq, Debug, Default)]
pub struct ProjectBrowserState {
    pub root_dir: String,
    pub entries: Vec<ProjectBrowserEntry>,
    pub cursor: usize,
    pub pending_action: Option<ProjectBrowserAction>,
    pub rename_buffer: String,
}

impl ProjectBrowserState {
    #[inline]
    pub fn selected_entry(&self) -> Option<&ProjectBrowserEntry> {
        self.entries.get(self.cursor)
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum RenderBitDepth {
    Pcm16,
    #[default]
    Pcm24,
    Float32,
}

impl RenderBitDepth {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Pcm16 => 16,
            Self::Pcm24 => 24,
            Self::Float32 => 32,
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            16 => Self::Pcm16,
            32 => Self::Float32,
            _ => Self::Pcm24,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pcm16 => "16-BIT PCM",
            Self::Pcm24 => "24-BIT PCM",
            Self::Float32 => "32-BIT FLOAT",
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum RenderMode {
    #[default]
    MasterMix,
    RackStems,
    TrackStems,
}

impl RenderMode {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::MasterMix => 0,
            Self::RackStems => 1,
            Self::TrackStems => 2,
        }
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::RackStems,
            2 => Self::TrackStems,
            _ => Self::MasterMix,
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum RenderTailMode {
    CutAtEnd,
    LeaveTail { max_tail_secs: u8 },
    WrapAround,
}

impl Default for RenderTailMode {
    fn default() -> Self {
        Self::LeaveTail { max_tail_secs: 4 }
    }
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct OfflineRenderConfig {
    pub bit_depth: RenderBitDepth,
    pub mode: RenderMode,
    pub tail_mode: RenderTailMode,
    pub normalize: bool,
    pub start_bar: u16,
    pub end_bar: u16,
    pub output_name: String,
    pub active: bool,
    pub progress_pct: u8,
}

impl OfflineRenderConfig {
    pub fn new() -> Self {
        Self {
            bit_depth: RenderBitDepth::Pcm24,
            mode: RenderMode::MasterMix,
            tail_mode: RenderTailMode::default(),
            normalize: false,
            start_bar: 1,
            end_bar: 4,
            output_name: "Mixdown".to_owned(),
            active: false,
            progress_pct: 0,
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.start_bar = self.start_bar.max(1);
        if self.end_bar < self.start_bar {
            self.end_bar = self.start_bar;
        }
        self.end_bar = self.end_bar.min(999);
        self.progress_pct = self.progress_pct.min(100);
        if self.output_name.is_empty() || self.output_name.len() > 64 {
            self.output_name = "Mixdown".to_owned();
        }
        if let RenderTailMode::LeaveTail { max_tail_secs } = self.tail_mode {
            self.tail_mode = RenderTailMode::LeaveTail {
                max_tail_secs: max_tail_secs.clamp(1, 30),
            };
        }
        self
    }
}

impl Default for OfflineRenderConfig {
    fn default() -> Self {
        Self::new()
    }
}

// ===========================================================================
// Hierarchical Filesystem SampleBrowser (`INV-V3-10`, `WF-04`/`WF-06`)
// ===========================================================================

/// Explicit `(rack, track)` destination bound to `SampleBrowser` (`INV-V3-10`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct SoundTarget {
    pub rack: RackId,
    pub track: TrackId,
}

impl SoundTarget {
    #[inline]
    pub const fn new(rack: RackId, track: TrackId) -> Self {
        Self { rack, track }
    }

    #[inline]
    pub const fn to_core_target(self) -> sp16_core::SoundTarget {
        sp16_core::SoundTarget::Track {
            rack: self.rack,
            track: self.track,
        }
    }
}

impl From<SoundTarget> for sp16_core::SoundTarget {
    #[inline]
    fn from(value: SoundTarget) -> Self {
        value.to_core_target()
    }
}

/// Active storage volume root for hierarchical `SampleBrowser`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum BrowserStorageRoot {
    #[default]
    Emmc,
    Usb,
}

impl BrowserStorageRoot {
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Emmc => "INTERNAL",
            Self::Usb => "USB",
        }
    }
}

/// Sort order for hierarchical `SampleBrowser`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum BrowserSortOrder {
    #[default]
    DirsFirst,
    NameAsc,
    NameDesc,
    DurationAsc,
    DurationDesc,
}

/// One row displayed in `SampleBrowser`.
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct BrowserEntry {
    pub id: String,
    pub name: String,
    pub is_dir: bool,
    pub duration_ms: u32,
    pub sample_rate_hz: u32,
    pub channels: u8,
}

impl BrowserEntry {
    pub fn sample(
        id: impl Into<String>,
        name: impl Into<String>,
        duration_ms: u32,
        sample_rate_hz: u32,
        channels: u8,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            is_dir: false,
            duration_ms,
            sample_rate_hz,
            channels,
        }
    }

    pub fn dir(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            is_dir: true,
            duration_ms: 0,
            sample_rate_hz: 0,
            channels: 0,
        }
    }
}

/// Hierarchical Live Kit-Build `SampleBrowser` state (`INV-V3-10`, `WF-04`/`WF-06`).
#[derive(Clone, PartialEq, Debug)]
pub struct SampleBrowserState {
    pub target: SoundTarget,
    pub root: BrowserStorageRoot,
    pub current_path: String,
    pub breadcrumbs: Vec<String>,
    pub entries: Vec<BrowserEntry>,
    pub cursor: usize,
    pub search_query: String,
    pub sort_order: BrowserSortOrder,
    pub preview_active: bool,
    pub preview_volume: f32,
}

impl Default for SampleBrowserState {
    fn default() -> Self {
        Self {
            target: SoundTarget::default(),
            root: BrowserStorageRoot::Emmc,
            current_path: String::new(),
            breadcrumbs: Vec::new(),
            entries: Vec::new(),
            cursor: 0,
            search_query: String::new(),
            sort_order: BrowserSortOrder::DirsFirst,
            preview_active: false,
            preview_volume: 0.8,
        }
    }
}

impl SampleBrowserState {
    #[inline]
    pub fn selected_entry(&self) -> Option<&BrowserEntry> {
        self.entries.get(self.cursor)
    }

    /// Switches storage root (`INTERNAL` / `USB`) and resets path/breadcrumbs cleanly.
    pub fn set_root(&mut self, root: BrowserStorageRoot) {
        if self.root != root {
            self.root = root;
            self.current_path.clear();
            self.breadcrumbs.clear();
            self.cursor = 0;
        }
    }

    /// Navigates into a validated child directory segment (rejecting traversal/slashes/NUL).
    pub fn enter_directory(&mut self, segment: &str) -> bool {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains('/')
            || segment.contains('\\')
            || segment.contains('\0')
        {
            return false;
        }
        self.breadcrumbs.push(segment.to_owned());
        self.current_path = self.breadcrumbs.join("/");
        self.cursor = 0;
        true
    }

    /// Navigates up one directory level; returns `false` if already at root.
    pub fn navigate_up(&mut self) -> bool {
        if self.breadcrumbs.pop().is_none() {
            return false;
        }
        self.current_path = self.breadcrumbs.join("/");
        self.cursor = 0;
        true
    }

    /// Returns entries filtered by case-insensitive `search_query` and sorted by `sort_order`.
    pub fn filtered_sorted_entries(&self) -> Vec<&BrowserEntry> {
        let query = self.search_query.trim().to_ascii_lowercase();
        let mut items: Vec<&BrowserEntry> = self
            .entries
            .iter()
            .filter(|e| query.is_empty() || e.name.to_ascii_lowercase().contains(&query))
            .collect();

        match self.sort_order {
            BrowserSortOrder::DirsFirst => items.sort_by(|a, b| {
                b.is_dir.cmp(&a.is_dir).then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
            }),
            BrowserSortOrder::NameAsc => items.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
            BrowserSortOrder::NameDesc => items.sort_by(|a, b| {
                b.name
                    .to_ascii_lowercase()
                    .cmp(&a.name.to_ascii_lowercase())
            }),
            BrowserSortOrder::DurationAsc => items.sort_by(|a, b| {
                b.is_dir
                    .cmp(&a.is_dir)
                    .then_with(|| a.duration_ms.cmp(&b.duration_ms))
                    .then_with(|| a.name.cmp(&b.name))
            }),
            BrowserSortOrder::DurationDesc => items.sort_by(|a, b| {
                b.is_dir
                    .cmp(&a.is_dir)
                    .then_with(|| b.duration_ms.cmp(&a.duration_ms))
                    .then_with(|| a.name.cmp(&b.name))
            }),
        }
        items
    }

    /// Scans a jailed filesystem directory under `root_dir/rel_path` (skipping symlinks & hidden
    /// dot-entries), returning subdirectories and audio files (`.wav`, `.aif`, `.aiff`, `.flac`).
    pub fn scan_directory(root_dir: &Path, rel_path: &str) -> Vec<BrowserEntry> {
        let Ok(root_meta) = fs::symlink_metadata(root_dir) else {
            return Vec::new();
        };
        if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
            return Vec::new();
        }
        let mut target = root_dir.to_path_buf();
        if !rel_path.is_empty() {
            for seg in rel_path.split('/') {
                if seg.is_empty()
                    || seg == "."
                    || seg == ".."
                    || seg.contains('\\')
                    || seg.contains('\0')
                {
                    return Vec::new();
                }
                target.push(seg);
                let Ok(meta) = fs::symlink_metadata(&target) else {
                    return Vec::new();
                };
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Vec::new();
                }
            }
        }
        let Ok(read_dir) = fs::read_dir(&target) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry_res in read_dir {
            let Ok(entry) = entry_res else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.contains('\0') {
                continue;
            }
            let Ok(emeta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if emeta.file_type().is_symlink() {
                continue;
            }
            let rel_id = if rel_path.is_empty() {
                name.clone()
            } else {
                format!("{rel_path}/{name}")
            };
            if emeta.is_dir() {
                out.push(BrowserEntry::dir(rel_id, name));
            } else if emeta.is_file() {
                let lower = name.to_ascii_lowercase();
                if lower.ends_with(".wav")
                    || lower.ends_with(".aif")
                    || lower.ends_with(".aiff")
                    || lower.ends_with(".flac")
                {
                    out.push(BrowserEntry::sample(rel_id, name, 0, 44_100, 2));
                }
            }
            if out.len() >= 1_024 {
                break;
            }
        }
        out.sort_by(|a, b| {
            b.is_dir.cmp(&a.is_dir).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
        });
        out
    }
}

// ===========================================================================
// Per-Track & Per-Rack Authoritative Models (`16 × 16 × 16`)
// ===========================================================================

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum MuteMode {
    #[default]
    Sound,
    Steps,
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct TrackSeqSettings {
    pub retrigger_count: u8,
    pub retrigger_speed_idx: u8,
    pub offset: i8,
    pub step_shift_area: u8,
    pub transpose: i8,
    pub step_prob: u8,
    pub step_mute: bool,
}

impl TrackSeqSettings {
    pub const fn new() -> Self {
        Self {
            retrigger_count: 1,
            retrigger_speed_idx: 2,
            offset: 0,
            step_shift_area: 1,
            transpose: 0,
            step_prob: 100,
            step_mute: false,
        }
    }
}

impl Default for TrackSeqSettings {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct SliceSettings {
    pub grid_count: u8,
    pub window_offset: i32,
    pub colour_scheme: u8,
}

impl SliceSettings {
    pub const fn new() -> Self {
        Self {
            grid_count: 16,
            window_offset: 0,
            colour_scheme: 0,
        }
    }
}

impl Default for SliceSettings {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct ScaleAssignConfig {
    pub scale_type: u8,
    pub key_shift: i8,
    pub window_offset: i8,
    pub position: u8,
    pub root_note: u8,
}

impl ScaleAssignConfig {
    pub const fn new() -> Self {
        Self {
            scale_type: 0,
            key_shift: 0,
            window_offset: 0,
            position: 0,
            root_note: 60,
        }
    }
}

impl Default for ScaleAssignConfig {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct PluginInstrumentConfig {
    pub id: String,
    pub name: String,
    pub state: String,
    pub bypass: bool,
    pub preset: String,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum AfsRouteMode {
    #[default]
    Off,
    A,
    B,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum AfsTargetKind {
    #[default]
    Master,
    Rack,
    Track,
}

#[derive(Clone, PartialEq, Debug)]
pub struct AfsSettings {
    pub enabled: bool,
    pub route_mode: u8,
    pub send_mode: u8,
    pub send_track: i8,
    pub target_kind: u8,
    pub target_rack: u8,
}

impl AfsSettings {
    pub const fn new() -> Self {
        Self {
            enabled: false,
            route_mode: 0,
            send_mode: 0,
            send_track: -1,
            target_kind: 0,
            target_rack: 0,
        }
    }
}

impl Default for AfsSettings {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct SampleRef {
    pub id: String,
    pub path: String,
    pub name: String,
}

/// Per-track authoritative state inside `RackModel::tracks` (`16` per Rack = `256` total).
#[derive(Clone, PartialEq, Debug)]
pub struct TrackModel {
    pub name: String,
    pub sample_id: Option<String>,
    pub volume: f32,
    pub pan: f32,
    pub send_a: f32,
    pub send_b: f32,
    pub output_route: OutputRoute,
    pub mute: bool,
    pub solo: bool,
    pub choke_group: u8,
    pub pattern_length: u8,
    pub fx_slots: [FxSlotState; TRACK_FX_SLOT_COUNT],
    pub selected_fx_slot: u8,
    /// Lazy copy-on-write 64-step pattern grids for all 16 patterns (`O(1)` snapshot clone!).
    pub patterns: [Option<Arc<TrackPatternData>>; PATTERN_COUNT],
    /// Up to 64 frame-offset slice markers for Slice/Chop playback.
    pub slice_markers: Vec<usize>,
    /// Up to 256 `(min_i8, max_i8)` PCM waveform overview pairs for Wave Edit / TrackView.
    pub waveform_peaks: Vec<(i8, i8)>,
    pub loop_start: usize,
    pub loop_end: usize,
    pub reverse: bool,
    pub stretch_mode: StretchMode,
    /// Real-time time-stretch ratio (`0.25..=4.0`, default `1.0`).
    pub stretch_ratio: f32,
    /// Detected/user source sample tempo in `BPM * 100` (`2_000..=30_000`, default `12_000`).
    pub source_bpm_x100: u16,
    /// Optional external sidechain key source `(rack_idx, track_idx)` (`0..=15`, `0..=15`).
    pub sidechain_source: Option<(u8, u8)>,
    /// High-quality 16-tap windowed sinc sampler resampler (`false` = Hermite4, `true` = Sinc16).
    pub sampler_sinc16: bool,
    pub adsr: AdsrConfig,
    pub lfo: LfoConfig,
    pub mod_matrix: [ModMatrixSlot; MOD_MATRIX_SLOT_COUNT],
    pub midi_track: MidiTrackConfig,
    pub seq_settings: TrackSeqSettings,
    pub slice_settings: SliceSettings,
    pub pad_scale: ScaleAssignConfig,
    pub midi_scale: ScaleAssignConfig,
    pub send_a_pre_fader: bool,
    pub send_b_pre_fader: bool,
    pub send_channel: u8,
    pub plugin_instrument: Option<PluginInstrumentConfig>,
    pub motion_rec: bool,
    pub mute_mode: MuteMode,
    pub colour: u8,
    pub category: u8,
    pub input_source: u8,
    pub thru_bypass: bool,
    /// Forward-compatible unknown CBOR keys preserved across `.sixteen` load/save (`<= 64`).
    pub unknown_cbor_fields: Vec<(String, CborValue)>,
}

impl TrackModel {
    pub fn new(track_index: usize) -> Self {
        Self {
            name: format!("T{:02}", track_index + 1),
            sample_id: None,
            volume: DEFAULT_VOLUME,
            pan: DEFAULT_PAN,
            send_a: DEFAULT_SEND,
            send_b: DEFAULT_SEND,
            output_route: OutputRoute::Main,
            mute: false,
            solo: false,
            choke_group: 0,
            pattern_length: DEFAULT_PATTERN_LENGTH,
            fx_slots: [FxSlotState::empty(); TRACK_FX_SLOT_COUNT],
            selected_fx_slot: 0,
            patterns: array::from_fn(|_| None),
            slice_markers: Vec::new(),
            waveform_peaks: Vec::new(),
            loop_start: 0,
            loop_end: 0,
            reverse: false,
            stretch_mode: StretchMode::Off,
            stretch_ratio: DEFAULT_STRETCH_RATIO,
            source_bpm_x100: DEFAULT_SOURCE_BPM_X100,
            sidechain_source: None,
            sampler_sinc16: false,
            adsr: AdsrConfig::new(),
            lfo: LfoConfig::new(),
            mod_matrix: [ModMatrixSlot::empty(); MOD_MATRIX_SLOT_COUNT],
            midi_track: MidiTrackConfig::new(track_index),
            seq_settings: TrackSeqSettings::new(),
            slice_settings: SliceSettings::new(),
            pad_scale: ScaleAssignConfig::new(),
            midi_scale: ScaleAssignConfig::new(),
            send_a_pre_fader: false,
            send_b_pre_fader: false,
            send_channel: 0,
            plugin_instrument: None,
            motion_rec: false,
            mute_mode: MuteMode::Sound,
            colour: 0,
            category: 0,
            input_source: 0,
            thru_bypass: false,
            unknown_cbor_fields: Vec::new(),
        }
    }

    /// Returns the stored pattern for `pattern_idx` (`0..=15`) if allocated.
    #[inline]
    pub fn pattern(&self, pattern_idx: u8) -> Option<&TrackPatternData> {
        let idx = usize::from(pattern_idx.min(MAX_PATTERN_INDEX));
        self.patterns[idx].as_deref()
    }

    /// Returns the stored pattern for `pattern_idx` or a shared zero-alloc empty pattern.
    #[inline]
    pub fn pattern_or_default(&self, pattern_idx: u8) -> &TrackPatternData {
        self.pattern(pattern_idx).unwrap_or(&EMPTY_TRACK_PATTERN)
    }

    /// Lazily allocates (or Copy-on-Write clones) the pattern grid for `pattern_idx`.
    #[inline]
    pub fn pattern_mut(&mut self, pattern_idx: u8) -> &mut TrackPatternData {
        let idx = usize::from(pattern_idx.min(MAX_PATTERN_INDEX));
        let arc = self.patterns[idx].get_or_insert_with(|| Arc::new(TrackPatternData::new()));
        Arc::make_mut(arc)
    }

    /// Clears `pattern_idx` back to an unallocated empty pattern.
    #[inline]
    pub fn clear_pattern(&mut self, pattern_idx: u8) {
        let idx = usize::from(pattern_idx.min(MAX_PATTERN_INDEX));
        self.patterns[idx] = None;
    }

    /// Returns `volume` scaled to legacy M0 milli-units (`0..=2000`).
    #[inline]
    pub fn gain_milli(&self) -> u16 {
        let clamped = finite_clamp(self.volume, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
        (clamped * 1_000.0).round() as u16
    }

    /// Sets `volume` from M0 milli-units (`0..=2000`).
    #[inline]
    pub fn set_gain_milli(&mut self, gain_milli: u16) {
        let clamped = gain_milli.min(2_000);
        self.volume = (clamped as f32) / 1_000.0;
    }
}

/// Per-rack authoritative state inside `AppModel` (`16` concurrent Racks `R01..R16`).
#[derive(Clone, PartialEq, Debug)]
pub struct RackModel {
    pub name: String,
    pub volume: f32,
    pub mute: bool,
    pub solo: bool,
    pub active_pattern: u8,
    pub queued_pattern: Option<u8>,
    pub fx_slots: [FxSlotState; RACK_FX_SLOT_COUNT],
    pub tracks: [TrackModel; TRACK_COUNT],
    pub pan: f32,
    pub send_a: f32,
    pub send_b: f32,
    pub send_a_pre_fader: bool,
    pub send_b_pre_fader: bool,
    pub output_assign: u8,
    pub launch_quantize: u8,
    pub launch_mode: u8,
    pub colour: u8,
    /// Forward-compatible unknown CBOR keys preserved across `.sixteen` load/save (`<= 64`).
    pub unknown_cbor_fields: Vec<(String, CborValue)>,
}

impl RackModel {
    pub fn new(rack_index: usize) -> Self {
        Self {
            name: format!("R{:02}", rack_index + 1),
            volume: DEFAULT_VOLUME,
            mute: false,
            solo: false,
            active_pattern: 0,
            queued_pattern: None,
            fx_slots: [FxSlotState::empty(); RACK_FX_SLOT_COUNT],
            tracks: array::from_fn(TrackModel::new),
            pan: DEFAULT_PAN,
            send_a: DEFAULT_SEND,
            send_b: DEFAULT_SEND,
            send_a_pre_fader: false,
            send_b_pre_fader: false,
            output_assign: 0,
            launch_quantize: 0,
            launch_mode: 0,
            colour: 0,
            unknown_cbor_fields: Vec::new(),
        }
    }
}

/// Global Send A (`3` slots), Send B (`3` slots), and Master (`4` slots) bus state.
#[derive(Clone, PartialEq, Debug)]
pub struct GlobalBusesModel {
    pub send_a_return: f32,
    pub send_a_fx: [FxSlotState; SEND_FX_SLOT_COUNT],
    pub send_b_return: f32,
    pub send_b_fx: [FxSlotState; SEND_FX_SLOT_COUNT],
    pub master_volume: f32,
    pub master_fx: [FxSlotState; MASTER_FX_SLOT_COUNT],
}

impl GlobalBusesModel {
    pub const fn new() -> Self {
        Self {
            send_a_return: DEFAULT_VOLUME,
            send_a_fx: [FxSlotState::empty(); SEND_FX_SLOT_COUNT],
            send_b_return: DEFAULT_VOLUME,
            send_b_fx: [FxSlotState::empty(); SEND_FX_SLOT_COUNT],
            master_volume: DEFAULT_VOLUME,
            master_fx: [FxSlotState::empty(); MASTER_FX_SLOT_COUNT],
        }
    }
}

impl Default for GlobalBusesModel {
    fn default() -> Self {
        Self::new()
    }
}

/// 2-Level Mixer view selector (`WF-05` / `WF-12`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum MixerLevel {
    #[default]
    Racks1To16,
    RackTracks(RackId),
}

/// 3-Scope Pattern Launch selector (`WF-08` / `WF-10`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum PatternLaunchScope {
    #[default]
    All,
    Rack,
    Track,
}

impl PatternLaunchScope {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Rack => "rack",
            Self::Track => "track",
        }
    }

    #[inline]
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "all" => Some(Self::All),
            "rack" => Some(Self::Rack),
            "track" => Some(Self::Track),
            _ => None,
        }
    }
}

/// Atomic Arm Mute Latch staging buffer (`WF-11`, `INV-V3-14`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct ArmMuteLatchState {
    pub armed: bool,
    pub staged_rack_toggle_mask: u16,
    pub staged_track_toggle_masks: [u16; RACK_COUNT],
}

impl ArmMuteLatchState {
    #[inline]
    pub const fn is_armed(&self) -> bool {
        self.armed
    }

    #[inline]
    pub fn has_staged(&self) -> bool {
        self.staged_rack_toggle_mask != 0 || self.staged_track_toggle_masks.iter().any(|&m| m != 0)
    }

    #[inline]
    pub const fn is_rack_staged(&self, rack: RackId) -> bool {
        (self.staged_rack_toggle_mask & (1u16 << rack.index())) != 0
    }

    #[inline]
    pub const fn is_track_staged(&self, rack: RackId, track: TrackId) -> bool {
        (self.staged_track_toggle_masks[rack.index()] & (1u16 << track.index())) != 0
    }

    #[inline]
    pub fn clear(&mut self) {
        self.armed = false;
        self.staged_rack_toggle_mask = 0;
        self.staged_track_toggle_masks = [0; RACK_COUNT];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finite_clamp_sanitizes_nan_and_infinities() {
        assert_eq!(finite_clamp(f32::NAN, 0.0, 2.0, 1.0), 1.0);
        assert_eq!(finite_clamp(f32::INFINITY, 0.0, 2.0, 1.0), 1.0);
        assert_eq!(finite_clamp(f32::NEG_INFINITY, -1.0, 1.0, 0.0), 0.0);
        assert_eq!(finite_clamp(-5.0, -1.0, 1.0, 0.0), -1.0);
        assert_eq!(finite_clamp(5.0, -1.0, 1.0, 0.0), 1.0);
        assert_eq!(finite_clamp(0.75, 0.0, 2.0, 1.0), 0.75);
    }

    #[test]
    fn gain_milli_roundtrips_exactly_across_full_0_to_2000_range() {
        let mut t = TrackModel::new(0);
        for gm in 0..=2_000u16 {
            t.set_gain_milli(gm);
            assert_eq!(t.gain_milli(), gm);
        }
    }

    #[test]
    fn fx_slot_target_breadcrumbs_and_bounds_match_spec() {
        let trk = FxSlotTarget::Track {
            rack: RackId::from_const(1),
            track: TrackId::from_const(3),
            slot: 1,
        };
        assert!(trk.is_valid_slot());
        assert_eq!(trk.breadcrumb(), "R02·T04·FX2");

        let bad_trk = FxSlotTarget::Track {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            slot: 3,
        };
        assert!(!bad_trk.is_valid_slot());

        let rack = FxSlotTarget::Rack {
            rack: RackId::from_const(15),
            slot: 2,
        };
        assert!(rack.is_valid_slot());
        assert_eq!(rack.breadcrumb(), "R16·RACK·FX3");

        let send_a = FxSlotTarget::SendA { slot: 0 };
        assert_eq!(send_a.breadcrumb(), "SEND A·FX1");
        let send_b = FxSlotTarget::SendB { slot: 2 };
        assert_eq!(send_b.breadcrumb(), "SEND B·FX3");
        let master = FxSlotTarget::Master { slot: 3 };
        assert!(master.is_valid_slot());
        assert_eq!(master.breadcrumb(), "MASTER·FX4");
        assert!(!FxSlotTarget::Master { slot: 4 }.is_valid_slot());
    }

    #[test]
    fn builtin_fx_catalog_is_honest_21_real_dsp_entries_with_stable_index_0_filters() {
        assert_eq!(BUILTIN_FX_CATALOG.len(), 21);

        let all = filter_builtin_fx_catalog(FxPickerTab::All, FxCategoryChip::All);
        assert_eq!(all.len(), 21);

        // Verify newly exposed honest DSP engines are present in catalog.
        assert!(BUILTIN_FX_CATALOG
            .iter()
            .any(|e| e.id == FxDescriptorId::STOCK_BEAT_REPEAT));
        assert!(BUILTIN_FX_CATALOG
            .iter()
            .any(|e| e.id == FxDescriptorId::STOCK_VINTAGE_PITCH));
        assert!(BUILTIN_FX_CATALOG
            .iter()
            .any(|e| e.id == FxDescriptorId::STOCK_AUTO_FILTER));
        assert!(BUILTIN_FX_CATALOG
            .iter()
            .any(|e| e.id == FxDescriptorId::STOCK_UTILITY));
        assert!(BUILTIN_FX_CATALOG
            .iter()
            .any(|e| e.id == FxDescriptorId::STOCK_TAPE_DELAY));

        // Verify zero fake/mismapped aliases are advertised in BUILTIN_FX_CATALOG.
        for forbidden in [
            FxDescriptorId::STOCK_RING_MOD,
            FxDescriptorId::STOCK_TREMOLO,
            FxDescriptorId::STOCK_ISOLATOR,
            FxDescriptorId::STOCK_LOFI_VINYL,
            FxDescriptorId::STOCK_TRANSIENT_SHAPER,
            FxDescriptorId::STOCK_MULTIBAND_COMP,
            FxDescriptorId::STOCK_SHIMMER_REVERB,
            FxDescriptorId::STOCK_FORMANT_FILTER,
            FxDescriptorId::STOCK_MID_SIDE_EQ,
            FxDescriptorId::STUDIO_FORMANT_FILTER,
        ] {
            assert!(
                !BUILTIN_FX_CATALOG.iter().any(|e| e.id == forbidden),
                "fake alias {forbidden:?} must not appear in BUILTIN_FX_CATALOG"
            );
        }

        let stock_delay = filter_builtin_fx_catalog(FxPickerTab::Stock, FxCategoryChip::Delay);
        assert_eq!(
            stock_delay.first().map(|e| e.id),
            Some(FxDescriptorId::STOCK_DELAY)
        );

        let studio_delay = filter_builtin_fx_catalog(FxPickerTab::Studio, FxCategoryChip::Delay);
        assert_eq!(
            studio_delay.first().map(|e| e.id),
            Some(FxDescriptorId::STUDIO_MULTI_DELAY)
        );

        let plugins = filter_builtin_fx_catalog(FxPickerTab::Plugin, FxCategoryChip::All);
        assert!(plugins.is_empty());

        // FxSlotState tempo_sync & tape_mode round-trip via FxSlotUndoBits.
        let mut slot = FxSlotState::with_descriptor(FxDescriptorId::STOCK_TAPE_DELAY);
        assert!(slot.tape_mode);
        assert!(!slot.tempo_sync);
        slot.tempo_sync = true;
        let round = FxSlotState::from_undo_bits(slot.to_undo_bits());
        assert_eq!(round, slot);

        // TrackModel real stretch/sidechain/sinc16 defaults.
        let trk = TrackModel::new(0);
        assert_eq!(trk.stretch_ratio, DEFAULT_STRETCH_RATIO);
        assert_eq!(trk.source_bpm_x100, DEFAULT_SOURCE_BPM_X100);
        assert_eq!(trk.sidechain_source, None);
        assert!(!trk.sampler_sinc16);
        assert!(trk.unknown_cbor_fields.is_empty());
    }

    #[test]
    fn euclidean_pattern_and_hierarchical_sample_browser_work_cleanly() {
        let mut pat = TrackPatternData::new();
        pat.apply_euclidean(5, 16, 0, 110);
        assert_eq!(pat.length, 16);
        assert_eq!(pat.active_step_count(), 5);

        let mut browser = SampleBrowserState::default();
        assert!(browser.enter_directory("Drums"));
        assert!(browser.enter_directory("909"));
        assert!(!browser.enter_directory("../escape"));
        assert_eq!(browser.current_path, "Drums/909");
        assert_eq!(browser.breadcrumbs, vec!["Drums", "909"]);
        assert!(browser.navigate_up());
        assert_eq!(browser.current_path, "Drums");
        assert!(browser.navigate_up());
        assert_eq!(browser.current_path, "");
        assert!(!browser.navigate_up());
    }
}
