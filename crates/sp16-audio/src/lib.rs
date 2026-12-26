#![deny(unsafe_code)]

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use sp16_core::{RackId, TrackId};
use sp16_dsp::{
    dsf_condition_return, dsf_condition_send, peak_abs, sanitize_clamp, set_fpscr_fz_dn,
    DSF_RETURN_GAIN,
};
use sp16_seq::{SequencerGrid, DEFAULT_STEP_DIV_PPQ};

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum TailState {
    #[default]
    Sleeping,
    Active,
    TailRemaining(u32),
}

impl TailState {
    #[inline]
    pub const fn is_sleeping(self) -> bool {
        matches!(self, Self::Sleeping)
    }

    #[inline]
    pub const fn advance(self, frames: u32) -> Self {
        match self {
            Self::Sleeping => Self::Sleeping,
            Self::Active => Self::Active,
            Self::TailRemaining(rem) => {
                let left = rem.saturating_sub(frames);
                if left == 0 {
                    Self::Sleeping
                } else {
                    Self::TailRemaining(left)
                }
            }
        }
    }
}

pub trait AudioIoSink {
    type Error;

    fn sample_rate_hz(&self) -> u32;
    fn channels(&self) -> u16;
    fn write_interleaved_f32(&mut self, samples: &[f32]) -> Result<usize, Self::Error>;
}

#[derive(Copy, Clone, Debug)]
pub struct NullAudioSink {
    sample_rate_hz: u32,
    channels: u16,
    frames_written: u64,
    peak_observed: f32,
}

impl NullAudioSink {
    pub const fn new(sample_rate_hz: u32, channels: u16) -> Self {
        Self {
            sample_rate_hz,
            channels,
            frames_written: 0,
            peak_observed: 0.0,
        }
    }

    #[inline]
    pub const fn frames_written(&self) -> u64 {
        self.frames_written
    }

    #[inline]
    pub const fn peak_observed(&self) -> f32 {
        self.peak_observed
    }
}

impl AudioIoSink for NullAudioSink {
    type Error = ();

    fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn write_interleaved_f32(&mut self, samples: &[f32]) -> Result<usize, Self::Error> {
        let ch = usize::from(self.channels.max(1));
        let frames = samples.len() / ch;
        let p = peak_abs(samples);
        if p > self.peak_observed {
            self.peak_observed = p;
        }
        self.frames_written = self.frames_written.saturating_add(frames as u64);
        Ok(frames)
    }
}

/// Lock-free consumer-acked SPSC ring buffer for RT streaming.
///
/// Producer advances `write_pos` and checks free capacity against `read_ack`
/// (never `read_pos`), guaranteeing slots remain immutable while the consumer
/// holds a read window until explicit `ack()`.
#[derive(Debug)]
pub struct StreamRing {
    slots: Box<[AtomicU32]>,
    mask: usize,
    capacity: usize,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
    read_ack: AtomicUsize,
}

impl StreamRing {
    pub fn new_power_of_two(min_capacity: usize) -> Self {
        let cap = min_capacity.max(2).next_power_of_two();
        let slots = (0..cap)
            .map(|_| AtomicU32::new(0))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            slots,
            mask: cap - 1,
            capacity: cap,
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
            read_ack: AtomicUsize::new(0),
        }
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    #[inline]
    pub fn write_pos(&self) -> usize {
        self.write_pos.load(Ordering::Acquire)
    }

    #[inline]
    pub fn read_pos(&self) -> usize {
        self.read_pos.load(Ordering::Acquire)
    }

    #[inline]
    pub fn read_ack(&self) -> usize {
        self.read_ack.load(Ordering::Acquire)
    }

    #[inline]
    pub fn free_to_write(&self) -> usize {
        let w = self.write_pos.load(Ordering::Relaxed);
        let ack = self.read_ack.load(Ordering::Acquire);
        self.capacity.saturating_sub(w.wrapping_sub(ack))
    }

    #[inline]
    pub fn available_to_read(&self) -> usize {
        let w = self.write_pos.load(Ordering::Acquire);
        let r = self.read_pos.load(Ordering::Relaxed);
        w.wrapping_sub(r)
    }

    #[inline]
    pub fn unacked_reads(&self) -> usize {
        let r = self.read_pos.load(Ordering::Acquire);
        let ack = self.read_ack.load(Ordering::Relaxed);
        r.wrapping_sub(ack)
    }

    pub fn push(&self, src: &[f32]) -> usize {
        let w = self.write_pos.load(Ordering::Relaxed);
        let ack = self.read_ack.load(Ordering::Acquire);
        let free = self.capacity.saturating_sub(w.wrapping_sub(ack));
        let n = src.len().min(free);
        for (i, &sample) in src.iter().take(n).enumerate() {
            let idx = w.wrapping_add(i) & self.mask;
            self.slots[idx].store(sample.to_bits(), Ordering::Relaxed);
        }
        self.write_pos.store(w.wrapping_add(n), Ordering::Release);
        n
    }

    pub fn read(&self, dst: &mut [f32]) -> usize {
        let w = self.write_pos.load(Ordering::Acquire);
        let r = self.read_pos.load(Ordering::Relaxed);
        let avail = w.wrapping_sub(r);
        let n = dst.len().min(avail);
        for (i, out) in dst.iter_mut().take(n).enumerate() {
            let idx = r.wrapping_add(i) & self.mask;
            *out = f32::from_bits(self.slots[idx].load(Ordering::Relaxed));
        }
        self.read_pos.store(r.wrapping_add(n), Ordering::Release);
        n
    }

    pub fn ack(&self, count: usize) -> usize {
        let r = self.read_pos.load(Ordering::Acquire);
        let ack = self.read_ack.load(Ordering::Relaxed);
        let unacked = r.wrapping_sub(ack);
        let n = count.min(unacked);
        self.read_ack.store(ack.wrapping_add(n), Ordering::Release);
        n
    }
}

/// Deterministic self-check exercising `sp16-dsp` (`sp16-neon` C11) and `sp16-seq`.
pub fn run_dsp_neon_self_check() -> bool {
    let _fpscr = set_fpscr_fz_dn();

    let qnan = f32::from_bits(0x7FC0_0001);
    let snan = f32::from_bits(0x7F80_0001);
    let subnormal = f32::from_bits(0x0000_0001);
    let mut buf = [
        qnan,
        snan,
        f32::INFINITY,
        f32::NEG_INFINITY,
        subnormal,
        -2.5,
        0.5,
        2.5,
    ];
    let scrubbed = sanitize_clamp(&mut buf, 1.0);
    if scrubbed != 4 {
        return false;
    }
    if buf[0].to_bits() != 0
        || buf[1].to_bits() != 0
        || buf[2].to_bits() != 0
        || buf[3].to_bits() != 0
        || buf[4].to_bits() != 0
        || (buf[5] + 1.0).abs() > 1e-6
        || (buf[6] - 0.5).abs() > 1e-6
        || (buf[7] - 1.0).abs() > 1e-6
    {
        return false;
    }

    let src = [1.0f32, -0.5, f32::NAN, 0.25];
    let mut send = [0.0f32; 4];
    let mut ret = [0.0f32; 4];
    dsf_condition_send(&src, &mut send);
    dsf_condition_return(&src, &mut ret);
    if (send[0] - 0.5).abs() > 1e-6 || (ret[0] - DSF_RETURN_GAIN).abs() > 1e-5 {
        return false;
    }

    let mut grid = SequencerGrid::new();
    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let t0 = TrackId::from_const(0);
    grid.track_mut(r0, t0).set_length_steps(16);
    grid.track_mut(r1, t0).set_length_steps(24);
    let ppq = 16 * DEFAULT_STEP_DIV_PPQ;
    grid.step_at(r0, t0, ppq).get() == 0 && grid.step_at(r1, t0, ppq).get() == 16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_ring_blocks_overwrite_until_consumer_ack() {
        let ring = StreamRing::new_power_of_two(4);
        assert_eq!(ring.capacity(), 4);
        assert_eq!(ring.push(&[1.0, 2.0, 3.0, 4.0]), 4);
        assert_eq!(ring.free_to_write(), 0);
        assert_eq!(ring.push(&[5.0]), 0);

        let mut out = [0.0f32; 2];
        assert_eq!(ring.read(&mut out), 2);
        assert_eq!(out, [1.0, 2.0]);
        assert_eq!(ring.unacked_reads(), 2);

        // Even after read(), producer MUST NOT overwrite until ack().
        assert_eq!(ring.free_to_write(), 0);
        assert_eq!(ring.push(&[5.0]), 0);

        assert_eq!(ring.ack(2), 2);
        assert_eq!(ring.unacked_reads(), 0);
        assert_eq!(ring.free_to_write(), 2);
        assert_eq!(ring.push(&[5.0, 6.0]), 2);

        let mut out2 = [0.0f32; 4];
        assert_eq!(ring.read(&mut out2), 4);
        assert_eq!(out2, [3.0, 4.0, 5.0, 6.0]);
        assert_eq!(ring.ack(4), 4);
    }

    #[test]
    fn tail_state_and_null_sink_and_neon_check_pass() {
        let state = TailState::TailRemaining(128).advance(64);
        assert_eq!(state, TailState::TailRemaining(64));
        assert!(state.advance(64).is_sleeping());

        let mut sink = NullAudioSink::new(44_100, 2);
        assert_eq!(sink.sample_rate_hz(), 44_100);
        assert_eq!(sink.channels(), 2);
        assert_eq!(sink.write_interleaved_f32(&[0.25, -0.75, 0.5, 0.0]), Ok(2));
        assert_eq!(sink.frames_written(), 2);
        assert!((sink.peak_observed() - 0.75).abs() < 1e-6);

        assert!(run_dsp_neon_self_check());
    }
}
