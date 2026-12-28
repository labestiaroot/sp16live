use sp16_core::{PatternId, RackId, RACK_COUNT};

use crate::grid::{clamp_bpm_x100, DEFAULT_BPM_X100};

/// Maximum number of fixed-capacity Song Arranger sections in the RT engine.
pub const MAX_ARRANGER_RT_SECTIONS: usize = 64;
pub const MIN_SECTION_BARS: u8 = 1;
pub const MAX_SECTION_BARS: u8 = 99;
pub const DEFAULT_SECTION_BARS: u8 = 4;
pub const MIN_SECTION_REPEATS: u8 = 1;
pub const MAX_SECTION_REPEATS: u8 = 99;
pub const DEFAULT_SECTION_REPEATS: u8 = 1;

#[inline]
pub const fn clamp_section_bars(bars: u8) -> u8 {
    if bars < MIN_SECTION_BARS {
        MIN_SECTION_BARS
    } else if bars > MAX_SECTION_BARS {
        MAX_SECTION_BARS
    } else {
        bars
    }
}

#[inline]
pub const fn clamp_section_repeats(repeats: u8) -> u8 {
    if repeats < MIN_SECTION_REPEATS {
        MIN_SECTION_REPEATS
    } else if repeats > MAX_SECTION_REPEATS {
        MAX_SECTION_REPEATS
    } else {
        repeats
    }
}

#[inline]
pub const fn clamp_bpm_override(bpm_x100: u16) -> u16 {
    clamp_bpm_x100(bpm_x100 as u32) as u16
}

/// Fixed-size RT Song Arranger section descriptor (`#![no_std]`, zero heap allocations).
///
/// - `active_racks_mask`: bit `r` = `1` means Rack `r` (`0..15`) is enabled/unmuted during this section.
/// - `rack_patterns[r]`: pattern index (`0..=15`) launched on Rack `r` when entering this section.
/// - `bpm_override`: optional BPM override in hundredths of a BPM (`2_000..=30_000`, e.g. `12_000` = 120.00 BPM).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ArrangerRtSection {
    pub bars: u8,
    pub repeat_count: u8,
    pub active_racks_mask: u16,
    pub rack_patterns: [u8; RACK_COUNT],
    pub bpm_override: Option<u16>,
}

impl ArrangerRtSection {
    #[inline]
    pub const fn new() -> Self {
        Self {
            bars: DEFAULT_SECTION_BARS,
            repeat_count: DEFAULT_SECTION_REPEATS,
            active_racks_mask: 0xFFFF,
            rack_patterns: [0; RACK_COUNT],
            bpm_override: None,
        }
    }

    #[inline]
    pub const fn with_config(
        bars: u8,
        repeat_count: u8,
        active_racks_mask: u16,
        rack_patterns: [u8; RACK_COUNT],
        bpm_override: Option<u16>,
    ) -> Self {
        let mut sanitized_patterns = [0u8; RACK_COUNT];
        let mut r = 0usize;
        while r < RACK_COUNT {
            sanitized_patterns[r] = if rack_patterns[r] > PatternId::MAX {
                PatternId::MAX
            } else {
                rack_patterns[r]
            };
            r += 1;
        }
        let ov = match bpm_override {
            Some(bpm) => Some(clamp_bpm_override(bpm)),
            None => None,
        };
        Self {
            bars: clamp_section_bars(bars),
            repeat_count: clamp_section_repeats(repeat_count),
            active_racks_mask,
            rack_patterns: sanitized_patterns,
            bpm_override: ov,
        }
    }

    #[inline]
    pub const fn clamped_bars(&self) -> u8 {
        clamp_section_bars(self.bars)
    }

    #[inline]
    pub const fn clamped_repeat_count(&self) -> u8 {
        clamp_section_repeats(self.repeat_count)
    }

    #[inline]
    pub const fn sanitized(&self) -> Self {
        Self::with_config(
            self.bars,
            self.repeat_count,
            self.active_racks_mask,
            self.rack_patterns,
            self.bpm_override,
        )
    }

    #[inline]
    pub const fn is_rack_active(&self, rack: RackId) -> bool {
        ((self.active_racks_mask >> rack.index()) & 1) != 0
    }

    #[inline]
    pub const fn set_rack_active(&mut self, rack: RackId, active: bool) {
        let bit = 1u16 << rack.index();
        if active {
            self.active_racks_mask |= bit;
        } else {
            self.active_racks_mask &= !bit;
        }
    }

    #[inline]
    pub const fn set_rack_pattern(&mut self, rack: RackId, pattern: PatternId) {
        self.rack_patterns[rack.index()] = pattern.get();
    }

    #[inline]
    pub const fn rack_pattern(&self, rack: RackId) -> PatternId {
        PatternId::clamped(self.rack_patterns[rack.index()])
    }

    #[inline]
    pub const fn total_bars(&self) -> u16 {
        (self.clamped_bars() as u16) * (self.clamped_repeat_count() as u16)
    }
}

impl Default for ArrangerRtSection {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// Deterministic state restored when Song Mode stops (prevents legacy Bug #4 rack silencing).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ArrangerStopRestore {
    /// Active racks mask captured before entering Song Mode (`1` = unmuted/audible).
    pub pre_song_racks_mask: u16,
    /// BPM (`bpm_x100`) captured before entering Song Mode.
    pub restore_bpm_x100: u32,
}

impl ArrangerStopRestore {
    /// Corresponding `SequencerGrid::rack_muted_mask` (`!pre_song_racks_mask`).
    #[inline]
    pub const fn rack_muted_mask(&self) -> u16 {
        !self.pre_song_racks_mask
    }
}

/// Outcome of advancing the RT Song Arranger by one bar boundary.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ArrangerAdvanceEvent {
    /// Arranger is idle or empty; no progression occurred.
    None,
    /// Advanced one bar within the current section & repeat.
    BarAdvanced {
        section_index: u8,
        repeat_index: u8,
        bar_in_section: u8,
    },
    /// Completed one repeat of the current section and wrapped bar counter to `0`.
    RepeatAdvanced { section_index: u8, repeat_index: u8 },
    /// Transitioned to a new section (or wrapped back to section `0` when `loop_song == true`).
    SectionChanged {
        section_index: u8,
        active_racks_mask: u16,
        rack_patterns: [u8; RACK_COUNT],
        bpm_override: Option<u16>,
    },
    /// Reached end of the final section with `loop_song == false`; restores pre-song racks & BPM.
    SongEnded {
        restore_racks_mask: u16,
        restore_bpm_x100: u32,
    },
}

/// Fixed-capacity `#![no_std]` RT Song Arranger playback engine (up to 64 sections).
///
/// Guarantees deterministic restoration of `pre_song_racks_mask` and `pre_song_bpm_x100`
/// whenever Song Mode stops or reaches the end of a non-looping song, eliminating legacy
/// Bug #4 (where exiting Song Mode left `playingRacksMask_` permanently restricted).
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ArrangerRtState {
    pub sections: [ArrangerRtSection; MAX_ARRANGER_RT_SECTIONS],
    pub section_count: u8,
    pub playing: bool,
    pub loop_song: bool,
    pub current_section: u8,
    pub current_repeat: u8,
    pub current_bar: u8,
    pub pre_song_racks_mask: u16,
    pub pre_song_bpm_x100: u32,
    pub has_saved_pre_song_state: bool,
}

impl ArrangerRtState {
    #[inline]
    pub const fn new() -> Self {
        Self {
            sections: [ArrangerRtSection::new(); MAX_ARRANGER_RT_SECTIONS],
            section_count: 0,
            playing: false,
            loop_song: false,
            current_section: 0,
            current_repeat: 0,
            current_bar: 0,
            pre_song_racks_mask: 0xFFFF,
            pre_song_bpm_x100: DEFAULT_BPM_X100,
            has_saved_pre_song_state: false,
        }
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.section_count as usize
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.section_count == 0
    }

    #[inline]
    pub const fn clear_sections(&mut self) {
        self.section_count = 0;
        self.playing = false;
        self.current_section = 0;
        self.current_repeat = 0;
        self.current_bar = 0;
        self.has_saved_pre_song_state = false;
    }

    /// Replaces the section table while preserving active Song Mode playback state.
    ///
    /// When Song Mode is playing, keeps `playing == true`, clamps `current_section` to the
    /// new section count and clamps `current_bar` / `current_repeat` to the updated section
    /// bounds. Returns `true` when playback can continue on the current section so the RT
    /// engine can reapply the active rack mask, rack patterns and BPM override.
    pub fn replace_sections(&mut self, sections: &[ArrangerRtSection]) -> bool {
        let was_playing = self.playing;
        let old_section = self.current_section;
        let old_repeat = self.current_repeat;
        let old_bar = self.current_bar;

        let mut i = 0usize;
        while i < MAX_ARRANGER_RT_SECTIONS {
            self.sections[i] = ArrangerRtSection::new();
            i += 1;
        }
        let count = sections.len().min(MAX_ARRANGER_RT_SECTIONS);
        let mut j = 0usize;
        while j < count {
            self.sections[j] = sections[j].sanitized();
            j += 1;
        }
        self.section_count = count as u8;

        if count == 0 {
            self.playing = false;
            self.current_section = 0;
            self.current_repeat = 0;
            self.current_bar = 0;
            self.has_saved_pre_song_state = false;
            return false;
        }

        let clamped_section = (old_section as usize).min(count - 1) as u8;
        let sec = self.sections[clamped_section as usize];
        let max_bar = sec.clamped_bars().saturating_sub(1);
        let max_repeat = sec.clamped_repeat_count().saturating_sub(1);
        self.current_section = clamped_section;
        self.current_repeat = old_repeat.min(max_repeat);
        self.current_bar = old_bar.min(max_bar);
        self.playing = was_playing;
        was_playing
    }

    /// Appends a section up to `MAX_ARRANGER_RT_SECTIONS` (64). Returns its index or `None` if full.
    #[inline]
    pub const fn push_section(&mut self, section: ArrangerRtSection) -> Option<usize> {
        let count = self.section_count as usize;
        if count >= MAX_ARRANGER_RT_SECTIONS {
            return None;
        }
        self.sections[count] = section.sanitized();
        self.section_count = (count + 1) as u8;
        Some(count)
    }

    /// Replaces an existing section at `idx`. Returns `false` if `idx >= self.len()`.
    #[inline]
    pub const fn set_section(&mut self, idx: usize, section: ArrangerRtSection) -> bool {
        if idx >= (self.section_count as usize) {
            return false;
        }
        self.sections[idx] = section.sanitized();
        true
    }

    /// Removes the section at `idx`, shifting subsequent sections down in-place.
    pub const fn remove_section(&mut self, idx: usize) -> bool {
        let count = self.section_count as usize;
        if idx >= count {
            return false;
        }
        let mut i = idx;
        while i + 1 < count {
            self.sections[i] = self.sections[i + 1];
            i += 1;
        }
        self.sections[count - 1] = ArrangerRtSection::new();
        self.section_count = (count - 1) as u8;

        if self.section_count == 0 {
            self.playing = false;
            self.current_section = 0;
            self.current_repeat = 0;
            self.current_bar = 0;
            self.has_saved_pre_song_state = false;
        } else if idx < (self.current_section as usize) {
            self.current_section -= 1;
        } else if idx == (self.current_section as usize)
            || (self.current_section as usize) >= (self.section_count as usize)
        {
            if (self.current_section as usize) >= (self.section_count as usize) {
                self.current_section = self.section_count - 1;
            }
            self.current_repeat = 0;
            self.current_bar = 0;
        }
        true
    }

    #[inline]
    pub fn section(&self, idx: usize) -> Option<&ArrangerRtSection> {
        if idx < (self.section_count as usize) {
            Some(&self.sections[idx])
        } else {
            None
        }
    }

    #[inline]
    pub fn active_section(&self) -> Option<&ArrangerRtSection> {
        if self.playing {
            self.section(self.current_section as usize)
        } else {
            None
        }
    }

    #[inline]
    pub const fn set_loop_song(&mut self, loop_song: bool) {
        self.loop_song = loop_song;
    }

    /// Starts Song Mode from section `idx`, capturing `pre_song_racks_mask` and `pre_song_bpm_x100`
    /// only on initial entry so jumping between sections never clobbers the pre-song state (Bug #4).
    pub const fn start_from_section(
        &mut self,
        idx: usize,
        current_active_racks_mask: u16,
        current_bpm_x100: u32,
    ) -> Option<ArrangerRtSection> {
        if self.section_count == 0 || idx >= (self.section_count as usize) {
            return None;
        }
        if !self.has_saved_pre_song_state {
            self.pre_song_racks_mask = current_active_racks_mask;
            self.pre_song_bpm_x100 = clamp_bpm_x100(current_bpm_x100);
            self.has_saved_pre_song_state = true;
        }
        self.playing = true;
        self.current_section = idx as u8;
        self.current_repeat = 0;
        self.current_bar = 0;
        Some(self.sections[idx].sanitized())
    }

    /// Stops Song Mode and returns the exact pre-song racks mask & BPM to restore (Bug #4).
    pub const fn stop(&mut self) -> Option<ArrangerStopRestore> {
        self.playing = false;
        self.current_bar = 0;
        self.current_repeat = 0;
        if self.has_saved_pre_song_state {
            self.has_saved_pre_song_state = false;
            Some(ArrangerStopRestore {
                pre_song_racks_mask: self.pre_song_racks_mask,
                restore_bpm_x100: self.pre_song_bpm_x100,
            })
        } else {
            None
        }
    }

    /// Advances playback by one bar boundary, returning section/repeat/end transitions.
    pub const fn advance_bar(&mut self) -> ArrangerAdvanceEvent {
        let count = self.section_count as usize;
        if !self.playing || count == 0 {
            return ArrangerAdvanceEvent::None;
        }

        let sec_idx = self.current_section as usize;
        if sec_idx >= count {
            self.playing = false;
            let restore_racks = self.pre_song_racks_mask;
            let restore_bpm = self.pre_song_bpm_x100;
            self.has_saved_pre_song_state = false;
            return ArrangerAdvanceEvent::SongEnded {
                restore_racks_mask: restore_racks,
                restore_bpm_x100: restore_bpm,
            };
        }

        let sec = self.sections[sec_idx];
        let bars = sec.clamped_bars();
        let repeats = sec.clamped_repeat_count();

        let next_bar = self.current_bar.saturating_add(1);
        if next_bar < bars {
            self.current_bar = next_bar;
            return ArrangerAdvanceEvent::BarAdvanced {
                section_index: self.current_section,
                repeat_index: self.current_repeat,
                bar_in_section: self.current_bar,
            };
        }

        // Completed all bars of the current repeat.
        self.current_bar = 0;
        let next_repeat = self.current_repeat.saturating_add(1);
        if next_repeat < repeats {
            self.current_repeat = next_repeat;
            return ArrangerAdvanceEvent::RepeatAdvanced {
                section_index: self.current_section,
                repeat_index: self.current_repeat,
            };
        }

        // Completed all repeats of the current section.
        self.current_repeat = 0;
        let next_sec_idx = sec_idx + 1;
        if next_sec_idx < count {
            self.current_section = next_sec_idx as u8;
            let next_sec = self.sections[next_sec_idx].sanitized();
            return ArrangerAdvanceEvent::SectionChanged {
                section_index: self.current_section,
                active_racks_mask: next_sec.active_racks_mask,
                rack_patterns: next_sec.rack_patterns,
                bpm_override: next_sec.bpm_override,
            };
        }

        if self.loop_song {
            self.current_section = 0;
            let first = self.sections[0].sanitized();
            ArrangerAdvanceEvent::SectionChanged {
                section_index: 0,
                active_racks_mask: first.active_racks_mask,
                rack_patterns: first.rack_patterns,
                bpm_override: first.bpm_override,
            }
        } else {
            self.playing = false;
            self.has_saved_pre_song_state = false;
            ArrangerAdvanceEvent::SongEnded {
                restore_racks_mask: self.pre_song_racks_mask,
                restore_bpm_x100: self.pre_song_bpm_x100,
            }
        }
    }

    /// Returns the effective BPM (`bpm_x100`) for the current song state.
    #[inline]
    pub const fn effective_bpm_x100(&self) -> u32 {
        if self.playing && (self.current_section as usize) < (self.section_count as usize) {
            if let Some(ov) = self.sections[self.current_section as usize].bpm_override {
                return clamp_bpm_x100(ov as u32);
            }
        }
        clamp_bpm_x100(self.pre_song_bpm_x100)
    }

    /// Computes total song length in bars across all configured sections.
    pub const fn total_song_bars(&self) -> u32 {
        let mut total = 0u32;
        let mut i = 0usize;
        while i < (self.section_count as usize) {
            total = total.saturating_add(self.sections[i].total_bars() as u32);
            i += 1;
        }
        total
    }
}

impl Default for ArrangerRtState {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_sections_preserves_song_playback_and_clamps_state() {
        let mut st = ArrangerRtState::new();
        let mut s0 = ArrangerRtSection::new();
        s0.bars = 8;
        let mut s1 = ArrangerRtSection::new();
        s1.bars = 4;
        s1.active_racks_mask = 0b0011;
        assert_eq!(st.push_section(s0), Some(0));
        assert_eq!(st.push_section(s1), Some(1));
        assert!(st.start_from_section(1, 0xFFFF, 12_000).is_some());
        for _ in 0..3 {
            let _ = st.advance_bar();
        }
        assert!(st.playing);
        assert_eq!(st.current_section, 1);
        assert_eq!(st.current_bar, 3);

        // Shrinking to one short section preserves playback and clamps section/bar.
        let short = [ArrangerRtSection::with_config(
            2,
            1,
            0b0100,
            [0; RACK_COUNT],
            None,
        )];
        assert!(st.replace_sections(&short));
        assert!(st.playing);
        assert_eq!(st.section_count, 1);
        assert_eq!(st.current_section, 0);
        assert_eq!(st.current_bar, 1);

        // Replacing with same/larger table preserves current section and in-range bar.
        let mut sec = ArrangerRtSection::new();
        sec.bars = 4;
        let expanded = [sec, sec, sec];
        assert!(st.replace_sections(&expanded));
        assert!(st.playing);
        assert_eq!(st.current_section, 0);
        assert_eq!(st.current_bar, 1);
        assert_eq!(st.section_count, 3);

        // Empty section table must stop Song Mode cleanly.
        assert!(!st.replace_sections(&[]));
        assert!(!st.playing);
        assert_eq!(st.section_count, 0);
        assert_eq!(st.current_section, 0);
        assert_eq!(st.current_bar, 0);
        assert!(!st.has_saved_pre_song_state);
    }

    #[test]
    fn remove_section_decrements_current_section_for_earlier_indices() {
        let mut st = ArrangerRtState::new();
        for _ in 0..3 {
            assert!(st.push_section(ArrangerRtSection::new()).is_some());
        }
        assert!(st.start_from_section(2, 0xFFFF, 12_000).is_some());
        assert_eq!(st.current_section, 2);
        assert!(st.remove_section(0));
        assert_eq!(st.current_section, 1);
        assert!(st.remove_section(1));
        assert_eq!(st.current_section, 0);
    }

    #[test]
    fn remove_current_section_resets_bar_and_repeat() {
        let mut st = ArrangerRtState::new();
        let mut s0 = ArrangerRtSection::new();
        s0.bars = 4;
        let mut s1 = ArrangerRtSection::new();
        s1.bars = 2;
        assert_eq!(st.push_section(s0), Some(0));
        assert_eq!(st.push_section(s1), Some(1));
        assert!(st.start_from_section(0, 0xFFFF, 12_000).is_some());
        let _ = st.advance_bar();
        assert_eq!(st.current_bar, 1);
        assert!(st.remove_section(0));
        assert_eq!(st.current_section, 0);
        assert_eq!(st.current_bar, 0);
        assert_eq!(st.current_repeat, 0);

        let mut s2 = ArrangerRtSection::new();
        s2.bars = 3;
        s2.repeat_count = 3;
        assert_eq!(st.push_section(s2), Some(1));
        assert!(st.start_from_section(1, 0xFFFF, 12_000).is_some());
        let _ = st.advance_bar();
        let _ = st.advance_bar();
        assert_eq!(st.current_bar, 2);
        assert!(st.remove_section(1));
        assert_eq!(st.current_section, 0);
        assert_eq!(st.current_bar, 0);
        assert_eq!(st.current_repeat, 0);
    }
}
