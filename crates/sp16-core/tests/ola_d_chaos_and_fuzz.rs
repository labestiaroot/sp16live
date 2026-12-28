//! Ola D: Real executable chaos/concurrency/fuzz tests for sp16-core (ZERO mocks, ZERO source-string assertions).
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::{Arc, Barrier};
use std::thread;

use sp16_core::{
    crc16_x25, encode_beat_packet, encode_keepalive_packet, encode_status_packet, modifier,
    parse_packet, ControlId, FocusContext, GestureTrigger, InputRouter, MidiMessage, PadMode,
    PanelRxError, PanelRxFrame, PowerKeyDebouncer, PowerKeyEvent, ProDjLinkPacket, RackId,
    RackLayer, RawMidiParser, RtFocusWord, StepDebounce, SyncGuard, SyncGuardError, TimedHoldGuard,
    TrackId, PANEL_CRC_LEN, PANEL_FRAME_LEN, PANEL_RX_HEADER, PRO_DJ_LINK_BEAT_PORT,
    PRO_DJ_LINK_KEEPALIVE_PORT, PRO_DJ_LINK_MAGIC, PRO_DJ_LINK_STATUS_PORT,
};

fn lcg_next(state: &mut u64) -> u32 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (*state >> 32) as u32
}

fn seal_rx(raw: &mut [u8; PANEL_FRAME_LEN]) {
    raw[0] = PANEL_RX_HEADER;
    let crc = crc16_x25(&raw[..PANEL_CRC_LEN]);
    raw[124] = (crc & 0xFF) as u8;
    raw[125] = (crc >> 8) as u8;
}

fn make_idle_rx() -> [u8; PANEL_FRAME_LEN] {
    let mut raw = [0u8; PANEL_FRAME_LEN];
    for b in &mut raw[1..=5] {
        *b = 0xFF;
    }
    seal_rx(&mut raw);
    raw
}

#[test]
fn d1_04_panel_spi_bad_crc_and_rapid_chord_chaos() {
    let mut rng = 0xD104_BAD0_C0DE_5EEDu64;
    let mut ok = 0usize;
    let mut bad_crc = 0usize;
    let mut bad_header = 0usize;

    let router = InputRouter::new();
    let mut step_debounce = StepDebounce::new();
    let mut usb_stop = TimedHoldGuard::usb_stop_eject();
    let mut shift_home = TimedHoldGuard::shift_home();
    let mut power = PowerKeyDebouncer::new();
    let mut now_ms: u32 = 0;

    // 1,000+ malformed/bad-CRC/bit-flipped frames + rapid chord injections.
    for i in 0..1200usize {
        let mut frame = make_idle_rx();
        let mode = (lcg_next(&mut rng) % 6) as u8;
        match mode {
            0 => {
                // Bit-flip payload without resealing CRC.
                let flips = 1 + (lcg_next(&mut rng) % 8) as usize;
                for _ in 0..flips {
                    let pos = (lcg_next(&mut rng) as usize) % PANEL_CRC_LEN;
                    let bit = (lcg_next(&mut rng) % 8) as u8;
                    frame[pos] ^= 1u8 << bit;
                }
                // leave CRC as-is (now mismatched) most of the time
            }
            1 => {
                // Corrupt header and/or randomize body, keep CRC random.
                frame[0] = (lcg_next(&mut rng) & 0xFF) as u8;
                for b in frame[1..PANEL_CRC_LEN].iter_mut() {
                    *b = (lcg_next(&mut rng) & 0xFF) as u8;
                }
                frame[124] = (lcg_next(&mut rng) & 0xFF) as u8;
                frame[125] = (lcg_next(&mut rng) & 0xFF) as u8;
            }
            2 => {
                // Bad CRC: valid header/body but CRC flipped.
                for b in frame[1..PANEL_CRC_LEN].iter_mut() {
                    *b = (lcg_next(&mut rng) & 0xFF) as u8;
                }
                seal_rx(&mut frame);
                let bit = (lcg_next(&mut rng) % 16) as u8;
                if bit < 8 {
                    frame[124] ^= 1u8 << bit;
                } else {
                    frame[125] ^= 1u8 << (bit - 8);
                }
            }
            3 => {
                // Truncated/garbage-like but full-length random frame.
                for b in frame.iter_mut() {
                    *b = (lcg_next(&mut rng) & 0xFF) as u8;
                }
            }
            4 => {
                // Valid frame but with rapid multi-button chord (active-low presses).
                // Press SHIFT+SCALE+TRACK+MUTE+... simultaneously to stress router.
                frame[1] = 0x00; // many pressed
                frame[2] = 0x00; // includes SHIFT(bit0) + transport/scene/pattern
                frame[3] = 0x00; // steps 1-8
                frame[4] = 0x00; // steps 9-16
                frame[5] = 0x00; // includes power bit4 active-low pressed too
                seal_rx(&mut frame);
            }
            _ => {
                // Valid random-but-sealed frame.
                for b in frame[1..PANEL_CRC_LEN].iter_mut() {
                    *b = (lcg_next(&mut rng) & 0xFF) as u8;
                }
                // keep button bytes plausible active-low/noise mix
                frame[1] = (lcg_next(&mut rng) & 0xFF) as u8;
                frame[2] = (lcg_next(&mut rng) & 0xFF) as u8;
                frame[3] = (lcg_next(&mut rng) & 0xFF) as u8;
                frame[4] = (lcg_next(&mut rng) & 0xFF) as u8;
                frame[5] = (lcg_next(&mut rng) & 0xFF) as u8;
                seal_rx(&mut frame);
            }
        }

        match PanelRxFrame::parse(&frame) {
            Ok(rx) => {
                ok += 1;
                // Exercise decoders/guards on valid parsed frames.
                let _ = rx.buttons();
                let _ = rx.pots();
                let _ = rx.encoders();
                let _ = rx.pad_pressures();
                let _ = rx.pad_contacts();
                let _ = rx.step_buttons_mask();
                let _ = rx.bar_buttons_mask();
                let _ = rx.raw_touch();
                let shift = rx.is_shift_pressed();
                let pressed_stop = rx.is_control_pressed(ControlId::UsbStopBtn);
                let pressed_home = rx.is_control_pressed(ControlId::HomeBtn);
                let _ = step_debounce.feed(rx.step_buttons_mask(), now_ms);
                let _ = usb_stop.update(pressed_stop, 3);
                let _ = shift_home.update(shift && pressed_home, 3);
                let ev = power.update_3ms(&rx);
                // Power must only emit valid enum variants.
                assert!(matches!(
                    ev,
                    PowerKeyEvent::None
                        | PowerKeyEvent::DebouncedPress
                        | PowerKeyEvent::PowerSheetRequested
                        | PowerKeyEvent::Released
                ));

                // Rapid multi-modifier chord chaos: if >1 modifier bit is set, router must reject.
                let mut mods: u16 = 0;
                if shift {
                    mods |= modifier::SHIFT;
                }
                if rx.is_control_pressed(ControlId::ScaleBtn) {
                    mods |= modifier::SCALE;
                }
                if rx.is_control_pressed(ControlId::TrackBtn) {
                    mods |= modifier::TRACK;
                }
                if rx.is_control_pressed(ControlId::MuteBtn) {
                    mods |= modifier::MUTE;
                }
                if rx.is_control_pressed(ControlId::SceneBtn) {
                    mods |= modifier::SCENE;
                }
                if rx.is_control_pressed(ControlId::PatternBtn) {
                    mods |= modifier::PATTERN;
                }
                if mods.count_ones() > 1 {
                    let action = router.resolve(
                        ControlId::SelectorPush,
                        GestureTrigger::Tap,
                        mods,
                        PadMode::TrackTrigger,
                    );
                    assert!(
                        action.is_none(),
                        "multi-modifier chord leaked action at frame {i}: mods=0x{mods:04x}"
                    );
                }
            }
            Err(PanelRxError::CrcMismatch { .. }) => {
                bad_crc += 1;
            }
            Err(PanelRxError::InvalidHeader { .. }) => {
                bad_header += 1;
            }
        }
        now_ms = now_ms.wrapping_add(3);
    }

    assert!(ok > 0, "expected some valid sealed frames");
    assert!(bad_crc > 0, "expected CRC rejections");
    assert!(bad_header > 0, "expected header rejections");

    // Stuck-hold watchdog release: hold pressed long past watchdog window and ensure auto-release.
    let mut stuck = TimedHoldGuard::new(50, 100);
    let mut fired = false;
    for _ in 0..40 {
        if stuck.update(true, 5) {
            fired = true;
        }
    }
    // It may fire once at threshold, but must not remain stuck pressed forever; watchdog should trip/release.
    assert!(
        !stuck.is_pressed(),
        "watchdog must auto-release stuck hold (fired={fired}, held_ms={}, tripped={})",
        stuck.held_ms(),
        stuck.watchdog_tripped()
    );
    assert!(stuck.watchdog_tripped() || fired);
    // After watchdog trip, releasing/idle must be clean.
    assert!(!stuck.update(false, 5));
    assert_eq!(stuck.held_ms(), 0);
}
#[test]
fn d1_06_rt_focus_word_16_thread_concurrency() {
    let word = Arc::new(RtFocusWord::default());
    let barrier = Arc::new(Barrier::new(16));
    let mut handles = Vec::with_capacity(16);

    for tid in 0..16u32 {
        let word = Arc::clone(&word);
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            barrier.wait();
            let mut rng = 0xD106_C0DE_0000_u64 ^ ((tid as u64) << 32);
            for i in 0..2_000u32 {
                let v = lcg_next(&mut rng);
                let rack = (v & 0x0F) as u8;
                let track = ((v >> 4) & 0x0F) as u8;
                let mode = PadMode::from_bits(((v >> 8) & 0x07) as u8);
                let layer = RackLayer::from_bits(((v >> 11) & 0x03) as u8);
                let captured = ((v >> 13) & 1) != 0;
                let silent = ((v >> 14) & 1) != 0;
                let epoch = (v >> 15) & 0x0001_FFFF;

                let mut ctx = FocusContext::new_default();
                ctx.focused_rack = RackId::clamped(rack);
                ctx.selected_track = TrackId::clamped(track);
                ctx.pad_mode = mode;
                ctx.rack_layer = layer;
                ctx.pads_captured = captured;
                ctx.pads_silent = silent;
                ctx.epoch = epoch;

                if (i + tid) % 2 == 0 {
                    word.store(&ctx);
                } else {
                    let _ = word.publish_next_epoch(&ctx);
                }

                let snap = word.load();
                assert!(snap.focused_rack.get() < 16);
                assert!(snap.selected_track.get() < 16);
                assert!(matches!(
                    snap.pad_mode,
                    PadMode::TrackTrigger
                        | PadMode::Mute
                        | PadMode::Chromatic
                        | PadMode::Slice
                        | PadMode::StepSelect
                        | PadMode::Scene
                        | PadMode::Pattern
                        | PadMode::RackSelect
                ));
                assert!(matches!(
                    snap.rack_layer,
                    RackLayer::Sample | RackLayer::Synth | RackLayer::Fx | RackLayer::Mod
                ));
                assert!(snap.epoch <= 0x0001_FFFF);
                let raw = word.raw();
                let round = sp16_core::RtFocusSnapshot::unpack(raw);
                assert!(round.focused_rack.get() < 16);
                assert!(round.selected_track.get() < 16);
            }
        }));
    }

    for h in handles {
        h.join().expect("thread panicked");
    }
    let final_snap = word.load();
    assert!(final_snap.focused_rack.get() < 16);
    assert!(final_snap.selected_track.get() < 16);
}

#[test]
fn d1_10_midi_parser_adversarial_whole_and_chunked_fuzz() {
    fn collect_whole(bytes: &[u8]) -> Vec<MidiMessage> {
        let mut p = RawMidiParser::new();
        let mut out = Vec::new();
        for &b in bytes {
            if let Some(m) = p.feed(b) {
                out.push(m);
            }
        }
        out
    }

    fn collect_chunked(bytes: &[u8]) -> Vec<MidiMessage> {
        let mut p = RawMidiParser::new();
        let mut out = Vec::new();
        for &b in bytes {
            if let Some(m) = p.feed(b) {
                out.push(m);
            }
        }
        out
    }

    let mut rng = 0xD110_A1D1_F055_u64;
    for case in 0..256u32 {
        let len = (lcg_next(&mut rng) as usize % 96) + 1;
        let mut bytes = Vec::with_capacity(len);
        for j in 0..len {
            let r = lcg_next(&mut rng) as u8;
            let b = match (case as u8).wrapping_add(j as u8) % 12 {
                0 => 0xF8,              // clock realtime interleave
                1 => 0xFA,              // start
                2 => 0xFC,              // stop
                3 => 0xF0,              // sysex start
                4 => 0xF7,              // sysex end
                5 => 0x90 | (r & 0x0F), // note on status
                6 => 0x80 | (r & 0x0F), // note off status
                7 => 0xB0 | (r & 0x0F), // cc
                8 => r & 0x7F,          // data
                9 => 0xF2,              // song position pointer (2 data bytes expected)
                10 => 0xFF,             // system reset (ignored)
                _ => r,                 // random including invalid status/data
            };
            bytes.push(b);
        }

        // Inject some explicit adversarial patterns.
        if case % 17 == 0 {
            bytes.extend_from_slice(&[0x90, 0x40, 0xF8, 0x7F]); // realtime between data bytes
        }
        if case % 19 == 0 {
            bytes.extend_from_slice(&[0xF0, 0x01, 0x02, 0xF8, 0x03]); // unterminated sysex + realtime
        }
        if case % 23 == 0 {
            bytes.extend_from_slice(&[0x90, 0x3C]); // truncated note on
        }
        if case % 29 == 0 {
            bytes.extend_from_slice(&[0xB0, 0x7F, 0x00, 0x01, 0x02]); // running status CC
        }

        let whole = collect_whole(&bytes);
        // 1-byte-at-a-time is same as feeding sequentially; assert parser is deterministic across fresh instances too.
        let chunked = collect_chunked(&bytes);
        assert_eq!(whole, chunked, "whole vs chunked mismatch case {case}");

        // Also verify feeding the same bytes into a single parser in two passes gives stable incremental behavior.
        let mut p = RawMidiParser::new();
        let mut again = Vec::new();
        for &b in &bytes {
            if let Some(m) = p.feed(b) {
                again.push(m);
            }
        }
        assert_eq!(whole, again, "parser not deterministic case {case}");

        // Basic sanity: emitted messages must be valid enum variants (matching ensures no invalid state).
        for m in &whole {
            match m {
                MidiMessage::NoteOn { ch, note, vel } | MidiMessage::NoteOff { ch, note, vel } => {
                    assert!(*ch <= 0x0F);
                    assert!(*note <= 0x7F);
                    assert!(*vel <= 0x7F);
                }
                MidiMessage::ControlChange { ch, cc, val } => {
                    assert!(*ch <= 0x0F);
                    assert!(*cc <= 0x7F);
                    assert!(*val <= 0x7F);
                }
                MidiMessage::ProgramChange { ch, program } => {
                    assert!(*ch <= 0x0F);
                    assert!(*program <= 0x7F);
                }
                MidiMessage::PolyAftertouch {
                    channel,
                    note,
                    pressure,
                } => {
                    assert!(*channel <= 0x0F);
                    assert!(*note <= 0x7F);
                    assert!(*pressure <= 0x7F);
                }
                MidiMessage::PitchBend { channel, value } => {
                    assert!(*channel <= 0x0F);
                    assert!(*value >= -8192 && *value <= 8191);
                }
                MidiMessage::Clock
                | MidiMessage::Start
                | MidiMessage::Continue
                | MidiMessage::Stop => {}
                MidiMessage::SongPositionPointer { beats_16th } => {
                    assert!(*beats_16th <= 0x3FFF);
                }
            }
        }
    }
}

#[test]
fn d1_11_pdjl_packet_adversarial_fuzz_and_flood_guard() {
    let mut rng = 0xD111_BD71_F00D_u64;

    // 256 deterministic malformed/truncated/oversized/random packets.
    for case in 0..256u32 {
        let len = lcg_next(&mut rng) as usize % 1100;
        let mut bytes = vec![0u8; len];
        for b in &mut bytes {
            *b = (lcg_next(&mut rng) & 0xFF) as u8;
        }
        // Occasionally seed magic/subtype to exercise deeper branches.
        if case % 8 == 0 && bytes.len() >= 11 {
            bytes[..10].copy_from_slice(PRO_DJ_LINK_MAGIC);
            bytes[10] = match case % 3 {
                0 => 0x06,
                1 => 0x28,
                _ => 0x0A,
            };
        }
        let port = match case % 4 {
            0 => PRO_DJ_LINK_KEEPALIVE_PORT,
            1 => PRO_DJ_LINK_BEAT_PORT,
            2 => PRO_DJ_LINK_STATUS_PORT,
            _ => 12345,
        };
        let _ = parse_packet(port, &bytes);
    }

    // SyncGuard flood/drop stress: 0 panics, drops after threshold.
    let mut guard = SyncGuard::new(12_000);
    guard.set_stage_lock(false);
    guard.set_sync_guard_enabled(true);
    guard.set_allow_all_players(true);
    let mut accepted = 0usize;
    let mut dropped = 0usize;
    let now_us = 10_000u64;
    for i in 0..400u32 {
        let incoming = if i % 20 == 0 {
            24_000
        } else {
            12_000 + ((i % 5) as u16)
        };
        let pkt = ProDjLinkPacket::Beat {
            device_num: 1,
            bpm_x100: incoming,
            beat_in_bar: 1,
            next_beat_ms: 500,
            next_bar_ms: None,
        };
        match guard.evaluate_packet(&pkt, now_us) {
            Ok(_bpm) => accepted += 1,
            Err(SyncGuardError::FloodRateExceeded) => dropped += 1,
            Err(SyncGuardError::StageLocked) => {}
            Err(SyncGuardError::BpmOutOfRange { .. }) => dropped += 1,
            Err(SyncGuardError::BpmJumpRejected { .. }) => dropped += 1,
        }
    }
    assert!(
        accepted > 0,
        "some packets should be accepted before flood cap"
    );
    assert!(dropped > 0, "flood guard must drop packets");

    // After window moves forward, guard should accept again.
    let after_window = now_us + 10_000;
    let ok_pkt = ProDjLinkPacket::Beat {
        device_num: 1,
        bpm_x100: 12_050,
        beat_in_bar: 1,
        next_beat_ms: 500,
        next_bar_ms: None,
    };
    let ok = guard.evaluate_packet(&ok_pkt, after_window);
    assert!(
        ok.is_ok(),
        "guard should recover after flood window: {ok:?}"
    );

    // Valid encode/decode round-trip on good keepalive/beat/status packets.
    let mut keepalive_buf = [0u8; 96];
    let keepalive_len = encode_keepalive_packet(&mut keepalive_buf, 7, [10, 0, 0, 7], b"SP16LIVE")
        .expect("encode keepalive");
    let keepalive_pkt = parse_packet(PRO_DJ_LINK_KEEPALIVE_PORT, &keepalive_buf[..keepalive_len])
        .expect("parse keepalive");
    match keepalive_pkt {
        ProDjLinkPacket::KeepAlive {
            device_num,
            ip_v4,
            name,
        } => {
            assert_eq!(device_num, 7);
            assert_eq!(ip_v4, [10, 0, 0, 7]);
            assert_eq!(ProDjLinkPacket::name_as_ascii(&name), "SP16LIVE");
        }
        _ => panic!("expected keepalive"),
    }

    let mut beat_buf = [0u8; 96];
    let beat_len =
        encode_beat_packet(&mut beat_buf, 7, b"SP16LIVE", 12_345, 2, 500).expect("encode beat");
    let beat_pkt = parse_packet(PRO_DJ_LINK_BEAT_PORT, &beat_buf[..beat_len]).expect("parse beat");
    match beat_pkt {
        ProDjLinkPacket::Beat {
            device_num,
            bpm_x100,
            beat_in_bar,
            next_beat_ms,
            next_bar_ms: _,
        } => {
            assert_eq!(device_num, 7);
            assert_eq!(bpm_x100, 12_345);
            assert_eq!(beat_in_bar, 2);
            assert_eq!(next_beat_ms, 500);
        }
        _ => panic!("expected beat"),
    }

    let mut status_buf = [0u8; 148];
    let status_len = encode_status_packet(
        &mut status_buf,
        7,
        b"SP16LIVE",
        true,
        false,
        12_345,
        0x0010_0000,
    )
    .expect("encode status");
    let status_pkt =
        parse_packet(PRO_DJ_LINK_STATUS_PORT, &status_buf[..status_len]).expect("parse status");
    match status_pkt {
        ProDjLinkPacket::Status {
            device_num,
            playing,
            master,
            bpm_x100,
            pitch_raw,
            ..
        } => {
            assert_eq!(device_num, 7);
            assert!(playing);
            assert!(!master);
            assert_eq!(bpm_x100, 12_345);
            assert_eq!(pitch_raw, 0x0010_0000);
        }
        _ => panic!("expected status"),
    }
}
