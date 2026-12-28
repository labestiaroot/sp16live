//! M0 Audio I/O sink contract (`AudioIoSink`, `NullAudioSink`) and
//! consumer-acked SPSC streaming ring buffer (`StreamRing`).

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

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

    /// Producer-side flush discarding all currently buffered unread frames under the
    /// `DiskStreamer` seek-generation handshake (consumer pauses reads until acked; zero alloc).
    #[inline]
    pub fn discard_producer(&self) -> usize {
        let w = self.write_pos.load(Ordering::Acquire);
        let ack = self.read_ack.load(Ordering::Acquire);
        let discarded = w.wrapping_sub(ack);
        self.read_pos.store(w, Ordering::Release);
        self.read_ack.store(w, Ordering::Release);
        discarded
    }

    /// Consumer-side SPSC flush discarding all currently buffered unread frames (zero alloc).
    #[inline]
    pub fn discard_available(&self) -> usize {
        let w = self.write_pos.load(Ordering::Acquire);
        let ack = self.read_ack.load(Ordering::Relaxed);
        let discarded = w.wrapping_sub(ack);
        self.read_pos.store(w, Ordering::Release);
        self.read_ack.store(w, Ordering::Release);
        discarded
    }
}
