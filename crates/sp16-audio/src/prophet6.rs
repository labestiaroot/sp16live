//! Exclusive Prophet-6 Analog Filter (AFS/DSF) Arbiter (`WF-16`, `RED-01`, `ERR-11`).
//!
//! Enforces:
//! - **`maxActive = 1`**: strictly one exclusive owner (`None | Master | Rack | Track`) at any time.
//! - **`ERR-11`**: `SEL_xDSF_THRU` (`GPIO5_IO05`, pin `133`) is permanently locked `0`
//!   (`PIN133_LOCKED_ZERO == true`, zero setter method exposed).
//! - **`256`-sample `Prophet6HandoffFade`**: clickless equal-power handoff across ownership changes.
//! - **`RED-01` Analog Conditioning**: `0.5f` send attenuation, `-2.1672f` (`180 deg` inverted)
//!   return recovery, `36`-sample circular lag compensation, and strictly signed ping calibration
//!   (NEVER `abs()`), including live real-time hardware audio ping calibration (`start_hardware_ping_cal`).

use sp16_core::{RackId, TrackId};
use sp16_dsp::{
    is_valid_inverted_return, prepare_send_block, recover_return_block, scrub_f32,
    scrub_stereo_block, signed_ping_correlation, Prophet6HandoffFade, BLOCK_FRAMES,
    P6_HANDOFF_SAMPLES, P6_LAG_SAMPLES, P6_RETURN_GAIN, P6_SEND_GAIN,
};

/// Hardware safety invariant (`ERR-11`): `SEL_xDSF_THRU` (pin `133`) is unconditionally `0`.
pub const PIN133_LOCKED_ZERO: bool = true;

/// Maximum simultaneously active Prophet-6 AFS owners (`WF-16`).
pub const PROPHET6_MAX_ACTIVE: u8 = 1;

/// Live hardware ping calibration probe length (`512` samples = `8` RT blocks @ `44.1 kHz`).
pub const P6_PING_CAL_LEN: usize = 512;

/// Circular lag-compensation buffer length (power-of-two `>= 64` covering `P6_LAG_SAMPLES = 36`).
const LAG_RING_LEN: usize = 64;
const LAG_RING_MASK: usize = LAG_RING_LEN - 1;

/// Exclusive routing owner of the single hardware Prophet-6 analog filter (`maxActive = 1`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum Prophet6Owner {
    #[default]
    None,
    Master,
    Rack(RackId),
    Track(RackId, TrackId),
}

impl Prophet6Owner {
    #[inline]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Strictly signed ping calibration measurement (`RED-01`).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Prophet6PingReport {
    pub measured_lag_samples: usize,
    pub signed_correlation: f32,
    pub inverted_return_valid: bool,
}

/// Exclusive Prophet-6 Analog Filter arbiter with `256`-sample equal-power handoff,
/// `36`-sample lag alignment ring, and `RED-01` signed ping calibration (zero RT heap allocs).
#[derive(Copy, Clone, Debug)]
pub struct Prophet6Arbiter {
    owner: Prophet6Owner,
    previous_owner: Prophet6Owner,
    bypassed: bool,
    drive_norm: f32,
    drive_gain: f32,
    pin133_locked_zero: bool,
    handoff: Prophet6HandoffFade,
    handoff_count: u64,
    lag_samples: usize,
    lag_ring_l: [f32; LAG_RING_LEN],
    lag_ring_r: [f32; LAG_RING_LEN],
    lag_write_idx: usize,
    sim_return_ring_l: [f32; LAG_RING_LEN],
    sim_return_ring_r: [f32; LAG_RING_LEN],
    sim_write_idx: usize,
    last_ping: Option<Prophet6PingReport>,
    // Pre-allocated RT live hardware ping calibration buffers (zero RT allocs).
    ping_cal_active: bool,
    ping_cal_pos: usize,
    ping_send_buf: [f32; P6_PING_CAL_LEN],
    ping_ret_buf: [f32; P6_PING_CAL_LEN],
}

impl Prophet6Arbiter {
    /// Construct an idle `Prophet6Arbiter` with `pin133_locked_zero = true` (`ERR-11`).
    pub const fn new() -> Self {
        Self {
            owner: Prophet6Owner::None,
            previous_owner: Prophet6Owner::None,
            bypassed: false,
            drive_norm: 0.0,
            drive_gain: 1.0,
            pin133_locked_zero: PIN133_LOCKED_ZERO,
            handoff: Prophet6HandoffFade::new(),
            handoff_count: 0,
            lag_samples: P6_LAG_SAMPLES,
            lag_ring_l: [0.0; LAG_RING_LEN],
            lag_ring_r: [0.0; LAG_RING_LEN],
            lag_write_idx: 0,
            sim_return_ring_l: [0.0; LAG_RING_LEN],
            sim_return_ring_r: [0.0; LAG_RING_LEN],
            sim_write_idx: 0,
            last_ping: None,
            ping_cal_active: false,
            ping_cal_pos: 0,
            ping_send_buf: [0.0; P6_PING_CAL_LEN],
            ping_ret_buf: [0.0; P6_PING_CAL_LEN],
        }
    }

    #[inline]
    pub const fn owner(&self) -> Prophet6Owner {
        self.owner
    }

    #[inline]
    pub const fn previous_owner(&self) -> Prophet6Owner {
        self.previous_owner
    }

    /// Number of active Prophet-6 owners (`0` or `1`, strictly enforcing `maxActive = 1`).
    #[inline]
    pub const fn active_count(&self) -> u8 {
        if self.owner.is_active() {
            1
        } else {
            0
        }
    }

    /// Unconditionally `true`: `SEL_xDSF_THRU` (pin `133`) is never driven high (`ERR-11`).
    #[inline]
    pub const fn pin133_locked_zero(&self) -> bool {
        self.pin133_locked_zero
    }

    #[inline]
    pub const fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    /// Normalized physical Prophet-6 `DRIVE` pot position (`0.0..=1.0`).
    #[inline]
    pub const fn drive_norm(&self) -> f32 {
        self.drive_norm
    }

    /// Active Prophet-6 send drive multiplier (`1.0 + 3.0 * norm * norm`, `1.0..=4.0`).
    #[inline]
    pub const fn drive_gain(&self) -> f32 {
        self.drive_gain
    }

    /// Set normalized physical Prophet-6 `DRIVE` pot position (`0.0..=1.0`),
    /// computing `drive_gain = 1.0 + 3.0 * norm * norm` (`0 dB..+12 dB` analog filter drive).
    #[inline]
    pub fn set_drive(&mut self, norm: f32) {
        let n = scrub_f32(norm).clamp(0.0, 1.0);
        self.drive_norm = n;
        self.drive_gain = scrub_f32(1.0 + 3.0 * n * n);
    }

    #[inline]
    pub const fn is_handoff_active(&self) -> bool {
        self.handoff.is_active()
    }

    #[inline]
    pub const fn handoff_remaining_samples(&self) -> usize {
        self.handoff.remaining_samples()
    }

    #[inline]
    pub const fn handoff_length_samples(&self) -> usize {
        P6_HANDOFF_SAMPLES
    }

    #[inline]
    pub const fn handoff_count(&self) -> u64 {
        self.handoff_count
    }

    #[inline]
    pub const fn lag_samples(&self) -> usize {
        self.lag_samples
    }

    #[inline]
    pub const fn send_gain(&self) -> f32 {
        P6_SEND_GAIN
    }

    #[inline]
    pub const fn return_gain_inverted(&self) -> f32 {
        -P6_RETURN_GAIN
    }

    #[inline]
    pub const fn last_ping(&self) -> Option<Prophet6PingReport> {
        self.last_ping
    }

    #[inline]
    pub const fn is_ping_cal_active(&self) -> bool {
        self.ping_cal_active
    }

    /// Arm a live real-time hardware ping calibration sequence (`512` samples = `8` blocks,
    /// deterministic PRBS bipolar impulse train emitted on `p6_send`, correlated strictly
    /// with signed correlation against `p6_ret` — NEVER `abs()`).
    pub fn start_hardware_ping_cal(&mut self) {
        self.ping_cal_active = true;
        self.ping_cal_pos = 0;
        self.ping_send_buf.fill(0.0);
        self.ping_ret_buf.fill(0.0);
        // Generate deterministic low-crest bipolar MLS/LFSR sequence over samples [16..272]
        // leaving 240 samples of quiet tail so return lag up to 63 samples is captured cleanly.
        let mut lfsr: u16 = 0xACE1;
        for slot in self.ping_send_buf.iter_mut().take(272).skip(16) {
            let bit = (lfsr ^ (lfsr >> 2) ^ (lfsr >> 3) ^ (lfsr >> 5)) & 1;
            lfsr = (lfsr >> 1) | (bit << 15);
            *slot = if (lfsr & 1) != 0 { 0.45 } else { -0.45 };
        }
    }

    /// Step one 64-frame block of live hardware ping calibration (`p6_send` out, `p6_ret` in).
    /// Returns `Some(Prophet6PingReport)` on the final block once calibration completes.
    pub fn process_ping_cal_block(
        &mut self,
        hw_return_l: &[f32; BLOCK_FRAMES],
        hw_return_r: &[f32; BLOCK_FRAMES],
        send_out_l: &mut [f32; BLOCK_FRAMES],
        send_out_r: &mut [f32; BLOCK_FRAMES],
    ) -> Option<Prophet6PingReport> {
        if !self.ping_cal_active {
            return None;
        }
        let pos = self.ping_cal_pos;
        let rem = P6_PING_CAL_LEN.saturating_sub(pos);
        let n = rem.min(BLOCK_FRAMES);

        send_out_l.fill(0.0);
        send_out_r.fill(0.0);

        for i in 0..n {
            let probe = self.ping_send_buf[pos + i];
            send_out_l[i] = probe;
            send_out_r[i] = probe;
            // Record mono sum of hardware return so stereo balance jitter never skews lag.
            let ret_mono = scrub_f32(0.5 * (scrub_f32(hw_return_l[i]) + scrub_f32(hw_return_r[i])));
            self.ping_ret_buf[pos + i] = ret_mono;
        }

        self.ping_cal_pos = pos.saturating_add(n);
        if self.ping_cal_pos >= P6_PING_CAL_LEN {
            self.ping_cal_active = false;
            let report = Self::calibrate_signed_ping(
                &self.ping_send_buf,
                &self.ping_ret_buf,
                LAG_RING_LEN - 1,
            );
            self.last_ping = Some(report);
            if report.inverted_return_valid && report.measured_lag_samples < LAG_RING_LEN {
                self.lag_samples = report.measured_lag_samples;
            }
            Some(report)
        } else {
            None
        }
    }

    /// Step hardware ping calibration when no hardware return stream is attached (`hw_io == None`).
    /// Feeds zero return buffers so calibration always completes deterministically instead of
    /// leaving `ping_cal_active` stuck `true` forever.
    pub fn process_ping_cal_block_silent(
        &mut self,
        send_out_l: &mut [f32; BLOCK_FRAMES],
        send_out_r: &mut [f32; BLOCK_FRAMES],
    ) -> Option<Prophet6PingReport> {
        let zeros = [0.0f32; BLOCK_FRAMES];
        self.process_ping_cal_block(&zeros, &zeros, send_out_l, send_out_r)
    }

    /// Transfer exclusive Prophet-6 ownership (`maxActive = 1`), arming a `256`-sample
    /// equal-power [`Prophet6HandoffFade`] whenever ownership changes.
    pub fn claim(&mut self, new_owner: Prophet6Owner) {
        if new_owner != self.owner {
            self.previous_owner = self.owner;
            self.owner = new_owner;
            self.handoff.trigger_handoff();
            self.handoff_count = self.handoff_count.saturating_add(1);
        }
    }

    /// Release exclusive ownership back to [`Prophet6Owner::None`] with `256`-sample handoff fade.
    pub fn release(&mut self) {
        self.claim(Prophet6Owner::None);
    }

    /// Toggle digital bypass inside `AnalogFilterSlot` (never touches `GPIO5_IO05` pin `133`!).
    pub fn set_bypass(&mut self, bypassed: bool) {
        if bypassed != self.bypassed {
            self.bypassed = bypassed;
            self.handoff.trigger_handoff();
        }
    }

    /// Reset delay/handoff state without changing ownership or `pin133_locked_zero`.
    pub fn reset_audio_state(&mut self) {
        self.lag_ring_l.fill(0.0);
        self.lag_ring_r.fill(0.0);
        self.lag_write_idx = 0;
        self.sim_return_ring_l.fill(0.0);
        self.sim_return_ring_r.fill(0.0);
        self.sim_write_idx = 0;
        self.handoff.reset();
        self.ping_cal_active = false;
        self.ping_cal_pos = 0;
    }

    /// Run strictly **signed** ping cross-correlation (`RED-01`: NEVER `abs()`).
    pub fn calibrate_signed_ping(send: &[f32], ret: &[f32], max_lag: usize) -> Prophet6PingReport {
        let (lag, corr) = signed_ping_correlation(send, ret, max_lag);
        let valid = is_valid_inverted_return(lag, corr);
        Prophet6PingReport {
            measured_lag_samples: lag,
            signed_correlation: corr,
            inverted_return_valid: valid,
        }
    }

    /// Run signed ping calibration and record the verified result inside this arbiter.
    pub fn apply_ping_calibration(
        &mut self,
        send: &[f32],
        ret: &[f32],
        max_lag: usize,
    ) -> Prophet6PingReport {
        let report = Self::calibrate_signed_ping(send, ret, max_lag);
        self.last_ping = Some(report);
        if report.inverted_return_valid && report.measured_lag_samples < LAG_RING_LEN {
            self.lag_samples = report.measured_lag_samples;
        }
        report
    }

    /// Delay a 64-frame stereo signal by `self.lag_samples` (`36` samples default) so dry
    /// reference audio aligns phase-accurately with the Prophet-6 analog return path.
    pub fn compensate_lag_block(
        &mut self,
        in_l: &[f32; BLOCK_FRAMES],
        in_r: &[f32; BLOCK_FRAMES],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) {
        let lag = self.lag_samples.min(LAG_RING_LEN - 1);
        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(in_l[i]);
            let dr = scrub_f32(in_r[i]);
            self.lag_ring_l[self.lag_write_idx] = dl;
            self.lag_ring_r[self.lag_write_idx] = dr;
            let read_idx = self.lag_write_idx.wrapping_sub(lag) & LAG_RING_MASK;
            out_l[i] = self.lag_ring_l[read_idx];
            out_r[i] = self.lag_ring_r[read_idx];
            self.lag_write_idx = (self.lag_write_idx + 1) & LAG_RING_MASK;
        }
        let _ = scrub_stereo_block(out_l, out_r);
    }

    #[inline]
    fn apply_drive_to_send(
        &self,
        send_l: &mut [f32; BLOCK_FRAMES],
        send_r: &mut [f32; BLOCK_FRAMES],
    ) {
        if self.drive_gain > 1.0 + 1e-6 {
            let dg = self.drive_gain;
            for i in 0..BLOCK_FRAMES {
                let sl = scrub_f32(send_l[i] * dg);
                let sr = scrub_f32(send_r[i] * dg);
                send_l[i] = scrub_f32(sl.tanh()).clamp(-1.0, 1.0);
                send_r[i] = scrub_f32(sr.tanh()).clamp(-1.0, 1.0);
            }
        }
    }

    /// Condition a hardware send/return pair (`0.5f * drive_gain` send, `-2.1672f` 180-deg
    /// inverted return), apply `36`-sample dry lag alignment, and blend across active `256`-sample
    /// handoff fades.
    #[allow(clippy::too_many_arguments)]
    pub fn process_hardware_block(
        &mut self,
        dry_l: &[f32; BLOCK_FRAMES],
        dry_r: &[f32; BLOCK_FRAMES],
        hw_return_l: &[f32; BLOCK_FRAMES],
        hw_return_r: &[f32; BLOCK_FRAMES],
        send_out_l: &mut [f32; BLOCK_FRAMES],
        send_out_r: &mut [f32; BLOCK_FRAMES],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) {
        prepare_send_block(dry_l, send_out_l);
        prepare_send_block(dry_r, send_out_r);
        self.apply_drive_to_send(send_out_l, send_out_r);

        let mut aligned_dry_l = [0.0f32; BLOCK_FRAMES];
        let mut aligned_dry_r = [0.0f32; BLOCK_FRAMES];
        self.compensate_lag_block(dry_l, dry_r, &mut aligned_dry_l, &mut aligned_dry_r);

        let mut wet_l = [0.0f32; BLOCK_FRAMES];
        let mut wet_r = [0.0f32; BLOCK_FRAMES];
        recover_return_block(hw_return_l, &mut wet_l);
        recover_return_block(hw_return_r, &mut wet_r);

        let active_wet = self.owner.is_active() && !self.bypassed;
        if self.handoff.is_active() {
            if active_wet {
                self.handoff.process_block_stereo(
                    &aligned_dry_l,
                    &aligned_dry_r,
                    &wet_l,
                    &wet_r,
                    out_l,
                    out_r,
                );
            } else {
                self.handoff.process_block_stereo(
                    &wet_l,
                    &wet_r,
                    &aligned_dry_l,
                    &aligned_dry_r,
                    out_l,
                    out_r,
                );
            }
        } else if active_wet {
            *out_l = wet_l;
            *out_r = wet_r;
        } else {
            *out_l = aligned_dry_l;
            *out_r = aligned_dry_r;
        }

        let _ = scrub_stereo_block(out_l, out_r);
    }

    /// Process a stereo block in-place for the current owner using an internal unity-calibrated
    /// analog loopback model (`0.5f * drive_gain` send -> `36`-sample inverted analog return ->
    /// `-2.1672f` recovery) when external hardware ADC/DAC return streams are not attached.
    pub fn process_owner_block_in_place(
        &mut self,
        target: Prophet6Owner,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
    ) {
        if self.owner != target {
            return;
        }

        let dry_l = *left;
        let dry_r = *right;
        let mut send_l = [0.0f32; BLOCK_FRAMES];
        let mut send_r = [0.0f32; BLOCK_FRAMES];
        prepare_send_block(&dry_l, &mut send_l);
        prepare_send_block(&dry_r, &mut send_r);
        self.apply_drive_to_send(&mut send_l, &mut send_r);

        // Simulate calibrated hardware analog loop: 180-deg phase inversion + insertion loss
        // (`send * (-1 / (0.5 * 2.1672))` -> exact unity `1.0` after `-2.1672` return recovery
        // when `drive == 0.0`, and warm driven output when `drive > 0.0`), delayed by `lag_samples`.
        let inv_recovery_scale = -(1.0 / (P6_SEND_GAIN * P6_RETURN_GAIN));
        let lag = self.lag_samples.min(LAG_RING_LEN - 1);
        let mut sim_ret_l = [0.0f32; BLOCK_FRAMES];
        let mut sim_ret_r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            self.sim_return_ring_l[self.sim_write_idx] = scrub_f32(send_l[i] * inv_recovery_scale);
            self.sim_return_ring_r[self.sim_write_idx] = scrub_f32(send_r[i] * inv_recovery_scale);
            let read_idx = self.sim_write_idx.wrapping_sub(lag) & LAG_RING_MASK;
            sim_ret_l[i] = self.sim_return_ring_l[read_idx];
            sim_ret_r[i] = self.sim_return_ring_r[read_idx];
            self.sim_write_idx = (self.sim_write_idx + 1) & LAG_RING_MASK;
        }

        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let mut out_r = [0.0f32; BLOCK_FRAMES];
        self.process_hardware_block(
            &dry_l,
            &dry_r,
            &sim_ret_l,
            &sim_ret_r,
            &mut send_l,
            &mut send_r,
            &mut out_l,
            &mut out_r,
        );
        *left = out_l;
        *right = out_r;
    }
}

impl Default for Prophet6Arbiter {
    fn default() -> Self {
        Self::new()
    }
}
