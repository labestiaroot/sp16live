//! Arranger `4×4` visual rack mask domain state (`INV-V3-11`, `WF-14`).
//!
//! Each `ArrangerSection` stores which of the `16` concurrent Racks (`R01..R16`)
//! are enabled via `rack_mask: u16` (rendered exclusively as a visual `4×4` tile
//! picker in UI — never raw hex/decimal bitmasks), per-rack pattern assignments
//! `rack_patterns: [u8; 16]`, section bar length `bars: u8`, and optional BPM
//! override `tempo_override_x100`.

use sp16_core::{RackId, RACK_COUNT};

use crate::project::MAX_PATTERN_INDEX;
use crate::{MAX_BPM_X100, MIN_BPM_X100};

pub const MAX_ARRANGER_SECTIONS: usize = 999;
pub const MIN_SECTION_BARS: u8 = 1;
pub const MAX_SECTION_BARS: u8 = 99;
pub const DEFAULT_SECTION_BARS: u8 = 4;

/// Single section (row) in the Song Arranger (`PRD §3.1, §7.8`, `INV-V3-11`).
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ArrangerSection {
    pub name: String,
    pub bars: u8,
    pub repeat_count: u8,
    pub rack_mask: u16,
    pub rack_patterns: [u8; RACK_COUNT],
    pub tempo_override_x100: Option<u32>,
}

impl ArrangerSection {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            bars: DEFAULT_SECTION_BARS,
            repeat_count: 1,
            rack_mask: 0,
            rack_patterns: [0; RACK_COUNT],
            tempo_override_x100: None,
        }
    }

    #[inline]
    pub const fn is_rack_enabled(&self, rack: RackId) -> bool {
        (self.rack_mask & (1u16 << rack.index())) != 0
    }

    #[inline]
    pub fn set_rack_enabled(&mut self, rack: RackId, enabled: bool) {
        let bit = 1u16 << rack.index();
        if enabled {
            self.rack_mask |= bit;
        } else {
            self.rack_mask &= !bit;
        }
    }

    #[inline]
    pub fn toggle_rack(&mut self, rack: RackId) {
        self.rack_mask ^= 1u16 << rack.index();
    }

    #[inline]
    pub const fn enabled_rack_count(&self) -> u32 {
        self.rack_mask.count_ones()
    }

    #[inline]
    pub fn set_rack_pattern(&mut self, rack: RackId, pattern: u8) {
        self.rack_patterns[rack.index()] = pattern.min(MAX_PATTERN_INDEX);
    }

    #[inline]
    pub const fn rack_pattern(&self, rack: RackId) -> u8 {
        self.rack_patterns[rack.index()]
    }

    #[inline]
    pub const fn clamp_bars(bars: u8) -> u8 {
        if bars < MIN_SECTION_BARS {
            MIN_SECTION_BARS
        } else if bars > MAX_SECTION_BARS {
            MAX_SECTION_BARS
        } else {
            bars
        }
    }

    #[inline]
    pub const fn clamp_tempo_override(bpm_x100: u32) -> u32 {
        let min = MIN_BPM_X100 as u32;
        let max = MAX_BPM_X100 as u32;
        if bpm_x100 < min {
            min
        } else if bpm_x100 > max {
            max
        } else {
            bpm_x100
        }
    }
}

/// Authoritative Song Arranger state (`INV-V3-11`, `WF-14`).
#[derive(Clone, Eq, PartialEq, Debug, Default)]
pub struct ArrangerState {
    pub sections: Vec<ArrangerSection>,
    pub active_section: usize,
    pub playing_song: bool,
}

impl ArrangerState {
    pub const fn new() -> Self {
        Self {
            sections: Vec::new(),
            active_section: 0,
            playing_song: false,
        }
    }

    #[inline]
    pub fn active(&self) -> Option<&ArrangerSection> {
        self.sections.get(self.active_section)
    }

    #[inline]
    pub fn active_mut(&mut self) -> Option<&mut ArrangerSection> {
        self.sections.get_mut(self.active_section)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arranger_section_rack_mask_and_clamping_work_deterministically() {
        let mut sec = ArrangerSection::new("INTRO");
        let r0 = RackId::from_const(0);
        let r15 = RackId::from_const(15);

        assert_eq!(sec.bars, DEFAULT_SECTION_BARS);
        assert_eq!(sec.rack_mask, 0);
        assert!(!sec.is_rack_enabled(r0));

        sec.toggle_rack(r0);
        sec.toggle_rack(r15);
        assert!(sec.is_rack_enabled(r0));
        assert!(sec.is_rack_enabled(r15));
        assert_eq!(sec.enabled_rack_count(), 2);

        sec.set_rack_pattern(r15, 99);
        assert_eq!(sec.rack_pattern(r15), MAX_PATTERN_INDEX);

        assert_eq!(ArrangerSection::clamp_bars(0), MIN_SECTION_BARS);
        assert_eq!(ArrangerSection::clamp_bars(255), MAX_SECTION_BARS);
        assert_eq!(
            ArrangerSection::clamp_tempo_override(500),
            MIN_BPM_X100 as u32
        );
        assert_eq!(
            ArrangerSection::clamp_tempo_override(99_999),
            MAX_BPM_X100 as u32
        );
    }
}
