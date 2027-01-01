//! CLAP Plugin Host Sandbox, Zero-`unsafe` ELF32 `armhf` Preflight Parser,
//! `ManuallyDrop` Quarantine Ledger, and RT-Hardened `ClapSlotRuntime` (`WF-13`, `TM-V3-07..10`).
//!
//! Safety invariants enforced:
//! 1. **Pure-Rust Zero-`unsafe` ELF32 `armhf` Preflight** ([`validate_armhf_clap_elf`]):
//!    validates `\x7FELF`, `EI_CLASS == 1` (ELF32), `EI_DATA == 1` (LE), `e_type == 3` (`ET_DYN`),
//!    `e_machine == 40` (`EM_ARM`), `e_flags & 0x0000_0400 != 0` (`EF_ARM_ABI_FLOAT_HARD`),
//!    size `<= 32 MiB`, exported defined `clap_entry` symbol, and rejects forbidden host
//!    allocator interposition exports (`malloc`, `free`, `calloc`, `realloc`, `dlopen`, `main`).
//! 2. **Immortal `ManuallyDrop` Quarantine** ([`ClapQuarantineLedger`]):
//!    faulted plugin handles are NEVER unloaded (`ManuallyDrop`) and their footprint is
//!    permanently charged against `sp16_core::MemoryBudget` (`BudgetPool::Clap <= 128 MiB`).
//! 3. **`KeepDenormalMode` + Output Scrub + Auto-Bypass** ([`ClapSlotRuntime`]):
//!    calls `sp16_dsp::set_fpscr_fz_dn()` immediately after EVERY plugin block and scrubs
//!    outputs via `sp16_dsp::scrub_stereo_block`; triggers auto-bypass + quarantine on
//!    `3` consecutive overruns, OR `>= 10_000 us` (`10 ms`) single block call, OR `5` NaN/Inf
//!    events — emitting clean dry signal with zero RT heap allocations.

use core::f32::consts::TAU;
use core::mem::ManuallyDrop;
use std::time::Instant;

use sp16_core::{BudgetError, BudgetPool, MemoryBudget};
use sp16_dsp::{
    equal_power_gains, scrub_f32, scrub_stereo_block, set_fpscr_fz_dn, BLOCK_FRAMES,
    SAMPLE_RATE_F32,
};

/// Maximum permitted `.clap` binary size (`32 MiB`, `TM-V3-09`).
pub const CLAP_MAX_BINARY_BYTES: usize = 32 * 1024 * 1024;

/// ELF32 header size in bytes.
pub const ELF32_HEADER_SIZE: usize = 52;
/// ELF32 section header size in bytes.
pub const ELF32_SHDR_SIZE: usize = 40;
/// ELF32 symbol entry size in bytes.
pub const ELF32_SYM_SIZE: usize = 16;
/// ELF32 program header size in bytes.
pub const ELF32_PHDR_SIZE: usize = 32;

/// ELF constants for Linux `armhf` shared objects (`ET_DYN` + `EM_ARM` + hard-float).
pub const ELF_CLASS_32: u8 = 1;
pub const ELF_DATA_LSB: u8 = 1;
pub const ELF_VERSION_CURRENT: u8 = 1;
pub const ET_DYN: u16 = 3;
pub const EM_ARM: u16 = 40;
pub const EF_ARM_ABI_FLOAT_HARD: u32 = 0x0000_0400;
pub const EF_ARM_ABI_FLOAT_SOFT: u32 = 0x0000_0200;
pub const EF_ARM_EABI_VER5: u32 = 0x0500_0000;
pub const EF_ARM_EABIMASK: u32 = 0xFF00_0000;

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;

const DT_NULL: u32 = 0;
const DT_HASH: u32 = 4;
const DT_STRTAB: u32 = 5;
const DT_SYMTAB: u32 = 6;
const DT_SYMENT: u32 = 11;
const DT_GNU_HASH: u32 = 0x6FFF_FEF5;

const MAX_DYNAMIC_SCAN_SYMBOLS: usize = 65_536;

const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;
const SHT_DYNSYM: u32 = 11;

const STB_GLOBAL: u8 = 1;
const STB_WEAK: u8 = 2;
const SHN_UNDEF: u16 = 0;

/// Consecutive block overruns triggering automatic CLAP bypass + quarantine (`TM-V3-10`).
pub const CLAP_CONSECUTIVE_OVERRUN_LIMIT: u32 = 3;

/// Single block call duration (`10 ms` = `10_000 us`) triggering immediate auto-bypass + quarantine.
pub const CLAP_SINGLE_BLOCK_TIMEOUT_US: u64 = 10_000;

/// Non-finite (`NaN`/`Inf`) block events triggering automatic CLAP bypass + quarantine (`TM-V3-10`).
pub const CLAP_NAN_INF_EVENT_LIMIT: u32 = 5;

/// Default single-block RT overrun budget (`1,451 us` for 64 frames @ `44.1 kHz`).
pub const CLAP_BLOCK_OVERRUN_US: u64 = 1_451;

const FORBIDDEN_EXPORTS: [&[u8]; 6] = [
    b"malloc", b"free", b"calloc", b"realloc", b"dlopen", b"main",
];

/// Verified metadata extracted by [`validate_armhf_clap_elf`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ElfPreflightInfo {
    pub file_size: usize,
    pub e_type: u16,
    pub e_machine: u16,
    pub e_flags: u32,
    pub has_hard_float_abi: bool,
    pub has_clap_entry: bool,
    pub clap_entry_value: u32,
    pub section_count: u16,
    pub dynsym_count: u32,
}

/// Deterministic failure reasons returned by [`validate_armhf_clap_elf`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ClapPreflightError {
    FileTooLarge { size: usize, max: usize },
    TruncatedHeader,
    InvalidMagic,
    UnsupportedClass(u8),
    UnsupportedEndianness(u8),
    InvalidVersion(u8),
    UnsupportedType(u16),
    UnsupportedMachine(u16),
    MissingHardFloatAbi(u32),
    UnsupportedEabiVersion(u32),
    MalformedProgramHeaders,
    MalformedSectionTable,
    MalformedSymbolTable,
    MissingClapEntry,
    ForbiddenExportSymbol,
    CachedUnverifiedDso,
}

#[inline]
fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    let slice = bytes.get(off..end)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let slice = bytes.get(off..end)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_cstr(table: &[u8], offset: usize) -> Option<&[u8]> {
    if offset >= table.len() {
        return None;
    }
    let tail = &table[offset..];
    let nul_pos = tail.iter().position(|&b| b == 0)?;
    Some(&tail[..nul_pos])
}

fn vaddr_to_file_offset(segments: &[(u32, usize, usize)], vaddr: u32) -> Option<usize> {
    let v = u64::from(vaddr);
    for &(seg_vaddr, seg_offset, seg_filesz) in segments {
        let start = u64::from(seg_vaddr);
        let end = start.checked_add(seg_filesz as u64)?;
        if v >= start && v < end {
            let delta = usize::try_from(v - start).ok()?;
            return seg_offset.checked_add(delta);
        }
    }
    None
}

fn gnu_hash_symbol_count(
    bytes: &[u8],
    gnu_off: usize,
    max_symbols_fit: usize,
) -> Result<usize, ClapPreflightError> {
    let hdr_end = gnu_off
        .checked_add(16)
        .ok_or(ClapPreflightError::MalformedSymbolTable)?;
    if hdr_end > bytes.len() {
        return Err(ClapPreflightError::MalformedSymbolTable);
    }
    let nbuckets =
        read_u32_le(bytes, gnu_off).ok_or(ClapPreflightError::MalformedSymbolTable)? as usize;
    let symoffset =
        read_u32_le(bytes, gnu_off + 4).ok_or(ClapPreflightError::MalformedSymbolTable)? as usize;
    let bloom_size =
        read_u32_le(bytes, gnu_off + 8).ok_or(ClapPreflightError::MalformedSymbolTable)? as usize;
    let bloom_bytes = bloom_size
        .checked_mul(4)
        .ok_or(ClapPreflightError::MalformedSymbolTable)?;
    let buckets_off = hdr_end
        .checked_add(bloom_bytes)
        .ok_or(ClapPreflightError::MalformedSymbolTable)?;
    let buckets_bytes = nbuckets
        .checked_mul(4)
        .ok_or(ClapPreflightError::MalformedSymbolTable)?;
    let chains_off = buckets_off
        .checked_add(buckets_bytes)
        .ok_or(ClapPreflightError::MalformedSymbolTable)?;
    if chains_off > bytes.len() {
        return Err(ClapPreflightError::MalformedSymbolTable);
    }
    let mut max_bucket = 0usize;
    for idx in 0..nbuckets {
        let off = idx
            .checked_mul(4)
            .and_then(|delta| buckets_off.checked_add(delta))
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let bucket =
            read_u32_le(bytes, off).ok_or(ClapPreflightError::MalformedSymbolTable)? as usize;
        if bucket > max_bucket {
            max_bucket = bucket;
        }
    }
    if max_bucket == 0 || max_bucket < symoffset {
        if symoffset > max_symbols_fit || symoffset > MAX_DYNAMIC_SCAN_SYMBOLS {
            return Err(ClapPreflightError::MalformedSymbolTable);
        }
        return Ok(symoffset);
    }
    let mut chain_index = max_bucket;
    let mut guard = 0usize;
    loop {
        if chain_index >= max_symbols_fit || guard >= MAX_DYNAMIC_SCAN_SYMBOLS {
            return Err(ClapPreflightError::MalformedSymbolTable);
        }
        let rel = chain_index - symoffset;
        let chain_off = rel
            .checked_mul(4)
            .and_then(|delta| chains_off.checked_add(delta))
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let value =
            read_u32_le(bytes, chain_off).ok_or(ClapPreflightError::MalformedSymbolTable)?;
        chain_index = chain_index
            .checked_add(1)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        guard = guard.saturating_add(1);
        if (value & 1) != 0 {
            break;
        }
    }
    Ok(chain_index)
}

fn scan_pt_dynamic_forbidden_exports(
    bytes: &[u8],
    load_segments: &[(u32, usize, usize)],
    dynamic_range: Option<(usize, usize)>,
) -> Result<(), ClapPreflightError> {
    let Some((dyn_off, dyn_size)) = dynamic_range else {
        return Ok(());
    };
    let dyn_end = dyn_off
        .checked_add(dyn_size)
        .ok_or(ClapPreflightError::MalformedSymbolTable)?;
    if dyn_end > bytes.len() {
        return Err(ClapPreflightError::MalformedSymbolTable);
    }

    let mut symtab_va: Option<u32> = None;
    let mut strtab_va: Option<u32> = None;
    let mut syment_va: Option<u32> = None;
    let mut hash_va: Option<u32> = None;
    let mut gnu_hash_va: Option<u32> = None;

    let mut pos = 0usize;
    while pos.checked_add(8).is_some_and(|end| end <= dyn_size) {
        let entry_off = dyn_off
            .checked_add(pos)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let tag = read_u32_le(bytes, entry_off).ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let val =
            read_u32_le(bytes, entry_off + 4).ok_or(ClapPreflightError::MalformedSymbolTable)?;
        pos = pos.saturating_add(8);
        match tag {
            DT_NULL => break,
            DT_SYMTAB => symtab_va = Some(val),
            DT_STRTAB => strtab_va = Some(val),
            DT_SYMENT => {
                if val as usize != ELF32_SYM_SIZE {
                    return Err(ClapPreflightError::MalformedSymbolTable);
                }
                syment_va = Some(val);
            }
            DT_HASH => hash_va = Some(val),
            DT_GNU_HASH => gnu_hash_va = Some(val),
            _ => {}
        }
    }

    let (symtab_va, strtab_va) = match (symtab_va, strtab_va) {
        (None, None) => return Ok(()),
        (Some(sym), Some(strtab)) => (sym, strtab),
        _ => return Err(ClapPreflightError::MalformedSymbolTable),
    };
    let syment = match syment_va {
        Some(entry_size) if entry_size as usize == ELF32_SYM_SIZE => entry_size as usize,
        Some(_) => return Err(ClapPreflightError::MalformedSymbolTable),
        None => ELF32_SYM_SIZE,
    };
    let sym_off = vaddr_to_file_offset(load_segments, symtab_va)
        .ok_or(ClapPreflightError::MalformedSymbolTable)?;
    let str_off = vaddr_to_file_offset(load_segments, strtab_va)
        .ok_or(ClapPreflightError::MalformedSymbolTable)?;
    if sym_off >= bytes.len() || str_off >= bytes.len() {
        return Err(ClapPreflightError::MalformedSymbolTable);
    }
    let max_fit = (bytes.len().saturating_sub(sym_off) / syment).min(MAX_DYNAMIC_SCAN_SYMBOLS);

    let dt_hash_count = if let Some(hash_vaddr) = hash_va {
        let hash_off = vaddr_to_file_offset(load_segments, hash_vaddr)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let nchain_off = hash_off
            .checked_add(4)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let nchain = read_u32_le(bytes, nchain_off)
            .ok_or(ClapPreflightError::MalformedSymbolTable)? as usize;
        if nchain == 0 && gnu_hash_va.is_none() {
            return Err(ClapPreflightError::MalformedSymbolTable);
        }
        if nchain > max_fit {
            return Err(ClapPreflightError::MalformedSymbolTable);
        }
        Some(nchain)
    } else {
        None
    };
    let gnu_hash_count = if let Some(gnu_vaddr) = gnu_hash_va {
        let gnu_off = vaddr_to_file_offset(load_segments, gnu_vaddr)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        Some(gnu_hash_symbol_count(bytes, gnu_off, max_fit)?)
    } else {
        None
    };
    let exact_count = match (dt_hash_count, gnu_hash_count) {
        (Some(dt_count), Some(gnu_count)) => Some(dt_count.max(gnu_count)),
        (Some(dt_count), None) => Some(dt_count),
        (None, Some(gnu_count)) => Some(gnu_count),
        (None, None) => None,
    };
    let count = match exact_count {
        Some(sym_count) => {
            if sym_count > max_fit {
                return Err(ClapPreflightError::MalformedSymbolTable);
            }
            sym_count
        }
        None => max_fit,
    };
    let strtab = bytes
        .get(str_off..)
        .ok_or(ClapPreflightError::MalformedSymbolTable)?;
    for sym_idx in 0..count {
        let entry_off = sym_idx
            .checked_mul(syment)
            .and_then(|delta| sym_off.checked_add(delta))
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let sym_end = entry_off
            .checked_add(ELF32_SYM_SIZE)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        if sym_end > bytes.len() {
            if exact_count.is_some() {
                return Err(ClapPreflightError::MalformedSymbolTable);
            }
            break;
        }
        let st_name =
            read_u32_le(bytes, entry_off).ok_or(ClapPreflightError::MalformedSymbolTable)? as usize;
        let st_value =
            read_u32_le(bytes, entry_off + 4).ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let st_info = *bytes
            .get(entry_off + 12)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let st_shndx =
            read_u16_le(bytes, entry_off + 14).ok_or(ClapPreflightError::MalformedSymbolTable)?;
        if exact_count.is_none()
            && sym_idx > 0
            && st_name == 0
            && st_value == 0
            && st_info == 0
            && st_shndx == 0
        {
            break;
        }
        let bind = st_info >> 4;
        let is_exported = (bind == STB_GLOBAL || bind == STB_WEAK) && st_shndx != SHN_UNDEF;
        if !is_exported {
            continue;
        }
        match read_cstr(strtab, st_name) {
            Some(name) => {
                if FORBIDDEN_EXPORTS.contains(&name) {
                    return Err(ClapPreflightError::ForbiddenExportSymbol);
                }
            }
            None => {
                if exact_count.is_some() {
                    return Err(ClapPreflightError::MalformedSymbolTable);
                }
            }
        }
    }
    Ok(())
}

/// Pure-Rust zero-`unsafe` **ELF32 `armhf` CLAP Preflight Parser** (`TM-V3-09`).
///
/// Validates header geometry, `ELFCLASS32`, `ELFDATA2LSB`, `ET_DYN`, `EM_ARM`,
/// hard-float ABI flag (`EF_ARM_ABI_FLOAT_HARD = 0x0000_0400`), `<= 32 MiB` ceiling,
/// defined global/weak `clap_entry` export in `.dynsym`/`.dynstr` (with `.symtab` fallback
/// if present), and rejects forbidden allocator/loader interposition exports.
pub fn validate_armhf_clap_elf(bytes: &[u8]) -> Result<ElfPreflightInfo, ClapPreflightError> {
    if bytes.len() > CLAP_MAX_BINARY_BYTES {
        return Err(ClapPreflightError::FileTooLarge {
            size: bytes.len(),
            max: CLAP_MAX_BINARY_BYTES,
        });
    }
    if bytes.len() < ELF32_HEADER_SIZE {
        return Err(ClapPreflightError::TruncatedHeader);
    }

    if bytes[0..4] != [0x7F, b'E', b'L', b'F'] {
        return Err(ClapPreflightError::InvalidMagic);
    }
    let ei_class = bytes[4];
    if ei_class != ELF_CLASS_32 {
        return Err(ClapPreflightError::UnsupportedClass(ei_class));
    }
    let ei_data = bytes[5];
    if ei_data != ELF_DATA_LSB {
        return Err(ClapPreflightError::UnsupportedEndianness(ei_data));
    }
    let ei_version = bytes[6];
    if ei_version != ELF_VERSION_CURRENT {
        return Err(ClapPreflightError::InvalidVersion(ei_version));
    }

    let e_type = read_u16_le(bytes, 16).ok_or(ClapPreflightError::TruncatedHeader)?;
    if e_type != ET_DYN {
        return Err(ClapPreflightError::UnsupportedType(e_type));
    }

    let e_machine = read_u16_le(bytes, 18).ok_or(ClapPreflightError::TruncatedHeader)?;
    if e_machine != EM_ARM {
        return Err(ClapPreflightError::UnsupportedMachine(e_machine));
    }

    let e_version = read_u32_le(bytes, 20).ok_or(ClapPreflightError::TruncatedHeader)?;
    if e_version != u32::from(ELF_VERSION_CURRENT) {
        return Err(ClapPreflightError::InvalidVersion((e_version & 0xFF) as u8));
    }

    let e_phoff = read_u32_le(bytes, 28).ok_or(ClapPreflightError::TruncatedHeader)? as usize;
    let e_shoff = read_u32_le(bytes, 32).ok_or(ClapPreflightError::TruncatedHeader)? as usize;
    let e_flags = read_u32_le(bytes, 36).ok_or(ClapPreflightError::TruncatedHeader)?;
    let e_ehsize = read_u16_le(bytes, 40).ok_or(ClapPreflightError::TruncatedHeader)? as usize;
    let e_phentsize = read_u16_le(bytes, 42).ok_or(ClapPreflightError::TruncatedHeader)? as usize;
    let e_phnum = read_u16_le(bytes, 44).ok_or(ClapPreflightError::TruncatedHeader)? as usize;
    let e_shentsize = read_u16_le(bytes, 46).ok_or(ClapPreflightError::TruncatedHeader)? as usize;
    let e_shnum = read_u16_le(bytes, 48).ok_or(ClapPreflightError::TruncatedHeader)?;

    if e_ehsize < ELF32_HEADER_SIZE {
        return Err(ClapPreflightError::TruncatedHeader);
    }

    let eabi = e_flags & EF_ARM_EABIMASK;
    if eabi != EF_ARM_EABI_VER5 {
        return Err(ClapPreflightError::UnsupportedEabiVersion(eabi));
    }

    if (e_flags & EF_ARM_ABI_FLOAT_HARD) == 0 {
        return Err(ClapPreflightError::MissingHardFloatAbi(e_flags));
    }

    if e_phoff == 0 || e_phnum == 0 || e_phentsize < ELF32_PHDR_SIZE {
        return Err(ClapPreflightError::MalformedProgramHeaders);
    }
    let ph_table_bytes = e_phnum
        .checked_mul(e_phentsize)
        .ok_or(ClapPreflightError::MalformedProgramHeaders)?;
    let ph_table_end = e_phoff
        .checked_add(ph_table_bytes)
        .ok_or(ClapPreflightError::MalformedProgramHeaders)?;
    if ph_table_end > bytes.len() {
        return Err(ClapPreflightError::MalformedProgramHeaders);
    }
    let mut has_load_segment = false;
    let mut load_segments: Vec<(u32, usize, usize)> = Vec::new();
    let mut dynamic_range: Option<(usize, usize)> = None;
    for idx in 0..e_phnum {
        let base = idx
            .checked_mul(e_phentsize)
            .and_then(|o| e_phoff.checked_add(o))
            .ok_or(ClapPreflightError::MalformedProgramHeaders)?;
        let p_type = read_u32_le(bytes, base).ok_or(ClapPreflightError::MalformedProgramHeaders)?;
        let p_offset = read_u32_le(bytes, base + 4)
            .ok_or(ClapPreflightError::MalformedProgramHeaders)? as usize;
        let p_vaddr =
            read_u32_le(bytes, base + 8).ok_or(ClapPreflightError::MalformedProgramHeaders)?;
        let p_filesz = read_u32_le(bytes, base + 16)
            .ok_or(ClapPreflightError::MalformedProgramHeaders)? as usize;
        let p_memsz = read_u32_le(bytes, base + 20)
            .ok_or(ClapPreflightError::MalformedProgramHeaders)? as usize;
        let seg_end = p_offset
            .checked_add(p_filesz)
            .ok_or(ClapPreflightError::MalformedProgramHeaders)?;
        if seg_end > bytes.len() {
            return Err(ClapPreflightError::MalformedProgramHeaders);
        }
        if p_type == PT_LOAD {
            if p_memsz < p_filesz {
                return Err(ClapPreflightError::MalformedProgramHeaders);
            }
            load_segments.push((p_vaddr, p_offset, p_filesz));
            has_load_segment = true;
        } else if p_type == PT_DYNAMIC && dynamic_range.is_none() {
            dynamic_range = Some((p_offset, p_filesz));
        }
    }
    if !has_load_segment {
        return Err(ClapPreflightError::MalformedProgramHeaders);
    }
    scan_pt_dynamic_forbidden_exports(bytes, &load_segments, dynamic_range)?;

    if e_shoff == 0 || e_shnum == 0 || e_shentsize < ELF32_SHDR_SIZE {
        return Err(ClapPreflightError::MalformedSectionTable);
    }

    let sh_table_bytes = usize::from(e_shnum)
        .checked_mul(e_shentsize)
        .ok_or(ClapPreflightError::MalformedSectionTable)?;
    let sh_table_end = e_shoff
        .checked_add(sh_table_bytes)
        .ok_or(ClapPreflightError::MalformedSectionTable)?;
    if sh_table_end > bytes.len() {
        return Err(ClapPreflightError::MalformedSectionTable);
    }

    let read_shdr = |idx: usize| -> Result<(u32, usize, usize, usize, usize), ClapPreflightError> {
        let base = idx
            .checked_mul(e_shentsize)
            .and_then(|o| e_shoff.checked_add(o))
            .ok_or(ClapPreflightError::MalformedSectionTable)?;
        let sh_type =
            read_u32_le(bytes, base + 4).ok_or(ClapPreflightError::MalformedSectionTable)?;
        let sh_offset = read_u32_le(bytes, base + 16)
            .ok_or(ClapPreflightError::MalformedSectionTable)? as usize;
        let sh_size = read_u32_le(bytes, base + 20)
            .ok_or(ClapPreflightError::MalformedSectionTable)? as usize;
        let sh_link = read_u32_le(bytes, base + 24)
            .ok_or(ClapPreflightError::MalformedSectionTable)? as usize;
        let sh_entsize = read_u32_le(bytes, base + 36)
            .ok_or(ClapPreflightError::MalformedSectionTable)? as usize;
        Ok((sh_type, sh_offset, sh_size, sh_link, sh_entsize))
    };

    let mut has_clap_entry = false;
    let mut clap_entry_value = 0u32;
    let mut dynsym_count = 0u32;
    let mut found_symbol_table = false;

    for idx in 0..usize::from(e_shnum) {
        let (sh_type, sh_offset, sh_size, sh_link, sh_entsize) = read_shdr(idx)?;
        if sh_type != SHT_DYNSYM && sh_type != SHT_SYMTAB {
            continue;
        }
        found_symbol_table = true;

        let entsize = if sh_entsize == 0 {
            ELF32_SYM_SIZE
        } else {
            sh_entsize
        };
        if entsize < ELF32_SYM_SIZE || sh_size % entsize != 0 {
            return Err(ClapPreflightError::MalformedSymbolTable);
        }
        let sym_end = sh_offset
            .checked_add(sh_size)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        if sym_end > bytes.len() {
            return Err(ClapPreflightError::MalformedSymbolTable);
        }

        if sh_link >= usize::from(e_shnum) {
            return Err(ClapPreflightError::MalformedSymbolTable);
        }
        let (str_type, str_off, str_size, _, _) = read_shdr(sh_link)?;
        if str_type != SHT_STRTAB {
            return Err(ClapPreflightError::MalformedSymbolTable);
        }
        let str_end = str_off
            .checked_add(str_size)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;
        let strtab = bytes
            .get(str_off..str_end)
            .ok_or(ClapPreflightError::MalformedSymbolTable)?;

        let count = sh_size / entsize;
        if sh_type == SHT_DYNSYM {
            dynsym_count = count.min(u32::MAX as usize) as u32;
        }

        for s_idx in 0..count {
            let sym_off = sh_offset
                .checked_add(s_idx * entsize)
                .ok_or(ClapPreflightError::MalformedSymbolTable)?;
            let st_name = read_u32_le(bytes, sym_off)
                .ok_or(ClapPreflightError::MalformedSymbolTable)?
                as usize;
            let st_value =
                read_u32_le(bytes, sym_off + 4).ok_or(ClapPreflightError::MalformedSymbolTable)?;
            let st_info = *bytes
                .get(sym_off + 12)
                .ok_or(ClapPreflightError::MalformedSymbolTable)?;
            let st_shndx =
                read_u16_le(bytes, sym_off + 14).ok_or(ClapPreflightError::MalformedSymbolTable)?;

            let bind = st_info >> 4;
            let is_exported = (bind == STB_GLOBAL || bind == STB_WEAK) && st_shndx != SHN_UNDEF;
            if !is_exported {
                continue;
            }

            let name =
                read_cstr(strtab, st_name).ok_or(ClapPreflightError::MalformedSymbolTable)?;

            if FORBIDDEN_EXPORTS.contains(&name) {
                return Err(ClapPreflightError::ForbiddenExportSymbol);
            }
            if name == b"clap_entry" {
                has_clap_entry = true;
                clap_entry_value = st_value;
            }
        }
    }

    if !found_symbol_table || !has_clap_entry {
        return Err(ClapPreflightError::MissingClapEntry);
    }

    Ok(ElfPreflightInfo {
        file_size: bytes.len(),
        e_type,
        e_machine,
        e_flags,
        has_hard_float_abi: true,
        has_clap_entry: true,
        clap_entry_value,
        section_count: e_shnum,
        dynsym_count,
    })
}

/// Deterministic helper constructing a valid minimal ELF32 binary with `.dynsym` and `.dynstr`
/// for real parser & negative-path verification (zero hardcoded brittle blobs).
pub fn build_test_clap_elf(
    ei_class: u8,
    e_type: u16,
    e_machine: u16,
    e_flags: u32,
    exported_symbols: &[&str],
) -> Vec<u8> {
    // Layout:
    // [0..52]       ELF32 Header
    // [52..dynstr]  .dynstr (leading NUL + NUL-terminated symbol names)
    // [dynsym..]    .dynsym (index 0 = STN_UNDEF + 1 entry per exported symbol)
    // [shoff..]     3 section headers: [0] SHT_NULL, [1] SHT_STRTAB (.dynstr), [2] SHT_DYNSYM (.dynsym)
    let mut dynstr = Vec::new();
    dynstr.push(0u8);
    let mut name_offsets = Vec::with_capacity(exported_symbols.len());
    for sym in exported_symbols {
        name_offsets.push(dynstr.len() as u32);
        dynstr.extend_from_slice(sym.as_bytes());
        dynstr.push(0u8);
    }
    while dynstr.len() % 4 != 0 {
        dynstr.push(0u8);
    }

    let phdr_off = ELF32_HEADER_SIZE;
    let dynstr_off = phdr_off + ELF32_PHDR_SIZE;
    let dynstr_size = dynstr.len();

    let mut dynsym = Vec::with_capacity((exported_symbols.len() + 1) * ELF32_SYM_SIZE);
    // Entry 0: STN_UNDEF
    dynsym.extend_from_slice(&[0u8; ELF32_SYM_SIZE]);
    for (idx, &name_off) in name_offsets.iter().enumerate() {
        let mut entry = [0u8; ELF32_SYM_SIZE];
        entry[0..4].copy_from_slice(&name_off.to_le_bytes());
        let st_value = 0x1000u32.wrapping_add((idx as u32) * 16);
        entry[4..8].copy_from_slice(&st_value.to_le_bytes());
        entry[8..12].copy_from_slice(&64u32.to_le_bytes()); // st_size
        entry[12] = (STB_GLOBAL << 4) | 1; // STB_GLOBAL | STT_OBJECT
        entry[13] = 0; // STV_DEFAULT
        entry[14..16].copy_from_slice(&1u16.to_le_bytes()); // defined section index != SHN_UNDEF
        dynsym.extend_from_slice(&entry);
    }

    let dynsym_off = dynstr_off + dynstr_size;
    let dynsym_size = dynsym.len();
    let shoff = dynsym_off + dynsym_size;

    let total_len = shoff + 3 * ELF32_SHDR_SIZE;
    let mut out = Vec::with_capacity(total_len);
    let mut ehdr = [0u8; ELF32_HEADER_SIZE];
    ehdr[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
    ehdr[4] = ei_class;
    ehdr[5] = ELF_DATA_LSB;
    ehdr[6] = ELF_VERSION_CURRENT;
    ehdr[16..18].copy_from_slice(&e_type.to_le_bytes());
    ehdr[18..20].copy_from_slice(&e_machine.to_le_bytes());
    ehdr[20..24].copy_from_slice(&1u32.to_le_bytes());
    ehdr[28..32].copy_from_slice(&(phdr_off as u32).to_le_bytes());
    ehdr[32..36].copy_from_slice(&(shoff as u32).to_le_bytes());
    ehdr[36..40].copy_from_slice(&e_flags.to_le_bytes());
    ehdr[40..42].copy_from_slice(&(ELF32_HEADER_SIZE as u16).to_le_bytes());
    ehdr[42..44].copy_from_slice(&(ELF32_PHDR_SIZE as u16).to_le_bytes());
    ehdr[44..46].copy_from_slice(&1u16.to_le_bytes());
    ehdr[46..48].copy_from_slice(&(ELF32_SHDR_SIZE as u16).to_le_bytes());
    ehdr[48..50].copy_from_slice(&3u16.to_le_bytes());
    ehdr[50..52].copy_from_slice(&1u16.to_le_bytes());

    out.extend_from_slice(&ehdr);

    // Single PT_LOAD program header covering the entire synthetic image.
    let mut phdr = [0u8; ELF32_PHDR_SIZE];
    phdr[0..4].copy_from_slice(&PT_LOAD.to_le_bytes());
    phdr[4..8].copy_from_slice(&0u32.to_le_bytes());
    phdr[8..12].copy_from_slice(&0u32.to_le_bytes());
    phdr[12..16].copy_from_slice(&0u32.to_le_bytes());
    phdr[16..20].copy_from_slice(&(shoff as u32).to_le_bytes());
    phdr[20..24].copy_from_slice(&(shoff as u32).to_le_bytes());
    phdr[24..28].copy_from_slice(&5u32.to_le_bytes());
    phdr[28..32].copy_from_slice(&0x1000u32.to_le_bytes());
    out.extend_from_slice(&phdr);

    out.extend_from_slice(&dynstr);
    out.extend_from_slice(&dynsym);

    // Section 0: SHT_NULL
    out.extend_from_slice(&[0u8; ELF32_SHDR_SIZE]);

    // Section 1: SHT_STRTAB (.dynstr)
    let mut sh_str = [0u8; ELF32_SHDR_SIZE];
    sh_str[4..8].copy_from_slice(&SHT_STRTAB.to_le_bytes());
    sh_str[16..20].copy_from_slice(&(dynstr_off as u32).to_le_bytes());
    sh_str[20..24].copy_from_slice(&(dynstr_size as u32).to_le_bytes());
    sh_str[32..36].copy_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&sh_str);

    // Section 2: SHT_DYNSYM (.dynsym), sh_link = 1 (.dynstr)
    let mut sh_sym = [0u8; ELF32_SHDR_SIZE];
    sh_sym[4..8].copy_from_slice(&SHT_DYNSYM.to_le_bytes());
    sh_sym[16..20].copy_from_slice(&(dynsym_off as u32).to_le_bytes());
    sh_sym[20..24].copy_from_slice(&(dynsym_size as u32).to_le_bytes());
    sh_sym[24..28].copy_from_slice(&1u32.to_le_bytes()); // sh_link -> section 1
    sh_sym[32..36].copy_from_slice(&4u32.to_le_bytes());
    sh_sym[36..40].copy_from_slice(&(ELF32_SYM_SIZE as u32).to_le_bytes());
    out.extend_from_slice(&sh_sym);

    out
}

/// RAII guard enforcing ARMv7 `FPSCR.FZ | FPSCR.DN` (`0x0300_0000`) around every foreign
/// CLAP plugin call (`TM-V3-10`).
pub struct KeepDenormalMode {
    _private: (),
}

impl KeepDenormalMode {
    #[inline]
    pub fn enter() -> Self {
        let _ = set_fpscr_fz_dn();
        Self { _private: () }
    }
}

impl Drop for KeepDenormalMode {
    #[inline]
    fn drop(&mut self) {
        let _ = set_fpscr_fz_dn();
    }
}

/// Plugin role inside SP16:LIVE (`WF-13`).
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ClapPluginKind {
    Instrument = 0,
    Effect = 1,
}

/// Reason a CLAP plugin entered quarantine / automatic bypass (`TM-V3-09`, `TM-V3-10`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ClapQuarantineReason {
    PreflightRejected(ClapPreflightError),
    ConsecutiveOverruns { count: u32 },
    SingleBlockTimeout { elapsed_us: u64 },
    NanInfLimit { events: u32 },
    ProbeCrash,
}

/// Quarantine ledger entry recording one permanently quarantined plugin binary/instance.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ClapQuarantineEntry {
    pub plugin_id: String,
    pub reason: ClapQuarantineReason,
    pub footprint_bytes: usize,
    pub fault_count: u32,
}

/// Immortal `ManuallyDrop` CLAP quarantine ledger charged against `MemoryBudget` (`<= 128 MiB`).
///
/// Faulted plugin handles are NEVER unloaded (`ManuallyDrop`) to prevent UAF on rogue plugin
/// worker threads (`TM-V3-09`), and their memory footprint remains permanently charged against
/// `BudgetPool::Clap`.
pub struct ClapQuarantineLedger {
    entries: Vec<ClapQuarantineEntry>,
    immortal_handles: Vec<ManuallyDrop<Box<dyn ClapProcessor>>>,
    total_charged_bytes: usize,
}

impl ClapQuarantineLedger {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            immortal_handles: Vec::new(),
            total_charged_bytes: 0,
        }
    }

    /// Quarantine `plugin_id`, permanently charging `footprint_bytes` against `budget`'s
    /// `BudgetPool::Clap` (`128 MiB` hard ceiling) using `ManuallyDrop` so the charge is
    /// never released back to the allocator pool during the session.
    pub fn quarantine_plugin(
        &mut self,
        budget: &MemoryBudget,
        plugin_id: impl Into<String>,
        reason: ClapQuarantineReason,
        footprint_bytes: usize,
    ) -> Result<(), BudgetError> {
        let id = plugin_id.into();
        if let Some(existing) = self.entries.iter_mut().find(|e| e.plugin_id == id) {
            existing.reason = reason;
            existing.fault_count = existing.fault_count.saturating_add(1);
            return Ok(());
        }

        let guard = budget.try_reserve(BudgetPool::Clap, footprint_bytes)?;
        // Immortal charge: `ManuallyDrop` intentionally suppresses `BudgetGuard::drop`
        // so quarantined DSOs stay permanently accounted inside the 128 MiB CLAP cap.
        let _immortal_charge = ManuallyDrop::new(guard);

        self.total_charged_bytes = self.total_charged_bytes.saturating_add(footprint_bytes);
        self.entries.push(ClapQuarantineEntry {
            plugin_id: id,
            reason,
            footprint_bytes,
            fault_count: 1,
        });
        Ok(())
    }

    /// Quarantine a live faulted [`ClapProcessor`] handle inside `ManuallyDrop` (never dropped
    /// or unloaded) while charging its footprint against `MemoryBudget` (`BudgetPool::Clap`).
    ///
    /// Every live instance is ALWAYS charged via `budget.try_reserve(BudgetPool::Clap, ..)`,
    /// even when its `plugin_id` is already quarantined: each immortal handle consumes real
    /// memory and must be accounted against the `128 MiB` CLAP ceiling. The processor is
    /// ALWAYS notified via `on_quarantined()` and ALWAYS pushed into `immortal_handles`, even
    /// when the reservation fails: dropping a faulted plugin handle could unload its DSO
    /// beneath still-running plugin worker threads. On `Err(BudgetError)`, the existing
    /// entry's `fault_count` is incremented (or an entry is recorded for a new id with the
    /// honest requested `footprint_bytes`, but `0` bytes charged to `MemoryBudget` /
    /// `total_charged_bytes`) so `entries()` tracks every immortal handle and the ledger
    /// never diverges from `immortal_handles`; `Err(err)` is then returned.
    pub fn quarantine_processor(
        &mut self,
        budget: &MemoryBudget,
        plugin_id: impl Into<String>,
        reason: ClapQuarantineReason,
        footprint_bytes: usize,
        mut processor: Box<dyn ClapProcessor>,
    ) -> Result<(), BudgetError> {
        processor.on_quarantined();
        let id = plugin_id.into();
        match budget.try_reserve(BudgetPool::Clap, footprint_bytes) {
            Ok(guard) => {
                // Immortal charge: `ManuallyDrop` intentionally suppresses `BudgetGuard::drop`
                // so quarantined DSOs stay permanently accounted inside the 128 MiB CLAP cap.
                let _immortal_charge = ManuallyDrop::new(guard);
                self.total_charged_bytes = self.total_charged_bytes.saturating_add(footprint_bytes);
                let existing_idx = self.entries.iter().position(|e| e.plugin_id == id);
                if let Some(idx) = existing_idx {
                    let existing = &mut self.entries[idx];
                    existing.reason = reason;
                    existing.footprint_bytes =
                        existing.footprint_bytes.saturating_add(footprint_bytes);
                    existing.fault_count = existing.fault_count.saturating_add(1);
                } else {
                    self.entries.push(ClapQuarantineEntry {
                        plugin_id: id,
                        reason,
                        footprint_bytes,
                        fault_count: 1,
                    });
                }
                self.immortal_handles.push(ManuallyDrop::new(processor));
                Ok(())
            }
            Err(err) => {
                let existing_idx = self.entries.iter().position(|e| e.plugin_id == id);
                if let Some(idx) = existing_idx {
                    let existing = &mut self.entries[idx];
                    existing.reason = reason;
                    existing.fault_count = existing.fault_count.saturating_add(1);
                } else {
                    self.entries.push(ClapQuarantineEntry {
                        plugin_id: id,
                        reason,
                        footprint_bytes,
                        fault_count: 1,
                    });
                }
                self.immortal_handles.push(ManuallyDrop::new(processor));
                Err(err)
            }
        }
    }

    #[inline]
    pub fn is_quarantined(&self, plugin_id: &str) -> bool {
        self.entries.iter().any(|e| e.plugin_id == plugin_id)
    }

    #[inline]
    pub fn entry(&self, plugin_id: &str) -> Option<&ClapQuarantineEntry> {
        self.entries.iter().find(|e| e.plugin_id == plugin_id)
    }

    #[inline]
    pub fn entries(&self) -> &[ClapQuarantineEntry] {
        &self.entries
    }

    #[inline]
    pub fn quarantined_count(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn immortal_handle_count(&self) -> usize {
        self.immortal_handles.len()
    }

    #[inline]
    pub const fn total_charged_bytes(&self) -> usize {
        self.total_charged_bytes
    }
}

impl Default for ClapQuarantineLedger {
    fn default() -> Self {
        Self::new()
    }
}

/// Real-time CLAP plugin processor interface (`Instrument` & `Effect`) hosted by [`ClapSlotRuntime`].
pub trait ClapProcessor: Send {
    /// Plugin reverse-DNS identifier (e.g. `"org.sp16live.synth.osc"`).
    fn plugin_id(&self) -> &str;

    /// Whether this processor behaves as an `Instrument` or inline `Effect`.
    fn kind(&self) -> ClapPluginKind;

    /// Process one 64-frame stereo block in place with normalized `K1..K6` remote controls.
    fn process(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        remote_controls: &[f32; 6],
    );

    /// Trigger a MIDI note on (`Instrument` plugins).
    fn note_on(&mut self, _note: u8, _velocity: f32) {}

    /// Release a MIDI note (`Instrument` plugins).
    fn note_off(&mut self, _note: u8) {}

    /// Update live host transport (`tempo_bpm`, `is_playing`, `song_pos_beats`) before `process()` (zero alloc).
    fn set_transport(&mut self, _tempo_bpm: f64, _is_playing: bool, _song_pos_beats: f64) {}

    /// Invoke pending `on_main_thread()` / flush callbacks requested via `ClapHost` (strictly off-RT!).
    fn pump_main_thread_callbacks(&mut self) -> bool {
        false
    }

    /// Returns `true` when this plugin currently has an active ringing tail or sustaining note
    /// (prevents muted-rack zero-cost gate from prematurely sleeping an active CLAP tail!).
    fn has_active_tail(&self) -> bool {
        false
    }

    /// Lock-free notification invoked immediately when the plugin is quarantined so its backing
    /// DSO can be permanently pinned against `entry.deinit()` / `dlclose()`.
    fn on_quarantined(&mut self) {}

    /// Reset internal DSP state without allocating.
    fn reset(&mut self) {}

    /// Reported resident footprint of this plugin binary/instance in bytes (`0` = unknown).
    fn footprint_bytes(&self) -> usize {
        0
    }

    /// Serialize opaque plugin state bytes (off-RT).
    fn save_state(&self, _out: &mut Vec<u8>) {}

    /// Restore opaque plugin state bytes (off-RT).
    fn load_state(&mut self, _bytes: &[u8]) -> bool {
        true
    }

    /// Optional deterministic synthetic block duration hook (microseconds) for fault/overrun tests.
    fn simulated_block_us(&self) -> Option<u64> {
        None
    }
}

/// Per-block outcome returned by [`ClapSlotRuntime::process_block`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ClapBlockOutcome {
    pub processed: bool,
    pub dry_passthrough: bool,
    pub scrubbed_samples: usize,
    pub elapsed_us: u64,
    pub newly_quarantined: bool,
}

/// RT-hardened CLAP host slot supporting both Instruments & Effects, `K1..K6` remote controls,
/// opaque state preservation, missing-plugin dry passthrough, `KeepDenormalMode`, and
/// automatic bypass/quarantine (`3` consecutive overruns, `>= 10 ms` single call, or `5` NaN/Inf).
pub struct ClapSlotRuntime {
    plugin_id: String,
    kind: ClapPluginKind,
    processor: Option<Box<dyn ClapProcessor>>,
    pub remote_controls: [f32; 6],
    state_bytes: Vec<u8>,
    bypassed: bool,
    auto_bypassed: bool,
    quarantined: bool,
    quarantine_reason: Option<ClapQuarantineReason>,
    consecutive_overruns: u32,
    total_overruns: u32,
    nan_inf_events: u32,
    overrun_threshold_us: u64,
    fpscr_restores: u64,
}

impl ClapSlotRuntime {
    /// Construct a live hosted CLAP slot around `processor` (off-RT).
    pub fn new(processor: Box<dyn ClapProcessor>) -> Self {
        let plugin_id = processor.plugin_id().to_owned();
        let kind = processor.kind();
        Self {
            plugin_id,
            kind,
            processor: Some(processor),
            remote_controls: [0.5, 0.5, 0.5, 0.5, 0.5, 1.0],
            state_bytes: Vec::new(),
            bypassed: false,
            auto_bypassed: false,
            quarantined: false,
            quarantine_reason: None,
            consecutive_overruns: 0,
            total_overruns: 0,
            nan_inf_events: 0,
            overrun_threshold_us: CLAP_BLOCK_OVERRUN_US,
            fpscr_restores: 0,
        }
    }

    /// Construct a bypassed missing-plugin placeholder that preserves `plugin_id`,
    /// `remote_controls`, and opaque `state_bytes` (`INV-V3-17`, `WF-13`).
    pub fn missing_placeholder(
        plugin_id: impl Into<String>,
        kind: ClapPluginKind,
        remote_controls: [f32; 6],
        state_bytes: Vec<u8>,
    ) -> Self {
        let mut clean = [0.0f32; 6];
        for (i, &v) in remote_controls.iter().enumerate() {
            clean[i] = scrub_f32(v).clamp(0.0, 1.0);
        }
        Self {
            plugin_id: plugin_id.into(),
            kind,
            processor: None,
            remote_controls: clean,
            state_bytes,
            bypassed: true,
            auto_bypassed: false,
            quarantined: false,
            quarantine_reason: None,
            consecutive_overruns: 0,
            total_overruns: 0,
            nan_inf_events: 0,
            overrun_threshold_us: CLAP_BLOCK_OVERRUN_US,
            fpscr_restores: 0,
        }
    }

    #[inline]
    pub fn plugin_id(&self) -> &str {
        &self.plugin_id
    }

    #[inline]
    pub const fn kind(&self) -> ClapPluginKind {
        self.kind
    }

    #[inline]
    pub fn is_missing(&self) -> bool {
        self.processor.is_none()
    }

    #[inline]
    pub const fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    #[inline]
    pub const fn is_auto_bypassed(&self) -> bool {
        self.auto_bypassed
    }

    #[inline]
    pub const fn is_quarantined(&self) -> bool {
        self.quarantined
    }

    #[inline]
    pub const fn quarantine_reason(&self) -> Option<ClapQuarantineReason> {
        self.quarantine_reason
    }

    #[inline]
    pub const fn consecutive_overruns(&self) -> u32 {
        self.consecutive_overruns
    }

    #[inline]
    pub const fn total_overruns(&self) -> u32 {
        self.total_overruns
    }

    #[inline]
    pub const fn nan_inf_events(&self) -> u32 {
        self.nan_inf_events
    }

    #[inline]
    pub const fn fpscr_restores(&self) -> u64 {
        self.fpscr_restores
    }

    #[inline]
    pub fn set_bypass(&mut self, bypassed: bool) {
        self.bypassed = bypassed;
    }

    #[inline]
    pub fn set_remote_control(&mut self, knob_index: usize, value: f32) -> bool {
        if knob_index >= 6 {
            return false;
        }
        self.remote_controls[knob_index] = scrub_f32(value).clamp(0.0, 1.0);
        true
    }

    #[inline]
    pub fn set_remote_controls(&mut self, values: [f32; 6]) {
        for (i, &v) in values.iter().enumerate() {
            self.remote_controls[i] = scrub_f32(v).clamp(0.0, 1.0);
        }
    }

    #[inline]
    pub fn set_overrun_threshold_us(&mut self, threshold_us: u64) {
        self.overrun_threshold_us = threshold_us.max(1);
    }

    /// Update live host transport (`tempo_bpm`, `is_playing`, `song_pos_beats`) on the plugin (0 allocs).
    #[inline]
    pub fn set_transport(&mut self, tempo_bpm: f64, is_playing: bool, song_pos_beats: f64) {
        if self.bypassed || self.auto_bypassed || self.quarantined {
            return;
        }
        if let Some(proc_box) = self.processor.as_mut() {
            proc_box.set_transport(tempo_bpm, is_playing, song_pos_beats);
        }
    }

    /// Dispatch any pending `request_callback -> on_main_thread()` callbacks (strictly off-RT!).
    pub fn pump_main_thread_callbacks(&mut self) -> bool {
        if self.quarantined {
            return false;
        }
        self.processor
            .as_mut()
            .is_some_and(|proc_box| proc_box.pump_main_thread_callbacks())
    }

    /// Returns `true` when this hosted plugin is active and currently has a ringing tail/note.
    #[inline]
    pub fn has_active_tail(&self) -> bool {
        if self.bypassed || self.auto_bypassed || self.quarantined {
            return false;
        }
        self.processor
            .as_ref()
            .is_some_and(|proc_box| proc_box.has_active_tail())
    }

    /// Snapshot opaque `clap.state` bytes (off-RT). Returns preserved placeholder bytes if missing.
    pub fn snapshot_state(&mut self) -> &[u8] {
        if self.quarantined {
            return &self.state_bytes;
        }
        if let Some(proc_box) = self.processor.as_ref() {
            self.state_bytes.clear();
            proc_box.save_state(&mut self.state_bytes);
        }
        &self.state_bytes
    }

    /// Inspect stored opaque `clap.state` bytes without re-serializing.
    #[inline]
    pub fn state_bytes(&self) -> &[u8] {
        &self.state_bytes
    }

    /// Load opaque `clap.state` bytes into the live plugin or preserve them in the placeholder (off-RT).
    pub fn restore_state(&mut self, bytes: &[u8]) -> bool {
        if self.quarantined {
            return false;
        }
        self.state_bytes.clear();
        self.state_bytes.extend_from_slice(bytes);
        if let Some(proc_box) = self.processor.as_mut() {
            proc_box.load_state(bytes)
        } else {
            true
        }
    }

    /// Forward a note-on event to an active, non-bypassed CLAP Instrument.
    #[inline]
    pub fn note_on(&mut self, note: u8, velocity: f32) {
        if self.bypassed || self.auto_bypassed || self.quarantined {
            return;
        }
        if let Some(proc_box) = self.processor.as_mut() {
            let _guard = KeepDenormalMode::enter();
            proc_box.note_on(note, scrub_f32(velocity).clamp(0.0, 1.0));
        }
    }

    /// Forward a note-off event to an active, non-bypassed CLAP Instrument.
    #[inline]
    pub fn note_off(&mut self, note: u8) {
        if self.bypassed || self.auto_bypassed || self.quarantined {
            return;
        }
        if let Some(proc_box) = self.processor.as_mut() {
            let _guard = KeepDenormalMode::enter();
            proc_box.note_off(note);
        }
    }

    /// Reset internal plugin DSP state (zero heap allocations).
    #[inline]
    pub fn reset(&mut self) {
        if self.quarantined {
            return;
        }
        if let Some(proc_box) = self.processor.as_mut() {
            let _guard = KeepDenormalMode::enter();
            proc_box.reset();
        }
    }

    /// Reported plugin footprint in bytes (`0` when the processor does not report one).
    #[inline]
    pub fn footprint_bytes(&self) -> usize {
        self.processor
            .as_ref()
            .map_or(0, |processor| processor.footprint_bytes())
    }

    /// Move a faulted processor out of this slot and into [`ClapQuarantineLedger`]'s immortal
    /// `ManuallyDrop` store (off-RT), leaving this slot safely bypassed.
    pub fn transfer_to_quarantine(
        &mut self,
        ledger: &mut ClapQuarantineLedger,
        budget: &MemoryBudget,
        footprint_bytes: usize,
    ) -> Result<bool, BudgetError> {
        let Some(reason) = self.quarantine_reason else {
            return Ok(false);
        };
        if let Some(proc_box) = self.processor.take() {
            let outcome = ledger.quarantine_processor(
                budget,
                self.plugin_id.clone(),
                reason,
                footprint_bytes,
                proc_box,
            );
            self.auto_bypassed = true;
            self.quarantined = true;
            outcome?;
            Ok(true)
        } else {
            ledger.quarantine_plugin(budget, self.plugin_id.clone(), reason, footprint_bytes)?;
            Ok(false)
        }
    }

    /// Process one 64-frame stereo block with real wall-clock timing, `KeepDenormalMode`,
    /// `scrub_stereo_block`, and automatic bypass/quarantine enforcement (zero RT heap allocs).
    pub fn process_block(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
    ) -> ClapBlockOutcome {
        self.process_block_internal(left, right, None)
    }

    /// Deterministic timing variant allowing tests to supply an explicit `elapsed_us` measurement
    /// (zero RT heap allocations).
    pub fn process_block_with_elapsed_us(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        explicit_elapsed_us: u64,
    ) -> ClapBlockOutcome {
        self.process_block_internal(left, right, Some(explicit_elapsed_us))
    }

    fn process_block_internal(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        explicit_elapsed_us: Option<u64>,
    ) -> ClapBlockOutcome {
        // Missing, bypassed, or quarantined plugin: safe clean dry passthrough.
        if self.bypassed || self.auto_bypassed || self.quarantined || self.processor.is_none() {
            let scrubbed = scrub_stereo_block(left, right);
            return ClapBlockOutcome {
                processed: false,
                dry_passthrough: true,
                scrubbed_samples: scrubbed,
                elapsed_us: 0,
                newly_quarantined: false,
            };
        }

        // Preserve clean dry buffer on stack (512 bytes, 0 heap allocs) for safe fault fallback.
        let mut dry_l = *left;
        let mut dry_r = *right;
        let _ = scrub_stereo_block(&mut dry_l, &mut dry_r);

        let wall_start = Instant::now();
        let sim_us = {
            let _keep_denorm = KeepDenormalMode::enter();
            if let Some(proc_box) = self.processor.as_mut() {
                proc_box.process(left, right, &self.remote_controls);
                proc_box.simulated_block_us()
            } else {
                None
            }
        };
        // KeepDenormalMode::drop already restored FPSCR.FZ|DN immediately on plugin return.
        self.fpscr_restores = self.fpscr_restores.saturating_add(1);

        let wall_us = wall_start.elapsed().as_micros().min(u64::MAX as u128) as u64;
        let elapsed_us = match explicit_elapsed_us {
            Some(us) => us,
            None => sim_us.unwrap_or(wall_us),
        };

        // Immediately scrub NaN/Inf/subnormals on every plugin output block.
        let scrubbed = scrub_stereo_block(left, right);
        let mut newly_quarantined = false;

        // Rule 1: >= 10,000 us (10 ms) single block call -> immediate auto-bypass + quarantine.
        if elapsed_us >= CLAP_SINGLE_BLOCK_TIMEOUT_US {
            self.auto_bypassed = true;
            self.quarantined = true;
            self.quarantine_reason = Some(ClapQuarantineReason::SingleBlockTimeout { elapsed_us });
            self.total_overruns = self.total_overruns.saturating_add(1);
            self.consecutive_overruns = self.consecutive_overruns.saturating_add(1);
            newly_quarantined = true;
        } else if elapsed_us > self.overrun_threshold_us {
            // Rule 2: 3 consecutive block overruns -> auto-bypass + quarantine.
            self.total_overruns = self.total_overruns.saturating_add(1);
            self.consecutive_overruns = self.consecutive_overruns.saturating_add(1);
            if self.consecutive_overruns >= CLAP_CONSECUTIVE_OVERRUN_LIMIT {
                self.auto_bypassed = true;
                self.quarantined = true;
                self.quarantine_reason = Some(ClapQuarantineReason::ConsecutiveOverruns {
                    count: self.consecutive_overruns,
                });
                newly_quarantined = true;
            }
        } else {
            self.consecutive_overruns = 0;
        }

        // Rule 3: 5 NaN/Inf block events -> auto-bypass + quarantine.
        if scrubbed > 0 {
            self.nan_inf_events = self.nan_inf_events.saturating_add(1);
            if !self.quarantined && self.nan_inf_events >= CLAP_NAN_INF_EVENT_LIMIT {
                self.auto_bypassed = true;
                self.quarantined = true;
                self.quarantine_reason = Some(ClapQuarantineReason::NanInfLimit {
                    events: self.nan_inf_events,
                });
                newly_quarantined = true;
            }
        }

        if newly_quarantined {
            if let Some(proc_box) = self.processor.as_mut() {
                proc_box.on_quarantined();
            }
            *left = dry_l;
            *right = dry_r;
            return ClapBlockOutcome {
                processed: true,
                dry_passthrough: true,
                scrubbed_samples: scrubbed,
                elapsed_us,
                newly_quarantined: true,
            };
        }

        ClapBlockOutcome {
            processed: true,
            dry_passthrough: false,
            scrubbed_samples: scrubbed,
            elapsed_us,
            newly_quarantined: false,
        }
    }
}

// ============================================================================
// Concrete Reference / Test CLAP Processors (Real DSP, Zero Mocks)
// ============================================================================

/// Reference CLAP Instrument (`ClapPluginKind::Instrument`): stereo sine/saw morph oscillator
/// with MIDI note pitch, AR envelope, and opaque state save/restore.
#[derive(Clone, Debug)]
pub struct ClapSynthOsc {
    id: String,
    phase: f32,
    base_freq_hz: f32,
    gate: bool,
    velocity: f32,
    env: f32,
    sample_rate: f32,
}

impl ClapSynthOsc {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            phase: 0.0,
            base_freq_hz: 440.0,
            gate: false,
            velocity: 0.0,
            env: 0.0,
            sample_rate: SAMPLE_RATE_F32,
        }
    }

    #[inline]
    pub const fn is_gated(&self) -> bool {
        self.gate
    }

    #[inline]
    pub const fn base_freq_hz(&self) -> f32 {
        self.base_freq_hz
    }
}

impl Default for ClapSynthOsc {
    fn default() -> Self {
        Self::new("org.sp16live.ref.synth_osc")
    }
}

impl ClapProcessor for ClapSynthOsc {
    fn plugin_id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> ClapPluginKind {
        ClapPluginKind::Instrument
    }

    fn process(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        remote_controls: &[f32; 6],
    ) {
        // K1: fine pitch multiplier (0.5x..2.0x), K2: sine->saw morph, K3: attack speed,
        // K4: release speed, K5: stereo pan, K6: output level.
        let detune = 2.0_f32.powf((scrub_f32(remote_controls[0]) - 0.5) * 2.0);
        let morph = scrub_f32(remote_controls[1]).clamp(0.0, 1.0);
        let atk_step = 0.002 + (1.0 - scrub_f32(remote_controls[2]).clamp(0.0, 1.0)) * 0.08;
        let rel_step = 0.0005 + (1.0 - scrub_f32(remote_controls[3]).clamp(0.0, 1.0)) * 0.02;
        let pan = scrub_f32(remote_controls[4]).clamp(0.0, 1.0);
        let level = scrub_f32(remote_controls[5]).clamp(0.0, 1.0);
        let (gl, gr) = equal_power_gains(pan);

        let freq = (self.base_freq_hz * detune).clamp(20.0, 16_000.0);
        let phase_inc = freq / self.sample_rate;

        for i in 0..BLOCK_FRAMES {
            if self.gate {
                self.env = (self.env + atk_step).min(self.velocity);
            } else {
                self.env = (self.env - rel_step).max(0.0);
            }
            if self.env <= 1e-6 {
                continue;
            }
            let sine = (self.phase * TAU).sin();
            let saw = 2.0 * self.phase - 1.0;
            let osc = sine * (1.0 - morph) + saw * morph;
            let s = scrub_f32(osc * self.env * level);
            left[i] = scrub_f32(left[i] + s * gl);
            right[i] = scrub_f32(right[i] + s * gr);

            self.phase += phase_inc;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            }
        }
    }

    fn note_on(&mut self, note: u8, velocity: f32) {
        let semitones = f32::from(note) - 69.0;
        self.base_freq_hz = (440.0 * 2.0_f32.powf(semitones / 12.0)).clamp(20.0, 16_000.0);
        self.velocity = scrub_f32(velocity).clamp(0.0, 1.0);
        self.gate = self.velocity > 0.0;
    }

    fn note_off(&mut self, _note: u8) {
        self.gate = false;
    }

    fn has_active_tail(&self) -> bool {
        self.gate || self.env > 1e-6
    }

    fn reset(&mut self) {
        self.phase = 0.0;
        self.gate = false;
        self.env = 0.0;
    }

    fn save_state(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"CSYN");
        out.extend_from_slice(&self.base_freq_hz.to_le_bytes());
        out.extend_from_slice(&self.phase.to_le_bytes());
        out.extend_from_slice(&self.velocity.to_le_bytes());
        out.push(u8::from(self.gate));
    }

    fn load_state(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() < 17 || &bytes[0..4] != b"CSYN" {
            return false;
        }
        let freq = f32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let phase = f32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let vel = f32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        self.base_freq_hz = scrub_f32(freq).clamp(20.0, 16_000.0);
        self.phase = scrub_f32(phase).clamp(0.0, 0.9999);
        self.velocity = scrub_f32(vel).clamp(0.0, 1.0);
        self.gate = bytes[16] != 0;
        true
    }
}

/// Reference CLAP Effect (`ClapPluginKind::Effect`): stereo gain/pan/mix processor with
/// opaque state persistence.
#[derive(Clone, Debug)]
pub struct ClapGainFx {
    id: String,
    trim_gain: f32,
}

impl ClapGainFx {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            trim_gain: 1.0,
        }
    }

    #[inline]
    pub fn set_trim_gain(&mut self, gain: f32) {
        self.trim_gain = scrub_f32(gain).clamp(0.0, 4.0);
    }

    #[inline]
    pub const fn trim_gain(&self) -> f32 {
        self.trim_gain
    }
}

impl Default for ClapGainFx {
    fn default() -> Self {
        Self::new("org.sp16live.ref.gain_fx")
    }
}

impl ClapProcessor for ClapGainFx {
    fn plugin_id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> ClapPluginKind {
        ClapPluginKind::Effect
    }

    fn process(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        remote_controls: &[f32; 6],
    ) {
        // K1: gain (0.0..=2.0), K2: pan (0..1), K6: wet mix.
        let gain = scrub_f32(remote_controls[0]).clamp(0.0, 1.0) * 2.0 * self.trim_gain;
        let pan = scrub_f32(remote_controls[1]).clamp(0.0, 1.0);
        let wet = scrub_f32(remote_controls[5]).clamp(0.0, 1.0);
        let dry = 1.0 - wet;
        let (pl, pr) = equal_power_gains(pan);
        let gl = gain * pl * core::f32::consts::SQRT_2;
        let gr = gain * pr * core::f32::consts::SQRT_2;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);
            left[i] = scrub_f32(dl * dry + (dl * gl) * wet);
            right[i] = scrub_f32(dr * dry + (dr * gr) * wet);
        }
    }

    fn save_state(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"CGFX");
        out.extend_from_slice(&self.trim_gain.to_le_bytes());
    }

    fn load_state(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() < 8 || &bytes[0..4] != b"CGFX" {
            return false;
        }
        let g = f32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        self.trim_gain = scrub_f32(g).clamp(0.0, 4.0);
        true
    }
}

/// Deterministic fault injection modes for [`ClapFaultyPlugin`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ClapFaultMode {
    Clean,
    EmitNanEveryBlock,
    EmitInfEveryBlock,
    BlockOverrunUs(u64),
}

/// Deterministic fault-simulating CLAP Effect for verifying `TM-V3-10` auto-bypass & quarantine.
#[derive(Clone, Debug)]
pub struct ClapFaultyPlugin {
    id: String,
    mode: ClapFaultMode,
    calls: u64,
}

impl ClapFaultyPlugin {
    pub fn new(id: impl Into<String>, mode: ClapFaultMode) -> Self {
        Self {
            id: id.into(),
            mode,
            calls: 0,
        }
    }

    #[inline]
    pub const fn mode(&self) -> ClapFaultMode {
        self.mode
    }

    #[inline]
    pub fn set_mode(&mut self, mode: ClapFaultMode) {
        self.mode = mode;
    }

    #[inline]
    pub const fn call_count(&self) -> u64 {
        self.calls
    }
}

impl ClapProcessor for ClapFaultyPlugin {
    fn plugin_id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> ClapPluginKind {
        ClapPluginKind::Effect
    }

    fn process(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        _remote_controls: &[f32; 6],
    ) {
        self.calls = self.calls.saturating_add(1);
        match self.mode {
            ClapFaultMode::Clean | ClapFaultMode::BlockOverrunUs(_) => {
                // Mild deterministic 0.5x scaling so wet differs observably from dry fallback.
                for i in 0..BLOCK_FRAMES {
                    left[i] = scrub_f32(left[i]) * 0.5;
                    right[i] = scrub_f32(right[i]) * 0.5;
                }
            }
            ClapFaultMode::EmitNanEveryBlock => {
                left[0] = f32::NAN;
                right[0] = f32::from_bits(0x7FC0_0001);
            }
            ClapFaultMode::EmitInfEveryBlock => {
                left[0] = f32::INFINITY;
                right[0] = f32::NEG_INFINITY;
            }
        }
    }

    fn simulated_block_us(&self) -> Option<u64> {
        match self.mode {
            ClapFaultMode::BlockOverrunUs(us) => Some(us),
            _ => None,
        }
    }
}

// ============================================================================
// Disjoint Per-Rack & Global Bus Lock-Free CLAP Host Pool (`0` Global Spinlock!)
// ============================================================================

/// Maximum simultaneously hosted live CLAP plugin instances (Instruments + FX) inside `AudioEngine`.
pub const MAX_CLAP_SLOTS: usize = 32;

const GLOBAL_BUS_CLAP_SLOTS: usize = 10; // Send A (0..3) + Send B (3..6) + Master (6..10)
const RACK_KEY_EMPTY: u16 = 0xFFFF;

/// Binding address of a hosted [`ClapSlotRuntime`] inside [`ClapHostPool`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ClapSlotBinding {
    TrackInstrument {
        rack: sp16_core::RackId,
        track: sp16_core::TrackId,
    },
    Fx(sp16_core::FxSlotTarget),
}

#[inline]
const fn encode_rack_local_key(binding: ClapSlotBinding) -> Option<(usize, u16)> {
    match binding {
        ClapSlotBinding::TrackInstrument { rack, track } => {
            Some((rack.index(), (1u16 << 8) | (track.get() as u16)))
        }
        ClapSlotBinding::Fx(sp16_core::FxSlotTarget::Track { rack, track, slot }) => Some((
            rack.index(),
            (2u16 << 8) | ((track.get() as u16) << 2) | ((slot.get() as u16) & 0x3),
        )),
        ClapSlotBinding::Fx(sp16_core::FxSlotTarget::RackBus { rack, slot }) => {
            Some((rack.index(), (3u16 << 8) | ((slot.get() as u16) & 0x3)))
        }
        ClapSlotBinding::Fx(sp16_core::FxSlotTarget::SendBus { .. })
        | ClapSlotBinding::Fx(sp16_core::FxSlotTarget::Master { .. }) => None,
    }
}

#[inline]
const fn global_bus_slot_index(binding: ClapSlotBinding) -> Option<usize> {
    match binding {
        ClapSlotBinding::Fx(sp16_core::FxSlotTarget::SendBus { bus, slot }) => {
            let b = bus.get() as usize;
            let s = slot.get() as usize;
            if b < 2 && s < 3 {
                Some(b * 3 + s)
            } else {
                None
            }
        }
        ClapSlotBinding::Fx(sp16_core::FxSlotTarget::Master { slot }) => {
            let s = slot.get() as usize;
            if s < 4 {
                Some(6 + s)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Strictly rack-local CLAP bank ensuring Core 3 and Core 1 `ForkJoin` workers processing
/// disjoint racks NEVER contend on any shared spinlock or binding array!
struct RackClapBank {
    active_count: std::sync::atomic::AtomicUsize,
    inst_mask: std::sync::atomic::AtomicU16,
    track_fx_mask: [std::sync::atomic::AtomicU8; sp16_core::TRACK_COUNT],
    rack_fx_mask: std::sync::atomic::AtomicU8,
    slot_keys: [std::sync::atomic::AtomicU16; MAX_CLAP_SLOTS],
    slots: Box<[crate::rack_cell::RackCell<Option<ClapSlotRuntime>>]>,
}

impl RackClapBank {
    fn new() -> Self {
        let mut slots = Vec::with_capacity(MAX_CLAP_SLOTS);
        for _ in 0..MAX_CLAP_SLOTS {
            slots.push(crate::rack_cell::RackCell::new(None));
        }
        Self {
            active_count: std::sync::atomic::AtomicUsize::new(0),
            inst_mask: std::sync::atomic::AtomicU16::new(0),
            track_fx_mask: core::array::from_fn(|_| std::sync::atomic::AtomicU8::new(0)),
            rack_fx_mask: std::sync::atomic::AtomicU8::new(0),
            slot_keys: core::array::from_fn(|_| std::sync::atomic::AtomicU16::new(RACK_KEY_EMPTY)),
            slots: slots.into_boxed_slice(),
        }
    }

    #[inline]
    fn has_binding_fast(&self, binding: ClapSlotBinding) -> bool {
        use std::sync::atomic::Ordering;
        if self.active_count.load(Ordering::Acquire) == 0 {
            return false;
        }
        match binding {
            ClapSlotBinding::TrackInstrument { track, .. } => {
                (self.inst_mask.load(Ordering::Acquire) & (1u16 << track.index())) != 0
            }
            ClapSlotBinding::Fx(sp16_core::FxSlotTarget::Track { track, slot, .. }) => {
                (self.track_fx_mask[track.index()].load(Ordering::Acquire) & (1u8 << slot.get()))
                    != 0
            }
            ClapSlotBinding::Fx(sp16_core::FxSlotTarget::RackBus { slot, .. }) => {
                (self.rack_fx_mask.load(Ordering::Acquire) & (1u8 << slot.get())) != 0
            }
            _ => false,
        }
    }

    #[inline]
    fn set_mask_bit(&self, binding: ClapSlotBinding, present: bool) {
        use std::sync::atomic::Ordering;
        match binding {
            ClapSlotBinding::TrackInstrument { track, .. } => {
                let bit = 1u16 << track.index();
                if present {
                    self.inst_mask.fetch_or(bit, Ordering::Release);
                } else {
                    self.inst_mask.fetch_and(!bit, Ordering::Release);
                }
            }
            ClapSlotBinding::Fx(sp16_core::FxSlotTarget::Track { track, slot, .. }) => {
                let bit = 1u8 << slot.get();
                if present {
                    self.track_fx_mask[track.index()].fetch_or(bit, Ordering::Release);
                } else {
                    self.track_fx_mask[track.index()].fetch_and(!bit, Ordering::Release);
                }
            }
            ClapSlotBinding::Fx(sp16_core::FxSlotTarget::RackBus { slot, .. }) => {
                let bit = 1u8 << slot.get();
                if present {
                    self.rack_fx_mask.fetch_or(bit, Ordering::Release);
                } else {
                    self.rack_fx_mask.fetch_and(!bit, Ordering::Release);
                }
            }
            _ => {}
        }
    }

    #[inline]
    fn find_key(&self, key: u16) -> Option<usize> {
        use std::sync::atomic::Ordering;
        for (i, k) in self.slot_keys.iter().enumerate() {
            if k.load(Ordering::Acquire) == key {
                return Some(i);
            }
        }
        None
    }
}

/// Pre-allocated lock-free pool of up to [`MAX_CLAP_SLOTS`] live CLAP plugin instances
/// partitioned into **16 disjoint per-rack banks + a direct-indexed Send/Master bus bank**
/// (zero global spinlock contention between Core 3 and Core 1, O(1) bitmask skip, 0 RT allocs!).
pub struct ClapHostPool {
    rack_banks: Box<[RackClapBank]>,
    bus_slots: Box<[crate::rack_cell::RackCell<Option<ClapSlotRuntime>>]>,
    bus_active_mask: std::sync::atomic::AtomicU16,
    active_count: std::sync::atomic::AtomicUsize,
}

impl ClapHostPool {
    pub fn new() -> Self {
        let mut rack_banks = Vec::with_capacity(sp16_core::RACK_COUNT);
        for _ in 0..sp16_core::RACK_COUNT {
            rack_banks.push(RackClapBank::new());
        }
        let mut bus_slots = Vec::with_capacity(GLOBAL_BUS_CLAP_SLOTS);
        for _ in 0..GLOBAL_BUS_CLAP_SLOTS {
            bus_slots.push(crate::rack_cell::RackCell::new(None));
        }
        Self {
            rack_banks: rack_banks.into_boxed_slice(),
            bus_slots: bus_slots.into_boxed_slice(),
            bus_active_mask: std::sync::atomic::AtomicU16::new(0),
            active_count: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[inline]
    pub const fn capacity(&self) -> usize {
        MAX_CLAP_SLOTS
    }

    #[inline]
    pub fn active_count(&self) -> usize {
        self.active_count.load(std::sync::atomic::Ordering::Acquire)
    }

    #[inline]
    pub fn rack_active_count(&self, rack: sp16_core::RackId) -> usize {
        self.rack_banks[rack.index()]
            .active_count
            .load(std::sync::atomic::Ordering::Acquire)
    }

    #[inline]
    pub fn find_binding(&self, binding: ClapSlotBinding) -> Option<usize> {
        if let Some((r, key)) = encode_rack_local_key(binding) {
            let bank = &self.rack_banks[r];
            if !bank.has_binding_fast(binding) {
                return None;
            }
            return bank.find_key(key);
        }
        let b_idx = global_bus_slot_index(binding)?;
        let mask = self
            .bus_active_mask
            .load(std::sync::atomic::Ordering::Acquire);
        if (mask & (1u16 << b_idx)) != 0 {
            Some(b_idx)
        } else {
            None
        }
    }

    /// Install or replace a [`ClapSlotRuntime`] at `binding`, returning any displaced
    /// old `ClapSlotRuntime` so callers can push it to `AudioEngine::retired_ring` instead of
    /// dropping it on Core 3!
    #[allow(clippy::result_large_err)]
    pub fn insert_replacing(
        &self,
        binding: ClapSlotBinding,
        runtime: ClapSlotRuntime,
    ) -> Result<(usize, Option<ClapSlotRuntime>), ClapSlotRuntime> {
        use std::sync::atomic::Ordering;

        if let Some((r, key)) = encode_rack_local_key(binding) {
            let bank = &self.rack_banks[r];
            if let Some(existing_idx) = bank.find_key(key) {
                let Some(mut guard) = bank.slots[existing_idx].borrow_mut_lockfree() else {
                    return Err(runtime);
                };
                let old = guard.replace(runtime);
                return Ok((existing_idx, old));
            }
            if self.active_count.load(Ordering::Acquire) >= MAX_CLAP_SLOTS {
                return Err(runtime);
            }
            for i in 0..MAX_CLAP_SLOTS {
                if bank.slot_keys[i].load(Ordering::Acquire) == RACK_KEY_EMPTY {
                    if let Some(mut guard) = bank.slots[i].borrow_mut_lockfree() {
                        *guard = Some(runtime);
                        bank.slot_keys[i].store(key, Ordering::Release);
                        bank.set_mask_bit(binding, true);
                        bank.active_count.fetch_add(1, Ordering::AcqRel);
                        self.active_count.fetch_add(1, Ordering::AcqRel);
                        return Ok((i, None));
                    }
                    return Err(runtime);
                }
            }
            return Err(runtime);
        }

        let Some(b_idx) = global_bus_slot_index(binding) else {
            return Err(runtime);
        };
        let mask = self.bus_active_mask.load(Ordering::Acquire);
        let replacing = (mask & (1u16 << b_idx)) != 0;
        if !replacing && self.active_count.load(Ordering::Acquire) >= MAX_CLAP_SLOTS {
            return Err(runtime);
        }
        let Some(mut bus_guard) = self.bus_slots[b_idx].borrow_mut_lockfree() else {
            return Err(runtime);
        };
        let old = bus_guard.replace(runtime);
        if !replacing {
            self.bus_active_mask
                .fetch_or(1u16 << b_idx, Ordering::Release);
            self.active_count.fetch_add(1, Ordering::AcqRel);
        }
        Ok((b_idx, old))
    }

    /// Install or replace a [`ClapSlotRuntime`] at `binding` (off-RT).
    /// Returns the bank-local slot index or `None` if global pool capacity (`MAX_CLAP_SLOTS`) is full.
    pub fn insert(&self, binding: ClapSlotBinding, runtime: ClapSlotRuntime) -> Option<usize> {
        self.insert_replacing(binding, runtime)
            .ok()
            .map(|(idx, _old)| idx)
    }

    /// Remove and return the [`ClapSlotRuntime`] bound at `binding` (off-RT or zero-drop RT).
    pub fn remove(&self, binding: ClapSlotBinding) -> Option<ClapSlotRuntime> {
        use std::sync::atomic::Ordering;

        if let Some((r, key)) = encode_rack_local_key(binding) {
            let bank = &self.rack_banks[r];
            let idx = bank.find_key(key)?;
            let mut guard = bank.slots[idx].borrow_mut_lockfree()?;
            bank.set_mask_bit(binding, false);
            bank.slot_keys[idx].store(RACK_KEY_EMPTY, Ordering::Release);
            bank.active_count.fetch_sub(1, Ordering::AcqRel);
            self.active_count.fetch_sub(1, Ordering::AcqRel);
            return guard.take();
        }

        let b_idx = global_bus_slot_index(binding)?;
        let bit = 1u16 << b_idx;
        if (self.bus_active_mask.load(Ordering::Acquire) & bit) == 0 {
            return None;
        }
        let mut guard = self.bus_slots[b_idx].borrow_mut_lockfree()?;
        self.bus_active_mask.fetch_and(!bit, Ordering::Release);
        self.active_count.fetch_sub(1, Ordering::AcqRel);
        guard.take()
    }

    /// Lock-free per-slot access strictly partitioned by rack/bus:
    /// - O(1) atomic bitmask fast-skip (`0` cell touches when empty!)
    /// - Zero global spinlock contention across Core 3 and Core 1 disjoint racks!
    pub fn with_slot_lockfree<R>(
        &self,
        binding: ClapSlotBinding,
        f: impl FnOnce(&mut ClapSlotRuntime) -> R,
    ) -> Option<R> {
        use std::sync::atomic::Ordering;

        if let Some((r, key)) = encode_rack_local_key(binding) {
            let bank = &self.rack_banks[r];
            if !bank.has_binding_fast(binding) {
                return None;
            }
            let idx = bank.find_key(key)?;
            let mut guard = bank.slots[idx].borrow_mut_lockfree()?;
            return guard.as_mut().map(f);
        }

        let b_idx = global_bus_slot_index(binding)?;
        if (self.bus_active_mask.load(Ordering::Acquire) & (1u16 << b_idx)) == 0 {
            return None;
        }
        let mut guard = self.bus_slots[b_idx].borrow_mut_lockfree()?;
        guard.as_mut().map(f)
    }

    /// Update one remote-control knob (`0..6`) lock-free on the RT thread (zero alloc).
    #[inline]
    pub fn set_param(&self, binding: ClapSlotBinding, knob: u8, value: f32) -> bool {
        self.with_slot_lockfree(binding, |rt| {
            rt.set_remote_control(usize::from(knob), value)
        })
        .unwrap_or(false)
    }

    /// Update all 6 remote-control knobs lock-free on the RT thread (zero alloc).
    #[inline]
    pub fn set_params(&self, binding: ClapSlotBinding, values: [f32; 6]) -> bool {
        self.with_slot_lockfree(binding, |rt| rt.set_remote_controls(values))
            .is_some()
    }

    /// Toggle bypass lock-free on the RT thread (zero alloc).
    #[inline]
    pub fn set_bypass(&self, binding: ClapSlotBinding, bypassed: bool) -> bool {
        self.with_slot_lockfree(binding, |rt| rt.set_bypass(bypassed))
            .is_some()
    }

    /// Returns `true` iff NO hosted CLAP Instrument or FX on `rack` currently has an active
    /// ringing tail or sustaining note (used by Muted-Rack Zero-Cost Gate `INV-V3-02`).
    pub fn all_rack_tails_sleeping(&self, rack: sp16_core::RackId) -> bool {
        use std::sync::atomic::Ordering;
        let bank = &self.rack_banks[rack.index()];
        if bank.active_count.load(Ordering::Acquire) == 0 {
            return true;
        }
        for i in 0..MAX_CLAP_SLOTS {
            if bank.slot_keys[i].load(Ordering::Acquire) != RACK_KEY_EMPTY {
                let Some(guard) = bank.slots[i].borrow_mut_lockfree() else {
                    return false;
                };
                if let Some(rt) = guard.as_ref() {
                    if rt.has_active_tail() {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Returns `true` iff NO hosted CLAP Instrument or Track FX on `(rack, track)` currently has
    /// an active ringing tail or sustaining note (used by 2D Idle-Sleep).
    pub fn all_track_tails_sleeping(
        &self,
        rack: sp16_core::RackId,
        track: sp16_core::TrackId,
    ) -> bool {
        use std::sync::atomic::Ordering;
        let bank = &self.rack_banks[rack.index()];
        if bank.active_count.load(Ordering::Acquire) == 0 {
            return true;
        }
        let t = track.index();
        let has_inst = (bank.inst_mask.load(Ordering::Acquire) & (1u16 << t)) != 0;
        let fx_mask = bank.track_fx_mask[t].load(Ordering::Acquire);
        if !has_inst && fx_mask == 0 {
            return true;
        }
        if has_inst {
            let key = (1u16 << 8) | u16::from(track.get());
            if let Some(idx) = bank.find_key(key) {
                let Some(guard) = bank.slots[idx].borrow_mut_lockfree() else {
                    return false;
                };
                if let Some(rt) = guard.as_ref() {
                    if rt.has_active_tail() {
                        return false;
                    }
                }
            }
        }
        if fx_mask != 0 {
            for s in 0..3u8 {
                if (fx_mask & (1u8 << s)) != 0 {
                    let key = (2u16 << 8) | (u16::from(track.get()) << 2) | u16::from(s & 0x3);
                    if let Some(idx) = bank.find_key(key) {
                        let Some(guard) = bank.slots[idx].borrow_mut_lockfree() else {
                            return false;
                        };
                        if let Some(rt) = guard.as_ref() {
                            if rt.has_active_tail() {
                                return false;
                            }
                        }
                    }
                }
            }
        }
        true
    }

    /// Pump pending `on_main_thread()` callbacks across all active hosted CLAP instances
    /// (call periodically from Core 0 main/UI thread, NEVER from Core 3!).
    pub fn pump_all_main_thread_callbacks(&self) -> usize {
        use std::sync::atomic::Ordering;
        if self.active_count() == 0 {
            return 0;
        }
        let mut pumped = 0usize;
        for bank in self.rack_banks.iter() {
            if bank.active_count.load(Ordering::Acquire) == 0 {
                continue;
            }
            for i in 0..MAX_CLAP_SLOTS {
                if bank.slot_keys[i].load(Ordering::Acquire) != RACK_KEY_EMPTY {
                    if let Some(mut guard) = bank.slots[i].try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            if rt.pump_main_thread_callbacks() {
                                pumped += 1;
                            }
                        }
                    }
                }
            }
        }
        let bmask = self.bus_active_mask.load(Ordering::Acquire);
        if bmask != 0 {
            for i in 0..GLOBAL_BUS_CLAP_SLOTS {
                if (bmask & (1u16 << i)) != 0 {
                    if let Some(mut guard) = self.bus_slots[i].try_borrow_mut() {
                        if let Some(rt) = guard.as_mut() {
                            if rt.pump_main_thread_callbacks() {
                                pumped += 1;
                            }
                        }
                    }
                }
            }
        }
        pumped
    }

    /// Reset all active CLAP instances (zero alloc).
    pub fn reset_all(&self) {
        use std::sync::atomic::Ordering;
        for bank in self.rack_banks.iter() {
            if bank.active_count.load(Ordering::Acquire) == 0 {
                continue;
            }
            for i in 0..MAX_CLAP_SLOTS {
                if bank.slot_keys[i].load(Ordering::Acquire) != RACK_KEY_EMPTY {
                    if let Some(mut guard) = bank.slots[i].borrow_mut_lockfree() {
                        if let Some(rt) = guard.as_mut() {
                            rt.reset();
                        }
                    }
                }
            }
        }
        let bmask = self.bus_active_mask.load(Ordering::Acquire);
        if bmask != 0 {
            for i in 0..GLOBAL_BUS_CLAP_SLOTS {
                if (bmask & (1u16 << i)) != 0 {
                    if let Some(mut guard) = self.bus_slots[i].borrow_mut_lockfree() {
                        if let Some(rt) = guard.as_mut() {
                            rt.reset();
                        }
                    }
                }
            }
        }
    }

    /// Move all faulted/quarantined CLAP processors out of live slots into `ledger`'s
    /// immortal `ManuallyDrop` store (off-RT), leaving their slots safely auto-bypassed.
    pub fn sweep_quarantined(
        &self,
        ledger: &mut ClapQuarantineLedger,
        budget: &MemoryBudget,
        default_footprint_bytes: usize,
    ) -> usize {
        use std::sync::atomic::Ordering;
        let mut moved = 0usize;
        for bank in self.rack_banks.iter() {
            if bank.active_count.load(Ordering::Acquire) == 0 {
                continue;
            }
            for i in 0..MAX_CLAP_SLOTS {
                if bank.slot_keys[i].load(Ordering::Acquire) != RACK_KEY_EMPTY {
                    if let Some(mut guard) = bank.slots[i].borrow_mut_lockfree() {
                        if let Some(rt) = guard.as_mut() {
                            let actual_footprint = rt.footprint_bytes();
                            let footprint_bytes = if actual_footprint > 0 {
                                actual_footprint.max(64 * 1024)
                            } else {
                                default_footprint_bytes
                            };
                            if rt.is_quarantined()
                                && !rt.is_missing()
                                && matches!(
                                    rt.transfer_to_quarantine(ledger, budget, footprint_bytes),
                                    Ok(true)
                                )
                            {
                                moved += 1;
                            }
                        }
                    }
                }
            }
        }
        let bmask = self.bus_active_mask.load(Ordering::Acquire);
        if bmask != 0 {
            for i in 0..GLOBAL_BUS_CLAP_SLOTS {
                if (bmask & (1u16 << i)) != 0 {
                    if let Some(mut guard) = self.bus_slots[i].borrow_mut_lockfree() {
                        if let Some(rt) = guard.as_mut() {
                            let actual_footprint = rt.footprint_bytes();
                            let footprint_bytes = if actual_footprint > 0 {
                                actual_footprint.max(64 * 1024)
                            } else {
                                default_footprint_bytes
                            };
                            if rt.is_quarantined()
                                && !rt.is_missing()
                                && matches!(
                                    rt.transfer_to_quarantine(ledger, budget, footprint_bytes),
                                    Ok(true)
                                )
                            {
                                moved += 1;
                            }
                        }
                    }
                }
            }
        }
        moved
    }
}

impl Default for ClapHostPool {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod convergence_c19_clap_tests {
    use super::*;
    use sp16_core::budget::CLAP_POOL_MAX_BYTES;
    use sp16_core::{BudgetError, BudgetPool, MemoryBudget};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    /// Processor tracking `on_quarantined()` call count and whether it was ever dropped.
    struct TransferTrackingProcessor {
        id: String,
        quarantined_calls: Arc<AtomicUsize>,
        dropped: Arc<AtomicBool>,
    }

    impl TransferTrackingProcessor {
        fn new(
            id: impl Into<String>,
            quarantined_calls: Arc<AtomicUsize>,
            dropped: Arc<AtomicBool>,
        ) -> Self {
            Self {
                id: id.into(),
                quarantined_calls,
                dropped,
            }
        }
    }

    impl ClapProcessor for TransferTrackingProcessor {
        fn plugin_id(&self) -> &str {
            &self.id
        }

        fn kind(&self) -> ClapPluginKind {
            ClapPluginKind::Effect
        }

        fn process(
            &mut self,
            _left: &mut [f32; BLOCK_FRAMES],
            _right: &mut [f32; BLOCK_FRAMES],
            _remote_controls: &[f32; 6],
        ) {
        }

        fn on_quarantined(&mut self) {
            self.quarantined_calls.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Drop for TransferTrackingProcessor {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    /// Drop-tracking processor proving a budget-failed quarantine never drops the handle.
    struct BudgetFailureDropTracker {
        quarantined_called: Arc<AtomicBool>,
        dropped: Arc<AtomicBool>,
    }

    impl ClapProcessor for BudgetFailureDropTracker {
        fn plugin_id(&self) -> &str {
            "org.test.fail"
        }

        fn kind(&self) -> ClapPluginKind {
            ClapPluginKind::Effect
        }

        fn process(
            &mut self,
            _left: &mut [f32; BLOCK_FRAMES],
            _right: &mut [f32; BLOCK_FRAMES],
            _remote_controls: &[f32; 6],
        ) {
        }

        fn on_quarantined(&mut self) {
            self.quarantined_called.store(true, Ordering::SeqCst);
        }
    }

    impl Drop for BudgetFailureDropTracker {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    struct QuarantineReentryTracker {
        reset_calls: Arc<AtomicUsize>,
        save_calls: Arc<AtomicUsize>,
        load_calls: Arc<AtomicUsize>,
    }

    impl ClapProcessor for QuarantineReentryTracker {
        fn plugin_id(&self) -> &str {
            "org.test.reentry"
        }

        fn kind(&self) -> ClapPluginKind {
            ClapPluginKind::Effect
        }

        fn process(
            &mut self,
            _left: &mut [f32; BLOCK_FRAMES],
            _right: &mut [f32; BLOCK_FRAMES],
            _remote_controls: &[f32; 6],
        ) {
        }

        fn reset(&mut self) {
            self.reset_calls.fetch_add(1, Ordering::SeqCst);
        }

        fn save_state(&self, out: &mut Vec<u8>) {
            self.save_calls.fetch_add(1, Ordering::SeqCst);
            out.extend_from_slice(b"BAD");
        }

        fn load_state(&mut self, bytes: &[u8]) -> bool {
            self.load_calls.fetch_add(1, Ordering::SeqCst);
            bytes == b"PRE"
        }
    }

    #[test]
    fn quarantined_slot_never_reenters_plugin_on_reset_snapshot_or_restore() {
        let reset_calls = Arc::new(AtomicUsize::new(0));
        let save_calls = Arc::new(AtomicUsize::new(0));
        let load_calls = Arc::new(AtomicUsize::new(0));
        let mut slot = ClapSlotRuntime::new(Box::new(QuarantineReentryTracker {
            reset_calls: Arc::clone(&reset_calls),
            save_calls: Arc::clone(&save_calls),
            load_calls: Arc::clone(&load_calls),
        }));
        assert!(slot.restore_state(b"PRE"));
        assert_eq!(load_calls.load(Ordering::SeqCst), 1);

        let mut left = [0.1f32; BLOCK_FRAMES];
        let mut right = [-0.1f32; BLOCK_FRAMES];
        let outcome =
            slot.process_block_with_elapsed_us(&mut left, &mut right, CLAP_SINGLE_BLOCK_TIMEOUT_US);
        assert!(outcome.newly_quarantined);
        assert!(slot.is_quarantined());

        slot.reset();
        let snap = slot.snapshot_state().to_vec();
        let restored = slot.restore_state(b"NEW");
        assert_eq!(snap.as_slice(), &b"PRE"[..]);
        assert!(!restored);
        assert_eq!(slot.state_bytes(), &b"PRE"[..]);
        assert_eq!(reset_calls.load(Ordering::SeqCst), 0);
        assert_eq!(save_calls.load(Ordering::SeqCst), 0);
        assert_eq!(load_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn quarantine_processor_budget_failure_never_drops_and_tracks_entry() {
        let budget = MemoryBudget::new();
        let mut ledger = ClapQuarantineLedger::new();
        let fill = CLAP_POOL_MAX_BYTES - 1024;
        assert!(ledger
            .quarantine_plugin(
                &budget,
                "org.test.fill",
                ClapQuarantineReason::ProbeCrash,
                fill,
            )
            .is_ok());
        let handles_before = ledger.immortal_handle_count();
        let entries_before = ledger.quarantined_count();
        let charged_before = ledger.total_charged_bytes();
        let used_before = budget.used(BudgetPool::Clap);

        let quarantined_called = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicBool::new(false));
        let result = ledger.quarantine_processor(
            &budget,
            "org.test.fail",
            ClapQuarantineReason::ProbeCrash,
            4096,
            Box::new(BudgetFailureDropTracker {
                quarantined_called: Arc::clone(&quarantined_called),
                dropped: Arc::clone(&dropped),
            }),
        );
        assert!(matches!(
            result,
            Err(BudgetError::PoolCeilingExceeded { .. })
        ));
        // The processor is NEVER dropped on budget failure: `on_quarantined()` ran and the
        // `ManuallyDrop` handle was pushed into `immortal_handles` regardless of the error.
        assert!(quarantined_called.load(Ordering::SeqCst));
        assert!(!dropped.load(Ordering::SeqCst));
        assert_eq!(ledger.immortal_handle_count(), handles_before + 1);
        // ...and `entries()` still tracks the quarantined plugin (honest footprint recorded,
        // 0 bytes charged), so the ledger and `immortal_handles` stay in sync.
        assert_eq!(ledger.entries().len(), entries_before + 1);
        assert_eq!(
            ledger.immortal_handle_count() - handles_before,
            ledger.entries().len() - entries_before
        );
        assert!(ledger.is_quarantined("org.test.fail"));
        assert_eq!(
            ledger.entry("org.test.fail").map(|e| e.footprint_bytes),
            Some(4096)
        );
        assert_eq!(
            ledger.entry("org.test.fail").map(|e| e.fault_count),
            Some(1)
        );
        assert_eq!(
            ledger.entry("org.test.fail").map(|e| e.reason),
            Some(ClapQuarantineReason::ProbeCrash)
        );
        assert_eq!(ledger.total_charged_bytes(), charged_before);
        assert_eq!(budget.used(BudgetPool::Clap), used_before);

        // Successful quarantine charges budget AND pushes exactly one immortal handle.
        assert!(ledger
            .quarantine_processor(
                &budget,
                "org.test.ok",
                ClapQuarantineReason::ProbeCrash,
                512,
                Box::new(ClapGainFx::new("org.test.ok")),
            )
            .is_ok());
        assert_eq!(ledger.immortal_handle_count(), handles_before + 2);
        assert_eq!(ledger.quarantined_count(), entries_before + 2);
        assert_eq!(ledger.total_charged_bytes(), charged_before + 512);
        assert_eq!(budget.used(BudgetPool::Clap), used_before + 512);
        assert!(ledger.is_quarantined("org.test.ok"));

        // Dropping the ledger must still never drop the immortal `ManuallyDrop` handle.
        drop(ledger);
        assert!(quarantined_called.load(Ordering::SeqCst));
        assert!(!dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn quarantine_processor_charges_each_live_instance_and_increments_fault_count() {
        let budget = MemoryBudget::new();
        let mut ledger = ClapQuarantineLedger::new();

        assert!(ledger
            .quarantine_processor(
                &budget,
                "org.test.duplicate",
                ClapQuarantineReason::ConsecutiveOverruns { count: 3 },
                1_024,
                Box::new(ClapGainFx::new("org.test.duplicate")),
            )
            .is_ok());
        assert_eq!(ledger.quarantined_count(), 1);
        assert_eq!(ledger.immortal_handle_count(), 1);
        assert_eq!(ledger.total_charged_bytes(), 1_024);
        assert_eq!(budget.used(BudgetPool::Clap), 1_024);

        assert!(ledger
            .quarantine_processor(
                &budget,
                "org.test.duplicate",
                ClapQuarantineReason::NanInfLimit { events: 5 },
                2_048,
                Box::new(ClapGainFx::new("org.test.duplicate")),
            )
            .is_ok());
        assert_eq!(ledger.quarantined_count(), 1);
        assert_eq!(ledger.immortal_handle_count(), 2);
        assert_eq!(ledger.total_charged_bytes(), 3_072);
        assert_eq!(budget.used(BudgetPool::Clap), 3_072);
        let duplicate_entry = ledger.entry("org.test.duplicate");
        assert!(matches!(
            duplicate_entry,
            Some(entry) if entry.footprint_bytes == 3_072 && entry.fault_count == 2
        ));
        assert_eq!(
            duplicate_entry.map(|entry| entry.reason),
            Some(ClapQuarantineReason::NanInfLimit { events: 5 })
        );
    }

    #[test]
    fn quarantine_processor_duplicate_pool_exhaustion_never_drops_and_updates_entry() {
        let budget = MemoryBudget::new();
        let mut ledger = ClapQuarantineLedger::new();
        let fill = CLAP_POOL_MAX_BYTES - 1_024;
        assert!(ledger
            .quarantine_plugin(
                &budget,
                "org.test.fill",
                ClapQuarantineReason::ProbeCrash,
                fill,
            )
            .is_ok());

        let first_calls = Arc::new(AtomicUsize::new(0));
        let first_dropped = Arc::new(AtomicBool::new(false));
        assert!(ledger
            .quarantine_processor(
                &budget,
                "org.test.dup.full",
                ClapQuarantineReason::ProbeCrash,
                512,
                Box::new(TransferTrackingProcessor::new(
                    "org.test.dup.full",
                    Arc::clone(&first_calls),
                    Arc::clone(&first_dropped),
                )),
            )
            .is_ok());
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert!(!first_dropped.load(Ordering::SeqCst));

        let second_calls = Arc::new(AtomicUsize::new(0));
        let second_dropped = Arc::new(AtomicBool::new(false));
        let result = ledger.quarantine_processor(
            &budget,
            "org.test.dup.full",
            ClapQuarantineReason::NanInfLimit { events: 5 },
            2_048,
            Box::new(TransferTrackingProcessor::new(
                "org.test.dup.full",
                Arc::clone(&second_calls),
                Arc::clone(&second_dropped),
            )),
        );
        assert!(matches!(
            result,
            Err(BudgetError::PoolCeilingExceeded {
                pool: BudgetPool::Clap,
                ..
            })
        ));
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);
        assert!(!second_dropped.load(Ordering::SeqCst));
        assert_eq!(ledger.quarantined_count(), 2);
        assert_eq!(ledger.immortal_handle_count(), 2);
        assert_eq!(ledger.total_charged_bytes(), fill + 512);
        assert_eq!(budget.used(BudgetPool::Clap), fill + 512);
        let full_entry = ledger.entry("org.test.dup.full");
        assert!(matches!(
            full_entry,
            Some(entry) if entry.footprint_bytes == 512 && entry.fault_count == 2
        ));
        assert_eq!(
            full_entry.map(|entry| entry.reason),
            Some(ClapQuarantineReason::NanInfLimit { events: 5 })
        );

        drop(ledger);
        assert!(!second_dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn transfer_to_quarantine_notifies_once_and_sets_flags_even_on_budget_failure() {
        let budget = MemoryBudget::new();
        let mut ledger = ClapQuarantineLedger::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicBool::new(false));
        let mut slot = ClapSlotRuntime::new(Box::new(TransferTrackingProcessor::new(
            "org.test.transfer.once",
            Arc::clone(&calls),
            Arc::clone(&dropped),
        )));
        let mut left = [0.25f32; BLOCK_FRAMES];
        let mut right = [-0.25f32; BLOCK_FRAMES];
        let outcome =
            slot.process_block_with_elapsed_us(&mut left, &mut right, CLAP_SINGLE_BLOCK_TIMEOUT_US);
        assert!(outcome.newly_quarantined);
        let calls_before_transfer = calls.load(Ordering::SeqCst);
        assert_eq!(calls_before_transfer, 1);
        assert_eq!(
            slot.transfer_to_quarantine(&mut ledger, &budget, 4_096),
            Ok(true)
        );
        assert_eq!(calls.load(Ordering::SeqCst), calls_before_transfer + 1);
        assert!(!dropped.load(Ordering::SeqCst));
        assert!(slot.is_missing());
        assert!(slot.is_quarantined());
        assert!(slot.is_auto_bypassed());

        let full_budget = MemoryBudget::new();
        let mut full_ledger = ClapQuarantineLedger::new();
        assert!(full_ledger
            .quarantine_plugin(
                &full_budget,
                "org.test.full",
                ClapQuarantineReason::ProbeCrash,
                CLAP_POOL_MAX_BYTES,
            )
            .is_ok());
        let fail_calls = Arc::new(AtomicUsize::new(0));
        let fail_dropped = Arc::new(AtomicBool::new(false));
        let mut fail_slot = ClapSlotRuntime::new(Box::new(TransferTrackingProcessor::new(
            "org.test.transfer.fail",
            Arc::clone(&fail_calls),
            Arc::clone(&fail_dropped),
        )));
        let fail_outcome = fail_slot.process_block_with_elapsed_us(
            &mut left,
            &mut right,
            CLAP_SINGLE_BLOCK_TIMEOUT_US,
        );
        assert!(fail_outcome.newly_quarantined);
        let fail_calls_before_transfer = fail_calls.load(Ordering::SeqCst);
        assert_eq!(fail_calls_before_transfer, 1);
        let transfer_result =
            fail_slot.transfer_to_quarantine(&mut full_ledger, &full_budget, 4_096);
        assert!(matches!(
            transfer_result,
            Err(BudgetError::PoolCeilingExceeded {
                pool: BudgetPool::Clap,
                ..
            })
        ));
        assert_eq!(
            fail_calls.load(Ordering::SeqCst),
            fail_calls_before_transfer + 1
        );
        assert!(!fail_dropped.load(Ordering::SeqCst));
        assert!(fail_slot.is_missing());
        assert!(fail_slot.is_quarantined());
        assert!(fail_slot.is_auto_bypassed());
        assert!(full_ledger.is_quarantined("org.test.transfer.fail"));
        assert_eq!(full_ledger.immortal_handle_count(), 1);
        assert_eq!(full_ledger.total_charged_bytes(), CLAP_POOL_MAX_BYTES);
        assert_eq!(full_budget.used(BudgetPool::Clap), CLAP_POOL_MAX_BYTES);
    }

    fn build_spoofed_dynamic_elf(dynamic_exports: &[&str]) -> Vec<u8> {
        let mut elf = build_test_clap_elf(
            ELF_CLASS_32,
            ET_DYN,
            EM_ARM,
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
            &["clap_entry"],
        );

        let mut dynstr = vec![0u8];
        let mut name_offsets = Vec::with_capacity(dynamic_exports.len());
        for sym in dynamic_exports {
            name_offsets.push(dynstr.len() as u32);
            dynstr.extend_from_slice(sym.as_bytes());
            dynstr.push(0);
        }
        while dynstr.len() % 4 != 0 {
            dynstr.push(0);
        }

        let mut dynsym = vec![0u8; ELF32_SYM_SIZE];
        for (idx, &name_off) in name_offsets.iter().enumerate() {
            let mut entry = [0u8; ELF32_SYM_SIZE];
            entry[0..4].copy_from_slice(&name_off.to_le_bytes());
            entry[4..8].copy_from_slice(&(0x2000u32.wrapping_add((idx as u32) * 16)).to_le_bytes());
            entry[8..12].copy_from_slice(&64u32.to_le_bytes());
            entry[12] = (STB_GLOBAL << 4) | 1;
            entry[14..16].copy_from_slice(&1u16.to_le_bytes());
            dynsym.extend_from_slice(&entry);
        }

        let sym_count = dynamic_exports.len().saturating_add(1) as u32;
        let mut hash = Vec::new();
        hash.extend_from_slice(&1u32.to_le_bytes());
        hash.extend_from_slice(&sym_count.to_le_bytes());
        hash.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..sym_count {
            hash.extend_from_slice(&0u32.to_le_bytes());
        }

        let dynstr_off = elf.len();
        elf.extend_from_slice(&dynstr);
        let dynsym_off = elf.len();
        elf.extend_from_slice(&dynsym);
        let hash_off = elf.len();
        elf.extend_from_slice(&hash);
        let dynamic_off = elf.len();
        for (tag, val) in [
            (DT_HASH, hash_off as u32),
            (DT_STRTAB, dynstr_off as u32),
            (DT_SYMTAB, dynsym_off as u32),
            (DT_SYMENT, ELF32_SYM_SIZE as u32),
            (DT_NULL, 0),
        ] {
            elf.extend_from_slice(&tag.to_le_bytes());
            elf.extend_from_slice(&val.to_le_bytes());
        }
        let dynamic_size = 5 * 8usize;
        let phdr_off = elf.len();
        let final_len = phdr_off + 2 * ELF32_PHDR_SIZE;

        let mut load = [0u8; ELF32_PHDR_SIZE];
        load[0..4].copy_from_slice(&PT_LOAD.to_le_bytes());
        load[4..8].copy_from_slice(&0u32.to_le_bytes());
        load[8..12].copy_from_slice(&0u32.to_le_bytes());
        load[12..16].copy_from_slice(&0u32.to_le_bytes());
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

        if elf.len() >= 52 {
            elf[28..32].copy_from_slice(&(phdr_off as u32).to_le_bytes());
            elf[44..46].copy_from_slice(&2u16.to_le_bytes());
        }
        elf
    }

    #[test]
    fn validate_rejects_forbidden_export_hidden_from_sections_via_pt_dynamic() {
        let clean = build_spoofed_dynamic_elf(&["clap_entry"]);
        assert!(validate_armhf_clap_elf(&clean).is_ok());

        for forbidden in ["malloc", "dlopen"] {
            let spoofed = build_spoofed_dynamic_elf(&["clap_entry", forbidden]);
            assert_eq!(
                validate_armhf_clap_elf(&spoofed),
                Err(ClapPreflightError::ForbiddenExportSymbol)
            );
        }
    }

    #[derive(Copy, Clone)]
    struct DynamicRegionLayout {
        dynstr_off: usize,
        dynsym_off: usize,
        hash_off: usize,
        gnu_hash_off: usize,
        dynamic_off: usize,
    }

    struct BuiltDynamicElf {
        bytes: Vec<u8>,
        layout: DynamicRegionLayout,
        dynamic_entry_count: usize,
        dynamic_phdr_off: usize,
    }

    impl BuiltDynamicElf {
        fn entry_value_offset(&self, idx: usize) -> Option<usize> {
            if idx >= self.dynamic_entry_count {
                return None;
            }
            Some(self.layout.dynamic_off + idx * 8 + 4)
        }

        fn patch_entry_value(&mut self, idx: usize, value: u32) {
            if let Some(off) = self.entry_value_offset(idx) {
                if let Some(slot) = self.bytes.get_mut(off..off + 4) {
                    slot.copy_from_slice(&value.to_le_bytes());
                }
            }
        }

        fn patch_dynamic_filesz(&mut self, filesz: u32) {
            let off = self.dynamic_phdr_off + 16;
            if let Some(slot) = self.bytes.get_mut(off..off + 4) {
                slot.copy_from_slice(&filesz.to_le_bytes());
            }
        }
    }

    fn pack_dynstr(names: &[&[u8]]) -> (Vec<u8>, Vec<u32>) {
        let mut table = vec![0u8];
        let mut offsets = Vec::with_capacity(names.len());
        for name in names {
            offsets.push(table.len() as u32);
            table.extend_from_slice(name);
            table.push(0);
        }
        (table, offsets)
    }

    fn encode_symbol(name_off: u32, value: u32, bind: u8, shndx: u16) -> [u8; ELF32_SYM_SIZE] {
        let mut entry = [0u8; ELF32_SYM_SIZE];
        entry[0..4].copy_from_slice(&name_off.to_le_bytes());
        entry[4..8].copy_from_slice(&value.to_le_bytes());
        entry[8..12].copy_from_slice(&64u32.to_le_bytes());
        entry[12] = (bind << 4) | 1;
        entry[14..16].copy_from_slice(&shndx.to_le_bytes());
        entry
    }

    fn standard_dynsym(name_offsets: &[u32]) -> Vec<u8> {
        let mut dynsym = vec![0u8; ELF32_SYM_SIZE];
        for (idx, &name_off) in name_offsets.iter().enumerate() {
            let value = 0x2000u32.wrapping_add((idx as u32) * 16);
            dynsym.extend_from_slice(&encode_symbol(name_off, value, STB_GLOBAL, 1));
        }
        dynsym
    }

    fn build_export_tables(names: &[&[u8]]) -> (Vec<u8>, Vec<u8>) {
        let (dynstr, offsets) = pack_dynstr(names);
        (dynstr, standard_dynsym(&offsets))
    }

    fn build_sysv_hash(nchain: u32) -> Vec<u8> {
        let mut hash = Vec::new();
        hash.extend_from_slice(&1u32.to_le_bytes());
        hash.extend_from_slice(&nchain.to_le_bytes());
        hash.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..nchain {
            hash.extend_from_slice(&0u32.to_le_bytes());
        }
        hash
    }

    fn build_gnu_hash(
        nbuckets: u32,
        symoffset: u32,
        bloom_size: u32,
        buckets: &[u32],
        chains: &[u32],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&nbuckets.to_le_bytes());
        out.extend_from_slice(&symoffset.to_le_bytes());
        out.extend_from_slice(&bloom_size.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for _ in 0..bloom_size {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        for &bucket in buckets {
            out.extend_from_slice(&bucket.to_le_bytes());
        }
        for &chain in chains {
            out.extend_from_slice(&chain.to_le_bytes());
        }
        out
    }

    fn build_dynamic_elf(
        dynstr: &[u8],
        dynsym: &[u8],
        hash: Option<&[u8]>,
        gnu_hash: Option<&[u8]>,
        entries_for: impl FnOnce(&DynamicRegionLayout) -> Vec<(u32, u32)>,
    ) -> BuiltDynamicElf {
        let mut elf = build_test_clap_elf(
            ELF_CLASS_32,
            ET_DYN,
            EM_ARM,
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
            &["clap_entry"],
        );
        let dynstr_off = elf.len();
        let dynsym_off = dynstr_off + dynstr.len();
        let hash_off = dynsym_off + dynsym.len();
        let gnu_hash_off = hash_off + hash.map_or(0, <[u8]>::len);
        let dynamic_off = gnu_hash_off + gnu_hash.map_or(0, |g| g.len());
        let layout = DynamicRegionLayout {
            dynstr_off,
            dynsym_off,
            hash_off,
            gnu_hash_off,
            dynamic_off,
        };
        let entries = entries_for(&layout);
        elf.extend_from_slice(dynstr);
        elf.extend_from_slice(dynsym);
        if let Some(bytes) = hash {
            elf.extend_from_slice(bytes);
        }
        if let Some(bytes) = gnu_hash {
            elf.extend_from_slice(bytes);
        }
        for &(tag, value) in &entries {
            elf.extend_from_slice(&tag.to_le_bytes());
            elf.extend_from_slice(&value.to_le_bytes());
        }
        let dynamic_size = entries.len() * 8;
        let phdr_off = elf.len();
        let dynamic_phdr_off = phdr_off + ELF32_PHDR_SIZE;
        let final_len = phdr_off + 2 * ELF32_PHDR_SIZE;

        let mut load = [0u8; ELF32_PHDR_SIZE];
        load[0..4].copy_from_slice(&PT_LOAD.to_le_bytes());
        load[4..8].copy_from_slice(&0u32.to_le_bytes());
        load[8..12].copy_from_slice(&0u32.to_le_bytes());
        load[12..16].copy_from_slice(&0u32.to_le_bytes());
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
        BuiltDynamicElf {
            bytes: elf,
            layout,
            dynamic_entry_count: entries.len(),
            dynamic_phdr_off,
        }
    }

    #[test]
    fn read_cstr_and_vaddr_helpers_cover_boundaries_and_overflow() {
        let invalid = [b'a', 0xFF, 0u8, b'b'];
        assert_eq!(read_cstr(&invalid, 0), Some(&invalid[0..2]));
        assert_eq!(read_cstr(&invalid, 4), None);
        assert_eq!(read_cstr(b"unterminated", 0), None);

        let segments = [(0x1000u32, 0x40usize, 0x20usize)];
        assert_eq!(vaddr_to_file_offset(&segments, 0x1008), Some(0x48));
        assert_eq!(vaddr_to_file_offset(&segments, 0x0FFF), None);
        assert_eq!(vaddr_to_file_offset(&segments, 0x1020), None);
        assert_eq!(vaddr_to_file_offset(&[(u32::MAX, 0, usize::MAX)], 0), None);
        assert_eq!(vaddr_to_file_offset(&[(0, usize::MAX, 2)], 1), None);
    }

    #[test]
    fn gnu_hash_symbol_count_handles_empty_multi_chain_and_malformed() {
        let multi = build_gnu_hash(3, 1, 1, &[0, 2, 1], &[1, 1]);
        assert_eq!(gnu_hash_symbol_count(&multi, 0, 8), Ok(3));

        let empty = build_gnu_hash(2, 2, 0, &[0, 0], &[]);
        assert_eq!(gnu_hash_symbol_count(&empty, 0, 8), Ok(2));

        let below_symoffset = build_gnu_hash(1, 3, 0, &[1], &[]);
        assert_eq!(gnu_hash_symbol_count(&below_symoffset, 0, 8), Ok(3));

        let beyond_fit = build_gnu_hash(1, 1, 0, &[5], &[1]);
        assert_eq!(
            gnu_hash_symbol_count(&beyond_fit, 0, 4),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let truncated_header = build_gnu_hash(1, 1, 0, &[1], &[1]);
        assert_eq!(
            gnu_hash_symbol_count(&truncated_header[..8], 0, 8),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let overflow_buckets = build_gnu_hash(100, 1, 0, &[], &[]);
        assert_eq!(
            gnu_hash_symbol_count(&overflow_buckets, 0, 8),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let truncated_chain = build_gnu_hash(1, 1, 0, &[1], &[]);
        assert_eq!(
            gnu_hash_symbol_count(&truncated_chain, 0, 4),
            Err(ClapPreflightError::MalformedSymbolTable)
        );
    }

    #[test]
    fn pt_dynamic_dt_hash_skips_non_exports_and_rejects_weak_forbidden() {
        let (dynstr, offsets) = pack_dynstr(&[b"clap_entry", b"malloc"]);
        let entry_off = offsets[0];
        let malloc_off = offsets[1];
        let mut dynsym = vec![0u8; ELF32_SYM_SIZE];
        dynsym.extend_from_slice(&encode_symbol(entry_off, 0x2000, STB_GLOBAL, 1));
        dynsym.extend_from_slice(&encode_symbol(malloc_off, 0x2010, 0, 1));
        dynsym.extend_from_slice(&encode_symbol(malloc_off, 0x2020, STB_GLOBAL, SHN_UNDEF));
        let hash = build_sysv_hash(4);
        let clean = build_dynamic_elf(&dynstr, &dynsym, Some(&hash), None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_HASH, l.hash_off as u32),
                (DT_SYMENT, ELF32_SYM_SIZE as u32),
                (0x1234_5678, 0),
                (DT_NULL, 0),
                (DT_SYMENT, 8),
            ]
        });
        assert!(validate_armhf_clap_elf(&clean.bytes).is_ok());

        let mut weak_dynsym = vec![0u8; ELF32_SYM_SIZE];
        weak_dynsym.extend_from_slice(&encode_symbol(entry_off, 0x2000, STB_GLOBAL, 1));
        weak_dynsym.extend_from_slice(&encode_symbol(malloc_off, 0x2010, STB_WEAK, 1));
        let weak_hash = build_sysv_hash(3);
        let weak = build_dynamic_elf(&dynstr, &weak_dynsym, Some(&weak_hash), None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_HASH, l.hash_off as u32),
                (DT_NULL, 0),
            ]
        });
        assert_eq!(
            validate_armhf_clap_elf(&weak.bytes),
            Err(ClapPreflightError::ForbiddenExportSymbol)
        );
    }

    #[test]
    fn pt_dynamic_dt_gnu_hash_covers_clean_forbidden_empty_and_multi_chain() {
        let (dynstr, dynsym) = build_export_tables(&[b"clap_entry"]);
        let gnu = build_gnu_hash(1, 1, 0, &[1], &[1]);
        let clean = build_dynamic_elf(&dynstr, &dynsym, None, Some(&gnu), |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_GNU_HASH, l.gnu_hash_off as u32),
                (DT_NULL, 0),
            ]
        });
        assert!(validate_armhf_clap_elf(&clean.bytes).is_ok());

        let (forbidden_str, forbidden_sym) = build_export_tables(&[b"clap_entry", b"dlopen"]);
        let gnu_forbidden = build_gnu_hash(1, 1, 0, &[1], &[0, 1]);
        let forbidden = build_dynamic_elf(
            &forbidden_str,
            &forbidden_sym,
            None,
            Some(&gnu_forbidden),
            |l| {
                vec![
                    (DT_SYMTAB, l.dynsym_off as u32),
                    (DT_STRTAB, l.dynstr_off as u32),
                    (DT_GNU_HASH, l.gnu_hash_off as u32),
                    (DT_NULL, 0),
                ]
            },
        );
        assert_eq!(
            validate_armhf_clap_elf(&forbidden.bytes),
            Err(ClapPreflightError::ForbiddenExportSymbol)
        );

        let empty_gnu = build_gnu_hash(2, 1, 0, &[0, 0], &[]);
        let empty_buckets = build_dynamic_elf(&dynstr, &dynsym, None, Some(&empty_gnu), |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_GNU_HASH, l.gnu_hash_off as u32),
                (DT_NULL, 0),
            ]
        });
        assert!(validate_armhf_clap_elf(&empty_buckets.bytes).is_ok());

        let (multi_str, multi_sym) = build_export_tables(&[b"clap_entry", b"helper"]);
        let multi_gnu = build_gnu_hash(3, 1, 0, &[0, 2, 1], &[1, 1]);
        let multi_clean = build_dynamic_elf(&multi_str, &multi_sym, None, Some(&multi_gnu), |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_GNU_HASH, l.gnu_hash_off as u32),
                (DT_NULL, 0),
            ]
        });
        assert!(validate_armhf_clap_elf(&multi_clean.bytes).is_ok());

        let (multi_forbid_str, multi_forbid_sym) = build_export_tables(&[b"clap_entry", b"calloc"]);
        let multi_forbidden = build_dynamic_elf(
            &multi_forbid_str,
            &multi_forbid_sym,
            None,
            Some(&multi_gnu),
            |l| {
                vec![
                    (DT_SYMTAB, l.dynsym_off as u32),
                    (DT_STRTAB, l.dynstr_off as u32),
                    (DT_GNU_HASH, l.gnu_hash_off as u32),
                    (DT_NULL, 0),
                ]
            },
        );
        assert_eq!(
            validate_armhf_clap_elf(&multi_forbidden.bytes),
            Err(ClapPreflightError::ForbiddenExportSymbol)
        );
    }

    #[test]
    fn pt_dynamic_decoy_dt_hash_zero_cannot_hide_gnu_hash_forbidden_exports() {
        let (clean_str, clean_sym) = build_export_tables(&[b"clap_entry"]);
        let decoy_hash = build_sysv_hash(0);
        let clean_gnu = build_gnu_hash(1, 1, 0, &[1], &[1]);
        let clean = build_dynamic_elf(
            &clean_str,
            &clean_sym,
            Some(&decoy_hash),
            Some(&clean_gnu),
            |l| {
                vec![
                    (DT_SYMTAB, l.dynsym_off as u32),
                    (DT_STRTAB, l.dynstr_off as u32),
                    (DT_HASH, l.hash_off as u32),
                    (DT_GNU_HASH, l.gnu_hash_off as u32),
                    (DT_NULL, 0),
                ]
            },
        );
        assert!(validate_armhf_clap_elf(&clean.bytes).is_ok());

        let decoy_only = build_dynamic_elf(&clean_str, &clean_sym, Some(&decoy_hash), None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_HASH, l.hash_off as u32),
                (DT_NULL, 0),
            ]
        });
        assert_eq!(
            validate_armhf_clap_elf(&decoy_only.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let (forbid_str, forbid_sym) = build_export_tables(&[b"clap_entry", b"malloc"]);
        let forbid_gnu = build_gnu_hash(1, 1, 0, &[1], &[0, 1]);
        let decoy_hidden = build_dynamic_elf(
            &forbid_str,
            &forbid_sym,
            Some(&decoy_hash),
            Some(&forbid_gnu),
            |l| {
                vec![
                    (DT_SYMTAB, l.dynsym_off as u32),
                    (DT_STRTAB, l.dynstr_off as u32),
                    (DT_HASH, l.hash_off as u32),
                    (DT_GNU_HASH, l.gnu_hash_off as u32),
                    (DT_NULL, 0),
                ]
            },
        );
        assert_eq!(
            validate_armhf_clap_elf(&decoy_hidden.bytes),
            Err(ClapPreflightError::ForbiddenExportSymbol)
        );

        let short_hash = build_sysv_hash(2);
        let short_dt_hidden = build_dynamic_elf(
            &forbid_str,
            &forbid_sym,
            Some(&short_hash),
            Some(&forbid_gnu),
            |l| {
                vec![
                    (DT_SYMTAB, l.dynsym_off as u32),
                    (DT_STRTAB, l.dynstr_off as u32),
                    (DT_HASH, l.hash_off as u32),
                    (DT_GNU_HASH, l.gnu_hash_off as u32),
                    (DT_NULL, 0),
                ]
            },
        );
        assert_eq!(
            validate_armhf_clap_elf(&short_dt_hidden.bytes),
            Err(ClapPreflightError::ForbiddenExportSymbol)
        );
    }

    #[test]
    fn pt_dynamic_without_hashes_uses_bounded_scan_fallback_and_rejects_bad_syment() {
        let (dynstr, mut dynsym) = build_export_tables(&[b"clap_entry"]);
        dynsym.extend_from_slice(&[0u8; ELF32_SYM_SIZE]);
        let fallback_clean = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_NULL, 0),
            ]
        });
        assert!(validate_armhf_clap_elf(&fallback_clean.bytes).is_ok());

        let (forbid_str, forbid_sym) = build_export_tables(&[b"clap_entry", b"malloc"]);
        let fallback_forbidden = build_dynamic_elf(&forbid_str, &forbid_sym, None, None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_NULL, 0),
            ]
        });
        assert_eq!(
            validate_armhf_clap_elf(&fallback_forbidden.bytes),
            Err(ClapPreflightError::ForbiddenExportSymbol)
        );

        let (bad_name_str, offsets) = pack_dynstr(&[b"clap_entry"]);
        let mut bad_name_sym = vec![0u8; ELF32_SYM_SIZE];
        bad_name_sym.extend_from_slice(&encode_symbol(offsets[0], 0x2000, STB_GLOBAL, 1));
        bad_name_sym.extend_from_slice(&encode_symbol(0xFFFF, 0x2020, STB_GLOBAL, 1));
        bad_name_sym.extend_from_slice(&[0u8; ELF32_SYM_SIZE]);
        let ignored_bad_name = build_dynamic_elf(&bad_name_str, &bad_name_sym, None, None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_NULL, 0),
            ]
        });
        assert!(validate_armhf_clap_elf(&ignored_bad_name.bytes).is_ok());

        let (stride_str, stride_offsets) = pack_dynstr(&[b"clap_entry", b"malloc"]);
        let mut stride_sym = vec![0u8; 32];
        stride_sym.extend_from_slice(&encode_symbol(stride_offsets[0], 0x2000, STB_GLOBAL, 1));
        stride_sym.extend_from_slice(&[0u8; 16]);
        stride_sym.extend_from_slice(&encode_symbol(stride_offsets[1], 0x2020, STB_GLOBAL, 1));
        stride_sym.extend_from_slice(&[0u8; 16]);
        let stride_hash = build_sysv_hash(3);
        let stride = build_dynamic_elf(&stride_str, &stride_sym, Some(&stride_hash), None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_HASH, l.hash_off as u32),
                (DT_SYMENT, 32),
                (DT_NULL, 0),
            ]
        });
        assert_eq!(
            validate_armhf_clap_elf(&stride.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let no_dynamic = build_test_clap_elf(
            ELF_CLASS_32,
            ET_DYN,
            EM_ARM,
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
            &["clap_entry"],
        );
        assert!(validate_armhf_clap_elf(&no_dynamic).is_ok());
    }

    #[test]
    fn pt_dynamic_error_and_malformed_branches_are_rejected_and_bounded() {
        let empty = build_dynamic_elf(&[], &[], None, None, |_| vec![(DT_NULL, 0)]);
        assert!(validate_armhf_clap_elf(&empty.bytes).is_ok());

        let (dynstr, dynsym) = build_export_tables(&[b"clap_entry"]);
        let partial = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![(DT_SYMTAB, l.dynsym_off as u32)]
        });
        assert_eq!(
            validate_armhf_clap_elf(&partial.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let bad_symtab = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![
                (DT_SYMTAB, 0x0F00_0000),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_NULL, 0),
            ]
        });
        assert_eq!(
            validate_armhf_clap_elf(&bad_symtab.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let bad_strtab = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, 0x0F00_0000),
                (DT_NULL, 0),
            ]
        });
        assert_eq!(
            validate_armhf_clap_elf(&bad_strtab.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let bad_syment = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_SYMENT, 8),
                (DT_NULL, 0),
            ]
        });
        assert_eq!(
            validate_armhf_clap_elf(&bad_syment.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let bad_hash = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_HASH, 0x0F00_0000),
                (DT_NULL, 0),
            ]
        });
        assert_eq!(
            validate_armhf_clap_elf(&bad_hash.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let bad_gnu_hash = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_GNU_HASH, 0x0F00_0000),
                (DT_NULL, 0),
            ]
        });
        assert_eq!(
            validate_armhf_clap_elf(&bad_gnu_hash.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let hash = build_sysv_hash(2);
        let mut truncated_hash_read = build_dynamic_elf(&dynstr, &dynsym, Some(&hash), None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_HASH, l.hash_off as u32),
                (DT_NULL, 0),
            ]
        });
        let near_end = truncated_hash_read.bytes.len() - 4;
        truncated_hash_read.patch_entry_value(2, near_end as u32);
        assert_eq!(
            validate_armhf_clap_elf(&truncated_hash_read.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let mut past_eof = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_NULL, 0),
            ]
        });
        let beyond = (past_eof.bytes.len() as u32).saturating_add(1);
        past_eof.patch_dynamic_filesz(beyond);
        assert_eq!(
            validate_armhf_clap_elf(&past_eof.bytes),
            Err(ClapPreflightError::MalformedProgramHeaders)
        );

        let mut partial_dynamic = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![
                (DT_SYMTAB, l.dynsym_off as u32),
                (DT_STRTAB, l.dynstr_off as u32),
                (DT_NULL, 0),
            ]
        });
        partial_dynamic.patch_dynamic_filesz(12);
        assert_eq!(
            validate_armhf_clap_elf(&partial_dynamic.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let mut tiny_dynamic = build_dynamic_elf(&dynstr, &dynsym, None, None, |l| {
            vec![(DT_SYMTAB, l.dynsym_off as u32), (DT_NULL, 0)]
        });
        tiny_dynamic.patch_dynamic_filesz(4);
        assert!(validate_armhf_clap_elf(&tiny_dynamic.bytes).is_ok());

        let (invalid_str, invalid_offsets) = pack_dynstr(&[&[0xFFu8, 0xFE][..]]);
        let invalid_sym = standard_dynsym(&invalid_offsets);
        let invalid_hash = build_sysv_hash(2);
        let invalid_utf8 =
            build_dynamic_elf(&invalid_str, &invalid_sym, Some(&invalid_hash), None, |l| {
                vec![
                    (DT_SYMTAB, l.dynsym_off as u32),
                    (DT_STRTAB, l.dynstr_off as u32),
                    (DT_HASH, l.hash_off as u32),
                    (DT_NULL, 0),
                ]
            });
        assert!(validate_armhf_clap_elf(&invalid_utf8.bytes).is_ok());

        let no_nul_str = vec![0u8];
        let unterminated_sym = standard_dynsym(&[0xFFFF]);
        let unterminated_hash = build_sysv_hash(2);
        let unterminated = build_dynamic_elf(
            &no_nul_str,
            &unterminated_sym,
            Some(&unterminated_hash),
            None,
            |l| {
                vec![
                    (DT_SYMTAB, l.dynsym_off as u32),
                    (DT_STRTAB, l.dynstr_off as u32),
                    (DT_HASH, l.hash_off as u32),
                    (DT_NULL, 0),
                ]
            },
        );
        assert_eq!(
            validate_armhf_clap_elf(&unterminated.bytes),
            Err(ClapPreflightError::MalformedSymbolTable)
        );
    }

    #[test]
    fn scan_pt_dynamic_direct_handles_overflow_unterminated_and_mapped_end() {
        assert_eq!(scan_pt_dynamic_forbidden_exports(&[], &[], None), Ok(()));

        let bytes = [0u8; 32];
        let segments = [(0u32, 0usize, bytes.len())];
        assert_eq!(
            scan_pt_dynamic_forbidden_exports(&bytes, &segments, Some((1, usize::MAX))),
            Err(ClapPreflightError::MalformedSymbolTable)
        );
        assert_eq!(
            scan_pt_dynamic_forbidden_exports(&bytes, &segments, Some((0, usize::MAX))),
            Err(ClapPreflightError::MalformedSymbolTable)
        );
        assert_eq!(
            scan_pt_dynamic_forbidden_exports(&bytes, &segments, Some((0, 4))),
            Ok(())
        );

        let mut unterminated = vec![0u8; 56];
        unterminated[0..4].copy_from_slice(&DT_SYMTAB.to_le_bytes());
        unterminated[4..8].copy_from_slice(&32u32.to_le_bytes());
        unterminated[8..12].copy_from_slice(&DT_STRTAB.to_le_bytes());
        unterminated[12..16].copy_from_slice(&56u32.to_le_bytes());
        unterminated[16..20].copy_from_slice(&DT_HASH.to_le_bytes());
        unterminated[20..24].copy_from_slice(&48u32.to_le_bytes());
        unterminated[24..28].copy_from_slice(&DT_NULL.to_le_bytes());
        unterminated[32..36].copy_from_slice(&1u32.to_le_bytes());
        unterminated[40..44].copy_from_slice(&64u32.to_le_bytes());
        unterminated[44] = (STB_GLOBAL << 4) | 1;
        unterminated[46..48].copy_from_slice(&1u16.to_le_bytes());
        unterminated[48..52].copy_from_slice(&1u32.to_le_bytes());
        unterminated[52..56].copy_from_slice(&1u32.to_le_bytes());
        unterminated.extend_from_slice(&[0u8, 0xFF, 0xFE]);
        let unterminated_segments = [(0u32, 0usize, unterminated.len())];
        assert_eq!(
            scan_pt_dynamic_forbidden_exports(&unterminated, &unterminated_segments, Some((0, 32))),
            Err(ClapPreflightError::MalformedSymbolTable)
        );

        let mut mapped_to_end = vec![0u8; 16];
        mapped_to_end[0..4].copy_from_slice(&DT_SYMTAB.to_le_bytes());
        mapped_to_end[8..12].copy_from_slice(&DT_STRTAB.to_le_bytes());
        let len = mapped_to_end.len();
        let end_segments = [(0u32, len, 1usize)];
        assert_eq!(
            scan_pt_dynamic_forbidden_exports(&mapped_to_end, &end_segments, Some((0, 16))),
            Err(ClapPreflightError::MalformedSymbolTable)
        );
    }
}
