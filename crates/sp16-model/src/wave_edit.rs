//! Live Sampling & Wave Edit domain state (`PRD §7.9`, `WF-15` / `WF-16`).

use sp16_core::{RackId, TrackId};

pub const MIN_WAVE_SCALE_PCT: u16 = 25;
pub const MAX_WAVE_SCALE_PCT: u16 = 400;
pub const DEFAULT_WAVE_SCALE_PCT: u16 = 100;
pub const MAX_SLICE_MARKERS: usize = 64;

/// Authoritative Live Sampling & Wave Edit state for a target `(Rack, Track)`.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct WaveEditState {
    pub source_rack: RackId,
    pub source_track: TrackId,
    pub total_frames: usize,
    pub trim_start: usize,
    pub trim_end: usize,
    pub fade_in_frames: usize,
    pub fade_out_frames: usize,
    pub slice_markers: Vec<usize>,
    pub normalized: bool,
    pub reversed: bool,
    pub scale_pct: u16,
    pub recording: bool,
    pub resample_armed: bool,
}

impl WaveEditState {
    pub const fn new(source_rack: RackId, source_track: TrackId, total_frames: usize) -> Self {
        Self {
            source_rack,
            source_track,
            total_frames,
            trim_start: 0,
            trim_end: total_frames,
            fade_in_frames: 0,
            fade_out_frames: 0,
            slice_markers: Vec::new(),
            normalized: false,
            reversed: false,
            scale_pct: DEFAULT_WAVE_SCALE_PCT,
            recording: false,
            resample_armed: false,
        }
    }

    #[inline]
    pub const fn clamp_scale_pct(pct: u16) -> u16 {
        if pct < MIN_WAVE_SCALE_PCT {
            MIN_WAVE_SCALE_PCT
        } else if pct > MAX_WAVE_SCALE_PCT {
            MAX_WAVE_SCALE_PCT
        } else {
            pct
        }
    }

    /// Returns effective active length in frames (`trim_end - trim_start`, falling back to `total_frames`).
    #[inline]
    pub const fn active_frames(&self) -> usize {
        self.trim_end.saturating_sub(self.trim_start)
    }

    /// Sanitizes and bounds a list of slice marker frame offsets: sorted, deduplicated,
    /// capped at `MAX_SLICE_MARKERS`, and bounded by `total_frames` when non-zero.
    pub fn sanitize_slice_markers(mut markers: Vec<usize>, total_frames: usize) -> Vec<usize> {
        if total_frames > 0 {
            markers.retain(|&m| m <= total_frames);
        }
        markers.sort_unstable();
        markers.dedup();
        if markers.len() > MAX_SLICE_MARKERS {
            markers.truncate(MAX_SLICE_MARKERS);
        }
        markers
    }
}

impl Default for WaveEditState {
    fn default() -> Self {
        Self::new(RackId::ZERO, TrackId::ZERO, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_edit_clamping_and_slice_sanitization() {
        assert_eq!(WaveEditState::clamp_scale_pct(0), MIN_WAVE_SCALE_PCT);
        assert_eq!(WaveEditState::clamp_scale_pct(999), MAX_WAVE_SCALE_PCT);
        assert_eq!(WaveEditState::clamp_scale_pct(150), 150);

        let cleaned = WaveEditState::sanitize_slice_markers(vec![500, 100, 500, 9_999, 250], 1_000);
        assert_eq!(cleaned, vec![100, 250, 500]);

        let many: Vec<usize> = (0..128).map(|i| i * 10).collect();
        let capped = WaveEditState::sanitize_slice_markers(many, 0);
        assert_eq!(capped.len(), MAX_SLICE_MARKERS);
    }
}
