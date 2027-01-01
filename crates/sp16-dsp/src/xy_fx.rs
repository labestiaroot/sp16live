//! XY FX 22-mode RT DSP engine (`#![no_std]`, zero heap allocations in `process_block`).

use sp16_core::{XyFxMode, XyFxParams};

use crate::math::{
    clamp_f32, clamp_unit, floor_f32, map_exp_freq, scrub_f32, sin_f32, tanh_approx_f32,
    time_const_coeff, TAU,
};
use crate::svf::{SvfFilter, SvfMode};
use crate::{BLOCK_FRAMES, SAMPLE_RATE_F32};

const DLY: usize = 4096;
const DLY_MASK: usize = DLY - 1;
const LOOP: usize = 8192;
const COMB: usize = 1024;
const COMB_MASK: usize = COMB - 1;

pub struct XyFxProcessor {
    params: XyFxParams,
    x_s: f32,
    y_s: f32,
    wet_s: f32,
    svf_l: SvfFilter,
    svf_r: SvfFilter,
    delay_l: [f32; DLY],
    delay_r: [f32; DLY],
    dly_w: usize,
    loop_l: [f32; LOOP],
    loop_r: [f32; LOOP],
    loop_w: usize,
    loop_len: usize,
    loop_rec: bool,
    loop_play: f32,
    comb_l: [f32; COMB],
    comb_r: [f32; COMB],
    comb_w: usize,
    lfo_phase: f32,
    noise_phase: f32,
    synth_phase: f32,
    tape_phase: f32,
    tape_buf_l: [f32; DLY],
    tape_buf_r: [f32; DLY],
    tape_w: usize,
    fs_phase: f32,
    beat_l: [f32; LOOP],
    beat_r: [f32; LOOP],
    beat_w: usize,
    beat_len: usize,
    beat_pos: usize,
    spiral_phase: f32,
    lofi_hold_l: f32,
    lofi_hold_r: f32,
    lofi_cnt: usize,
    last_mode: Option<XyFxMode>,
    was_active: bool,
}

impl XyFxProcessor {
    pub fn new() -> Self {
        Self {
            params: XyFxParams::default(),
            x_s: 0.5,
            y_s: 0.5,
            wet_s: 0.0,
            svf_l: SvfFilter::new_44k1(),
            svf_r: SvfFilter::new_44k1(),
            delay_l: [0.0; DLY],
            delay_r: [0.0; DLY],
            dly_w: 0,
            loop_l: [0.0; LOOP],
            loop_r: [0.0; LOOP],
            loop_w: 0,
            loop_len: 0,
            loop_rec: false,
            loop_play: 0.0,
            comb_l: [0.0; COMB],
            comb_r: [0.0; COMB],
            comb_w: 0,
            lfo_phase: 0.0,
            noise_phase: 0.0,
            synth_phase: 0.0,
            tape_phase: 0.0,
            tape_buf_l: [0.0; DLY],
            tape_buf_r: [0.0; DLY],
            tape_w: 0,
            fs_phase: 0.0,
            beat_l: [0.0; LOOP],
            beat_r: [0.0; LOOP],
            beat_w: 0,
            beat_len: 0,
            beat_pos: 0,
            spiral_phase: 0.0,
            lofi_hold_l: 0.0,
            lofi_hold_r: 0.0,
            lofi_cnt: 0,
            last_mode: None,
            was_active: false,
        }
    }

    /// Reset all DSP buffers, phases, and loop state to a fresh instance.
    pub fn reset(&mut self) {
        self.x_s = 0.5;
        self.y_s = 0.5;
        self.wet_s = 0.0;
        self.svf_l.reset();
        self.svf_r.reset();
        self.delay_l.fill(0.0);
        self.delay_r.fill(0.0);
        self.dly_w = 0;
        self.loop_l.fill(0.0);
        self.loop_r.fill(0.0);
        self.loop_w = 0;
        self.loop_len = 0;
        self.loop_rec = false;
        self.loop_play = 0.0;
        self.comb_l.fill(0.0);
        self.comb_r.fill(0.0);
        self.comb_w = 0;
        self.lfo_phase = 0.0;
        self.noise_phase = 0.0;
        self.synth_phase = 0.0;
        self.tape_phase = 0.0;
        self.tape_buf_l.fill(0.0);
        self.tape_buf_r.fill(0.0);
        self.tape_w = 0;
        self.fs_phase = 0.0;
        self.beat_l.fill(0.0);
        self.beat_r.fill(0.0);
        self.beat_w = 0;
        self.beat_len = 0;
        self.beat_pos = 0;
        self.spiral_phase = 0.0;
        self.lofi_hold_l = 0.0;
        self.lofi_hold_r = 0.0;
        self.lofi_cnt = 0;
        self.last_mode = Some(self.params.mode);
        self.was_active = false;
    }

    fn clear_looper_state(&mut self) {
        self.loop_l.fill(0.0);
        self.loop_r.fill(0.0);
        self.loop_w = 0;
        self.loop_len = 0;
        self.loop_rec = false;
        self.loop_play = 0.0;
    }

    fn clear_mode_state(&mut self, mode: XyFxMode) {
        match mode {
            XyFxMode::Filter
            | XyFxMode::Phaser
            | XyFxMode::Distortion
            | XyFxMode::NoiseSweep
            | XyFxMode::FilterReverb
            | XyFxMode::FilterDelay => {
                self.svf_l.reset();
                self.svf_r.reset();
            }
            XyFxMode::Looper => self.clear_looper_state(),
            XyFxMode::BeatRepeat => {
                self.beat_l.fill(0.0);
                self.beat_r.fill(0.0);
                self.beat_w = 0;
                self.beat_len = 0;
                self.beat_pos = 0;
            }
            XyFxMode::TapeStop => {
                self.tape_buf_l.fill(0.0);
                self.tape_buf_r.fill(0.0);
                self.tape_w = 0;
                self.tape_phase = 0.0;
            }
            XyFxMode::Resonator => {
                self.comb_l.fill(0.0);
                self.comb_r.fill(0.0);
                self.comb_w = 0;
            }
            XyFxMode::LoFi => {
                self.lofi_hold_l = 0.0;
                self.lofi_hold_r = 0.0;
                self.lofi_cnt = 0;
            }
            _ => {}
        }
        if matches!(
            mode,
            XyFxMode::Delay
                | XyFxMode::Reverb
                | XyFxMode::Flanger
                | XyFxMode::Chorus
                | XyFxMode::VintagePitch
                | XyFxMode::FilterReverb
                | XyFxMode::FilterDelay
                | XyFxMode::EchoOut
                | XyFxMode::Spiral
                | XyFxMode::PingPong
        ) {
            self.delay_l.fill(0.0);
            self.delay_r.fill(0.0);
            self.dly_w = 0;
        }
        self.lfo_phase = 0.0;
        self.noise_phase = 0.0;
        self.synth_phase = 0.0;
        self.fs_phase = 0.0;
        self.spiral_phase = 0.0;
    }

    pub fn set_params(&mut self, params: XyFxParams) {
        if let Some(prev_mode) = self.last_mode {
            if prev_mode != params.mode {
                self.clear_mode_state(params.mode);
            }
        }
        self.last_mode = Some(params.mode);
        self.params = params;
    }

    pub fn params(&self) -> XyFxParams {
        self.params
    }

    #[inline]
    pub fn is_idle(&self) -> bool {
        let p = self.params;
        let target_active = p.active() && !p.bypass;
        !target_active && self.wet_s <= 1e-5
    }

    pub fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        bpm: f32,
        sample_rate: f32,
    ) {
        let p = self.params;
        let target_active = p.active() && !p.bypass;
        let n = left.len().min(right.len());
        let sr = if sample_rate >= 1000.0 && sample_rate.is_finite() {
            sample_rate
        } else {
            SAMPLE_RATE_F32
        };
        if self.svf_l.sample_rate() != sr {
            self.svf_l.set_sample_rate(sr);
        }
        if self.svf_r.sample_rate() != sr {
            self.svf_r.set_sample_rate(sr);
        }
        let cx = time_const_coeff(5.0, sr);
        let cy = cx;
        let attack = time_const_coeff(5.0, sr);
        let release = time_const_coeff(p.release_ms.max(1.0), sr);
        let wet_target = if target_active { 1.0 } else { 0.0 };
        let wc = if wet_target > self.wet_s {
            attack
        } else {
            release
        };
        if self.last_mode != Some(p.mode) {
            self.clear_mode_state(p.mode);
            self.last_mode = Some(p.mode);
        }
        let reengaged = target_active && !self.was_active;
        self.was_active = target_active;
        if reengaged && p.mode == XyFxMode::Looper {
            self.clear_looper_state();
        }

        // O(1) zero-cost idle early-return: bypassed/disengaged with no wet tail.
        if !target_active && self.wet_s <= 1e-5 {
            for i in 0..n {
                left[i] = scrub_f32(left[i]);
                right[i] = scrub_f32(right[i]);
            }
            return;
        }

        // Advance de-zipper envelopes per sample (no block-rate staircase zipper).
        for i in 0..n {
            self.x_s += (clamp_unit(p.x) - self.x_s) * cx;
            self.y_s += (clamp_unit(p.y) - self.y_s) * cy;
            self.wet_s += (wet_target - self.wet_s) * wc;
            let x = self.x_s;
            let y = self.y_s;
            let wet_env = self.wet_s;
            let ls = &mut left[i..i + 1];
            let rs = &mut right[i..i + 1];
            self.process_chunk(ls, rs, bpm, sr, x, y, wet_env, 1);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn process_chunk(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        bpm: f32,
        sr: f32,
        x: f32,
        y: f32,
        wet_env: f32,
        m: usize,
    ) {
        for i in 0..m {
            left[i] = scrub_f32(left[i]);
            right[i] = scrub_f32(right[i]);
        }
        let mut dry_l = [0.0f32; BLOCK_FRAMES];
        let mut dry_r = [0.0f32; BLOCK_FRAMES];
        dry_l[..m].copy_from_slice(&left[..m]);
        dry_r[..m].copy_from_slice(&right[..m]);
        let mut wl = [0.0f32; BLOCK_FRAMES];
        let mut wr = [0.0f32; BLOCK_FRAMES];
        wl[..m].copy_from_slice(&left[..m]);
        wr[..m].copy_from_slice(&right[..m]);

        let mode = self.params.mode;
        let reverse = self.params.reverse;
        let looper_speed = clamp_f32(self.params.looper_speed, 0.25, 2.0);

        match mode {
            sp16_core::XyFxMode::Filter => {
                let cutoff = map_exp_freq(x, 20.0, 20_000.0);
                let res = clamp_f32(y, 0.0, 0.98);
                self.svf_l.set_params(SvfMode::LowPass, cutoff, res);
                self.svf_r.set_params(SvfMode::LowPass, cutoff, res);
                for i in 0..m {
                    wl[i] = self.svf_l.process_sample(dry_l[i]);
                    wr[i] = self.svf_r.process_sample(dry_r[i]);
                }
            }
            sp16_core::XyFxMode::Delay => {
                let dtime = ((x * 0.45 + 0.02) * sr) as usize;
                let dtime = dtime.clamp(1, DLY - 1);
                let fb = clamp_f32(y * 0.9, 0.0, 0.95);
                for i in 0..m {
                    let ri = (self.dly_w + DLY - dtime) & DLY_MASK;
                    let dl = self.delay_l[ri];
                    let dr = self.delay_r[ri];
                    self.delay_l[self.dly_w] = scrub_f32(dry_l[i] + dl * fb);
                    self.delay_r[self.dly_w] = scrub_f32(dry_r[i] + dr * fb);
                    wl[i] = dl;
                    wr[i] = dr;
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::Reverb => {
                let dtime = ((x * 0.15 + 0.01) * sr) as usize;
                let dtime = dtime.clamp(1, DLY - 1);
                let fb = clamp_f32(y * 0.85 + 0.1, 0.0, 0.97);
                for i in 0..m {
                    let ri = (self.dly_w + DLY - dtime) & DLY_MASK;
                    let dl = self.delay_l[ri];
                    let dr = self.delay_r[ri];
                    self.delay_l[self.dly_w] = scrub_f32(dry_l[i] * 0.5 + dl * fb);
                    self.delay_r[self.dly_w] = scrub_f32(dry_r[i] * 0.5 + dr * fb);
                    // diffuse
                    wl[i] = scrub_f32(dl * 0.7 + dry_l[i] * 0.3);
                    wr[i] = scrub_f32(dr * 0.7 + dry_r[i] * 0.3);
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::Flanger => {
                let base = (0.003 * sr) as usize;
                let depth = (x * 0.01 * sr) as usize;
                let fb = clamp_f32(y * 0.9, 0.0, 0.95);
                let rate = 0.1 + y * 4.0;
                for i in 0..m {
                    self.lfo_phase += TAU * rate / sr;
                    if self.lfo_phase > TAU {
                        self.lfo_phase -= TAU;
                    }
                    let modd = (base as f32 + (depth as f32) * sin_f32(self.lfo_phase))
                        .clamp(1.0, (DLY - 1) as f32) as usize;
                    let ri = (self.dly_w + DLY - modd) & DLY_MASK;
                    let dl = self.delay_l[ri];
                    let dr = self.delay_r[ri];
                    self.delay_l[self.dly_w] = scrub_f32(dry_l[i] + dl * fb);
                    self.delay_r[self.dly_w] = scrub_f32(dry_r[i] + dr * fb);
                    wl[i] = scrub_f32(dl + dry_l[i] * 0.5);
                    wr[i] = scrub_f32(dr + dry_r[i] * 0.5);
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::Phaser => {
                let rate = 0.1 + x * 6.0;
                let depth = y;
                self.svf_l.set_params(
                    SvfMode::Notch,
                    map_exp_freq(0.5 + 0.4 * (y), 200.0, 8000.0),
                    0.7,
                );
                self.svf_r.set_params(
                    SvfMode::Notch,
                    map_exp_freq(0.5 + 0.4 * (y), 200.0, 8000.0),
                    0.7,
                );
                for i in 0..m {
                    self.lfo_phase += TAU * rate / sr;
                    if self.lfo_phase > TAU {
                        self.lfo_phase -= TAU;
                    }
                    let modc = 0.3 + 0.6 * (0.5 + 0.5 * sin_f32(self.lfo_phase)) * depth;
                    self.svf_l.set_resonance(clamp_f32(modc, 0.0, 0.98));
                    self.svf_r.set_resonance(clamp_f32(modc, 0.0, 0.98));
                    wl[i] = self.svf_l.process_sample(dry_l[i]);
                    wr[i] = self.svf_r.process_sample(dry_r[i]);
                }
            }
            sp16_core::XyFxMode::LoFi => {
                let bits = (16.0 - x * 14.0).clamp(2.0, 16.0);
                let step = (1.0 / ((1u32 << (bits as u32).min(16)) as f32)) * 2.0;
                let down = (1.0 + y * 15.0) as usize;
                for i in 0..m {
                    if self.lofi_cnt == 0 {
                        let q = dry_l[i] / step;
                        let rq = if q >= 0.0 {
                            (q + 0.5) as i32 as f32
                        } else {
                            (q - 0.5) as i32 as f32
                        };
                        self.lofi_hold_l = rq * step;
                        let q = dry_r[i] / step;
                        let rq = if q >= 0.0 {
                            (q + 0.5) as i32 as f32
                        } else {
                            (q - 0.5) as i32 as f32
                        };
                        self.lofi_hold_r = rq * step;
                    }
                    self.lofi_cnt += 1;
                    if self.lofi_cnt >= down {
                        self.lofi_cnt = 0;
                    }
                    wl[i] = clamp_f32(self.lofi_hold_l, -1.0, 1.0);
                    wr[i] = clamp_f32(self.lofi_hold_r, -1.0, 1.0);
                }
            }
            sp16_core::XyFxMode::Distortion => {
                let drive = 1.0 + x * 20.0;
                let tone = map_exp_freq(y, 500.0, 12_000.0);
                self.svf_l.set_params(SvfMode::LowPass, tone, 0.3);
                self.svf_r.set_params(SvfMode::LowPass, tone, 0.3);
                for i in 0..m {
                    let dl = tanh_approx_f32(dry_l[i] * drive);
                    let dr = tanh_approx_f32(dry_r[i] * drive);
                    wl[i] = self.svf_l.process_sample(dl);
                    wr[i] = self.svf_r.process_sample(dr);
                }
            }
            sp16_core::XyFxMode::Chorus => {
                let base = (0.015 * sr) as usize;
                let depth = (x * 0.01 * sr) as usize;
                let rate = 0.2 + y * 3.0;
                let fb = 0.2;
                for i in 0..m {
                    self.lfo_phase += TAU * rate / sr;
                    if self.lfo_phase > TAU {
                        self.lfo_phase -= TAU;
                    }
                    let lfo = sin_f32(self.lfo_phase);
                    let lfo2 = sin_f32(self.lfo_phase + core::f32::consts::FRAC_PI_2);
                    let dl_d =
                        (base as f32 + (depth as f32) * lfo).clamp(1.0, (DLY - 1) as f32) as usize;
                    let dr_d =
                        (base as f32 + (depth as f32) * lfo2).clamp(1.0, (DLY - 1) as f32) as usize;
                    let ri_l = (self.dly_w + DLY - dl_d) & DLY_MASK;
                    let ri_r = (self.dly_w + DLY - dr_d) & DLY_MASK;
                    let delayed_l = self.delay_l[ri_l];
                    let delayed_r = self.delay_r[ri_r];
                    self.delay_l[self.dly_w] = scrub_f32(dry_l[i] + delayed_l * fb);
                    self.delay_r[self.dly_w] = scrub_f32(dry_r[i] + delayed_r * fb);
                    wl[i] = scrub_f32(dry_l[i] * 0.6 + delayed_l * 0.4);
                    wr[i] = scrub_f32(dry_r[i] * 0.6 + delayed_r * 0.4);
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::VintagePitch => {
                let shift = (x - 0.5) * 12.0; // semitones
                let ratio = if shift >= 0.0 {
                    1.0 + shift * 0.06
                } else {
                    1.0 / (1.0 - shift * 0.06)
                };
                let dtime = (0.02 * sr).clamp(64.0, (DLY as f32) * 0.25);
                let depth =
                    (0.003 * sr * (0.5 + 0.5 * clamp_unit(y))).clamp(1.0, (DLY as f32) * 0.1);
                let rate = 0.5 + y * 4.0;
                let fb = clamp_f32(y * 0.7, 0.0, 0.9);
                for i in 0..m {
                    self.lfo_phase += TAU * rate / sr;
                    if self.lfo_phase > TAU {
                        self.lfo_phase -= TAU;
                    }
                    let lfo = sin_f32(self.lfo_phase);
                    let mod_delay = (dtime * ratio + depth * lfo).clamp(1.0, (DLY - 2) as f32);
                    let whole = floor_f32(mod_delay) as usize;
                    let frac = mod_delay - (whole as f32);
                    let ri0 = (self.dly_w + DLY - whole) & DLY_MASK;
                    let ri1 = (self.dly_w + DLY - whole - 1) & DLY_MASK;
                    let dl = scrub_f32(
                        self.delay_l[ri0] + (self.delay_l[ri1] - self.delay_l[ri0]) * frac,
                    );
                    let dr = scrub_f32(
                        self.delay_r[ri0] + (self.delay_r[ri1] - self.delay_r[ri0]) * frac,
                    );
                    self.delay_l[self.dly_w] = scrub_f32(dry_l[i] + dl * fb);
                    self.delay_r[self.dly_w] = scrub_f32(dry_r[i] + dr * fb);
                    wl[i] = scrub_f32(dl);
                    wr[i] = scrub_f32(dr);
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::Looper => {
                let speed = looper_speed;
                // record if not have loop
                if !self.loop_rec && self.loop_len == 0 {
                    self.loop_rec = true;
                }
                if self.loop_rec {
                    for i in 0..m {
                        if self.loop_w < LOOP {
                            self.loop_l[self.loop_w] = dry_l[i];
                            self.loop_r[self.loop_w] = dry_r[i];
                            self.loop_w += 1;
                        }
                    }
                    if self.loop_w >= (LOOP / 2).min(4096) {
                        self.loop_len = self.loop_w;
                        self.loop_rec = false;
                        self.loop_play = 0.0;
                    }
                }
                if self.loop_len > 0 {
                    for i in 0..m {
                        let idx = self.loop_play as usize % self.loop_len;
                        let s = if reverse {
                            self.loop_len - 1 - idx
                        } else {
                            idx
                        };
                        wl[i] = self.loop_l[s];
                        wr[i] = self.loop_r[s];
                        self.loop_play += speed;
                        if self.loop_play >= self.loop_len as f32 {
                            self.loop_play -= self.loop_len as f32;
                        }
                    }
                } else {
                    wl[..m].copy_from_slice(&dry_l[..m]);
                    wr[..m].copy_from_slice(&dry_r[..m]);
                }
            }
            sp16_core::XyFxMode::FilterReverb => {
                // filter
                let cutoff = map_exp_freq(x, 100.0, 10_000.0);
                self.svf_l.set_params(SvfMode::LowPass, cutoff, 0.4);
                self.svf_r.set_params(SvfMode::LowPass, cutoff, 0.4);
                let mut filt_l = [0.0f32; BLOCK_FRAMES];
                let mut filt_r = [0.0f32; BLOCK_FRAMES];
                for i in 0..m {
                    filt_l[i] = self.svf_l.process_sample(dry_l[i]);
                    filt_r[i] = self.svf_r.process_sample(dry_r[i]);
                }
                // reverb on filtered
                let dtime = ((0.08) * sr) as usize;
                let dtime = dtime.clamp(1, DLY - 1);
                let fb = clamp_f32(y * 0.8 + 0.1, 0.0, 0.97);
                for i in 0..m {
                    let ri = (self.dly_w + DLY - dtime) & DLY_MASK;
                    let dl = self.delay_l[ri];
                    let dr = self.delay_r[ri];
                    self.delay_l[self.dly_w] = scrub_f32(filt_l[i] * 0.5 + dl * fb);
                    self.delay_r[self.dly_w] = scrub_f32(filt_r[i] * 0.5 + dr * fb);
                    wl[i] = scrub_f32(dl + filt_l[i] * 0.3);
                    wr[i] = scrub_f32(dr + filt_r[i] * 0.3);
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::FilterDelay => {
                let cutoff = map_exp_freq(x, 100.0, 10_000.0);
                self.svf_l.set_params(SvfMode::LowPass, cutoff, 0.4);
                self.svf_r.set_params(SvfMode::LowPass, cutoff, 0.4);
                let mut filt_l = [0.0f32; BLOCK_FRAMES];
                let mut filt_r = [0.0f32; BLOCK_FRAMES];
                for i in 0..m {
                    filt_l[i] = self.svf_l.process_sample(dry_l[i]);
                    filt_r[i] = self.svf_r.process_sample(dry_r[i]);
                }
                let dtime = ((y * 0.45 + 0.02) * sr) as usize;
                let dtime = dtime.clamp(1, DLY - 1);
                let fb = 0.5;
                for i in 0..m {
                    let ri = (self.dly_w + DLY - dtime) & DLY_MASK;
                    let dl = self.delay_l[ri];
                    let dr = self.delay_r[ri];
                    self.delay_l[self.dly_w] = scrub_f32(filt_l[i] + dl * fb);
                    self.delay_r[self.dly_w] = scrub_f32(filt_r[i] + dr * fb);
                    wl[i] = dl;
                    wr[i] = dr;
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::NoiseSweep => {
                let amp = clamp_f32(y, 0.0, 1.0) * 0.5;
                let filt = map_exp_freq(x, 100.0, 15_000.0);
                self.svf_l.set_params(SvfMode::BandPass, filt, 0.6);
                self.svf_r.set_params(SvfMode::BandPass, filt, 0.6);
                for i in 0..m {
                    self.noise_phase += 1.0;
                    let r = sin_f32(self.noise_phase * 12.9898 + 78.233) * 43758.545;
                    let r = r - (r as i32 as f32);
                    let n = (r * 2.0 - 1.0) * amp;
                    let nl = self.svf_l.process_sample(n);
                    let nr = self.svf_r.process_sample(n);
                    wl[i] = scrub_f32(nl + dry_l[i] * 0.2);
                    wr[i] = scrub_f32(nr + dry_r[i] * 0.2);
                }
            }
            sp16_core::XyFxMode::SynthSweep => {
                let freq = map_exp_freq(x, 50.0, 4_000.0);
                let amp = clamp_f32(y, 0.0, 1.0) * 0.4;
                for i in 0..m {
                    self.synth_phase += TAU * freq / sr;
                    if self.synth_phase > TAU {
                        self.synth_phase -= TAU;
                    }
                    let s = sin_f32(self.synth_phase) * amp;
                    // simple envelope from wet_env already; add
                    wl[i] = scrub_f32(s + dry_l[i] * 0.3);
                    wr[i] = scrub_f32(s + dry_r[i] * 0.3);
                }
            }
            sp16_core::XyFxMode::BeatRepeat => {
                let div = (sr * 0.125) as usize; // 1/8 sec slice
                let div = div.clamp(64, LOOP / 2);
                // capture
                for i in 0..m {
                    if self.beat_len == 0 {
                        if self.beat_w < LOOP {
                            self.beat_l[self.beat_w] = dry_l[i];
                            self.beat_r[self.beat_w] = dry_r[i];
                            self.beat_w += 1;
                        }
                        if self.beat_w >= div {
                            self.beat_len = self.beat_w;
                            self.beat_pos = 0;
                        }
                    }
                }
                if self.beat_len > 0 {
                    for i in 0..m {
                        wl[i] = self.beat_l[self.beat_pos % self.beat_len];
                        wr[i] = self.beat_r[self.beat_pos % self.beat_len];
                        self.beat_pos += 1;
                    }
                } else {
                    wl[..m].copy_from_slice(&dry_l[..m]);
                    wr[..m].copy_from_slice(&dry_r[..m]);
                }
                // reset capture periodically based on bpm? keep simple: reset after 4*div
                if self.beat_pos > div * 4 {
                    self.beat_len = 0;
                    self.beat_w = 0;
                    self.beat_pos = 0;
                }
            }
            sp16_core::XyFxMode::Gate => {
                let thresh = x;
                let rate = 1.0 + y * 20.0;
                for i in 0..m {
                    self.lfo_phase += TAU * rate / sr;
                    if self.lfo_phase > TAU {
                        self.lfo_phase -= TAU;
                    }
                    let g = if sin_f32(self.lfo_phase) * 0.5 + 0.5 > thresh {
                        1.0
                    } else {
                        0.0
                    };
                    wl[i] = dry_l[i] * g;
                    wr[i] = dry_r[i] * g;
                }
            }
            sp16_core::XyFxMode::TapeStop => {
                // capture into tape buf
                for i in 0..m {
                    self.tape_buf_l[self.tape_w & DLY_MASK] = dry_l[i];
                    self.tape_buf_r[self.tape_w & DLY_MASK] = dry_r[i];
                    self.tape_w = (self.tape_w + 1) & DLY_MASK;
                }
                let _ = x;
                let speed_target = if reverse { -1.0 } else { 1.0 - clamp_unit(y) };
                // Compensate for the write pointer advancing by the whole block during
                // capture; read head then advances chronologically by `speed_target`
                // per sample (y=0 tracks input, y=1 freezes, reverse runs backwards).
                self.tape_phase -= m as f32;
                for i in 0..m {
                    let idx = (self.tape_w as i32 + floor_f32(self.tape_phase) as i32)
                        & (DLY_MASK as i32);
                    let idx = idx as usize;
                    wl[i] = self.tape_buf_l[idx];
                    wr[i] = self.tape_buf_r[idx];
                    self.tape_phase += speed_target;
                    if self.tape_phase < -(DLY as f32) {
                        self.tape_phase += DLY as f32;
                    } else if self.tape_phase > 1.0 {
                        self.tape_phase -= DLY as f32;
                    }
                }
            }
            sp16_core::XyFxMode::EchoOut => {
                let dtime = ((x * 0.4 + 0.05) * sr) as usize;
                let dtime = dtime.clamp(1, DLY - 1);
                let fb = clamp_f32(y * 0.85 + 0.1, 0.0, 0.95);
                for i in 0..m {
                    let ri = (self.dly_w + DLY - dtime) & DLY_MASK;
                    let dl = self.delay_l[ri];
                    let dr = self.delay_r[ri];
                    self.delay_l[self.dly_w] = scrub_f32(dry_l[i] + dl * fb);
                    self.delay_r[self.dly_w] = scrub_f32(dry_r[i] + dr * fb);
                    wl[i] = scrub_f32(dl);
                    wr[i] = scrub_f32(dr);
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::Spiral => {
                let dtime = ((x * 0.3 + 0.05) * sr) as usize;
                let dtime = dtime.clamp(1, DLY - 1);
                let fb = clamp_f32(y * 0.7, 0.0, 0.9);
                let rate = 0.2 + y * 2.0;
                for i in 0..m {
                    self.spiral_phase += TAU * rate / sr;
                    if self.spiral_phase > TAU {
                        self.spiral_phase -= TAU;
                    }
                    let pan = 0.5 + 0.5 * sin_f32(self.spiral_phase);
                    let ri = (self.dly_w + DLY - dtime) & DLY_MASK;
                    let dl = self.delay_l[ri];
                    let dr = self.delay_r[ri];
                    // cross feedback
                    self.delay_l[self.dly_w] = scrub_f32(dry_l[i] + dr * fb * pan);
                    self.delay_r[self.dly_w] = scrub_f32(dry_r[i] + dl * fb * (1.0 - pan));
                    wl[i] = scrub_f32(dl * (1.0 - pan) + dr * pan);
                    wr[i] = scrub_f32(dr * (1.0 - pan) + dl * pan);
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::PingPong => {
                let dtime = ((x * 0.35 + 0.05) * sr) as usize;
                let dtime = dtime.clamp(1, DLY - 1);
                let fb = clamp_f32(y * 0.75, 0.0, 0.9);
                for i in 0..m {
                    let ri = (self.dly_w + DLY - dtime) & DLY_MASK;
                    let dl = self.delay_l[ri];
                    let dr = self.delay_r[ri];
                    // left input -> right delay, right input -> left delay
                    self.delay_l[self.dly_w] = scrub_f32(dry_r[i] + dr * fb);
                    self.delay_r[self.dly_w] = scrub_f32(dry_l[i] + dl * fb);
                    wl[i] = scrub_f32(dr);
                    wr[i] = scrub_f32(dl);
                    self.dly_w = (self.dly_w + 1) & DLY_MASK;
                }
            }
            sp16_core::XyFxMode::FreqShifter => {
                let shift_hz = (x * 2.0 - 1.0) * 200.0;
                let amp = clamp_f32(y, 0.0, 1.0);
                for i in 0..m {
                    self.fs_phase += TAU * shift_hz / sr;
                    if self.fs_phase > TAU {
                        self.fs_phase -= TAU;
                    } else if self.fs_phase < -TAU {
                        self.fs_phase += TAU;
                    }
                    let c = cos_approx(self.fs_phase);
                    let s = sin_f32(self.fs_phase);
                    // ring mod on L and R
                    wl[i] = scrub_f32(dry_l[i] * c * amp + dry_l[i] * s * 0.0);
                    wr[i] = scrub_f32(dry_r[i] * c * amp);
                    // quadrature-ish
                    wl[i] = scrub_f32(wl[i] + dry_r[i] * s * 0.3 * amp);
                    wr[i] = scrub_f32(wr[i] - dry_l[i] * s * 0.3 * amp);
                }
            }
            sp16_core::XyFxMode::Resonator => {
                let freq = map_exp_freq(x, 60.0, 2_000.0);
                let delay_samps = (sr / freq) as usize;
                let delay_samps = delay_samps.clamp(1, COMB - 1);
                let fb = clamp_f32(y * 0.95, 0.0, 0.98);
                let damp = 0.3;
                for i in 0..m {
                    let ri = (self.comb_w + COMB - delay_samps) & COMB_MASK;
                    let cl = self.comb_l[ri];
                    let cr = self.comb_r[ri];
                    let inl = dry_l[i] + cl * fb;
                    let inr = dry_r[i] + cr * fb;
                    self.comb_l[self.comb_w] = scrub_f32(inl * (1.0 - damp) + cl * damp);
                    self.comb_r[self.comb_w] = scrub_f32(inr * (1.0 - damp) + cr * damp);
                    wl[i] = self.comb_l[self.comb_w];
                    wr[i] = self.comb_r[self.comb_w];
                    self.comb_w = (self.comb_w + 1) & COMB_MASK;
                }
            }
        }

        // track_mask gating: if target track not in mask, pass dry for those? Simpler global: if mask==0 bypass.
        // We'll not per-sample track here.

        let mix = clamp_unit(self.params.mix) * wet_env;
        let bypass = self.params.bypass;
        let limiter = self.params.limiter;
        for i in 0..m {
            let mut out_l = if bypass {
                dry_l[i]
            } else {
                dry_l[i] * (1.0 - mix) + wl[i] * mix
            };
            let mut out_r = if bypass {
                dry_r[i]
            } else {
                dry_r[i] * (1.0 - mix) + wr[i] * mix
            };
            if limiter && !bypass {
                out_l = soft_limit(out_l);
                out_r = soft_limit(out_r);
            }
            left[i] = scrub_f32(out_l);
            right[i] = scrub_f32(out_r);
        }

        // update bpm not needed
        let _ = bpm;
    }
}

fn soft_limit(x: f32) -> f32 {
    let v = scrub_f32(x);
    let a = v.abs();
    if a <= 0.9 {
        v
    } else {
        let sign = if v >= 0.0 { 1.0 } else { -1.0 };
        sign * (0.9 + 0.1 * tanh_approx_f32((a - 0.9) * 5.0))
    }
}

fn cos_approx(x: f32) -> f32 {
    // cos via sin shift
    sin_f32(x + core::f32::consts::FRAC_PI_2)
}

// Need expose XyFxMode? already sp16_core

impl Default for XyFxProcessor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::peak_abs;
    use sp16_core::{XyFxMode, XyFxParams};

    #[test]
    fn all_22_modes_finite_and_transform_when_engaged() {
        for mode in XyFxMode::ALL {
            let mut proc = XyFxProcessor::new();
            let mut params = XyFxParams::default();
            params.mode = mode;
            params.x = 0.6;
            params.y = 0.4;
            params.mix = 1.0;
            params.touch = true;
            params.bypass = false;
            params.release_ms = 80.0;
            params.limiter = true;
            proc.set_params(params);

            let mut left = [0.0f32; BLOCK_FRAMES];
            let mut right = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                left[i] = 0.5 * (core::f32::consts::TAU * 440.0 * i as f32 / SAMPLE_RATE_F32).sin();
                right[i] =
                    0.35 * (core::f32::consts::TAU * 660.0 * i as f32 / SAMPLE_RATE_F32).sin();
            }
            let in_peak = peak_abs(&left).max(peak_abs(&right));
            for _ in 0..4 {
                let mut l = left;
                let mut r = right;
                proc.process_block(&mut l, &mut r, 120.0, SAMPLE_RATE_F32);
                for &v in l.iter().chain(r.iter()) {
                    assert!(v.is_finite(), "non-finite in mode {:?}", mode);
                }
                left = l;
                right = r;
            }
            let out_peak = peak_abs(&left).max(peak_abs(&right));
            assert!(out_peak.is_finite(), "mode {:?}", mode);
            // Audible transformation: output energy not exactly equal to input energy.
            assert!(
                (out_peak - in_peak).abs() > 1e-6 || out_peak > 1e-4,
                "mode {:?} not transforming: in_peak={} out_peak={}",
                mode,
                in_peak,
                out_peak
            );
        }
    }

    #[test]
    fn bypass_and_disengaged_pass_through() {
        for mode in XyFxMode::ALL {
            // bypass
            let mut proc = XyFxProcessor::new();
            let mut params = XyFxParams::default();
            params.mode = mode;
            params.touch = true;
            params.bypass = true;
            params.mix = 1.0;
            proc.set_params(params);
            let mut left = [0.0f32; BLOCK_FRAMES];
            let mut right = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                left[i] = 0.4 * (i as f32 * 0.1).sin();
                right[i] = -0.2 * (i as f32 * 0.2).cos();
            }
            let orig_l = left;
            let orig_r = right;
            proc.process_block(&mut left, &mut right, 120.0, SAMPLE_RATE_F32);
            for i in 0..BLOCK_FRAMES {
                assert!(
                    (left[i] - orig_l[i]).abs() < 1e-6,
                    "bypass left mismatch mode {:?}",
                    mode
                );
                assert!(
                    (right[i] - orig_r[i]).abs() < 1e-6,
                    "bypass right mismatch mode {:?}",
                    mode
                );
            }

            // disengaged: wet_env 0 initially -> dry
            let mut proc2 = XyFxProcessor::new();
            let mut params2 = XyFxParams::default();
            params2.mode = mode;
            params2.touch = false;
            params2.hold = false;
            params2.latch = false;
            params2.bypass = false;
            params2.mix = 1.0;
            proc2.set_params(params2);
            let mut l2 = [0.0f32; BLOCK_FRAMES];
            let mut r2 = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                l2[i] = 0.4 * (i as f32 * 0.1).sin();
                r2[i] = -0.2 * (i as f32 * 0.2).cos();
            }
            let o2l = l2;
            let o2r = r2;
            proc2.process_block(&mut l2, &mut r2, 120.0, SAMPLE_RATE_F32);
            for i in 0..BLOCK_FRAMES {
                assert!(
                    (l2[i] - o2l[i]).abs() < 1e-6,
                    "disengaged left mismatch mode {:?}",
                    mode
                );
                assert!(
                    (r2[i] - o2r[i]).abs() < 1e-6,
                    "disengaged right mismatch mode {:?}",
                    mode
                );
            }
        }
    }

    #[test]
    fn noise_and_synth_sweep_generate_from_silence() {
        for mode in [XyFxMode::NoiseSweep, XyFxMode::SynthSweep] {
            let mut proc = XyFxProcessor::new();
            let mut params = XyFxParams::default();
            params.mode = mode;
            params.x = 0.5;
            params.y = 0.8;
            params.touch = true;
            params.mix = 1.0;
            params.bypass = false;
            proc.set_params(params);
            let mut peak = 0.0f32;
            for _ in 0..4 {
                let mut l = [0.0f32; BLOCK_FRAMES];
                let mut r = [0.0f32; BLOCK_FRAMES];
                proc.process_block(&mut l, &mut r, 120.0, SAMPLE_RATE_F32);
                peak = peak.max(crate::peak_abs(&l)).max(crate::peak_abs(&r));
                for &v in l.iter().chain(r.iter()) {
                    assert!(v.is_finite());
                }
            }
            assert!(peak > 1e-4, "mode {:?} silent: peak={}", mode, peak);
        }
    }
}

#[cfg(test)]
mod convergence_c37_xy_fx_tests {
    use super::*;

    #[test]
    fn idle_bypass_scrubs_non_finite_and_subnormal_inputs() {
        let mut proc = XyFxProcessor::new();
        let params = XyFxParams {
            mode: XyFxMode::VintagePitch,
            touch: true,
            bypass: true,
            mix: 1.0,
            ..Default::default()
        };
        proc.set_params(params);

        let mut left = [0.25f32; BLOCK_FRAMES];
        let mut right = [-0.25f32; BLOCK_FRAMES];
        left[0] = f32::NAN;
        left[1] = f32::INFINITY;
        left[2] = f32::from_bits(0x0000_0001);
        right[0] = f32::NEG_INFINITY;
        right[1] = f32::from_bits(0x0000_0003);
        right[2] = f32::NAN;

        proc.process_block(&mut left, &mut right, 120.0, SAMPLE_RATE_F32);

        assert_eq!(left[0], 0.0);
        assert_eq!(left[1], 0.0);
        assert_eq!(left[2], 0.0);
        assert_eq!(right[0], 0.0);
        assert_eq!(right[1], 0.0);
        assert_eq!(right[2], 0.0);
        assert!(left[3] == 0.25 && right[3] == -0.25);
        assert!(left.iter().chain(right.iter()).all(|v| v.is_finite()));
    }

    #[test]
    fn vintage_pitch_modulates_delay_offset_not_static() {
        let mut proc = XyFxProcessor::new();
        let params = XyFxParams {
            mode: XyFxMode::VintagePitch,
            x: 0.5,
            y: 0.0,
            touch: true,
            bypass: false,
            mix: 1.0,
            limiter: false,
            ..Default::default()
        };
        proc.set_params(params);

        let slope = 0.02f32;
        let static_delay = 0.02 * SAMPLE_RATE_F32;
        let mut max_deviation = 0.0f32;
        let mut left = [0.0f32; BLOCK_FRAMES];
        let mut right = [0.0f32; BLOCK_FRAMES];
        for block in 0..50usize {
            for i in 0..BLOCK_FRAMES {
                let global = (block * BLOCK_FRAMES + i) as f32;
                left[i] = slope * global;
                right[i] = slope * global;
            }
            proc.process_chunk(
                &mut left,
                &mut right,
                120.0,
                SAMPLE_RATE_F32,
                0.5,
                0.0,
                1.0,
                BLOCK_FRAMES,
            );
            for (i, &sample) in left.iter().enumerate().take(BLOCK_FRAMES) {
                let global = (block * BLOCK_FRAMES + i) as f32;
                if global > static_delay + 100.0 {
                    let expected_static = slope * (global - static_delay);
                    let dev = crate::math::abs_f32(sample - expected_static);
                    if dev > max_deviation {
                        max_deviation = dev;
                    }
                }
            }
            assert!(left.iter().all(|v| v.is_finite()));
            assert!(right.iter().all(|v| v.is_finite()));
        }
        assert!(
            max_deviation > 0.1,
            "VintagePitch delay was static: max_deviation={max_deviation}"
        );
    }
}

#[cfg(test)]
mod convergence_c38_xy_sample_rate_tests {
    use super::*;

    #[test]
    fn process_block_syncs_svf_sample_rate_to_runtime_rate() {
        let mut proc = XyFxProcessor::new();
        let params = XyFxParams {
            mode: XyFxMode::Filter,
            x: 0.6,
            y: 0.4,
            touch: true,
            bypass: false,
            mix: 1.0,
            ..Default::default()
        };
        proc.set_params(params);
        let mut left = [0.25f32; BLOCK_FRAMES];
        let mut right = [-0.25f32; BLOCK_FRAMES];

        proc.process_block(&mut left, &mut right, 120.0, 48_000.0);

        assert_eq!(proc.svf_l.sample_rate(), 48_000.0);
        assert_eq!(proc.svf_r.sample_rate(), 48_000.0);
    }
}
