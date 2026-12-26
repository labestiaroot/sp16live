//! Zero-allocation RT audio audit tripwire (`INV-V3-13`).
//!
//! Exports atomic scope & allocation counters plus [`CountingRtAllocator`], which
//! integration and QA test binaries can install as `#[global_allocator]` under
//! `--features rt-audit` to assert literally `0` heap allocations across real-time
//! audio ticks.

#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

thread_local! {
    /// Per-thread RT scope nesting depth initialized via const ELF TLS (zero heap alloc).
    static RT_SCOPE_DEPTH: Cell<u32> = const { Cell::new(0) };
}

static RT_ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Mark the current thread as entering a real-time zero-allocation scope.
///
/// Calls may be nested; the scope stays active until a matching number of
/// [`exit_rt_scope`] calls complete.
#[inline]
pub fn enter_rt_scope() {
    let _ = RT_SCOPE_DEPTH.try_with(|depth| {
        depth.set(depth.get().saturating_add(1));
    });
}

/// Exit the current thread's real-time zero-allocation scope.
#[inline]
pub fn exit_rt_scope() {
    let _ = RT_SCOPE_DEPTH.try_with(|depth| {
        depth.set(depth.get().saturating_sub(1));
    });
}

/// Returns `true` if the calling thread is currently inside an RT scope.
#[inline]
pub fn is_in_rt_scope() -> bool {
    RT_SCOPE_DEPTH
        .try_with(|depth| depth.get() > 0)
        .unwrap_or(false)
}

/// Record a heap allocation/reallocation/deallocation event.
///
/// Increments the atomic violation counter iff the calling thread is currently
/// inside an RT scope (`is_in_rt_scope() == true`).
#[inline]
pub fn record_alloc() {
    if is_in_rt_scope() {
        RT_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

/// Total number of heap operations recorded while inside RT scopes since last reset.
#[inline]
pub fn rt_alloc_count() -> usize {
    RT_ALLOC_COUNT.load(Ordering::Acquire)
}

/// Reset the atomic RT allocation violation counter back to `0`.
#[inline]
pub fn reset_rt_alloc_count() {
    RT_ALLOC_COUNT.store(0, Ordering::Release);
}

/// RAII scope guard that enters an RT zero-allocation scope on construction and
/// exits automatically on drop.
#[derive(Debug)]
pub struct RtScopeGuard {
    _private: (),
}

impl RtScopeGuard {
    #[inline]
    pub fn enter() -> Self {
        enter_rt_scope();
        Self { _private: () }
    }
}

impl Drop for RtScopeGuard {
    #[inline]
    fn drop(&mut self) {
        exit_rt_scope();
    }
}

/// Pass-through `#[global_allocator]` delegating to [`std::alloc::System`] while
/// counting every heap operation performed inside an active RT scope.
///
/// Install in QA / integration harnesses (`#[global_allocator] static ALLOC: CountingRtAllocator = CountingRtAllocator::new();`)
/// to prove `0` heap allocations during `AudioEngine::process_block()`.
#[derive(Copy, Clone, Debug, Default)]
pub struct CountingRtAllocator;

impl CountingRtAllocator {
    pub const fn new() -> Self {
        Self
    }
}

// SAFETY: Every GlobalAlloc method delegates directly to `std::alloc::System` with
// identical layout/pointer invariants while performing only lock-free TLS/atomic reads.
unsafe impl GlobalAlloc for CountingRtAllocator {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record_alloc();
        // SAFETY: Forwarded unchanged to System global allocator.
        unsafe { System.alloc(layout) }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record_alloc();
        // SAFETY: Forwarded unchanged to System global allocator.
        unsafe { System.alloc_zeroed(layout) }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        record_alloc();
        // SAFETY: Forwarded unchanged to System global allocator.
        unsafe { System.dealloc(ptr, layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record_alloc();
        // SAFETY: Forwarded unchanged to System global allocator.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}
