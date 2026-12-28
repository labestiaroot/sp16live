//! Pure `#![no_std]` panel LED TX scheduling state machine (`LampSchedule`).

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct LampSchedule {
    pub min_gap_ms: u64,
    pub heartbeat_ms: u64,
    last_sent_ms: u64,
    has_sent: bool,
    dirty: bool,
    force: bool,
}

impl LampSchedule {
    pub const DEFAULT_MIN_GAP_MS: u64 = 10;
    pub const DEFAULT_HEARTBEAT_MS: u64 = 250;

    #[inline]
    pub const fn new() -> Self {
        Self {
            min_gap_ms: Self::DEFAULT_MIN_GAP_MS,
            heartbeat_ms: Self::DEFAULT_HEARTBEAT_MS,
            last_sent_ms: 0,
            has_sent: false,
            dirty: false,
            force: false,
        }
    }

    #[inline]
    pub const fn with_timings(min_gap_ms: u64, heartbeat_ms: u64) -> Self {
        Self {
            min_gap_ms,
            heartbeat_ms,
            last_sent_ms: 0,
            has_sent: false,
            dirty: false,
            force: false,
        }
    }

    #[inline]
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    #[inline]
    pub fn force_resend(&mut self) {
        self.force = true;
    }

    #[inline]
    pub fn wake(&mut self) {
        self.force_resend();
    }

    #[inline]
    pub fn standby_resend(&mut self) {
        self.force_resend();
    }

    pub fn should_send(&self, now_ms: u64) -> bool {
        if self.force {
            return true;
        }
        if !self.has_sent {
            return true;
        }
        if self.dirty {
            return now_ms.saturating_sub(self.last_sent_ms) >= self.min_gap_ms;
        }
        now_ms.saturating_sub(self.last_sent_ms) >= self.heartbeat_ms
    }

    #[inline]
    pub fn record_sent(&mut self, now_ms: u64) {
        self.last_sent_ms = now_ms;
        self.has_sent = true;
        self.dirty = false;
        self.force = false;
    }

    #[inline]
    pub const fn min_gap_ms(&self) -> u64 {
        self.min_gap_ms
    }

    #[inline]
    pub const fn heartbeat_ms(&self) -> u64 {
        self.heartbeat_ms
    }
}

impl Default for LampSchedule {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lamp_schedule_defaults() {
        let s = LampSchedule::new();
        assert_eq!(s.min_gap_ms, 10);
        assert_eq!(s.heartbeat_ms, 250);
    }

    #[test]
    fn lamp_schedule_min_gap_and_heartbeat() {
        let mut s = LampSchedule::new();
        assert!(s.should_send(0));
        s.record_sent(0);
        s.mark_dirty();
        assert!(!s.should_send(5));
        assert!(s.should_send(10));
        s.record_sent(10);
        // clean heartbeat
        assert!(!s.should_send(259));
        assert!(s.should_send(260));
    }

    #[test]
    fn lamp_schedule_dirty_and_force() {
        let mut s = LampSchedule::new();
        s.record_sent(0);
        s.mark_dirty();
        assert!(!s.should_send(5));
        assert!(s.should_send(10));
        s.record_sent(10);
        s.force_resend();
        assert!(s.should_send(10));
        s.record_sent(10);
        assert!(!s.should_send(10));
    }

    #[test]
    fn lamp_schedule_standby_wake() {
        let mut s = LampSchedule::new();
        s.record_sent(0);
        s.wake();
        assert!(s.should_send(0));
    }
}
