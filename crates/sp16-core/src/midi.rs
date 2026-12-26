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
    NoteOn { ch: u8, note: u8, vel: u8 },
    NoteOff { ch: u8, note: u8, vel: u8 },
    ControlChange { ch: u8, cc: u8, val: u8 },
    ProgramChange { ch: u8, program: u8 },
    Clock,
    Start,
    Continue,
    Stop,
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
}

impl RawMidiParser {
    #[inline]
    pub const fn new() -> Self {
        Self {
            running_status: None,
            data0: 0,
            data_count: 0,
            in_sysex: false,
        }
    }

    /// Resets running status, pending data bytes, and SysEx discard state.
    #[inline]
    pub fn reset(&mut self) {
        self.running_status = None;
        self.data0 = 0;
        self.data_count = 0;
        self.in_sysex = false;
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
                // Other System Common (`0xF1..=0xF6`): cancels running status & ends unclosed SysEx.
                0xF1..=0xF6 => {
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
                        0xB0 => Some(MidiMessage::ControlChange {
                            ch,
                            cc: d0,
                            val: byte,
                        }),
                        // 0xA0 Poly Aftertouch, 0xE0 Pitch Bend: consumed cleanly.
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

        // System Common (0xF2 SPP) cancels running status and discards its data bytes cleanly.
        assert_eq!(p.feed(0xF2), None);
        assert_eq!(p.running_status(), None);
        assert_eq!(p.feed(0x01), None);
        assert_eq!(p.feed(0x02), None);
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
