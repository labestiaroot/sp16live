//! Hardware-safe Real-Time Thread Trampoline (`spawn_rt_thread`, `ERR-12`, `P0-3`).
//!
//! Every RT/DSP thread is created through [`spawn_rt_thread`], which guarantees:
//! 1. Stack size `>= 1 MiB` (`1,048,576 B`) with pre-fault stack probe.
//! 2. ARMv7 VFPv3 `FPSCR.FZ | FPSCR.DN` (`0x0300_0000`) via [`enter_audio_rt_fp_mode`].
//! 3. `mlockall(MCL_CURRENT)` ONLY (`ERR-12`; future-page locking permanently forbidden) via
//!    `sp16_hal_sys::mlock_current_only()` with graceful non-root fallback on host/CI.
//! 4. Single-core CPU affinity pinning via `sp16_hal_sys::rt_set_cpu_affinity()`
//!    with graceful fallback on host/CI.

use std::hint::black_box;
use std::io;
use std::thread::{Builder, JoinHandle};

use sp16_dsp::set_fpscr_fz_dn;
use sp16_hal_sys::{mlock_current_only, rt_set_cpu_affinity, sys_sched_set_fifo, HalStatus};

/// Minimum guaranteed thread stack size for all RT/DSP threads (`1 MiB`).
pub const MIN_RT_STACK_BYTES: usize = 1024 * 1024;

/// ARMv7 VFPv3 `FPSCR.FZ | FPSCR.DN` control bitmask (`bit 24 | bit 25`).
pub const FPSCR_FZ_DN_MASK: u32 = 0x0300_0000;

/// Canonical 4-core i.MX6Quad thread roles (`ADR-V3 §3.1`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum RtThreadRole {
    /// Core 3 (`nohz_full=3`), `SCHED_FIFO 95`: exclusive audio callback.
    AudioRt,
    /// Core 1, `SCHED_FIFO 80`: lazy-wake DSP ForkJoin helper.
    ForkJoinWorker,
    /// Core 1, `SCHED_FIFO 45`: consumer-acked StreamRing disk I/O.
    DiskStreamer,
    /// Core 2, `SCHED_FIFO 90` (w/ bounded 3 ms sleep): Front Panel SPI.
    PanelSpi,
    /// Core 2, `SCHED_FIFO 75`: DIN & USB-B RawMIDI.
    MidiIo,
    /// Core 2, `SCHED_FIFO 70`: AD7147 Touch Strip SPI.
    StripSpi,
    /// Core 2, `SCHED_FIFO 50`: DAC7811 50 ms slew thread.
    DacSlew,
}

impl RtThreadRole {
    #[inline]
    pub const fn default_name(self) -> &'static str {
        match self {
            Self::AudioRt => "audio-rt",
            Self::ForkJoinWorker => "fork-join-w0",
            Self::DiskStreamer => "disk-streamer",
            Self::PanelSpi => "panel-spi",
            Self::MidiIo => "midi-io",
            Self::StripSpi => "strip-spi",
            Self::DacSlew => "dac7811-slew",
        }
    }

    #[inline]
    pub const fn default_core(self) -> u32 {
        match self {
            Self::AudioRt => 3,
            Self::ForkJoinWorker | Self::DiskStreamer => 1,
            Self::PanelSpi | Self::MidiIo | Self::StripSpi | Self::DacSlew => 2,
        }
    }

    #[inline]
    pub const fn default_fifo_priority(self) -> u8 {
        match self {
            Self::AudioRt => 95,
            Self::ForkJoinWorker => 80,
            Self::DiskStreamer => 45,
            Self::PanelSpi => 90,
            Self::MidiIo => 75,
            Self::StripSpi => 70,
            Self::DacSlew => 50,
        }
    }
}

/// Configuration for [`spawn_rt_thread`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct RtThreadConfig {
    pub name: &'static str,
    pub core_index: Option<u32>,
    pub fifo_priority: Option<u8>,
    pub stack_size_bytes: usize,
    pub lock_memory: bool,
}

impl RtThreadConfig {
    /// Construct canonical SP-16 configuration for `role`.
    pub const fn for_role(role: RtThreadRole) -> Self {
        Self {
            name: role.default_name(),
            core_index: Some(role.default_core()),
            fifo_priority: Some(role.default_fifo_priority()),
            stack_size_bytes: MIN_RT_STACK_BYTES,
            lock_memory: true,
        }
    }

    /// Effective stack size clamped to at least [`MIN_RT_STACK_BYTES`] (`1 MiB`).
    #[inline]
    pub const fn effective_stack_size(&self) -> usize {
        if self.stack_size_bytes < MIN_RT_STACK_BYTES {
            MIN_RT_STACK_BYTES
        } else {
            self.stack_size_bytes
        }
    }
}

impl Default for RtThreadConfig {
    fn default() -> Self {
        Self::for_role(RtThreadRole::AudioRt)
    }
}

/// Startup telemetry delivered to the RT thread closure after trampoline initialization.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct RtThreadStartReport {
    pub fpscr: u32,
    pub fpscr_fz_dn_verified: bool,
    pub stack_size_bytes: usize,
    pub mlock_result: Option<Result<(), HalStatus>>,
    pub affinity_result: Option<Result<(), HalStatus>>,
    pub requested_fifo_priority: Option<u8>,
    /// Outcome of `sp16_hal_sys::sys_sched_set_fifo(prio)` when `fifo_priority > 0`
    /// (gracefully records `Err(HalStatus::SysError)` on unprivileged hosts without failing).
    pub fifo_result: Option<Result<(), HalStatus>>,
}

/// Failure modes when spawning an RT thread.
#[derive(Debug)]
pub enum RtThreadError {
    SpawnFailed(io::Error),
}

/// Enable ARMv7 VFPv3 `FPSCR.FZ | FPSCR.DN` (`0x0300_0000` RMW) on the calling thread.
///
/// On non-ARM host builds this cleanly delegates to the portable C11 stub returning `0`.
#[inline]
pub fn enter_audio_rt_fp_mode() -> u32 {
    set_fpscr_fz_dn()
}

/// Verify whether `fpscr` satisfies `FPSCR.FZ | FPSCR.DN` (`0x0300_0000`) on ARMv7
/// (returns `true` on non-ARM host targets where VFPv3 FPSCR does not exist).
#[inline]
pub const fn verify_fpscr_fz_dn(fpscr: u32) -> bool {
    #[cfg(target_arch = "arm")]
    {
        (fpscr & FPSCR_FZ_DN_MASK) == FPSCR_FZ_DN_MASK
    }
    #[cfg(not(target_arch = "arm"))]
    {
        let _ = fpscr;
        true
    }
}

/// Sole authorized constructor for all RT/DSP threads (`P0-3`, `ERR-12`).
///
/// Enforces `>= 1 MiB` stack, sets `FPSCR.FZ | FPSCR.DN`, invokes
/// `sp16_hal_sys::mlock_current_only()` (`ERR-12` current-only lock), applies
/// CPU core affinity, and requests `SCHED_FIFO` priority via `sys_sched_set_fifo`
/// with graceful non-root fallback on host/CI.
pub fn spawn_rt_thread<F, T>(config: RtThreadConfig, f: F) -> Result<JoinHandle<T>, RtThreadError>
where
    F: FnOnce(RtThreadStartReport) -> T + Send + 'static,
    T: Send + 'static,
{
    #[cfg(debug_assertions)]
    let stack_size = config.effective_stack_size().max(4 * 1024 * 1024);
    #[cfg(not(debug_assertions))]
    let stack_size = config.effective_stack_size();
    let thread_name = if config.name.is_empty() {
        "sp16-rt".to_owned()
    } else {
        config.name.to_owned()
    };

    Builder::new()
        .name(thread_name)
        .stack_size(stack_size)
        .spawn(move || {
            // Pre-fault an initial stack page off the RT audio callback hot path.
            let mut stack_probe = [0u8; 4096];
            stack_probe[0] = 1;
            stack_probe[4095] = 1;
            black_box(&stack_probe);

            // 1. Enable ARMv7 FPSCR.FZ | FPSCR.DN (0x0300_0000 RMW).
            let fpscr = enter_audio_rt_fp_mode();
            let fpscr_fz_dn_verified = verify_fpscr_fz_dn(fpscr);

            // 2. Lock current mappings ONLY (ERR-12 current-only contract).
            let mlock_result = if config.lock_memory {
                Some(mlock_current_only())
            } else {
                None
            };

            // 3. Pin CPU core affinity gracefully (host/CI non-root safe).
            let affinity_result = config.core_index.map(rt_set_cpu_affinity);

            // 4. Request real-time SCHED_FIFO priority (non-fatal if EPERM on unprivileged host).
            let fifo_result = match config.fifo_priority {
                Some(prio) if prio > 0 => Some(sys_sched_set_fifo(i32::from(prio))),
                _ => None,
            };

            let report = RtThreadStartReport {
                fpscr,
                fpscr_fz_dn_verified,
                stack_size_bytes: stack_size,
                mlock_result,
                affinity_result,
                requested_fifo_priority: config.fifo_priority,
                fifo_result,
            };

            f(report)
        })
        .map_err(RtThreadError::SpawnFailed)
}
