//! Live Sampling & Wave Edit domain state (`PRD §7.9`, `WF-15` / `WF-16`).

use sp16_core::{RackId, TrackId};

pub const MIN_WAVE_SCALE_PCT: u16 = 25;
pub const MAX_WAVE_SCALE_PCT: u16 = 400;
pub const DEFAULT_WAVE_SCALE_PCT: u16 = 100;
pub const MAX_SLICE_MARKERS: usize = 64;
pub const MAX_WAVEFORM_PEAKS: usize = 256;

/// Real-time sample time-stretch algorithm mode for Track playback & Wave Edit.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum StretchMode {
    #[default]
    Off,
    Wsola,
    Pvoc,
    MasterTempo,
}

impl StretchMode {
    pub const ALL: [Self; 4] = [Self::Off, Self::Wsola, Self::Pvoc, Self::MasterTempo];

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Wsola => "wsola",
            Self::Pvoc => "pvoc",
            Self::MasterTempo => "mastertempo",
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Wsola => "WSOLA",
            Self::Pvoc => "PVOC",
            Self::MasterTempo => "MASTER TEMPO",
        }
    }

    #[inline]
    pub fn from_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Some(Self::Off),
            "wsola" | "beats" => Some(Self::Wsola),
            "pvoc" | "phase_vocoder" | "complex" => Some(Self::Pvoc),
            "mastertempo" | "master_tempo" | "master tempo" | "mt" => Some(Self::MasterTempo),
            _ => None,
        }
    }
}

/// Authoritative Live Sampling & Wave Edit state for a target `(Rack, Track)`.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct WaveEditState {
    pub source_rack: RackId,
    pub source_track: TrackId,
    pub total_frames: usize,
    pub trim_start: usize,
    pub trim_end: usize,
    pub loop_start: usize,
    pub loop_end: usize,
    pub fade_in_frames: usize,
    pub fade_out_frames: usize,
    pub slice_markers: Vec<usize>,
    pub waveform_peaks: Vec<(i8, i8)>,
    pub normalized: bool,
    pub reversed: bool,
    pub stretch_mode: StretchMode,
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
            loop_start: 0,
            loop_end: total_frames,
            fade_in_frames: 0,
            fade_out_frames: 0,
            slice_markers: Vec::new(),
            waveform_peaks: Vec::new(),
            normalized: false,
            reversed: false,
            stretch_mode: StretchMode::Off,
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

    /// Bounds an externally supplied PCM waveform overview to `<= MAX_WAVEFORM_PEAKS` pairs,
    /// ensuring `min <= max` for every bin.
    pub fn sanitize_waveform_peaks(mut peaks: Vec<(i8, i8)>) -> Vec<(i8, i8)> {
        if peaks.len() > MAX_WAVEFORM_PEAKS {
            peaks.truncate(MAX_WAVEFORM_PEAKS);
        }
        for (lo, hi) in &mut peaks {
            if *lo > *hi {
                core::mem::swap(lo, hi);
            }
        }
        peaks
    }

    /// Computes a NaN-safe `(min_i8, max_i8)` PCM waveform overview of up to `max_bins`
    /// (clamped to `MAX_WAVEFORM_PEAKS`) bins from mono or interleaved float samples.
    pub fn compute_waveform_peaks(pcm: &[f32], max_bins: usize) -> Vec<(i8, i8)> {
        let bins = max_bins.min(MAX_WAVEFORM_PEAKS);
        if pcm.is_empty() || bins == 0 {
            return Vec::new();
        }
        let actual_bins = bins.min(pcm.len());
        let mut out = Vec::with_capacity(actual_bins);
        let pcm_len = pcm.len() as u64;
        let bins_u64 = actual_bins as u64;
        for bin in 0..actual_bins {
            let bin_u64 = bin as u64;
            let start = ((bin_u64 * pcm_len) / bins_u64) as usize;
            let end_raw = (((bin_u64 + 1) * pcm_len) / bins_u64) as usize;
            let end = end_raw.max(start + 1).min(pcm.len());
            let mut min_v = 1.0f32;
            let mut max_v = -1.0f32;
            let mut any_finite = false;
            for &sample in &pcm[start..end] {
                if !sample.is_finite() {
                    continue;
                }
                let s = crate::project::finite_clamp(sample, -1.0, 1.0, 0.0);
                if !any_finite {
                    min_v = s;
                    max_v = s;
                    any_finite = true;
                } else {
                    if s < min_v {
                        min_v = s;
                    }
                    if s > max_v {
                        max_v = s;
                    }
                }
            }
            if !any_finite {
                out.push((0, 0));
            } else {
                let lo = (min_v * 127.0).round() as i8;
                let hi = (max_v * 127.0).round() as i8;
                out.push((lo.min(hi), lo.max(hi)));
            }
        }
        out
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
    fn wave_edit_clamping_slice_sanitization_and_waveform_peaks() {
        assert_eq!(WaveEditState::clamp_scale_pct(0), MIN_WAVE_SCALE_PCT);
        assert_eq!(WaveEditState::clamp_scale_pct(999), MAX_WAVE_SCALE_PCT);
        assert_eq!(WaveEditState::clamp_scale_pct(150), 150);

        let cleaned = WaveEditState::sanitize_slice_markers(vec![500, 100, 500, 9_999, 250], 1_000);
        assert_eq!(cleaned, vec![100, 250, 500]);

        let many: Vec<usize> = (0..128).map(|i| i * 10).collect();
        let capped = WaveEditState::sanitize_slice_markers(many, 0);
        assert_eq!(capped.len(), MAX_SLICE_MARKERS);

        // Waveform overview handles NaN/Inf cleanly and caps to MAX_WAVEFORM_PEAKS.
        let pcm = vec![f32::NAN, -0.5, 0.75, f32::INFINITY, -1.5, 0.25, 0.0, 0.5];
        let peaks = WaveEditState::compute_waveform_peaks(&pcm, 2);
        assert_eq!(peaks.len(), 2);
        assert_eq!(peaks[0], (-64, 95));
        assert_eq!(peaks[1], (-127, 64));

        assert_eq!(StretchMode::from_token("wsola"), Some(StretchMode::Wsola));
        assert_eq!(StretchMode::from_token("pvoc"), Some(StretchMode::Pvoc));
        assert_eq!(StretchMode::from_token("off"), Some(StretchMode::Off));
    }
}
