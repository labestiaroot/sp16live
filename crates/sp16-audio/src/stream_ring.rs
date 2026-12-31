//! M0 Audio I/O sink contract (`AudioIoSink`, `NullAudioSink`) and
//! consumer-acked SPSC streaming ring buffer (`StreamRing`).

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use sp16_dsp::peak_abs;

/// Hardware-independent audio sink trait implemented by Triple-SSI ALSA
/// (`sp16-app`) and offline/cpal simulator sinks (`sp16-sim`).
pub trait AudioIoSink {
    type Error;

    fn sample_rate_hz(&self) -> u32;
    fn channels(&self) -> u16;
    fn write_interleaved_f32(&mut self, samples: &[f32]) -> Result<usize, Self::Error>;
}

/// Deterministic silent sink tracking written frames and observed peak amplitude.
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
    /// Producer-only discard epoch + target, consumed by the consumer thread atomically.
    reset_gen: AtomicU64,
    reset_target: AtomicUsize,
    reset_ack_gen: AtomicU64,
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
            reset_gen: AtomicU64::new(0),
            reset_target: AtomicUsize::new(0),
            reset_ack_gen: AtomicU64::new(0),
        }
    }

    /// Consumer-side atomic catch-up for producer-requested discards (zero alloc, never writes
    /// `read_pos`/`read_ack` from the producer thread). Clamps target within `[read_ack, write_pos]`
    /// so the consumer never rewinds past the ack cursor or advances past the write cursor.
    #[inline]
    fn catch_up_reset(&self) {
        loop {
            let gen = self.reset_gen.load(Ordering::Acquire);
            if gen == self.reset_ack_gen.load(Ordering::Relaxed) {
                return;
            }
            let target = self.reset_target.load(Ordering::Acquire);
            if self.reset_gen.load(Ordering::Acquire) != gen {
                continue;
            }
            let w = self.write_pos.load(Ordering::Acquire);
            let ack = self.read_ack.load(Ordering::Acquire);
            let r = self.read_pos.load(Ordering::Acquire);
            let floor = ack.max(r.min(w));
            let ceiled = target.min(w);
            let eff = ceiled.max(floor);
            self.read_pos.store(eff, Ordering::Release);
            self.read_ack.store(eff, Ordering::Release);
            self.reset_ack_gen.store(gen, Ordering::Release);
            if self.reset_gen.load(Ordering::Acquire) == gen {
                return;
            }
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
        self.catch_up_reset();
        let w = self.write_pos.load(Ordering::Acquire);
        let r = self.read_pos.load(Ordering::Relaxed);
        w.wrapping_sub(r)
    }

    #[inline]
    pub fn unacked_reads(&self) -> usize {
        self.catch_up_reset();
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
        self.catch_up_reset();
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
        self.catch_up_reset();
        let r = self.read_pos.load(Ordering::Acquire);
        let ack = self.read_ack.load(Ordering::Relaxed);
        let unacked = r.wrapping_sub(ack);
        let n = count.min(unacked);
        self.read_ack.store(ack.wrapping_add(n), Ordering::Release);
        n
    }

    /// Producer-side lock-free flush request under the SPSC contract: the producer NEVER writes
    /// consumer cursors (`read_pos`/`read_ack`); it only publishes a reset epoch + target so the
    /// consumer thread atomically catches up on its next consumer call (zero alloc).
    #[inline]
    pub fn discard_producer(&self) -> usize {
        let w = self.write_pos.load(Ordering::Acquire);
        let ack = self.read_ack.load(Ordering::Acquire);
        let discarded = w.wrapping_sub(ack);
        self.reset_target.store(w, Ordering::Release);
        self.reset_gen.fetch_add(1, Ordering::AcqRel);
        discarded
    }

    /// Consumer-side SPSC flush discarding all currently buffered unread frames (zero alloc).
    #[inline]
    pub fn discard_available(&self) -> usize {
        self.catch_up_reset();
        let w = self.write_pos.load(Ordering::Acquire);
        let ack = self.read_ack.load(Ordering::Relaxed);
        let discarded = w.wrapping_sub(ack);
        self.read_pos.store(w, Ordering::Release);
        self.read_ack.store(w, Ordering::Release);
        discarded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn producer_discard_epoch_handoff_is_consumer_owned() {
        let ring = StreamRing::new_power_of_two(8);
        assert_eq!(ring.push(&[1.0, 2.0, 3.0, 4.0]), 4);
        let mut head = [0.0f32; 2];
        assert_eq!(ring.read(&mut head), 2);
        assert_eq!(ring.ack(1), 1);
        let r_before = ring.read_pos();
        let ack_before = ring.read_ack();

        let discarded = ring.discard_producer();
        assert_eq!(discarded, 3);
        // Producer MUST NOT touch consumer-owned cursors.
        assert_eq!(ring.read_pos(), r_before);
        assert_eq!(ring.read_ack(), ack_before);

        // Consumer observes the new epoch on its next consumer call and catches up atomically.
        assert_eq!(ring.available_to_read(), 0);
        assert_eq!(ring.read_pos(), ring.write_pos());
        assert_eq!(ring.read_ack(), ring.write_pos());
        assert_eq!(ring.unacked_reads(), 0);

        assert_eq!(ring.push(&[9.0, 8.0]), 2);
        let mut out = [0.0f32; 4];
        assert_eq!(ring.read(&mut out), 2);
        assert_eq!(out[..2], [9.0, 8.0]);
        assert_eq!(ring.ack(2), 2);

        // Consumer-side discard also catches up any pending producer reset first.
        assert_eq!(ring.push(&[5.0, 6.0, 7.0]), 3);
        assert_eq!(ring.discard_producer(), 3);
        assert_eq!(ring.discard_available(), 0);
        assert_eq!(ring.available_to_read(), 0);
    }

    #[test]
    fn consumer_read_returns_empty_after_pending_reset_and_resumes_with_new_data() {
        let ring = StreamRing::new_power_of_two(4);
        assert_eq!(ring.push(&[1.0, 2.0, 3.0]), 3);
        let _ = ring.discard_producer();
        let mut out = [42.0f32; 3];
        assert_eq!(ring.read(&mut out), 0);
        assert_eq!(ring.push(&[4.0, 5.0]), 2);
        assert_eq!(ring.read(&mut out), 2);
        assert_eq!(out[..2], [4.0, 5.0]);
    }
}
