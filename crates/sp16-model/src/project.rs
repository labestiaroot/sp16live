//! Canonical `16×16×16` SP16:LIVE v3 domain model types (`PRD §3, §4, §7`).
//!
//! Covers:
//! - Full `16` Racks × `16` Tracks state (`RackModel`, `TrackModel`, `OutputRoute`).
//! - Independent 3-slot Track/Rack/Send FX & 4-slot Master FX (`FxSlotState`,
//!   `FxSlotTarget`, `FxDescriptorId`, `FxPickerSheetState`).
//! - Live Kit-Build `SampleBrowserState` (`SoundTarget`, `BrowserEntry`).
//! - 2-Level Mixer (`MixerLevel`), 3-Scope Pattern Launch (`PatternLaunchScope`),
//!   and Atomic Arm Mute Latch (`ArmMuteLatchState`).

use core::array;

use sp16_core::{FxSlotId, RackId, SendBusId, TrackId, PATTERN_COUNT, RACK_COUNT, TRACK_COUNT};

pub const TRACK_FX_SLOT_COUNT: usize = 3;
pub const RACK_FX_SLOT_COUNT: usize = 3;
pub const SEND_FX_SLOT_COUNT: usize = 3;
pub const MASTER_FX_SLOT_COUNT: usize = 4;
pub const FX_PARAM_COUNT: usize = 6;

pub const MIN_PATTERN_LENGTH: u8 = 1;
pub const MAX_PATTERN_LENGTH: u8 = 64;
pub const DEFAULT_PATTERN_LENGTH: u8 = 16;
pub const MAX_PATTERN_INDEX: u8 = (PATTERN_COUNT as u8) - 1;
pub const MAX_CHOKE_GROUP: u8 = 8;

pub const MIN_VOLUME: f32 = 0.0;
pub const MAX_VOLUME: f32 = 2.0;
pub const DEFAULT_VOLUME: f32 = 1.0;
pub const MIN_PAN: f32 = -1.0;
pub const MAX_PAN: f32 = 1.0;
pub const DEFAULT_PAN: f32 = 0.0;
pub const MIN_SEND: f32 = 0.0;
pub const MAX_SEND: f32 = 1.0;
pub const DEFAULT_SEND: f32 = 0.0;
pub const DEFAULT_FX_PARAM: f32 = 0.5;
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

/// Stable identifier for any built-in Stock/Studio FX or discovered CLAP FX plugin.
#[repr(transparent)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct FxDescriptorId(pub u32);

impl FxDescriptorId {
    // Stock FX (M1 built-in DSP catalog: 0x0000_0001..=0x0000_00FF)
    pub const STOCK_FILTER: Self = Self(1);
    pub const STOCK_DELAY: Self = Self(2);
    pub const STOCK_REVERB: Self = Self(3);
    pub const STOCK_DRIVE: Self = Self(4);
    pub const STOCK_BITCRUSHER: Self = Self(5);
    pub const STOCK_CHORUS: Self = Self(6);
    pub const STOCK_STEREO_WIDTH: Self = Self(7);

    // Studio FX (0x0000_0100..=0x0000_01FF)
    pub const STUDIO_EQ: Self = Self(0x0101);
    pub const STUDIO_COMP: Self = Self(0x0102);
    pub const STUDIO_MULTI_DELAY: Self = Self(0x0103);
    pub const STUDIO_REVERB: Self = Self(0x0104);
    pub const STUDIO_MULTI_REVERB: Self = Self::STUDIO_REVERB;
    pub const STUDIO_SATURATOR: Self = Self(0x0105);
    pub const STUDIO_LIMITER: Self = Self(0x0106);
    pub const STUDIO_DUCKER: Self = Self(0x0107);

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

pub const BUILTIN_FX_CATALOG: &[FxCatalogEntry] = &[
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
];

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
}

/// Independent FX slot state (Track `FX1..3`, Rack `FX1..3`, Send A/B `FX1..3`, Master `FX1..4`).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct FxSlotState {
    pub descriptor: Option<FxDescriptorId>,
    pub bypassed: bool,
    pub params: [f32; FX_PARAM_COUNT],
}

impl FxSlotState {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            descriptor: None,
            bypassed: false,
            params: [DEFAULT_FX_PARAM; FX_PARAM_COUNT],
        }
    }

    #[inline]
    pub const fn with_descriptor(id: FxDescriptorId) -> Self {
        Self {
            descriptor: Some(id),
            bypassed: false,
            params: [DEFAULT_FX_PARAM; FX_PARAM_COUNT],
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

/// Live Kit-Build `SampleBrowser` state (`INV-V3-10`, `WF-04`/`WF-06`).
#[derive(Clone, Eq, PartialEq, Debug, Default)]
pub struct SampleBrowserState {
    pub target: SoundTarget,
    pub entries: Vec<BrowserEntry>,
    pub cursor: usize,
    pub preview_active: bool,
}

impl SampleBrowserState {
    #[inline]
    pub fn selected_entry(&self) -> Option<&BrowserEntry> {
        self.entries.get(self.cursor)
    }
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
        }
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
    fn builtin_fx_catalog_filters_by_tab_and_category() {
        let all = filter_builtin_fx_catalog(FxPickerTab::All, FxCategoryChip::All);
        assert_eq!(all.len(), BUILTIN_FX_CATALOG.len());

        let stock_drive = filter_builtin_fx_catalog(FxPickerTab::Stock, FxCategoryChip::Drive);
        assert_eq!(stock_drive.len(), 2);
        assert!(stock_drive
            .iter()
            .all(|e| e.source == FxPickerTab::Stock && e.category == FxCategoryChip::Drive));

        let studio_dyn = filter_builtin_fx_catalog(FxPickerTab::Studio, FxCategoryChip::Dynamics);
        assert_eq!(studio_dyn.len(), 2);

        let plugins = filter_builtin_fx_catalog(FxPickerTab::Plugin, FxCategoryChip::All);
        assert!(plugins.is_empty());
    }
}
