//! `armhf` CLAP plugin catalog, per-slot opaque state, missing-plugin placeholder,
//! and quarantine state (`PRD §8.4`, `INV-V3-17`, `WF-13`).

use crate::hash::crc32c;
use crate::project::{
    finite_clamp, FxCatalogEntry, FxCategoryChip, FxDescriptorId, FxPickerTab, DEFAULT_FX_PARAM,
};

pub const CLAP_REMOTE_CONTROL_COUNT: usize = 6;
pub const CLAP_REMOTE_CONTROLS_PER_PAGE: usize = 8;
pub const MAX_CLAP_CATALOG_ENTRIES: usize = 256;

/// Maps a physical knob index to a CLAP remote-control slot.
///
/// Without shift, knobs `0..=5` map to slots `0..=5`.
/// With shift held, knobs `0..=2` would map to slots `6..=8`, which are out of
/// bounds for `CLAP_REMOTE_CONTROL_COUNT == 6`, so they return `None`.
/// Out-of-range combinations return `None`.
#[inline]
pub fn remote_control_slot_for(knob_index: usize, shift_held: bool) -> Option<usize> {
    let slot = if shift_held {
        match knob_index {
            0 => Some(6),
            1 => Some(7),
            2 => Some(8),
            _ => None,
        }
    } else {
        match knob_index {
            0..=6 => Some(knob_index),
            _ => None,
        }
    }?;
    if slot < CLAP_REMOTE_CONTROL_COUNT {
        Some(slot)
    } else {
        None
    }
}
/// Threat Model §3.1 hard ceiling for a single `.clapstate` opaque blob (`16 MiB`).
pub const MAX_CLAP_OPAQUE_STATE_BYTES: usize = 16 * 1024 * 1024;
/// Inline CBOR persistence ceiling inside `project.cbor` (`64 KiB` per slot).
/// Larger opaque blobs spill losslessly to bundle-internal `plugins/<sha256>.clapstate`.
pub const MAX_CLAP_INLINE_CBOR_STATE_BYTES: usize = 64 * 1024;

/// Classification of a discovered `armhf` CLAP plugin (`WF-13`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ClapPluginKind {
    Instrument,
    #[default]
    Effect,
}

impl ClapPluginKind {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Instrument => "instrument",
            Self::Effect => "effect",
        }
    }

    #[inline]
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "instrument" => Some(Self::Instrument),
            "effect" => Some(Self::Effect),
            _ => None,
        }
    }
}

/// Discovered `armhf` CLAP plugin descriptor surfaced in `FxPickerSheet [PLUGIN]` & `Utility -> PLUGINS`.
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct ClapPluginDescriptor {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub kind: ClapPluginKind,
    pub abi_verified: bool,
    pub remote_controls: [String; CLAP_REMOTE_CONTROL_COUNT],
}

impl ClapPluginDescriptor {
    /// Computes the stable plugin `FxDescriptorId` (`>= FxDescriptorId::PLUGIN_ID_BASE`)
    /// derived deterministically from `self.id`.
    #[inline]
    pub fn descriptor_id(&self) -> FxDescriptorId {
        clap_descriptor_id(&self.id)
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.len() <= 128
            && !self.id.contains('\0')
            && !self.name.is_empty()
            && self.name.len() <= 128
            && !self.name.contains('\0')
            && self.vendor.len() <= 128
            && !self.vendor.contains('\0')
    }
}

/// Deterministic `FxDescriptorId` (`>= 0x1000_0000`) derived from a CLAP plugin ID string.
#[inline]
pub fn clap_descriptor_id(plugin_id: &str) -> FxDescriptorId {
    let hash = crc32c(plugin_id.as_bytes()) & 0x0FFF_FFFF;
    FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE | hash)
}

/// Per-slot CLAP plugin state preserving opaque `clap.state` bytes even when a plugin
/// is missing on disk or quarantined (`INV-V3-17`, `WF-13`).
#[derive(Clone, PartialEq, Debug)]
pub struct ClapSlotRecord {
    pub plugin_id: String,
    pub opaque_state: Vec<u8>,
    pub missing: bool,
    pub quarantined: bool,
    pub auto_bypassed: bool,
    pub remote_values: [f32; CLAP_REMOTE_CONTROL_COUNT],
}

impl ClapSlotRecord {
    pub fn new(plugin_id: impl Into<String>, opaque_state: Vec<u8>, missing: bool) -> Self {
        Self {
            plugin_id: plugin_id.into(),
            opaque_state,
            missing,
            quarantined: false,
            auto_bypassed: missing,
            remote_values: [DEFAULT_FX_PARAM; CLAP_REMOTE_CONTROL_COUNT],
        }
    }

    #[inline]
    pub fn sanitize_remote_values(values: [f32; CLAP_REMOTE_CONTROL_COUNT]) -> [f32; 6] {
        let mut out = [DEFAULT_FX_PARAM; CLAP_REMOTE_CONTROL_COUNT];
        for (dst, &val) in out.iter_mut().zip(values.iter()) {
            *dst = finite_clamp(val, 0.0, 1.0, DEFAULT_FX_PARAM);
        }
        out
    }
}

/// Unified catalog entry surfaced by `FxPickerSheet` across `[ALL | STOCK | STUDIO | PLUGIN]`.
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct FxPickerCatalogEntry {
    pub id: FxDescriptorId,
    pub name: String,
    pub source: FxPickerTab,
    pub category: FxCategoryChip,
    pub plugin_id: Option<String>,
    pub plugin_kind: Option<ClapPluginKind>,
    pub abi_verified: bool,
}

impl From<FxCatalogEntry> for FxPickerCatalogEntry {
    fn from(entry: FxCatalogEntry) -> Self {
        Self {
            id: entry.id,
            name: entry.name.to_owned(),
            source: entry.source,
            category: entry.category,
            plugin_id: None,
            plugin_kind: None,
            abi_verified: true,
        }
    }
}

impl From<&ClapPluginDescriptor> for FxPickerCatalogEntry {
    fn from(desc: &ClapPluginDescriptor) -> Self {
        Self {
            id: desc.descriptor_id(),
            name: desc.name.clone(),
            source: FxPickerTab::Plugin,
            category: FxCategoryChip::Utility,
            plugin_id: Some(desc.id.clone()),
            plugin_kind: Some(desc.kind),
            abi_verified: desc.abi_verified,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clap_descriptor_id_is_deterministic_and_in_plugin_range() {
        let id_a = clap_descriptor_id("org.sp16.synth.acid");
        let id_b = clap_descriptor_id("org.sp16.synth.acid");
        let id_c = clap_descriptor_id("org.sp16.fx.tape");
        assert_eq!(id_a, id_b);
        assert_ne!(id_a, id_c);
        assert!(id_a.is_plugin());
        assert!(id_c.is_plugin());
    }

    #[test]
    fn clap_slot_record_auto_bypasses_missing_placeholder() {
        let rec = ClapSlotRecord::new("org.example.missing", vec![1, 2, 3, 4], true);
        assert!(rec.missing);
        assert!(rec.auto_bypassed);
        assert!(!rec.quarantined);
        assert_eq!(rec.opaque_state, vec![1, 2, 3, 4]);
    }

    #[test]
    fn remote_control_slot_for_unshifted_maps_within_remote_control_count() {
        for knob in 0..CLAP_REMOTE_CONTROL_COUNT {
            assert_eq!(remote_control_slot_for(knob, false), Some(knob));
        }
        assert_eq!(remote_control_slot_for(6, false), None);
        assert_eq!(remote_control_slot_for(7, false), None);
        assert_eq!(remote_control_slot_for(usize::MAX, false), None);
    }

    #[test]
    fn remote_control_slot_for_never_returns_out_of_bounds_slot() {
        for knob in 0..=8usize {
            assert_eq!(remote_control_slot_for(knob, true), None);
        }
        assert_eq!(remote_control_slot_for(0, true), None);
        assert_eq!(remote_control_slot_for(1, true), None);
        assert_eq!(remote_control_slot_for(2, true), None);
        assert_eq!(remote_control_slot_for(usize::MAX, true), None);
    }

    #[test]
    fn remote_controls_per_page_constant_is_8() {
        assert_eq!(CLAP_REMOTE_CONTROLS_PER_PAGE, 8);
        assert_eq!(CLAP_REMOTE_CONTROL_COUNT, 6);
    }
}
