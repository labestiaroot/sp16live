//! Pure `#![no_std]`, `#![forbid(unsafe_code)]` Pioneer Pro DJ Link UDP (`50000..=50002`)
//! zero-allocation packet parser, encoder, and `SyncGuard` / `STAGE_LOCK` protection.
//!
//! Reference contracts:
//! - `docs/00-inception/PRD-SP16LIVE-V3-RUST.md` (`WF-17`)
//! - `docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md` (`TM-V3-12`, `STAGE_LOCK`)
//! - `docs/reference/hal-contract/hal-symbols-catalog.json` (`SP16_PDJL_*`, `SYNC_GUARD`)
//!
//! Safety guarantees:
//! - Zero heap allocation and zero unchecked slicing (`parse_packet` is fuzz-resistant
//!   against empty, truncated, malformed, or oversized UDP datagrams).
//! - `SyncGuard` defaults to `stage_lock = true` and `sync_guard_enabled = true`,
//!   rejecting accidental tempo/transport hijacks, out-of-range BPMs (`< 40.0` or
//!   `> 220.0` BPM), sudden `> 15%` relative jumps, and UDP floods (`> 200 pkt / 5 ms`).

/// Pioneer Pro DJ Link 10-byte protocol magic header (`"Qspt1WmJOL"`).
pub const PRO_DJ_LINK_MAGIC: &[u8; 10] = b"Qspt1WmJOL";
pub const PRO_DJ_LINK_MAGIC_LEN: usize = 10;

/// UDP port for Pro DJ Link Keep-Alive / device announce packets.
pub const PRO_DJ_LINK_KEEPALIVE_PORT: u16 = 50000;
/// UDP port for Pro DJ Link Beat / tempo sync packets.
pub const PRO_DJ_LINK_BEAT_PORT: u16 = 50001;
/// UDP port for Pro DJ Link CDJ / player status packets.
pub const PRO_DJ_LINK_STATUS_PORT: u16 = 50002;

/// Fixed 20-byte ASCII NUL-padded device name length in Pro DJ Link packets.
pub const PRO_DJ_LINK_NAME_LEN: usize = 20;

/// Standard encoded Keep-Alive packet length (`0x36` = 54 bytes).
pub const PRO_DJ_LINK_KEEPALIVE_LEN: usize = 54;
/// Standard encoded Beat packet length (`0x60` = 96 bytes).
pub const PRO_DJ_LINK_BEAT_LEN: usize = 96;
/// Minimum Status packet length containing flags (`0x89`), pitch (`0x8C..0x90`), and BPM (`0x92..0x94`).
pub const PRO_DJ_LINK_STATUS_MIN_LEN: usize = 148;
/// Maximum accepted Pro DJ Link UDP datagram length (oversized packets rejected early).
pub const PRO_DJ_LINK_MAX_PACKET_LEN: usize = 1024;

/// Packet subtype byte at offset `0x0A` for Keep-Alive (`50000`).
pub const PRO_DJ_LINK_SUBTYPE_KEEPALIVE: u8 = 0x06;
/// Packet subtype byte at offset `0x0A` for Beat (`50001`).
pub const PRO_DJ_LINK_SUBTYPE_BEAT: u8 = 0x28;
/// Packet subtype byte at offset `0x0A` for CDJ Status (`50002`).
pub const PRO_DJ_LINK_SUBTYPE_STATUS: u8 = 0x0A;

/// Neutral `0.00%` pitch value in Pioneer Pro DJ Link packets (`0x0010_0000`).
pub const PRO_DJ_LINK_NEUTRAL_PITCH: u32 = 0x0010_0000;
/// Pioneer sentinel value for unknown / unloaded track BPM (`0xFFFF`).
pub const PRO_DJ_LINK_UNKNOWN_BPM_X100: u16 = 0xFFFF;

/// Status flags bitmask (`0x89`) indicating deck playback is active.
pub const PRO_DJ_LINK_STATUS_FLAG_PLAYING: u8 = 0x40;
/// Status flags bitmask (`0x89`) indicating deck is current Tempo Master.
pub const PRO_DJ_LINK_STATUS_FLAG_MASTER: u8 = 0x20;

/// Minimum guarded BPM in hundredths (`40.00 BPM`, `TM-V3-12`).
pub const SYNC_GUARD_MIN_BPM_X100: u16 = 4_000;
/// Maximum guarded BPM in hundredths (`220.00 BPM`, `TM-V3-12`).
pub const SYNC_GUARD_MAX_BPM_X100: u16 = 22_000;
/// Maximum allowed single-step relative BPM jump percentage (`<= 15%` of current BPM).
pub const SYNC_GUARD_MAX_STEP_PERCENT: u16 = 15;

/// Maximum Pro DJ Link packets accepted per flood window (`TM-V3-12`: `<= 200 pkt / 5 ms`).
pub const PRO_DJ_LINK_FLOOD_MAX_PKTS: u16 = 200;
/// Flood-limiter window duration in microseconds (`5 ms`).
pub const PRO_DJ_LINK_FLOOD_WINDOW_US: u64 = 5_000;

const SUBTYPE_OFFSET: usize = 0x0A;
const KEEPALIVE_NAME_OFFSET: usize = 0x0C;
const KEEPALIVE_DEVICE_NUM_OFFSET: usize = 0x24;
const KEEPALIVE_IPV4_OFFSET: usize = 0x2C;

const BEAT_NAME_OFFSET: usize = 0x0B;
const BEAT_DEVICE_NUM_OFFSET: usize = 0x21;
const BEAT_NEXT_MS_OFFSET: usize = 0x24;
const BEAT_PITCH_OFFSET: usize = 0x54;
const BEAT_BPM_OFFSET: usize = 0x5A;
const BEAT_IN_BAR_OFFSET: usize = 0x5C;
const BEAT_TRAILER_DEVICE_NUM_OFFSET: usize = 0x5F;

const STATUS_NAME_OFFSET: usize = 0x0B;
const STATUS_DEVICE_NUM_OFFSET: usize = 0x21;
const STATUS_FLAGS_OFFSET: usize = 0x89;
const STATUS_PITCH_OFFSET: usize = 0x8C;
const STATUS_BPM_OFFSET: usize = 0x92;

/// Master selection mode (B3-20).
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum MasterSelectMode {
    #[default]
    Auto,
    Player(u8),
}

/// Decoded zero-allocation Pioneer Pro DJ Link UDP packet.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ProDjLinkPacket {
    KeepAlive {
        device_num: u8,
        ip_v4: [u8; 4],
        name: [u8; PRO_DJ_LINK_NAME_LEN],
    },
    Beat {
        device_num: u8,
        bpm_x100: u16,
        beat_in_bar: u8,
        next_beat_ms: u32,
        /// B3-19: parsed `next_bar_ms` from beat packets when present.
        next_bar_ms: Option<u32>,
    },
    Status {
        device_num: u8,
        playing: bool,
        master: bool,
        bpm_x100: u16,
        pitch_raw: u32,
        /// B3-19: parsed beat number from 212-byte status packets.
        beat_number: Option<u32>,
        /// B3-19: parsed beat-in-bar from 212-byte status packets.
        beat_in_bar: Option<u8>,
    },
}

impl ProDjLinkPacket {
    /// Returns the clean ASCII prefix (up to the first NUL or non-ASCII byte) of a fixed
    /// 20-byte Pro DJ Link device name without allocating or panicking.
    pub fn name_as_ascii(name: &[u8; PRO_DJ_LINK_NAME_LEN]) -> &str {
        let mut len = 0;
        while len < name.len() {
            let b = name[len];
            if b == 0 || !b.is_ascii() {
                break;
            }
            len += 1;
        }
        core::str::from_utf8(&name[..len]).unwrap_or("")
    }
}

/// Validation and wire-format errors returned by [`parse_packet`] and packet encoders.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ProDjLinkError {
    UnsupportedPort(u16),
    PacketTooShort { actual: usize, min: usize },
    PacketTooLarge { actual: usize, max: usize },
    InvalidMagic,
    UnexpectedSubtype { expected: u8, actual: u8 },
    InvalidDeviceNum(u8),
    InvalidBeatInBar(u8),
}

/// Guardrail rejections returned by [`SyncGuard`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SyncGuardError {
    /// `STAGE_LOCK = true` blocked an external tempo or transport mutation.
    StageLocked,
    /// Incoming BPM is outside the permitted range (`< 40.0` / `> 220.0` BPM, or `0`/`0xFFFF`).
    BpmOutOfRange { bpm_x100: u16 },
    /// Incoming BPM deviates by more than `15%` from the current tempo while `SYNC_GUARD` is enabled.
    BpmJumpRejected {
        current_bpm_x100: u16,
        incoming_bpm_x100: u16,
        delta_x100: u16,
    },
    /// Packet flood rate exceeded `200 pkt / 5 ms` (`TM-V3-12`).
    FloodRateExceeded,
}

#[inline]
fn read_be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Parses a raw Pro DJ Link UDP datagram for `port` (`50000`, `50001`, or `50002`)
/// with zero heap allocations and strict length, magic, subtype, and bounds validation.
pub fn parse_packet(port: u16, bytes: &[u8]) -> Result<ProDjLinkPacket, ProDjLinkError> {
    if bytes.len() > PRO_DJ_LINK_MAX_PACKET_LEN {
        return Err(ProDjLinkError::PacketTooLarge {
            actual: bytes.len(),
            max: PRO_DJ_LINK_MAX_PACKET_LEN,
        });
    }

    let (expected_subtype, min_len, allow_mixer_29) = match port {
        PRO_DJ_LINK_KEEPALIVE_PORT => (
            PRO_DJ_LINK_SUBTYPE_KEEPALIVE,
            PRO_DJ_LINK_KEEPALIVE_LEN,
            false,
        ),
        PRO_DJ_LINK_BEAT_PORT => (PRO_DJ_LINK_SUBTYPE_BEAT, PRO_DJ_LINK_BEAT_LEN, false),
        PRO_DJ_LINK_STATUS_PORT => (PRO_DJ_LINK_SUBTYPE_STATUS, PRO_DJ_LINK_STATUS_MIN_LEN, true),
        other => return Err(ProDjLinkError::UnsupportedPort(other)),
    };

    if bytes.len() < PRO_DJ_LINK_MAGIC_LEN {
        return Err(ProDjLinkError::PacketTooShort {
            actual: bytes.len(),
            min: min_len,
        });
    }

    if bytes.get(..PRO_DJ_LINK_MAGIC_LEN) != Some(PRO_DJ_LINK_MAGIC.as_slice()) {
        return Err(ProDjLinkError::InvalidMagic);
    }

    let subtype = match bytes.get(SUBTYPE_OFFSET) {
        Some(&b) => b,
        None => {
            return Err(ProDjLinkError::PacketTooShort {
                actual: bytes.len(),
                min: min_len,
            });
        }
    };

    if subtype != expected_subtype && !(allow_mixer_29 && subtype == 0x29) {
        return Err(ProDjLinkError::UnexpectedSubtype {
            expected: expected_subtype,
            actual: subtype,
        });
    }

    if bytes.len() < min_len {
        return Err(ProDjLinkError::PacketTooShort {
            actual: bytes.len(),
            min: min_len,
        });
    }

    match port {
        PRO_DJ_LINK_KEEPALIVE_PORT => {
            let device_num = match bytes.get(KEEPALIVE_DEVICE_NUM_OFFSET) {
                Some(&n) if n != 0 => n,
                Some(&n) => return Err(ProDjLinkError::InvalidDeviceNum(n)),
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };

            let ip_slice = match bytes.get(KEEPALIVE_IPV4_OFFSET..KEEPALIVE_IPV4_OFFSET + 4) {
                Some(s) => s,
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };
            let ip_v4 = [ip_slice[0], ip_slice[1], ip_slice[2], ip_slice[3]];

            let name_slice = match bytes
                .get(KEEPALIVE_NAME_OFFSET..KEEPALIVE_NAME_OFFSET + PRO_DJ_LINK_NAME_LEN)
            {
                Some(s) => s,
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };
            let mut name = [0u8; PRO_DJ_LINK_NAME_LEN];
            name.copy_from_slice(name_slice);

            Ok(ProDjLinkPacket::KeepAlive {
                device_num,
                ip_v4,
                name,
            })
        }
        PRO_DJ_LINK_BEAT_PORT => {
            let device_num = match bytes.get(BEAT_DEVICE_NUM_OFFSET) {
                Some(&n) if n != 0 => n,
                Some(&n) => return Err(ProDjLinkError::InvalidDeviceNum(n)),
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };

            let next_beat_ms = match read_be_u32(bytes, BEAT_NEXT_MS_OFFSET) {
                Some(v) => v,
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };

            let bpm_x100 = match read_be_u16(bytes, BEAT_BPM_OFFSET) {
                Some(v) => v,
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };

            let beat_in_bar = match bytes.get(BEAT_IN_BAR_OFFSET) {
                Some(&b) if (1..=4).contains(&b) => b,
                Some(&b) => return Err(ProDjLinkError::InvalidBeatInBar(b)),
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };

            // B3-19: next_bar_ms is at 0x34 in Beat packets (2nd bar offset field) when available.
            let next_bar_ms = read_be_u32(bytes, 0x34);

            Ok(ProDjLinkPacket::Beat {
                device_num,
                bpm_x100,
                beat_in_bar,
                next_beat_ms,
                next_bar_ms,
            })
        }
        PRO_DJ_LINK_STATUS_PORT => {
            let device_num = match bytes.get(STATUS_DEVICE_NUM_OFFSET) {
                Some(&n) if n != 0 => n,
                Some(&n) => return Err(ProDjLinkError::InvalidDeviceNum(n)),
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };

            let flags = match bytes.get(STATUS_FLAGS_OFFSET) {
                Some(&f) => f,
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };

            let pitch_raw = match read_be_u32(bytes, STATUS_PITCH_OFFSET) {
                Some(v) => v,
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };

            let bpm_x100 = match read_be_u16(bytes, STATUS_BPM_OFFSET) {
                Some(v) => v,
                None => {
                    return Err(ProDjLinkError::PacketTooShort {
                        actual: bytes.len(),
                        min: min_len,
                    });
                }
            };

            // B3-19: optional 212-byte fields.
            let beat_number = if bytes.len() >= 212 {
                read_be_u32(bytes, 0xA0)
            } else {
                None
            };
            let beat_in_bar = if bytes.len() >= 212 {
                bytes.get(0xA6).copied().filter(|b| (1..=4).contains(b))
            } else {
                None
            };

            Ok(ProDjLinkPacket::Status {
                device_num,
                playing: (flags & PRO_DJ_LINK_STATUS_FLAG_PLAYING) != 0,
                master: (flags & PRO_DJ_LINK_STATUS_FLAG_MASTER) != 0,
                bpm_x100,
                pitch_raw,
                beat_number,
                beat_in_bar,
            })
        }
        other => Err(ProDjLinkError::UnsupportedPort(other)),
    }
}

/// Encodes a Pro DJ Link Keep-Alive packet (`54` bytes) into a caller-provided `[u8; 96]` buffer.
///
/// Returns `Ok(PRO_DJ_LINK_KEEPALIVE_LEN)` (`54`) representing the valid prefix to transmit on
/// UDP port `50000`.
pub fn encode_keepalive_packet(
    out: &mut [u8; PRO_DJ_LINK_BEAT_LEN],
    device_num: u8,
    ip_v4: [u8; 4],
    name: &[u8],
) -> Result<usize, ProDjLinkError> {
    if device_num == 0 {
        return Err(ProDjLinkError::InvalidDeviceNum(0));
    }

    *out = [0u8; PRO_DJ_LINK_BEAT_LEN];
    out[..PRO_DJ_LINK_MAGIC_LEN].copy_from_slice(PRO_DJ_LINK_MAGIC);
    out[SUBTYPE_OFFSET] = PRO_DJ_LINK_SUBTYPE_KEEPALIVE;
    out[0x0B] = 0x00;

    let copy_len = name.len().min(PRO_DJ_LINK_NAME_LEN);
    out[KEEPALIVE_NAME_OFFSET..KEEPALIVE_NAME_OFFSET + copy_len].copy_from_slice(&name[..copy_len]);

    out[0x20] = 0x01;
    out[0x21] = 0x02;
    let len_be = (PRO_DJ_LINK_KEEPALIVE_LEN as u16).to_be_bytes();
    out[0x22] = len_be[0];
    out[0x23] = len_be[1];
    out[KEEPALIVE_DEVICE_NUM_OFFSET] = device_num;
    out[0x25] = 0x01;
    out[KEEPALIVE_IPV4_OFFSET..KEEPALIVE_IPV4_OFFSET + 4].copy_from_slice(&ip_v4);
    out[0x30] = 0x01;
    out[0x34] = 0x01;

    Ok(PRO_DJ_LINK_KEEPALIVE_LEN)
}

/// Encodes a Pro DJ Link Beat packet (`96` bytes) into a caller-provided `[u8; 96]` buffer.
///
/// Returns `Ok(PRO_DJ_LINK_BEAT_LEN)` (`96`) for transmission on UDP port `50001`.
pub fn encode_beat_packet(
    out: &mut [u8; PRO_DJ_LINK_BEAT_LEN],
    device_num: u8,
    name: &[u8],
    bpm_x100: u16,
    beat_in_bar: u8,
    next_beat_ms: u32,
) -> Result<usize, ProDjLinkError> {
    if device_num == 0 {
        return Err(ProDjLinkError::InvalidDeviceNum(0));
    }
    if !(1..=4).contains(&beat_in_bar) {
        return Err(ProDjLinkError::InvalidBeatInBar(beat_in_bar));
    }

    *out = [0u8; PRO_DJ_LINK_BEAT_LEN];
    out[..PRO_DJ_LINK_MAGIC_LEN].copy_from_slice(PRO_DJ_LINK_MAGIC);
    out[SUBTYPE_OFFSET] = PRO_DJ_LINK_SUBTYPE_BEAT;

    let copy_len = name.len().min(PRO_DJ_LINK_NAME_LEN);
    out[BEAT_NAME_OFFSET..BEAT_NAME_OFFSET + copy_len].copy_from_slice(&name[..copy_len]);

    out[0x1F] = 0x01;
    out[0x20] = 0x00;
    out[BEAT_DEVICE_NUM_OFFSET] = device_num;
    // Remaining length after offset 0x24 = 60 bytes (`0x003C`).
    out[0x22] = 0x00;
    out[0x23] = 0x3C;

    out[BEAT_NEXT_MS_OFFSET..BEAT_NEXT_MS_OFFSET + 4].copy_from_slice(&next_beat_ms.to_be_bytes());
    out[0x28..0x2C].copy_from_slice(&next_beat_ms.saturating_mul(2).to_be_bytes());
    let beats_until_bar = u32::from(5 - beat_in_bar);
    out[0x2C..0x30].copy_from_slice(&next_beat_ms.saturating_mul(beats_until_bar).to_be_bytes());
    out[0x30..0x34].copy_from_slice(&next_beat_ms.saturating_mul(4).to_be_bytes());
    out[0x34..0x38].copy_from_slice(
        &next_beat_ms
            .saturating_mul(beats_until_bar.saturating_add(4))
            .to_be_bytes(),
    );
    out[0x38..0x3C].copy_from_slice(&next_beat_ms.saturating_mul(8).to_be_bytes());

    let mut i = 0x3C;
    while i < BEAT_PITCH_OFFSET {
        out[i] = 0xFF;
        i += 1;
    }

    out[BEAT_PITCH_OFFSET..BEAT_PITCH_OFFSET + 4]
        .copy_from_slice(&PRO_DJ_LINK_NEUTRAL_PITCH.to_be_bytes());
    out[BEAT_BPM_OFFSET..BEAT_BPM_OFFSET + 2].copy_from_slice(&bpm_x100.to_be_bytes());
    out[BEAT_IN_BAR_OFFSET] = beat_in_bar;
    out[BEAT_TRAILER_DEVICE_NUM_OFFSET] = device_num;

    Ok(PRO_DJ_LINK_BEAT_LEN)
}

/// Encodes a minimal valid Pro DJ Link CDJ Status packet (`148` bytes) into a caller-provided
/// `[u8; PRO_DJ_LINK_STATUS_MIN_LEN]` buffer for UDP port `50002`.
pub fn encode_status_packet(
    out: &mut [u8; PRO_DJ_LINK_STATUS_MIN_LEN],
    device_num: u8,
    name: &[u8],
    playing: bool,
    master: bool,
    bpm_x100: u16,
    pitch_raw: u32,
) -> Result<usize, ProDjLinkError> {
    if device_num == 0 {
        return Err(ProDjLinkError::InvalidDeviceNum(0));
    }

    *out = [0u8; PRO_DJ_LINK_STATUS_MIN_LEN];
    out[..PRO_DJ_LINK_MAGIC_LEN].copy_from_slice(PRO_DJ_LINK_MAGIC);
    out[SUBTYPE_OFFSET] = PRO_DJ_LINK_SUBTYPE_STATUS;

    let copy_len = name.len().min(PRO_DJ_LINK_NAME_LEN);
    out[STATUS_NAME_OFFSET..STATUS_NAME_OFFSET + copy_len].copy_from_slice(&name[..copy_len]);

    out[0x1F] = 0x01;
    out[0x20] = 0x03;
    out[STATUS_DEVICE_NUM_OFFSET] = device_num;
    let payload_len = (PRO_DJ_LINK_STATUS_MIN_LEN - 0x24) as u16;
    out[0x22..0x24].copy_from_slice(&payload_len.to_be_bytes());
    out[0x24] = device_num;

    let mut flags = 0u8;
    if playing {
        flags |= PRO_DJ_LINK_STATUS_FLAG_PLAYING;
    }
    if master {
        flags |= PRO_DJ_LINK_STATUS_FLAG_MASTER;
    }
    out[STATUS_FLAGS_OFFSET] = flags;
    out[STATUS_PITCH_OFFSET..STATUS_PITCH_OFFSET + 4].copy_from_slice(&pitch_raw.to_be_bytes());
    out[STATUS_BPM_OFFSET..STATUS_BPM_OFFSET + 2].copy_from_slice(&bpm_x100.to_be_bytes());

    Ok(PRO_DJ_LINK_STATUS_MIN_LEN)
}

/// Real-time `SYNC_GUARD` and `STAGE_LOCK` tempo/transport guardrail (`TM-V3-12`, `WF-17`).
///
/// Defaults to `stage_lock = true` and `sync_guard_enabled = true`:
/// - When `stage_lock == true`, all incoming network tempo changes and transport hijacks are
///   rejected with [`SyncGuardError::StageLocked`].
/// - When `sync_guard_enabled == true`, incoming BPM values outside `40.00..=220.00` BPM or
///   jumping by more than `15%` from the current tempo are rejected.
/// - Enforces `<= 200 pkt / 5 ms` flood capping via [`SyncGuard::check_packet_rate`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct SyncGuard {
    current_bpm_x100: u16,
    sync_guard_enabled: bool,
    stage_lock: bool,
    min_bpm_x100: u16,
    max_bpm_x100: u16,
    window_start_us: Option<u64>,
    window_packets: u16,
    master_mode: MasterSelectMode,
    allow_all_players: bool,
    master_device_num: u8,
    peer_expiry_us: u64,
}

impl SyncGuard {
    /// Creates a `SyncGuard` initialized to `initial_bpm_x100` (clamped into `40.00..=220.00 BPM`),
    /// with both `SYNC_GUARD` and `STAGE_LOCK` enabled by default.
    #[inline]
    pub const fn new(initial_bpm_x100: u16) -> Self {
        let clamped = if initial_bpm_x100 < SYNC_GUARD_MIN_BPM_X100 {
            SYNC_GUARD_MIN_BPM_X100
        } else if initial_bpm_x100 > SYNC_GUARD_MAX_BPM_X100 {
            SYNC_GUARD_MAX_BPM_X100
        } else {
            initial_bpm_x100
        };
        Self {
            current_bpm_x100: clamped,
            sync_guard_enabled: true,
            stage_lock: true,
            min_bpm_x100: SYNC_GUARD_MIN_BPM_X100,
            max_bpm_x100: SYNC_GUARD_MAX_BPM_X100,
            window_start_us: None,
            window_packets: 0,
            master_mode: MasterSelectMode::Auto,
            allow_all_players: true,
            master_device_num: 1,
            peer_expiry_us: 5_000_000,
        }
    }

    #[inline]
    pub const fn current_bpm_x100(&self) -> u16 {
        self.current_bpm_x100
    }

    #[inline]
    pub const fn is_stage_locked(&self) -> bool {
        self.stage_lock
    }

    #[inline]
    pub fn set_stage_lock(&mut self, locked: bool) {
        self.stage_lock = locked;
    }

    #[inline]
    pub const fn is_sync_guard_enabled(&self) -> bool {
        self.sync_guard_enabled
    }

    #[inline]
    pub fn set_sync_guard_enabled(&mut self, enabled: bool) {
        self.sync_guard_enabled = enabled;
    }

    #[inline]
    pub const fn master_select_mode(&self) -> MasterSelectMode {
        self.master_mode
    }

    #[inline]
    pub fn set_master_select_mode(&mut self, mode: MasterSelectMode) {
        self.master_mode = mode;
        if let MasterSelectMode::Player(p) = mode {
            if p != 0 {
                self.master_device_num = p;
            }
        }
    }

    #[inline]
    pub const fn master_device_num(&self) -> u8 {
        self.master_device_num
    }

    #[inline]
    pub fn set_master_device_num(&mut self, device_num: u8) {
        if device_num != 0 {
            self.master_device_num = device_num;
        }
    }

    #[inline]
    pub const fn allow_all_players(&self) -> bool {
        self.allow_all_players
    }

    #[inline]
    pub fn set_allow_all_players(&mut self, allow: bool) {
        self.allow_all_players = allow;
    }

    /// B3-20: configurable peer expiry (default 10_000 ms for this helper).
    #[inline]
    pub const fn with_peer_expiry_ms(mut self, ms: u32) -> Self {
        self.peer_expiry_us = (ms as u64).saturating_mul(1000);
        self
    }

    #[inline]
    pub const fn peer_expiry_us(&self) -> u64 {
        self.peer_expiry_us
    }

    /// Returns true if a peer seen at `last_seen_us` is still considered alive at `now_us`.
    #[inline]
    pub fn peer_is_alive(&self, last_seen_us: u64, now_us: u64) -> bool {
        let elapsed = now_us.wrapping_sub(last_seen_us) as i64;
        elapsed >= 0 && (elapsed as u64) <= self.peer_expiry_us
    }

    /// B3-18: whether this packet source is allowed by master selection policy.
    pub fn allows_source(&self, device_num: u8) -> bool {
        match self.master_mode {
            MasterSelectMode::Player(p) => p == device_num,
            MasterSelectMode::Auto => {
                if self.allow_all_players {
                    true
                } else {
                    device_num == self.master_device_num
                }
            }
        }
    }

    /// Updates the local baseline BPM (e.g. from local encoder input) while guarding against
    /// zero or sentinel (`0xFFFF`) values.
    pub fn set_current_bpm_x100(&mut self, bpm_x100: u16) -> Result<(), SyncGuardError> {
        if bpm_x100 == 0 || bpm_x100 == PRO_DJ_LINK_UNKNOWN_BPM_X100 {
            return Err(SyncGuardError::BpmOutOfRange { bpm_x100 });
        }
        if self.sync_guard_enabled && (bpm_x100 < self.min_bpm_x100 || bpm_x100 > self.max_bpm_x100)
        {
            return Err(SyncGuardError::BpmOutOfRange { bpm_x100 });
        }
        self.current_bpm_x100 = bpm_x100;
        Ok(())
    }

    /// Checks whether an external network transport control (Play/Stop/Master hijack) is permitted.
    #[inline]
    pub const fn allow_transport_change(&self) -> Result<(), SyncGuardError> {
        if self.stage_lock {
            Err(SyncGuardError::StageLocked)
        } else {
            Ok(())
        }
    }

    /// Validates an incoming external BPM update against `STAGE_LOCK` and `SYNC_GUARD` rules.
    ///
    /// On `Ok(accepted_bpm_x100)`, updates `self.current_bpm_x100`. On `Err(_)`, preserves
    /// `self.current_bpm_x100` untouched.
    pub fn evaluate_bpm(&mut self, incoming_bpm_x100: u16) -> Result<u16, SyncGuardError> {
        if self.stage_lock {
            return Err(SyncGuardError::StageLocked);
        }

        if incoming_bpm_x100 == 0 || incoming_bpm_x100 == PRO_DJ_LINK_UNKNOWN_BPM_X100 {
            return Err(SyncGuardError::BpmOutOfRange {
                bpm_x100: incoming_bpm_x100,
            });
        }

        if self.sync_guard_enabled {
            if incoming_bpm_x100 < self.min_bpm_x100 || incoming_bpm_x100 > self.max_bpm_x100 {
                return Err(SyncGuardError::BpmOutOfRange {
                    bpm_x100: incoming_bpm_x100,
                });
            }

            let delta_x100 = incoming_bpm_x100.abs_diff(self.current_bpm_x100);
            let max_step_x100 = ((u32::from(self.current_bpm_x100)
                * u32::from(SYNC_GUARD_MAX_STEP_PERCENT))
                / 100) as u16;
            if delta_x100 > max_step_x100 {
                return Err(SyncGuardError::BpmJumpRejected {
                    current_bpm_x100: self.current_bpm_x100,
                    incoming_bpm_x100,
                    delta_x100,
                });
            }
        }

        self.current_bpm_x100 = incoming_bpm_x100;
        Ok(incoming_bpm_x100)
    }

    /// Enforces the `TM-V3-12` Pro DJ Link UDP flood cap (`<= 200 pkt / 5 ms`) with
    /// wrap-safe monotonic microsecond timestamps.
    pub fn check_packet_rate(&mut self, now_us: u64) -> Result<(), SyncGuardError> {
        match self.window_start_us {
            None => {
                self.window_start_us = Some(now_us);
                self.window_packets = 1;
                Ok(())
            }
            Some(start) => {
                let elapsed = now_us.wrapping_sub(start) as i64;
                if elapsed >= PRO_DJ_LINK_FLOOD_WINDOW_US as i64 {
                    self.window_start_us = Some(now_us);
                    self.window_packets = 1;
                    Ok(())
                } else if self.window_packets >= PRO_DJ_LINK_FLOOD_MAX_PKTS {
                    Err(SyncGuardError::FloodRateExceeded)
                } else {
                    self.window_packets = self.window_packets.saturating_add(1);
                    Ok(())
                }
            }
        }
    }

    /// Evaluates a parsed [`ProDjLinkPacket`] against flood limiting, `STAGE_LOCK`, and `SYNC_GUARD`.
    ///
    /// - `KeepAlive`: passive discovery is allowed even under `STAGE_LOCK` (`Ok(None)`).
    /// - `Beat`: validates `bpm_x100` via [`Self::evaluate_bpm`].
    /// - `Status`: rejects if `STAGE_LOCK` is active; if `master`, validates `bpm_x100`.
    pub fn evaluate_packet(
        &mut self,
        packet: &ProDjLinkPacket,
        now_us: u64,
    ) -> Result<Option<u16>, SyncGuardError> {
        self.check_packet_rate(now_us)?;
        self.evaluate_packet_after_rate(packet)
    }

    /// Evaluates a parsed packet after the caller has already consumed the datagram's flood
    /// budget via [`Self::check_packet_rate`] (including malformed datagrams rejected before
    /// `parse_packet`).
    pub fn evaluate_packet_after_rate(
        &mut self,
        packet: &ProDjLinkPacket,
    ) -> Result<Option<u16>, SyncGuardError> {
        match *packet {
            ProDjLinkPacket::KeepAlive { .. } => Ok(None),
            ProDjLinkPacket::Beat {
                device_num,
                bpm_x100,
                ..
            } => {
                if !self.allows_source(device_num) {
                    return Ok(None);
                }
                self.evaluate_bpm(bpm_x100).map(Some)
            }
            ProDjLinkPacket::Status {
                device_num,
                master,
                bpm_x100,
                ..
            } => {
                self.allow_transport_change()?;
                if master && self.allows_source(device_num) {
                    self.evaluate_bpm(bpm_x100).map(Some)
                } else {
                    Ok(None)
                }
            }
        }
    }
}

impl Default for SyncGuard {
    #[inline]
    fn default() -> Self {
        Self::new(12_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keepalive_encode_and_parse_roundtrip() {
        let mut buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
        let ip = [169, 254, 16, 16];
        let encoded = encode_keepalive_packet(&mut buf, 2, ip, b"TORAIZ SP-16");
        assert_eq!(encoded, Ok(PRO_DJ_LINK_KEEPALIVE_LEN));

        let parsed = parse_packet(
            PRO_DJ_LINK_KEEPALIVE_PORT,
            &buf[..PRO_DJ_LINK_KEEPALIVE_LEN],
        );
        assert!(matches!(parsed, Ok(ProDjLinkPacket::KeepAlive { .. })));
        if let Ok(ProDjLinkPacket::KeepAlive {
            device_num,
            ip_v4,
            name,
        }) = parsed
        {
            assert_eq!(device_num, 2);
            assert_eq!(ip_v4, ip);
            assert_eq!(ProDjLinkPacket::name_as_ascii(&name), "TORAIZ SP-16");
        }

        // Full 20-byte non-NUL name and non-ASCII truncation handled safely.
        let full_name = *b"0123456789ABCDEFGHIJ";
        assert_eq!(
            ProDjLinkPacket::name_as_ascii(&full_name),
            "0123456789ABCDEFGHIJ"
        );
        let mut non_ascii = [0u8; PRO_DJ_LINK_NAME_LEN];
        non_ascii[0] = b'S';
        non_ascii[1] = b'P';
        non_ascii[2] = 0xFF;
        assert_eq!(ProDjLinkPacket::name_as_ascii(&non_ascii), "SP");

        // Full 96-byte buffer containing the keepalive prefix also parses cleanly.
        assert_eq!(parse_packet(PRO_DJ_LINK_KEEPALIVE_PORT, &buf), parsed);

        // Device 0 rejected.
        assert_eq!(
            encode_keepalive_packet(&mut buf, 0, ip, b"SP16"),
            Err(ProDjLinkError::InvalidDeviceNum(0))
        );
    }

    #[test]
    fn beat_encode_and_parse_roundtrip() {
        let mut buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
        let encoded = encode_beat_packet(&mut buf, 3, b"SP16-LIVE-V3", 12_850, 4, 466);
        assert_eq!(encoded, Ok(PRO_DJ_LINK_BEAT_LEN));

        let parsed = parse_packet(PRO_DJ_LINK_BEAT_PORT, &buf);
        assert_eq!(
            parsed,
            Ok(ProDjLinkPacket::Beat {
                device_num: 3,
                bpm_x100: 12_850,
                beat_in_bar: 4,
                next_beat_ms: 466,
                next_bar_ms: Some(2330),
            })
        );

        // Invalid beat_in_bar rejected at encode time and parse time.
        assert_eq!(
            encode_beat_packet(&mut buf, 1, b"SP16", 12_000, 0, 500),
            Err(ProDjLinkError::InvalidBeatInBar(0))
        );
        assert_eq!(
            encode_beat_packet(&mut buf, 1, b"SP16", 12_000, 5, 500),
            Err(ProDjLinkError::InvalidBeatInBar(5))
        );

        buf[BEAT_IN_BAR_OFFSET] = 5;
        assert_eq!(
            parse_packet(PRO_DJ_LINK_BEAT_PORT, &buf),
            Err(ProDjLinkError::InvalidBeatInBar(5))
        );
    }

    #[test]
    fn status_encode_and_parse_roundtrip() {
        let mut buf = [0u8; PRO_DJ_LINK_STATUS_MIN_LEN];
        let encoded =
            encode_status_packet(&mut buf, 1, b"CDJ-3000", true, true, 13_200, 0x0010_5555);
        assert_eq!(encoded, Ok(PRO_DJ_LINK_STATUS_MIN_LEN));

        let parsed = parse_packet(PRO_DJ_LINK_STATUS_PORT, &buf);
        assert_eq!(
            parsed,
            Ok(ProDjLinkPacket::Status {
                device_num: 1,
                playing: true,
                master: true,
                bpm_x100: 13_200,
                pitch_raw: 0x0010_5555,
                beat_number: None,
                beat_in_bar: None,
            })
        );
    }

    #[test]
    fn parser_rejects_malformed_truncated_oversized_and_wrong_port_packets() {
        // Empty and short packets never panic.
        assert!(matches!(
            parse_packet(PRO_DJ_LINK_KEEPALIVE_PORT, &[]),
            Err(ProDjLinkError::PacketTooShort { actual: 0, .. })
        ));
        assert!(matches!(
            parse_packet(PRO_DJ_LINK_BEAT_PORT, b"Qspt1WmJOL"),
            Err(ProDjLinkError::PacketTooShort { actual: 10, .. })
        ));

        // Unsupported UDP port.
        assert_eq!(
            parse_packet(50003, PRO_DJ_LINK_MAGIC),
            Err(ProDjLinkError::UnsupportedPort(50003))
        );

        // Bad magic header.
        let mut bad_magic = [0u8; PRO_DJ_LINK_BEAT_LEN];
        bad_magic[..10].copy_from_slice(b"BAD_MAGIC!");
        assert_eq!(
            parse_packet(PRO_DJ_LINK_BEAT_PORT, &bad_magic),
            Err(ProDjLinkError::InvalidMagic)
        );

        // Valid magic, wrong subtype for port.
        let mut wrong_subtype = [0u8; PRO_DJ_LINK_BEAT_LEN];
        wrong_subtype[..10].copy_from_slice(PRO_DJ_LINK_MAGIC);
        wrong_subtype[SUBTYPE_OFFSET] = PRO_DJ_LINK_SUBTYPE_KEEPALIVE;
        assert_eq!(
            parse_packet(PRO_DJ_LINK_BEAT_PORT, &wrong_subtype),
            Err(ProDjLinkError::UnexpectedSubtype {
                expected: PRO_DJ_LINK_SUBTYPE_BEAT,
                actual: PRO_DJ_LINK_SUBTYPE_KEEPALIVE,
            })
        );

        // Truncated valid-header packets for every port.
        let mut beat = [0u8; PRO_DJ_LINK_BEAT_LEN];
        assert!(encode_beat_packet(&mut beat, 1, b"SP16", 12_500, 1, 480).is_ok());
        for trunc in 0..PRO_DJ_LINK_BEAT_LEN {
            assert!(parse_packet(PRO_DJ_LINK_BEAT_PORT, &beat[..trunc]).is_err());
        }

        // Oversized UDP packet rejected cleanly.
        let oversized = [0u8; PRO_DJ_LINK_MAX_PACKET_LEN + 1];
        assert_eq!(
            parse_packet(PRO_DJ_LINK_KEEPALIVE_PORT, &oversized),
            Err(ProDjLinkError::PacketTooLarge {
                actual: PRO_DJ_LINK_MAX_PACKET_LEN + 1,
                max: PRO_DJ_LINK_MAX_PACKET_LEN,
            })
        );

        // Deterministic byte-mutation sweep across all ports (no panics).
        let mut fuzz_buf = [0u8; 256];
        let mut state: u32 = 0x1656_67B1;
        for len in [0usize, 1, 9, 10, 11, 53, 54, 95, 96, 147, 148, 256] {
            for byte in &mut fuzz_buf[..len] {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *byte = (state >> 24) as u8;
            }
            let _ = parse_packet(PRO_DJ_LINK_KEEPALIVE_PORT, &fuzz_buf[..len]);
            let _ = parse_packet(PRO_DJ_LINK_BEAT_PORT, &fuzz_buf[..len]);
            let _ = parse_packet(PRO_DJ_LINK_STATUS_PORT, &fuzz_buf[..len]);
        }
    }

    #[test]
    fn sync_guard_enforces_stage_lock_bpm_bounds_relative_jump_and_flood_limit() {
        let mut guard = SyncGuard::new(12_000);
        assert!(guard.is_stage_locked());
        assert!(guard.is_sync_guard_enabled());
        assert_eq!(guard.current_bpm_x100(), 12_000);
        assert_eq!(SYNC_GUARD_MIN_BPM_X100, 4_000);
        assert_eq!(SYNC_GUARD_MAX_BPM_X100, 22_000);

        // STAGE_LOCK = true blocks external tempo and transport hijack.
        assert_eq!(guard.evaluate_bpm(12_100), Err(SyncGuardError::StageLocked));
        assert_eq!(
            guard.allow_transport_change(),
            Err(SyncGuardError::StageLocked)
        );
        assert_eq!(guard.current_bpm_x100(), 12_000);

        // KeepAlive discovery still succeeds under STAGE_LOCK.
        let keepalive = ProDjLinkPacket::KeepAlive {
            device_num: 1,
            ip_v4: [169, 254, 16, 20],
            name: [0u8; PRO_DJ_LINK_NAME_LEN],
        };
        assert_eq!(guard.evaluate_packet(&keepalive, 1_000), Ok(None));

        // Disable STAGE_LOCK to test SYNC_GUARD BPM rules.
        guard.set_stage_lock(false);
        assert_eq!(guard.allow_transport_change(), Ok(()));

        // Relative jump <= 15% of current tempo -> accepted (12_000 * 15 / 100 = 1_800).
        assert_eq!(guard.evaluate_bpm(13_800), Ok(13_800));
        assert_eq!(guard.current_bpm_x100(), 13_800);

        // Sudden > 15% relative jump -> rejected, baseline preserved (13_800 * 15 / 100 = 2_070).
        assert_eq!(
            guard.evaluate_bpm(15_871),
            Err(SyncGuardError::BpmJumpRejected {
                current_bpm_x100: 13_800,
                incoming_bpm_x100: 15_871,
                delta_x100: 2_071,
            })
        );
        assert_eq!(
            guard.evaluate_bpm(11_729),
            Err(SyncGuardError::BpmJumpRejected {
                current_bpm_x100: 13_800,
                incoming_bpm_x100: 11_729,
                delta_x100: 2_071,
            })
        );
        assert_eq!(guard.current_bpm_x100(), 13_800);
        assert_eq!(guard.evaluate_bpm(15_870), Ok(15_870));

        // Out-of-range (< 40.00 BPM or > 220.00 BPM or 0xFFFF sentinel) rejected.
        assert_eq!(
            guard.evaluate_bpm(3_999),
            Err(SyncGuardError::BpmOutOfRange { bpm_x100: 3_999 })
        );
        assert_eq!(
            guard.evaluate_bpm(22_001),
            Err(SyncGuardError::BpmOutOfRange { bpm_x100: 22_001 })
        );
        assert_eq!(
            guard.evaluate_bpm(PRO_DJ_LINK_UNKNOWN_BPM_X100),
            Err(SyncGuardError::BpmOutOfRange {
                bpm_x100: PRO_DJ_LINK_UNKNOWN_BPM_X100
            })
        );
        assert_eq!(
            guard.set_current_bpm_x100(3_999),
            Err(SyncGuardError::BpmOutOfRange { bpm_x100: 3_999 })
        );
        assert_eq!(
            guard.set_current_bpm_x100(22_001),
            Err(SyncGuardError::BpmOutOfRange { bpm_x100: 22_001 })
        );

        // Explicitly unlocking SYNC_GUARD allows large BPM steps & extended tempos (still rejects 0/0xFFFF).
        guard.set_sync_guard_enabled(false);
        assert_eq!(guard.evaluate_bpm(18_000), Ok(18_000));
        assert_eq!(guard.evaluate_bpm(31_000), Ok(31_000));
        assert_eq!(
            guard.evaluate_bpm(0),
            Err(SyncGuardError::BpmOutOfRange { bpm_x100: 0 })
        );

        // Flood rate limit: <= 200 pkts within 5 ms window accepted, 201st rejected, next window resets.
        let mut flood_guard = SyncGuard::new(12_000);
        flood_guard.set_stage_lock(false);
        for i in 0..PRO_DJ_LINK_FLOOD_MAX_PKTS {
            assert_eq!(flood_guard.check_packet_rate(10_000 + u64::from(i)), Ok(()));
        }
        assert_eq!(
            flood_guard.check_packet_rate(14_999),
            Err(SyncGuardError::FloodRateExceeded)
        );
        assert_eq!(flood_guard.check_packet_rate(15_000), Ok(()));
    }

    #[test]
    fn sync_guard_allow_all_players_false_enforces_master_only_admission() {
        let mut guard = SyncGuard::new(12_000);
        assert!(guard.allow_all_players());
        assert_eq!(guard.master_device_num(), 1);
        assert!(guard.allows_source(1));
        assert!(guard.allows_source(2));
        assert!(guard.allows_source(99));

        guard.set_allow_all_players(false);
        assert!(!guard.allow_all_players());
        assert!(guard.allows_source(1));
        assert!(!guard.allows_source(2));
        assert!(!guard.allows_source(99));

        guard.set_master_device_num(3);
        assert_eq!(guard.master_device_num(), 3);
        assert!(!guard.allows_source(1));
        assert!(guard.allows_source(3));
        guard.set_master_device_num(0);
        assert_eq!(guard.master_device_num(), 3);

        guard.set_master_select_mode(MasterSelectMode::Player(4));
        assert_eq!(guard.master_device_num(), 4);
        assert!(guard.allows_source(4));
        assert!(!guard.allows_source(3));
        guard.set_master_select_mode(MasterSelectMode::Auto);
        assert!(guard.allows_source(4));
        assert!(!guard.allows_source(1));

        guard.set_allow_all_players(true);
        assert!(guard.allows_source(1));
        assert!(guard.allows_source(2));
        assert!(guard.allows_source(99));
    }
}
