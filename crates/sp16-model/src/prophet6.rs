//! Prophet-6 Analog Filter Slot (AFS) exclusive arbitration state (`INV-V3-12`, `ERR-11`, `WF-16`).
//!
//! Enforces:
//! - Singleton ownership (`maxActive = 1`): `None | Master | Rack(RackId) | Track(RackId, TrackId)`.
//! - `ERR-11` hardware safety invariant: `pin133_locked_zero` (`SEL_xDSF_THRU`, `GPIO5_IO05`)
//!   is unconditionally `true` and cannot be cleared by any command or deserialization path.

use sp16_core::{RackId, TrackId};

use crate::project::finite_clamp;

pub const PROPHET6_PARAM_COUNT: usize = 4;
pub const PROPHET6_PARAM_CUTOFF: u8 = 0;
pub const PROPHET6_PARAM_RESONANCE: u8 = 1;
pub const PROPHET6_PARAM_DRIVE: u8 = 2;
pub const PROPHET6_PARAM_HPF: u8 = 3;

pub const DEFAULT_PROPHET6_CUTOFF: f32 = 1.0;
pub const DEFAULT_PROPHET6_RESONANCE: f32 = 0.0;
pub const DEFAULT_PROPHET6_DRIVE: f32 = 0.0;
pub const DEFAULT_PROPHET6_HPF: f32 = 0.0;

/// Exclusive singleton owner of the physical Dave Smith Prophet-6 Analog Filter (`maxActive = 1`).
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
    pub const fn is_claimed(self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn label(self) -> String {
        match self {
            Self::None => "NONE".to_owned(),
            Self::Master => "MASTER".to_owned(),
            Self::Rack(r) => format!("R{:02}", r.get() + 1),
            Self::Track(r, t) => format!("R{:02}·T{:02}", r.get() + 1, t.get() + 1),
        }
    }
}

/// Authoritative Prophet-6 AFS state (`WF-16`, `ERR-11`).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Prophet6State {
    pub owner: Prophet6Owner,
    pub cutoff: f32,
    pub resonance: f32,
    pub drive: f32,
    pub hpf: f32,
    pub bypassed: bool,
    /// `ERR-11` hardware invariant: `SEL_xDSF_THRU` (`GPIO5_IO05` pin `133`) is permanently locked `0`.
    pub pin133_locked_zero: bool,
}

impl Prophet6State {
    pub const fn new() -> Self {
        Self {
            owner: Prophet6Owner::None,
            cutoff: DEFAULT_PROPHET6_CUTOFF,
            resonance: DEFAULT_PROPHET6_RESONANCE,
            drive: DEFAULT_PROPHET6_DRIVE,
            hpf: DEFAULT_PROPHET6_HPF,
            bypassed: false,
            pin133_locked_zero: true,
        }
    }

    /// Returns `1` when claimed by any owner, `0` when unclaimed — structurally enforcing `maxActive = 1`.
    #[inline]
    pub const fn active_owner_count(&self) -> u8 {
        if self.owner.is_claimed() {
            1
        } else {
            0
        }
    }

    #[inline]
    pub const fn is_engaged(&self) -> bool {
        self.owner.is_claimed() && !self.bypassed
    }

    #[inline]
    pub fn param(&self, index: u8) -> Option<f32> {
        match index {
            PROPHET6_PARAM_CUTOFF => Some(self.cutoff),
            PROPHET6_PARAM_RESONANCE => Some(self.resonance),
            PROPHET6_PARAM_DRIVE => Some(self.drive),
            PROPHET6_PARAM_HPF => Some(self.hpf),
            _ => None,
        }
    }

    #[inline]
    pub fn default_param(index: u8) -> Option<f32> {
        match index {
            PROPHET6_PARAM_CUTOFF => Some(DEFAULT_PROPHET6_CUTOFF),
            PROPHET6_PARAM_RESONANCE => Some(DEFAULT_PROPHET6_RESONANCE),
            PROPHET6_PARAM_DRIVE => Some(DEFAULT_PROPHET6_DRIVE),
            PROPHET6_PARAM_HPF => Some(DEFAULT_PROPHET6_HPF),
            _ => None,
        }
    }

    #[inline]
    pub fn sanitize_param(index: u8, value: f32) -> Option<f32> {
        let default = Self::default_param(index)?;
        Some(finite_clamp(value, 0.0, 1.0, default))
    }

    #[inline]
    pub fn set_param(&mut self, index: u8, value: f32) -> bool {
        let Some(clamped) = Self::sanitize_param(index, value) else {
            return false;
        };
        self.pin133_locked_zero = true;
        match index {
            PROPHET6_PARAM_CUTOFF => self.cutoff = clamped,
            PROPHET6_PARAM_RESONANCE => self.resonance = clamped,
            PROPHET6_PARAM_DRIVE => self.drive = clamped,
            PROPHET6_PARAM_HPF => self.hpf = clamped,
            _ => return false,
        }
        true
    }
}

impl Default for Prophet6State {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prophet6_state_enforces_err11_and_nan_safe_params() {
        let mut p6 = Prophet6State::new();
        assert!(p6.pin133_locked_zero);
        assert_eq!(p6.active_owner_count(), 0);
        assert!(!p6.is_engaged());

        p6.owner = Prophet6Owner::Master;
        assert_eq!(p6.active_owner_count(), 1);
        assert!(p6.is_engaged());

        assert!(p6.set_param(PROPHET6_PARAM_CUTOFF, f32::NAN));
        assert_eq!(p6.cutoff, DEFAULT_PROPHET6_CUTOFF);
        assert!(p6.set_param(PROPHET6_PARAM_RESONANCE, 2.5));
        assert_eq!(p6.resonance, 1.0);
        assert!(p6.set_param(PROPHET6_PARAM_DRIVE, -1.0));
        assert_eq!(p6.drive, 0.0);
        assert!(p6.set_param(PROPHET6_PARAM_HPF, 0.42));
        assert!((p6.hpf - 0.42).abs() < 1e-6);
        assert!(!p6.set_param(9, 0.5));
        assert!(p6.pin133_locked_zero);
    }
}
