//! Clean-room pure-Rust RFC 1951 Deflate/Inflate, RFC 1950 Zlib, IEEE CRC-32,
//! Adler-32, and PKWARE ZIP reader/writer (`#![forbid(unsafe_code)]`, zero external crates).
//!
//! Security & Threat Model §3.3 invariants enforced inside every loop:
//! - Hard cumulative inflate cap (`max_output <= PRJ_MAX_INFLATE_BYTES = 64 MiB`) checked
//!   BEFORE every allocation and INSIDE every literal/back-reference copy (aborts zip bombs
//!   immediately without ever exceeding the ceiling).
//! - Rejects Zip64, encrypted entries, multi-disk archives, Unix symlinks, unsupported
//!   compression methods, `..` traversal, leading `/`, `\`, NUL/control bytes, FAT32-illegal
//!   characters (`<>:"|?*`), and case-insensitive duplicate entry names.
//! - Verifies RFC 1950 CMF/FLG checksum, rejects preset dictionaries (`FDICT`), verifies
//!   Adler-32 trailer, and verifies IEEE CRC-32 + exact uncompressed size on every ZIP entry.

use std::collections::HashSet;
use std::fmt;

/// Hard `64 MiB` inflate ceiling matching `pioneer_prj::PRJ_MAX_INFLATE_BYTES` (`Threat Model §3.3`).
pub const MAX_INFLATE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum number of entries allowed in a `.sp16` PKWARE ZIP archive (`Threat Model §3.3`).
pub const DEFAULT_MAX_ZIP_ENTRIES: usize = 4_096;

const CRC32_IEEE_POLY_REFLECTED: u32 = 0xEDB8_8320;
const ADLER32_MOD: u32 = 65_521;

const ZIP_LOCAL_HEADER_SIG: u32 = 0x0403_4B50;
const ZIP_CENTRAL_HEADER_SIG: u32 = 0x0201_4B50;
const ZIP_EOCD_SIG: u32 = 0x0605_4B50;
const ZIP_METHOD_STORED: u16 = 0;
const ZIP_METHOD_DEFLATE: u16 = 8;

const CRC32_IEEE_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0usize;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ CRC32_IEEE_POLY_REFLECTED;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// Computes IEEE 802.3 / PKWARE ZIP CRC-32 over `data`.
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        let idx = ((crc ^ u32::from(b)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_IEEE_TABLE[idx];
    }
    !crc
}

/// Computes RFC 1950 Adler-32 checksum over `data`.
pub fn adler32(data: &[u8]) -> u32 {
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for chunk in data.chunks(5_552) {
        for &b in chunk {
            s1 += u32::from(b);
            s2 += s1;
        }
        s1 %= ADLER32_MOD;
        s2 %= ADLER32_MOD;
    }
    (s2 << 16) | s1
}

/// Errors returned by RFC 1951 inflate, RFC 1950 zlib, or PKWARE ZIP operations.
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum ZlibZipError {
    UnexpectedEof,
    TrailingBytes,
    InflateCapExceeded { limit: usize, actual: usize },
    InvalidZlibHeader,
    UnsupportedZlibDict,
    Adler32Mismatch { expected: u32, actual: u32 },
    InvalidBlockType,
    InvalidStoredLength,
    InvalidHuffmanTable,
    InvalidHuffmanCode,
    InvalidDistance,
    InvalidZipSignature,
    Zip64Unsupported,
    EncryptedEntryUnsupported,
    UnsupportedZipMethod(u16),
    TooManyZipEntries { limit: usize, actual: usize },
    UnsafeEntryName(String),
    DuplicateEntryName(String),
    SymlinkEntryForbidden(String),
    Crc32Mismatch { expected: u32, actual: u32 },
    SizeMismatch { expected: usize, actual: usize },
    InvalidUtf8,
}

impl fmt::Display for ZlibZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => write!(f, "unexpected end of compressed stream"),
            Self::TrailingBytes => write!(f, "unexpected trailing bytes after zlib stream"),
            Self::InflateCapExceeded { limit, actual } => {
                write!(f, "inflate output cap exceeded: {actual} B > {limit} B")
            }
            Self::InvalidZlibHeader => write!(f, "invalid RFC 1950 zlib header"),
            Self::UnsupportedZlibDict => write!(f, "zlib preset dictionary is unsupported"),
            Self::Adler32Mismatch { expected, actual } => write!(
                f,
                "zlib Adler-32 mismatch: expected 0x{expected:08x}, got 0x{actual:08x}"
            ),
            Self::InvalidBlockType => write!(f, "invalid RFC 1951 deflate block type"),
            Self::InvalidStoredLength => write!(f, "invalid RFC 1951 stored block LEN/NLEN"),
            Self::InvalidHuffmanTable => write!(f, "invalid RFC 1951 canonical Huffman table"),
            Self::InvalidHuffmanCode => write!(f, "invalid RFC 1951 Huffman symbol"),
            Self::InvalidDistance => write!(f, "invalid LZ77 back-reference distance"),
            Self::InvalidZipSignature => write!(f, "invalid or corrupt PKWARE ZIP structure"),
            Self::Zip64Unsupported => write!(f, "Zip64 archives are forbidden"),
            Self::EncryptedEntryUnsupported => write!(f, "encrypted ZIP entries are forbidden"),
            Self::UnsupportedZipMethod(m) => write!(f, "unsupported ZIP compression method: {m}"),
            Self::TooManyZipEntries { limit, actual } => {
                write!(f, "ZIP entry count exceeds limit: {actual} > {limit}")
            }
            Self::UnsafeEntryName(name) => write!(f, "unsafe ZIP entry path rejected: {name}"),
            Self::DuplicateEntryName(name) => write!(f, "duplicate ZIP entry name: {name}"),
            Self::SymlinkEntryForbidden(name) => {
                write!(f, "symlink ZIP entry is forbidden: {name}")
            }
            Self::Crc32Mismatch { expected, actual } => write!(
                f,
                "ZIP CRC-32 mismatch: expected 0x{expected:08x}, got 0x{actual:08x}"
            ),
            Self::SizeMismatch { expected, actual } => write!(
                f,
                "ZIP entry size mismatch: expected {expected} B, got {actual} B"
            ),
            Self::InvalidUtf8 => write!(f, "invalid UTF-8 in ZIP entry filename"),
        }
    }
}

impl std::error::Error for ZlibZipError {}

// ===========================================================================
// RFC 1951 Inflate (Stored + Fixed Huffman + Dynamic Huffman)
// ===========================================================================

const MAX_BITS: usize = 15;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];

const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];

const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1_025, 1_537,
    2_049, 3_073, 4_097, 6_145, 8_193, 12_289, 16_385, 24_577,
];

const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

const CODE_LEN_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u64,
    bit_count: u8,
}

impl<'a> BitReader<'a> {
    #[inline]
    const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    #[inline]
    fn ensure_bits(&mut self, n: u8) -> Result<(), ZlibZipError> {
        while self.bit_count < n {
            let Some(&b) = self.data.get(self.byte_pos) else {
                return Err(ZlibZipError::UnexpectedEof);
            };
            self.byte_pos += 1;
            self.bit_buf |= u64::from(b) << self.bit_count;
            self.bit_count += 8;
        }
        Ok(())
    }

    #[inline]
    fn read_bits(&mut self, n: u8) -> Result<u32, ZlibZipError> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure_bits(n)?;
        let mask = (1u64 << n) - 1;
        let val = (self.bit_buf & mask) as u32;
        self.bit_buf >>= n;
        self.bit_count -= n;
        Ok(val)
    }

    #[inline]
    fn align_to_byte(&mut self) {
        let discard = self.bit_count & 7;
        self.bit_buf >>= discard;
        self.bit_count -= discard;
    }

    /// Consumes exact `len` aligned bytes directly from buffered + remaining slice.
    fn read_aligned_bytes(&mut self, len: usize) -> Result<Vec<u8>, ZlibZipError> {
        self.align_to_byte();
        let mut out = Vec::with_capacity(len.min(65_536));
        let mut rem = len;
        while rem > 0 && self.bit_count >= 8 {
            out.push((self.bit_buf & 0xFF) as u8);
            self.bit_buf >>= 8;
            self.bit_count -= 8;
            rem -= 1;
        }
        let Some(end) = self.byte_pos.checked_add(rem) else {
            return Err(ZlibZipError::UnexpectedEof);
        };
        let Some(slice) = self.data.get(self.byte_pos..end) else {
            return Err(ZlibZipError::UnexpectedEof);
        };
        self.byte_pos = end;
        out.extend_from_slice(slice);
        Ok(out)
    }

    fn read_aligned_u16_le(&mut self) -> Result<u16, ZlibZipError> {
        let b = self.read_aligned_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    /// Returns total consumed byte position rounded up to the next byte boundary.
    fn consumed_bytes(&mut self) -> usize {
        self.align_to_byte();
        let buffered_bytes = usize::from(self.bit_count / 8);
        self.byte_pos.saturating_sub(buffered_bytes)
    }
}

struct HuffmanTree {
    counts: [u16; MAX_BITS + 1],
    symbols: Vec<u16>,
}

impl HuffmanTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self, ZlibZipError> {
        let mut counts = [0u16; MAX_BITS + 1];
        for &len in lengths {
            let l = usize::from(len);
            if l > MAX_BITS {
                return Err(ZlibZipError::InvalidHuffmanTable);
            }
            if l > 0 {
                counts[l] = counts[l]
                    .checked_add(1)
                    .ok_or(ZlibZipError::InvalidHuffmanTable)?;
            }
        }

        // Validate Kraft inequality (reject oversubscribed trees).
        let mut left: i32 = 1;
        for &c in counts.iter().skip(1) {
            left = (left << 1) - i32::from(c);
            if left < 0 {
                return Err(ZlibZipError::InvalidHuffmanTable);
            }
        }

        let mut offsets = [0usize; MAX_BITS + 1];
        let mut total = 0usize;
        for bits in 1..=MAX_BITS {
            offsets[bits] = total;
            total += usize::from(counts[bits]);
        }

        let mut symbols = vec![0u16; total];
        for (sym, &len) in lengths.iter().enumerate() {
            let l = usize::from(len);
            if l > 0 {
                let pos = offsets[l];
                symbols[pos] = sym as u16;
                offsets[l] = pos + 1;
            }
        }

        Ok(Self { counts, symbols })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, ZlibZipError> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: usize = 0;
        for bits in 1..=MAX_BITS {
            let bit = reader.read_bits(1)? as i32;
            code |= bit;
            let count = i32::from(self.counts[bits]);
            if code - count < first {
                let sym_idx = index + (code - first) as usize;
                return self
                    .symbols
                    .get(sym_idx)
                    .copied()
                    .ok_or(ZlibZipError::InvalidHuffmanCode);
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(ZlibZipError::InvalidHuffmanCode)
    }
}

fn build_fixed_trees() -> Result<(HuffmanTree, HuffmanTree), ZlibZipError> {
    let mut lit_lengths = [0u8; 288];
    for len in lit_lengths.iter_mut().take(144) {
        *len = 8;
    }
    for len in lit_lengths.iter_mut().skip(144).take(112) {
        *len = 9;
    }
    for len in lit_lengths.iter_mut().skip(256).take(24) {
        *len = 7;
    }
    for len in lit_lengths.iter_mut().skip(280).take(8) {
        *len = 8;
    }
    let dist_lengths = [5u8; 32];
    Ok((
        HuffmanTree::from_lengths(&lit_lengths)?,
        HuffmanTree::from_lengths(&dist_lengths)?,
    ))
}

fn read_dynamic_trees(
    reader: &mut BitReader<'_>,
) -> Result<(HuffmanTree, HuffmanTree), ZlibZipError> {
    let hlit = (reader.read_bits(5)? as usize) + 257;
    let hdist = (reader.read_bits(5)? as usize) + 1;
    let hclen = (reader.read_bits(4)? as usize) + 4;
    if hlit > 286 || hdist > 30 {
        return Err(ZlibZipError::InvalidHuffmanTable);
    }

    let mut code_len_lengths = [0u8; 19];
    for &slot in CODE_LEN_ORDER.iter().take(hclen) {
        code_len_lengths[slot] = reader.read_bits(3)? as u8;
    }
    let code_len_tree = HuffmanTree::from_lengths(&code_len_lengths)?;

    let total_codes = hlit + hdist;
    let mut lengths = Vec::with_capacity(total_codes);
    while lengths.len() < total_codes {
        let sym = code_len_tree.decode(reader)?;
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let Some(&prev) = lengths.last() else {
                    return Err(ZlibZipError::InvalidHuffmanTable);
                };
                let repeat = (reader.read_bits(2)? as usize) + 3;
                if lengths.len() + repeat > total_codes {
                    return Err(ZlibZipError::InvalidHuffmanTable);
                }
                lengths.resize(lengths.len() + repeat, prev);
            }
            17 => {
                let repeat = (reader.read_bits(3)? as usize) + 3;
                if lengths.len() + repeat > total_codes {
                    return Err(ZlibZipError::InvalidHuffmanTable);
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            18 => {
                let repeat = (reader.read_bits(7)? as usize) + 11;
                if lengths.len() + repeat > total_codes {
                    return Err(ZlibZipError::InvalidHuffmanTable);
                }
                lengths.resize(lengths.len() + repeat, 0);
            }
            _ => return Err(ZlibZipError::InvalidHuffmanCode),
        }
    }

    let lit_tree = HuffmanTree::from_lengths(&lengths[..hlit])?;
    let dist_tree = HuffmanTree::from_lengths(&lengths[hlit..])?;
    Ok((lit_tree, dist_tree))
}

fn inflate_huffman_block(
    reader: &mut BitReader<'_>,
    lit_tree: &HuffmanTree,
    dist_tree: &HuffmanTree,
    out: &mut Vec<u8>,
    limit: usize,
) -> Result<(), ZlibZipError> {
    loop {
        let sym = lit_tree.decode(reader)?;
        if sym < 256 {
            if out.len() >= limit {
                return Err(ZlibZipError::InflateCapExceeded {
                    limit,
                    actual: out.len().saturating_add(1),
                });
            }
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let len_idx = usize::from(sym - 257);
            if len_idx >= LEN_BASE.len() {
                return Err(ZlibZipError::InvalidHuffmanCode);
            }
            let extra_len = reader.read_bits(LEN_EXTRA[len_idx])? as usize;
            let length = usize::from(LEN_BASE[len_idx]) + extra_len;

            let dist_sym = dist_tree.decode(reader)? as usize;
            if dist_sym >= DIST_BASE.len() {
                return Err(ZlibZipError::InvalidDistance);
            }
            let extra_dist = reader.read_bits(DIST_EXTRA[dist_sym])? as usize;
            let distance = usize::from(DIST_BASE[dist_sym]) + extra_dist;
            if distance == 0 || distance > out.len() {
                return Err(ZlibZipError::InvalidDistance);
            }

            let next_len = out.len().saturating_add(length);
            if next_len > limit {
                return Err(ZlibZipError::InflateCapExceeded {
                    limit,
                    actual: next_len,
                });
            }

            // Byte-by-byte copy handles overlapping RLE matches (`distance < length`).
            for _ in 0..length {
                let src_idx = out.len() - distance;
                let b = out[src_idx];
                out.push(b);
            }
        }
    }
}

/// Inflates a raw RFC 1951 deflate stream with strict in-loop `max_output` cap (`<= 64 MiB`).
/// Returns `(decompressed_bytes, consumed_input_bytes)`.
pub fn inflate_raw_with_consumed(
    input: &[u8],
    max_output: usize,
) -> Result<(Vec<u8>, usize), ZlibZipError> {
    let limit = max_output.min(MAX_INFLATE_BYTES);
    let mut reader = BitReader::new(input);
    let mut out = Vec::new();
    let mut fixed_trees: Option<(HuffmanTree, HuffmanTree)> = None;

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;
        match btype {
            0 => {
                // Stored (uncompressed) block
                let len = reader.read_aligned_u16_le()?;
                let nlen = reader.read_aligned_u16_le()?;
                if len != !nlen {
                    return Err(ZlibZipError::InvalidStoredLength);
                }
                let block_len = usize::from(len);
                let projected = out.len().saturating_add(block_len);
                if projected > limit {
                    return Err(ZlibZipError::InflateCapExceeded {
                        limit,
                        actual: projected,
                    });
                }
                let raw = reader.read_aligned_bytes(block_len)?;
                out.extend_from_slice(&raw);
            }
            1 => {
                // Fixed Huffman block
                if fixed_trees.is_none() {
                    fixed_trees = Some(build_fixed_trees()?);
                }
                if let Some((ref lt, ref dt)) = fixed_trees {
                    inflate_huffman_block(&mut reader, lt, dt, &mut out, limit)?;
                }
            }
            2 => {
                // Dynamic Huffman block
                let (lt, dt) = read_dynamic_trees(&mut reader)?;
                inflate_huffman_block(&mut reader, &lt, &dt, &mut out, limit)?;
            }
            _ => return Err(ZlibZipError::InvalidBlockType),
        }

        if bfinal != 0 {
            break;
        }
    }

    let consumed = reader.consumed_bytes();
    Ok((out, consumed))
}

/// Inflates a raw RFC 1951 deflate stream with strict in-loop `max_output` cap (`<= 64 MiB`).
pub fn inflate_raw(input: &[u8], max_output: usize) -> Result<Vec<u8>, ZlibZipError> {
    let (out, _) = inflate_raw_with_consumed(input, max_output)?;
    Ok(out)
}

// ===========================================================================
// RFC 1951 Deflate (LZ77 + Fixed Huffman, with Stored Block Fallback)
// ===========================================================================

struct BitWriter {
    out: Vec<u8>,
    bit_buf: u64,
    bit_count: u8,
}

impl BitWriter {
    fn with_capacity(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            bit_buf: 0,
            bit_count: 0,
        }
    }

    #[inline]
    fn write_bits(&mut self, val: u32, n: u8) {
        if n == 0 {
            return;
        }
        self.bit_buf |= u64::from(val) << self.bit_count;
        self.bit_count += n;
        while self.bit_count >= 8 {
            self.out.push((self.bit_buf & 0xFF) as u8);
            self.bit_buf >>= 8;
            self.bit_count -= 8;
        }
    }

    #[inline]
    fn write_bits_msb(&mut self, code: u16, n: u8) {
        let mut reversed = 0u32;
        for i in 0..n {
            if ((u32::from(code) >> (n - 1 - i)) & 1) != 0 {
                reversed |= 1u32 << i;
            }
        }
        self.write_bits(reversed, n);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bit_count > 0 {
            self.out.push((self.bit_buf & 0xFF) as u8);
        }
        self.out
    }
}

#[inline]
fn write_fixed_lit_len(w: &mut BitWriter, sym: u16) {
    if sym <= 143 {
        w.write_bits_msb(0b0011_0000 + sym, 8);
    } else if sym <= 255 {
        w.write_bits_msb(0b1_1001_0000 + (sym - 144), 9);
    } else if sym <= 279 {
        w.write_bits_msb(sym - 256, 7);
    } else {
        w.write_bits_msb(0b1100_0000 + (sym - 280), 8);
    }
}

#[inline]
fn write_fixed_length(w: &mut BitWriter, length: usize) {
    let mut idx = LEN_BASE.len() - 1;
    for i in 0..LEN_BASE.len() {
        let next_base = if i + 1 < LEN_BASE.len() {
            usize::from(LEN_BASE[i + 1])
        } else {
            259
        };
        if length >= usize::from(LEN_BASE[i]) && length < next_base {
            idx = i;
            break;
        }
    }
    write_fixed_lit_len(w, 257 + idx as u16);
    let extra_bits = LEN_EXTRA[idx];
    if extra_bits > 0 {
        w.write_bits((length - usize::from(LEN_BASE[idx])) as u32, extra_bits);
    }
}

#[inline]
fn write_fixed_distance(w: &mut BitWriter, distance: usize) {
    let mut idx = DIST_BASE.len() - 1;
    for i in 0..DIST_BASE.len() {
        let next_base = if i + 1 < DIST_BASE.len() {
            usize::from(DIST_BASE[i + 1])
        } else {
            32_769
        };
        if distance >= usize::from(DIST_BASE[i]) && distance < next_base {
            idx = i;
            break;
        }
    }
    w.write_bits_msb(idx as u16, 5);
    let extra_bits = DIST_EXTRA[idx];
    if extra_bits > 0 {
        w.write_bits((distance - usize::from(DIST_BASE[idx])) as u32, extra_bits);
    }
}

#[inline]
fn hash3(b0: u8, b1: u8, b2: u8) -> usize {
    let v = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
    ((v.wrapping_mul(0x1E35_A7BD)) >> 20) as usize & 0x0FFF
}

fn deflate_stored_blocks(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() + (input.len() / 65_535 + 1) * 5 + 5);
    if input.is_empty() {
        out.push(0x01); // BFINAL=1, BTYPE=00
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0xFFFFu16.to_le_bytes());
        return out;
    }
    let chunks: Vec<&[u8]> = input.chunks(65_535).collect();
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_final = idx + 1 == chunks.len();
        out.push(if is_final { 0x01 } else { 0x00 });
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out
}

/// Compresses `input` into a valid RFC 1951 raw deflate stream using LZ77 + Fixed Huffman
/// (automatically falling back to RFC 1951 Stored blocks when input is incompressible).
pub fn deflate_raw(input: &[u8]) -> Vec<u8> {
    const HASH_SIZE: usize = 4_096;
    const WINDOW_SIZE: usize = 32_768;
    const MAX_MATCH: usize = 258;
    const MIN_MATCH: usize = 3;
    const MAX_CHAIN: usize = 16;

    if input.is_empty() {
        let mut w = BitWriter::with_capacity(4);
        w.write_bits(1, 1); // BFINAL = 1
        w.write_bits(1, 2); // BTYPE = 01 (Fixed Huffman)
        write_fixed_lit_len(&mut w, 256); // EOB
        return w.finish();
    }

    let mut w = BitWriter::with_capacity(input.len() / 2 + 16);
    w.write_bits(1, 1); // BFINAL = 1
    w.write_bits(1, 2); // BTYPE = 01 (Fixed Huffman)

    let mut head = [u32::MAX; HASH_SIZE];
    let mut prev = vec![u32::MAX; input.len().min(WINDOW_SIZE)];
    let mut pos = 0usize;

    while pos < input.len() {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;

        if pos + MIN_MATCH <= input.len() {
            let h = hash3(input[pos], input[pos + 1], input[pos + 2]);
            let mut candidate = head[h];
            prev[pos & (WINDOW_SIZE - 1)] = candidate;
            head[h] = pos as u32;

            let max_len = (input.len() - pos).min(MAX_MATCH);
            let mut steps = 0usize;
            while candidate != u32::MAX && steps < MAX_CHAIN {
                let cand_pos = candidate as usize;
                let dist = pos.saturating_sub(cand_pos);
                if dist == 0 || dist > WINDOW_SIZE {
                    break;
                }
                if input[cand_pos] == input[pos]
                    && input[cand_pos + 1] == input[pos + 1]
                    && input[cand_pos + 2] == input[pos + 2]
                {
                    let mut mlen = 3usize;
                    while mlen < max_len && input[cand_pos + mlen] == input[pos + mlen] {
                        mlen += 1;
                    }
                    if mlen > best_len {
                        best_len = mlen;
                        best_dist = dist;
                        if best_len == max_len {
                            break;
                        }
                    }
                }
                let next_cand = prev[cand_pos & (WINDOW_SIZE - 1)];
                if next_cand >= candidate {
                    break;
                }
                candidate = next_cand;
                steps += 1;
            }
        }

        if best_len >= MIN_MATCH {
            write_fixed_length(&mut w, best_len);
            write_fixed_distance(&mut w, best_dist);
            // Insert intermediate positions into hash chain for stronger compression.
            let end_pos = (pos + best_len).min(input.len());
            let mut p = pos + 1;
            while p < end_pos && p + MIN_MATCH <= input.len() {
                let h = hash3(input[p], input[p + 1], input[p + 2]);
                prev[p & (WINDOW_SIZE - 1)] = head[h];
                head[h] = p as u32;
                p += 1;
            }
            pos = end_pos;
        } else {
            write_fixed_lit_len(&mut w, u16::from(input[pos]));
            pos += 1;
        }
    }

    write_fixed_lit_len(&mut w, 256); // End of block
    let compressed = w.finish();
    let stored = deflate_stored_blocks(input);
    if compressed.len() <= stored.len() {
        compressed
    } else {
        stored
    }
}

// ===========================================================================
// RFC 1950 Zlib Wrapper
// ===========================================================================

/// 8-byte Pioneer TORAIZ SP-16 `.prj` / `uid.spid` container header magic (`"vltrgzip"`).
pub const VLTRGZIP_MAGIC: &[u8; 8] = b"vltrgzip";

/// Compresses `input` into a canonical RFC 1950 zlib stream using the requested header level
/// (`1` -> `0x78 0x01` fast header used by stock outer `"vltrgzip"` containers; default `6` ->
/// `0x78 0x9C` used by stock inner `Steps` and `Sections` blobs).
pub fn zlib_compress_level(input: &[u8], level: u8) -> Vec<u8> {
    let deflated = deflate_raw(input);
    let checksum = adler32(input);
    let flg: u8 = if level <= 1 {
        0x01 // FLEVEL=0, FDICT=0, FCHECK=1 ((0x7801 % 31) == 0)
    } else if level <= 5 {
        0x5E // FLEVEL=1, FDICT=0, FCHECK=30 ((0x785E % 31) == 0)
    } else {
        0x9C // FLEVEL=2, FDICT=0, FCHECK=28 ((0x789C % 31) == 0)
    };
    let mut out = Vec::with_capacity(2 + deflated.len() + 4);
    out.push(0x78); // CMF: CM=8 (deflate), CINFO=7 (32 KiB window)
    out.push(flg);
    out.extend_from_slice(&deflated);
    out.extend_from_slice(&checksum.to_be_bytes());
    out
}

/// Compresses `input` into a canonical RFC 1950 zlib stream (`0x78 0x9C` + deflate + Adler-32).
pub fn zlib_compress(input: &[u8]) -> Vec<u8> {
    zlib_compress_level(input, 6)
}

/// Compresses `input` into the stock Pioneer TORAIZ SP-16 `"vltrgzip"` container
/// (`b"vltrgzip"` + RFC 1950 zlib level-1 `0x78 0x01` stream).
pub fn zlib_compress_vltrgzip(input: &[u8]) -> Vec<u8> {
    let z = zlib_compress_level(input, 1);
    let mut out = Vec::with_capacity(VLTRGZIP_MAGIC.len() + z.len());
    out.extend_from_slice(VLTRGZIP_MAGIC);
    out.extend_from_slice(&z);
    out
}

/// Checks whether `bytes` begins with a raw RFC 1950 zlib header (`CM == 8`,
/// `CINFO <= 7`, `FDICT == 0`, `(CMF << 8 | FLG) % 31 == 0`) with no container prefix.
#[inline]
pub fn looks_like_raw_zlib(bytes: &[u8]) -> bool {
    if bytes.len() < 6 {
        return false;
    }
    let cmf = bytes[0];
    let flg = bytes[1];
    let cm = cmf & 0x0F;
    let cinfo = cmf >> 4;
    let fdict = (flg & 0x20) != 0;
    let hdr = (u16::from(cmf) << 8) | u16::from(flg);
    cm == 8 && cinfo <= 7 && !fdict && (hdr % 31) == 0
}

/// Checks whether `bytes` begins with the 8-byte `"vltrgzip"` magic followed by a structurally
/// valid RFC 1950 zlib header (`0x78 ...`).
#[inline]
pub fn looks_like_vltrgzip(bytes: &[u8]) -> bool {
    bytes.len() >= VLTRGZIP_MAGIC.len() + 6
        && bytes.starts_with(VLTRGZIP_MAGIC)
        && looks_like_raw_zlib(&bytes[VLTRGZIP_MAGIC.len()..])
}

/// Decompresses a stock `"vltrgzip"` container (`b"vltrgzip"` + RFC 1950 zlib) strictly bounded
/// by `max_output` (`<= MAX_INFLATE_BYTES`).
pub fn zlib_decompress_vltrgzip(input: &[u8], max_output: usize) -> Result<Vec<u8>, ZlibZipError> {
    let Some(z_stream) = input.strip_prefix(VLTRGZIP_MAGIC) else {
        return Err(ZlibZipError::InvalidZlibHeader);
    };
    zlib_decompress(z_stream, max_output)
}

/// Checks whether `bytes` begins with an RFC 1950 zlib stream, either raw or framed inside
/// Pioneer's 8-byte `"vltrgzip"` header. Use [`looks_like_raw_zlib`] or [`looks_like_vltrgzip`]
/// when distinguishing raw vs. `"vltrgzip"` framing.
#[inline]
pub fn looks_like_zlib(bytes: &[u8]) -> bool {
    looks_like_raw_zlib(bytes) || looks_like_vltrgzip(bytes)
}

/// Decompresses an RFC 1950 zlib stream with strict in-loop `max_output` cap (`<= 64 MiB`),
/// verifying header checksum, Adler-32 trailer, and absence of trailing garbage.
pub fn zlib_decompress(input: &[u8], max_output: usize) -> Result<Vec<u8>, ZlibZipError> {
    if input.len() < 6 {
        return Err(ZlibZipError::InvalidZlibHeader);
    }
    let cmf = input[0];
    let flg = input[1];
    let cm = cmf & 0x0F;
    let cinfo = cmf >> 4;
    let hdr = (u16::from(cmf) << 8) | u16::from(flg);
    if cm != 8 || cinfo > 7 || (hdr % 31) != 0 {
        return Err(ZlibZipError::InvalidZlibHeader);
    }
    if (flg & 0x20) != 0 {
        return Err(ZlibZipError::UnsupportedZlibDict);
    }

    let payload = &input[2..];
    let (decoded, consumed) = inflate_raw_with_consumed(payload, max_output)?;
    let trailer_start = 2 + consumed;
    let Some(trailer) = input.get(trailer_start..trailer_start + 4) else {
        return Err(ZlibZipError::UnexpectedEof);
    };
    if trailer_start + 4 != input.len() {
        return Err(ZlibZipError::TrailingBytes);
    }
    let expected = u32::from_be_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    let actual = adler32(&decoded);
    if expected != actual {
        return Err(ZlibZipError::Adler32Mismatch { expected, actual });
    }
    Ok(decoded)
}

// ===========================================================================
// PKWARE ZIP Reader & Writer (`.sp16` Packages)
// ===========================================================================

/// Bounds enforced by [`read_zip`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ZipLimits {
    pub max_entries: usize,
    pub max_total_uncompressed: usize,
}

impl ZipLimits {
    pub const fn new() -> Self {
        Self {
            max_entries: DEFAULT_MAX_ZIP_ENTRIES,
            max_total_uncompressed: MAX_INFLATE_BYTES,
        }
    }

    #[inline]
    pub const fn clamped(self) -> Self {
        let max_entries = if self.max_entries < DEFAULT_MAX_ZIP_ENTRIES {
            self.max_entries
        } else {
            DEFAULT_MAX_ZIP_ENTRIES
        };
        let max_total_uncompressed = if self.max_total_uncompressed < MAX_INFLATE_BYTES {
            self.max_total_uncompressed
        } else {
            MAX_INFLATE_BYTES
        };
        Self {
            max_entries,
            max_total_uncompressed,
        }
    }
}

impl Default for ZipLimits {
    fn default() -> Self {
        Self::new()
    }
}

/// One decoded or encodable file entry inside a `.sp16` PKWARE ZIP package.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ZipEntry {
    pub name: String,
    pub data: Vec<u8>,
}

/// Checks whether `bytes` starts with a PKWARE ZIP signature (`PK\x03\x04` or empty `PK\x05\x06`).
#[inline]
pub fn looks_like_zip(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    let sig = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    sig == ZIP_LOCAL_HEADER_SIG || sig == ZIP_EOCD_SIG
}

/// Validates a ZIP entry path against traversal (`..`), absolute paths, backslashes, NUL/control
/// bytes, and FAT32-illegal filename characters (`<>:"|?*`).
pub fn is_safe_zip_entry_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 512
        || name.starts_with('/')
        || name.ends_with('/')
        || name.contains('\\')
        || name.contains('\0')
    {
        return false;
    }
    for seg in name.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return false;
        }
        if seg
            .bytes()
            .any(|b| b < 0x20 || matches!(b, b'<' | b'>' | b':' | b'"' | b'|' | b'?' | b'*'))
        {
            return false;
        }
    }
    true
}

#[inline]
fn read_u16_le(slice: &[u8], off: usize) -> Result<u16, ZlibZipError> {
    let end = off.checked_add(2).ok_or(ZlibZipError::UnexpectedEof)?;
    let b = slice.get(off..end).ok_or(ZlibZipError::UnexpectedEof)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

#[inline]
fn read_u32_le(slice: &[u8], off: usize) -> Result<u32, ZlibZipError> {
    let end = off.checked_add(4).ok_or(ZlibZipError::UnexpectedEof)?;
    let b = slice.get(off..end).ok_or(ZlibZipError::UnexpectedEof)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Reads and strictly validates all file entries in a PKWARE ZIP archive, enforcing
/// Threat Model §3.3 limits (cumulative inflate cap, entry count cap, CRC-32, no Zip64,
/// no encryption, no symlinks, no path traversal, no case-insensitive duplicates).
pub fn read_zip(bytes: &[u8], limits: ZipLimits) -> Result<Vec<ZipEntry>, ZlibZipError> {
    let limits = limits.clamped();
    if bytes.len() < 22 {
        return Err(ZlibZipError::InvalidZipSignature);
    }

    // Search backwards for End of Central Directory (EOCD) signature within max comment window.
    let min_eocd = bytes.len().saturating_sub(22 + 65_535);
    let mut eocd_off: Option<usize> = None;
    let mut pos = bytes.len() - 22;
    loop {
        if read_u32_le(bytes, pos)? == ZIP_EOCD_SIG {
            let comment_len = usize::from(read_u16_le(bytes, pos + 20)?);
            if let Some(end) = pos.checked_add(22).and_then(|v| v.checked_add(comment_len)) {
                if end == bytes.len() {
                    eocd_off = Some(pos);
                    break;
                }
            }
        }
        if pos == min_eocd {
            break;
        }
        pos -= 1;
    }
    let Some(eocd) = eocd_off else {
        return Err(ZlibZipError::InvalidZipSignature);
    };

    let disk_num = read_u16_le(bytes, eocd + 4)?;
    let cd_disk = read_u16_le(bytes, eocd + 6)?;
    let entries_disk = read_u16_le(bytes, eocd + 8)?;
    let entries_total = read_u16_le(bytes, eocd + 10)?;
    let cd_size = read_u32_le(bytes, eocd + 12)?;
    let cd_offset = read_u32_le(bytes, eocd + 16)?;

    if disk_num == 0xFFFF
        || cd_disk == 0xFFFF
        || entries_disk == 0xFFFF
        || entries_total == 0xFFFF
        || cd_size == 0xFFFF_FFFF
        || cd_offset == 0xFFFF_FFFF
    {
        return Err(ZlibZipError::Zip64Unsupported);
    }
    if disk_num != 0 || cd_disk != 0 || entries_disk != entries_total {
        return Err(ZlibZipError::InvalidZipSignature);
    }

    let entry_count = usize::from(entries_total);
    if entry_count > limits.max_entries {
        return Err(ZlibZipError::TooManyZipEntries {
            limit: limits.max_entries,
            actual: entry_count,
        });
    }

    let cd_start = usize::try_from(cd_offset).map_err(|_| ZlibZipError::Zip64Unsupported)?;
    let cd_size_usize = usize::try_from(cd_size).map_err(|_| ZlibZipError::Zip64Unsupported)?;
    let cd_end = cd_start
        .checked_add(cd_size_usize)
        .ok_or(ZlibZipError::InvalidZipSignature)?;
    if cd_end > eocd {
        return Err(ZlibZipError::InvalidZipSignature);
    }

    let mut out = Vec::with_capacity(entry_count.min(256));
    let mut seen_lower: HashSet<String> = HashSet::with_capacity(entry_count.min(256));
    let mut cumulative_uncompressed: usize = 0;
    let mut cursor = cd_start;

    for _ in 0..entry_count {
        let header_end = cursor.checked_add(46).ok_or(ZlibZipError::UnexpectedEof)?;
        if header_end > cd_end {
            return Err(ZlibZipError::UnexpectedEof);
        }
        if read_u32_le(bytes, cursor)? != ZIP_CENTRAL_HEADER_SIG {
            return Err(ZlibZipError::InvalidZipSignature);
        }
        let version_made_by = read_u16_le(bytes, cursor + 4)?;
        let gp_flag = read_u16_le(bytes, cursor + 8)?;
        let method = read_u16_le(bytes, cursor + 10)?;
        let expected_crc = read_u32_le(bytes, cursor + 16)?;
        let comp_size = read_u32_le(bytes, cursor + 20)?;
        let uncomp_size = read_u32_le(bytes, cursor + 24)?;
        let name_len = usize::from(read_u16_le(bytes, cursor + 28)?);
        let extra_len = usize::from(read_u16_le(bytes, cursor + 30)?);
        let comment_len = usize::from(read_u16_le(bytes, cursor + 32)?);
        let ext_attr = read_u32_le(bytes, cursor + 38)?;
        let local_offset = read_u32_le(bytes, cursor + 42)?;

        if (gp_flag & 0x0001) != 0 {
            return Err(ZlibZipError::EncryptedEntryUnsupported);
        }
        if comp_size == 0xFFFF_FFFF || uncomp_size == 0xFFFF_FFFF || local_offset == 0xFFFF_FFFF {
            return Err(ZlibZipError::Zip64Unsupported);
        }

        let name_start = header_end;
        let name_end = name_start
            .checked_add(name_len)
            .ok_or(ZlibZipError::UnexpectedEof)?;
        let next_cursor = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .ok_or(ZlibZipError::UnexpectedEof)?;
        if next_cursor > cd_end {
            return Err(ZlibZipError::UnexpectedEof);
        }

        let name_bytes = bytes
            .get(name_start..name_end)
            .ok_or(ZlibZipError::UnexpectedEof)?;
        let name = core::str::from_utf8(name_bytes)
            .map_err(|_| ZlibZipError::InvalidUtf8)?
            .to_owned();
        cursor = next_cursor;

        // Reject Unix symlinks (version_made_by high byte == 3 (Unix) and mode == 0o120000).
        let host_os = version_made_by >> 8;
        let unix_mode = (ext_attr >> 16) & 0xF000;
        if host_os == 3 && unix_mode == 0xA000 {
            return Err(ZlibZipError::SymlinkEntryForbidden(name));
        }

        // Skip explicit directory entries (`name/`), still checking for traversal!
        if name.ends_with('/') {
            let trimmed = name.trim_end_matches('/');
            if !trimmed.is_empty() && !is_safe_zip_entry_name(trimmed) {
                return Err(ZlibZipError::UnsafeEntryName(name));
            }
            continue;
        }

        if !is_safe_zip_entry_name(&name) {
            return Err(ZlibZipError::UnsafeEntryName(name));
        }

        // FAT32 case-insensitive duplicate guard (`PLG-P1-28`).
        let lower = name.to_ascii_lowercase();
        if !seen_lower.insert(lower) {
            return Err(ZlibZipError::DuplicateEntryName(name));
        }

        let declared_uncomp =
            usize::try_from(uncomp_size).map_err(|_| ZlibZipError::Zip64Unsupported)?;
        let projected = cumulative_uncompressed.saturating_add(declared_uncomp);
        if projected > limits.max_total_uncompressed {
            return Err(ZlibZipError::InflateCapExceeded {
                limit: limits.max_total_uncompressed,
                actual: projected,
            });
        }

        // Parse Local File Header and extract payload.
        let lfh = usize::try_from(local_offset).map_err(|_| ZlibZipError::Zip64Unsupported)?;
        let lfh_header_end = lfh
            .checked_add(30)
            .ok_or(ZlibZipError::InvalidZipSignature)?;
        if lfh_header_end > bytes.len() || read_u32_le(bytes, lfh)? != ZIP_LOCAL_HEADER_SIG {
            return Err(ZlibZipError::InvalidZipSignature);
        }
        let lfh_name_len = usize::from(read_u16_le(bytes, lfh + 26)?);
        let lfh_extra_len = usize::from(read_u16_le(bytes, lfh + 28)?);
        let data_start = lfh
            .checked_add(30)
            .and_then(|v| v.checked_add(lfh_name_len))
            .and_then(|v| v.checked_add(lfh_extra_len))
            .ok_or(ZlibZipError::InvalidZipSignature)?;
        let comp_len = usize::try_from(comp_size).map_err(|_| ZlibZipError::Zip64Unsupported)?;
        let data_end = data_start
            .checked_add(comp_len)
            .ok_or(ZlibZipError::InvalidZipSignature)?;
        let comp_slice = bytes
            .get(data_start..data_end)
            .ok_or(ZlibZipError::UnexpectedEof)?;

        let remaining_budget = limits
            .max_total_uncompressed
            .saturating_sub(cumulative_uncompressed);
        let data = match method {
            ZIP_METHOD_STORED => {
                if comp_slice.len() > remaining_budget {
                    return Err(ZlibZipError::InflateCapExceeded {
                        limit: limits.max_total_uncompressed,
                        actual: cumulative_uncompressed.saturating_add(comp_slice.len()),
                    });
                }
                comp_slice.to_vec()
            }
            ZIP_METHOD_DEFLATE => {
                inflate_raw(comp_slice, remaining_budget).map_err(|err| match err {
                    ZlibZipError::InflateCapExceeded { actual, .. } => {
                        ZlibZipError::InflateCapExceeded {
                            limit: limits.max_total_uncompressed,
                            actual: cumulative_uncompressed.saturating_add(actual),
                        }
                    }
                    other => other,
                })?
            }
            other => return Err(ZlibZipError::UnsupportedZipMethod(other)),
        };

        if data.len() != declared_uncomp {
            return Err(ZlibZipError::SizeMismatch {
                expected: declared_uncomp,
                actual: data.len(),
            });
        }
        let actual_crc = crc32_ieee(&data);
        if actual_crc != expected_crc {
            return Err(ZlibZipError::Crc32Mismatch {
                expected: expected_crc,
                actual: actual_crc,
            });
        }

        cumulative_uncompressed = cumulative_uncompressed.saturating_add(data.len());
        out.push(ZipEntry { name, data });
    }

    Ok(out)
}

/// Writes `entries` into a deterministic PKWARE ZIP archive (choosing Deflate when smaller
/// than Stored, enforcing safe entry names and case-insensitive uniqueness).
pub fn write_zip(entries: &[ZipEntry]) -> Result<Vec<u8>, ZlibZipError> {
    if entries.len() > DEFAULT_MAX_ZIP_ENTRIES {
        return Err(ZlibZipError::TooManyZipEntries {
            limit: DEFAULT_MAX_ZIP_ENTRIES,
            actual: entries.len(),
        });
    }

    let mut seen_lower: HashSet<String> = HashSet::with_capacity(entries.len());
    let mut out = Vec::new();
    let mut central_dir = Vec::new();

    for entry in entries {
        if !is_safe_zip_entry_name(&entry.name) {
            return Err(ZlibZipError::UnsafeEntryName(entry.name.clone()));
        }
        if !seen_lower.insert(entry.name.to_ascii_lowercase()) {
            return Err(ZlibZipError::DuplicateEntryName(entry.name.clone()));
        }

        let crc = crc32_ieee(&entry.data);
        let deflated = deflate_raw(&entry.data);
        let (method, payload): (u16, &[u8]) = if deflated.len() < entry.data.len() {
            (ZIP_METHOD_DEFLATE, deflated.as_slice())
        } else {
            (ZIP_METHOD_STORED, entry.data.as_slice())
        };

        let local_offset = u32::try_from(out.len()).map_err(|_| ZlibZipError::Zip64Unsupported)?;
        let comp_len = u32::try_from(payload.len()).map_err(|_| ZlibZipError::Zip64Unsupported)?;
        let uncomp_len =
            u32::try_from(entry.data.len()).map_err(|_| ZlibZipError::Zip64Unsupported)?;
        let name_bytes = entry.name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .map_err(|_| ZlibZipError::UnsafeEntryName(entry.name.clone()))?;

        // Local File Header (30 bytes + name)
        out.extend_from_slice(&ZIP_LOCAL_HEADER_SIG.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed: 2.0
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 filename flag
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0x0021u16.to_le_bytes()); // mod date (1980-01-01)
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&comp_len.to_le_bytes());
        out.extend_from_slice(&uncomp_len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(payload);

        // Central Directory Header (46 bytes + name)
        central_dir.extend_from_slice(&ZIP_CENTRAL_HEADER_SIG.to_le_bytes());
        central_dir.extend_from_slice(&0x0314u16.to_le_bytes()); // Unix + 2.0
        central_dir.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central_dir.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        central_dir.extend_from_slice(&method.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0x0021u16.to_le_bytes());
        central_dir.extend_from_slice(&crc.to_le_bytes());
        central_dir.extend_from_slice(&comp_len.to_le_bytes());
        central_dir.extend_from_slice(&uncomp_len.to_le_bytes());
        central_dir.extend_from_slice(&name_len.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central_dir.extend_from_slice(&(0o100644u32 << 16).to_le_bytes()); // regular file mode
        central_dir.extend_from_slice(&local_offset.to_le_bytes());
        central_dir.extend_from_slice(name_bytes);
    }

    let cd_offset = u32::try_from(out.len()).map_err(|_| ZlibZipError::Zip64Unsupported)?;
    let cd_size = u32::try_from(central_dir.len()).map_err(|_| ZlibZipError::Zip64Unsupported)?;
    let count = u16::try_from(entries.len()).map_err(|_| ZlibZipError::Zip64Unsupported)?;

    out.extend_from_slice(&central_dir);

    // End of Central Directory (22 bytes)
    out.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk num
    out.extend_from_slice(&0u16.to_le_bytes()); // cd disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_ieee_and_adler32_match_rfc_standard_vectors() {
        assert_eq!(crc32_ieee(b""), 0x0000_0000);
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);

        assert_eq!(adler32(b""), 0x0000_0001);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn zlib_roundtrip_compresses_repetitive_and_incompressible_payloads() {
        let repetitive = b"SP16LIVE_VALUETREE_STEP_LOCK_".repeat(400);
        let z = zlib_compress(&repetitive);
        assert!(looks_like_zlib(&z));
        assert!(
            z.len() < repetitive.len() / 10,
            "expected strong LZ77 ratio"
        );
        assert_eq!(zlib_decompress(&z, MAX_INFLATE_BYTES), Ok(repetitive));

        // Empty payload
        let z_empty = zlib_compress(b"");
        assert_eq!(zlib_decompress(&z_empty, 16), Ok(Vec::new()));

        // Pseudo-random incompressible bytes (exercises stored block fallback)
        let mut prng = 0x1234_5678u32;
        let mut noisy = Vec::with_capacity(2048);
        for _ in 0..2048 {
            prng = prng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            noisy.push((prng >> 24) as u8);
        }
        let z_noisy = zlib_compress(&noisy);
        assert_eq!(zlib_decompress(&z_noisy, MAX_INFLATE_BYTES), Ok(noisy));
    }

    #[test]
    fn zlib_decompress_aborts_zip_bomb_inside_inflate_loop() {
        // Compress 1 MiB of zeroes into a ~6.6 KiB zlib stream (150x+ ratio) and enforce a 4 KiB cap!
        let bomb_plain = vec![0u8; 1024 * 1024];
        let bomb_zlib = zlib_compress(&bomb_plain);
        assert!(
            bomb_zlib.len() < 8_192,
            "bomb should be tiny on wire (got {} B)",
            bomb_zlib.len()
        );

        let res = zlib_decompress(&bomb_zlib, 4_096);
        assert!(
            matches!(
                res,
                Err(ZlibZipError::InflateCapExceeded { limit: 4_096, .. })
            ),
            "expected immediate InflateCapExceeded, got {res:?}"
        );
    }

    #[test]
    fn zlib_decompress_rejects_bad_adler_and_trailing_bytes() {
        let mut z = zlib_compress(b"TORAIZ SP-16");
        let last = z.len() - 1;
        z[last] ^= 0x01;
        assert!(matches!(
            zlib_decompress(&z, 1024),
            Err(ZlibZipError::Adler32Mismatch { .. })
        ));
        z[last] ^= 0x01;
        z.push(0x00);
        assert_eq!(zlib_decompress(&z, 1024), Err(ZlibZipError::TrailingBytes));
    }

    #[test]
    fn zip_roundtrip_and_security_rejections() {
        let entries = vec![
            ZipEntry {
                name: "project.prj".to_owned(),
                data: zlib_compress(
                    b"ProjectData_binary_tree_payload_0123456789"
                        .repeat(20)
                        .as_slice(),
                ),
            },
            ZipEntry {
                name: "samples/kick.wav".to_owned(),
                data: vec![0x52, 0x49, 0x46, 0x46, 0x24, 0x00, 0x00, 0x00],
            },
        ];

        let archive = write_zip(&entries);
        assert!(archive.is_ok());
        let Ok(archive) = archive else { return };
        assert!(looks_like_zip(&archive));

        let decoded = read_zip(&archive, ZipLimits::default());
        assert_eq!(decoded, Ok(entries));

        // Path traversal and case-insensitive duplicates rejected on write
        assert!(matches!(
            write_zip(&[ZipEntry {
                name: "../escape.prj".to_owned(),
                data: vec![1]
            }]),
            Err(ZlibZipError::UnsafeEntryName(_))
        ));
        assert!(matches!(
            write_zip(&[
                ZipEntry {
                    name: "Samples/Kick.wav".to_owned(),
                    data: vec![1]
                },
                ZipEntry {
                    name: "samples/kick.wav".to_owned(),
                    data: vec![2]
                },
            ]),
            Err(ZlibZipError::DuplicateEntryName(_))
        ));

        // Tight cumulative cap aborts zip bomb cleanly
        let bomb_zip = write_zip(&[ZipEntry {
            name: "project.prj".to_owned(),
            data: vec![0xAA; 131_072],
        }]);
        assert!(bomb_zip.is_ok());
        if let Ok(bz) = bomb_zip {
            let capped = read_zip(
                &bz,
                ZipLimits {
                    max_entries: 16,
                    max_total_uncompressed: 4_096,
                },
            );
            assert!(matches!(
                capped,
                Err(ZlibZipError::InflateCapExceeded { limit: 4_096, .. })
            ));
        }
    }

    #[test]
    fn zlib_decompress_decodes_real_rfc1951_dynamic_huffman_stream() {
        // Real RFC 1950/1951 BTYPE=10 (Dynamic Huffman) zlib stream generated by standard zlib.
        const ZLIB_DYNAMIC: [u8; 78] = [
            120, 218, 237, 202, 185, 1, 128, 32, 12, 0, 192, 153, 108, 236, 195, 19, 64, 12, 143,
            1, 17, 155, 236, 191, 133, 51, 216, 115, 245, 113, 217, 118, 49, 51, 1, 5, 45, 190, 35,
            18, 36, 105, 150, 155, 128, 207, 195, 68, 126, 93, 190, 117, 188, 166, 75, 93, 31, 117,
            34, 117, 21, 234, 99, 169, 65, 40, 195, 158, 188, 218, 106, 191, 218, 7, 130, 212, 189,
            25,
        ];
        assert_eq!((ZLIB_DYNAMIC[2] >> 1) & 3, 2); // BTYPE = 10 (Dynamic Huffman)
        let mut expected = b"SP16_DYNAMIC_HUFFMAN_TEST_".to_vec();
        for i in 0..600usize {
            expected.push(b'A' + ((i * 7 + i / 3) % 26) as u8);
        }
        assert_eq!(zlib_decompress(&ZLIB_DYNAMIC, 4_096), Ok(expected));
    }

    #[test]
    fn vltrgzip_container_emits_magic_and_level1_zlib_header_and_enforces_cap() {
        let payload = b"ProjectData\0stock-pioneer-payload-repeated-repeated-repeated";
        let packed = zlib_compress_vltrgzip(payload);
        assert!(packed.starts_with(b"vltrgzip"));
        assert_eq!(&packed[8..10], &[0x78, 0x01]);
        assert!(looks_like_vltrgzip(&packed));
        assert!(!looks_like_raw_zlib(&packed));
        assert!(looks_like_zlib(&packed));
        assert_eq!(
            zlib_decompress_vltrgzip(&packed, 1_024),
            Ok(payload.to_vec())
        );
        assert_eq!(
            zlib_decompress_vltrgzip(b"wronghdr\x78\x01\x03\x00\x00\x00\x00\x01", 1_024),
            Err(ZlibZipError::InvalidZlibHeader)
        );
        assert!(matches!(
            zlib_decompress_vltrgzip(&packed, 8),
            Err(ZlibZipError::InflateCapExceeded { limit: 8, .. })
        ));
    }
}
