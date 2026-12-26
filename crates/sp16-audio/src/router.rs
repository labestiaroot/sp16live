//! 2D `16x16` Track Output Router (`OutputRouter`) with clickless 64-sample
//! `SelectorFade` transitions and Triple-SSI AK4458 16-channel TDM256 slot layout.

use sp16_core::{RackId, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_dsp::{scrub_f32, scrub_non_finite_block, SelectorFade, BLOCK_FRAMES};

/// Total TDM256 channels on `SSI1` (`hw:ak4458audio,0`).
pub const TDM_CHANNELS: usize = 16;

// Verified SP-16 AK4458 TDM256 even stereo slot pairs (`SP16-HARDWARE-TRUTH-612.md`).
pub const TDM_SLOT_OUT78_L: usize = 0;
pub const TDM_SLOT_OUT78_R: usize = 2;
pub const TDM_SLOT_OUT56_L: usize = 4;
pub const TDM_SLOT_OUT56_R: usize = 6;
pub const TDM_SLOT_OUT34_L: usize = 8;
pub const TDM_SLOT_OUT34_R: usize = 10;
pub const TDM_SLOT_MAIN_L: usize = 12;
pub const TDM_SLOT_MAIN_R: usize = 14;

/// Canonical per-track audio routing destination (`PRD §3.1`, `WF-05`).
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum OutputRoute {
    /// Routes through the Track's parent Rack Bus -> Master Bus -> TDM 12/14 & Main Monitor.
    #[default]
    Main = 0,
    /// Direct stereo output to TDM slots 12/14 (Out 1-2).
    Out12 = 1,
    /// Direct stereo output to TDM slots 8/10 (Out 3-4).
    Out34 = 2,
    /// Direct stereo output to TDM slots 4/6 (Out 5-6).
    Out56 = 3,
    /// Direct stereo output to TDM slots 0/2 (Out 7-8).
    Out78 = 4,
    /// Headphone Cue stereo bus (`hw:ak4452audio,0` PHONES).
    Cue = 5,
}

impl OutputRoute {
    pub const ALL: [Self; 6] = [
        Self::Main,
        Self::Out12,
        Self::Out34,
        Self::Out56,
        Self::Out78,
        Self::Cue,
    ];

    #[inline]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Main,
            1 => Self::Out12,
            2 => Self::Out34,
            3 => Self::Out56,
            4 => Self::Out78,
            5 => Self::Cue,
            _ => Self::Main,
        }
    }

    /// Returns the AK4458 TDM256 `(left_ch, right_ch)` slot pair for direct TDM routes.
    #[inline]
    pub const fn tdm_slot_pair(self) -> Option<(usize, usize)> {
        match self {
            Self::Main | Self::Out12 => Some((TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R)),
            Self::Out34 => Some((TDM_SLOT_OUT34_L, TDM_SLOT_OUT34_R)),
            Self::Out56 => Some((TDM_SLOT_OUT56_L, TDM_SLOT_OUT56_R)),
            Self::Out78 => Some((TDM_SLOT_OUT78_L, TDM_SLOT_OUT78_R)),
            Self::Cue => None,
        }
    }
}

/// Complete 64-frame output set emitted by a single RT audio block.
#[derive(Clone, Debug)]
pub struct BlockOutput {
    /// 16-channel TDM256 bus buffer (`[[f32; 64]; 16]`).
    pub tdm: [[f32; BLOCK_FRAMES]; TDM_CHANNELS],
    /// Stereo Main L/R monitor buffer (`[f32; 64]` × 2).
    pub main_l: [f32; BLOCK_FRAMES],
    pub main_r: [f32; BLOCK_FRAMES],
    /// Stereo Cue L/R monitor buffer (`[f32; 64]` × 2).
    pub cue_l: [f32; BLOCK_FRAMES],
    pub cue_r: [f32; BLOCK_FRAMES],
}

impl BlockOutput {
    pub const fn silent() -> Self {
        Self {
            tdm: [[0.0; BLOCK_FRAMES]; TDM_CHANNELS],
            main_l: [0.0; BLOCK_FRAMES],
            main_r: [0.0; BLOCK_FRAMES],
            cue_l: [0.0; BLOCK_FRAMES],
            cue_r: [0.0; BLOCK_FRAMES],
        }
    }

    /// Zero all TDM, Main, and Cue channels in-place.
    pub fn clear(&mut self) {
        for ch in &mut self.tdm {
            ch.fill(0.0);
        }
        self.main_l.fill(0.0);
        self.main_r.fill(0.0);
        self.cue_l.fill(0.0);
        self.cue_r.fill(0.0);
    }

    /// Scrub every channel through `sp16_dsp::scrub_non_finite_block` so zero
    /// NaNs, Infs, or subnormals ever leave the audio engine.
    pub fn scrub_all(&mut self) -> usize {
        let mut scrubbed = 0usize;
        for ch in &mut self.tdm {
            scrubbed += scrub_non_finite_block(ch);
        }
        scrubbed += scrub_non_finite_block(&mut self.main_l);
        scrubbed += scrub_non_finite_block(&mut self.main_r);
        scrubbed += scrub_non_finite_block(&mut self.cue_l);
        scrubbed += scrub_non_finite_block(&mut self.cue_r);
        scrubbed
    }

    /// Write interleaved stereo Main L/R samples into `dst` (at least `128` floats).
    pub fn copy_main_interleaved(&self, dst: &mut [f32; BLOCK_FRAMES * 2]) {
        for i in 0..BLOCK_FRAMES {
            dst[i * 2] = self.main_l[i];
            dst[i * 2 + 1] = self.main_r[i];
        }
    }
}

impl Default for BlockOutput {
    fn default() -> Self {
        Self::silent()
    }
}

/// 2D `[[OutputRoute; 16]; 16]` routing matrix with per-cell 64-sample
/// [`SelectorFade`] equal-power clickless route switching.
#[derive(Clone, Debug)]
pub struct OutputRouter {
    routes: [[OutputRoute; TRACK_COUNT]; RACK_COUNT],
    fades: [[SelectorFade; TRACK_COUNT]; RACK_COUNT],
}

impl OutputRouter {
    pub const fn new() -> Self {
        Self {
            routes: [[OutputRoute::Main; TRACK_COUNT]; RACK_COUNT],
            fades: [[SelectorFade::with_route(OutputRoute::Main as u8); TRACK_COUNT]; RACK_COUNT],
        }
    }

    #[inline]
    pub const fn route(&self, rack: RackId, track: TrackId) -> OutputRoute {
        self.routes[rack.index()][track.index()]
    }

    #[inline]
    pub const fn is_fading(&self, rack: RackId, track: TrackId) -> bool {
        self.fades[rack.index()][track.index()].is_fading()
    }

    /// Switch `(rack, track)` to `next_route`, arming a 64-sample equal-power
    /// crossfade if the destination changed.
    #[inline]
    pub fn set_route(&mut self, rack: RackId, track: TrackId, next_route: OutputRoute) {
        let r = rack.index();
        let t = track.index();
        self.routes[r][t] = next_route;
        self.fades[r][t].switch_to(next_route as u8);
    }

    /// Immediately settle all fades on their current routes.
    pub fn reset_fades(&mut self) {
        for row in &mut self.fades {
            for fade in row {
                fade.reset();
            }
        }
    }

    #[inline]
    fn accumulate_sample(
        route: OutputRoute,
        idx: usize,
        l: f32,
        r: f32,
        rack_l: &mut [f32; BLOCK_FRAMES],
        rack_r: &mut [f32; BLOCK_FRAMES],
        out: &mut BlockOutput,
    ) {
        match route {
            OutputRoute::Main => {
                rack_l[idx] = scrub_f32(rack_l[idx] + l);
                rack_r[idx] = scrub_f32(rack_r[idx] + r);
            }
            OutputRoute::Out12 => {
                out.tdm[TDM_SLOT_MAIN_L][idx] = scrub_f32(out.tdm[TDM_SLOT_MAIN_L][idx] + l);
                out.tdm[TDM_SLOT_MAIN_R][idx] = scrub_f32(out.tdm[TDM_SLOT_MAIN_R][idx] + r);
                out.main_l[idx] = scrub_f32(out.main_l[idx] + l);
                out.main_r[idx] = scrub_f32(out.main_r[idx] + r);
            }
            OutputRoute::Out34 => {
                out.tdm[TDM_SLOT_OUT34_L][idx] = scrub_f32(out.tdm[TDM_SLOT_OUT34_L][idx] + l);
                out.tdm[TDM_SLOT_OUT34_R][idx] = scrub_f32(out.tdm[TDM_SLOT_OUT34_R][idx] + r);
            }
            OutputRoute::Out56 => {
                out.tdm[TDM_SLOT_OUT56_L][idx] = scrub_f32(out.tdm[TDM_SLOT_OUT56_L][idx] + l);
                out.tdm[TDM_SLOT_OUT56_R][idx] = scrub_f32(out.tdm[TDM_SLOT_OUT56_R][idx] + r);
            }
            OutputRoute::Out78 => {
                out.tdm[TDM_SLOT_OUT78_L][idx] = scrub_f32(out.tdm[TDM_SLOT_OUT78_L][idx] + l);
                out.tdm[TDM_SLOT_OUT78_R][idx] = scrub_f32(out.tdm[TDM_SLOT_OUT78_R][idx] + r);
            }
            OutputRoute::Cue => {
                out.cue_l[idx] = scrub_f32(out.cue_l[idx] + l);
                out.cue_r[idx] = scrub_f32(out.cue_r[idx] + r);
            }
        }
    }

    /// Route one 64-frame stereo track block into its destination bus (with
    /// 64-sample equal-power `SelectorFade` when a route change is in flight).
    pub fn route_track_block(
        &mut self,
        rack: RackId,
        track: TrackId,
        src: (&[f32; BLOCK_FRAMES], &[f32; BLOCK_FRAMES]),
        rack_bus: (&mut [f32; BLOCK_FRAMES], &mut [f32; BLOCK_FRAMES]),
        out: &mut BlockOutput,
    ) {
        let (src_l, src_r) = src;
        let (rack_l, rack_r) = rack_bus;
        let fade = &mut self.fades[rack.index()][track.index()];
        if !fade.is_fading() {
            let dst = OutputRoute::from_u8(fade.current_route());
            for i in 0..BLOCK_FRAMES {
                let l = scrub_f32(src_l[i]);
                let r = scrub_f32(src_r[i]);
                Self::accumulate_sample(dst, i, l, r, rack_l, rack_r, out);
            }
            return;
        }

        let prev_dst = OutputRoute::from_u8(fade.previous_route());
        let next_dst = OutputRoute::from_u8(fade.current_route());
        for i in 0..BLOCK_FRAMES {
            let (ga, gb) = fade.next_gains();
            let l = scrub_f32(src_l[i]);
            let r = scrub_f32(src_r[i]);
            if ga > 0.0 {
                Self::accumulate_sample(prev_dst, i, l * ga, r * ga, rack_l, rack_r, out);
            }
            if gb > 0.0 {
                Self::accumulate_sample(next_dst, i, l * gb, r * gb, rack_l, rack_r, out);
            }
        }
    }
}

impl Default for OutputRouter {
    fn default() -> Self {
        Self::new()
    }
}
