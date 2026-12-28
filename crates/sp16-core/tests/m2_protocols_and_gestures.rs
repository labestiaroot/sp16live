//! Milestone M2 Forensic QA Suite for `sp16-core`:
//! - Pro DJ Link (`50000..=50002`, magic `Qspt1WmJOL`) round-trip encoding/parsing,
//!   adversarial packet rejection, `SyncGuard` BPM jump/range/flood guardrails, and `STAGE_LOCK`.
//! - RawMIDI (`31,250` baud) running status, interleaved realtime (`0xF8`/`0xFA`/`0xFC`),
//!   SysEx discard safety, and `StaleMidiFilter` `50_000 us` aging + wrap-around timestamps.
//! - M2 1-hand gestures (`SHIFT+SelectorPush`, `SHIFT+BACK`, `SHIFT+STOP`) verified `<= 1`
//!   modifier across all 8 `PadMode`s.

use sp16_core::{
    elapsed_us_wrap_safe, encode_beat_packet, encode_keepalive_packet, encode_status_packet,
    modifier, parse_packet, validate_gesture_rules, validate_no_home_timers, ControlId,
    GestureRule, GestureTrigger, InputRouter, MidiMessage, PadMode, ProDjLinkError,
    ProDjLinkPacket, RawMidiParser, ScreenId, StaleMidiFilter, SurfaceAction, SyncGuard,
    SyncGuardError, DIN_MIDI_BAUD, DIN_MIDI_US_PER_BYTE, GESTURE_RULES, MIDI_STALE_DROP_US,
    PRO_DJ_LINK_BEAT_LEN, PRO_DJ_LINK_BEAT_PORT, PRO_DJ_LINK_FLOOD_MAX_PKTS,
    PRO_DJ_LINK_FLOOD_WINDOW_US, PRO_DJ_LINK_KEEPALIVE_LEN, PRO_DJ_LINK_KEEPALIVE_PORT,
    PRO_DJ_LINK_MAGIC, PRO_DJ_LINK_MAGIC_LEN, PRO_DJ_LINK_MAX_PACKET_LEN, PRO_DJ_LINK_NAME_LEN,
    PRO_DJ_LINK_NEUTRAL_PITCH, PRO_DJ_LINK_STATUS_MIN_LEN, PRO_DJ_LINK_STATUS_PORT,
    PRO_DJ_LINK_SUBTYPE_BEAT, PRO_DJ_LINK_SUBTYPE_KEEPALIVE, PRO_DJ_LINK_SUBTYPE_STATUS,
    PRO_DJ_LINK_UNKNOWN_BPM_X100, SYNC_GUARD_MAX_BPM_X100, SYNC_GUARD_MAX_STEP_PERCENT,
    SYNC_GUARD_MIN_BPM_X100,
};

const ALL_EIGHT_PAD_MODES: [PadMode; 8] = [
    PadMode::TrackTrigger,
    PadMode::Mute,
    PadMode::Chromatic,
    PadMode::Slice,
    PadMode::StepSelect,
    PadMode::Scene,
    PadMode::Pattern,
    PadMode::RackSelect,
];

// ---------------------------------------------------------------------------
// 1. Pro DJ Link Protocol Round-Trip & Adversarial Packet Rejection
// ---------------------------------------------------------------------------

#[test]
fn prodjlink_constants_and_all_three_packet_types_roundtrip_cleanly() {
    assert_eq!(PRO_DJ_LINK_KEEPALIVE_PORT, 50000);
    assert_eq!(PRO_DJ_LINK_BEAT_PORT, 50001);
    assert_eq!(PRO_DJ_LINK_STATUS_PORT, 50002);
    assert_eq!(PRO_DJ_LINK_MAGIC, b"Qspt1WmJOL");
    assert_eq!(PRO_DJ_LINK_MAGIC_LEN, 10);
    assert_eq!(PRO_DJ_LINK_FLOOD_MAX_PKTS, 200);
    assert_eq!(PRO_DJ_LINK_FLOOD_WINDOW_US, 5_000);
    assert_eq!(SYNC_GUARD_MIN_BPM_X100, 4_000);
    assert_eq!(SYNC_GUARD_MAX_BPM_X100, 22_000);
    assert_eq!(SYNC_GUARD_MAX_STEP_PERCENT, 15);

    // KeepAlive (port 50000): link-local 169.254.16.16/16 + NUL-padded ASCII name.
    let mut ka_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    let ip = [169, 254, 16, 16];
    assert_eq!(
        encode_keepalive_packet(&mut ka_buf, 4, ip, b"SP16-LIVE-V3"),
        Ok(PRO_DJ_LINK_KEEPALIVE_LEN)
    );
    assert_eq!(&ka_buf[..PRO_DJ_LINK_MAGIC_LEN], PRO_DJ_LINK_MAGIC);
    let ka_parsed = parse_packet(
        PRO_DJ_LINK_KEEPALIVE_PORT,
        &ka_buf[..PRO_DJ_LINK_KEEPALIVE_LEN],
    );
    assert!(matches!(ka_parsed, Ok(ProDjLinkPacket::KeepAlive { .. })));
    if let Ok(ProDjLinkPacket::KeepAlive {
        device_num,
        ip_v4,
        name,
    }) = ka_parsed
    {
        assert_eq!(device_num, 4);
        assert_eq!(ip_v4, ip);
        assert_eq!(ProDjLinkPacket::name_as_ascii(&name), "SP16-LIVE-V3");
    }

    // Overlong name (> 20 bytes) truncates cleanly to exact 20-byte ASCII window.
    assert_eq!(
        encode_keepalive_packet(&mut ka_buf, 1, ip, b"ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        Ok(PRO_DJ_LINK_KEEPALIVE_LEN)
    );
    let long_parsed = parse_packet(
        PRO_DJ_LINK_KEEPALIVE_PORT,
        &ka_buf[..PRO_DJ_LINK_KEEPALIVE_LEN],
    );
    assert!(matches!(long_parsed, Ok(ProDjLinkPacket::KeepAlive { .. })));
    if let Ok(ProDjLinkPacket::KeepAlive { name, .. }) = long_parsed {
        assert_eq!(
            ProDjLinkPacket::name_as_ascii(&name),
            "ABCDEFGHIJKLMNOPQRST"
        );
    }

    // Non-ASCII bytes in name stop ASCII prefix extraction safely.
    let mut non_ascii = [b'X'; PRO_DJ_LINK_NAME_LEN];
    non_ascii[3] = 0xFE;
    assert_eq!(ProDjLinkPacket::name_as_ascii(&non_ascii), "XXX");

    // Beat (port 50001): test all valid beat_in_bar values 1..=4.
    let mut beat_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    for beat_in_bar in 1..=4u8 {
        let bpm = 12_400 + u16::from(beat_in_bar) * 50;
        let next_ms = 480 - u32::from(beat_in_bar) * 10;
        assert_eq!(
            encode_beat_packet(&mut beat_buf, 2, b"CDJ-3000", bpm, beat_in_bar, next_ms),
            Ok(PRO_DJ_LINK_BEAT_LEN)
        );
        assert_eq!(
            parse_packet(PRO_DJ_LINK_BEAT_PORT, &beat_buf),
            Ok(ProDjLinkPacket::Beat {
                device_num: 2,
                bpm_x100: bpm,
                beat_in_bar,
                next_beat_ms: next_ms,
                next_bar_ms: Some(next_ms.saturating_mul(9 - u32::from(beat_in_bar))),
            })
        );
    }

    // Status (port 50002): all 4 combinations of (playing, master).
    let mut status_buf = [0u8; PRO_DJ_LINK_STATUS_MIN_LEN];
    for &(playing, master) in &[(false, false), (true, false), (false, true), (true, true)] {
        let pitch = PRO_DJ_LINK_NEUTRAL_PITCH.wrapping_add(0x0000_2244);
        assert_eq!(
            encode_status_packet(
                &mut status_buf,
                3,
                b"CDJ-3000",
                playing,
                master,
                13_050,
                pitch
            ),
            Ok(PRO_DJ_LINK_STATUS_MIN_LEN)
        );
        assert_eq!(
            parse_packet(PRO_DJ_LINK_STATUS_PORT, &status_buf),
            Ok(ProDjLinkPacket::Status {
                device_num: 3,
                playing,
                master,
                bpm_x100: 13_050,
                pitch_raw: pitch,
                beat_number: None,
                beat_in_bar: None,
            })
        );
    }
}

#[test]
fn prodjlink_adversarial_truncated_wrong_magic_wrong_port_and_corrupt_packets_rejected() {
    let mut ka_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    let mut beat_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    let mut status_buf = [0u8; PRO_DJ_LINK_STATUS_MIN_LEN];
    let ip = [169, 254, 16, 16];

    assert_eq!(
        encode_keepalive_packet(&mut ka_buf, 1, ip, b"SP16"),
        Ok(PRO_DJ_LINK_KEEPALIVE_LEN)
    );
    assert_eq!(
        encode_beat_packet(&mut beat_buf, 1, b"SP16", 12_800, 1, 468),
        Ok(PRO_DJ_LINK_BEAT_LEN)
    );
    assert_eq!(
        encode_status_packet(
            &mut status_buf,
            1,
            b"SP16",
            true,
            true,
            12_800,
            PRO_DJ_LINK_NEUTRAL_PITCH
        ),
        Ok(PRO_DJ_LINK_STATUS_MIN_LEN)
    );

    // 1. Every truncated length 0..min_len cleanly rejected on all 3 ports.
    for len in 0..PRO_DJ_LINK_KEEPALIVE_LEN {
        assert_eq!(
            parse_packet(PRO_DJ_LINK_KEEPALIVE_PORT, &ka_buf[..len]),
            Err(ProDjLinkError::PacketTooShort {
                actual: len,
                min: PRO_DJ_LINK_KEEPALIVE_LEN,
            })
        );
    }
    for len in 0..PRO_DJ_LINK_BEAT_LEN {
        assert_eq!(
            parse_packet(PRO_DJ_LINK_BEAT_PORT, &beat_buf[..len]),
            Err(ProDjLinkError::PacketTooShort {
                actual: len,
                min: PRO_DJ_LINK_BEAT_LEN,
            })
        );
    }
    for len in 0..PRO_DJ_LINK_STATUS_MIN_LEN {
        assert_eq!(
            parse_packet(PRO_DJ_LINK_STATUS_PORT, &status_buf[..len]),
            Err(ProDjLinkError::PacketTooShort {
                actual: len,
                min: PRO_DJ_LINK_STATUS_MIN_LEN,
            })
        );
    }

    // 2. Wrong UDP ports cleanly rejected.
    for bad_port in [0u16, 80, 49999, 50003, 65535] {
        assert_eq!(
            parse_packet(bad_port, &beat_buf),
            Err(ProDjLinkError::UnsupportedPort(bad_port))
        );
    }

    // 3. Cross-port subtype mismatch cleanly rejected.
    assert_eq!(
        parse_packet(PRO_DJ_LINK_BEAT_PORT, &ka_buf),
        Err(ProDjLinkError::UnexpectedSubtype {
            expected: PRO_DJ_LINK_SUBTYPE_BEAT,
            actual: PRO_DJ_LINK_SUBTYPE_KEEPALIVE,
        })
    );
    assert_eq!(
        parse_packet(PRO_DJ_LINK_STATUS_PORT, &beat_buf),
        Err(ProDjLinkError::UnexpectedSubtype {
            expected: PRO_DJ_LINK_SUBTYPE_STATUS,
            actual: PRO_DJ_LINK_SUBTYPE_BEAT,
        })
    );
    assert_eq!(
        parse_packet(PRO_DJ_LINK_KEEPALIVE_PORT, &status_buf),
        Err(ProDjLinkError::UnexpectedSubtype {
            expected: PRO_DJ_LINK_SUBTYPE_KEEPALIVE,
            actual: PRO_DJ_LINK_SUBTYPE_STATUS,
        })
    );

    // 4. Corrupted magic bytes (flip every single byte position 0..10).
    for pos in 0..PRO_DJ_LINK_MAGIC_LEN {
        let mut bad_magic = beat_buf;
        bad_magic[pos] ^= 0x01;
        assert_eq!(
            parse_packet(PRO_DJ_LINK_BEAT_PORT, &bad_magic),
            Err(ProDjLinkError::InvalidMagic)
        );
    }

    // 5. Oversized datagram (> 1024 bytes) cleanly rejected.
    let huge = vec![0xAAu8; PRO_DJ_LINK_MAX_PACKET_LEN + 1];
    assert_eq!(
        parse_packet(PRO_DJ_LINK_STATUS_PORT, &huge),
        Err(ProDjLinkError::PacketTooLarge {
            actual: PRO_DJ_LINK_MAX_PACKET_LEN + 1,
            max: PRO_DJ_LINK_MAX_PACKET_LEN,
        })
    );

    // 6. Invalid device_num == 0 and beat_in_bar outside 1..=4 rejected at encode and parse time.
    assert_eq!(
        encode_keepalive_packet(&mut ka_buf, 0, ip, b"SP16"),
        Err(ProDjLinkError::InvalidDeviceNum(0))
    );
    assert_eq!(
        encode_beat_packet(&mut beat_buf, 0, b"SP16", 12_000, 1, 500),
        Err(ProDjLinkError::InvalidDeviceNum(0))
    );
    assert_eq!(
        encode_status_packet(
            &mut status_buf,
            0,
            b"SP16",
            false,
            false,
            12_000,
            PRO_DJ_LINK_NEUTRAL_PITCH
        ),
        Err(ProDjLinkError::InvalidDeviceNum(0))
    );
    for bad_beat in [0u8, 5, 9, 255] {
        assert_eq!(
            encode_beat_packet(&mut beat_buf, 1, b"SP16", 12_000, bad_beat, 500),
            Err(ProDjLinkError::InvalidBeatInBar(bad_beat))
        );
    }

    let mut bad_dev_ka = ka_buf;
    bad_dev_ka[0x24] = 0;
    assert_eq!(
        parse_packet(PRO_DJ_LINK_KEEPALIVE_PORT, &bad_dev_ka),
        Err(ProDjLinkError::InvalidDeviceNum(0))
    );

    let mut bad_dev_beat = beat_buf;
    bad_dev_beat[0x21] = 0;
    assert_eq!(
        parse_packet(PRO_DJ_LINK_BEAT_PORT, &bad_dev_beat),
        Err(ProDjLinkError::InvalidDeviceNum(0))
    );

    let mut bad_beat_in_bar = beat_buf;
    bad_beat_in_bar[0x5C] = 0;
    assert_eq!(
        parse_packet(PRO_DJ_LINK_BEAT_PORT, &bad_beat_in_bar),
        Err(ProDjLinkError::InvalidBeatInBar(0))
    );

    let mut bad_dev_status = status_buf;
    bad_dev_status[0x21] = 0;
    assert_eq!(
        parse_packet(PRO_DJ_LINK_STATUS_PORT, &bad_dev_status),
        Err(ProDjLinkError::InvalidDeviceNum(0))
    );

    // 7. Deterministic adversarial corruption sweep across all 3 ports (never panics).
    let mut seed: u64 = 0xD1B5_4A32_D192_ED03;
    let mut corrupt = [0u8; 256];
    for len in [0usize, 1, 10, 11, 53, 54, 95, 96, 147, 148, 256] {
        for byte in &mut corrupt[..len] {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            *byte = (seed >> 56) as u8;
        }
        for port in [
            PRO_DJ_LINK_KEEPALIVE_PORT,
            PRO_DJ_LINK_BEAT_PORT,
            PRO_DJ_LINK_STATUS_PORT,
        ] {
            assert!(parse_packet(port, &corrupt[..len]).is_err());
        }
    }
}

#[test]
fn prodjlink_sync_guard_enforces_stage_lock_bpm_bounds_jump_spikes_and_flood_cap() {
    // Defaults: STAGE_LOCK = true, SYNC_GUARD = true.
    let mut guard = SyncGuard::new(12_800);
    assert!(guard.is_stage_locked());
    assert!(guard.is_sync_guard_enabled());
    assert_eq!(guard.current_bpm_x100(), 12_800);

    let beat_129 = ProDjLinkPacket::Beat {
        device_num: 1,
        bpm_x100: 12_900,
        beat_in_bar: 1,
        next_beat_ms: 465,
        next_bar_ms: None,
    };
    let status_master_129 = ProDjLinkPacket::Status {
        device_num: 1,
        playing: true,
        master: true,
        bpm_x100: 12_900,
        pitch_raw: PRO_DJ_LINK_NEUTRAL_PITCH,
        beat_number: None,
        beat_in_bar: None,
    };
    let keepalive = ProDjLinkPacket::KeepAlive {
        device_num: 1,
        ip_v4: [169, 254, 16, 16],
        name: [0u8; PRO_DJ_LINK_NAME_LEN],
    };

    // STAGE_LOCK = true blocks BPM & transport mutations while permitting passive KeepAlive.
    assert_eq!(
        guard.allow_transport_change(),
        Err(SyncGuardError::StageLocked)
    );
    assert_eq!(guard.evaluate_bpm(12_900), Err(SyncGuardError::StageLocked));
    assert_eq!(
        guard.evaluate_packet(&beat_129, 1_000),
        Err(SyncGuardError::StageLocked)
    );
    assert_eq!(
        guard.evaluate_packet(&status_master_129, 2_000),
        Err(SyncGuardError::StageLocked)
    );
    assert_eq!(guard.evaluate_packet(&keepalive, 3_000), Ok(None));
    assert_eq!(guard.current_bpm_x100(), 12_800);

    // Unlock STAGE_LOCK: SYNC_GUARD enforces 40..=220 BPM and <= 15% relative jump limit.
    guard.set_stage_lock(false);
    assert_eq!(guard.allow_transport_change(), Ok(()));

    // Reject > +15% spike (128.00 -> 147.21 BPM; 12_800 * 15 / 100 = 1_920).
    assert_eq!(
        guard.evaluate_bpm(14_721),
        Err(SyncGuardError::BpmJumpRejected {
            current_bpm_x100: 12_800,
            incoming_bpm_x100: 14_721,
            delta_x100: 1_921,
        })
    );
    assert_eq!(guard.current_bpm_x100(), 12_800);

    // Reject > -15% spike (128.00 -> 108.79 BPM).
    assert_eq!(
        guard.evaluate_bpm(10_879),
        Err(SyncGuardError::BpmJumpRejected {
            current_bpm_x100: 12_800,
            incoming_bpm_x100: 10_879,
            delta_x100: 1_921,
        })
    );
    assert_eq!(guard.current_bpm_x100(), 12_800);

    // Reject out-of-range BPMs (0, < 40.00, > 220.00, 0xFFFF sentinel).
    for bad_bpm in [0u16, 3_999, 22_001, PRO_DJ_LINK_UNKNOWN_BPM_X100] {
        assert_eq!(
            guard.evaluate_bpm(bad_bpm),
            Err(SyncGuardError::BpmOutOfRange { bpm_x100: bad_bpm })
        );
        assert_eq!(guard.current_bpm_x100(), 12_800);
    }

    // Exact boundary +/-15% steps succeed.
    assert_eq!(guard.evaluate_bpm(14_720), Ok(14_720));
    assert_eq!(guard.current_bpm_x100(), 14_720);
    assert_eq!(guard.evaluate_bpm(12_800), Ok(12_800));
    assert_eq!(guard.current_bpm_x100(), 12_800);

    // Non-master Status does not mutate BPM; master Status does.
    let non_master = ProDjLinkPacket::Status {
        device_num: 2,
        playing: true,
        master: false,
        bpm_x100: 13_500,
        pitch_raw: PRO_DJ_LINK_NEUTRAL_PITCH,
        beat_number: None,
        beat_in_bar: None,
    };
    assert_eq!(guard.evaluate_packet(&non_master, 20_000), Ok(None));
    assert_eq!(guard.current_bpm_x100(), 12_800);
    assert_eq!(
        guard.evaluate_packet(&status_master_129, 21_000),
        Ok(Some(12_900))
    );
    assert_eq!(guard.current_bpm_x100(), 12_900);

    // Flood cap (`> 200 pkt / 5 ms`, TM-V3-12) including u64::MAX wrap-around!
    let mut flood_guard = SyncGuard::new(12_000);
    flood_guard.set_stage_lock(false);
    let base_ts = u64::MAX - 1_000;
    for i in 0..PRO_DJ_LINK_FLOOD_MAX_PKTS {
        let ts = base_ts.wrapping_add(u64::from(i) * 20); // spans 0..3_980 us (< 5_000 us)
        assert_eq!(flood_guard.evaluate_packet(&keepalive, ts), Ok(None));
    }
    // Packet 201 and 202 inside the same 5 ms window MUST be rejected with FloodRateExceeded!
    let within_window = base_ts.wrapping_add(4_500);
    assert_eq!(
        flood_guard.evaluate_packet(&keepalive, within_window),
        Err(SyncGuardError::FloodRateExceeded)
    );
    assert_eq!(
        flood_guard.evaluate_packet(&beat_129, base_ts.wrapping_add(4_999)),
        Err(SyncGuardError::FloodRateExceeded)
    );
    assert_eq!(flood_guard.current_bpm_x100(), 12_000);

    // Once >= 5_000 us have elapsed across u64::MAX wrap-around, window resets cleanly.
    let next_window = base_ts.wrapping_add(PRO_DJ_LINK_FLOOD_WINDOW_US);
    assert_eq!(
        flood_guard.evaluate_packet(&beat_129, next_window),
        Ok(Some(12_900))
    );
    assert_eq!(flood_guard.current_bpm_x100(), 12_900);
}

// ---------------------------------------------------------------------------
// 2. RawMIDI (`31,250` baud) Running Status, Realtime Interleave, SysEx & Stale Filter
// ---------------------------------------------------------------------------

#[test]
fn raw_midi_running_status_interleaved_realtime_and_sysex_discard_are_lossless() {
    assert_eq!(DIN_MIDI_BAUD, 31_250);
    assert_eq!(DIN_MIDI_US_PER_BYTE, 320);
    assert_eq!(MIDI_STALE_DROP_US, 50_000);

    let mut parser = RawMidiParser::new();

    // 1. Running status across NoteOn on ch 4 with interleaved 0xF8/0xFA/0xFC mid-message.
    let wire_stream: &[u8] = &[
        0x94, // NoteOn ch 4
        0xF8, // interleaved Clock before data0
        36,   // note 36
        0xFA, // interleaved Start between data0 and data1
        118,  // vel 118 -> completes NoteOn(4, 36, 118)
        0xFC, // interleaved Stop between running-status messages
        38,   // running status data0 (note 38)
        0xF8, // interleaved Clock between data0 and data1
        0,    // vel 0 -> completes NoteOn(4, 38, 0) (note release)
        42,   // third running-status NoteOn
        95,   // vel 95
    ];

    let mut emitted = Vec::new();
    for &b in wire_stream {
        if let Some(msg) = parser.feed(b) {
            emitted.push(msg);
        }
    }
    assert_eq!(
        emitted,
        vec![
            MidiMessage::Clock,
            MidiMessage::Start,
            MidiMessage::NoteOn {
                ch: 4,
                note: 36,
                vel: 118,
            },
            MidiMessage::Stop,
            MidiMessage::Clock,
            MidiMessage::NoteOn {
                ch: 4,
                note: 38,
                vel: 0,
            },
            MidiMessage::NoteOn {
                ch: 4,
                note: 42,
                vel: 95,
            },
        ]
    );
    assert!(emitted[5].is_note_release());
    assert!(!emitted[2].is_note_release());
    assert_eq!(parser.running_status(), Some(0x94));

    // 2. Running status across ControlChange on ch 7 with interleaved realtime & Active Sensing.
    let cc_stream: &[u8] = &[0xB7, 74, 0xFE, 100, 71, 0xF8, 64, 1, 0xFB, 127];
    let mut cc_out = Vec::new();
    for &b in cc_stream {
        if let Some(msg) = parser.feed(b) {
            cc_out.push(msg);
        }
    }
    assert_eq!(
        cc_out,
        vec![
            MidiMessage::ControlChange {
                ch: 7,
                cc: 74,
                val: 100,
            },
            MidiMessage::Clock,
            MidiMessage::ControlChange {
                ch: 7,
                cc: 71,
                val: 64,
            },
            MidiMessage::Continue,
            MidiMessage::ControlChange {
                ch: 7,
                cc: 1,
                val: 127,
            },
        ]
    );
    assert_eq!(parser.running_status(), Some(0xB7));

    // 3. Large SysEx discard: cancels running status, preserves realtime inside SysEx, zero panics.
    assert_eq!(parser.feed(0xF0), None);
    assert!(parser.in_sysex());
    assert_eq!(parser.running_status(), None);
    for i in 0..1024u32 {
        assert_eq!(parser.feed((i & 0x7F) as u8), None);
        if i == 256 {
            assert_eq!(parser.feed(0xF8), Some(MidiMessage::Clock));
            assert!(parser.in_sysex());
        }
        if i == 512 {
            assert_eq!(parser.feed(0xFA), Some(MidiMessage::Start));
            assert!(parser.in_sysex());
        }
        if i == 768 {
            assert_eq!(parser.feed(0xFC), Some(MidiMessage::Stop));
            assert!(parser.in_sysex());
        }
    }
    assert_eq!(parser.feed(0xF7), None);
    assert!(!parser.in_sysex());

    // Orphan data bytes after SysEx are discarded because running status was cancelled.
    assert_eq!(parser.feed(60), None);
    assert_eq!(parser.feed(127), None);

    // Unclosed SysEx implicitly terminated by a new NoteOff status byte.
    assert_eq!(parser.feed(0xF0), None);
    assert_eq!(parser.feed(0x7E), None);
    assert_eq!(parser.feed(0x82), None);
    assert!(!parser.in_sysex());
    assert_eq!(parser.feed(48), None);
    assert_eq!(
        parser.feed(64),
        Some(MidiMessage::NoteOff {
            ch: 2,
            note: 48,
            vel: 64,
        })
    );

    // Exhaustive all-byte fuzz sweep (0x00..=0xFF repeated in pseudo-random order) never panics.
    let mut fuzz_parser = RawMidiParser::new();
    let mut lcg: u32 = 0x1234_5678;
    for _ in 0..4096 {
        lcg = lcg.wrapping_mul(1664525).wrapping_add(1013904223);
        let b = (lcg >> 24) as u8;
        let _ = fuzz_parser.feed(b);
    }
}

#[test]
fn stale_midi_filter_drops_over_50ms_keeps_fresh_and_realtime_and_handles_wraparound() {
    assert_eq!(elapsed_us_wrap_safe(100, 150), 50);
    assert_eq!(elapsed_us_wrap_safe(200, 100), 0); // clock skew saturates to 0
    assert_eq!(elapsed_us_wrap_safe(u64::MAX - 9_999, 10_000), 20_000);

    let mut filter = StaleMidiFilter::new();
    assert_eq!(filter.max_age_us(), MIDI_STALE_DROP_US);
    assert_eq!(filter.dropped_count(), 0);

    let note_on = MidiMessage::NoteOn {
        ch: 0,
        note: 60,
        vel: 110,
    };
    let cc = MidiMessage::ControlChange {
        ch: 1,
        cc: 74,
        val: 88,
    };
    let prog = MidiMessage::ProgramChange { ch: 2, program: 5 };

    // Fresh (0 us), sub-threshold (49_999 us), and exact boundary (50_000 us) accepted.
    assert_eq!(
        filter.filter_timestamped(note_on, 1_000_000, 1_000_000),
        Some((note_on, 1_000_000))
    );
    assert_eq!(
        filter.filter_timestamped(cc, 1_000_001, 1_050_000),
        Some((cc, 1_000_001))
    );
    assert_eq!(
        filter.filter_timestamped(prog, 1_000_000, 1_050_000),
        Some((prog, 1_000_001)) // monotonic clamp prevents backwards timestamp regression
    );
    assert_eq!(filter.dropped_count(), 0);

    // Strictly > 50_000 us (50_001 us) dropped for all non-realtime event kinds.
    assert_eq!(filter.filter(note_on, 1_000_000, 1_050_001), None);
    assert_eq!(filter.filter(cc, 1_000_000, 1_050_001), None);
    assert_eq!(filter.filter(prog, 1_000_000, 1_080_000), None);
    assert_eq!(filter.dropped_count(), 3);

    // System Real-Time events (Clock, Start, Continue, Stop) NEVER dropped even if aged 1 second.
    for rt_msg in [
        MidiMessage::Clock,
        MidiMessage::Start,
        MidiMessage::Continue,
        MidiMessage::Stop,
    ] {
        assert!(rt_msg.is_realtime());
        assert_eq!(filter.filter(rt_msg, 1_000_000, 2_000_000), Some(rt_msg));
    }
    assert_eq!(filter.dropped_count(), 3);

    // u64::MAX wrap-around: fresh across wrap accepted, stale across wrap dropped, realtime kept.
    let mut wrap = StaleMidiFilter::new();
    let ts_before_wrap = u64::MAX - 20_000;
    let now_after_wrap_fresh = 29_999; // elapsed = 50_000 us (exact boundary -> keep!)
    assert_eq!(
        elapsed_us_wrap_safe(ts_before_wrap, now_after_wrap_fresh),
        MIDI_STALE_DROP_US
    );
    assert_eq!(
        wrap.filter_timestamped(note_on, ts_before_wrap, now_after_wrap_fresh),
        Some((note_on, ts_before_wrap))
    );

    let now_after_wrap_stale = 30_000; // elapsed = 50_001 us (> 50_000 us -> drop!)
    assert_eq!(
        elapsed_us_wrap_safe(ts_before_wrap, now_after_wrap_stale),
        MIDI_STALE_DROP_US + 1
    );
    assert_eq!(
        wrap.filter(note_on, ts_before_wrap, now_after_wrap_stale),
        None
    );
    assert_eq!(wrap.dropped_count(), 1);
    assert_eq!(
        wrap.filter(MidiMessage::Clock, ts_before_wrap, now_after_wrap_stale),
        Some(MidiMessage::Clock)
    );
    assert_eq!(wrap.dropped_count(), 1);
}

// ---------------------------------------------------------------------------
// 3. M2 1-Hand Gestures Verified `<= 1` Modifier Across All 8 PadModes
// ---------------------------------------------------------------------------

#[test]
fn m2_one_hand_gestures_enforced_with_at_most_one_modifier_across_all_eight_pad_modes() {
    assert!(validate_gesture_rules(GESTURE_RULES));
    assert!(validate_no_home_timers(GESTURE_RULES));

    // Every canonical rule in GESTURE_RULES must obey INV-V3-03 (<= 1 modifier bit).
    for rule in GESTURE_RULES {
        assert!(
            rule.modifier_mask.count_ones() <= 1,
            "gesture rule {:?} violated <= 1 modifier invariant",
            rule
        );
    }

    // Validator must reject any hypothetical 2-modifier chord rule.
    let illegal_chord = [GestureRule {
        control: ControlId::TransportStop,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT | modifier::FUNC,
        required_mode: None,
        action: SurfaceAction::Panic,
        priority: 99,
    }];
    assert!(!validate_gesture_rules(&illegal_chord));

    let router = InputRouter::new();
    let multi_mod_chords = [
        modifier::SHIFT | modifier::FUNC,
        modifier::SHIFT | modifier::SCALE,
        modifier::SHIFT | modifier::MUTE,
        modifier::SHIFT | modifier::COPY,
        modifier::FUNC | modifier::DELETE,
    ];

    for mode in ALL_EIGHT_PAD_MODES {
        // SHIFT + SelectorPush -> OpenContextActionSheet across all 8 PadModes.
        assert_eq!(
            router.resolve(
                ControlId::SelectorPush,
                GestureTrigger::Tap,
                modifier::SHIFT,
                mode
            ),
            Some(SurfaceAction::OPEN_CONTEXT_SHEET)
        );
        assert_eq!(
            SurfaceAction::OPEN_CONTEXT_SHEET,
            SurfaceAction::OpenContextActionSheet
        );

        // SHIFT + BACK -> Global Undo across all 8 PadModes (plain BACK -> NavigateBack).
        assert_eq!(
            router.resolve(
                ControlId::BackBtn,
                GestureTrigger::Tap,
                modifier::SHIFT,
                mode
            ),
            Some(SurfaceAction::GLOBAL_UNDO)
        );
        assert_eq!(SurfaceAction::GLOBAL_UNDO, SurfaceAction::Undo);
        assert_eq!(
            router.resolve(
                ControlId::BackBtn,
                GestureTrigger::Tap,
                modifier::NONE,
                mode
            ),
            Some(SurfaceAction::NavigateBack)
        );

        // SHIFT + STOP -> Global Panic across all 8 PadModes (plain STOP -> TransportStop).
        assert_eq!(
            router.resolve(
                ControlId::TransportStop,
                GestureTrigger::Tap,
                modifier::SHIFT,
                mode
            ),
            Some(SurfaceAction::GLOBAL_PANIC)
        );
        assert_eq!(SurfaceAction::GLOBAL_PANIC, SurfaceAction::Panic);
        assert_eq!(
            router.resolve(
                ControlId::TransportStop,
                GestureTrigger::Tap,
                modifier::NONE,
                mode
            ),
            Some(SurfaceAction::TransportStop)
        );

        // INV-V3-04: HOME Tap -> immediate Home, SHIFT+HOME -> Utility, zero timers.
        assert_eq!(
            router.resolve(
                ControlId::HomeBtn,
                GestureTrigger::Tap,
                modifier::NONE,
                mode
            ),
            Some(SurfaceAction::OpenScreen(ScreenId::Home))
        );
        assert_eq!(
            router.resolve(
                ControlId::HomeBtn,
                GestureTrigger::Tap,
                modifier::SHIFT,
                mode
            ),
            Some(SurfaceAction::OpenScreen(ScreenId::Utility))
        );

        // Multi-modifier chords (> 1 modifier) MUST be rejected on every M2 control in every PadMode!
        for chord in multi_mod_chords {
            assert!(chord.count_ones() >= 2);
            assert_eq!(
                router.resolve(ControlId::SelectorPush, GestureTrigger::Tap, chord, mode),
                None
            );
            assert_eq!(
                router.resolve(ControlId::BackBtn, GestureTrigger::Tap, chord, mode),
                None
            );
            assert_eq!(
                router.resolve(ControlId::TransportStop, GestureTrigger::Tap, chord, mode),
                None
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 4. L4 Mutation-Killing Edge Cases for `midi.rs`
// ---------------------------------------------------------------------------

#[test]
fn m3_midi_parser_reset_channel_pressure_0xd0_and_stale_filter_accessors_reset_boundary() {
    // 1. RawMidiParser::reset() clears running_status, partial data0/data_count, and in_sysex.
    let mut parser = RawMidiParser::new();
    assert_eq!(parser.feed(0x92), None);
    assert_eq!(parser.feed(60), None); // partial data0 queued (data_count == 1)
    assert_eq!(parser.running_status(), Some(0x92));
    parser.reset();
    assert_eq!(parser.running_status(), None);
    assert!(!parser.in_sysex());
    assert_eq!(parser, RawMidiParser::new());
    // Following data byte after reset must NOT complete the prior partial NoteOn.
    assert_eq!(parser.feed(100), None);

    // Reset while inside SysEx clears in_sysex cleanly.
    assert_eq!(parser.feed(0xF0), None);
    assert_eq!(parser.feed(0x7E), None);
    assert!(parser.in_sysex());
    parser.reset();
    assert!(!parser.in_sysex());
    assert_eq!(parser.running_status(), None);
    assert_eq!(parser, RawMidiParser::new());

    // 2. Channel Pressure 0xD0..=0xDF (2-byte message: status + 1 pressure data byte).
    assert_eq!(parser.feed(0xD0), None);
    assert_eq!(parser.running_status(), Some(0xD0));
    assert_eq!(parser.feed(84), None); // pressure value consumed cleanly
    assert_eq!(parser.running_status(), Some(0xD0));
    // Running status pressure byte also consumed cleanly as 1-data-byte message.
    assert_eq!(parser.feed(127), None);
    assert_eq!(parser.running_status(), Some(0xD0));
    // Interleaved realtime inside Channel Pressure stream preserves 0xD0 running status.
    assert_eq!(parser.feed(0xF8), Some(MidiMessage::Clock));
    assert_eq!(parser.feed(42), None);
    assert_eq!(parser.running_status(), Some(0xD0));
    // Immediately following 2-data-byte NoteOn starts cleanly at data_count == 0.
    assert_eq!(parser.feed(0x90), None);
    assert_eq!(parser.feed(60), None);
    assert_eq!(
        parser.feed(110),
        Some(MidiMessage::NoteOn {
            ch: 0,
            note: 60,
            vel: 110,
        })
    );

    // 3. StaleMidiFilter::last_now_us(), last_emitted_ts_us(), reset(), and exact now_us == ts_us boundary.
    let mut filter = StaleMidiFilter::new();
    assert_eq!(filter.last_now_us(), None);
    assert_eq!(filter.last_emitted_ts_us(), None);
    assert_eq!(filter.dropped_count(), 0);
    assert_eq!(elapsed_us_wrap_safe(10_000, 10_000), 0);

    let note = MidiMessage::NoteOn {
        ch: 0,
        note: 64,
        vel: 100,
    };

    // First emission at exact boundary now_us == ts_us == 10_000.
    assert_eq!(
        filter.filter_timestamped(note, 10_000, 10_000),
        Some((note, 10_000))
    );
    assert_eq!(filter.last_now_us(), Some(10_000));
    assert_eq!(filter.last_emitted_ts_us(), Some(10_000));

    // Exact equality repeat (now_us == prev_now_us == ts_us == prev_emitted_ts_us) stays stable.
    assert_eq!(
        filter.filter_timestamped(note, 10_000, 10_000),
        Some((note, 10_000))
    );
    assert_eq!(filter.last_now_us(), Some(10_000));
    assert_eq!(filter.last_emitted_ts_us(), Some(10_000));

    // Strictly later now_us == ts_us == 25_000 advances both accessors cleanly.
    assert_eq!(
        filter.filter_timestamped(note, 25_000, 25_000),
        Some((note, 25_000))
    );
    assert_eq!(filter.last_now_us(), Some(25_000));
    assert_eq!(filter.last_emitted_ts_us(), Some(25_000));

    // Backwards now_us (20_000 < 25_000) and backwards ts_us (22_000 < 25_000) MUST NOT regress either accessor!
    assert_eq!(
        filter.filter_timestamped(note, 22_000, 20_000),
        Some((note, 25_000))
    );
    assert_eq!(filter.last_now_us(), Some(25_000));
    assert_eq!(filter.last_emitted_ts_us(), Some(25_000));

    // Stale event increments dropped_count while advancing last_now_us and leaving last_emitted_ts_us intact.
    assert_eq!(filter.filter_timestamped(note, 25_000, 80_000), None);
    assert_eq!(filter.dropped_count(), 1);
    assert_eq!(filter.last_now_us(), Some(80_000));
    assert_eq!(filter.last_emitted_ts_us(), Some(25_000));

    // StaleMidiFilter::reset() clears last_now_us, last_emitted_ts_us, and dropped_count back to initial state!
    filter.reset();
    assert_eq!(filter.last_now_us(), None);
    assert_eq!(filter.last_emitted_ts_us(), None);
    assert_eq!(filter.dropped_count(), 0);
    assert_eq!(filter, StaleMidiFilter::new());

    // After reset(), a lower timestamp (e.g., 500) is accepted freshly without being clamped to 25_000 or dropped by 80_000!
    assert_eq!(filter.filter_timestamped(note, 500, 500), Some((note, 500)));
    assert_eq!(filter.last_now_us(), Some(500));
    assert_eq!(filter.last_emitted_ts_us(), Some(500));
}
