//! Pure-Rust zero-dependency RGBA8 PNG encoder (`IHDR` + uncompressed zlib `IDAT` + `IEND`).
//!
//! Uses standard IEEE 802.3 CRC-32 (`0xEDB88320`) and RFC 1950/1951 stored deflate
//! blocks with Adler-32 checksum so every PNG is 100% standards-compliant and
//! deterministic with zero external crate dependencies.

use crate::RenderError;

pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

const MAX_STORED_BLOCK: usize = 65_535;
const ADLER_MOD: u32 = 65_521;

/// Computes IEEE 802.3 CRC-32 over `(chunk_type, chunk_data)`.
pub fn crc32_chunk(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Computes RFC 1950 Adler-32 checksum over an uncompressed byte slice.
pub fn adler32(bytes: &[u8]) -> u32 {
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in bytes {
        s1 = (s1 + u32::from(b)) % ADLER_MOD;
        s2 = (s2 + s1) % ADLER_MOD;
    }
    (s2 << 16) | s1
}

fn push_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) -> Result<(), RenderError> {
    let len = u32::try_from(data.len()).map_err(|_| RenderError::InvalidDimensions)?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_chunk(chunk_type, data);
    out.extend_from_slice(&crc.to_be_bytes());
    Ok(())
}

/// Encodes an RGBA8 (`width * height * 4` bytes) framebuffer into a valid PNG byte stream.
pub fn encode_png_rgba8(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, RenderError> {
    if width == 0 || height == 0 {
        return Err(RenderError::InvalidDimensions);
    }
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or(RenderError::InvalidDimensions)?;
    let expected_len = row_bytes
        .checked_mul(height as usize)
        .ok_or(RenderError::InvalidDimensions)?;
    if rgba.len() != expected_len {
        return Err(RenderError::InvalidFramebufferSize {
            expected: expected_len,
            actual: rgba.len(),
        });
    }

    // Build filtered scanlines (filter type 0 = None per row).
    let scanline_len = row_bytes
        .checked_add(1)
        .ok_or(RenderError::InvalidDimensions)?;
    let raw_len = scanline_len
        .checked_mul(height as usize)
        .ok_or(RenderError::InvalidDimensions)?;
    let mut raw = Vec::with_capacity(raw_len);
    for y in 0..(height as usize) {
        raw.push(0x00);
        let row_start = y * row_bytes;
        raw.extend_from_slice(&rgba[row_start..row_start + row_bytes]);
    }

    // Wrap filtered scanlines in a standards-compliant zlib stream using stored deflate blocks.
    let block_count = raw.len().div_ceil(MAX_STORED_BLOCK);
    let mut zlib = Vec::with_capacity(2 + raw.len() + block_count * 5 + 4);
    zlib.push(0x78); // CMF: deflate, 32 KiB window
    zlib.push(0x01); // FLG: no dict, check bits ((0x78*256 + 0x01) % 31 == 0)

    let mut offset = 0usize;
    while offset < raw.len() {
        let remaining = raw.len() - offset;
        let chunk_len = remaining.min(MAX_STORED_BLOCK);
        let is_final = offset + chunk_len == raw.len();
        zlib.push(if is_final { 0x01 } else { 0x00 });
        let len_u16 = chunk_len as u16;
        let nlen_u16 = !len_u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&nlen_u16.to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }

    let checksum = adler32(&raw);
    zlib.extend_from_slice(&checksum.to_be_bytes());

    // Assemble PNG chunks: Signature + IHDR + IDAT + IEND.
    let mut out = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    out.extend_from_slice(&PNG_SIGNATURE);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type: Truecolor with alpha (RGBA)
    ihdr[10] = 0; // compression method
    ihdr[11] = 0; // filter method
    ihdr[12] = 0; // interlace: none
    push_chunk(&mut out, b"IHDR", &ihdr)?;
    push_chunk(&mut out, b"IDAT", &zlib)?;
    push_chunk(&mut out, b"IEND", &[])?;

    Ok(out)
}
