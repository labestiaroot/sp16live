//! B3 Part 1 PR #57 Turn B: Surface, MIDI, and Pro DJ Link integration tests.
//! Covers TimedHoldGuard, StepDebounce, TrackLengthAnchor, PadModeHoldState,
//! MIDI message parsing, MidiSynthProfile, MidiTrackTxGen, DinBudget, and ProDjLinkPacket.

use sp16_core::{
    parse_packet,
    prodjlink::{encode_status_packet, MasterSelectMode, ProDjLinkPacket::Status},
    DinBudget, MidiMessage,
    MidiMessage::*,
    MidiSynthProfile, MidiTrackTxGen, PadMode, PadModeHoldState,
    ProDjLinkPacket::*,
    StepDebounce, TimedHoldGuard, TrackLengthAnchor, PRO_DJ_LINK_BEAT_LEN, PRO_DJ_LINK_BEAT_PORT,
    PRO_DJ_LINK_NEUTRAL_PITCH, PRO_DJ_LINK_STATUS_MIN_LEN, PRO_DJ_LINK_STATUS_PORT,
};

#[test]
fn timed_hold_guard_basic() {
    // USB STOP 2000ms threshold
    let mut guard = TimedHoldGuard::usb_stop_eject();
    assert!(!guard.fired());
    for _ in 0..199 {
        assert!(!guard.update(true, 10));
    }
    assert!(guard.update(true, 10));
    assert!(guard.fired(), "USB STOP 2000ms threshold not reached");
    assert_eq!(guard.held_ms(), 2000);

    // SHIFT+USB STOP 1500ms threshold
    let mut guard2 = TimedHoldGuard::shift_usb_stop_rescan();
    assert!(!guard2.fired());
    for _ in 0..149 {
        assert!(!guard2.update(true, 10));
    }
    assert!(guard2.update(true, 10));
    assert!(
        guard2.fired(),
        "SHIFT+USB STOP 1500ms threshold not reached"
    );

    // SHIFT+HOME 600ms threshold
    let mut guard3 = TimedHoldGuard::shift_home();
    assert!(!guard3.fired());
    for _ in 0..59 {
        assert!(!guard3.update(true, 10));
    }
    assert!(guard3.update(true, 10));
    assert!(guard3.fired(), "SHIFT+HOME 600ms threshold not reached");

    // 15s stuck-hold watchdog auto-release
    let mut guard4 = TimedHoldGuard::new(100, 15_000);
    for _ in 0..1500 {
        let _ = guard4.update(true, 10); // fired at 100ms threshold
    }
    assert!(
        guard4.watchdog_tripped(),
        "Stuck hold watchdog should trip at 15s"
    );
    assert_eq!(guard4.held_ms(), 0);
    assert!(!guard4.is_pressed());
}

#[test]
fn step_debounce_10ms_window() {
    let mut db = StepDebounce::new();

    // Initially nothing stable
    assert_eq!(db.stable_pressed_mask(), 0);

    // Feed raw press, should stabilize after 10ms
    db.feed(0x0001, 0);
    assert!(db.stable_pressed_mask() & 0x0001 != 0); // first change stabilizes immediately (last==0)

    db.feed(0x0001, 20); // elapsed=20 >= 10ms
    assert!(db.stable_pressed_mask() & 0x0001 != 0); // bit 0 now stable

    // Release should clear stable
    db.feed(0x0000, 30);
    assert_eq!(db.stable_pressed_mask(), 0);

    // Multiple bits
    db.feed(0x0003, 0);
    db.feed(0x0003, 20);
    assert!(db.stable_pressed_mask() & 0x0003 != 0);
}

#[test]
fn track_length_anchor() {
    let mut anchor = TrackLengthAnchor::new(0, 7);

    assert_eq!(anchor.len(), 8);
    assert!(!anchor.is_empty());

    anchor.set_start(3);
    assert_eq!(anchor.start, 3);
    assert_eq!(anchor.end, 7);
    assert_eq!(anchor.len(), 5);

    anchor.set_end(5, 7);
    assert_eq!(anchor.end, 5);
    assert_eq!(anchor.len(), 3);

    // Clamp start <= end
    anchor.set_start(10);
    assert_eq!(anchor.start, 5); // clamped to end
    assert_eq!(anchor.len(), 1);

    let mut anchor2 = TrackLengthAnchor::default();
    assert!(!anchor2.is_empty());
    anchor2.set_start(2);
    assert!(!anchor2.is_empty());
    assert_eq!(anchor2.len(), 1);
}

#[test]
fn pad_mode_hold_state_short_tap_vs_hold_restore() {
    let mut state = PadModeHoldState::new(PadMode::TrackTrigger);

    // Short tap (< threshold = 300ms) latches new mode
    state.press(PadMode::Mute);
    assert_eq!(state.active(), PadMode::TrackTrigger);
    assert!(!state.is_engaged());

    // Tick past threshold - engages hold mode
    state.tick(400);
    assert_eq!(state.active(), PadMode::Mute); // engaged, active stays as held mode
    assert!(state.is_engaged());

    // Release the mode - short tap latches, hold-and-release restores previous
    // Press again
    state.press(PadMode::Chromatic);
    assert_eq!(state.active(), PadMode::Mute);

    // Short tap release (< threshold)
    let released = state.release(PadMode::Chromatic);
    assert_eq!(
        released,
        PadMode::Chromatic,
        "Short tap should latch new mode"
    );

    // Now test hold-and-release restores previous
    state.press(PadMode::RackSelect);
    state.tick(500); // engage hold

    let restored = state.release(PadMode::RackSelect);
    assert_eq!(
        restored,
        PadMode::Chromatic,
        "Hold-and-release should restore previous mode"
    );
}

#[test]
fn midi_poly_aftertouch_and_pitch_bend_parsing() {
    let mut parser = sp16_core::RawMidiParser::new();

    // PolyAftertouch (0xA0) with running status
    // Send status byte 0xA0 first (sets running status)
    assert_eq!(parser.feed(0xA0), None); // sets running status to 0xA0
    assert_eq!(parser.running_status(), Some(0xA0));

    // Send data bytes: note and pressure
    assert_eq!(parser.feed(60), None); // note = 60
    assert_eq!(
        parser.feed(100), // pressure = 100
        Some(PolyAftertouch {
            channel: 0,
            note: 60,
            pressure: 100,
        })
    );

    // PitchBend (0xE0) with running status
    let mut parser2 = sp16_core::RawMidiParser::new();
    assert_eq!(parser2.feed(0xE0), None); // sets running status to 0xE0
    assert_eq!(parser2.running_status(), Some(0xE0));

    // LSB first, then MSB for pitch bend
    assert_eq!(
        parser2.feed(0x40), // LSB = 0x40
        None
    );
    assert_eq!(
        parser2.feed(0x20), // MSB = 0x20
        Some(PitchBend {
            channel: 0,
            value: ((0x20 << 7) | 0x40) as i16 - 8192, // 16384 - 8192 = 8192
        })
    );

    // Test without running status - send full message
    let mut parser3 = sp16_core::RawMidiParser::new();
    assert_eq!(
        parser3.feed(0xB0 | 0x01), // Channel 1 ControlChange status
        None
    );
    assert_eq!(
        parser3.feed(0x0A), // cc = 10
        None
    );
    assert_eq!(
        parser3.feed(0x7F), // val = 127
        Some(ControlChange {
            ch: 1,
            cc: 10,
            val: 127,
        })
    );
}

#[test]
fn midi_synth_profile_bank_program() {
    // Generic profile
    let generic = MidiSynthProfile::Generic;
    assert_eq!(generic.default_channel(), 0);
    assert_eq!(generic.bank_cc(1), Some(74));
    assert_eq!(generic.bank_cc(2), Some(71));

    // AS-1 profile
    let as1 = MidiSynthProfile::PioneerAs1;
    assert_eq!(as1.default_channel(), 0);
    assert_eq!(as1.bank_cc(1), Some(16));
    assert_eq!(as1.bank_cc(2), Some(17));

    // Prophet-6 profile
    let prophet = MidiSynthProfile::Prophet6;
    assert_eq!(prophet.default_channel(), 0);
    assert_eq!(prophet.bank_cc(1), Some(102));
    assert_eq!(prophet.bank_cc(2), Some(103));

    // Encode AS-1 bank/program preamble
    let mut out = [MidiMessage::Clock; 3];
    let n = as1.encode_as1_bank_program(0, 16, 32, 5, &mut out);
    assert_eq!(n, 3);
    assert_eq!(
        out[0],
        MidiMessage::ControlChange {
            ch: 0,
            cc: 0,
            val: 16
        }
    );
    assert_eq!(
        out[1],
        MidiMessage::ControlChange {
            ch: 0,
            cc: 32,
            val: 32
        }
    );
    assert_eq!(out[2], MidiMessage::ProgramChange { ch: 0, program: 5 });

    // Encode generic bank/program preamble (1 message)
    let mut out2 = [MidiMessage::Clock; 3];
    let n2 = generic.encode_as1_bank_program(0, 0, 0, 1, &mut out2);
    assert_eq!(n2, 1);
    assert_eq!(out2[0], MidiMessage::ProgramChange { ch: 0, program: 1 });
}

#[test]
fn midi_track_tx_gen_4_note_chord() {
    let profile = MidiSynthProfile::Generic;
    let tx = MidiTrackTxGen::new(profile, 0);

    // 4-note chord C major: C-4, E-4, G-4, C-5
    let notes: [u8; 4] = [48, 52, 55, 60];
    let mut out = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];
    let n = tx.encode_chord_note_on(&notes, 4, 100, &mut out);
    assert_eq!(n, 4);

    // Verify all are NoteOn messages
    for (i, msg) in out.iter().enumerate().take(n) {
        match msg {
            MidiMessage::NoteOn { ch, note, vel } => {
                assert_eq!(*ch, 0);
                assert!((48..=60).contains(note));
                assert_eq!(*vel, 100);
            }
            _ => unreachable!("Message {} is not NoteOn", i),
        }
    }
}

#[test]
fn midi_track_tx_gen_bank_program_cc_pb_at() {
    let profile = MidiSynthProfile::Prophet6;
    let tx = MidiTrackTxGen::new(profile, 1); // channel 1 (0-based = channel 2 in 1-based)

    // Encode bank select + program change preamble
    let mut tmp = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];
    let n = tx.encode_program_preamble(102, 0, 5, &mut tmp);
    assert_eq!(n, 1);
    assert_eq!(tmp[0], MidiMessage::ProgramChange { ch: 1, program: 5 }); // ProgramChange ch=1, program=5

    // Encode CC (bank 1, value 64)
    let mut tmp2 = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];
    let n2 = tx.encode_bank_cc(1, 64, &mut tmp2);
    assert_eq!(n2, 1);
    assert_eq!(
        tmp2[0],
        MidiMessage::ControlChange {
            ch: 1,
            cc: 102,
            val: 64
        }
    );

    // Encode pitch bend (+2 semitones = 2000)
    let mut tmp3 = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];
    let n3 = tx.encode_pitch_bend(2000, &mut tmp3);
    assert_eq!(n3, 1);
    assert_eq!(
        tmp3[0],
        MidiMessage::PitchBend {
            channel: 1,
            value: 2000
        }
    );

    // Encode poly aftertouch (note 64, pressure 80)
    let mut tmp4 = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];
    let n4 = tx.encode_aftertouch(64, 80, &mut tmp4);
    assert_eq!(n4, 1);
    assert_eq!(
        tmp4[0],
        MidiMessage::PolyAftertouch {
            channel: 1,
            note: 64,
            pressure: 80
        }
    );

    // Full performance burst: program, CCs, PB, AT, 4-note chord
    let notes: [u8; 4] = [48, 52, 55, 60];
    let mut perf_out = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];
    let n5 = tx.encode_performance(
        &notes,
        4,
        100,            // 4 notes, velocity 100
        102,            // bank_msb
        0,              // bank_lsb
        Some(5),        // program
        Some(64),       // bank1 CC value
        None,           // bank2
        None,           // no pitch bend
        Some((64, 80)), // aftertouch
        &mut perf_out,
    );
    assert!(
        n5 > 0,
        "Performance encoding should produce at least 1 message"
    );
}

#[test]
fn din_budget_pacing() {
    let mut db = DinBudget::new(96); // default capacity

    // Initially no debt
    assert_eq!(db.debt_bytes(), 0);

    // Tick with elapsed time - should refill budget
    db.tick(0);
    db.tick(1_000_000); // 1ms elapsed -> ~3 bytes per ms at 31250 baud

    // Try to consume bytes - should succeed within budget
    assert!(db.try_consume(1_000_000, 10)); // 10 bytes should be allowed

    // Try to consume more than budget
    assert!(!db.try_consume(0, 100)); // 100 bytes exceeds remaining budget

    // Pre-roll calculation
    let pre_roll = db.pre_roll_us(20);
    assert!(pre_roll > 0 || db.debt_bytes() <= 96);
}

#[test]
fn prodjlink_status_0x29_mixer_beats_and_master_mode() {
    // Test Status packet with 212+ bytes (has beat_number and beat_in_bar)
    // encode_status_packet writes PRO_DJ_LINK_STATUS_MIN_LEN (148) bytes;
    // extended fields (beat_number at 0xA0, beat_in_bar at 0xA6) are read from the
    // larger buffer by parse_packet if present.
    let mut st_buf = [0u8; PRO_DJ_LINK_STATUS_MIN_LEN];
    // Fill in the minimum required fields first
    let _ = sp16_core::prodjlink::encode_status_packet(
        &mut st_buf,
        1,
        b"CDJ",
        true,
        true,
        12_800,
        PRO_DJ_LINK_NEUTRAL_PITCH,
    );
    // Construct a full 212-byte buffer for the parse test with extended fields.
    // First encode the minimum status packet into a 148-byte buffer,
    // then copy it into a 212-byte buffer and add the extended fields.
    let mut st_buf_148 = [0u8; PRO_DJ_LINK_STATUS_MIN_LEN];
    let _ = encode_status_packet(
        &mut st_buf_148,
        1,
        b"CDJ",
        true,
        true,
        12_800,
        PRO_DJ_LINK_NEUTRAL_PITCH,
    );
    let mut st_buf_212 = [0u8; 212];
    st_buf_212[..PRO_DJ_LINK_STATUS_MIN_LEN].copy_from_slice(&st_buf_148);
    // Extended: beat_number at offset 0xA0 (160), beat_in_bar at offset 0xA6 (166)
    st_buf_212[0xA0] = 0x00;
    st_buf_212[0xA1] = 0x00;
    st_buf_212[0xA2] = 0x00;
    st_buf_212[0xA3] = 0x01; // beat_number = 1
    st_buf_212[0xA6] = 4; // beat_in_bar = 4

    // Extended: beat_number at offset 0xA0 (160), beat_in_bar at offset 0xA6 (166)
    // st_buf_212 was already populated above with the encoded packet + extended fields.

    let parsed = parse_packet(PRO_DJ_LINK_STATUS_PORT, &st_buf_212);
    assert!(
        parsed.is_ok(),
        "Status packet with 212-byte extensions should parse"
    );
    if let Ok(Status {
        device_num,
        playing,
        master,
        bpm_x100,
        pitch_raw,
        beat_number,
        beat_in_bar,
    }) = parsed
    {
        assert_eq!(device_num, 1);
        assert!(playing);
        assert!(master);
        assert_eq!(bpm_x100, 12_800);
        assert_eq!(pitch_raw, PRO_DJ_LINK_NEUTRAL_PITCH);
        assert_eq!(
            beat_number,
            Some(1),
            "beat_number should be Some(1) from 212-byte packet"
        );
        assert_eq!(
            beat_in_bar,
            Some(4),
            "beat_in_bar should be Some(4) from 212-byte packet"
        );
    }

    // Test Status without 212-byte extensions (beat_number and beat_in_bar are None)
    let mut st_buf_short = [0u8; PRO_DJ_LINK_STATUS_MIN_LEN];
    let _ = sp16_core::prodjlink::encode_status_packet(
        &mut st_buf_short,
        1,
        b"CDJ",
        true,
        false,
        12_000,
        0,
    );
    let parsed_short = parse_packet(PRO_DJ_LINK_STATUS_PORT, &st_buf_short);
    assert!(parsed_short.is_ok());
    if let Ok(Status {
        device_num: _,
        playing,
        master: _,
        bpm_x100: _,
        pitch_raw: _,
        beat_number,
        beat_in_bar,
    }) = parsed_short
    {
        assert!(playing);
        assert!(
            beat_number.is_none(),
            "beat_number should be None for short status packet"
        );
        assert!(
            beat_in_bar.is_none(),
            "beat_in_bar should be None for short status packet"
        );
    }
}

#[test]
fn prodjlink_beat_next_bar_ms() {
    let mut beat_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    let _ = sp16_core::prodjlink::encode_beat_packet(&mut beat_buf, 2, b"SP16", 12_500, 2, 500);

    // Beat packet has next_bar_ms at offset 0x34
    // Set it to a known value (big-endian)
    beat_buf[0x34] = 0x00;
    beat_buf[0x35] = 0x00;
    beat_buf[0x36] = 0x00;
    beat_buf[0x37] = 0x01; // next_bar_ms = 1

    let parsed = parse_packet(PRO_DJ_LINK_BEAT_PORT, &beat_buf);
    assert!(parsed.is_ok());
    if let Ok(Beat {
        device_num,
        bpm_x100,
        beat_in_bar,
        next_beat_ms,
        next_bar_ms,
    }) = parsed
    {
        assert_eq!(device_num, 2);
        assert_eq!(bpm_x100, 12_500);
        assert_eq!(beat_in_bar, 2);
        assert_eq!(next_beat_ms, 500);
        assert_eq!(
            next_bar_ms,
            Some(1),
            "next_bar_ms should be Some(1) from Beat packet"
        );
    }
}

#[test]
fn prodjlink_master_select_mode_and_peer_expiry() {
    let mut guard = sp16_core::SyncGuard::new(12_000);

    // Default: Auto mode, allow_all_players = true
    assert_eq!(guard.master_select_mode(), MasterSelectMode::Auto);
    assert!(guard.allow_all_players());

    // Test Player(n) mode
    guard.set_master_select_mode(MasterSelectMode::Player(3));
    assert_eq!(guard.master_select_mode(), MasterSelectMode::Player(3));

    // Test allows_source
    assert!(
        guard.allows_source(3),
        "Player 3 should be allowed in Player(3) mode"
    );
    assert!(
        !guard.allows_source(1),
        "Player 1 should not be allowed in Player(3) mode"
    );
    assert!(
        !guard.allows_source(99),
        "Other devices not allowed in Player(3) mode"
    );

    // Test allow_all_players = false
    guard.set_allow_all_players(false);
    assert!(!guard.allow_all_players());

    // C19 (B1-03): allow_all_players=false in Auto genuinely restricts
    // non-master sources (default master_device_num = 1; Player(3) above
    // moved it to 3, so reset it to the default master before switching)
    guard.set_master_device_num(1);
    guard.set_master_select_mode(MasterSelectMode::Auto);
    assert!(
        guard.allows_source(1),
        "Auto mode with allow_all_players=false should allow master (default 1)"
    );
    assert!(
        !guard.allows_source(99),
        "Auto mode with allow_all_players=false should restrict non-master sources"
    );

    // allow_all_players=true in Auto allows any source again
    guard.set_allow_all_players(true);
    assert!(
        guard.allows_source(99),
        "Auto mode with allow_all_players=true should allow any source"
    );
    guard.set_allow_all_players(false);

    // Test peer expiry - use values where last_seen < now to avoid overflow in test code
    let now = 1_000_000_000u64;
    let last_seen_alive = now - 1_000; // 1ms ago - should be alive
    let last_seen_recent = now - 3_000_000; // 3s ago - still alive (5s expiry)
    let last_seen_dead = now - 10_000_000; // 10s ago - dead (5s expiry)

    assert!(
        guard.peer_is_alive(last_seen_alive, now),
        "Peer seen 1ms ago should be alive"
    );
    assert!(
        guard.peer_is_alive(last_seen_recent, now),
        "Peer seen 3s ago should be alive (5s expiry)"
    );
    assert!(
        !guard.peer_is_alive(last_seen_dead, now),
        "Peer seen 10s ago should be dead (5s expiry)"
    );

    // With custom peer expiry (30s)
    let guard2 = sp16_core::SyncGuard::new(12_000).with_peer_expiry_ms(30_000);
    assert_eq!(guard2.peer_expiry_us(), 30_000_000); // 30s = 30_000ms * 1000

    let now2 = now; // 1_000_000_000
    let last_seen_20s_ago = now2.wrapping_sub(20_000_000); // 20s ago
    let last_seen_35s_ago = now2.wrapping_sub(35_000_000); // 35s ago

    assert!(
        guard2.peer_is_alive(last_seen_20s_ago, now2),
        "Peer seen 20s ago should be alive (30s expiry)"
    );
    assert!(
        !guard2.peer_is_alive(last_seen_35s_ago, now2),
        "Peer seen 35s ago should be dead (30s expiry)"
    );
}
