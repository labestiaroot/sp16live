//! Core 1 Lazy-Wake `ForkJoin` Parallel Rack Dispatcher (`ADR-V3 §3.1`, Chaos Domain 5).
//!
//! - [`FORK_THRESHOLD`] = `4` active racks: below `4`, all racks execute strictly inline
//!   on Core 3 and the helper thread is NEVER woken (`worker_wakes` does not increment).
//! - At `>= 4` active racks, Core 3 splits active racks into lower (Core 3) and upper
//!   (Core 1 `fork-join-w0`, `FPSCR.FZ|DN = 0x0300_0000`, `>= 1 MiB` stack) halves.
//! - Each upper-half item uses a lock-free atomic state machine
//!   (`PENDING -> CLAIMED_WORKER | CLAIMED_INLINE -> DONE`) so if Core 1 stalls past
//!   [`FORK_FALLBACK_TIMEOUT_US`] (`100 us`), Core 3 cleanly takes over unclaimed items
//!   inline (`fallback_count += 1`) with **zero audio dropouts** and **zero double-processing**.
//! - Strictly `#![deny(unsafe_code)]`, zero `unwrap`/`expect`/`panic!`, and zero RT heap allocations.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use sp16_core::RACK_COUNT;

use crate::rt::{spawn_rt_thread, RtThreadConfig, RtThreadError, RtThreadRole};

/// Minimum number of active racks required before waking the Core 1 `ForkJoin` worker.
pub const FORK_THRESHOLD: u32 = 4;

/// Maximum bounded join wait (`100 us`) before Core 3 takes over remaining upper-half work inline.
pub const FORK_FALLBACK_TIMEOUT_US: u64 = 100;

const ITEM_PENDING: u8 = 0;
const ITEM_CLAIMED_WORKER: u8 = 1;
const ITEM_CLAIMED_INLINE: u8 = 2;
const ITEM_DONE: u8 = 3;

/// Per-rack parallel task executed across Core 3 and Core 1 (`fork-join-w0`).
pub trait ForkJoinTask: Send + Sync + 'static {
    /// Execute one unit of work for `rack_index` (`0..16`).
    ///
    /// `on_worker` is `true` when invoked on Core 1's lazy-wake helper thread, and
    /// `false` when invoked inline on Core 3 (including timeout fallback takeovers).
    fn execute_rack(&self, rack_index: u8, on_worker: bool);
}

/// Closure adapter implementing [`ForkJoinTask`] for stateless or atomic-backed callables.
pub struct FnForkJoinTask<F>(pub F);

impl<F> ForkJoinTask for FnForkJoinTask<F>
where
    F: Fn(u8, bool) + Send + Sync + 'static,
{
    #[inline]
    fn execute_rack(&self, rack_index: u8, on_worker: bool) {
        (self.0)(rack_index, on_worker);
    }
}

/// Per-dispatch summary returned by [`ForkJoinPool::dispatch_mask`] / [`ForkJoinPool::dispatch_racks`].
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct ForkJoinDispatchReport {
    pub active_racks: u32,
    pub inline_processed: u32,
    pub worker_processed: u32,
    pub woke_worker: bool,
    pub fallback_triggered: bool,
}

/// Cumulative lock-free telemetry counters for [`ForkJoinPool`].
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct ForkJoinStats {
    pub total_dispatches: u64,
    pub inline_only_dispatches: u64,
    pub worker_wakes: u64,
    pub fallback_count: u64,
    pub worker_items_completed: u64,
    pub inline_fallback_items: u64,
}

struct UpperJobSlot {
    upper_len: AtomicUsize,
    upper_racks: [AtomicU8; RACK_COUNT],
    item_states: [AtomicU8; RACK_COUNT],
    active_gen: AtomicU64,
}

impl UpperJobSlot {
    fn new() -> Self {
        Self {
            upper_len: AtomicUsize::new(0),
            upper_racks: core::array::from_fn(|_| AtomicU8::new(0)),
            item_states: core::array::from_fn(|_| AtomicU8::new(ITEM_DONE)),
            active_gen: AtomicU64::new(0),
        }
    }
}

struct ForkJoinShared<T: ForkJoinTask> {
    task: Arc<T>,
    slot: UpperJobSlot,

    wake_mutex: Mutex<u64>,
    wake_cv: Condvar,

    ready_mutex: Mutex<bool>,
    ready_cv: Condvar,

    job_gen: AtomicU64,
    worker_done_gen: AtomicU64,
    worker_busy: AtomicBool,
    shutdown: AtomicBool,

    stall_inject_us: AtomicU64,
    fallback_timeout_us: AtomicU64,

    total_dispatches: AtomicU64,
    inline_only_dispatches: AtomicU64,
    worker_wakes: AtomicU64,
    fallback_count: AtomicU64,
    worker_items_completed: AtomicU64,
    inline_fallback_items: AtomicU64,

    worker_fpscr: AtomicU32,
    worker_fpscr_verified: AtomicBool,
    worker_stack_bytes: AtomicUsize,
}

impl<T: ForkJoinTask> ForkJoinShared<T> {
    fn new(task: Arc<T>) -> Self {
        Self {
            task,
            slot: UpperJobSlot::new(),
            wake_mutex: Mutex::new(0),
            wake_cv: Condvar::new(),
            ready_mutex: Mutex::new(false),
            ready_cv: Condvar::new(),
            job_gen: AtomicU64::new(0),
            worker_done_gen: AtomicU64::new(0),
            worker_busy: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            stall_inject_us: AtomicU64::new(0),
            fallback_timeout_us: AtomicU64::new(FORK_FALLBACK_TIMEOUT_US),
            total_dispatches: AtomicU64::new(0),
            inline_only_dispatches: AtomicU64::new(0),
            worker_wakes: AtomicU64::new(0),
            fallback_count: AtomicU64::new(0),
            worker_items_completed: AtomicU64::new(0),
            inline_fallback_items: AtomicU64::new(0),
            worker_fpscr: AtomicU32::new(0),
            worker_fpscr_verified: AtomicBool::new(false),
            worker_stack_bytes: AtomicUsize::new(0),
        }
    }
}

/// Core 1 lazy-wake `ForkJoin` worker pool with bounded `100 us` Core 3 fallback.
pub struct ForkJoinPool<T: ForkJoinTask> {
    shared: Arc<ForkJoinShared<T>>,
    worker: Option<JoinHandle<()>>,
}

impl<T: ForkJoinTask> ForkJoinPool<T> {
    /// Spawn a Core 1 `ForkJoin` pool via `spawn_rt_thread(ForkJoinWorker)`.
    ///
    /// Returns `Err(RtThreadError)` if the OS refuses worker thread creation.
    pub fn try_new(task: Arc<T>) -> Result<Self, RtThreadError> {
        let shared = Arc::new(ForkJoinShared::new(task));
        let worker_shared = Arc::clone(&shared);

        let cfg = RtThreadConfig::for_role(RtThreadRole::ForkJoinWorker);
        let handle = spawn_rt_thread(cfg, move |report| {
            worker_shared
                .worker_fpscr
                .store(report.fpscr, Ordering::Release);
            worker_shared
                .worker_fpscr_verified
                .store(report.fpscr_fz_dn_verified, Ordering::Release);
            worker_shared
                .worker_stack_bytes
                .store(report.stack_size_bytes, Ordering::Release);

            // Signal construction barrier that FPSCR and stack are initialized and worker is ready.
            {
                let mut ready = match worker_shared.ready_mutex.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                *ready = true;
                worker_shared.ready_cv.notify_all();
            }

            worker_loop(&worker_shared);
        })?;

        // Wait off-RT until the worker has recorded its FPSCR report and entered its idle loop.
        {
            let mut ready = match shared.ready_mutex.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            while !*ready {
                ready = match shared.ready_cv.wait(ready) {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
        }

        Ok(Self {
            shared,
            worker: Some(handle),
        })
    }

    /// Construct a `ForkJoinPool`, gracefully degrading to inline-only mode if thread creation fails.
    pub fn new(task: Arc<T>) -> Self {
        match Self::try_new(Arc::clone(&task)) {
            Ok(pool) => pool,
            Err(_) => Self {
                shared: Arc::new(ForkJoinShared::new(task)),
                worker: None,
            },
        }
    }

    #[inline]
    pub fn task(&self) -> &Arc<T> {
        &self.shared.task
    }

    #[inline]
    pub fn has_worker(&self) -> bool {
        self.worker.is_some()
    }

    /// Deterministic test hook: force the Core 1 worker to stall for `stall_us` microseconds
    /// upon waking before claiming items, exercising Core 3's `100 us` inline fallback path.
    /// Pass `0` to disable stall injection.
    #[inline]
    pub fn inject_worker_stall_us(&self, stall_us: u64) {
        self.shared
            .stall_inject_us
            .store(stall_us, Ordering::Release);
    }

    #[inline]
    pub fn worker_stall_us(&self) -> u64 {
        self.shared.stall_inject_us.load(Ordering::Acquire)
    }

    /// Override bounded fallback join timeout (defaults to [`FORK_FALLBACK_TIMEOUT_US`] = `100 us`).
    #[inline]
    pub fn set_fallback_timeout_us(&self, timeout_us: u64) {
        self.shared
            .fallback_timeout_us
            .store(timeout_us.max(1), Ordering::Release);
    }

    #[inline]
    pub fn fallback_timeout_us(&self) -> u64 {
        self.shared.fallback_timeout_us.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_worker_busy(&self) -> bool {
        self.shared.worker_busy.load(Ordering::Acquire)
    }

    #[inline]
    pub fn worker_wakes(&self) -> u64 {
        self.shared.worker_wakes.load(Ordering::Acquire)
    }

    #[inline]
    pub fn fallback_count(&self) -> u64 {
        self.shared.fallback_count.load(Ordering::Acquire)
    }

    #[inline]
    pub fn worker_fpscr(&self) -> u32 {
        self.shared.worker_fpscr.load(Ordering::Acquire)
    }

    #[inline]
    pub fn worker_fpscr_verified(&self) -> bool {
        self.shared.worker_fpscr_verified.load(Ordering::Acquire)
    }

    #[inline]
    pub fn worker_stack_bytes(&self) -> usize {
        self.shared.worker_stack_bytes.load(Ordering::Acquire)
    }

    /// Snapshot cumulative lock-free ForkJoin statistics.
    pub fn stats(&self) -> ForkJoinStats {
        ForkJoinStats {
            total_dispatches: self.shared.total_dispatches.load(Ordering::Acquire),
            inline_only_dispatches: self.shared.inline_only_dispatches.load(Ordering::Acquire),
            worker_wakes: self.shared.worker_wakes.load(Ordering::Acquire),
            fallback_count: self.shared.fallback_count.load(Ordering::Acquire),
            worker_items_completed: self.shared.worker_items_completed.load(Ordering::Acquire),
            inline_fallback_items: self.shared.inline_fallback_items.load(Ordering::Acquire),
        }
    }

    /// Dispatch all active racks in `active_racks_mask` (bit `r` -> rack `r`).
    pub fn dispatch_mask(&self, active_racks_mask: u16) -> ForkJoinDispatchReport {
        let mut racks = [0u8; RACK_COUNT];
        let mut count = 0usize;
        let mut mask = active_racks_mask;
        while mask != 0 && count < RACK_COUNT {
            let r = mask.trailing_zeros() as u8;
            mask &= mask - 1;
            racks[count] = r;
            count += 1;
        }
        self.dispatch_racks(&racks[..count])
    }

    /// Dispatch an explicit slice of active rack indices (`0..16`, up to `16` items).
    ///
    /// - `< 4` racks: executes strictly inline on Core 3 (`worker_wakes` unchanged).
    /// - `>= 4` racks: dispatches upper half to Core 1 with a `100 us` bounded wait;
    ///   unclaimed upper items are taken over cleanly inline on Core 3 on timeout.
    pub fn dispatch_racks(&self, active_racks: &[u8]) -> ForkJoinDispatchReport {
        self.shared.total_dispatches.fetch_add(1, Ordering::Relaxed);

        let count = active_racks.len().min(RACK_COUNT);
        if count == 0 {
            self.shared
                .inline_only_dispatches
                .fetch_add(1, Ordering::Relaxed);
            return ForkJoinDispatchReport::default();
        }

        // Below FORK_THRESHOLD (4): never wake Core 1 helper thread.
        if (count as u32) < FORK_THRESHOLD || !self.has_worker() {
            self.shared
                .inline_only_dispatches
                .fetch_add(1, Ordering::Relaxed);
            for &rack in &active_racks[..count] {
                self.shared.task.execute_rack(rack, false);
            }
            return ForkJoinDispatchReport {
                active_racks: count as u32,
                inline_processed: count as u32,
                worker_processed: 0,
                woke_worker: false,
                fallback_triggered: false,
            };
        }

        // If the worker is still finishing an earlier stalled generation, never overwrite its slot;
        // execute all racks cleanly inline on Core 3 and account for the fallback.
        if self.shared.worker_busy.load(Ordering::Acquire) {
            let upper_len = count - (count / 2);
            for &rack in &active_racks[..count] {
                self.shared.task.execute_rack(rack, false);
            }
            self.shared.fallback_count.fetch_add(1, Ordering::Relaxed);
            self.shared
                .inline_fallback_items
                .fetch_add(upper_len as u64, Ordering::Relaxed);
            return ForkJoinDispatchReport {
                active_racks: count as u32,
                inline_processed: count as u32,
                worker_processed: 0,
                woke_worker: false,
                fallback_triggered: true,
            };
        }

        let mid = count / 2;
        let lower = &active_racks[..mid];
        let upper = &active_racks[mid..count];
        let upper_len = upper.len();

        // Populate upper-half job slot while worker is guaranteed idle (worker_busy == false).
        for (k, &rack) in upper.iter().enumerate() {
            self.shared.slot.upper_racks[k].store(rack, Ordering::Relaxed);
            self.shared.slot.item_states[k].store(ITEM_PENDING, Ordering::Relaxed);
        }
        self.shared
            .slot
            .upper_len
            .store(upper_len, Ordering::Relaxed);

        let gen = self.shared.job_gen.load(Ordering::Relaxed).wrapping_add(1);
        self.shared.slot.active_gen.store(gen, Ordering::Relaxed);
        self.shared.worker_busy.store(true, Ordering::Release);
        self.shared.job_gen.store(gen, Ordering::Release);

        // Futex/condvar wake of lazy-parked Core 1 worker (zero heap allocation on Linux).
        {
            let mut wake_gen = match self.shared.wake_mutex.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            *wake_gen = gen;
        }
        self.shared.wake_cv.notify_one();
        self.shared.worker_wakes.fetch_add(1, Ordering::Relaxed);

        // Execute lower half inline on Core 3 concurrently with Core 1 worker.
        for &rack in lower {
            self.shared.task.execute_rack(rack, false);
        }

        // Bounded spin-join up to fallback_timeout_us (default 100 us).
        let timeout =
            Duration::from_micros(self.shared.fallback_timeout_us.load(Ordering::Acquire));
        let join_start = Instant::now();
        while self.shared.worker_done_gen.load(Ordering::Acquire) != gen {
            if join_start.elapsed() >= timeout {
                break;
            }
            core::hint::spin_loop();
        }

        if self.shared.worker_done_gen.load(Ordering::Acquire) == gen {
            return ForkJoinDispatchReport {
                active_racks: count as u32,
                inline_processed: mid as u32,
                worker_processed: upper_len as u32,
                woke_worker: true,
                fallback_triggered: false,
            };
        }

        // Bounded timeout exceeded: Core 3 takes over any ITEM_PENDING items via atomic CAS
        // so every rack executes strictly once (zero dropouts, zero double-processing).
        let mut inline_taken = 0u32;
        let mut worker_done_items = 0u32;

        for (k, &rack) in upper.iter().enumerate() {
            match self.shared.slot.item_states[k].compare_exchange(
                ITEM_PENDING,
                ITEM_CLAIMED_INLINE,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.shared.task.execute_rack(rack, false);
                    self.shared.slot.item_states[k].store(ITEM_DONE, Ordering::Release);
                    inline_taken += 1;
                }
                Err(ITEM_DONE) => {
                    worker_done_items += 1;
                }
                Err(ITEM_CLAIMED_WORKER) => {
                    while self.shared.slot.item_states[k].load(Ordering::Acquire) != ITEM_DONE {
                        core::hint::spin_loop();
                    }
                    worker_done_items += 1;
                }
                Err(_) => {}
            }
        }

        self.shared.fallback_count.fetch_add(1, Ordering::Relaxed);
        self.shared
            .inline_fallback_items
            .fetch_add(u64::from(inline_taken), Ordering::Relaxed);

        ForkJoinDispatchReport {
            active_racks: count as u32,
            inline_processed: (mid as u32) + inline_taken,
            worker_processed: worker_done_items,
            woke_worker: true,
            fallback_triggered: true,
        }
    }
}

impl<T: ForkJoinTask> Drop for ForkJoinPool<T> {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        {
            let mut wake_gen = match self.shared.wake_mutex.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            *wake_gen = wake_gen.wrapping_add(1);
        }
        self.shared.wake_cv.notify_all();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn worker_loop<T: ForkJoinTask>(shared: &ForkJoinShared<T>) {
    let mut last_gen = 0u64;

    loop {
        // Park lazily on condvar until a new generation or shutdown arrives.
        let target_gen = {
            let mut guard = match shared.wake_mutex.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            while !shared.shutdown.load(Ordering::Acquire)
                && shared.job_gen.load(Ordering::Acquire) == last_gen
            {
                guard = match shared.wake_cv.wait(guard) {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
            if shared.shutdown.load(Ordering::Acquire) {
                return;
            }
            shared.job_gen.load(Ordering::Acquire)
        };

        if target_gen == last_gen {
            continue;
        }
        last_gen = target_gen;

        #[cfg(feature = "rt-audit")]
        let _rt_guard = crate::rt_audit::RtScopeGuard::enter();

        // Deterministic stall injection hook for Chaos Domain 5 fallback verification.
        let stall_us = shared.stall_inject_us.load(Ordering::Acquire);
        if stall_us > 0 {
            let stall_dur = Duration::from_micros(stall_us);
            let t0 = Instant::now();
            if stall_us >= 50 {
                std::thread::sleep(stall_dur);
            }
            while t0.elapsed() < stall_dur {
                core::hint::spin_loop();
            }
        }

        let upper_len = shared
            .slot
            .upper_len
            .load(Ordering::Acquire)
            .min(RACK_COUNT);
        let mut completed_here = 0u64;
        for k in 0..upper_len {
            if shared.slot.item_states[k]
                .compare_exchange(
                    ITEM_PENDING,
                    ITEM_CLAIMED_WORKER,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                let rack_idx = shared.slot.upper_racks[k].load(Ordering::Relaxed);
                shared.task.execute_rack(rack_idx, true);
                shared.slot.item_states[k].store(ITEM_DONE, Ordering::Release);
                completed_here += 1;
            }
        }

        if completed_here > 0 {
            shared
                .worker_items_completed
                .fetch_add(completed_here, Ordering::Relaxed);
        }

        shared.worker_done_gen.store(target_gen, Ordering::Release);
        shared.worker_busy.store(false, Ordering::Release);
    }
}
