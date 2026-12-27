//! 2D `16x16` Track Output Router (`OutputRouter`) with clickless 64-sample
//! `SelectorFade` transitions, Triple-SSI AK4458 16-channel TDM256 slot layout,
//! and Prophet-6 AFS hardware send buffers (`p6_send_l`, `p6_send_r`).

use sp16_core::{RackId, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_dsp::{mix_add_gain, scrub_f32, scrub_non_finite_block, SelectorFade, BLOCK_FRAMES};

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

/// Complete 64-frame output set emitted by a single RT audio block across all Triple-SSI buses.
#[derive(Clone, Debug)]
pub struct BlockOutput {
    /// 16-channel TDM256 bus buffer (`[[f32; 64]; 16]`).
    pub tdm: [[f32; BLOCK_FRAMES]; TDM_CHANNELS],
    /// Stereo Main L/R monitor buffer (`[f32; 64]` × 2).
    pub main_l: [f32; BLOCK_FRAMES],
    pub main_r: [f32; BLOCK_FRAMES],
    /// Stereo Cue L/R monitor buffer (`[f32; 64]` × 2, `hw:ak4452audio,0` PHONES).
    pub cue_l: [f32; BLOCK_FRAMES],
    pub cue_r: [f32; BLOCK_FRAMES],
    /// Stereo Prophet-6 AFS hardware Send buffer (`[f32; 64]` × 2, `hw:ak4452audio,1` FilterSend).
    pub p6_send_l: [f32; BLOCK_FRAMES],
    pub p6_send_r: [f32; BLOCK_FRAMES],
}

impl BlockOutput {
    pub const fn silent() -> Self {
        Self {
            tdm: [[0.0; BLOCK_FRAMES]; TDM_CHANNELS],
            main_l: [0.0; BLOCK_FRAMES],
            main_r: [0.0; BLOCK_FRAMES],
            cue_l: [0.0; BLOCK_FRAMES],
            cue_r: [0.0; BLOCK_FRAMES],
            p6_send_l: [0.0; BLOCK_FRAMES],
            p6_send_r: [0.0; BLOCK_FRAMES],
        }
    }

    /// Zero all TDM, Main, Cue, and Prophet-6 Send channels in-place.
    pub fn clear(&mut self) {
        for ch in &mut self.tdm {
            ch.fill(0.0);
        }
        self.main_l.fill(0.0);
        self.main_r.fill(0.0);
        self.cue_l.fill(0.0);
        self.cue_r.fill(0.0);
        self.p6_send_l.fill(0.0);
        self.p6_send_r.fill(0.0);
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
        scrubbed += scrub_non_finite_block(&mut self.p6_send_l);
        scrubbed += scrub_non_finite_block(&mut self.p6_send_r);
        scrubbed
    }

    /// Write interleaved stereo Main L/R samples into `dst` (at least `128` floats).
    pub fn copy_main_interleaved(&self, dst: &mut [f32; BLOCK_FRAMES * 2]) {
        for i in 0..BLOCK_FRAMES {
            dst[i * 2] = self.main_l[i];
            dst[i * 2 + 1] = self.main_r[i];
        }
    }

    /// Accumulate a per-rack direct-output accumulator into this master `BlockOutput`
    /// deterministically in rack order `0..16`.
    pub(crate) fn merge_local_direct(&mut self, local: &LocalDirectOutputs) {
        if !local.any_direct {
            return;
        }
        mix_add_gain(&mut self.tdm[TDM_SLOT_MAIN_L], &local.out12_l, 1.0);
        mix_add_gain(&mut self.tdm[TDM_SLOT_MAIN_R], &local.out12_r, 1.0);
        mix_add_gain(&mut self.main_l, &local.out12_l, 1.0);
        mix_add_gain(&mut self.main_r, &local.out12_r, 1.0);
        mix_add_gain(&mut self.tdm[TDM_SLOT_OUT34_L], &local.out34_l, 1.0);
        mix_add_gain(&mut self.tdm[TDM_SLOT_OUT34_R], &local.out34_r, 1.0);
        mix_add_gain(&mut self.tdm[TDM_SLOT_OUT56_L], &local.out56_l, 1.0);
        mix_add_gain(&mut self.tdm[TDM_SLOT_OUT56_R], &local.out56_r, 1.0);
        mix_add_gain(&mut self.tdm[TDM_SLOT_OUT78_L], &local.out78_l, 1.0);
        mix_add_gain(&mut self.tdm[TDM_SLOT_OUT78_R], &local.out78_r, 1.0);
        mix_add_gain(&mut self.cue_l, &local.cue_l, 1.0);
        mix_add_gain(&mut self.cue_r, &local.cue_r, 1.0);
    }
}

impl Default for BlockOutput {
    fn default() -> Self {
        Self::silent()
    }
}

/// Per-rack direct-route accumulator enabling lock-free parallel routing across Core 3 & Core 1.
#[derive(Clone, Debug)]
pub(crate) struct LocalDirectOutputs {
    pub(crate) out12_l: [f32; BLOCK_FRAMES],
    pub(crate) out12_r: [f32; BLOCK_FRAMES],
    pub(crate) out34_l: [f32; BLOCK_FRAMES],
    pub(crate) out34_r: [f32; BLOCK_FRAMES],
    pub(crate) out56_l: [f32; BLOCK_FRAMES],
    pub(crate) out56_r: [f32; BLOCK_FRAMES],
    pub(crate) out78_l: [f32; BLOCK_FRAMES],
    pub(crate) out78_r: [f32; BLOCK_FRAMES],
    pub(crate) cue_l: [f32; BLOCK_FRAMES],
    pub(crate) cue_r: [f32; BLOCK_FRAMES],
    pub(crate) any_direct: bool,
}

impl LocalDirectOutputs {
    pub(crate) const fn silent() -> Self {
        Self {
            out12_l: [0.0; BLOCK_FRAMES],
            out12_r: [0.0; BLOCK_FRAMES],
            out34_l: [0.0; BLOCK_FRAMES],
            out34_r: [0.0; BLOCK_FRAMES],
            out56_l: [0.0; BLOCK_FRAMES],
            out56_r: [0.0; BLOCK_FRAMES],
            out78_l: [0.0; BLOCK_FRAMES],
            out78_r: [0.0; BLOCK_FRAMES],
            cue_l: [0.0; BLOCK_FRAMES],
            cue_r: [0.0; BLOCK_FRAMES],
            any_direct: false,
        }
    }

    pub(crate) fn clear(&mut self) {
        if self.any_direct {
            self.out12_l.fill(0.0);
            self.out12_r.fill(0.0);
            self.out34_l.fill(0.0);
            self.out34_r.fill(0.0);
            self.out56_l.fill(0.0);
            self.out56_r.fill(0.0);
            self.out78_l.fill(0.0);
            self.out78_r.fill(0.0);
            self.cue_l.fill(0.0);
            self.cue_r.fill(0.0);
            self.any_direct = false;
        }
    }

    #[inline]
    fn accumulate_sample(
        &mut self,
        route: OutputRoute,
        idx: usize,
        l: f32,
        r: f32,
        rack_l: &mut [f32; BLOCK_FRAMES],
        rack_r: &mut [f32; BLOCK_FRAMES],
    ) {
        match route {
            OutputRoute::Main => {
                rack_l[idx] = scrub_f32(rack_l[idx] + l);
                rack_r[idx] = scrub_f32(rack_r[idx] + r);
            }
            OutputRoute::Out12 => {
                self.any_direct = true;
                self.out12_l[idx] = scrub_f32(self.out12_l[idx] + l);
                self.out12_r[idx] = scrub_f32(self.out12_r[idx] + r);
            }
            OutputRoute::Out34 => {
                self.any_direct = true;
                self.out34_l[idx] = scrub_f32(self.out34_l[idx] + l);
                self.out34_r[idx] = scrub_f32(self.out34_r[idx] + r);
            }
            OutputRoute::Out56 => {
                self.any_direct = true;
                self.out56_l[idx] = scrub_f32(self.out56_l[idx] + l);
                self.out56_r[idx] = scrub_f32(self.out56_r[idx] + r);
            }
            OutputRoute::Out78 => {
                self.any_direct = true;
                self.out78_l[idx] = scrub_f32(self.out78_l[idx] + l);
                self.out78_r[idx] = scrub_f32(self.out78_r[idx] + r);
            }
            OutputRoute::Cue => {
                self.any_direct = true;
                self.cue_l[idx] = scrub_f32(self.cue_l[idx] + l);
                self.cue_r[idx] = scrub_f32(self.cue_r[idx] + r);
            }
        }
    }

    /// Route one track block using a rack-local `SelectorFade` without touching global `BlockOutput`.
    pub(crate) fn route_track_with_fade(
        &mut self,
        fade: &mut SelectorFade,
        src_l: &[f32; BLOCK_FRAMES],
        src_r: &[f32; BLOCK_FRAMES],
        rack_l: &mut [f32; BLOCK_FRAMES],
        rack_r: &mut [f32; BLOCK_FRAMES],
    ) {
        if !fade.is_fading() {
            let dst = OutputRoute::from_u8(fade.current_route());
            for i in 0..BLOCK_FRAMES {
                let l = scrub_f32(src_l[i]);
                let r = scrub_f32(src_r[i]);
                self.accumulate_sample(dst, i, l, r, rack_l, rack_r);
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
                self.accumulate_sample(prev_dst, i, l * ga, r * ga, rack_l, rack_r);
            }
            if gb > 0.0 {
                self.accumulate_sample(next_dst, i, l * gb, r * gb, rack_l, rack_r);
            }
        }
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

    #[inline]
    pub(crate) fn rack_fades(&self, rack_idx: usize) -> [SelectorFade; TRACK_COUNT] {
        self.fades[rack_idx]
    }

    #[inline]
    pub(crate) fn set_rack_fades(&mut self, rack_idx: usize, fades: [SelectorFade; TRACK_COUNT]) {
        self.fades[rack_idx] = fades;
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
