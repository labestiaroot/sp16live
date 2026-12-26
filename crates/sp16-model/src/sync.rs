//! Pro DJ Link, MIDI routing configuration, and Stage-Lock error types (`PRD §2.2`, `WF-17`).

use std::fmt;

use crate::{DEFAULT_BPM_X100, MAX_BPM_X100, MIN_BPM_X100};

pub const DEFAULT_PRO_DJ_LINK_BPM_X100: u32 = DEFAULT_BPM_X100 as u32;
pub const MAX_BEAT_PHASE: u8 = 15;

/// Model-level refusal errors (e.g. `STAGE_LOCK` blocking destructive project mutations).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ModelError {
    StageLockActive,
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StageLockActive => {
                write!(
                    f,
                    "stage_lock is active: destructive project operation blocked"
                )
            }
        }
    }
}

impl std::error::Error for ModelError {}

/// Pro DJ Link network sync & stage-lock state (`WF-17`, Threat Model §1.4).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct ProDjLinkConfig {
    pub enabled: bool,
    pub sync_guard: bool,
    pub stage_lock: bool,
    pub peer_count: u8,
    pub master_bpm_x100: u32,
    pub beat_phase: u8,
}

impl ProDjLinkConfig {
    pub const fn new() -> Self {
        Self {
            enabled: false,
            sync_guard: true,
            stage_lock: false,
            peer_count: 0,
            master_bpm_x100: DEFAULT_PRO_DJ_LINK_BPM_X100,
            beat_phase: 0,
        }
    }

    #[inline]
    pub const fn sanitized(mut self) -> Self {
        let min = MIN_BPM_X100 as u32;
        let max = MAX_BPM_X100 as u32;
        if self.master_bpm_x100 < min {
            self.master_bpm_x100 = min;
        } else if self.master_bpm_x100 > max {
            self.master_bpm_x100 = max;
        }
        if self.beat_phase > MAX_BEAT_PHASE {
            self.beat_phase = MAX_BEAT_PHASE;
        }
        self
    }
}

impl Default for ProDjLinkConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// DIN & USB-B MIDI routing & clock state (`PRD §7.10`, `WF-17`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct MidiConfig {
    pub din_in: bool,
    pub din_out: bool,
    pub usb_b_in: bool,
    pub usb_b_out: bool,
    pub clock_tx: bool,
    pub clock_rx: bool,
}

impl MidiConfig {
    pub const fn new() -> Self {
        Self {
            din_in: true,
            din_out: true,
            usb_b_in: true,
            usb_b_out: true,
            clock_tx: false,
            clock_rx: false,
        }
    }
}

impl Default for MidiConfig {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pro_dj_link_and_midi_defaults_and_sanitization() {
        let cfg = ProDjLinkConfig {
            enabled: true,
            sync_guard: true,
            stage_lock: true,
            peer_count: 2,
            master_bpm_x100: 99_999,
            beat_phase: 200,
        }
        .sanitized();
        assert_eq!(cfg.master_bpm_x100, MAX_BPM_X100 as u32);
        assert_eq!(cfg.beat_phase, MAX_BEAT_PHASE);

        let midi = MidiConfig::default();
        assert!(midi.din_in && midi.din_out && midi.usb_b_in && midi.usb_b_out);
        assert!(!midi.clock_tx && !midi.clock_rx);
    }
}
