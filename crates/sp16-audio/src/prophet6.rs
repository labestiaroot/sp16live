//! Exclusive Prophet-6 Analog Filter (AFS/DSF) Arbiter (`WF-16`, `RED-01`, `ERR-11`).
//!
//! Enforces:
//! - **`maxActive = 1`**: strictly one exclusive owner (`None | Master | Rack | Track`) at any time.
//! - **`ERR-11`**: `SEL_xDSF_THRU` (`GPIO5_IO05`, pin `133`) is permanently locked `0`
//!   (`PIN133_LOCKED_ZERO == true`, zero setter method exposed).
//! - **`256`-sample `Prophet6HandoffFade`**: clickless equal-power handoff across ownership changes.
//! - **`RED-01` Analog Conditioning**: `0.5f` send attenuation, `-2.1672f` (`180 deg` inverted)
//!   return recovery, `36`-sample circular lag compensation, and strictly signed ping calibration
//!   (NEVER `abs()`).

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
}

impl Prophet6Arbiter {
    /// Construct an idle `Prophet6Arbiter` with `pin133_locked_zero = true` (`ERR-11`).
    pub const fn new() -> Self {
        Self {
            owner: Prophet6Owner::None,
            previous_owner: Prophet6Owner::None,
            bypassed: false,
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

    /// Condition a hardware send/return pair (`0.5f` send, `-2.1672f` 180-deg inverted return),
    /// apply `36`-sample dry lag alignment, and blend across active `256`-sample handoff fades.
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
    /// analog loopback model (`0.5f` send -> `36`-sample inverted analog return -> `-2.1672f` recovery)
    /// when external hardware ADC/DAC return streams are not attached (`sp16-sim` / host tests).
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

        // Simulate calibrated hardware analog loop: 180-deg phase inversion + insertion loss
        // (`send * (-1 / (0.5 * 2.1672))` -> exact unity `1.0` after `-2.1672` return recovery)
        // delayed by `lag_samples` (36 samples).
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
