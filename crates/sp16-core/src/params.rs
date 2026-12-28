#![allow(clippy::module_name_repetitions)]

use core::fmt;

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub enum ParamCurve {
    Linear = 0,
    Exponential = 1,
    Bipolar = 2,
    Stepped = 3,
}

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub enum ParamUnit {
    Percent = 0,
    Decibels = 1,
    Hertz = 2,
    Milliseconds = 3,
    Semitones = 4,
    Ratio = 5,
    Raw = 6,
}

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub enum LockSlot {
    TrackVolume = 0,
    TrackPan = 1,
    TrackMute = 2,
    TrackSolo = 3,
    PitchCoarse = 4,
    PitchFine = 5,
    SampleStart = 6,
    SampleEnd = 7,
    LoopStart = 8,
    LoopEnd = 9,
    PlayMode = 10,
    Reverse = 11,
    AmpAttack = 12,
    AmpDecay = 13,
    AmpSustain = 14,
    AmpRelease = 15,
    FilterCutoff = 16,
    FilterResonance = 17,
    FilterType = 18,
    FilterDrive = 19,
    FilterEnvAmount = 20,
    LfoRate = 21,
    LfoDepth = 22,
    LfoShape = 23,
    LfoDest = 24,
    Fx1Type = 25,
    Fx1Param = 26,
    Fx1Mix = 27,
    Fx2Type = 28,
    Fx2Param = 29,
    Fx2Mix = 30,
    Fx3Type = 31,
    Fx3Param = 32,
    Fx3Mix = 33,
    SendDelay = 34,
    SendReverb = 35,
    SendReturn = 36,
    SeqRate = 37,
    SeqSwing = 38,
    SeqProbability = 39,
    SeqRatchet = 40,
    SeqRetriggerSpeed = 41,
    SeqGate = 42,
    MidiChannel = 43,
    MidiNote = 44,
    MidiVelocity = 45,
}

impl LockSlot {
    pub const COUNT: usize = 46;

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_index(index: usize) -> Option<Self> {
        if index >= Self::COUNT {
            return None;
        }
        Some(Self::from_index_unchecked(index))
    }

    #[inline]
    pub const fn from_index_unchecked(index: usize) -> Self {
        match index {
            0 => Self::TrackVolume,
            1 => Self::TrackPan,
            2 => Self::TrackMute,
            3 => Self::TrackSolo,
            4 => Self::PitchCoarse,
            5 => Self::PitchFine,
            6 => Self::SampleStart,
            7 => Self::SampleEnd,
            8 => Self::LoopStart,
            9 => Self::LoopEnd,
            10 => Self::PlayMode,
            11 => Self::Reverse,
            12 => Self::AmpAttack,
            13 => Self::AmpDecay,
            14 => Self::AmpSustain,
            15 => Self::AmpRelease,
            16 => Self::FilterCutoff,
            17 => Self::FilterResonance,
            18 => Self::FilterType,
            19 => Self::FilterDrive,
            20 => Self::FilterEnvAmount,
            21 => Self::LfoRate,
            22 => Self::LfoDepth,
            23 => Self::LfoShape,
            24 => Self::LfoDest,
            25 => Self::Fx1Type,
            26 => Self::Fx1Param,
            27 => Self::Fx1Mix,
            28 => Self::Fx2Type,
            29 => Self::Fx2Param,
            30 => Self::Fx2Mix,
            31 => Self::Fx3Type,
            32 => Self::Fx3Param,
            33 => Self::Fx3Mix,
            34 => Self::SendDelay,
            35 => Self::SendReverb,
            36 => Self::SendReturn,
            37 => Self::SeqRate,
            38 => Self::SeqSwing,
            39 => Self::SeqProbability,
            40 => Self::SeqRatchet,
            41 => Self::SeqRetriggerSpeed,
            42 => Self::SeqGate,
            43 => Self::MidiChannel,
            44 => Self::MidiNote,
            _ => Self::MidiVelocity,
        }
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TrackVolume => "TrackVolume",
            Self::TrackPan => "TrackPan",
            Self::TrackMute => "TrackMute",
            Self::TrackSolo => "TrackSolo",
            Self::PitchCoarse => "PitchCoarse",
            Self::PitchFine => "PitchFine",
            Self::SampleStart => "SampleStart",
            Self::SampleEnd => "SampleEnd",
            Self::LoopStart => "LoopStart",
            Self::LoopEnd => "LoopEnd",
            Self::PlayMode => "PlayMode",
            Self::Reverse => "Reverse",
            Self::AmpAttack => "AmpAttack",
            Self::AmpDecay => "AmpDecay",
            Self::AmpSustain => "AmpSustain",
            Self::AmpRelease => "AmpRelease",
            Self::FilterCutoff => "FilterCutoff",
            Self::FilterResonance => "FilterResonance",
            Self::FilterType => "FilterType",
            Self::FilterDrive => "FilterDrive",
            Self::FilterEnvAmount => "FilterEnvAmount",
            Self::LfoRate => "LfoRate",
            Self::LfoDepth => "LfoDepth",
            Self::LfoShape => "LfoShape",
            Self::LfoDest => "LfoDest",
            Self::Fx1Type => "Fx1Type",
            Self::Fx1Param => "Fx1Param",
            Self::Fx1Mix => "Fx1Mix",
            Self::Fx2Type => "Fx2Type",
            Self::Fx2Param => "Fx2Param",
            Self::Fx2Mix => "Fx2Mix",
            Self::Fx3Type => "Fx3Type",
            Self::Fx3Param => "Fx3Param",
            Self::Fx3Mix => "Fx3Mix",
            Self::SendDelay => "SendDelay",
            Self::SendReverb => "SendReverb",
            Self::SendReturn => "SendReturn",
            Self::SeqRate => "SeqRate",
            Self::SeqSwing => "SeqSwing",
            Self::SeqProbability => "SeqProbability",
            Self::SeqRatchet => "SeqRatchet",
            Self::SeqRetriggerSpeed => "SeqRetriggerSpeed",
            Self::SeqGate => "SeqGate",
            Self::MidiChannel => "MidiChannel",
            Self::MidiNote => "MidiNote",
            Self::MidiVelocity => "MidiVelocity",
        }
    }
}

impl fmt::Display for LockSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub enum ParamId {
    TrackVolume = 0,
    TrackPan = 1,
    TrackMute = 2,
    TrackSolo = 3,
    PitchCoarse = 4,
    PitchFine = 5,
    SampleStart = 6,
    SampleEnd = 7,
    LoopStart = 8,
    LoopEnd = 9,
    PlayMode = 10,
    Reverse = 11,
    AmpAttack = 12,
    AmpDecay = 13,
    AmpSustain = 14,
    AmpRelease = 15,
    FilterCutoff = 16,
    FilterResonance = 17,
    FilterType = 18,
    FilterDrive = 19,
    FilterEnvAmount = 20,
    LfoRate = 21,
    LfoDepth = 22,
    LfoShape = 23,
    LfoDest = 24,
    Fx1Type = 25,
    Fx1Param = 26,
    Fx1Mix = 27,
    Fx2Type = 28,
    Fx2Param = 29,
    Fx2Mix = 30,
    Fx3Type = 31,
    Fx3Param = 32,
    Fx3Mix = 33,
    SendDelay = 34,
    SendReverb = 35,
    SendReturn = 36,
    SeqRate = 37,
    SeqSwing = 38,
    SeqProbability = 39,
    SeqRatchet = 40,
    SeqRetriggerSpeed = 41,
    SeqGate = 42,
    MidiChannel = 43,
    MidiNote = 44,
    MidiVelocity = 45,
}

impl ParamId {
    pub const COUNT: usize = 46;

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_index(index: usize) -> Option<Self> {
        if index >= Self::COUNT {
            return None;
        }
        Some(Self::from_index_unchecked(index))
    }

    #[inline]
    pub const fn from_index_unchecked(index: usize) -> Self {
        match index {
            0 => Self::TrackVolume,
            1 => Self::TrackPan,
            2 => Self::TrackMute,
            3 => Self::TrackSolo,
            4 => Self::PitchCoarse,
            5 => Self::PitchFine,
            6 => Self::SampleStart,
            7 => Self::SampleEnd,
            8 => Self::LoopStart,
            9 => Self::LoopEnd,
            10 => Self::PlayMode,
            11 => Self::Reverse,
            12 => Self::AmpAttack,
            13 => Self::AmpDecay,
            14 => Self::AmpSustain,
            15 => Self::AmpRelease,
            16 => Self::FilterCutoff,
            17 => Self::FilterResonance,
            18 => Self::FilterType,
            19 => Self::FilterDrive,
            20 => Self::FilterEnvAmount,
            21 => Self::LfoRate,
            22 => Self::LfoDepth,
            23 => Self::LfoShape,
            24 => Self::LfoDest,
            25 => Self::Fx1Type,
            26 => Self::Fx1Param,
            27 => Self::Fx1Mix,
            28 => Self::Fx2Type,
            29 => Self::Fx2Param,
            30 => Self::Fx2Mix,
            31 => Self::Fx3Type,
            32 => Self::Fx3Param,
            33 => Self::Fx3Mix,
            34 => Self::SendDelay,
            35 => Self::SendReverb,
            36 => Self::SendReturn,
            37 => Self::SeqRate,
            38 => Self::SeqSwing,
            39 => Self::SeqProbability,
            40 => Self::SeqRatchet,
            41 => Self::SeqRetriggerSpeed,
            42 => Self::SeqGate,
            43 => Self::MidiChannel,
            44 => Self::MidiNote,
            _ => Self::MidiVelocity,
        }
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TrackVolume => "TrackVolume",
            Self::TrackPan => "TrackPan",
            Self::TrackMute => "TrackMute",
            Self::TrackSolo => "TrackSolo",
            Self::PitchCoarse => "PitchCoarse",
            Self::PitchFine => "PitchFine",
            Self::SampleStart => "SampleStart",
            Self::SampleEnd => "SampleEnd",
            Self::LoopStart => "LoopStart",
            Self::LoopEnd => "LoopEnd",
            Self::PlayMode => "PlayMode",
            Self::Reverse => "Reverse",
            Self::AmpAttack => "AmpAttack",
            Self::AmpDecay => "AmpDecay",
            Self::AmpSustain => "AmpSustain",
            Self::AmpRelease => "AmpRelease",
            Self::FilterCutoff => "FilterCutoff",
            Self::FilterResonance => "FilterResonance",
            Self::FilterType => "FilterType",
            Self::FilterDrive => "FilterDrive",
            Self::FilterEnvAmount => "FilterEnvAmount",
            Self::LfoRate => "LfoRate",
            Self::LfoDepth => "LfoDepth",
            Self::LfoShape => "LfoShape",
            Self::LfoDest => "LfoDest",
            Self::Fx1Type => "Fx1Type",
            Self::Fx1Param => "Fx1Param",
            Self::Fx1Mix => "Fx1Mix",
            Self::Fx2Type => "Fx2Type",
            Self::Fx2Param => "Fx2Param",
            Self::Fx2Mix => "Fx2Mix",
            Self::Fx3Type => "Fx3Type",
            Self::Fx3Param => "Fx3Param",
            Self::Fx3Mix => "Fx3Mix",
            Self::SendDelay => "SendDelay",
            Self::SendReverb => "SendReverb",
            Self::SendReturn => "SendReturn",
            Self::SeqRate => "SeqRate",
            Self::SeqSwing => "SeqSwing",
            Self::SeqProbability => "SeqProbability",
            Self::SeqRatchet => "SeqRatchet",
            Self::SeqRetriggerSpeed => "SeqRetriggerSpeed",
            Self::SeqGate => "SeqGate",
            Self::MidiChannel => "MidiChannel",
            Self::MidiNote => "MidiNote",
            Self::MidiVelocity => "MidiVelocity",
        }
    }
}

impl fmt::Display for ParamId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ParamSpec {
    pub id: ParamId,
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default_val: f32,
    pub curve: ParamCurve,
    pub unit: ParamUnit,
    pub lock_slot: Option<LockSlot>,
}

impl ParamSpec {
    #[inline]
    pub const fn range(self) -> f32 {
        self.max - self.min
    }
}

#[allow(clippy::too_many_arguments)]
const fn ps(
    id: ParamId,
    name: &'static str,
    min: f32,
    max: f32,
    default_val: f32,
    curve: ParamCurve,
    unit: ParamUnit,
    lock_slot: Option<LockSlot>,
) -> ParamSpec {
    ParamSpec {
        id,
        name,
        min,
        max,
        default_val,
        curve,
        unit,
        lock_slot,
    }
}

pub const PARAM_SPECS: [ParamSpec; ParamId::COUNT] = [
    ps(
        ParamId::TrackVolume,
        "TrackVolume",
        0.0,
        1.0,
        0.8,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::TrackVolume),
    ),
    ps(
        ParamId::TrackPan,
        "TrackPan",
        -1.0,
        1.0,
        0.0,
        ParamCurve::Bipolar,
        ParamUnit::Raw,
        Some(LockSlot::TrackPan),
    ),
    ps(
        ParamId::TrackMute,
        "TrackMute",
        0.0,
        1.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::TrackMute),
    ),
    ps(
        ParamId::TrackSolo,
        "TrackSolo",
        0.0,
        1.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::TrackSolo),
    ),
    ps(
        ParamId::PitchCoarse,
        "PitchCoarse",
        -24.0,
        24.0,
        0.0,
        ParamCurve::Bipolar,
        ParamUnit::Semitones,
        Some(LockSlot::PitchCoarse),
    ),
    ps(
        ParamId::PitchFine,
        "PitchFine",
        -100.0,
        100.0,
        0.0,
        ParamCurve::Bipolar,
        ParamUnit::Raw,
        Some(LockSlot::PitchFine),
    ),
    ps(
        ParamId::SampleStart,
        "SampleStart",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::SampleStart),
    ),
    ps(
        ParamId::SampleEnd,
        "SampleEnd",
        0.0,
        1.0,
        1.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::SampleEnd),
    ),
    ps(
        ParamId::LoopStart,
        "LoopStart",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::LoopStart),
    ),
    ps(
        ParamId::LoopEnd,
        "LoopEnd",
        0.0,
        1.0,
        1.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::LoopEnd),
    ),
    ps(
        ParamId::PlayMode,
        "PlayMode",
        0.0,
        3.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::PlayMode),
    ),
    ps(
        ParamId::Reverse,
        "Reverse",
        0.0,
        1.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::Reverse),
    ),
    ps(
        ParamId::AmpAttack,
        "AmpAttack",
        0.0,
        10_000.0,
        5.0,
        ParamCurve::Exponential,
        ParamUnit::Milliseconds,
        Some(LockSlot::AmpAttack),
    ),
    ps(
        ParamId::AmpDecay,
        "AmpDecay",
        0.0,
        10_000.0,
        120.0,
        ParamCurve::Exponential,
        ParamUnit::Milliseconds,
        Some(LockSlot::AmpDecay),
    ),
    ps(
        ParamId::AmpSustain,
        "AmpSustain",
        0.0,
        1.0,
        0.8,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::AmpSustain),
    ),
    ps(
        ParamId::AmpRelease,
        "AmpRelease",
        0.0,
        20_000.0,
        200.0,
        ParamCurve::Exponential,
        ParamUnit::Milliseconds,
        Some(LockSlot::AmpRelease),
    ),
    ps(
        ParamId::FilterCutoff,
        "FilterCutoff",
        20.0,
        20_000.0,
        20_000.0,
        ParamCurve::Exponential,
        ParamUnit::Hertz,
        Some(LockSlot::FilterCutoff),
    ),
    ps(
        ParamId::FilterResonance,
        "FilterResonance",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::FilterResonance),
    ),
    ps(
        ParamId::FilterType,
        "FilterType",
        0.0,
        3.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::FilterType),
    ),
    ps(
        ParamId::FilterDrive,
        "FilterDrive",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::FilterDrive),
    ),
    ps(
        ParamId::FilterEnvAmount,
        "FilterEnvAmount",
        -1.0,
        1.0,
        0.0,
        ParamCurve::Bipolar,
        ParamUnit::Raw,
        Some(LockSlot::FilterEnvAmount),
    ),
    ps(
        ParamId::LfoRate,
        "LfoRate",
        0.01,
        30.0,
        1.0,
        ParamCurve::Exponential,
        ParamUnit::Hertz,
        Some(LockSlot::LfoRate),
    ),
    ps(
        ParamId::LfoDepth,
        "LfoDepth",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::LfoDepth),
    ),
    ps(
        ParamId::LfoShape,
        "LfoShape",
        0.0,
        4.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::LfoShape),
    ),
    ps(
        ParamId::LfoDest,
        "LfoDest",
        0.0,
        15.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::LfoDest),
    ),
    ps(
        ParamId::Fx1Type,
        "Fx1Type",
        0.0,
        15.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::Fx1Type),
    ),
    ps(
        ParamId::Fx1Param,
        "Fx1Param",
        0.0,
        1.0,
        0.5,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::Fx1Param),
    ),
    ps(
        ParamId::Fx1Mix,
        "Fx1Mix",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::Fx1Mix),
    ),
    ps(
        ParamId::Fx2Type,
        "Fx2Type",
        0.0,
        15.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::Fx2Type),
    ),
    ps(
        ParamId::Fx2Param,
        "Fx2Param",
        0.0,
        1.0,
        0.5,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::Fx2Param),
    ),
    ps(
        ParamId::Fx2Mix,
        "Fx2Mix",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::Fx2Mix),
    ),
    ps(
        ParamId::Fx3Type,
        "Fx3Type",
        0.0,
        15.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::Fx3Type),
    ),
    ps(
        ParamId::Fx3Param,
        "Fx3Param",
        0.0,
        1.0,
        0.5,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::Fx3Param),
    ),
    ps(
        ParamId::Fx3Mix,
        "Fx3Mix",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::Fx3Mix),
    ),
    ps(
        ParamId::SendDelay,
        "SendDelay",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::SendDelay),
    ),
    ps(
        ParamId::SendReverb,
        "SendReverb",
        0.0,
        1.0,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::SendReverb),
    ),
    ps(
        ParamId::SendReturn,
        "SendReturn",
        0.0,
        1.0,
        1.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::SendReturn),
    ),
    ps(
        ParamId::SeqRate,
        "SeqRate",
        0.125,
        8.0,
        1.0,
        ParamCurve::Stepped,
        ParamUnit::Ratio,
        Some(LockSlot::SeqRate),
    ),
    ps(
        ParamId::SeqSwing,
        "SeqSwing",
        0.0,
        0.75,
        0.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::SeqSwing),
    ),
    ps(
        ParamId::SeqProbability,
        "SeqProbability",
        0.0,
        1.0,
        1.0,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::SeqProbability),
    ),
    ps(
        ParamId::SeqRatchet,
        "SeqRatchet",
        1.0,
        8.0,
        1.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::SeqRatchet),
    ),
    ps(
        ParamId::SeqRetriggerSpeed,
        "SeqRetriggerSpeed",
        0.0,
        5.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::SeqRetriggerSpeed),
    ),
    ps(
        ParamId::SeqGate,
        "SeqGate",
        0.0,
        1.0,
        0.8,
        ParamCurve::Linear,
        ParamUnit::Percent,
        Some(LockSlot::SeqGate),
    ),
    ps(
        ParamId::MidiChannel,
        "MidiChannel",
        0.0,
        16.0,
        0.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::MidiChannel),
    ),
    ps(
        ParamId::MidiNote,
        "MidiNote",
        0.0,
        127.0,
        60.0,
        ParamCurve::Stepped,
        ParamUnit::Raw,
        Some(LockSlot::MidiNote),
    ),
    ps(
        ParamId::MidiVelocity,
        "MidiVelocity",
        1.0,
        127.0,
        100.0,
        ParamCurve::Linear,
        ParamUnit::Raw,
        Some(LockSlot::MidiVelocity),
    ),
];

#[inline]
fn finite_or(default: f32, value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        default
    }
}

#[inline]
pub fn clamp_param(id: ParamId, value: f32) -> f32 {
    let spec = param_spec(id);
    let value = finite_or(spec.default_val, value);
    if value < spec.min {
        spec.min
    } else if value > spec.max {
        spec.max
    } else {
        value
    }
}

#[inline]
pub fn normalize(id: ParamId, value: f32) -> f32 {
    let spec = param_spec(id);
    let value = clamp_param(id, value);
    let range = spec.range();
    if range <= 0.0 {
        return 0.0;
    }
    let norm = (value - spec.min) / range;
    norm.clamp(0.0, 1.0)
}

#[inline]
pub fn denormalize(id: ParamId, normalized: f32) -> f32 {
    let spec = param_spec(id);
    let normalized = finite_or(0.0, normalized).clamp(0.0, 1.0);
    let value = spec.min + normalized * spec.range();
    clamp_param(id, value)
}

#[inline]
pub const fn param_spec(id: ParamId) -> ParamSpec {
    PARAM_SPECS[id.index()]
}

#[inline]
pub const fn param_by_lock_slot(slot: LockSlot) -> Option<ParamId> {
    Some(match slot {
        LockSlot::TrackVolume => ParamId::TrackVolume,
        LockSlot::TrackPan => ParamId::TrackPan,
        LockSlot::TrackMute => ParamId::TrackMute,
        LockSlot::TrackSolo => ParamId::TrackSolo,
        LockSlot::PitchCoarse => ParamId::PitchCoarse,
        LockSlot::PitchFine => ParamId::PitchFine,
        LockSlot::SampleStart => ParamId::SampleStart,
        LockSlot::SampleEnd => ParamId::SampleEnd,
        LockSlot::LoopStart => ParamId::LoopStart,
        LockSlot::LoopEnd => ParamId::LoopEnd,
        LockSlot::PlayMode => ParamId::PlayMode,
        LockSlot::Reverse => ParamId::Reverse,
        LockSlot::AmpAttack => ParamId::AmpAttack,
        LockSlot::AmpDecay => ParamId::AmpDecay,
        LockSlot::AmpSustain => ParamId::AmpSustain,
        LockSlot::AmpRelease => ParamId::AmpRelease,
        LockSlot::FilterCutoff => ParamId::FilterCutoff,
        LockSlot::FilterResonance => ParamId::FilterResonance,
        LockSlot::FilterType => ParamId::FilterType,
        LockSlot::FilterDrive => ParamId::FilterDrive,
        LockSlot::FilterEnvAmount => ParamId::FilterEnvAmount,
        LockSlot::LfoRate => ParamId::LfoRate,
        LockSlot::LfoDepth => ParamId::LfoDepth,
        LockSlot::LfoShape => ParamId::LfoShape,
        LockSlot::LfoDest => ParamId::LfoDest,
        LockSlot::Fx1Type => ParamId::Fx1Type,
        LockSlot::Fx1Param => ParamId::Fx1Param,
        LockSlot::Fx1Mix => ParamId::Fx1Mix,
        LockSlot::Fx2Type => ParamId::Fx2Type,
        LockSlot::Fx2Param => ParamId::Fx2Param,
        LockSlot::Fx2Mix => ParamId::Fx2Mix,
        LockSlot::Fx3Type => ParamId::Fx3Type,
        LockSlot::Fx3Param => ParamId::Fx3Param,
        LockSlot::Fx3Mix => ParamId::Fx3Mix,
        LockSlot::SendDelay => ParamId::SendDelay,
        LockSlot::SendReverb => ParamId::SendReverb,
        LockSlot::SendReturn => ParamId::SendReturn,
        LockSlot::SeqRate => ParamId::SeqRate,
        LockSlot::SeqSwing => ParamId::SeqSwing,
        LockSlot::SeqProbability => ParamId::SeqProbability,
        LockSlot::SeqRatchet => ParamId::SeqRatchet,
        LockSlot::SeqRetriggerSpeed => ParamId::SeqRetriggerSpeed,
        LockSlot::SeqGate => ParamId::SeqGate,
        LockSlot::MidiChannel => ParamId::MidiChannel,
        LockSlot::MidiNote => ParamId::MidiNote,
        LockSlot::MidiVelocity => ParamId::MidiVelocity,
    })
}

#[inline]
pub const fn lock_slot_for_param(id: ParamId) -> Option<LockSlot> {
    param_spec(id).lock_slot
}
