//! Pro DJ Link, MIDI routing & controller profiles, Scale/Chord engine config,
//! and Stage-Lock error types (`PRD §2.2, §7.10`, `WF-17`).

use std::fmt;

use crate::project::truncate_utf8_bytes;
use crate::{DEFAULT_BPM_X100, MAX_BPM_X100, MIN_BPM_X100};

pub const DEFAULT_PRO_DJ_LINK_BPM_X100: u32 = DEFAULT_BPM_X100 as u32;
pub const MAX_BEAT_PHASE: u8 = 15;
pub const MAX_MIDI_CC_ASSIGNMENTS: usize = 64;
pub const MIDI_TRACK_CC_SLOTS: usize = 6;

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
    pub audio_beat_sync_enabled: bool,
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
            audio_beat_sync_enabled: true,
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
    pub transport_tx: bool,
    pub transport_rx: bool,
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
            transport_tx: true,
            transport_rx: true,
        }
    }
}

impl Default for MidiConfig {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-track MIDI output & external synth/controller configuration.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct MidiTrackConfig {
    pub is_midi_track: bool,
    pub as1_mode: bool,
    /// MIDI channel `1..=16`.
    pub midi_channel: u8,
    /// Optional Program Change (`0..=127`).
    pub program_change: Option<u8>,
    /// Optional Bank Select MSB (`0..=127`).
    pub bank_msb: Option<u8>,
    /// Optional Bank Select LSB (`0..=127`).
    pub bank_lsb: Option<u8>,
    /// 6 assignable MIDI CC numbers (`0..=127`) mapped to K1..K6.
    pub cc_map: [u8; MIDI_TRACK_CC_SLOTS],
    pub notes: [u8; 4],
    pub velocity: u8,
    pub note_length: u8,
    pub note_bypass: bool,
    pub pitch_bend: i16,
    pub aftertouch: u8,
    pub cc_bank2: [u8; 6],
}

impl MidiTrackConfig {
    pub const fn new(track_index: usize) -> Self {
        Self {
            is_midi_track: false,
            as1_mode: false,
            midi_channel: ((track_index % 16) + 1) as u8,
            program_change: None,
            bank_msb: None,
            bank_lsb: None,
            cc_map: [74, 71, 73, 72, 91, 93],
            notes: [60, 0, 0, 0],
            velocity: 100,
            note_length: 0,
            note_bypass: false,
            pitch_bend: 0,
            aftertouch: 0,
            cc_bank2: [71, 72, 73, 74, 75, 76],
        }
    }

    #[inline]
    pub const fn sanitized(mut self) -> Self {
        if self.midi_channel < 1 {
            self.midi_channel = 1;
        } else if self.midi_channel > 16 {
            self.midi_channel = 16;
        }
        if let Some(pc) = self.program_change {
            self.program_change = Some(if pc > 127 { 127 } else { pc });
        }
        if let Some(msb) = self.bank_msb {
            self.bank_msb = Some(if msb > 127 { 127 } else { msb });
        }
        if let Some(lsb) = self.bank_lsb {
            self.bank_lsb = Some(if lsb > 127 { 127 } else { lsb });
        }
        let mut i = 0usize;
        while i < MIDI_TRACK_CC_SLOTS {
            if self.cc_map[i] > 127 {
                self.cc_map[i] = 127;
            }
            i += 1;
        }
        if self.velocity > 127 {
            self.velocity = 127;
        }
        if self.note_length > 64 {
            self.note_length = 64;
        }
        if self.pitch_bend < -8192 {
            self.pitch_bend = -8192;
        } else if self.pitch_bend > 8191 {
            self.pitch_bend = 8191;
        }
        if self.aftertouch > 127 {
            self.aftertouch = 127;
        }
        let mut j = 0usize;
        while j < 6 {
            if self.cc_bank2[j] > 127 {
                self.cc_bank2[j] = 127;
            }
            j += 1;
        }
        self
    }
}

impl Default for MidiTrackConfig {
    fn default() -> Self {
        Self::new(0)
    }
}

/// External MIDI controller mapping profile (CC -> parameter target token).
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct MidiControllerProfile {
    pub name: String,
    pub midi_channel: u8,
    pub cc_assignments: Vec<(u8, String)>,
}

impl MidiControllerProfile {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            midi_channel: 1,
            cc_assignments: Vec::new(),
        }
    }

    pub fn sanitized(mut self) -> Self {
        if self.name.is_empty() || self.name.len() > 64 {
            self.name = "Default MIDI".to_owned();
        }
        self.midi_channel = self.midi_channel.clamp(1, 16);
        self.cc_assignments.truncate(MAX_MIDI_CC_ASSIGNMENTS);
        for (cc, target) in &mut self.cc_assignments {
            *cc = (*cc).min(127);
            truncate_utf8_bytes(target, 64);
        }
        self
    }
}

impl Default for MidiControllerProfile {
    fn default() -> Self {
        Self::new("Default MIDI")
    }
}

/// 16 musical scales for Pad Scale/Chord performance mode.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ScaleType {
    #[default]
    Chromatic,
    Major,
    Minor,
    Dorian,
    Phrygian,
    Lydian,
    Mixolydian,
    Locrian,
    HarmonicMinor,
    MelodicMinor,
    PentatonicMajor,
    PentatonicMinor,
    Blues,
    WholeTone,
    Diminished,
    Hirajoshi,
}

impl ScaleType {
    pub const ALL: [Self; 16] = [
        Self::Chromatic,
        Self::Major,
        Self::Minor,
        Self::Dorian,
        Self::Phrygian,
        Self::Lydian,
        Self::Mixolydian,
        Self::Locrian,
        Self::HarmonicMinor,
        Self::MelodicMinor,
        Self::PentatonicMajor,
        Self::PentatonicMinor,
        Self::Blues,
        Self::WholeTone,
        Self::Diminished,
        Self::Hirajoshi,
    ];

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chromatic => "chromatic",
            Self::Major => "major",
            Self::Minor => "minor",
            Self::Dorian => "dorian",
            Self::Phrygian => "phrygian",
            Self::Lydian => "lydian",
            Self::Mixolydian => "mixolydian",
            Self::Locrian => "locrian",
            Self::HarmonicMinor => "harmonic_minor",
            Self::MelodicMinor => "melodic_minor",
            Self::PentatonicMajor => "pentatonic_major",
            Self::PentatonicMinor => "pentatonic_minor",
            Self::Blues => "blues",
            Self::WholeTone => "whole_tone",
            Self::Diminished => "diminished",
            Self::Hirajoshi => "hirajoshi",
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Chromatic => "CHROMATIC",
            Self::Major => "MAJOR",
            Self::Minor => "MINOR",
            Self::Dorian => "DORIAN",
            Self::Phrygian => "PHRYGIAN",
            Self::Lydian => "LYDIAN",
            Self::Mixolydian => "MIXOLYDIAN",
            Self::Locrian => "LOCRIAN",
            Self::HarmonicMinor => "HARM MINOR",
            Self::MelodicMinor => "MEL MINOR",
            Self::PentatonicMajor => "PENTA MAJ",
            Self::PentatonicMinor => "PENTA MIN",
            Self::Blues => "BLUES",
            Self::WholeTone => "WHOLE TONE",
            Self::Diminished => "DIMINISHED",
            Self::Hirajoshi => "HIRAJOSHI",
        }
    }

    #[inline]
    pub fn from_token(token: &str) -> Option<Self> {
        let lower = token.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|s| s.as_str() == lower)
    }

    /// Semitone intervals from the root note (`0..12`).
    #[inline]
    pub const fn intervals(self) -> &'static [u8] {
        match self {
            Self::Chromatic => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
            Self::Major => &[0, 2, 4, 5, 7, 9, 11],
            Self::Minor => &[0, 2, 3, 5, 7, 8, 10],
            Self::Dorian => &[0, 2, 3, 5, 7, 9, 10],
            Self::Phrygian => &[0, 1, 3, 5, 7, 8, 10],
            Self::Lydian => &[0, 2, 4, 6, 7, 9, 11],
            Self::Mixolydian => &[0, 2, 4, 5, 7, 9, 10],
            Self::Locrian => &[0, 1, 3, 5, 6, 8, 10],
            Self::HarmonicMinor => &[0, 2, 3, 5, 7, 8, 11],
            Self::MelodicMinor => &[0, 2, 3, 5, 7, 9, 11],
            Self::PentatonicMajor => &[0, 2, 4, 7, 9],
            Self::PentatonicMinor => &[0, 3, 5, 7, 10],
            Self::Blues => &[0, 3, 5, 6, 7, 10],
            Self::WholeTone => &[0, 2, 4, 6, 8, 10],
            Self::Diminished => &[0, 2, 3, 5, 6, 8, 9, 11],
            Self::Hirajoshi => &[0, 2, 3, 7, 8],
        }
    }
}

/// Chord voicing generator mode for Pad Scale/Chord performance mode.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ChordMode {
    #[default]
    Off,
    Triad,
    Seventh,
    Ninth,
    Sus2,
    Sus4,
    Power,
    Octave,
}

impl ChordMode {
    pub const ALL: [Self; 8] = [
        Self::Off,
        Self::Triad,
        Self::Seventh,
        Self::Ninth,
        Self::Sus2,
        Self::Sus4,
        Self::Power,
        Self::Octave,
    ];

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Triad => "triad",
            Self::Seventh => "seventh",
            Self::Ninth => "ninth",
            Self::Sus2 => "sus2",
            Self::Sus4 => "sus4",
            Self::Power => "power",
            Self::Octave => "octave",
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Triad => "TRIAD",
            Self::Seventh => "7TH",
            Self::Ninth => "9TH",
            Self::Sus2 => "SUS2",
            Self::Sus4 => "SUS4",
            Self::Power => "POWER",
            Self::Octave => "OCTAVE",
        }
    }

    #[inline]
    pub fn from_token(token: &str) -> Option<Self> {
        let lower = token.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|c| c.as_str() == lower)
    }
}

/// Global Scale & Chord pad performance settings.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct ScaleChordConfig {
    pub enabled: bool,
    /// Root pitch class `0..=11` (`0 = C .. 11 = B`).
    pub root_note: u8,
    pub scale: ScaleType,
    pub chord_mode: ChordMode,
    /// Base octave (`-2..=6`, default `3` -> C3 = MIDI 48).
    pub octave: i8,
}

impl ScaleChordConfig {
    pub const fn new() -> Self {
        Self {
            enabled: false,
            root_note: 0,
            scale: ScaleType::Minor,
            chord_mode: ChordMode::Off,
            octave: 3,
        }
    }

    #[inline]
    pub const fn sanitized(mut self) -> Self {
        self.root_note %= 12;
        if self.octave < -2 {
            self.octave = -2;
        } else if self.octave > 6 {
            self.octave = 6;
        }
        self
    }

    /// Maps pad index `0..=15` to a quantized MIDI note (`0..=127`).
    pub fn pad_to_midi_note(&self, pad_idx: u8) -> u8 {
        let intervals = self.scale.intervals();
        let degree = usize::from(pad_idx);
        let oct_offset = (degree / intervals.len()) as i32;
        let step = intervals[degree % intervals.len()] as i32;
        let base = (i32::from(self.octave) + 1) * 12 + i32::from(self.root_note % 12);
        (base + oct_offset * 12 + step).clamp(0, 127) as u8
    }
}

impl Default for ScaleChordConfig {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pro_dj_link_midi_and_scale_chord_sanitization() {
        let cfg = ProDjLinkConfig {
            enabled: true,
            sync_guard: true,
            stage_lock: true,
            audio_beat_sync_enabled: true,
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
        assert!(midi.transport_tx && midi.transport_rx);

        let sc = ScaleChordConfig {
            enabled: true,
            root_note: 0,
            scale: ScaleType::Major,
            chord_mode: ChordMode::Triad,
            octave: 3,
        };
        assert_eq!(sc.pad_to_midi_note(0), 48); // C3
        assert_eq!(sc.pad_to_midi_note(2), 52); // E3
        assert_eq!(sc.pad_to_midi_note(4), 55); // G3
        assert_eq!(sc.pad_to_midi_note(7), 60); // C4

        let mt = MidiTrackConfig {
            is_midi_track: true,
            as1_mode: false,
            midi_channel: 99,
            program_change: Some(200),
            bank_msb: Some(128),
            bank_lsb: None,
            cc_map: [200, 1, 2, 3, 4, 5],
            ..MidiTrackConfig::default()
        }
        .sanitized();
        assert_eq!(mt.midi_channel, 16);
        assert_eq!(mt.program_change, Some(127));
        assert_eq!(mt.bank_msb, Some(127));
        assert_eq!(mt.cc_map[0], 127);
    }
}

/// Track kind for sampler/MIDI/AS-1 external synth tracks.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum TrackKind {
    #[default]
    Audio,
    Midi,
    As1,
}

/// AS-1 (TORAIZ) synth NRPN parameter identifiers.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
#[repr(u8)]
pub enum As1NrpnParam {
    #[default]
    Cutoff = 0,
    Resonance = 1,
    EnvAmt = 2,
    Attack = 3,
    Decay = 4,
    Sustain = 5,
    Release = 6,
    SubLevel = 7,
    Glide = 8,
    LfoRate = 9,
    LfoAmt = 10,
    Fx1Mix = 11,
    Fx2Mix = 12,
}

impl As1NrpnParam {
    pub const ALL: [Self; 13] = [
        Self::Cutoff,
        Self::Resonance,
        Self::EnvAmt,
        Self::Attack,
        Self::Decay,
        Self::Sustain,
        Self::Release,
        Self::SubLevel,
        Self::Glide,
        Self::LfoRate,
        Self::LfoAmt,
        Self::Fx1Mix,
        Self::Fx2Mix,
    ];

    #[inline]
    pub const fn param_number(self) -> u16 {
        self as u16
    }

    #[inline]
    pub const fn nrpn_param(self) -> u16 {
        self as u16
    }

    #[inline]
    pub fn name(self) -> &'static str {
        match self {
            Self::Cutoff => "Cutoff",
            Self::Resonance => "Resonance",
            Self::EnvAmt => "EnvAmt",
            Self::Attack => "Attack",
            Self::Decay => "Decay",
            Self::Sustain => "Sustain",
            Self::Release => "Release",
            Self::SubLevel => "SubLevel",
            Self::Glide => "Glide",
            Self::LfoRate => "LfoRate",
            Self::LfoAmt => "LfoAmt",
            Self::Fx1Mix => "Fx1Mix",
            Self::Fx2Mix => "Fx2Mix",
        }
    }
}

/// Type aliases for compatibility.
pub type As1Param = As1NrpnParam;
pub type As1Nrpn = As1NrpnParam;
pub type NrpnParam = As1NrpnParam;
pub type ExternalControllerProfileKind = ExternalControllerProfile;

/// External MIDI controller mapping profile.
#[derive(Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ExternalControllerProfile {
    #[default]
    GenericCc,
    LaunchControl,
    BeatStep,
    Custom {
        cc_to_macro: Vec<(u8, String)>,
    },
}

impl ExternalControllerProfile {
    pub fn new_custom(cc_to_macro: Vec<(u8, String)>) -> Self {
        Self::Custom { cc_to_macro }
    }

    #[inline]
    pub fn cc_to_macro_table(&self) -> Vec<(u8, String)> {
        match self {
            Self::GenericCc => vec![
                (1, "macro1".to_owned()),
                (2, "macro2".to_owned()),
                (7, "track_level".to_owned()),
                (10, "track_pan".to_owned()),
                (74, "track_filter".to_owned()),
                (91, "send_a".to_owned()),
                (93, "send_b".to_owned()),
            ],
            Self::LaunchControl => vec![
                (21, "track_level".to_owned()),
                (22, "track_pan".to_owned()),
                (23, "track_filter".to_owned()),
                (24, "send_a".to_owned()),
                (25, "send_b".to_owned()),
                (26, "macro1".to_owned()),
                (27, "macro2".to_owned()),
                (28, "macro3".to_owned()),
            ],
            Self::BeatStep => vec![
                (7, "track_level".to_owned()),
                (10, "track_pan".to_owned()),
                (74, "track_filter".to_owned()),
                (12, "send_a".to_owned()),
                (13, "send_b".to_owned()),
                (16, "macro1".to_owned()),
                (17, "macro2".to_owned()),
                (18, "macro3".to_owned()),
            ],
            Self::Custom { cc_to_macro } => cc_to_macro.clone(),
        }
    }
}

#[cfg(test)]
mod p1_2_tests {
    use super::*;

    #[test]
    fn builtin_cc_tables_non_empty() {
        assert!(!ExternalControllerProfile::GenericCc
            .cc_to_macro_table()
            .is_empty());
        assert!(!ExternalControllerProfile::LaunchControl
            .cc_to_macro_table()
            .is_empty());
        assert!(!ExternalControllerProfile::BeatStep
            .cc_to_macro_table()
            .is_empty());
    }
}
