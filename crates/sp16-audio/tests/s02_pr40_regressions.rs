//! PR #40 (Cartographer Audit Batch S-02 Part 2: `S02-08..S02-13`) regression tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sp16_audio::{
    build_test_clap_elf, probe_clap_with_binary, validate_armhf_clap_elf, ActiveTrackFxPool,
    AudioEngine, BusFxSlot, ClapPreflightError, ClapProbeOutcome, FxPoolError, FxSlotProcessor,
    RackCell, EF_ARM_ABI_FLOAT_HARD, EF_ARM_EABI_VER5, ELF_CLASS_32, EM_ARM, ET_DYN,
};
use sp16_core::{RackId, TrackId};
use sp16_dsp::{FxParams, FxProcessor, StockFxKind, StudioFxKind};

#[test]
fn s02_08_rack_cell_bounded_spin_bails_out_instead_of_wedging() {
    let cell = RackCell::new(7u32);
    let guard = cell.try_borrow_mut();
    assert!(guard.is_some(), "uncontended try_borrow_mut succeeds");
    assert!(cell.try_borrow_mut().is_none());
    assert!(cell.try_borrow_mut_spin(8).is_none());
    let t0 = Instant::now();
    assert!(cell.borrow_mut_lockfree().is_none());
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "bounded spin must bail out promptly"
    );
    drop(guard);
    if let Some(mut held) = cell.borrow_mut_lockfree() {
        *held = 41;
    }
    assert_eq!(cell.try_borrow_mut().as_deref(), Some(&41));
}

#[test]
fn s02_09_clap_preflight_enforces_eabi5_and_program_header_bounds() {
    let valid = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry"],
    );
    assert_eq!(
        sp16_audio::validate_armhf_clap_elf(&valid),
        Err(ClapPreflightError::UnsupportedEabiVersion(0))
    );

    let mut bad_phdr = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_ABI_FLOAT_HARD | sp16_audio::EF_ARM_EABI_VER5,
        &["clap_entry"],
    );
    let phoff =
        u32::from_le_bytes([bad_phdr[28], bad_phdr[29], bad_phdr[30], bad_phdr[31]]) as usize;
    assert!(phoff + 32 <= bad_phdr.len());
    bad_phdr[phoff + 16..phoff + 20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        sp16_audio::validate_armhf_clap_elf(&bad_phdr),
        Err(ClapPreflightError::MalformedProgramHeaders)
    );

    let mut bad_phoff = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_ABI_FLOAT_HARD | sp16_audio::EF_ARM_EABI_VER5,
        &["clap_entry"],
    );
    bad_phoff[28..32].copy_from_slice(&0xFFFF_0000u32.to_le_bytes());
    assert_eq!(
        sp16_audio::validate_armhf_clap_elf(&bad_phoff),
        Err(ClapPreflightError::MalformedProgramHeaders)
    );
}

fn build_elf_with_dt_syment(syment: u32) -> Vec<u8> {
    const DT_NULL: u32 = 0;
    const DT_HASH: u32 = 4;
    const DT_STRTAB: u32 = 5;
    const DT_SYMTAB: u32 = 6;
    const DT_SYMENT: u32 = 11;
    const PT_LOAD: u32 = 1;
    const PT_DYNAMIC: u32 = 2;
    const ELF32_SYM_SIZE: usize = 16;
    const ELF32_PHDR_SIZE: usize = 32;

    let mut elf = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_ABI_FLOAT_HARD | EF_ARM_EABI_VER5,
        &["clap_entry"],
    );

    let mut dynstr = vec![0u8];
    let clap_name_off = dynstr.len() as u32;
    dynstr.extend_from_slice(b"clap_entry");
    dynstr.push(0);
    while dynstr.len() % 4 != 0 {
        dynstr.push(0);
    }

    let mut dynsym = vec![0u8; ELF32_SYM_SIZE];
    let mut entry = [0u8; ELF32_SYM_SIZE];
    entry[0..4].copy_from_slice(&clap_name_off.to_le_bytes());
    entry[4..8].copy_from_slice(&0x2000u32.to_le_bytes());
    entry[8..12].copy_from_slice(&64u32.to_le_bytes());
    entry[12] = (1u8 << 4) | 1;
    entry[14..16].copy_from_slice(&1u16.to_le_bytes());
    dynsym.extend_from_slice(&entry);

    let mut hash = Vec::new();
    hash.extend_from_slice(&1u32.to_le_bytes());
    hash.extend_from_slice(&2u32.to_le_bytes());
    hash.extend_from_slice(&0u32.to_le_bytes());
    hash.extend_from_slice(&0u32.to_le_bytes());
    hash.extend_from_slice(&0u32.to_le_bytes());

    let dynstr_off = elf.len();
    elf.extend_from_slice(&dynstr);
    let dynsym_off = elf.len();
    elf.extend_from_slice(&dynsym);
    let hash_off = elf.len();
    elf.extend_from_slice(&hash);
    let dynamic_off = elf.len();
    let entries = [
        (DT_HASH, hash_off as u32),
        (DT_STRTAB, dynstr_off as u32),
        (DT_SYMTAB, dynsym_off as u32),
        (DT_SYMENT, syment),
        (DT_NULL, 0u32),
    ];
    for (tag, val) in entries {
        elf.extend_from_slice(&tag.to_le_bytes());
        elf.extend_from_slice(&val.to_le_bytes());
    }
    let dynamic_size = entries.len() * 8;
    let phdr_off = elf.len();
    let final_len = phdr_off + 2 * ELF32_PHDR_SIZE;

    let mut load = [0u8; ELF32_PHDR_SIZE];
    load[0..4].copy_from_slice(&PT_LOAD.to_le_bytes());
    load[16..20].copy_from_slice(&(final_len as u32).to_le_bytes());
    load[20..24].copy_from_slice(&(final_len as u32).to_le_bytes());
    load[24..28].copy_from_slice(&5u32.to_le_bytes());
    load[28..32].copy_from_slice(&0x1000u32.to_le_bytes());
    elf.extend_from_slice(&load);

    let mut dynp = [0u8; ELF32_PHDR_SIZE];
    dynp[0..4].copy_from_slice(&PT_DYNAMIC.to_le_bytes());
    dynp[4..8].copy_from_slice(&(dynamic_off as u32).to_le_bytes());
    dynp[8..12].copy_from_slice(&(dynamic_off as u32).to_le_bytes());
    dynp[12..16].copy_from_slice(&(dynamic_off as u32).to_le_bytes());
    dynp[16..20].copy_from_slice(&(dynamic_size as u32).to_le_bytes());
    dynp[20..24].copy_from_slice(&(dynamic_size as u32).to_le_bytes());
    dynp[24..28].copy_from_slice(&6u32.to_le_bytes());
    dynp[28..32].copy_from_slice(&4u32.to_le_bytes());
    elf.extend_from_slice(&dynp);

    elf[28..32].copy_from_slice(&(phdr_off as u32).to_le_bytes());
    elf[44..46].copy_from_slice(&2u16.to_le_bytes());
    elf
}

#[test]
fn c43_clap_preflight_rejects_nonstandard_dt_syment_stride() {
    let valid = build_elf_with_dt_syment(16);
    assert!(
        validate_armhf_clap_elf(&valid).is_ok(),
        "control ELF with DT_SYMENT=16 must pass"
    );
    let crafted = build_elf_with_dt_syment(32);
    assert_eq!(
        validate_armhf_clap_elf(&crafted),
        Err(ClapPreflightError::MalformedSymbolTable)
    );
}

#[cfg(unix)]
#[test]
fn s02_10_clap_probe_timeout_is_bounded_with_grandchild_holding_pipes() {
    use std::os::unix::fs::PermissionsExt;

    fn script(tag: &str, body: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "sp16_pr40_probe_{tag}_{}_{}.sh",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = fs::write(&path, body);
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o755));
        path
    }

    let timed_script = script("timeout", "#!/bin/sh\nsleep 30 &\nsleep 30\n");
    let t0 = Instant::now();
    let outcome = probe_clap_with_binary(&timed_script, Path::new("missing.clap"), 120);
    assert!(
        matches!(outcome, ClapProbeOutcome::TimedOut { timeout_ms: 120 }),
        "expected TimedOut, got {outcome:?}"
    );
    assert!(
        t0.elapsed() < Duration::from_secs(3),
        "probe timeout hung on grandchild pipe: {:?}",
        t0.elapsed()
    );
    let _ = fs::remove_file(&timed_script);

    let orphan_script = script("orphan", "#!/bin/sh\nsleep 30 &\nexit 0\n");
    let t1 = Instant::now();
    let orphan = probe_clap_with_binary(&orphan_script, Path::new("missing.clap"), 2_000);
    assert!(
        matches!(orphan, ClapProbeOutcome::Ok(ref v) if v.is_empty()),
        "expected Ok(empty), got {orphan:?}"
    );
    assert!(
        t1.elapsed() < Duration::from_secs(3),
        "normal exit hung on orphan grandchild pipes: {:?}",
        t1.elapsed()
    );
    let _ = fs::remove_file(&orphan_script);
}

#[test]
fn s02_11_ping_cal_completes_when_process_block_has_no_hw_io() {
    let mut engine = AudioEngine::new();
    engine.start_prophet6_ping_cal();
    assert!(engine.prophet6.is_ping_cal_active());
    for _ in 0..8 {
        let _ = engine.process_block();
    }
    assert!(
        !engine.prophet6.is_ping_cal_active(),
        "ping calibration stayed stuck active without hw_io"
    );
    assert!(engine.prophet6.last_ping().is_some());
}

#[test]
fn s02_12_swap_rejects_active_crossfade_lane_without_clobbering_old_chain() {
    let mut pool = ActiveTrackFxPool::new();
    let r = RackId::from_const(1);
    let t = TrackId::from_const(1);
    assert!(pool.assign_slot(r, t, 0, StockFxKind::Filter).is_ok());
    assert!(pool.assign_slot(r, t, 1, StockFxKind::Drive).is_ok());
    assert!(pool.swap_track_fx_slots(r, t, 0, 1).is_ok());
    assert!(pool.is_track_reordering(r, t));
    assert_eq!(
        pool.swap_track_fx_slots(r, t, 0, 1),
        Err(FxPoolError::ReorderBusy)
    );
    assert!(pool.is_track_reordering(r, t));
    assert_eq!(pool.slot_kind(r, t, 0), Some(StockFxKind::Drive));
    assert_eq!(pool.slot_kind(r, t, 1), Some(StockFxKind::Filter));
    // The active lane's old_chain must still be intact and processable without UB.
    let mut l = [0.0f32; 64];
    let mut rr = [0.0f32; 64];
    l[0] = 0.25;
    rr[0] = 0.25;
    pool.process_track_block(r, t, &mut l, &mut rr);
}

#[test]
fn s02_13_studio_assign_applies_default_params_to_dsp_state_immediately() {
    let default_studio = FxParams([0.5, 0.5, 0.5, 0.5, 0.5, 1.0]);

    let mut slot = BusFxSlot::new_preallocated();
    slot.assign_studio(StudioFxKind::Saturator);
    let got = slot.visual_snapshot();

    let mut expected_slot = BusFxSlot::new_preallocated();
    expected_slot.assign_studio(StudioFxKind::Saturator);
    assert!(expected_slot.set_params(default_studio));
    let want = expected_slot.visual_snapshot();
    assert_eq!(got, want, "BusFxSlot::assign_studio must apply params");

    let mut pool = ActiveTrackFxPool::new();
    let r = RackId::from_const(0);
    let t = TrackId::from_const(0);
    assert!(pool
        .assign_studio_slot(r, t, 0, StudioFxKind::Saturator)
        .is_ok());
    let pool_snap = pool.slot_visual_snapshot(r, t, 0);
    assert_eq!(
        pool_snap, want,
        "ActiveTrackFxPool::assign_studio_slot must apply params"
    );

    let mut processor = FxSlotProcessor::new_studio(StudioFxKind::Saturator);
    processor.set_params(default_studio);
    assert_eq!(Some(processor.visual_snapshot()), want);
}
