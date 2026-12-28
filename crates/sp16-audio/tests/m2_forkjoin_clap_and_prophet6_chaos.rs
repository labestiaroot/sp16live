//! Milestone M2 Forensic QA & Chaos Suite for `sp16-audio`:
//! - Chaos Domain 5 (`ForkJoinPool`): `< 4` active racks -> `worker_wakes == 0` (pure inline);
//!   `>= 4` active racks -> parallel execution matches inline reference bit-for-bit; `250 us`
//!   worker stall (`> 100 us` timeout) -> `fallback_count > 0` with `0` dropouts and `0`
//!   double-processing.
//! - Chaos Domain 10 + CLAP Sandbox (`TM-V3-07..09`, `WF-13`):
//!   - `validate_armhf_clap_elf` positive + exhaustive negative matrix (`EM_X86_64`, soft-float,
//!     missing `clap_entry`, forbidden `malloc`, truncated/corrupt, `> 32 MiB`).
//!   - `ClapQuarantineLedger`: permanently charges `MemoryBudget` `BudgetPool::Clap <= 128 MiB`,
//!     rejects over-cap cleanly without panic.
//!   - `ClapFaultyPlugin`: auto-bypass & quarantine on `3` consecutive overruns, single
//!     `>= 10_000 us` call, and `5` NaN/Inf events, passing dry cleanly with `FPSCR.FZ|DN` restored.
//! - Prophet-6 AFS Handoff (`WF-16`) & `GlobalPanic`: smooth `256`-sample transition
//!   `Master -> R1 T1` (`pin133_locked_zero == true`), signed ping calibration at 36-smp lag,
//!   and `GlobalPanic` zero-alloc silence.
//! - `rt-audit` Zero-Alloc Verification: `CountingRtAllocator` across 256 RT blocks exercising
//!   M2 Studio FX + 32-bin FFT + ModMatrix + Prophet-6 + CLAP (`ClapSynthOsc`/`ClapGainFx`) +
//!   `GlobalPanic` -> `rt_alloc_count() == 0`.

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sp16_audio::{
    build_test_clap_elf, enter_audio_rt_fp_mode, rt_audit, validate_armhf_clap_elf,
    verify_fpscr_fz_dn, AudioEngine, BlockOutput, ClapFaultMode, ClapFaultyPlugin, ClapGainFx,
    ClapPluginKind, ClapPreflightError, ClapQuarantineLedger, ClapQuarantineReason,
    ClapSlotRuntime, ClapSynthOsc, ForkJoinPool, ForkJoinTask, KeepDenormalMode, Prophet6Owner,
    RtCommand, CLAP_BLOCK_OVERRUN_US, CLAP_CONSECUTIVE_OVERRUN_LIMIT, CLAP_MAX_BINARY_BYTES,
    CLAP_NAN_INF_EVENT_LIMIT, CLAP_SINGLE_BLOCK_TIMEOUT_US, EF_ARM_ABI_FLOAT_HARD,
    EF_ARM_ABI_FLOAT_SOFT, EF_ARM_EABI_VER5, ELF_CLASS_32, EM_ARM, ET_DYN,
    FORK_FALLBACK_TIMEOUT_US, FORK_THRESHOLD, MIN_RT_STACK_BYTES, PIN133_LOCKED_ZERO,
    PROPHET6_MAX_ACTIVE,
};
use sp16_core::budget::CLAP_POOL_MAX_BYTES;
use sp16_core::{
    BudgetError, BudgetPool, FxSlotId, FxSlotTarget, MemoryBudget, RackId, SendBusId, TrackId, MIB,
    RACK_COUNT,
};
use sp16_dsp::{
    peak_abs, FxParams, ModDest, ModSource, ModSourcesInput, SidechainNode, StudioFxKind,
    BLOCK_FRAMES, F32_EXP_MASK, P6_HANDOFF_SAMPLES, P6_LAG_SAMPLES, P6_RETURN_GAIN, P6_SEND_GAIN,
    SAMPLE_RATE_F32,
};

#[cfg(feature = "rt-audit")]
#[global_allocator]
static M2_QA_RT_ALLOC: sp16_audio::CountingRtAllocator = sp16_audio::CountingRtAllocator::new();

/// Serializes process-global `rt_audit` counter checks against concurrent tests in this binary.
static RT_AUDIT_TEST_GATE: Mutex<()> = Mutex::new(());

fn is_strictly_clean(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & F32_EXP_MASK;
    if exp == F32_EXP_MASK {
        return false;
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false;
    }
    true
}

fn assert_slice_clean(buf: &[f32]) {
    for &s in buf {
        assert!(
            is_strictly_clean(s),
            "dirty float sample bits: {:#010x}",
            s.to_bits()
        );
    }
}

fn assert_block_output_clean(out: &BlockOutput) {
    for ch in &out.tdm {
        assert_slice_clean(ch);
    }
    assert_slice_clean(&out.main_l);
    assert_slice_clean(&out.main_r);
    assert_slice_clean(&out.cue_l);
    assert_slice_clean(&out.cue_r);
}

fn make_sine(freq_hz: f32, len: usize, amp: f32) -> Vec<f32> {
    (0..len)
        .map(|i| amp * (TAU * freq_hz * (i as f32) / SAMPLE_RATE_F32).sin())
        .collect()
}

// ---------------------------------------------------------------------------
// 1. Chaos Domain 5: ForkJoinPool (< 4 Inline, >= 4 Bit-Exact, 250 us Stall Fallback)
// ---------------------------------------------------------------------------

/// Deterministic zero-allocation DSP rack kernel used to verify bit-for-bit parallel parity,
/// zero dropouts, and zero double-processing across `ForkJoinPool` dispatches.
struct DeterministicRackKernel {
    round: AtomicU32,
    exec_counts: [AtomicU32; RACK_COUNT],
    result_bits: [AtomicU32; RACK_COUNT],
}

impl DeterministicRackKernel {
    fn new() -> Self {
        Self {
            round: AtomicU32::new(0),
            exec_counts: core::array::from_fn(|_| AtomicU32::new(0)),
            result_bits: core::array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    fn reset_round(&self, round: u32) {
        self.round.store(round, Ordering::Release);
        for i in 0..RACK_COUNT {
            self.exec_counts[i].store(0, Ordering::Release);
            self.result_bits[i].store(0, Ordering::Release);
        }
    }

    /// Pure deterministic per-rack DSP accumulation reference (identical arithmetic to `execute_rack`).
    fn compute_reference(rack_index: u8, round: u32) -> u32 {
        let mut acc = 0.0f32;
        let base = f32::from(rack_index + 1) * 0.03125 + (round as f32) * 0.0078125;
        for s in 0..BLOCK_FRAMES {
            let x = base + (s as f32) * 0.015625;
            // Deterministic bounded saturating accumulator
            acc = (acc * 0.5) + (x / (1.0 + x * x));
        }
        acc.to_bits()
    }
}

impl ForkJoinTask for DeterministicRackKernel {
    fn execute_rack(&self, rack_index: u8, _on_worker: bool) {
        let idx = usize::from(rack_index);
        if idx >= RACK_COUNT {
            return;
        }
        let round = self.round.load(Ordering::Acquire);
        let bits = Self::compute_reference(rack_index, round);
        self.result_bits[idx].store(bits, Ordering::Release);
        self.exec_counts[idx].fetch_add(1, Ordering::AcqRel);
    }
}

#[test]
fn chaos_domain_5_fork_join_inline_threshold_parallel_parity_and_250us_stall_fallback() {
    let _gate = match RT_AUDIT_TEST_GATE.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };

    assert_eq!(FORK_THRESHOLD, 4);
    assert_eq!(FORK_FALLBACK_TIMEOUT_US, 100);

    let task = Arc::new(DeterministicRackKernel::new());
    let pool = ForkJoinPool::new(Arc::clone(&task));
    assert!(pool.has_worker());
    assert!(pool.worker_fpscr_verified());
    assert!(pool.worker_stack_bytes() >= MIN_RT_STACK_BYTES);

    // 1. `< 4` active racks (0, 1, 2, 3) MUST run strictly inline with `worker_wakes() == 0`!
    for (round, mask) in [0x0000u16, 0x0001, 0x0005, 0x0007].into_iter().enumerate() {
        let r = round as u32;
        task.reset_round(r);
        let report = pool.dispatch_mask(mask);
        assert_eq!(report.active_racks, mask.count_ones());
        assert_eq!(report.inline_processed, mask.count_ones());
        assert_eq!(report.worker_processed, 0);
        assert!(!report.woke_worker);
        assert!(!report.fallback_triggered);
        assert_eq!(pool.worker_wakes(), 0);

        for rack in 0..RACK_COUNT {
            let active = (mask & (1u16 << rack)) != 0;
            assert_eq!(
                task.exec_counts[rack].load(Ordering::Acquire),
                u32::from(active)
            );
            if active {
                assert_eq!(
                    task.result_bits[rack].load(Ordering::Acquire),
                    DeterministicRackKernel::compute_reference(rack as u8, r)
                );
            }
        }
    }

    // 2. `>= 4` active racks (4, 8, 16) MUST wake worker and match inline reference bit-for-bit!
    for (round, mask) in [0x000Fu16, 0x00FF, 0xFFFF].into_iter().enumerate() {
        let ready_start = Instant::now();
        while pool.is_worker_busy() && ready_start.elapsed() < Duration::from_millis(50) {
            std::thread::yield_now();
        }
        let r = 10 + round as u32;
        task.reset_round(r);
        let report = pool.dispatch_mask(mask);
        assert_eq!(report.active_racks, mask.count_ones());
        assert_eq!(
            report.inline_processed + report.worker_processed,
            mask.count_ones()
        );
        assert!(report.woke_worker);

        for rack in 0..RACK_COUNT {
            let active = (mask & (1u16 << rack)) != 0;
            assert_eq!(
                task.exec_counts[rack].load(Ordering::Acquire),
                u32::from(active),
                "rack {rack} dropped or double-processed on mask {mask:#06x}"
            );
            if active {
                assert_eq!(
                    task.result_bits[rack].load(Ordering::Acquire),
                    DeterministicRackKernel::compute_reference(rack as u8, r),
                    "rack {rack} parallel output differed from inline reference"
                );
            }
        }
    }
    assert!(pool.worker_wakes() >= 3);

    // Wait briefly until worker clears busy before injecting stall so the stall dispatch wakes it.
    let wait_start = Instant::now();
    while pool.is_worker_busy() && wait_start.elapsed() < Duration::from_millis(50) {
        std::thread::yield_now();
    }

    // 3. Inject `250 us` worker stall (`> 100 us` timeout) -> `fallback_count > 0`,
    //    `0` dropouts and `0` double-processing across 12 consecutive 16-rack dispatches!
    pool.inject_worker_stall_us(250);
    assert_eq!(pool.worker_stall_us(), 250);

    let fallback_before = pool.fallback_count();
    for iter in 0..12u32 {
        let round = 100 + iter;
        task.reset_round(round);
        let report = pool.dispatch_mask(0xFFFF);
        assert_eq!(report.active_racks, 16);
        assert_eq!(report.inline_processed + report.worker_processed, 16);

        for rack in 0..RACK_COUNT {
            let count = task.exec_counts[rack].load(Ordering::Acquire);
            assert_eq!(
                count, 1,
                "stall fallback iter {iter} rack {rack} count={count} (dropout or double-process!)"
            );
            assert_eq!(
                task.result_bits[rack].load(Ordering::Acquire),
                DeterministicRackKernel::compute_reference(rack as u8, round)
            );
        }
    }
    assert!(
        pool.fallback_count() > fallback_before,
        "expected fallback_count > {fallback_before} under 250 us worker stall"
    );

    // Clear stall and confirm worker returns to healthy state without panics or leaks.
    pool.inject_worker_stall_us(0);
    let settle_start = Instant::now();
    while pool.is_worker_busy() && settle_start.elapsed() < Duration::from_millis(50) {
        std::thread::yield_now();
    }
    task.reset_round(200);
    let recovered = pool.dispatch_mask(0xFFFF);
    assert_eq!(recovered.active_racks, 16);
    assert_eq!(recovered.inline_processed + recovered.worker_processed, 16);
    for count in &task.exec_counts {
        assert_eq!(count.load(Ordering::Acquire), 1);
    }
}

// ---------------------------------------------------------------------------
// 2. Chaos Domain 10 + CLAP Sandbox (`TM-V3-07..09`, `WF-13`)
// ---------------------------------------------------------------------------

#[test]
fn clap_elf32_armhf_preflight_accepts_valid_and_rejects_every_adversarial_binary() {
    // 1. Valid synthetic armhf ET_DYN + EF_ARM_ABI_FLOAT_HARD + clap_entry PASSES.
    let valid_armhf = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry", "sp16_plugin_info"],
    );
    let parsed = validate_armhf_clap_elf(&valid_armhf);
    assert!(parsed.is_ok(), "valid armhf CLAP ELF rejected: {parsed:?}");
    if let Ok(info) = parsed {
        assert_eq!(info.e_type, ET_DYN);
        assert_eq!(info.e_machine, EM_ARM);
        assert!(info.has_hard_float_abi);
        assert!(info.has_clap_entry);
        assert_eq!(info.file_size, valid_armhf.len());
    }

    // 2. x86_64 (EM_X86_64 = 62) rejected both as ELF64 (EI_CLASS=2) and as ELF32 machine mismatch!
    const ELF_CLASS_64: u8 = 2;
    const EM_X86_64: u16 = 62;
    let x86_elf64 = build_test_clap_elf(
        ELF_CLASS_64,
        ET_DYN,
        EM_X86_64,
        EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&x86_elf64),
        Err(ClapPreflightError::UnsupportedClass(ELF_CLASS_64))
    );
    let x86_elf32 = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_X86_64,
        EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&x86_elf32),
        Err(ClapPreflightError::UnsupportedMachine(EM_X86_64))
    );

    // 3. Soft-float ARM (missing 0x0400 EF_ARM_ABI_FLOAT_HARD) rejected!
    let soft_float = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_SOFT,
        &["clap_entry"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&soft_float),
        Err(ClapPreflightError::MissingHardFloatAbi(
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_SOFT
        ))
    );

    // 4. Missing `clap_entry` symbol rejected!
    let no_entry = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
        &["other_symbol"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&no_entry),
        Err(ClapPreflightError::MissingClapEntry)
    );

    // 5. Forbidden `malloc` (and `free`/`dlopen`/`main`) symbols rejected!
    for forbidden in ["malloc", "free", "calloc", "realloc", "dlopen", "main"] {
        let evil_elf = build_test_clap_elf(
            ELF_CLASS_32,
            ET_DYN,
            EM_ARM,
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
            &["clap_entry", forbidden],
        );
        assert_eq!(
            validate_armhf_clap_elf(&evil_elf),
            Err(ClapPreflightError::ForbiddenExportSymbol),
            "forbidden symbol {forbidden} was not rejected"
        );
    }

    // 6. Truncated, bad magic, wrong endianness, ET_EXEC, and corrupt section/symbol tables rejected!
    assert_eq!(
        validate_armhf_clap_elf(&[]),
        Err(ClapPreflightError::TruncatedHeader)
    );
    assert_eq!(
        validate_armhf_clap_elf(&valid_armhf[..20]),
        Err(ClapPreflightError::TruncatedHeader)
    );

    let mut bad_magic = valid_armhf.clone();
    bad_magic[0] = 0x00;
    assert_eq!(
        validate_armhf_clap_elf(&bad_magic),
        Err(ClapPreflightError::InvalidMagic)
    );

    let mut big_endian = valid_armhf.clone();
    big_endian[5] = 2; // ELFDATA2MSB
    assert_eq!(
        validate_armhf_clap_elf(&big_endian),
        Err(ClapPreflightError::UnsupportedEndianness(2))
    );

    let et_exec = build_test_clap_elf(
        ELF_CLASS_32,
        2, // ET_EXEC
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&et_exec),
        Err(ClapPreflightError::UnsupportedType(2))
    );

    // Truncate inside section headers -> MalformedSectionTable without panicking.
    assert_eq!(
        validate_armhf_clap_elf(&valid_armhf[..valid_armhf.len() - 10]),
        Err(ClapPreflightError::MalformedSectionTable)
    );

    // 7. Oversized binary (`> 32 MiB`) cleanly rejected!
    let oversized = vec![0u8; CLAP_MAX_BINARY_BYTES + 1];
    assert_eq!(
        validate_armhf_clap_elf(&oversized),
        Err(ClapPreflightError::FileTooLarge {
            size: CLAP_MAX_BINARY_BYTES + 1,
            max: CLAP_MAX_BINARY_BYTES,
        })
    );
}

#[test]
fn clap_quarantine_ledger_permanently_charges_memory_budget_up_to_128_mib_cap() {
    assert_eq!(CLAP_POOL_MAX_BYTES, 128 * MIB);

    let budget = MemoryBudget::new();
    {
        let mut ledger = ClapQuarantineLedger::new();
        assert_eq!(ledger.total_charged_bytes(), 0);

        // Permanently charge 64 MiB + 64 MiB = 128 MiB cap.
        assert_eq!(
            ledger.quarantine_plugin(
                &budget,
                "com.evil.plugin_a",
                ClapQuarantineReason::SingleBlockTimeout { elapsed_us: 15_000 },
                64 * MIB,
            ),
            Ok(())
        );
        assert_eq!(
            ledger.quarantine_processor(
                &budget,
                "com.evil.plugin_b",
                ClapQuarantineReason::NanInfLimit { events: 5 },
                64 * MIB,
                Box::new(ClapFaultyPlugin::new(
                    "com.evil.plugin_b",
                    ClapFaultMode::EmitNanEveryBlock,
                )),
            ),
            Ok(())
        );
        assert_eq!(ledger.quarantined_count(), 2);
        assert_eq!(ledger.immortal_handle_count(), 1);
        assert_eq!(ledger.total_charged_bytes(), 128 * MIB);
        assert_eq!(budget.used(BudgetPool::Clap), 128 * MIB);

        // Over-cap allocation (+1 byte past 128 MiB) MUST fail cleanly with PoolCeilingExceeded!
        assert_eq!(
            ledger.quarantine_plugin(
                &budget,
                "com.evil.plugin_c",
                ClapQuarantineReason::ProbeCrash,
                1,
            ),
            Err(BudgetError::PoolCeilingExceeded {
                pool: BudgetPool::Clap,
                requested: 1,
                available: 0,
            })
        );
        assert!(!ledger.is_quarantined("com.evil.plugin_c"));
    }

    // Even after `ledger` is dropped, `ManuallyDrop` keeps the 128 MiB charge PERMANENT!
    assert_eq!(budget.used(BudgetPool::Clap), 128 * MIB);
    assert_eq!(budget.remaining(BudgetPool::Clap), 0);
}

#[test]
fn clap_faulty_plugin_auto_bypasses_and_quarantines_on_overruns_timeout_and_nan_inf() {
    assert_eq!(CLAP_CONSECUTIVE_OVERRUN_LIMIT, 3);
    assert_eq!(CLAP_SINGLE_BLOCK_TIMEOUT_US, 10_000);
    assert_eq!(CLAP_NAN_INF_EVENT_LIMIT, 5);
    assert_eq!(CLAP_BLOCK_OVERRUN_US, 1_451);

    let dry_l_ref = [0.42f32; BLOCK_FRAMES];
    let dry_r_ref = [-0.37f32; BLOCK_FRAMES];

    // (a) 3 consecutive overruns -> auto-bypass & quarantine + clean dry signal.
    let mut slot_overrun = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
        "org.qa.overrun",
        ClapFaultMode::BlockOverrunUs(2_000),
    )));
    // First 2 overruns do NOT quarantine yet; a clean block resets consecutive streak.
    for _ in 0..2 {
        let mut l = dry_l_ref;
        let mut r = dry_r_ref;
        let out = slot_overrun.process_block(&mut l, &mut r);
        assert!(!out.newly_quarantined);
        assert!(!slot_overrun.is_quarantined());
    }
    assert_eq!(slot_overrun.consecutive_overruns(), 2);
    {
        let mut l = dry_l_ref;
        let mut r = dry_r_ref;
        let clean = slot_overrun.process_block_with_elapsed_us(&mut l, &mut r, 200);
        assert!(!clean.newly_quarantined);
        assert_eq!(slot_overrun.consecutive_overruns(), 0);
    }
    // Now 3 consecutive overruns MUST trigger auto-bypass & quarantine on the 3rd block!
    for idx in 1..=3u32 {
        let mut l = dry_l_ref;
        let mut r = dry_r_ref;
        let out = slot_overrun.process_block(&mut l, &mut r);
        assert_slice_clean(&l);
        assert_slice_clean(&r);
        if idx < 3 {
            assert!(!out.newly_quarantined);
            assert!(!out.dry_passthrough);
        } else {
            assert!(out.newly_quarantined);
            assert!(out.dry_passthrough);
            assert_eq!(l, dry_l_ref);
            assert_eq!(r, dry_r_ref);
        }
    }
    assert!(slot_overrun.is_auto_bypassed());
    assert!(slot_overrun.is_quarantined());
    assert_eq!(
        slot_overrun.quarantine_reason(),
        Some(ClapQuarantineReason::ConsecutiveOverruns { count: 3 })
    );
    assert!(slot_overrun.fpscr_restores() >= 6);
    assert!(verify_fpscr_fz_dn(enter_audio_rt_fp_mode()));

    // Subsequent calls pass dry cleanly without invoking the faulted plugin.
    let mut l_post = dry_l_ref;
    let mut r_post = dry_r_ref;
    let post = slot_overrun.process_block(&mut l_post, &mut r_post);
    assert!(!post.processed);
    assert!(post.dry_passthrough);
    assert_eq!(l_post, dry_l_ref);
    assert_eq!(r_post, dry_r_ref);

    // (b) Single >= 10_000 us call -> immediate auto-bypass & quarantine on block 1!
    let mut slot_timeout = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
        "org.qa.timeout",
        ClapFaultMode::BlockOverrunUs(CLAP_SINGLE_BLOCK_TIMEOUT_US),
    )));
    let mut l_to = dry_l_ref;
    let mut r_to = dry_r_ref;
    let out_to = slot_timeout.process_block(&mut l_to, &mut r_to);
    assert!(out_to.newly_quarantined);
    assert!(out_to.dry_passthrough);
    assert_eq!(l_to, dry_l_ref);
    assert_eq!(r_to, dry_r_ref);
    assert!(slot_timeout.is_auto_bypassed());
    assert!(slot_timeout.is_quarantined());
    assert_eq!(
        slot_timeout.quarantine_reason(),
        Some(ClapQuarantineReason::SingleBlockTimeout {
            elapsed_us: CLAP_SINGLE_BLOCK_TIMEOUT_US
        })
    );
    assert!(verify_fpscr_fz_dn(enter_audio_rt_fp_mode()));

    // (c) 5 NaN/Inf events -> scrubs every block cleanly and quarantines on event 5!
    for fault_mode in [
        ClapFaultMode::EmitNanEveryBlock,
        ClapFaultMode::EmitInfEveryBlock,
    ] {
        let mut slot_nan = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
            "org.qa.nan_inf",
            fault_mode,
        )));
        for event in 1..=CLAP_NAN_INF_EVENT_LIMIT {
            let mut l = dry_l_ref;
            let mut r = dry_r_ref;
            let out = slot_nan.process_block(&mut l, &mut r);
            assert_slice_clean(&l);
            assert_slice_clean(&r);
            assert!(out.scrubbed_samples >= 2);
            if event < CLAP_NAN_INF_EVENT_LIMIT {
                assert!(!out.newly_quarantined);
                assert!(!slot_nan.is_quarantined());
            } else {
                assert!(out.newly_quarantined);
                assert!(out.dry_passthrough);
                assert_eq!(l, dry_l_ref);
                assert_eq!(r, dry_r_ref);
            }
        }
        assert!(slot_nan.is_auto_bypassed());
        assert!(slot_nan.is_quarantined());
        assert_eq!(
            slot_nan.quarantine_reason(),
            Some(ClapQuarantineReason::NanInfLimit {
                events: CLAP_NAN_INF_EVENT_LIMIT
            })
        );
        assert_eq!(
            slot_nan.fpscr_restores(),
            u64::from(CLAP_NAN_INF_EVENT_LIMIT)
        );
        {
            let _denorm = KeepDenormalMode::enter();
        }
        assert!(verify_fpscr_fz_dn(enter_audio_rt_fp_mode()));
    }

    // Transferring faulted slot to ClapQuarantineLedger stores handle in ManuallyDrop.
    let budget = MemoryBudget::new();
    let mut ledger = ClapQuarantineLedger::new();
    assert_eq!(
        slot_timeout.transfer_to_quarantine(&mut ledger, &budget, 4 * MIB),
        Ok(true)
    );
    assert!(ledger.is_quarantined("org.qa.timeout"));
    assert_eq!(ledger.immortal_handle_count(), 1);
    assert_eq!(budget.used(BudgetPool::Clap), 4 * MIB);
}

// ---------------------------------------------------------------------------
// 3. Prophet-6 AFS Handoff (`WF-16`, `Master -> R1 T1`) & GlobalPanic
// ---------------------------------------------------------------------------

#[test]
fn prophet6_afs_smooth_256_sample_handoff_signed_ping_and_global_panic_silence() {
    let _gate = match RT_AUDIT_TEST_GATE.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };

    const {
        assert!(PIN133_LOCKED_ZERO);
    }
    assert_eq!(PROPHET6_MAX_ACTIVE, 1);

    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0); // R1
    let t0 = TrackId::from_const(0); // T1
    let r1 = RackId::from_const(1);
    let tone = make_sine(220.0, 8_192, 0.55);
    assert!(engine.load_track_sample_mono(r0, t0, &tone).is_ok());
    assert!(engine.load_track_sample_mono(r1, t0, &tone).is_ok());

    // 1. Signed ping calibration at exact 36-sample lag (inverted passes, positive fake rejected).
    let mut ping_send = [0.0f32; 256];
    let mut lfsr: u32 = 0xBEEF_u32;
    for slot in &mut ping_send {
        let bit = ((lfsr) ^ (lfsr >> 2) ^ (lfsr >> 3) ^ (lfsr >> 5)) & 1;
        lfsr = (lfsr >> 1) | (bit << 15);
        *slot = if (lfsr & 1) == 0 { 0.6 } else { -0.6 };
    }
    let mut inverted_ret = [0.0f32; 320];
    let scale = -1.0 / (P6_SEND_GAIN * P6_RETURN_GAIN);
    for i in 0..ping_send.len() {
        inverted_ret[i + P6_LAG_SAMPLES] = ping_send[i] * P6_SEND_GAIN * scale;
    }
    let good_ping = engine.calibrate_prophet6_ping(&ping_send, &inverted_ret, 96);
    assert_eq!(good_ping.measured_lag_samples, P6_LAG_SAMPLES);
    assert!(good_ping.signed_correlation < -0.95);
    assert!(good_ping.inverted_return_valid);
    assert_eq!(engine.prophet6.lag_samples(), P6_LAG_SAMPLES);

    let mut fake_pos_ret = [0.0f32; 320];
    for i in 0..ping_send.len() {
        fake_pos_ret[i + P6_LAG_SAMPLES] = ping_send[i] * 0.45;
    }
    let bad_ping = engine.calibrate_prophet6_ping(&ping_send, &fake_pos_ret, 96);
    assert_eq!(bad_ping.measured_lag_samples, P6_LAG_SAMPLES);
    assert!(bad_ping.signed_correlation > 0.95);
    assert!(!bad_ping.inverted_return_valid);
    assert!(engine.prophet6.pin133_locked_zero());

    // 2. Claim Prophet-6 on Master, trigger continuous audio, let handoff settle.
    engine.apply_command(RtCommand::ClaimProphet6(Prophet6Owner::Master));
    assert_eq!(engine.prophet6.owner(), Prophet6Owner::Master);
    assert_eq!(engine.prophet6.active_count(), 1);
    assert!(engine.prophet6.pin133_locked_zero());

    engine.apply_command(RtCommand::TriggerTrack {
        rack: r0,
        track: t0,
        velocity: 120,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    for _ in 0..6 {
        let out = engine.process_block();
        assert_block_output_clean(out);
    }
    assert!(!engine.prophet6.is_handoff_active());
    let mut prev_sample = engine.last_output().main_l[BLOCK_FRAMES - 1];

    // 3. Switch ownership `Master -> R1 T1` (`Track(r0, t0)`): arms 256-sample smooth handoff!
    engine.apply_command(RtCommand::ClaimProphet6(Prophet6Owner::Track(r0, t0)));
    assert_eq!(engine.prophet6.previous_owner(), Prophet6Owner::Master);
    assert_eq!(engine.prophet6.owner(), Prophet6Owner::Track(r0, t0));
    assert_eq!(engine.prophet6.active_count(), 1);
    assert!(engine.prophet6.pin133_locked_zero());
    assert!(engine.prophet6.is_handoff_active());
    assert_eq!(
        engine.prophet6.handoff_remaining_samples(),
        P6_HANDOFF_SAMPLES
    );

    let mut max_step_delta = 0.0f32;
    for blk in 0..4usize {
        let out = engine.process_block();
        assert_block_output_clean(out);
        for &s in &out.main_l {
            let delta = (s - prev_sample).abs();
            if delta > max_step_delta {
                max_step_delta = delta;
            }
            prev_sample = s;
        }
        assert!(engine.prophet6.pin133_locked_zero());
        if blk < 3 {
            assert!(engine.prophet6.is_handoff_active());
        }
    }
    assert!(!engine.prophet6.is_handoff_active());
    assert_eq!(engine.prophet6.handoff_remaining_samples(), 0);
    assert!(
        max_step_delta < 0.25,
        "click detected across 256-sample Prophet-6 handoff: max_delta={max_step_delta}"
    );

    // 4. GlobalPanic silences all active voices smoothly and clears queued/armed state!
    engine.apply_command(RtCommand::TriggerTrack {
        rack: r1,
        track: t0,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    engine.apply_command(RtCommand::ArmMuteLatch { armed: true });
    engine.apply_command(RtCommand::StageRackMute { rack: r1 });
    let active_out = engine.process_block();
    assert_block_output_clean(active_out);
    assert!(peak_abs(&active_out.main_l) > 0.05);

    engine.apply_command(RtCommand::GlobalPanic);
    // Block 1 performs 16-sample anti-click fade to 0.0; block 2 MUST be strictly silent!
    let panic_fade = engine.process_block();
    assert_block_output_clean(panic_fade);
    assert_eq!(panic_fade.main_l[BLOCK_FRAMES - 1], 0.0);
    assert_eq!(panic_fade.main_r[BLOCK_FRAMES - 1], 0.0);

    let post_panic = engine.process_block();
    assert_block_output_clean(post_panic);
    assert_eq!(peak_abs(&post_panic.main_l), 0.0);
    assert_eq!(peak_abs(&post_panic.main_r), 0.0);
    assert_eq!(engine.last_telemetry().active_voices, 0);
}

// ---------------------------------------------------------------------------
// 4. `rt-audit` Zero-Alloc Verification Across 256 Full M2 RT Blocks
// ---------------------------------------------------------------------------

#[test]
fn m2_rt_audit_256_blocks_studio_fx_fft_mod_matrix_prophet6_clap_and_global_panic_zero_allocs() {
    let _gate = match RT_AUDIT_TEST_GATE.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };

    // --- Off-RT setup (all allocations happen strictly BEFORE entering RtScopeGuard) ---
    let mut engine = AudioEngine::new();
    let tone_a = make_sine(220.0, 4_096, 0.50);
    let tone_b = make_sine(440.0, 4_096, 0.45);

    for r in 0..6u8 {
        let rack = RackId::clamped(r);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);
        let buf = if r % 2 == 0 { &tone_a } else { &tone_b };
        assert!(engine.load_track_sample_mono(rack, t0, buf).is_ok());
        assert!(engine.load_track_sample_mono(rack, t1, &tone_b).is_ok());
        engine.track_config_mut(rack, t0).send_a = 0.25;
        engine.track_config_mut(rack, t0).send_b = 0.20;
    }

    // Assign all 6 M2 Studio FX across Track, Rack, Send A/B, and Master buses!
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Eq,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(1),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Compressor,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::RackBus {
                rack: RackId::from_const(1),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Ducker,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::SendBus {
                bus: SendBusId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::MultiDelay,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::SendBus {
                bus: SendBusId::from_const(1),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::MultiReverb,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::Master {
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Saturator,
        )
        .is_ok());

    // Sidechain edge R0 T0 -> R0 T1 (keying StudioCompFx).
    assert!(engine
        .connect_sidechain(
            SidechainNode::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(0),
            },
            SidechainNode::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(1),
            },
        )
        .is_ok());

    // Sparse 2D ModMatrix routes modulating Pitch, Cutoff, and FxParam.
    assert!(engine.set_mod_slot(
        RackId::from_const(0),
        TrackId::from_const(0),
        0,
        ModSource::Lfo1,
        ModDest::Pitch,
        0.25,
        true,
    ));
    assert!(engine.set_mod_slot(
        RackId::from_const(0),
        TrackId::from_const(0),
        1,
        ModSource::TouchStrip,
        ModDest::Cutoff,
        0.4,
        true,
    ));
    assert!(engine.set_mod_slot(
        RackId::from_const(0),
        TrackId::from_const(0),
        2,
        ModSource::Macro1,
        ModDest::FxParam(0),
        0.3,
        true,
    ));
    engine.set_track_mod_sources(
        RackId::from_const(0),
        TrackId::from_const(0),
        ModSourcesInput {
            lfo1: 0.5,
            lfo2: -0.2,
            ahdsr: 0.8,
            velocity: 0.9,
            touch_strip: 0.6,
            macro1: 0.4,
            macro2: 0.0,
            macro3: 0.0,
            pitch_bend: 0.0,
            motion: 0.0,
            ribbon: 0.0,
        },
    );

    // Pre-instantiate CLAP Instrument (`ClapSynthOsc`) and CLAP Effect (`ClapGainFx`) off-RT.
    let mut clap_synth = ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()));
    assert_eq!(clap_synth.kind(), ClapPluginKind::Instrument);
    clap_synth.set_remote_controls([0.5, 0.35, 0.2, 0.3, 0.5, 0.8]);

    let mut clap_gain = ClapSlotRuntime::new(Box::new(ClapGainFx::default()));
    assert_eq!(clap_gain.kind(), ClapPluginKind::Effect);
    clap_gain.set_remote_controls([0.6, 0.5, 0.5, 0.5, 0.5, 1.0]);

    // Initial Prophet-6 ownership on Master before entering RT scope.
    engine.claim_prophet6(Prophet6Owner::Master);
    engine.seq.set_bpm_x100(12_800);
    engine.seq.play();

    // --- Enter RT zero-allocation scope and run 256 full M2 RT blocks ---
    rt_audit::reset_rt_alloc_count();
    let mut saw_clap_audio = false;
    let mut saw_eq_fft_energy = false;
    {
        let _rt_guard = rt_audit::RtScopeGuard::enter();

        clap_synth.note_on(60, 0.85);
        for blk in 0..256u32 {
            if blk % 32 == 0 {
                for r in 0..6u8 {
                    let _ = engine.push_command(RtCommand::TriggerTrack {
                        rack: RackId::clamped(r),
                        track: TrackId::from_const(0),
                        velocity: 112,
                        pitch_semitones: 0,
                        sample_offset: 0,
                    });
                }
            }
            if blk == 48 {
                // Live Prophet-6 AFS handoff Master -> R1 T1 inside RT loop!
                let _ = engine.push_command(RtCommand::ClaimProphet6(Prophet6Owner::Track(
                    RackId::from_const(0),
                    TrackId::from_const(0),
                )));
            }
            if blk == 96 {
                // Live Studio FX parameter tweak inside RT loop!
                let _ = engine.push_command(RtCommand::SetFxParams {
                    target: FxSlotTarget::Master {
                        slot: FxSlotId::from_const(0),
                    },
                    params: FxParams([0.55, 0.2, 0.75, 0.15, 0.67, 0.9]),
                });
            }
            if blk == 160 {
                // Trigger GlobalPanic mid-stream inside RT loop!
                let _ = engine.push_command(RtCommand::GlobalPanic);
                clap_synth.note_off(60);
            }
            if blk == 192 {
                // Re-trigger after GlobalPanic!
                clap_synth.note_on(64, 0.80);
            }

            let out = engine.process_block();
            assert_block_output_clean(out);

            let spec = engine.last_telemetry().last_eq_spectrum;
            assert_slice_clean(&spec);
            if spec.iter().any(|&v| v > 0.05) {
                saw_eq_fft_energy = true;
            }

            // Run CLAP Instrument -> CLAP Gain Effect chain inside the same RT scope!
            let mut clap_l = [0.0f32; BLOCK_FRAMES];
            let mut clap_r = [0.0f32; BLOCK_FRAMES];
            let synth_out = clap_synth.process_block(&mut clap_l, &mut clap_r);
            assert!(synth_out.processed && !synth_out.dry_passthrough);
            let fx_out = clap_gain.process_block(&mut clap_l, &mut clap_r);
            assert!(fx_out.processed && !fx_out.dry_passthrough);
            assert_slice_clean(&clap_l);
            assert_slice_clean(&clap_r);
            if peak_abs(&clap_l) > 0.05 {
                saw_clap_audio = true;
            }
        }
    }

    // Strict zero-allocation verdict across all 256 M2 RT blocks!
    assert_eq!(
        rt_audit::rt_alloc_count(),
        0,
        "M2 RT path performed {} unexpected heap allocations!",
        rt_audit::rt_alloc_count()
    );
    assert!(saw_clap_audio, "CLAP synth+effect chain emitted no audio");
    assert!(saw_eq_fft_energy, "StudioEqFx 32-bin FFT emitted no energy");
    assert!(engine.prophet6.pin133_locked_zero());
}
