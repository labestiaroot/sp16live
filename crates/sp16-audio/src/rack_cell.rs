//! Audited lock-free disjoint cell (`RackCell<T>`) and RAII owned `MemoryBudget` lease
//! (`OwnedBudgetGuard`).
//!
//! Isolates the minimal `unsafe` required for:
//! 1. Zero-`Mutex` disjoint per-rack parallel DSP across Core 3 and Core 1 (`ForkJoinPool`),
//!    enforced at runtime with a single uncontended `AtomicBool` CAS.
//! 2. Retaining a real `sp16_core::BudgetGuard` alongside an `Arc<MemoryBudget>` inside
//!    `'static` `SampleBuffer` assets so resident bytes are released automatically on drop.

#![allow(unsafe_code)]

use core::cell::UnsafeCell;
use core::mem::ManuallyDrop;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use sp16_core::{BudgetError, BudgetGuard, BudgetPool, MemoryBudget};

/// Lock-free single-owner cell guarded by an `AtomicBool` exclusivity flag (zero `Mutex`,
/// zero syscalls, zero heap allocations).
///
/// Designed specifically for disjoint per-rack ownership across Core 3 and Core 1 where
/// `ForkJoinPool` guarantees at most one thread accesses rack `r` at any instant.
#[derive(Debug)]
pub struct RackCell<T> {
    borrowed: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: Exclusive mutable access is dynamically enforced by `borrowed` (`AcqRel` CAS).
unsafe impl<T: Send> Sync for RackCell<T> {}
// SAFETY: Owning a `RackCell<T>` transfers ownership of `T`.
unsafe impl<T: Send> Send for RackCell<T> {}

impl<T> RackCell<T> {
    #[inline]
    pub const fn new(value: T) -> Self {
        Self {
            borrowed: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    /// Attempt to acquire exclusive mutable access without blocking or syscalls.
    #[inline]
    pub fn try_borrow_mut(&self) -> Option<RackCellGuard<'_, T>> {
        if self
            .borrowed
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            Some(RackCellGuard { cell: self })
        } else {
            None
        }
    }

    /// Bounded lock-free spin acquire: retries at most `max_spins` times, then bails out
    /// cleanly with `None` so a stalled worker/thread can never wedge Core 3 forever.
    #[inline]
    pub fn try_borrow_mut_spin(&self, max_spins: u32) -> Option<RackCellGuard<'_, T>> {
        for _ in 0..max_spins {
            if let Some(guard) = self.try_borrow_mut() {
                return Some(guard);
            }
            core::hint::spin_loop();
        }
        None
    }

    /// Acquire exclusive mutable access via a bounded lock-free spin (never calls OS
    /// mutex/futex, never blocks unboundedly; returns `None` if a holder stalls).
    #[inline]
    pub fn borrow_mut_lockfree(&self) -> Option<RackCellGuard<'_, T>> {
        self.try_borrow_mut_spin(4096)
    }

    /// Direct mutable reference when caller already has `&mut self`.
    #[inline]
    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }
}

/// RAII exclusivity guard for [`RackCell<T>`].
pub struct RackCellGuard<'a, T> {
    cell: &'a RackCell<T>,
}

impl<T> Deref for RackCellGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        // SAFETY: `self.cell.borrowed` was acquired via CAS before creating this guard.
        unsafe { &*self.cell.value.get() }
    }
}

impl<T> DerefMut for RackCellGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: `self.cell.borrowed` guarantees unique mutable access for this guard's lifetime.
        unsafe { &mut *self.cell.value.get() }
    }
}

impl<T> Drop for RackCellGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.cell.borrowed.store(false, Ordering::Release);
    }
}

/// Owned RAII wrapper pairing an `Arc<MemoryBudget>` with a real `sp16_core::BudgetGuard`.
///
/// Guarantees strict drop ordering (`guard` drops BEFORE `_owner`) so `MemoryBudget::release`
/// always executes while the backing `Arc<MemoryBudget>` allocation is alive.
#[derive(Debug)]
pub struct OwnedBudgetGuard {
    guard: ManuallyDrop<BudgetGuard<'static>>,
    _owner: Arc<MemoryBudget>,
}

// SAFETY: `BudgetGuard<'static>` only holds a shared `&MemoryBudget` (all atomic ops) + `Copy`
// fields, and `_owner: Arc<MemoryBudget>` is `Send + Sync`.
unsafe impl Send for OwnedBudgetGuard {}
// SAFETY: Shared references only read `Copy` metadata (`pool()`, `bytes()`).
unsafe impl Sync for OwnedBudgetGuard {}

impl OwnedBudgetGuard {
    /// Reserve `bytes` in `pool` against `budget` and return an owned `'static` guard.
    pub fn try_reserve(
        budget: Arc<MemoryBudget>,
        pool: BudgetPool,
        bytes: usize,
    ) -> Result<Self, BudgetError> {
        let ptr: *const MemoryBudget = Arc::as_ptr(&budget);
        // SAFETY: `ptr` points to the heap allocation owned by `budget: Arc<MemoryBudget>`,
        // whose address is pinned for the lifetime of `_owner`. `self.guard` is dropped inside
        // `Drop::drop` strictly before `_owner` is dropped, so the reference never dangles.
        let static_ref: &'static MemoryBudget = unsafe { &*ptr };
        let guard = static_ref.try_reserve(pool, bytes)?;
        Ok(Self {
            guard: ManuallyDrop::new(guard),
            _owner: budget,
        })
    }

    #[inline]
    pub fn pool(&self) -> BudgetPool {
        self.guard.pool()
    }

    #[inline]
    pub fn bytes(&self) -> usize {
        self.guard.bytes()
    }
}

impl Drop for OwnedBudgetGuard {
    fn drop(&mut self) {
        // SAFETY: `self._owner` is still alive at this point; dropping `self.guard` releases
        // the atomic reservation before `_owner` drops immediately afterward.
        unsafe {
            ManuallyDrop::drop(&mut self.guard);
        }
    }
}

/// Allocate a zeroed `4,000 ms` [`sp16_dsp::DelayBuffer`] (`~1.41 MiB`) directly on the heap
/// without ever staging a `1.41 MiB` temporary on the thread stack (safe on `1 MiB` RT stacks
/// and debug builds).
pub fn alloc_zeroed_delay_buffer() -> Box<sp16_dsp::DelayBuffer> {
    let layout = core::alloc::Layout::new::<sp16_dsp::DelayBuffer>();
    // SAFETY: `DelayBuffer` consists exclusively of `[f32; DELAY_4S_LEN]` arrays and `usize`,
    // for which all-zero bytes are a valid bit representation identical to `DelayBuffer::ZERO`.
    let raw = unsafe { std::alloc::alloc_zeroed(layout) as *mut sp16_dsp::DelayBuffer };
    if raw.is_null() {
        std::alloc::handle_alloc_error(layout);
    }
    // SAFETY: `raw` is non-null, properly aligned for `DelayBuffer`, zero-initialized, and
    // allocated via the global allocator with `Layout::new::<DelayBuffer>()`.
    unsafe { Box::from_raw(raw) }
}

/// Lock-free scoped immutable pointer bridge for passing `&T` from Core 3 into a
/// bounded `ForkJoinPool::dispatch_mask` call without cloning or heap allocations.
///
/// Soundness guarantee (strictly crate-internal, zero public UB):
/// - `scope()` / `scope_slice()` are closure-scoped (never returning a guard that could be
///   `mem::forget`ted) and clear the pointer via `SeqCst` inside an unwind-safe `Drop` guard.
/// - `with_ref()` / `with_slice()` increment `active_readers` with `SeqCst` BEFORE loading
///   the pointer and decrement via an unwind-safe guard; `scope()` spins until
///   `active_readers == 0` before returning, making UAF mathematically impossible.
pub(crate) struct ScopedReadPtr<T: ?Sized> {
    ptr: std::sync::atomic::AtomicPtr<()>,
    len: std::sync::atomic::AtomicUsize,
    active_readers: std::sync::atomic::AtomicUsize,
    _marker: core::marker::PhantomData<*const T>,
}

// SAFETY: Only shared immutable references (`&T`) are read while `T: Sync`, and `scope()`
// waits until all concurrent readers drop their borrows before ending the lifetime of `value`.
unsafe impl<T: Sync + ?Sized> Sync for ScopedReadPtr<T> {}
// SAFETY: Pointer is unconditionally cleared and drained before the referent's borrow ends.
unsafe impl<T: Sync + ?Sized> Send for ScopedReadPtr<T> {}

struct ScopedClearGuard<'a, T: ?Sized> {
    slot: &'a ScopedReadPtr<T>,
}

impl<T: ?Sized> Drop for ScopedClearGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.slot.ptr.store(core::ptr::null_mut(), Ordering::SeqCst);
        self.slot.len.store(0, Ordering::Release);
        while self.slot.active_readers.load(Ordering::SeqCst) != 0 {
            core::hint::spin_loop();
        }
    }
}

struct ActiveReaderGuard<'a, T: ?Sized> {
    slot: &'a ScopedReadPtr<T>,
}

impl<T: ?Sized> Drop for ActiveReaderGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.slot.active_readers.fetch_sub(1, Ordering::SeqCst);
    }
}

impl<T: Sync> ScopedReadPtr<T> {
    pub(crate) const fn null() -> Self {
        Self {
            ptr: std::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
            len: std::sync::atomic::AtomicUsize::new(0),
            active_readers: std::sync::atomic::AtomicUsize::new(0),
            _marker: core::marker::PhantomData,
        }
    }

    /// Publish `value` immutably strictly for the dynamic extent of closure `f`.
    #[inline]
    pub(crate) fn scope<R>(&self, value: &T, f: impl FnOnce() -> R) -> R {
        self.ptr
            .store((value as *const T) as *mut (), Ordering::SeqCst);
        let _clear = ScopedClearGuard { slot: self };
        f()
    }

    /// Borrow the published reference strictly within an active [`Self::scope`] call.
    #[inline]
    pub(crate) fn with_ref<R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        self.active_readers.fetch_add(1, Ordering::SeqCst);
        let _reader = ActiveReaderGuard { slot: self };
        let raw = self.ptr.load(Ordering::SeqCst) as *const T;
        if raw.is_null() {
            None
        } else {
            // SAFETY: `active_readers` was incremented with `SeqCst` before observing non-null
            // `raw`, so `ScopedClearGuard::drop` cannot finish (and the referent cannot end)
            // until `_reader` drops after `f` returns or unwinds.
            Some(f(unsafe { &*raw }))
        }
    }
}

impl<T: Sync> ScopedReadPtr<[T]> {
    pub(crate) const fn null_slice() -> Self {
        Self {
            ptr: std::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
            len: std::sync::atomic::AtomicUsize::new(0),
            active_readers: std::sync::atomic::AtomicUsize::new(0),
            _marker: core::marker::PhantomData,
        }
    }

    /// Publish `slice` immutably strictly for the dynamic extent of closure `f`.
    #[inline]
    pub(crate) fn scope_slice<R>(&self, slice: &[T], f: impl FnOnce() -> R) -> R {
        self.len.store(slice.len(), Ordering::Release);
        self.ptr.store(slice.as_ptr() as *mut (), Ordering::SeqCst);
        let _clear = ScopedClearGuard { slot: self };
        f()
    }

    /// Borrow the published slice strictly within an active [`Self::scope_slice`] call.
    #[inline]
    pub(crate) fn with_slice<R>(&self, f: impl FnOnce(&[T]) -> R) -> Option<R> {
        self.active_readers.fetch_add(1, Ordering::SeqCst);
        let _reader = ActiveReaderGuard { slot: self };
        let raw = self.ptr.load(Ordering::SeqCst) as *const T;
        if raw.is_null() {
            None
        } else {
            let len = self.len.load(Ordering::Acquire);
            // SAFETY: `len` was stored before `ptr` (`SeqCst`) and `active_readers` pins the
            // slice alive until `_reader` drops.
            Some(f(unsafe { core::slice::from_raw_parts(raw, len) }))
        }
    }
}
