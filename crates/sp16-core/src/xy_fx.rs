//! Shared XY FX types for the SP-16 `22`-mode performance pad (`#![no_std]`).

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum XyTrackGroup {
    #[default]
    All = 0xFFFF,
    Output,
    GroupA,
    GroupB,
}

impl XyTrackGroup {
    #[inline]
    pub fn resolve_track_mask(self, output_mask: u16, group_a_mask: u16, group_b_mask: u16) -> u16 {
        match self {
            XyTrackGroup::All => 0xFFFF,
            XyTrackGroup::Output => output_mask,
            XyTrackGroup::GroupA => group_a_mask,
            XyTrackGroup::GroupB => group_b_mask,
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
#[repr(u8)]
pub enum XyFxMode {
    #[default]
    Filter = 0,
    Delay = 1,
    Reverb = 2,
    Flanger = 3,
    Phaser = 4,
    LoFi = 5,
    Distortion = 6,
    Chorus = 7,
    VintagePitch = 8,
    Looper = 9,
    FilterReverb = 10,
    FilterDelay = 11,
    NoiseSweep = 12,
    SynthSweep = 13,
    BeatRepeat = 14,
    Gate = 15,
    TapeStop = 16,
    EchoOut = 17,
    Spiral = 18,
    PingPong = 19,
    FreqShifter = 20,
    Resonator = 21,
}

impl XyFxMode {
    pub const COUNT: usize = 22;
    pub const ALL: [XyFxMode; 22] = [
        XyFxMode::Filter,
        XyFxMode::Delay,
        XyFxMode::Reverb,
        XyFxMode::Flanger,
        XyFxMode::Phaser,
        XyFxMode::LoFi,
        XyFxMode::Distortion,
        XyFxMode::Chorus,
        XyFxMode::VintagePitch,
        XyFxMode::Looper,
        XyFxMode::FilterReverb,
        XyFxMode::FilterDelay,
        XyFxMode::NoiseSweep,
        XyFxMode::SynthSweep,
        XyFxMode::BeatRepeat,
        XyFxMode::Gate,
        XyFxMode::TapeStop,
        XyFxMode::EchoOut,
        XyFxMode::Spiral,
        XyFxMode::PingPong,
        XyFxMode::FreqShifter,
        XyFxMode::Resonator,
    ];

    #[inline]
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Filter),
            1 => Some(Self::Delay),
            2 => Some(Self::Reverb),
            3 => Some(Self::Flanger),
            4 => Some(Self::Phaser),
            5 => Some(Self::LoFi),
            6 => Some(Self::Distortion),
            7 => Some(Self::Chorus),
            8 => Some(Self::VintagePitch),
            9 => Some(Self::Looper),
            10 => Some(Self::FilterReverb),
            11 => Some(Self::FilterDelay),
            12 => Some(Self::NoiseSweep),
            13 => Some(Self::SynthSweep),
            14 => Some(Self::BeatRepeat),
            15 => Some(Self::Gate),
            16 => Some(Self::TapeStop),
            17 => Some(Self::EchoOut),
            18 => Some(Self::Spiral),
            19 => Some(Self::PingPong),
            20 => Some(Self::FreqShifter),
            21 => Some(Self::Resonator),
            _ => None,
        }
    }

    #[inline]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Filter => "Filter",
            Self::Delay => "Delay",
            Self::Reverb => "Reverb",
            Self::Flanger => "Flanger",
            Self::Phaser => "Phaser",
            Self::LoFi => "Lo-Fi",
            Self::Distortion => "Distortion",
            Self::Chorus => "Chorus",
            Self::VintagePitch => "Vintage Pitch",
            Self::Looper => "Looper",
            Self::FilterReverb => "Filter Reverb",
            Self::FilterDelay => "Filter Delay",
            Self::NoiseSweep => "Noise Sweep",
            Self::SynthSweep => "Synth Sweep",
            Self::BeatRepeat => "Beat Repeat",
            Self::Gate => "Gate",
            Self::TapeStop => "Tape Stop",
            Self::EchoOut => "Echo Out",
            Self::Spiral => "Spiral",
            Self::PingPong => "Ping Pong",
            Self::FreqShifter => "Freq Shifter",
            Self::Resonator => "Resonator",
        }
    }

    #[inline]
    pub fn id(&self) -> &'static str {
        match self {
            Self::Filter => "filter",
            Self::Delay => "delay",
            Self::Reverb => "reverb",
            Self::Flanger => "flanger",
            Self::Phaser => "phaser",
            Self::LoFi => "lofi",
            Self::Distortion => "distortion",
            Self::Chorus => "chorus",
            Self::VintagePitch => "vintage_pitch",
            Self::Looper => "looper",
            Self::FilterReverb => "filter_reverb",
            Self::FilterDelay => "filter_delay",
            Self::NoiseSweep => "noise_sweep",
            Self::SynthSweep => "synth_sweep",
            Self::BeatRepeat => "beat_repeat",
            Self::Gate => "gate",
            Self::TapeStop => "tape_stop",
            Self::EchoOut => "echo_out",
            Self::Spiral => "spiral",
            Self::PingPong => "ping_pong",
            Self::FreqShifter => "freq_shifter",
            Self::Resonator => "resonator",
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum XyFxTarget {
    #[default]
    Master,
    Rack(u8),
    SendA,
    SendB,
    Track {
        rack: u8,
        track: u8,
    },
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct XyFxParams {
    pub mode: XyFxMode,
    pub x: f32,
    pub y: f32,
    pub touch: bool,
    pub hold: bool,
    pub latch: bool,
    pub mix: f32,
    pub strip_enabled: bool,
    pub target: XyFxTarget,
    pub bypass: bool,
    pub release_ms: f32,
    pub reverse: bool,
    pub limiter: bool,
    pub looper_speed: f32,
    pub track_mask: u16,
    pub x_param: u8,
    pub y_param: u8,
    pub option: u8,
    pub track_group: XyTrackGroup,
    pub target_rack: u8,
    pub looper_active: bool,
}

impl Default for XyFxParams {
    fn default() -> Self {
        Self {
            mode: XyFxMode::Filter,
            x: 0.5,
            y: 0.5,
            touch: false,
            hold: false,
            latch: false,
            mix: 1.0,
            strip_enabled: false,
            target: XyFxTarget::Master,
            bypass: false,
            release_ms: 120.0,
            reverse: false,
            limiter: true,
            looper_speed: 1.0,
            track_mask: 0xFFFF,
            x_param: 0,
            y_param: 1,
            option: 0,
            track_group: XyTrackGroup::All,
            target_rack: 0,
            looper_active: false,
        }
    }
}

impl XyFxParams {
    #[inline]
    pub fn active(&self) -> bool {
        self.touch || self.hold || self.latch
    }
}

#[cfg(test)]
mod xy_fx_tests {
    use super::*;

    #[test]
    fn xy_track_group_all_resolves_to_0xffff() {
        let mask = XyTrackGroup::All.resolve_track_mask(0x1234, 0x5678, 0x9ABC);
        assert_eq!(mask, 0xFFFF);
    }

    #[test]
    fn xy_track_group_output_resolves_to_output_mask() {
        let mask = XyTrackGroup::Output.resolve_track_mask(0xABCD, 0x1111, 0x2222);
        assert_eq!(mask, 0xABCD);
    }

    #[test]
    fn xy_track_group_group_a_resolves_to_group_a_mask() {
        let mask = XyTrackGroup::GroupA.resolve_track_mask(0xABCD, 0x1111, 0x2222);
        assert_eq!(mask, 0x1111);
    }

    #[test]
    fn xy_track_group_group_b_resolves_to_group_b_mask() {
        let mask = XyTrackGroup::GroupB.resolve_track_mask(0xABCD, 0x1111, 0x2222);
        assert_eq!(mask, 0x2222);
    }

    #[test]
    fn xy_track_group_default_is_all() {
        let group = XyTrackGroup::default();
        assert_eq!(group, XyTrackGroup::All);
        let mask = group.resolve_track_mask(0x1111, 0x2222, 0x3333);
        assert_eq!(mask, 0xFFFF);
    }

    #[test]
    fn xy_fx_params_extended_defaults_are_stable() {
        let p = XyFxParams::default();
        assert_eq!(p.x_param, 0);
        assert_eq!(p.y_param, 1);
        assert_eq!(p.option, 0);
        assert!(!p.reverse);
        assert!(p.limiter);
        assert_eq!(p.track_group, XyTrackGroup::All);
        assert_eq!(p.target_rack, 0);
        assert!(!p.looper_active);
        assert_eq!(p.looper_speed, 1.0);
        // preserved existing defaults
        assert_eq!(p.mode, XyFxMode::Filter);
        assert_eq!(p.x, 0.5);
        assert_eq!(p.y, 0.5);
        assert!(!p.touch);
        assert_eq!(p.track_mask, 0xFFFF);
    }

    #[test]
    fn xy_fx_params_extended_fields_roundtrip_in_struct_update() {
        let mut p = XyFxParams {
            x_param: 3,
            y_param: 4,
            option: 2,
            reverse: true,
            limiter: false,
            track_group: XyTrackGroup::GroupA,
            target_rack: 5,
            looper_active: true,
            looper_speed: 0.5,
            ..Default::default()
        };
        assert_eq!(p.x_param, 3);
        assert_eq!(p.y_param, 4);
        assert_eq!(p.option, 2);
        assert!(p.reverse);
        assert!(!p.limiter);
        assert_eq!(p.track_group, XyTrackGroup::GroupA);
        assert_eq!(p.target_rack, 5);
        assert!(p.looper_active);
        assert_eq!(p.looper_speed, 0.5);
        // existing behavior unaffected
        assert!(!p.active());
        p.touch = true;
        assert!(p.active());
    }
}
