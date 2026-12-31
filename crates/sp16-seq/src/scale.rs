use crate::pattern::clamp_pitch_semitones;

pub const SCALE_COUNT: usize = 16;
pub const MAX_CHORD_VOICES: usize = 4;
pub const MIN_OCTAVE_SHIFT: i8 = -4;
pub const MAX_OCTAVE_SHIFT: i8 = 4;
pub const DEFAULT_BASE_MIDI_NOTE: u8 = 60; // C4
pub const MAX_MIDI_NOTE: u8 = 127;
pub const MAX_CHORD_INVERSION: u8 = 3;

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

#[inline]
pub const fn normalize_root(root: u8) -> u8 {
    root % 12
}

#[inline]
pub const fn note_name(root: u8) -> &'static str {
    NOTE_NAMES[(root % 12) as usize]
}

#[inline]
pub const fn clamp_octave_shift(octave_shift: i8) -> i8 {
    if octave_shift < MIN_OCTAVE_SHIFT {
        MIN_OCTAVE_SHIFT
    } else if octave_shift > MAX_OCTAVE_SHIFT {
        MAX_OCTAVE_SHIFT
    } else {
        octave_shift
    }
}

/// 16 clean-room musical scales for pad pitch mapping, quantization, and diatonic chord voicing.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
#[repr(u8)]
pub enum ScaleKind {
    #[default]
    Chromatic = 0,
    Major = 1,
    NaturalMinor = 2,
    HarmonicMinor = 3,
    MelodicMinor = 4,
    Dorian = 5,
    Phrygian = 6,
    Lydian = 7,
    Mixolydian = 8,
    Locrian = 9,
    PentatonicMajor = 10,
    PentatonicMinor = 11,
    Blues = 12,
    WholeTone = 13,
    Hirajoshi = 14,
    PhrygianDominant = 15,
}

pub const ALL_SCALES: [ScaleKind; SCALE_COUNT] = [
    ScaleKind::Chromatic,
    ScaleKind::Major,
    ScaleKind::NaturalMinor,
    ScaleKind::HarmonicMinor,
    ScaleKind::MelodicMinor,
    ScaleKind::Dorian,
    ScaleKind::Phrygian,
    ScaleKind::Lydian,
    ScaleKind::Mixolydian,
    ScaleKind::Locrian,
    ScaleKind::PentatonicMajor,
    ScaleKind::PentatonicMinor,
    ScaleKind::Blues,
    ScaleKind::WholeTone,
    ScaleKind::Hirajoshi,
    ScaleKind::PhrygianDominant,
];

const CHROMATIC_INTERVALS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const MAJOR_INTERVALS: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];
const NATURAL_MINOR_INTERVALS: [u8; 7] = [0, 2, 3, 5, 7, 8, 10];
const HARMONIC_MINOR_INTERVALS: [u8; 7] = [0, 2, 3, 5, 7, 8, 11];
const MELODIC_MINOR_INTERVALS: [u8; 7] = [0, 2, 3, 5, 7, 9, 11];
const DORIAN_INTERVALS: [u8; 7] = [0, 2, 3, 5, 7, 9, 10];
const PHRYGIAN_INTERVALS: [u8; 7] = [0, 1, 3, 5, 7, 8, 10];
const LYDIAN_INTERVALS: [u8; 7] = [0, 2, 4, 6, 7, 9, 11];
const MIXOLYDIAN_INTERVALS: [u8; 7] = [0, 2, 4, 5, 7, 9, 10];
const LOCRIAN_INTERVALS: [u8; 7] = [0, 1, 3, 5, 6, 8, 10];
const PENTATONIC_MAJOR_INTERVALS: [u8; 5] = [0, 2, 4, 7, 9];
const PENTATONIC_MINOR_INTERVALS: [u8; 5] = [0, 3, 5, 7, 10];
const BLUES_INTERVALS: [u8; 6] = [0, 3, 5, 6, 7, 10];
const WHOLE_TONE_INTERVALS: [u8; 6] = [0, 2, 4, 6, 8, 10];
const HIRAJOSHI_INTERVALS: [u8; 5] = [0, 2, 3, 7, 8];
const PHRYGIAN_DOMINANT_INTERVALS: [u8; 7] = [0, 1, 4, 5, 7, 8, 10];

impl ScaleKind {
    #[inline]
    pub const fn from_u8(raw: u8) -> Self {
        ALL_SCALES[(raw as usize) % SCALE_COUNT]
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Chromatic => "Chromatic",
            Self::Major => "Major",
            Self::NaturalMinor => "Natural Minor",
            Self::HarmonicMinor => "Harmonic Minor",
            Self::MelodicMinor => "Melodic Minor",
            Self::Dorian => "Dorian",
            Self::Phrygian => "Phrygian",
            Self::Lydian => "Lydian",
            Self::Mixolydian => "Mixolydian",
            Self::Locrian => "Locrian",
            Self::PentatonicMajor => "Pentatonic Maj",
            Self::PentatonicMinor => "Pentatonic Min",
            Self::Blues => "Blues",
            Self::WholeTone => "Whole Tone",
            Self::Hirajoshi => "Hirajoshi",
            Self::PhrygianDominant => "Phrygian Dom",
        }
    }

    #[inline]
    pub const fn intervals(self) -> &'static [u8] {
        match self {
            Self::Chromatic => &CHROMATIC_INTERVALS,
            Self::Major => &MAJOR_INTERVALS,
            Self::NaturalMinor => &NATURAL_MINOR_INTERVALS,
            Self::HarmonicMinor => &HARMONIC_MINOR_INTERVALS,
            Self::MelodicMinor => &MELODIC_MINOR_INTERVALS,
            Self::Dorian => &DORIAN_INTERVALS,
            Self::Phrygian => &PHRYGIAN_INTERVALS,
            Self::Lydian => &LYDIAN_INTERVALS,
            Self::Mixolydian => &MIXOLYDIAN_INTERVALS,
            Self::Locrian => &LOCRIAN_INTERVALS,
            Self::PentatonicMajor => &PENTATONIC_MAJOR_INTERVALS,
            Self::PentatonicMinor => &PENTATONIC_MINOR_INTERVALS,
            Self::Blues => &BLUES_INTERVALS,
            Self::WholeTone => &WHOLE_TONE_INTERVALS,
            Self::Hirajoshi => &HIRAJOSHI_INTERVALS,
            Self::PhrygianDominant => &PHRYGIAN_DOMINANT_INTERVALS,
        }
    }

    #[inline]
    pub const fn degree_count(self) -> usize {
        self.intervals().len()
    }

    /// Semitone offset from the scale root for arbitrary non-negative scale `degree`.
    ///
    /// Computed in a wide intermediate and saturated to `i16::MIN..=i16::MAX`
    /// so huge degrees (e.g. `100_000`, `u32::MAX`) never overflow or wrap.
    #[inline]
    pub const fn degree_semitones(self, degree: usize) -> i16 {
        let iv = self.intervals();
        let count = iv.len();
        let idx = degree % count;
        let total: i128 = ((degree / count) as i128) * 12 + (iv[idx] as i128);
        if total > (i16::MAX as i128) {
            i16::MAX
        } else if total < (i16::MIN as i128) {
            i16::MIN
        } else {
            total as i16
        }
    }

    /// Returns `true` if `midi_note` belongs to this scale rooted at `root` (`0..11`).
    pub const fn contains_midi_note(self, root: u8, midi_note: u8) -> bool {
        let target = ((midi_note % 12) + 12 - normalize_root(root)) % 12;
        let iv = self.intervals();
        let mut i = 0usize;
        while i < iv.len() {
            if iv[i] == target {
                return true;
            }
            i += 1;
        }
        false
    }
}

/// Chord voicing mode generating up to 4 simultaneous semitone offsets.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
#[repr(u8)]
pub enum ChordType {
    /// Single note (1 voice).
    #[default]
    Off = 0,
    /// Diatonic 1-3-5 triad (3 voices; major triad in Chromatic).
    Triad = 1,
    /// Diatonic 1-3-5-7 seventh chord (4 voices; Maj7 in Chromatic).
    Seventh = 2,
    /// 4-voice 9th voicing (1-3-5-9; stays in-scale diatonically, Maj add9 in Chromatic).
    Ninth = 3,
    /// Suspended 2nd (`0, +2, +7`, 3 voices).
    Sus2 = 4,
    /// Suspended 4th (`0, +5, +7`, 3 voices).
    Sus4 = 5,
    /// Power chord (`0, +7, +12`, 3 voices).
    Power = 6,
    /// Octave stack (`0, +12`, 2 voices).
    Octave = 7,
}

impl ChordType {
    #[inline]
    pub const fn voice_count(self) -> u8 {
        match self {
            Self::Off => 1,
            Self::Octave => 2,
            Self::Triad | Self::Sus2 | Self::Sus4 | Self::Power => 3,
            Self::Seventh | Self::Ninth => 4,
        }
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Triad => "Triad",
            Self::Seventh => "7th",
            Self::Ninth => "9th",
            Self::Sus2 => "Sus2",
            Self::Sus4 => "Sus4",
            Self::Power => "Power",
            Self::Octave => "Octave",
        }
    }
}

/// Fixed-capacity chord voicing result (1..=4 simultaneous voices, zero heap allocations).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ChordVoicing {
    /// Semitone offsets relative to the pad's root note (`offsets[0..len]`).
    pub offsets: [i8; MAX_CHORD_VOICES],
    /// Absolute clamped MIDI notes (`0..=127`) for direct MIDI & polyphonic sample triggering.
    pub midi_notes: [u8; MAX_CHORD_VOICES],
    /// Number of valid simultaneous voices (`1..=4`).
    pub len: u8,
}

impl ChordVoicing {
    #[inline]
    pub fn offsets_slice(&self) -> &[i8] {
        &self.offsets[..(self.len as usize).min(MAX_CHORD_VOICES)]
    }

    #[inline]
    pub fn midi_notes_slice(&self) -> &[u8] {
        &self.midi_notes[..(self.len as usize).min(MAX_CHORD_VOICES)]
    }
}

#[inline]
const fn clamp_i16_to_i8(v: i16) -> i8 {
    if v < (i8::MIN as i16) {
        i8::MIN
    } else if v > (i8::MAX as i16) {
        i8::MAX
    } else {
        v as i8
    }
}

#[inline]
const fn clamp_i16_to_midi(v: i16) -> u8 {
    if v < 0 {
        0
    } else if v > (MAX_MIDI_NOTE as i16) {
        MAX_MIDI_NOTE
    } else {
        v as u8
    }
}

/// `#![no_std]` zero-allocation Scale & Chord Engine for pad-to-pitch and polyphonic voicing.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ScaleEngine {
    pub scale: ScaleKind,
    pub root: u8,
    pub octave_shift: i8,
    pub base_midi_note: u8,
    pub chord: ChordType,
    pub inversion: u8,
}

impl ScaleEngine {
    #[inline]
    pub const fn new() -> Self {
        Self {
            scale: ScaleKind::Chromatic,
            root: 0,
            octave_shift: 0,
            base_midi_note: DEFAULT_BASE_MIDI_NOTE,
            chord: ChordType::Off,
            inversion: 0,
        }
    }

    #[inline]
    pub const fn with_scale(scale: ScaleKind, root: u8, octave_shift: i8) -> Self {
        Self {
            scale,
            root: normalize_root(root),
            octave_shift: clamp_octave_shift(octave_shift),
            base_midi_note: DEFAULT_BASE_MIDI_NOTE,
            chord: ChordType::Off,
            inversion: 0,
        }
    }

    #[inline]
    pub const fn set_scale(&mut self, scale: ScaleKind) {
        self.scale = scale;
    }

    #[inline]
    pub const fn set_root(&mut self, root: u8) {
        self.root = normalize_root(root);
    }

    #[inline]
    pub const fn set_octave_shift(&mut self, octave_shift: i8) {
        self.octave_shift = clamp_octave_shift(octave_shift);
    }

    #[inline]
    pub const fn set_base_midi_note(&mut self, base_midi_note: u8) {
        self.base_midi_note = if base_midi_note > MAX_MIDI_NOTE {
            MAX_MIDI_NOTE
        } else {
            base_midi_note
        };
    }

    #[inline]
    pub const fn set_chord(&mut self, chord: ChordType) {
        self.chord = chord;
    }

    #[inline]
    pub const fn set_inversion(&mut self, inversion: u8) {
        self.inversion = if inversion > MAX_CHORD_INVERSION {
            MAX_CHORD_INVERSION
        } else {
            inversion
        };
    }

    /// Semitone offset relative to `root` (includes `octave_shift * 12`) for `pad_index` (`0..=15`+).
    #[inline]
    pub const fn pad_semitone_offset(&self, pad_index: u8) -> i16 {
        let oct = clamp_octave_shift(self.octave_shift) as i16;
        (oct * 12) + self.scale.degree_semitones(pad_index as usize)
    }

    /// Semitone offset relative to C (root + scale interval + octave shift).
    #[inline]
    pub const fn pad_semitone_from_c(&self, pad_index: u8) -> i16 {
        (normalize_root(self.root) as i16) + self.pad_semitone_offset(pad_index)
    }

    /// Clamped pitch transposition in semitones (`-24..=24`) suitable for `StepEvent::pitch_semitones`.
    #[inline]
    pub const fn pad_pitch_semitones(&self, pad_index: u8) -> i8 {
        let s = self.pad_semitone_from_c(pad_index);
        clamp_pitch_semitones(clamp_i16_to_i8(s))
    }

    /// Absolute clamped MIDI note (`0..=127`) for `pad_index`.
    #[inline]
    pub const fn pad_midi_note(&self, pad_index: u8) -> u8 {
        let base = if self.base_midi_note > MAX_MIDI_NOTE {
            MAX_MIDI_NOTE
        } else {
            self.base_midi_note
        } as i16;
        clamp_i16_to_midi(base + self.pad_semitone_from_c(pad_index))
    }

    /// Generates up to 4 simultaneous chord semitone offsets and MIDI notes for `pad_index`.
    ///
    /// For diatonic / modal / pentatonic scales, `Triad`, `Seventh`, and `Ninth` stack scale
    /// degrees so every generated note remains strictly in-key. For `Chromatic`, standard major
    /// triad / Maj7 / add9 intervals are emitted. `Sus2`, `Sus4`, `Power`, and `Octave` emit
    /// exact fixed intervals. Optional `inversion` (`0..=3`) lifts the lowest voices up one octave.
    pub const fn pad_chord_voicing(&self, pad_index: u8) -> ChordVoicing {
        let base_note_i16 = (if self.base_midi_note > MAX_MIDI_NOTE {
            MAX_MIDI_NOTE
        } else {
            self.base_midi_note
        } as i16)
            + self.pad_semitone_from_c(pad_index);

        let deg = pad_index as usize;
        let base_deg_semi = self.scale.degree_semitones(deg);

        let (mut raw_offsets, len): ([i16; MAX_CHORD_VOICES], u8) = match self.chord {
            ChordType::Off => ([0, 0, 0, 0], 1),
            ChordType::Octave => ([0, 12, 0, 0], 2),
            ChordType::Sus2 => ([0, 2, 7, 0], 3),
            ChordType::Sus4 => ([0, 5, 7, 0], 3),
            ChordType::Power => ([0, 7, 12, 0], 3),
            ChordType::Triad => {
                if matches!(self.scale, ScaleKind::Chromatic) {
                    ([0, 4, 7, 0], 3)
                } else {
                    let o1 = self.scale.degree_semitones(deg + 2) - base_deg_semi;
                    let o2 = self.scale.degree_semitones(deg + 4) - base_deg_semi;
                    ([0, o1, o2, 0], 3)
                }
            }
            ChordType::Seventh => {
                if matches!(self.scale, ScaleKind::Chromatic) {
                    ([0, 4, 7, 11], 4)
                } else {
                    let o1 = self.scale.degree_semitones(deg + 2) - base_deg_semi;
                    let o2 = self.scale.degree_semitones(deg + 4) - base_deg_semi;
                    let o3 = self.scale.degree_semitones(deg + 6) - base_deg_semi;
                    ([0, o1, o2, o3], 4)
                }
            }
            ChordType::Ninth => {
                if matches!(self.scale, ScaleKind::Chromatic) {
                    ([0, 4, 7, 14], 4)
                } else {
                    let o1 = self.scale.degree_semitones(deg + 2) - base_deg_semi;
                    let o2 = self.scale.degree_semitones(deg + 4) - base_deg_semi;
                    let o3 = self.scale.degree_semitones(deg + 8) - base_deg_semi;
                    ([0, o1, o2, o3], 4)
                }
            }
        };

        // Sort initial chord offsets ascending before applying inversions.
        let len_usize = len as usize;
        let mut i = 1usize;
        while i < len_usize {
            let val = raw_offsets[i];
            let mut j = i;
            while j > 0 && raw_offsets[j - 1] > val {
                raw_offsets[j] = raw_offsets[j - 1];
                j -= 1;
            }
            raw_offsets[j] = val;
            i += 1;
        }
        // Apply chord inversion by moving the lowest voice up octaves until it strictly exceeds
        // the previous highest voice (prevents duplicate/unison notes for Octave/Power chords).
        let inv = (self.inversion as usize) % len_usize;
        let mut applied = 0usize;
        while applied < inv {
            let mut lifted = raw_offsets[0];
            let highest = raw_offsets[len_usize - 1];
            while lifted <= highest {
                lifted += 12;
            }
            raw_offsets[0] = lifted;
            let mut s = 1usize;
            while s < len_usize {
                let val = raw_offsets[s];
                let mut j = s;
                while j > 0 && raw_offsets[j - 1] > val {
                    raw_offsets[j] = raw_offsets[j - 1];
                    j -= 1;
                }
                raw_offsets[j] = val;
                s += 1;
            }
            applied += 1;
        }

        let mut offsets = [0i8; MAX_CHORD_VOICES];
        let mut midi_notes = [0u8; MAX_CHORD_VOICES];
        let mut v = 0usize;
        while v < len_usize {
            offsets[v] = clamp_i16_to_i8(raw_offsets[v]);
            midi_notes[v] = clamp_i16_to_midi(base_note_i16 + raw_offsets[v]);
            v += 1;
        }

        ChordVoicing {
            offsets,
            midi_notes,
            len,
        }
    }

    /// Snaps an arbitrary MIDI note (`0..=127`) to the nearest pitch inside the active scale.
    pub const fn quantize_midi_note(&self, midi_note: u8) -> u8 {
        let clamped = if midi_note > MAX_MIDI_NOTE {
            MAX_MIDI_NOTE
        } else {
            midi_note
        };
        if self.scale.contains_midi_note(self.root, clamped) {
            return clamped;
        }
        let mut delta = 1u8;
        while delta <= 11 {
            if clamped >= delta && self.scale.contains_midi_note(self.root, clamped - delta) {
                return clamped - delta;
            }
            if clamped + delta <= MAX_MIDI_NOTE
                && self.scale.contains_midi_note(self.root, clamped + delta)
            {
                return clamped + delta;
            }
            delta += 1;
        }
        clamped
    }
}

impl Default for ScaleEngine {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// Model-facing scale selector mirror (clean-room) with exact diminished intervals.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
#[repr(u8)]
pub enum ScaleType {
    #[default]
    Chromatic = 0,
    Major = 1,
    Minor = 2,
    Dorian = 3,
    Phrygian = 4,
    Lydian = 5,
    Mixolydian = 6,
    Locrian = 7,
    HarmonicMinor = 8,
    MelodicMinor = 9,
    PentatonicMajor = 10,
    PentatonicMinor = 11,
    Blues = 12,
    WholeTone = 13,
    Diminished = 14,
    Hirajoshi = 15,
}

impl ScaleKind {
    /// Lossless conversion to [`ScaleType`]; returns `None` for [`ScaleKind::PhrygianDominant`],
    /// which has no distinct `ScaleType` counterpart.
    #[inline]
    pub const fn to_scale_type(self) -> Option<ScaleType> {
        match self {
            Self::Chromatic => Some(ScaleType::Chromatic),
            Self::Major => Some(ScaleType::Major),
            Self::NaturalMinor => Some(ScaleType::Minor),
            Self::HarmonicMinor => Some(ScaleType::HarmonicMinor),
            Self::MelodicMinor => Some(ScaleType::MelodicMinor),
            Self::Dorian => Some(ScaleType::Dorian),
            Self::Phrygian => Some(ScaleType::Phrygian),
            Self::Lydian => Some(ScaleType::Lydian),
            Self::Mixolydian => Some(ScaleType::Mixolydian),
            Self::Locrian => Some(ScaleType::Locrian),
            Self::PentatonicMajor => Some(ScaleType::PentatonicMajor),
            Self::PentatonicMinor => Some(ScaleType::PentatonicMinor),
            Self::Blues => Some(ScaleType::Blues),
            Self::WholeTone => Some(ScaleType::WholeTone),
            Self::Hirajoshi => Some(ScaleType::Hirajoshi),
            Self::PhrygianDominant => None,
        }
    }
}

impl ScaleType {
    /// Lossless conversion to [`ScaleKind`]; returns `None` for [`ScaleType::Diminished`],
    /// which has no distinct `ScaleKind` counterpart.
    #[inline]
    pub const fn to_scale_kind(self) -> Option<ScaleKind> {
        match self {
            Self::Chromatic => Some(ScaleKind::Chromatic),
            Self::Major => Some(ScaleKind::Major),
            Self::Minor => Some(ScaleKind::NaturalMinor),
            Self::Dorian => Some(ScaleKind::Dorian),
            Self::Phrygian => Some(ScaleKind::Phrygian),
            Self::Lydian => Some(ScaleKind::Lydian),
            Self::Mixolydian => Some(ScaleKind::Mixolydian),
            Self::Locrian => Some(ScaleKind::Locrian),
            Self::HarmonicMinor => Some(ScaleKind::HarmonicMinor),
            Self::MelodicMinor => Some(ScaleKind::MelodicMinor),
            Self::PentatonicMajor => Some(ScaleKind::PentatonicMajor),
            Self::PentatonicMinor => Some(ScaleKind::PentatonicMinor),
            Self::Blues => Some(ScaleKind::Blues),
            Self::WholeTone => Some(ScaleKind::WholeTone),
            Self::Diminished => None,
            Self::Hirajoshi => Some(ScaleKind::Hirajoshi),
        }
    }

    /// Lossless conversion from [`ScaleKind`]; see [`ScaleKind::to_scale_type`].
    #[inline]
    pub const fn from_scale_kind(kind: ScaleKind) -> Option<Self> {
        kind.to_scale_type()
    }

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

#[cfg(test)]
mod scale_type_tests {
    use super::{ScaleKind, ScaleType, ALL_SCALES};

    #[test]
    fn diminished_exact_intervals() {
        assert_eq!(
            ScaleType::Diminished.intervals(),
            &[0, 2, 3, 5, 6, 8, 9, 11]
        );
    }

    #[test]
    fn scale_kind_and_scale_type_mapping_is_lossless() {
        for &kind in &ALL_SCALES {
            match kind.to_scale_type() {
                Some(st) => {
                    assert_eq!(st.intervals(), kind.intervals());
                    assert_eq!(st.to_scale_kind(), Some(kind));
                }
                None => assert_eq!(kind, ScaleKind::PhrygianDominant),
            }
        }
        for &st in &ScaleType::ALL {
            match st.to_scale_kind() {
                Some(kind) => {
                    assert_eq!(kind.intervals(), st.intervals());
                    assert_eq!(kind.to_scale_type(), Some(st));
                    assert_eq!(ScaleType::from_scale_kind(kind), Some(st));
                }
                None => assert_eq!(st, ScaleType::Diminished),
            }
        }
        assert_eq!(ScaleKind::Dorian.to_scale_type(), Some(ScaleType::Dorian));
        assert_eq!(ScaleType::Dorian.to_scale_kind(), Some(ScaleKind::Dorian));
        assert_eq!(ScaleType::Diminished.to_scale_kind(), None);
        assert_eq!(ScaleKind::PhrygianDominant.to_scale_type(), None);
        assert_eq!(
            ScaleType::from_scale_kind(ScaleKind::NaturalMinor),
            Some(ScaleType::Minor)
        );
    }

    #[test]
    fn degree_semitones_huge_degree_saturates_to_i16_max() {
        assert_eq!(ScaleKind::Major.degree_semitones(0), 0);
        assert_eq!(ScaleKind::Major.degree_semitones(1), 2);
        assert_eq!(ScaleKind::Major.degree_semitones(7), 12);
        assert_eq!(ScaleKind::Major.degree_semitones(100_000), i16::MAX);
        assert_eq!(
            ScaleKind::Major.degree_semitones(u32::MAX as usize),
            i16::MAX
        );
        assert_eq!(
            ScaleKind::Chromatic.degree_semitones(u32::MAX as usize),
            i16::MAX
        );
    }
}
