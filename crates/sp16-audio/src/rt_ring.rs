//! Lock-free fixed-capacity SPSC ring buffer (`RtRing<T, const N: usize>`)
//! for UI/Model -> Audio RT commands and Audio RT -> UI telemetry (`INV-V3-13`).
//!
//! Zero heap allocations after construction, zero blocking, cache-line padded
//! producer/consumer cursors, and atomic misuse guards preventing UB even if
//! shared through `Arc<RtRing<T, N>>`.

#![allow(unsafe_code)]

use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

#[repr(align(64))]
#[derive(Debug)]
struct CachePaddedCursor {
    pos: AtomicUsize,
    busy: AtomicBool,
}

impl CachePaddedCursor {
    const fn new() -> Self {
        Self {
            pos: AtomicUsize::new(0),
            busy: AtomicBool::new(false),
        }
    }
}

/// Lock-free fixed-capacity SPSC ring buffer supporting any `N >= 1`.
///
/// Uses mirrored `0..(2 * N)` head/tail cursors so full capacity `N` is usable
/// without modulo division or wraparound ambiguity.
pub struct RtRing<T, const N: usize> {
    slots: Box<[UnsafeCell<MaybeUninit<T>>]>,
    write: CachePaddedCursor,
    read: CachePaddedCursor,
}

// SAFETY: `RtRing` synchronizes all slot writes/reads via Acquire/Release atomic
// cursors and enforces single-writer / single-reader access with lock-free atomic
// `busy` guards, so transferring `T: Send` across threads is sound.
unsafe impl<T: Send, const N: usize> Send for RtRing<T, N> {}
// SAFETY: Shared references use lock-free atomic `busy` CAS guards before mutating
// producer/consumer slots, guaranteeing exclusive slot access per endpoint.
unsafe impl<T: Send, const N: usize> Sync for RtRing<T, N> {}

impl<T, const N: usize> RtRing<T, N> {
    /// Allocate the fixed `N`-slot ring buffer once off-RT.
    ///
    /// Performs zero subsequent allocations for the lifetime of the ring.
    pub fn new() -> Self {
        let mut slots = Vec::with_capacity(N);
        for _ in 0..N {
            slots.push(UnsafeCell::new(MaybeUninit::uninit()));
        }
        Self {
            slots: slots.into_boxed_slice(),
            write: CachePaddedCursor::new(),
            read: CachePaddedCursor::new(),
        }
    }

    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    #[inline]
    const fn dist(w: usize, r: usize) -> usize {
        if N == 0 {
            0
        } else if w >= r {
            w - r
        } else {
            (2 * N) - r + w
        }
    }

    #[inline]
    const fn slot_index(pos: usize) -> usize {
        if pos >= N {
            pos - N
        } else {
            pos
        }
    }

    #[inline]
    const fn advance(pos: usize) -> usize {
        let next = pos + 1;
        if next >= 2 * N {
            0
        } else {
            next
        }
    }

    /// Approximate number of queued elements currently in the ring.
    #[inline]
    pub fn len(&self) -> usize {
        let w = self.write.pos.load(Ordering::Acquire);
        let r = self.read.pos.load(Ordering::Acquire);
        Self::dist(w, r)
    }

    /// Returns `true` when no items are queued.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns `true` when the ring has reached capacity `N`.
    #[inline]
    pub fn is_full(&self) -> bool {
        N == 0 || self.len() >= N
    }

    /// Push a single item without blocking or allocating.
    ///
    /// Returns `Err(value)` if the ring is full (or if another producer is
    /// concurrently active on the same shared reference).
    #[inline]
    pub fn try_push(&self, value: T) -> Result<(), T> {
        if N == 0 {
            return Err(value);
        }
        if self
            .write
            .busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err(value);
        }

        let w = self.write.pos.load(Ordering::Relaxed);
        let r = self.read.pos.load(Ordering::Acquire);
        if Self::dist(w, r) >= N {
            self.write.busy.store(false, Ordering::Release);
            return Err(value);
        }

        let idx = Self::slot_index(w);
        // SAFETY: SPSC single-producer/single-consumer invariant — slot `idx` is not readable
        // by the consumer because `dist(w, r) < N` proves the producer has not yet published
        // it, and `write.busy` (Acquire/Release) grants this producer exclusive ownership of
        // `idx` for the duration of the write. No other producer may touch the slot.
        unsafe {
            (*self.slots[idx].get()).write(value);
        }

        self.write.pos.store(Self::advance(w), Ordering::Release);
        self.write.busy.store(false, Ordering::Release);
        Ok(())
    }

    /// Pop the oldest queued item without blocking or allocating.
    ///
    /// Returns `None` if the ring is empty (or if another consumer is concurrently
    /// active on the same shared reference).
    #[inline]
    pub fn try_pop(&self) -> Option<T> {
        if N == 0 {
            return None;
        }
        if self
            .read
            .busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return None;
        }

        let r = self.read.pos.load(Ordering::Relaxed);
        let w = self.write.pos.load(Ordering::Acquire);
        if r == w {
            self.read.busy.store(false, Ordering::Release);
            return None;
        }

        let idx = Self::slot_index(r);
        // SAFETY: SPSC single-producer/single-consumer invariant — `w != r` with Acquire
        // ordering on `write.pos` (Release) guarantees the producer finished writing slot
        // `idx` before publishing it, and `read.busy` (Acquire/Release) grants this consumer
        // exclusive ownership of `idx` for the duration of the read.
        let value = unsafe { (*self.slots[idx].get()).assume_init_read() };

        self.read.pos.store(Self::advance(r), Ordering::Release);
        self.read.busy.store(false, Ordering::Release);
        Some(value)
    }

    /// Drain up to `max_items` queued values into callback `f`, returning the count drained.
    #[inline]
    pub fn drain_up_to<F: FnMut(T)>(&self, max_items: usize, mut f: F) -> usize {
        let mut drained = 0usize;
        while drained < max_items {
            match self.try_pop() {
                Some(item) => {
                    f(item);
                    drained += 1;
                }
                None => break,
            }
        }
        drained
    }

    /// Split an `Arc<RtRing<T, N>>` into dedicated producer and consumer handles.
    pub fn split(self: Arc<Self>) -> (RtRingProducer<T, N>, RtRingConsumer<T, N>) {
        (
            RtRingProducer {
                ring: Arc::clone(&self),
            },
            RtRingConsumer { ring: self },
        )
    }
}

impl<T, const N: usize> Default for RtRing<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> Drop for RtRing<T, N> {
    fn drop(&mut self) {
        while self.try_pop().is_some() {}
    }
}

impl<T, const N: usize> std::fmt::Debug for RtRing<T, N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RtRing")
            .field("capacity", &N)
            .field("len", &self.len())
            .finish()
    }
}

/// Exclusive producer endpoint for an [`RtRing`].
#[derive(Debug)]
pub struct RtRingProducer<T, const N: usize> {
    ring: Arc<RtRing<T, N>>,
}

impl<T, const N: usize> RtRingProducer<T, N> {
    #[inline]
    pub fn try_push(&mut self, value: T) -> Result<(), T> {
        self.ring.try_push(value)
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.ring.capacity()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.ring.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }

    #[inline]
    pub fn is_full(&self) -> bool {
        self.ring.is_full()
    }
}

/// Exclusive consumer endpoint for an [`RtRing`].
#[derive(Debug)]
pub struct RtRingConsumer<T, const N: usize> {
    ring: Arc<RtRing<T, N>>,
}

impl<T, const N: usize> RtRingConsumer<T, N> {
    #[inline]
    pub fn try_pop(&mut self) -> Option<T> {
        self.ring.try_pop()
    }

    #[inline]
    pub fn drain_up_to<F: FnMut(T)>(&mut self, max_items: usize, f: F) -> usize {
        self.ring.drain_up_to(max_items, f)
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.ring.capacity()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.ring.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }
}

/// Capacity of `AudioEngine::retired_ring` for zero-drop Core 3 resource retirement.
pub const RETIRED_RING_CAPACITY: usize = 128;

/// Heap- or DSO-backed audio engine resource retired by Core 3 without executing
/// `free()`, `munmap()`, or `dlclose()` on the real-time thread (`TM-V3-09`, `INV-V3-13`).
///
/// Core 0 drains these off-RT via `AudioEngine::pop_retired()` so all deallocations,
/// budget releases, and CLAP plugin teardowns execute strictly off Core 3.
pub enum RetiredObject {
    Sample(crate::voice::SampleBuffer),
    Pattern(Box<sp16_seq::PatternData>),
    ArrangerSections(Vec<sp16_seq::ArrangerRtSection>),
    ClapSlot(crate::clap::ClapSlotRuntime),
    FxProcessor(Box<crate::fx_pool::FxSlotProcessor>),
    DiskStreamer(Box<crate::disk_streamer::DiskStreamer>),
}

impl std::fmt::Debug for RetiredObject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sample(s) => f
                .debug_tuple("RetiredObject::Sample")
                .field(&s.len())
                .finish(),
            Self::Pattern(_) => f.write_str("RetiredObject::Pattern(..)"),
            Self::ArrangerSections(v) => f
                .debug_tuple("RetiredObject::ArrangerSections")
                .field(&v.len())
                .finish(),
            Self::ClapSlot(rt) => f
                .debug_tuple("RetiredObject::ClapSlot")
                .field(&rt.plugin_id())
                .finish(),
            Self::FxProcessor(fx) => f
                .debug_tuple("RetiredObject::FxProcessor")
                .field(&fx.kind())
                .finish(),
            Self::DiskStreamer(ds) => f
                .debug_tuple("RetiredObject::DiskStreamer")
                .field(&ds.total_frames())
                .finish(),
        }
    }
}
