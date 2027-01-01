//! Pure `#![no_std]`, `#![forbid(unsafe_code)]` DIN MIDI (`UART2` `31,250` baud) & USB-B
//! (`S1R72V27`) RawMIDI byte-stream parser and stale-event filter.
//!
//! Reference contracts:
//! - `docs/00-inception/PRD-SP16LIVE-V3-RUST.md` (`WF-17`, DIN + USB-B MIDI)
//! - `docs/00-inception/ADR-V3-ARCHITECTURE-AND-CRATES.md` (`31,250` baud pacing + `50 ms` stale drop)
//! - `docs/reference/hal-contract/hal-symbols-catalog.json` (`SP16_DIN_MIDI_*`)
//!
//! MIDI 1.0 protocol guarantees:
//! - Running status preserved across consecutive channel voice messages (`0x80..=0xEF`).
//! - System Real-Time bytes (`0xF8..=0xFF`) may interleave anywhere (including between data
//!   bytes or inside SysEx) and NEVER clobber running status or in-flight payloads.
//! - System Exclusive (`0xF0..0xF7`) streams of arbitrary length are discarded cleanly with
//!   zero buffering and zero panics; any non-realtime status byte cancels running status or
//!   terminates an unclosed SysEx per MIDI 1.0.
//! - [`StaleMidiFilter`] drops queued non-realtime events older than `50 ms`
//!   (`MIDI_STALE_DROP_US = 50_000`) with wrap-safe, underflow-safe monotonic timestamps.

/// Standard 5-pin DIN MIDI UART2 baud rate (`31,250` baud).
pub const DIN_MIDI_BAUD: u32 = 31_250;
/// Wire transmission time per 10-bit DIN MIDI byte (`320 µs` at `31,250` baud).
pub const DIN_MIDI_US_PER_BYTE: u32 = 320;
/// Maximum permitted age for queued non-realtime MIDI events (`50 ms` = `50_000 µs`).
pub const MIDI_STALE_DROP_US: u64 = 50_000;

/// Parsed MIDI 1.0 wire message emitted by [`RawMidiParser`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum MidiMessage {
    NoteOn {
        ch: u8,
        note: u8,
        vel: u8,
    },
    NoteOff {
        ch: u8,
        note: u8,
        vel: u8,
    },
    ControlChange {
        ch: u8,
        cc: u8,
        val: u8,
    },
    ProgramChange {
        ch: u8,
        program: u8,
    },
    /// MIDI 1.0 Polyphonic Key Pressure (`0xA0`).
    PolyAftertouch {
        channel: u8,
        note: u8,
        pressure: u8,
    },
    /// MIDI 1.0 Pitch Bend (`0xE0`, `-8192..=8191`, center = `0`).
    PitchBend {
        channel: u8,
        value: i16,
    },
    Clock,
    Start,
    Continue,
    Stop,
    /// MIDI Song Position Pointer (`0xF2`, `14`-bit count of `16th` notes).
    SongPositionPointer {
        beats_16th: u16,
    },
}

impl MidiMessage {
    /// Returns `true` for System Real-Time messages (`Clock`, `Start`, `Continue`, `Stop`).
    #[inline]
    pub const fn is_realtime(&self) -> bool {
        matches!(
            self,
            Self::Clock | Self::Start | Self::Continue | Self::Stop
        )
    }

    /// Returns `true` if this message acts as a note release (`NoteOff` or `NoteOn` with `vel == 0`).
    #[inline]
    pub const fn is_note_release(&self) -> bool {
        matches!(self, Self::NoteOff { .. } | Self::NoteOn { vel: 0, .. })
    }
}

/// Stateful zero-allocation byte-by-byte MIDI 1.0 RawMIDI parser.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct RawMidiParser {
    running_status: Option<u8>,
    data0: u8,
    data_count: u8,
    in_sysex: bool,
    /// Pending System Common `0xF2` Song Position Pointer expecting 2 data bytes.
    pending_spp: bool,
}

impl RawMidiParser {
    #[inline]
    pub const fn new() -> Self {
        Self {
            running_status: None,
            data0: 0,
            data_count: 0,
            in_sysex: false,
            pending_spp: false,
        }
    }

    /// Resets running status, pending data bytes, and SysEx discard state.
    #[inline]
    pub fn reset(&mut self) {
        self.running_status = None;
        self.data0 = 0;
        self.data_count = 0;
        self.in_sysex = false;
        self.pending_spp = false;
    }

    #[inline]
    pub const fn running_status(&self) -> Option<u8> {
        self.running_status
    }

    #[inline]
    pub const fn in_sysex(&self) -> bool {
        self.in_sysex
    }

    /// Feeds one raw wire byte from DIN UART2 or USB-B RawMIDI and emits a completed
    /// [`MidiMessage`] when ready.
    ///
    /// Never allocates and never panics for any byte sequence `0x00..=0xFF`.
    pub fn feed(&mut self, byte: u8) -> Option<MidiMessage> {
        // System Real-Time (`0xF8..=0xFF`): single-byte, may interleave anywhere without
        // clobbering `running_status`, `data0`/`data_count`, or `in_sysex`.
        if byte >= 0xF8 {
            return match byte {
                0xF8 => Some(MidiMessage::Clock),
                0xFA => Some(MidiMessage::Start),
                0xFB => Some(MidiMessage::Continue),
                0xFC => Some(MidiMessage::Stop),
                // 0xF9/0xFD undefined, 0xFE Active Sensing, 0xFF System Reset: ignore safely.
                _ => None,
            };
        }

        // Status byte (`0x80..=0xF7`).
        if (byte & 0x80) != 0 {
            self.data_count = 0;
            self.data0 = 0;

            self.pending_spp = false;
            return match byte {
                // SysEx Start: enters discard mode and cancels running status.
                0xF0 => {
                    self.in_sysex = true;
                    self.running_status = None;
                    None
                }
                // SysEx End: exits discard mode and cancels running status.
                0xF7 => {
                    self.in_sysex = false;
                    self.running_status = None;
                    None
                }
                // Song Position Pointer (`0xF2`): 2 data bytes, cancels running status.
                0xF2 => {
                    self.in_sysex = false;
                    self.running_status = None;
                    self.pending_spp = true;
                    None
                }
                // Other System Common (`0xF1`, `0xF3..=0xF6`): cancel running status & end SysEx.
                0xF1 | 0xF3..=0xF6 => {
                    self.in_sysex = false;
                    self.running_status = None;
                    None
                }
                // Channel Voice (`0x80..=0xEF`): sets running status & ends any unclosed SysEx.
                0x80..=0xEF => {
                    self.in_sysex = false;
                    self.running_status = Some(byte);
                    None
                }
                _ => None,
            };
        }

        // Data byte (`0x00..=0x7F`).
        if self.in_sysex {
            return None;
        }

        if self.pending_spp {
            if self.data_count == 0 {
                self.data0 = byte & 0x7F;
                self.data_count = 1;
                return None;
            }
            self.data_count = 0;
            self.pending_spp = false;
            let msb = u16::from(byte & 0x7F);
            let lsb = u16::from(self.data0);
            return Some(MidiMessage::SongPositionPointer {
                beats_16th: (msb << 7) | lsb,
            });
        }

        let status = self.running_status?;
        let kind = status & 0xF0;
        let ch = status & 0x0F;

        match kind {
            // 1-data-byte channel voice messages.
            0xC0 => Some(MidiMessage::ProgramChange { ch, program: byte }),
            0xD0 => None, // Channel Pressure (consumed cleanly without breaking running status)

            // 2-data-byte channel voice messages.
            0x80 | 0x90 | 0xA0 | 0xB0 | 0xE0 => {
                if self.data_count == 0 {
                    self.data0 = byte;
                    self.data_count = 1;
                    None
                } else {
                    let d0 = self.data0;
                    self.data_count = 0;
                    match kind {
                        0x80 => Some(MidiMessage::NoteOff {
                            ch,
                            note: d0,
                            vel: byte,
                        }),
                        0x90 => Some(MidiMessage::NoteOn {
                            ch,
                            note: d0,
                            vel: byte,
                        }),
                        0xA0 => Some(MidiMessage::PolyAftertouch {
                            channel: ch,
                            note: d0,
                            pressure: byte & 0x7F,
                        }),
                        0xB0 => Some(MidiMessage::ControlChange {
                            ch,
                            cc: d0,
                            val: byte,
                        }),
                        0xE0 => {
                            let lsb = u16::from(d0 & 0x7F);
                            let msb = u16::from(byte & 0x7F);
                            let value = ((msb << 7) | lsb) as i16 - 8192;
                            Some(MidiMessage::PitchBend { channel: ch, value })
                        }
                        _ => None,
                    }
                }
            }
            _ => None,
        }
    }
}

/// Computes wrap-safe, underflow-safe elapsed microseconds `now_us - event_ts_us`.
///
/// Uses signed modular 64-bit subtraction so:
/// - Genuine `u64::MAX -> 0` wraparound produces the exact positive elapsed interval.
/// - Slight clock skew where `event_ts_us` is ahead of `now_us` saturates cleanly to `0`
///   instead of panicking or wrapping to a huge positive age.
#[inline]
pub const fn elapsed_us_wrap_safe(event_ts_us: u64, now_us: u64) -> u64 {
    let signed_diff = now_us.wrapping_sub(event_ts_us) as i64;
    if signed_diff <= 0 {
        0
    } else {
        signed_diff as u64
    }
}

/// Returns `true` if `a` is strictly later than `b` in modular 64-bit timestamp space.
#[inline]
const fn is_after_wrap_safe(a: u64, b: u64) -> bool {
    (a.wrapping_sub(b) as i64) > 0
}

/// Stale-event filter for queued DIN / USB-B RawMIDI traffic.
///
/// Drops non-realtime events (`NoteOn`, `NoteOff`, `ControlChange`, `ProgramChange`) whose age
/// exceeds `max_age_us` (default [`MIDI_STALE_DROP_US`] = `50_000 µs` / `50 ms`), while allowing
/// System Real-Time messages (`Clock`, `Start`, `Continue`, `Stop`) through and preserving
/// monotonic wrap/underflow-safe timestamps.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct StaleMidiFilter {
    max_age_us: u64,
    last_now_us: Option<u64>,
    last_emitted_ts_us: Option<u64>,
    dropped_count: u64,
}

impl StaleMidiFilter {
    /// Creates a filter with the canonical `50 ms` (`MIDI_STALE_DROP_US`) threshold.
    #[inline]
    pub const fn new() -> Self {
        Self::with_max_age_us(MIDI_STALE_DROP_US)
    }

    /// Creates a filter with a custom maximum non-realtime event age in microseconds.
    #[inline]
    pub const fn with_max_age_us(max_age_us: u64) -> Self {
        Self {
            max_age_us,
            last_now_us: None,
            last_emitted_ts_us: None,
            dropped_count: 0,
        }
    }

    #[inline]
    pub const fn max_age_us(&self) -> u64 {
        self.max_age_us
    }

    #[inline]
    pub const fn dropped_count(&self) -> u64 {
        self.dropped_count
    }

    #[inline]
    pub const fn last_now_us(&self) -> Option<u64> {
        self.last_now_us
    }

    #[inline]
    pub const fn last_emitted_ts_us(&self) -> Option<u64> {
        self.last_emitted_ts_us
    }

    #[inline]
    pub fn reset(&mut self) {
        self.last_now_us = None;
        self.last_emitted_ts_us = None;
        self.dropped_count = 0;
    }

    /// Filters `msg` at `event_ts_us` relative to `now_us` and returns `Some((msg, monotonic_ts))`
    /// if accepted or `None` if dropped as stale.
    ///
    /// - Advances the internal `now_us` high-water mark monotonically (ignoring backwards jumps).
    /// - Drops non-realtime events strictly older than `max_age_us` (`age > max_age_us`).
    /// - Always preserves System Real-Time messages (`Clock`, `Start`, `Continue`, `Stop`).
    /// - Clamps the returned event timestamp so emitted timestamps never regress backwards.
    pub fn filter_timestamped(
        &mut self,
        msg: MidiMessage,
        event_ts_us: u64,
        now_us: u64,
    ) -> Option<(MidiMessage, u64)> {
        let effective_now = match self.last_now_us {
            Some(prev) if !is_after_wrap_safe(now_us, prev) => prev,
            _ => {
                self.last_now_us = Some(now_us);
                now_us
            }
        };

        if !msg.is_realtime() {
            let age_us = elapsed_us_wrap_safe(event_ts_us, effective_now);
            if age_us > self.max_age_us {
                self.dropped_count = self.dropped_count.saturating_add(1);
                return None;
            }
        }

        let monotonic_ts = match self.last_emitted_ts_us {
            Some(prev) if !is_after_wrap_safe(event_ts_us, prev) => prev,
            _ => event_ts_us,
        };
        self.last_emitted_ts_us = Some(monotonic_ts);

        Some((msg, monotonic_ts))
    }

    /// Convenience wrapper around [`Self::filter_timestamped`] returning only `Option<MidiMessage>`.
    #[inline]
    pub fn filter(
        &mut self,
        msg: MidiMessage,
        event_ts_us: u64,
        now_us: u64,
    ) -> Option<MidiMessage> {
        self.filter_timestamped(msg, event_ts_us, now_us)
            .map(|(m, _)| m)
    }
}

impl Default for StaleMidiFilter {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// RT classification of a MIDI transport domain (`DinSerial` / `UsbHost` / `UsbGadget`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiPortDomain {
    DinSerial,
    UsbHost,
    UsbGadget,
}

impl MidiPortDomain {
    /// Classifies an ALSA card id into a MIDI transport domain (case-insensitive, no heap).
    #[inline]
    pub fn classify_card_id(card_id: &str) -> Self {
        if contains_ignore_case(card_id, "uart")
            || contains_ignore_case(card_id, "serial")
            || contains_ignore_case(card_id, "din")
        {
            Self::DinSerial
        } else if contains_ignore_case(card_id, "tsp-16")
            || contains_ignore_case(card_id, "s1r72v27")
            || contains_ignore_case(card_id, "gadget")
            || contains_ignore_case(card_id, "f_midi")
        {
            Self::UsbGadget
        } else {
            Self::UsbHost
        }
    }
}

/// Monotonic 24 PPQN MIDI clock jitter tracker (fixed-size, `no_std`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MidiClockJitterTracker {
    pub last_clock_us: Option<u64>,
    pub expected_period_us: u32,
    pub samples: u32,
    pub max_jitter_us: u32,
    pub sum_jitter_us: u64,
}

impl MidiClockJitterTracker {
    #[inline]
    pub const fn new() -> Self {
        Self {
            last_clock_us: None,
            expected_period_us: 0,
            samples: 0,
            max_jitter_us: 0,
            sum_jitter_us: 0,
        }
    }

    pub fn record_clock_us(&mut self, now_us: u64, expected_period_us: u32) {
        self.expected_period_us = expected_period_us;
        if let Some(last) = self.last_clock_us {
            let delta = elapsed_us_wrap_safe(last, now_us);
            let expected = expected_period_us as u64;
            let jitter = delta.abs_diff(expected);
            let jitter = jitter.min(u32::MAX as u64) as u32;
            self.samples = self.samples.saturating_add(1);
            if jitter > self.max_jitter_us {
                self.max_jitter_us = jitter;
            }
            self.sum_jitter_us = self.sum_jitter_us.saturating_add(jitter as u64);
        }
        self.last_clock_us = Some(now_us);
    }

    #[inline]
    pub fn mean_jitter_us(&self) -> u32 {
        if self.samples == 0 {
            0
        } else {
            (self.sum_jitter_us / self.samples as u64) as u32
        }
    }
}

/// USB-B (`s1r72v27`) EIM PIO 125 us microframe pacing guard for SysEx bursts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbBContentionGuard {
    pub max_sysex_chunk_bytes: usize,
    pub min_sysex_gap_us: u32,
    pub stalls: u32,
    pub last_tx_us: Option<u64>,
}

impl UsbBContentionGuard {
    #[inline]
    pub const fn new() -> Self {
        Self {
            max_sysex_chunk_bytes: 64,
            min_sysex_gap_us: 500,
            stalls: 0,
            last_tx_us: None,
        }
    }

    pub fn allow_sysex_tx(&mut self, now_us: u64, len: usize) -> bool {
        if len > self.max_sysex_chunk_bytes {
            self.stalls = self.stalls.saturating_add(1);
            return false;
        }
        if let Some(prev) = self.last_tx_us {
            if now_us.wrapping_sub(prev) < u64::from(self.min_sysex_gap_us) {
                self.stalls = self.stalls.saturating_add(1);
                return false;
            }
        }
        self.last_tx_us = Some(now_us);
        true
    }
}

impl Default for UsbBContentionGuard {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.len() > hb.len() {
        return false;
    }
    let mut i = 0usize;
    while i + nb.len() <= hb.len() {
        let mut ok = true;
        let mut j = 0usize;
        while j < nb.len() {
            if ascii_lower(hb[i + j]) != ascii_lower(nb[j]) {
                ok = false;
                break;
            }
            j += 1;
        }
        if ok {
            return true;
        }
        i += 1;
    }
    false
}

#[inline]
fn ascii_lower(b: u8) -> u8 {
    if b.is_ascii_uppercase() {
        b + 32
    } else {
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_handles_channel_messages_and_running_status() {
        let mut p = RawMidiParser::new();

        // Running status NoteOn stream on channel 3.
        assert_eq!(p.feed(0x93), None);
        assert_eq!(p.feed(60), None);
        assert_eq!(
            p.feed(100),
            Some(MidiMessage::NoteOn {
                ch: 3,
                note: 60,
                vel: 100,
            })
        );
        // Second note omits status byte (running status preserved).
        assert_eq!(p.feed(64), None);
        assert_eq!(
            p.feed(0),
            Some(MidiMessage::NoteOn {
                ch: 3,
                note: 64,
                vel: 0,
            })
        );

        // NoteOff on channel 15.
        assert_eq!(p.feed(0x8F), None);
        assert_eq!(p.feed(48), None);
        assert_eq!(
            p.feed(64),
            Some(MidiMessage::NoteOff {
                ch: 15,
                note: 48,
                vel: 64,
            })
        );

        // ControlChange with running status.
        assert_eq!(p.feed(0xB2), None);
        assert_eq!(p.feed(74), None);
        assert_eq!(
            p.feed(127),
            Some(MidiMessage::ControlChange {
                ch: 2,
                cc: 74,
                val: 127,
            })
        );
        assert_eq!(p.feed(71), None);
        assert_eq!(
            p.feed(32),
            Some(MidiMessage::ControlChange {
                ch: 2,
                cc: 71,
                val: 32,
            })
        );

        // 1-byte ProgramChange with running status.
        assert_eq!(p.feed(0xC5), None);
        assert_eq!(
            p.feed(12),
            Some(MidiMessage::ProgramChange { ch: 5, program: 12 })
        );
        assert_eq!(
            p.feed(13),
            Some(MidiMessage::ProgramChange { ch: 5, program: 13 })
        );
    }

    #[test]
    fn parser_preserves_running_status_across_interleaved_realtime_bytes() {
        let mut p = RawMidiParser::new();

        // Start NoteOn, interleave Clock/Start/Continue/Stop/ActiveSensing mid-message!
        assert_eq!(p.feed(0x91), None);
        assert_eq!(p.feed(0xF8), Some(MidiMessage::Clock));
        assert_eq!(p.feed(36), None);
        assert_eq!(p.feed(0xFA), Some(MidiMessage::Start));
        assert_eq!(p.feed(0xFE), None); // Active Sensing ignored without clobbering
        assert_eq!(p.feed(0xFB), Some(MidiMessage::Continue));
        assert_eq!(
            p.feed(120),
            Some(MidiMessage::NoteOn {
                ch: 1,
                note: 36,
                vel: 120,
            })
        );

        // Running status MUST still be 0x91 after all those realtime bytes.
        assert_eq!(p.running_status(), Some(0x91));
        assert_eq!(p.feed(0xFC), Some(MidiMessage::Stop));
        assert_eq!(p.feed(38), None);
        assert_eq!(p.feed(0xF8), Some(MidiMessage::Clock));
        assert_eq!(
            p.feed(90),
            Some(MidiMessage::NoteOn {
                ch: 1,
                note: 38,
                vel: 90,
            })
        );
    }

    #[test]
    fn parser_discards_sysex_and_orphan_data_without_panicking() {
        let mut p = RawMidiParser::new();

        // Orphan data before any status byte is safely ignored.
        assert_eq!(p.feed(0x10), None);
        assert_eq!(p.feed(0x20), None);

        // Enter SysEx: cancels prior running status, discards arbitrary payload, allows realtime!
        assert_eq!(p.feed(0x90), None);
        assert_eq!(p.feed(0xF0), None);
        assert!(p.in_sysex());
        assert_eq!(p.running_status(), None);

        for i in 0..512u16 {
            assert_eq!(p.feed((i & 0x7F) as u8), None);
        }
        // Interleaved Clock inside SysEx still fires without exiting SysEx!
        assert_eq!(p.feed(0xF8), Some(MidiMessage::Clock));
        assert!(p.in_sysex());
        assert_eq!(p.feed(0x7E), None);
        assert_eq!(p.feed(0xF7), None);
        assert!(!p.in_sysex());

        // Data after SysEx end without a new status byte is ignored (running status was cancelled).
        assert_eq!(p.feed(60), None);
        assert_eq!(p.feed(100), None);

        // Unclosed SysEx terminated implicitly by a new channel status byte.
        assert_eq!(p.feed(0xF0), None);
        assert_eq!(p.feed(0x41), None);
        assert_eq!(p.feed(0xB0), None);
        assert!(!p.in_sysex());
        assert_eq!(p.feed(1), None);
        assert_eq!(
            p.feed(64),
            Some(MidiMessage::ControlChange {
                ch: 0,
                cc: 1,
                val: 64,
            })
        );

        // System Common (0xF2 SPP) cancels running status and parses 2 data bytes (LSB, MSB).
        assert_eq!(p.feed(0xB0), None);
        assert_eq!(p.running_status(), Some(0xB0));
        assert_eq!(p.feed(0xF2), None);
        assert_eq!(p.running_status(), None);
        assert_eq!(p.feed(0x01), None);
        assert_eq!(
            p.feed(0x02),
            Some(MidiMessage::SongPositionPointer { beats_16th: 0x101 })
        );
        // Running status remains cancelled after SPP: orphan data bytes are ignored.
        assert_eq!(p.feed(0x10), None);
        assert_eq!(p.feed(0x20), None);
    }

    #[test]
    fn parser_parses_spp_with_interleaved_realtime_and_cancels_on_status() {
        let mut p = RawMidiParser::new();
        assert_eq!(p.feed(0xF2), None);
        assert_eq!(p.feed(60), None);
        assert_eq!(p.feed(0xF8), Some(MidiMessage::Clock)); // realtime interleaved mid-SPP
        assert_eq!(
            p.feed(127),
            Some(MidiMessage::SongPositionPointer {
                beats_16th: (127 << 7) | 60
            })
        );
        // Incomplete SPP cancelled by a channel status byte.
        assert_eq!(p.feed(0xF2), None);
        assert_eq!(p.feed(1), None);
        assert_eq!(p.feed(0x90), None);
        assert_eq!(p.feed(60), None);
        assert_eq!(
            p.feed(100),
            Some(MidiMessage::NoteOn {
                ch: 0,
                note: 60,
                vel: 100
            })
        );
    }

    #[test]
    fn stale_midi_filter_drops_old_non_realtime_and_handles_wraps_and_underflows() {
        let mut f = StaleMidiFilter::new();
        let note = MidiMessage::NoteOn {
            ch: 0,
            note: 60,
            vel: 100,
        };

        // Fresh event (age = 0) accepted.
        assert_eq!(
            f.filter_timestamped(note, 100_000, 100_000),
            Some((note, 100_000))
        );
        // Exact boundary (age = 50_000 µs) accepted.
        assert_eq!(
            f.filter_timestamped(note, 100_000, 150_000),
            Some((note, 100_000))
        );
        // Stale event (age = 50_001 µs > 50_000 µs) dropped!
        assert_eq!(f.filter(note, 100_000, 150_001), None);
        assert_eq!(f.dropped_count(), 1);

        // System Real-Time events (Clock/Start/Continue/Stop) NEVER dropped even if aged > 50 ms.
        assert_eq!(
            f.filter(MidiMessage::Clock, 100_000, 300_000),
            Some(MidiMessage::Clock)
        );
        assert_eq!(
            f.filter(MidiMessage::Start, 100_000, 300_000),
            Some(MidiMessage::Start)
        );
        assert_eq!(
            f.filter(MidiMessage::Continue, 100_000, 300_000),
            Some(MidiMessage::Continue)
        );
        assert_eq!(
            f.filter(MidiMessage::Stop, 100_000, 300_000),
            Some(MidiMessage::Stop)
        );
        assert_eq!(f.dropped_count(), 1);

        // Backwards `now_us` jump does not regress high-water mark (still 300_000),
        // so an event at 240_000 (age 60_000 relative to high-water 300_000) is still dropped!
        assert_eq!(f.filter(note, 240_000, 250_000), None);
        assert_eq!(f.dropped_count(), 2);

        // Underflow protection: `event_ts_us > now_us` (clock skew) never panics or falsely drops.
        let mut skew_filter = StaleMidiFilter::new();
        assert_eq!(
            skew_filter.filter_timestamped(note, 500, 100),
            Some((note, 500))
        );
        // Earlier out-of-order event gets clamped to monotonic output timestamp (500).
        assert_eq!(
            skew_filter.filter_timestamped(note, 450, 480),
            Some((note, 500))
        );

        // u64::MAX wraparound test: fresh across wrap accepted, stale across wrap dropped.
        let mut wrap_filter = StaleMidiFilter::new();
        let before_wrap = u64::MAX - 10_000;
        let after_wrap_fresh = 5_000; // elapsed = 15_001 µs <= 50_000 µs
        assert_eq!(
            wrap_filter.filter_timestamped(note, before_wrap, after_wrap_fresh),
            Some((note, before_wrap))
        );

        let before_wrap_old = u64::MAX - 40_000;
        let after_wrap_stale = 20_000; // elapsed = 60_001 µs > 50_000 µs
        assert_eq!(
            wrap_filter.filter(note, before_wrap_old, after_wrap_stale),
            None
        );
        assert_eq!(wrap_filter.dropped_count(), 1);
    }
}

/// 14-bit NRPN message encoded as 4 Control Changes (`CC 99/98/6/38`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct NrpnMessage {
    pub channel: u8,
    pub param: u16,
    pub value: u16,
}

impl NrpnMessage {
    #[inline]
    pub const fn param_msb(&self) -> u8 {
        ((self.param >> 7) & 0x7F) as u8
    }

    #[inline]
    pub const fn param_lsb(&self) -> u8 {
        (self.param & 0x7F) as u8
    }

    #[inline]
    pub const fn value_msb(&self) -> u8 {
        ((self.value >> 7) & 0x7F) as u8
    }

    #[inline]
    pub const fn value_lsb(&self) -> u8 {
        (self.value & 0x7F) as u8
    }

    #[inline]
    pub const fn cc_messages(&self) -> [MidiMessage; 4] {
        let ch = self.channel & 0x0F;
        [
            MidiMessage::ControlChange {
                ch,
                cc: 99,
                val: self.param_msb(),
            },
            MidiMessage::ControlChange {
                ch,
                cc: 98,
                val: self.param_lsb(),
            },
            MidiMessage::ControlChange {
                ch,
                cc: 6,
                val: self.value_msb(),
            },
            MidiMessage::ControlChange {
                ch,
                cc: 38,
                val: self.value_lsb(),
            },
        ]
    }

    #[inline]
    pub const fn to_ccs(&self) -> [MidiMessage; 4] {
        self.cc_messages()
    }

    #[inline]
    pub const fn encode(&self) -> [MidiMessage; 4] {
        self.cc_messages()
    }

    #[inline]
    pub const fn messages(&self) -> [MidiMessage; 4] {
        self.cc_messages()
    }

    #[inline]
    pub const fn as_ccs(&self) -> [MidiMessage; 4] {
        self.cc_messages()
    }

    #[inline]
    pub const fn to_cc_pairs(&self) -> [(u8, u8); 4] {
        [
            (99, self.param_msb()),
            (98, self.param_lsb()),
            (6, self.value_msb()),
            (38, self.value_lsb()),
        ]
    }

    #[inline]
    pub const fn to_bytes(&self) -> [u8; 12] {
        let ch = self.channel & 0x0F;
        let status = 0xB0 | ch;
        [
            status,
            99,
            self.param_msb(),
            status,
            98,
            self.param_lsb(),
            status,
            6,
            self.value_msb(),
            status,
            38,
            self.value_lsb(),
        ]
    }
}

/// Stateful assembler for incoming NRPN CC 99/98/6/38 streams.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct NrpnAssembler {
    channel: u8,
    have_channel: bool,
    param_msb: u8,
    param_lsb: u8,
    have_param_msb: bool,
    have_param_lsb: bool,
    value_msb: u8,
    value_lsb: u8,
    have_value_msb: bool,
    have_value_lsb: bool,
    last: Option<NrpnMessage>,
}

impl NrpnAssembler {
    #[inline]
    pub const fn new() -> Self {
        Self {
            channel: 0,
            have_channel: false,
            param_msb: 0,
            param_lsb: 0,
            have_param_msb: false,
            have_param_lsb: false,
            value_msb: 0,
            value_lsb: 0,
            have_value_msb: false,
            have_value_lsb: false,
            last: None,
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        self.have_channel = false;
        self.have_param_msb = false;
        self.have_param_lsb = false;
        self.have_value_msb = false;
        self.have_value_lsb = false;
        self.last = None;
    }

    #[inline]
    pub const fn channel(&self) -> u8 {
        self.channel
    }

    #[inline]
    pub const fn param(&self) -> Option<u16> {
        if self.have_param_msb && self.have_param_lsb {
            Some(((self.param_msb as u16) << 7) | self.param_lsb as u16)
        } else {
            None
        }
    }

    #[inline]
    pub const fn value(&self) -> Option<u16> {
        if self.have_value_msb || self.have_value_lsb {
            Some(((self.value_msb as u16) << 7) | self.value_lsb as u16)
        } else {
            None
        }
    }

    #[inline]
    pub const fn last(&self) -> Option<NrpnMessage> {
        self.last
    }

    #[inline]
    pub const fn message(&self) -> Option<NrpnMessage> {
        self.last
    }

    #[inline]
    pub const fn assembled(&self) -> Option<NrpnMessage> {
        self.last
    }

    pub fn feed(&mut self, msg: MidiMessage) -> Option<NrpnMessage> {
        match msg {
            MidiMessage::ControlChange { ch, cc, val } => self.feed_cc(ch, cc, val),
            _ => None,
        }
    }

    pub fn feed_cc(&mut self, channel: u8, cc: u8, value: u8) -> Option<NrpnMessage> {
        if self.have_channel && channel != self.channel {
            self.reset();
        }
        self.channel = channel;
        self.have_channel = true;

        match cc {
            99 => {
                self.param_msb = value & 0x7F;
                self.have_param_msb = true;
                self.value_msb = 0;
                self.value_lsb = 0;
                self.have_value_msb = false;
                self.have_value_lsb = false;
                None
            }
            98 => {
                self.param_lsb = value & 0x7F;
                self.have_param_lsb = true;
                self.value_msb = 0;
                self.value_lsb = 0;
                self.have_value_msb = false;
                self.have_value_lsb = false;
                None
            }
            6 => {
                self.value_msb = value & 0x7F;
                self.have_value_msb = true;
                None
            }
            38 => {
                self.value_lsb = value & 0x7F;
                self.have_value_lsb = true;
                if self.have_param_msb
                    && self.have_param_lsb
                    && self.have_value_msb
                    && self.have_value_lsb
                {
                    let param = ((self.param_msb as u16) << 7) | self.param_lsb as u16;
                    let value = ((self.value_msb as u16) << 7) | self.value_lsb as u16;
                    let msg = NrpnMessage {
                        channel: self.channel & 0x0F,
                        param,
                        value,
                    };
                    self.value_msb = 0;
                    self.value_lsb = 0;
                    self.have_value_msb = false;
                    self.have_value_lsb = false;
                    self.last = Some(msg);
                    Some(msg)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    #[inline]
    pub fn push(&mut self, msg: MidiMessage) -> Option<NrpnMessage> {
        self.feed(msg)
    }

    #[inline]
    pub fn push_cc(&mut self, channel: u8, cc: u8, value: u8) -> Option<NrpnMessage> {
        self.feed_cc(channel, cc, value)
    }

    #[inline]
    pub fn process(&mut self, msg: MidiMessage) -> Option<NrpnMessage> {
        self.feed(msg)
    }

    #[inline]
    pub fn process_cc(&mut self, channel: u8, cc: u8, value: u8) -> Option<NrpnMessage> {
        self.feed_cc(channel, cc, value)
    }

    #[inline]
    pub fn update(&mut self, msg: MidiMessage) -> Option<NrpnMessage> {
        self.feed(msg)
    }

    #[inline]
    pub fn update_cc(&mut self, channel: u8, cc: u8, value: u8) -> Option<NrpnMessage> {
        self.feed_cc(channel, cc, value)
    }

    #[inline]
    pub fn assemble(&mut self, channel: u8, cc: u8, value: u8) -> Option<NrpnMessage> {
        self.feed_cc(channel, cc, value)
    }

    #[inline]
    pub fn feed_raw(&mut self, channel: u8, cc: u8, value: u8) -> Option<NrpnMessage> {
        self.feed_cc(channel, cc, value)
    }

    #[inline]
    pub fn feed_control_change(&mut self, channel: u8, cc: u8, value: u8) -> Option<NrpnMessage> {
        self.feed_cc(channel, cc, value)
    }
}

impl Default for NrpnAssembler {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// Supported external MIDI synth/output profiles (B3-10/12/13).
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum MidiSynthProfile {
    #[default]
    Generic,
    PioneerAs1,
    Prophet6,
    ExternalCc,
}

impl MidiSynthProfile {
    /// Default MIDI channel (0-based) for the profile.
    #[inline]
    pub const fn default_channel(self) -> u8 {
        match self {
            Self::Generic | Self::ExternalCc | Self::PioneerAs1 | Self::Prophet6 => 0,
        }
    }

    /// Default CC mapping for bank1/bank2 knobs.
    #[inline]
    pub const fn bank_cc(self, bank: u8) -> Option<u8> {
        match (self, bank) {
            (Self::PioneerAs1, 1) => Some(16),
            (Self::PioneerAs1, 2) => Some(17),
            (Self::Prophet6, 1) => Some(102),
            (Self::Prophet6, 2) => Some(103),
            (Self::ExternalCc, 1) => Some(74),
            (Self::ExternalCc, 2) => Some(71),
            (Self::Generic, 1) => Some(74),
            (Self::Generic, 2) => Some(71),
            _ => None,
        }
    }

    /// AS-1 program-change preamble (Bank Select MSB/LSB + Program Change).
    /// Returns number of messages written.
    pub fn encode_as1_bank_program(
        self,
        channel: u8,
        bank_msb: u8,
        bank_lsb: u8,
        program: u8,
        out: &mut [MidiMessage; 3],
    ) -> usize {
        let ch = channel & 0x0F;
        match self {
            Self::PioneerAs1 => {
                out[0] = MidiMessage::ControlChange {
                    ch,
                    cc: 0,
                    val: bank_msb & 0x7F,
                };
                out[1] = MidiMessage::ControlChange {
                    ch,
                    cc: 32,
                    val: bank_lsb & 0x7F,
                };
                out[2] = MidiMessage::ProgramChange {
                    ch,
                    program: program & 0x7F,
                };
                3
            }
            _ => {
                out[0] = MidiMessage::ProgramChange {
                    ch,
                    program: program & 0x7F,
                };
                1
            }
        }
    }
}

/// Fixed-capacity MIDI TX generator for track output (B3-10/12/13).
/// No heap allocation; bounded to 32 messages per burst.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct MidiTrackTxGen {
    profile: MidiSynthProfile,
    channel: u8,
}

impl MidiTrackTxGen {
    pub const MAX_MSGS: usize = 32;

    #[inline]
    pub const fn new(profile: MidiSynthProfile, channel: u8) -> Self {
        Self {
            profile,
            channel: channel & 0x0F,
        }
    }

    #[inline]
    pub const fn profile(&self) -> MidiSynthProfile {
        self.profile
    }

    #[inline]
    pub const fn channel(&self) -> u8 {
        self.channel
    }

    /// Encode a chord (up to 4 notes) as NoteOn messages.
    pub fn encode_chord_note_on(
        &self,
        notes: &[u8; 4],
        count: u8,
        velocity: u8,
        out: &mut [MidiMessage; Self::MAX_MSGS],
    ) -> usize {
        let n = (count.min(4)) as usize;
        let vel = velocity.min(127);
        let mut i = 0;
        while i < n {
            out[i] = MidiMessage::NoteOn {
                ch: self.channel,
                note: notes[i] & 0x7F,
                vel,
            };
            i += 1;
        }
        n
    }

    /// Encode a chord (up to 4 notes) as NoteOff messages.
    pub fn encode_chord_note_off(
        &self,
        notes: &[u8; 4],
        count: u8,
        velocity: u8,
        out: &mut [MidiMessage; Self::MAX_MSGS],
    ) -> usize {
        let n = (count.min(4)) as usize;
        let vel = velocity.min(127);
        let mut i = 0;
        while i < n {
            out[i] = MidiMessage::NoteOff {
                ch: self.channel,
                note: notes[i] & 0x7F,
                vel,
            };
            i += 1;
        }
        n
    }

    /// Encode bank select + program change preamble.
    pub fn encode_program_preamble(
        &self,
        bank_msb: u8,
        bank_lsb: u8,
        program: u8,
        out: &mut [MidiMessage; Self::MAX_MSGS],
    ) -> usize {
        let mut tmp = [MidiMessage::Clock; 3];
        let n = self.profile.encode_as1_bank_program(
            self.channel,
            bank_msb,
            bank_lsb,
            program,
            &mut tmp,
        );
        let mut i = 0;
        while i < n {
            out[i] = tmp[i];
            i += 1;
        }
        n
    }

    /// Encode a mapped CC for bank 1 or 2.
    pub fn encode_bank_cc(
        &self,
        bank: u8,
        value: u8,
        out: &mut [MidiMessage; Self::MAX_MSGS],
    ) -> usize {
        match self.profile.bank_cc(bank) {
            Some(cc) => {
                out[0] = MidiMessage::ControlChange {
                    ch: self.channel,
                    cc,
                    val: value & 0x7F,
                };
                1
            }
            None => 0,
        }
    }

    /// Encode pitch bend.
    #[inline]
    pub fn encode_pitch_bend(&self, value: i16, out: &mut [MidiMessage; Self::MAX_MSGS]) -> usize {
        let v = value.clamp(-8192, 8191);
        out[0] = MidiMessage::PitchBend {
            channel: self.channel,
            value: v,
        };
        1
    }

    /// Encode polyphonic aftertouch.
    #[inline]
    pub fn encode_aftertouch(
        &self,
        note: u8,
        pressure: u8,
        out: &mut [MidiMessage; Self::MAX_MSGS],
    ) -> usize {
        out[0] = MidiMessage::PolyAftertouch {
            channel: self.channel,
            note: note & 0x7F,
            pressure: pressure & 0x7F,
        };
        1
    }

    /// Encode full performance burst: optional preamble, CCs, pitchbend, aftertouch, chord note-on.
    /// Returns number of messages written.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_performance(
        &self,
        notes: &[u8; 4],
        note_count: u8,
        velocity: u8,
        bank_msb: u8,
        bank_lsb: u8,
        program: Option<u8>,
        bank1: Option<u8>,
        bank2: Option<u8>,
        pitch_bend: Option<i16>,
        aftertouch: Option<(u8, u8)>,
        out: &mut [MidiMessage; Self::MAX_MSGS],
    ) -> usize {
        let mut n = 0usize;
        if let Some(pg) = program {
            let mut tmp = [MidiMessage::Clock; Self::MAX_MSGS];
            let c = self.encode_program_preamble(bank_msb, bank_lsb, pg, &mut tmp);
            let mut i = 0;
            while i < c && n < Self::MAX_MSGS {
                out[n] = tmp[i];
                n += 1;
                i += 1;
            }
        }
        if let Some(v) = bank1 {
            let mut tmp = [MidiMessage::Clock; Self::MAX_MSGS];
            let c = self.encode_bank_cc(1, v, &mut tmp);
            let mut i = 0;
            while i < c && n < Self::MAX_MSGS {
                out[n] = tmp[i];
                n += 1;
                i += 1;
            }
        }
        if let Some(v) = bank2 {
            let mut tmp = [MidiMessage::Clock; Self::MAX_MSGS];
            let c = self.encode_bank_cc(2, v, &mut tmp);
            let mut i = 0;
            while i < c && n < Self::MAX_MSGS {
                out[n] = tmp[i];
                n += 1;
                i += 1;
            }
        }
        if let Some(pb) = pitch_bend {
            if n < Self::MAX_MSGS {
                let mut tmp = [MidiMessage::Clock; Self::MAX_MSGS];
                let c = self.encode_pitch_bend(pb, &mut tmp);
                if c > 0 {
                    out[n] = tmp[0];
                    n += 1;
                }
            }
        }
        if let Some((note, pressure)) = aftertouch {
            if n < Self::MAX_MSGS {
                let mut tmp = [MidiMessage::Clock; Self::MAX_MSGS];
                let c = self.encode_aftertouch(note, pressure, &mut tmp);
                if c > 0 {
                    out[n] = tmp[0];
                    n += 1;
                }
            }
        }
        let mut tmp = [MidiMessage::Clock; Self::MAX_MSGS];
        let c = self.encode_chord_note_on(notes, note_count, velocity, &mut tmp);
        let mut i = 0;
        while i < c && n < Self::MAX_MSGS {
            out[n] = tmp[i];
            n += 1;
            i += 1;
        }
        n
    }
}

/// DIN MIDI pacing budget (B3-15). 31,250 baud ~= 3125 bytes/sec.
const DIN_BYTE_US: u32 = 1_000_000 / 3_125;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct DinBudget {
    capacity_bytes: u16,
    debt_bytes: u16,
    last_us: u64,
    initialized: bool,
}

impl DinBudget {
    pub const BYTES_PER_SEC: u32 = 3_125;
    pub const DEFAULT_CAPACITY_BYTES: u16 = 96;

    #[inline]
    pub const fn new(capacity_bytes: u16) -> Self {
        Self {
            capacity_bytes,
            debt_bytes: 0,
            last_us: 0,
            initialized: false,
        }
    }

    #[inline]
    pub const fn debt_bytes(&self) -> u16 {
        self.debt_bytes
    }

    #[inline]
    pub fn reset(&mut self, now_us: u64) {
        self.debt_bytes = 0;
        self.last_us = now_us;
        self.initialized = true;
    }

    /// Refill budget based on elapsed time.
    pub fn tick(&mut self, now_us: u64) {
        if !self.initialized {
            self.initialized = true;
            self.last_us = now_us;
            return;
        }
        if self.debt_bytes == 0 {
            self.last_us = now_us;
            return;
        }
        let elapsed_us = now_us.saturating_sub(self.last_us);
        let replenished_u64 = elapsed_us / u64::from(DIN_BYTE_US);
        if replenished_u64 >= u64::from(self.debt_bytes) {
            self.debt_bytes = 0;
            self.last_us = now_us;
            return;
        }
        if replenished_u64 > 0 {
            self.debt_bytes = self.debt_bytes.saturating_sub(replenished_u64 as u16);
            self.last_us = self
                .last_us
                .saturating_add(replenished_u64 * u64::from(DIN_BYTE_US));
        }
    }

    /// Try to consume `bytes` from budget. Returns true if allowed now.
    pub fn try_consume(&mut self, now_us: u64, bytes: u16) -> bool {
        self.tick(now_us);
        let next = u32::from(self.debt_bytes) + u32::from(bytes);
        if next > u32::from(self.capacity_bytes) {
            return false;
        }
        self.debt_bytes = next as u16;
        true
    }

    /// Recommended pre-roll delay in microseconds for `bytes` given current debt.
    #[inline]
    pub fn pre_roll_us(&self, bytes: u16) -> u64 {
        let needed = u32::from(self.debt_bytes) + u32::from(bytes);
        let capacity = u32::from(self.capacity_bytes);
        if needed <= capacity {
            0
        } else {
            let over = u64::from(needed - capacity);
            (over * 1_000_000u64) / u64::from(Self::BYTES_PER_SEC)
        }
    }
}

impl Default for DinBudget {
    #[inline]
    fn default() -> Self {
        Self::new(Self::DEFAULT_CAPACITY_BYTES)
    }
}

#[cfg(test)]
mod nrpn_roundtrip_tests {
    use super::*;

    #[test]
    fn nrpn_message_round_trips_through_assembler() {
        let msg = NrpnMessage {
            channel: 3,
            param: 0x1234 & 0x3FFF,
            value: 0x1ABC & 0x3FFF,
        };
        let mut asm = NrpnAssembler::new();
        for cc in msg.cc_messages() {
            if let MidiMessage::ControlChange { ch, cc, val } = cc {
                let _ = asm.feed_cc(ch, cc, val);
            }
        }
        // feed last CC again? assembler emits on CC38; ensure last message captured
        assert_eq!(asm.last(), Some(msg));
    }

    #[test]
    fn nrpn_assembler_drops_stale_value_across_parameter_change() {
        let mut asm = NrpnAssembler::new();
        assert_eq!(asm.feed_cc(0, 99, 1), None);
        assert_eq!(asm.feed_cc(0, 98, 2), None);
        assert_eq!(asm.feed_cc(0, 6, 3), None);
        assert_eq!(
            asm.feed_cc(0, 38, 4),
            Some(NrpnMessage {
                channel: 0,
                param: (1 << 7) | 2,
                value: (3 << 7) | 4,
            })
        );

        // After emission, a stray CC38 alone must not re-emit using stale state.
        assert_eq!(asm.feed_cc(0, 38, 5), None);

        // New parameter without a fresh CC6 must not reuse the previous value MSB.
        assert_eq!(asm.feed_cc(0, 99, 5), None);
        assert_eq!(asm.feed_cc(0, 98, 6), None);
        assert_eq!(asm.feed_cc(0, 38, 7), None);

        // CC6 followed by a new parameter clears that pending MSB as well.
        assert_eq!(asm.feed_cc(0, 6, 8), None);
        assert_eq!(asm.feed_cc(0, 99, 7), None);
        assert_eq!(asm.feed_cc(0, 98, 8), None);
        assert_eq!(asm.feed_cc(0, 38, 9), None);

        // Complete fresh 4-CC sequence emits cleanly.
        assert_eq!(asm.feed_cc(0, 99, 1), None);
        assert_eq!(asm.feed_cc(0, 98, 2), None);
        assert_eq!(asm.feed_cc(0, 6, 3), None);
        assert_eq!(
            asm.feed_cc(0, 38, 4),
            Some(NrpnMessage {
                channel: 0,
                param: (1 << 7) | 2,
                value: (3 << 7) | 4,
            })
        );
    }

    #[test]
    fn nrpn_four_cc_encoding() {
        let msg = NrpnMessage {
            channel: 1,
            param: 1000,
            value: 5000,
        };
        let ccs = msg.cc_messages();
        assert_eq!(ccs.len(), 4);
    }
}

#[cfg(test)]
mod h4_midi_rt_tests {
    use super::*;

    #[test]
    fn midi_port_domain_classifies_case_insensitively() {
        assert_eq!(
            MidiPortDomain::classify_card_id("UART2"),
            MidiPortDomain::DinSerial
        );
        assert_eq!(
            MidiPortDomain::classify_card_id("Serial0"),
            MidiPortDomain::DinSerial
        );
        assert_eq!(
            MidiPortDomain::classify_card_id("DIN-MIDI"),
            MidiPortDomain::DinSerial
        );
        assert_eq!(
            MidiPortDomain::classify_card_id("TSP-16"),
            MidiPortDomain::UsbGadget
        );
        assert_eq!(
            MidiPortDomain::classify_card_id("s1r72v27"),
            MidiPortDomain::UsbGadget
        );
        assert_eq!(
            MidiPortDomain::classify_card_id("GADGET"),
            MidiPortDomain::UsbGadget
        );
        assert_eq!(
            MidiPortDomain::classify_card_id("f_midi"),
            MidiPortDomain::UsbGadget
        );
        assert_eq!(
            MidiPortDomain::classify_card_id("UA-33"),
            MidiPortDomain::UsbHost
        );
    }

    #[test]
    fn midi_clock_jitter_tracker_computes_mean() {
        let mut t = MidiClockJitterTracker::default();
        t.record_clock_us(0, 500);
        t.record_clock_us(510, 500);
        t.record_clock_us(1005, 500);
        assert_eq!(t.samples, 2);
        assert_eq!(t.max_jitter_us, 10);
        assert_eq!(t.mean_jitter_us(), 7); // (10+5)/2 = 7 (integer)
        assert_eq!(t.last_clock_us, Some(1005));
    }

    #[test]
    fn usb_b_contention_guard_blocks_oversized_sysex() {
        let mut g = UsbBContentionGuard::default();
        assert!(g.allow_sysex_tx(0, 32));
        assert!(!g.allow_sysex_tx(1, 128));
        assert_eq!(g.stalls, 1);
        assert!(!g.allow_sysex_tx(2, 64));
        assert_eq!(g.stalls, 2);
        assert!(g.allow_sysex_tx(500, 64));
    }

    #[test]
    fn usb_b_contention_guard_enforces_sysex_gap() {
        let mut g = UsbBContentionGuard::new();
        assert_eq!(g.last_tx_us, None);
        assert!(g.allow_sysex_tx(1000, 32));
        assert_eq!(g.last_tx_us, Some(1000));

        let close = 1000 + u64::from(g.min_sysex_gap_us) - 1;
        assert!(!g.allow_sysex_tx(close, 32));
        assert_eq!(g.stalls, 1);
        assert_eq!(g.last_tx_us, Some(1000));

        let at_gap = 1000 + u64::from(g.min_sysex_gap_us);
        assert!(g.allow_sysex_tx(at_gap, 32));
        assert_eq!(g.last_tx_us, Some(at_gap));

        assert!(g.allow_sysex_tx(at_gap + 1000, 64));
        assert_eq!(g.last_tx_us, Some(at_gap + 1000));
        assert_eq!(g.stalls, 1);
    }

    #[test]
    fn usb_b_contention_guard_handles_u64_timestamp_wrap() {
        let mut g = UsbBContentionGuard::new();
        let prev = u64::MAX - 100;
        assert!(g.allow_sysex_tx(prev, 32));
        assert!(!g.allow_sysex_tx(prev.wrapping_add(499), 32));
        assert_eq!(g.stalls, 1);
        assert!(g.allow_sysex_tx(prev.wrapping_add(500), 32));
        assert_eq!(g.last_tx_us, Some(prev.wrapping_add(500)));
    }

    #[test]
    fn din_budget_reset_at_zero_replenishes_after_one_second() {
        let mut budget = DinBudget::new(DinBudget::DEFAULT_CAPACITY_BYTES);
        budget.reset(0);
        assert!(budget.try_consume(0, 96));
        assert_eq!(budget.debt_bytes(), 96);
        assert!(!budget.try_consume(0, 1));
        assert!(budget.try_consume(1_000_000, 1));
        assert_eq!(budget.debt_bytes(), 1);
    }

    #[test]
    fn din_budget_preserves_fractional_credit_across_ticks() {
        let mut budget = DinBudget::new(DinBudget::DEFAULT_CAPACITY_BYTES);
        budget.reset(0);
        assert!(budget.try_consume(0, 96));
        for tick in 1..=10u64 {
            budget.tick(tick * 500);
        }
        // 10 x 500 us = 5,000 us => 15.625 bytes -> 15 whole bytes credited.
        assert_eq!(budget.debt_bytes(), 81);
    }
}

#[cfg(test)]
mod convergence_c39_din_budget_tests {
    use super::DinBudget;

    #[test]
    fn din_budget_widens_arithmetic_to_u32_at_u16_max() {
        let mut budget = DinBudget::new(u16::MAX);
        budget.reset(0);
        assert!(budget.try_consume(0, u16::MAX));
        assert_eq!(budget.debt_bytes(), u16::MAX);
        assert!(!budget.try_consume(0, 1));
        assert_eq!(budget.debt_bytes(), u16::MAX);
        assert_eq!(budget.pre_roll_us(1), 320);
        assert_eq!(budget.pre_roll_us(0), 0);
    }

    #[test]
    fn din_budget_idle_gap_over_25s_never_leaves_last_us_behind() {
        let mut budget = DinBudget::new(DinBudget::DEFAULT_CAPACITY_BYTES);
        budget.reset(1_000);
        assert!(budget.try_consume(1_000, 96));
        assert_eq!(budget.debt_bytes(), 96);

        let t_25s = 1_000 + 25_000_000;
        budget.tick(t_25s);
        assert_eq!(budget.debt_bytes(), 0);

        // Full budget may be consumed once immediately after the idle gap...
        assert!(budget.try_consume(t_25s, 96));
        assert!(!budget.try_consume(t_25s, 1));
        // ...but no repeated immediate bursts from a stale last_us.
        budget.tick(t_25s + 320);
        assert_eq!(budget.debt_bytes(), 95);

        let t_second_idle = t_25s + 320 + 25_000_000;
        budget.tick(t_second_idle);
        assert_eq!(budget.debt_bytes(), 0);
        assert!(budget.try_consume(t_second_idle, 48));
        assert!(budget.try_consume(t_second_idle, 48));
        assert!(!budget.try_consume(t_second_idle, 1));
    }
}
