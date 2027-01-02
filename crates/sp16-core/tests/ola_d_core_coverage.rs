#![allow(
    clippy::float_cmp,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic
)]

use sp16_core::hardware::{DimLevel, LampFrame, LedLevel};
use sp16_core::lamp_rules::LampSchedule;
use sp16_core::midi::{
    elapsed_us_wrap_safe, DinBudget, MidiMessage, MidiSynthProfile, MidiTrackTxGen, NrpnAssembler,
    NrpnMessage, RawMidiParser, StaleMidiFilter, DIN_MIDI_BAUD, DIN_MIDI_US_PER_BYTE,
    MIDI_STALE_DROP_US,
};
use sp16_core::panel::{
    crc16_x25, unswab32_rx, ButtonEdgeTracker, EncoderDeltaTracker, MonoLed, PadEvent,
    PadVelocityTracker, PanelRxError, PanelRxFrame, PanelTxFrame, PotDecoder, PotId,
    PowerKeyDebouncer, PowerKeyEvent, StripLive, PAD_CONTACT_OFF_THRESHOLD,
    PAD_CONTACT_ON_THRESHOLD, PAD_HIT_THRESHOLD, PAD_RELEASE_THRESHOLD, PAD_VELOCITY_CEILING,
    PAD_VELOCITY_FLOOR, PANEL_BUTTON_MAP, PANEL_FRAME_LEN, PANEL_FRAME_WORDS, PANEL_POWER_BIT_MASK,
    PANEL_POWER_RX_BYTE, PANEL_SHIFT_BIT_MASK, PANEL_SHIFT_RX_BYTE, PANEL_TICK_MS,
    PANEL_TX_HARD_MUTE_IDX, PANEL_TX_SYNC_IDX, POWER_DEBOUNCE_FRAMES, TX_HARD_MUTE_FRAME,
    TX_HARD_MUTE_FRAME_SWAB32,
};
use sp16_core::params::{
    clamp_param, denormalize, lock_slot_for_param, normalize, param_by_lock_slot, param_spec,
    LockSlot, ParamCurve, ParamId, ParamUnit, PARAM_SPECS,
};
use sp16_core::surface::{EncoderAccel, POWER_SHEET_HOLD_MS};
use sp16_core::touch::{
    Dsx1128Debouncer, RawTouchSample, TouchCalError, TouchCalibration, TouchEvent,
};
use sp16_core::xy_fx::{XyFxMode, XyFxParams, XyFxTarget, XyTrackGroup};
use sp16_core::ControlId;

fn make_rx(power_pressed: bool) -> [u8; PANEL_FRAME_LEN] {
    let mut raw = [0u8; PANEL_FRAME_LEN];
    raw[0] = 0x01;
    raw[1..=5].copy_from_slice(&[0x00, 0x00, 0x00, 0x00, PANEL_POWER_BIT_MASK]);
    if power_pressed {
        raw[PANEL_POWER_RX_BYTE] &= !PANEL_POWER_BIT_MASK;
    }
    let crc = crc16_x25(&raw[..124]);
    raw[124] = (crc & 0xFF) as u8;
    raw[125] = (crc >> 8) as u8;
    raw
}

fn seal_rx(raw: &mut [u8; PANEL_FRAME_LEN]) {
    raw[0] = 0x01;
    let crc = crc16_x25(&raw[..124]);
    raw[124] = (crc & 0xFF) as u8;
    raw[125] = (crc >> 8) as u8;
}

#[test]
fn params_registry_exhaustive_contract() {
    assert_eq!(ParamId::COUNT, 46);
    assert_eq!(LockSlot::COUNT, 46);
    assert_eq!(PARAM_SPECS.len(), ParamId::COUNT);

    for (idx, spec_entry) in PARAM_SPECS.iter().enumerate().take(ParamId::COUNT) {
        let id = ParamId::from_index(idx).expect("id");
        let slot = LockSlot::from_index(idx).expect("slot");
        assert_eq!(id.index(), idx);
        assert_eq!(slot.index(), idx);
        assert_eq!(ParamId::from_index_unchecked(idx), id);
        assert_eq!(LockSlot::from_index_unchecked(idx), slot);
        assert!(!id.name().is_empty());
        assert!(!slot.name().is_empty());
        assert_eq!(format!("{id}"), id.name());
        assert_eq!(format!("{slot}"), slot.name());

        let spec = param_spec(id);
        assert_eq!(spec.id, id);
        assert_eq!(spec_entry.id, id);
        assert_eq!(spec.name, id.name());
        assert!(spec.max >= spec.min);
        assert!(spec.default_val.is_finite());
        assert!(spec.default_val >= spec.min && spec.default_val <= spec.max);

        // lock-slot roundtrip and uniqueness-by-slot
        assert_eq!(lock_slot_for_param(id), Some(slot));
        assert_eq!(param_by_lock_slot(slot), Some(id));

        let clamped = clamp_param(id, spec.default_val);
        assert_eq!(clamped, spec.default_val);
        let n = normalize(id, spec.default_val);
        assert!((0.0..=1.0).contains(&n));
        let dn = denormalize(id, n);
        // stepped/ratio params can quantize, but must remain in-range and finite
        assert!(dn.is_finite());
        assert!(dn >= spec.min && dn <= spec.max);

        // clamp edges and non-finite
        assert_eq!(clamp_param(id, f32::NEG_INFINITY), spec.default_val);
        assert_eq!(clamp_param(id, f32::NAN), spec.default_val);
        let below = clamp_param(id, spec.min - 9999.0);
        let above = clamp_param(id, spec.max + 9999.0);
        assert_eq!(below, spec.min);
        assert_eq!(above, spec.max);

        // normalize/denormalize bounds
        assert!(normalize(id, spec.min) <= 0.0001);
        assert!(normalize(id, spec.max) >= 0.9999);
        assert_eq!(denormalize(id, -1.0), clamp_param(id, spec.min));
        assert_eq!(denormalize(id, 2.0), clamp_param(id, spec.max));
        let den_nan = denormalize(id, f32::NAN);
        assert!(den_nan >= spec.min && den_nan <= spec.max);
    }

    assert_eq!(ParamId::from_index(ParamId::COUNT), None);
    assert_eq!(LockSlot::from_index(LockSlot::COUNT), None);

    // spot-check curve/unit coverage
    assert_eq!(param_spec(ParamId::TrackPan).curve, ParamCurve::Bipolar);
    assert_eq!(param_spec(ParamId::TrackPan).unit, ParamUnit::Raw);
    assert_eq!(
        param_spec(ParamId::FilterCutoff).curve,
        ParamCurve::Exponential
    );
    assert_eq!(param_spec(ParamId::FilterCutoff).unit, ParamUnit::Hertz);
    assert_eq!(param_spec(ParamId::PlayMode).curve, ParamCurve::Stepped);
    assert_eq!(param_spec(ParamId::AmpAttack).unit, ParamUnit::Milliseconds);
    assert_eq!(param_spec(ParamId::SeqRate).unit, ParamUnit::Ratio);
    assert_eq!(param_spec(ParamId::TrackVolume).unit, ParamUnit::Percent);
    assert_eq!(param_spec(ParamId::PitchCoarse).unit, ParamUnit::Semitones);
}

#[test]
fn xy_fx_modes_groups_and_params_contract() {
    assert_eq!(XyFxMode::COUNT, 22);
    assert_eq!(XyFxMode::ALL.len(), 22);

    for (i, mode) in XyFxMode::ALL.iter().copied().enumerate() {
        assert_eq!(mode as u8 as usize, i);
        assert_eq!(XyFxMode::from_u8(mode as u8), Some(mode));
        assert!(!mode.label().is_empty());
        assert!(!mode.id().is_empty());
        assert!(mode
            .id()
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit()));
    }
    assert_eq!(XyFxMode::from_u8(22), None);
    assert_eq!(XyFxMode::from_u8(255), None);

    // group resolution
    assert_eq!(
        XyTrackGroup::All.resolve_track_mask(0x1234, 0x5678, 0x9ABC),
        0xFFFF
    );
    assert_eq!(
        XyTrackGroup::Output.resolve_track_mask(0x1234, 0x5678, 0x9ABC),
        0x1234
    );
    assert_eq!(
        XyTrackGroup::GroupA.resolve_track_mask(0x1234, 0x5678, 0x9ABC),
        0x5678
    );
    assert_eq!(
        XyTrackGroup::GroupB.resolve_track_mask(0x1234, 0x5678, 0x9ABC),
        0x9ABC
    );
    assert_eq!(XyTrackGroup::default(), XyTrackGroup::All);

    // params defaults and active semantics
    let mut p = XyFxParams::default();
    assert_eq!(p.mode, XyFxMode::Filter);
    assert_eq!(p.target, XyFxTarget::Master);
    assert_eq!(p.track_group, XyTrackGroup::All);
    assert_eq!(p.track_mask, 0xFFFF);
    assert!((p.x - 0.5).abs() < f32::EPSILON);
    assert!((p.y - 0.5).abs() < f32::EPSILON);
    assert!((p.mix - 1.0).abs() < f32::EPSILON);
    assert!((p.release_ms - 120.0).abs() < f32::EPSILON);
    assert!((p.looper_speed - 1.0).abs() < f32::EPSILON);
    assert!(!p.active());
    p.touch = true;
    assert!(p.active());
    p.touch = false;
    p.hold = true;
    assert!(p.active());
    p.hold = false;
    p.latch = true;
    assert!(p.active());

    // target variants are constructible
    let _ = XyFxTarget::Rack(1);
    let _ = XyFxTarget::SendA;
    let _ = XyFxTarget::SendB;
    let _ = XyFxTarget::Track { rack: 2, track: 7 };
}

#[test]
fn lamp_schedule_gap_heartbeat_and_force_behaviors() {
    let mut s = LampSchedule::new();
    assert_eq!(s.min_gap_ms(), LampSchedule::DEFAULT_MIN_GAP_MS);
    assert_eq!(s.heartbeat_ms(), LampSchedule::DEFAULT_HEARTBEAT_MS);
    assert_eq!(LampSchedule::default(), LampSchedule::new());

    // first send allowed
    assert!(s.should_send(0));
    s.record_sent(0);

    // clean, no heartbeat yet
    assert!(!s.should_send(10));
    assert!(!s.should_send(249));
    assert!(s.should_send(250));

    // dirty respects min gap
    s.record_sent(100);
    s.mark_dirty();
    assert!(!s.should_send(100));
    assert!(!s.should_send(109));
    assert!(s.should_send(110));

    // force/wake/standby_resend override
    s.record_sent(200);
    assert!(!s.should_send(200));
    s.force_resend();
    assert!(s.should_send(200));
    s.record_sent(200);
    s.wake();
    assert!(s.should_send(200));
    s.record_sent(200);
    s.standby_resend();
    assert!(s.should_send(200));

    // record clears flags
    s.mark_dirty();
    s.record_sent(300);
    assert!(!s.should_send(300));
    assert!(!s.should_send(305)); // not dirty anymore, heartbeat not reached

    // custom timings
    let mut c = LampSchedule::with_timings(5, 20);
    assert!(c.should_send(0));
    c.record_sent(0);
    c.mark_dirty();
    assert!(!c.should_send(4));
    assert!(c.should_send(5));
    c.record_sent(5);
    assert!(!c.should_send(24));
    assert!(c.should_send(25));
}

#[test]
fn midi_parser_messages_filter_and_bounds() {
    assert_eq!(DIN_MIDI_BAUD, 31_250);
    assert_eq!(DIN_MIDI_US_PER_BYTE, 320);
    assert_eq!(MIDI_STALE_DROP_US, 50_000);

    // MidiMessage helpers
    let note_on = MidiMessage::NoteOn {
        ch: 1,
        note: 60,
        vel: 99,
    };
    let note_on_zero = MidiMessage::NoteOn {
        ch: 1,
        note: 60,
        vel: 0,
    };
    let note_off = MidiMessage::NoteOff {
        ch: 1,
        note: 60,
        vel: 0,
    };
    let cc = MidiMessage::ControlChange {
        ch: 2,
        cc: 74,
        val: 10,
    };
    let pc = MidiMessage::ProgramChange { ch: 0, program: 5 };
    let pat = MidiMessage::PolyAftertouch {
        channel: 3,
        note: 64,
        pressure: 90,
    };
    let pb = MidiMessage::PitchBend {
        channel: 4,
        value: -1234,
    };
    let spp = MidiMessage::SongPositionPointer { beats_16th: 128 };
    assert!(!note_on.is_realtime());
    assert!(note_on_zero.is_note_release());
    assert!(note_off.is_note_release());
    assert!(!cc.is_note_release());
    assert!(MidiMessage::Clock.is_realtime());
    assert!(MidiMessage::Start.is_realtime());
    assert!(MidiMessage::Continue.is_realtime());
    assert!(MidiMessage::Stop.is_realtime());
    assert!(!spp.is_realtime());
    // touch variants
    let _ = (note_on, cc, pc, pat, pb, spp);

    // Parser basics + running status
    let mut p = RawMidiParser::new();
    assert_eq!(p.running_status(), None);
    assert!(!p.in_sysex());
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
    // running status
    assert_eq!(p.feed(61), None);
    assert_eq!(
        p.feed(101),
        Some(MidiMessage::NoteOn {
            ch: 0,
            note: 61,
            vel: 101
        })
    );
    // note off
    assert_eq!(p.feed(0x80), None);
    assert_eq!(p.feed(60), None);
    assert_eq!(
        p.feed(64),
        Some(MidiMessage::NoteOff {
            ch: 0,
            note: 60,
            vel: 64
        })
    );
    // CC
    assert_eq!(p.feed(0xB2), None);
    assert_eq!(p.feed(1), None);
    assert_eq!(
        p.feed(2),
        Some(MidiMessage::ControlChange {
            ch: 2,
            cc: 1,
            val: 2
        })
    );
    // program change (1 data byte)
    assert_eq!(p.feed(0xC5), None);
    assert_eq!(
        p.feed(9),
        Some(MidiMessage::ProgramChange { ch: 5, program: 9 })
    );
    // channel pressure (consumed)
    assert_eq!(p.feed(0xD3), None);
    assert_eq!(p.feed(77), None);
    // poly aftertouch
    assert_eq!(p.feed(0xA1), None);
    assert_eq!(p.feed(10), None);
    assert_eq!(
        p.feed(11),
        Some(MidiMessage::PolyAftertouch {
            channel: 1,
            note: 10,
            pressure: 11
        })
    );
    // pitch bend
    assert_eq!(p.feed(0xE6), None);
    assert_eq!(p.feed(0x00), None);
    assert_eq!(
        p.feed(0x40),
        Some(MidiMessage::PitchBend {
            channel: 6,
            value: 0
        })
    );

    // realtime interleaving does not clobber state
    assert_eq!(p.feed(0x90), None);
    assert_eq!(p.feed(0xF8), Some(MidiMessage::Clock));
    assert_eq!(p.feed(0xFA), Some(MidiMessage::Start));
    assert_eq!(p.feed(0xFB), Some(MidiMessage::Continue));
    assert_eq!(p.feed(0xFC), Some(MidiMessage::Stop));
    assert_eq!(p.feed(0xFE), None); // active sensing ignored
    assert_eq!(p.feed(0xFF), None); // reset ignored
    assert_eq!(p.running_status(), Some(0x90));
    assert_eq!(p.feed(64), None);
    assert_eq!(
        p.feed(1),
        Some(MidiMessage::NoteOn {
            ch: 0,
            note: 64,
            vel: 1
        })
    );

    // SPP parse and cancel
    let mut p2 = RawMidiParser::new();
    assert_eq!(p2.feed(0xF2), None);
    assert_eq!(p2.feed(0x01), None);
    assert_eq!(
        p2.feed(0x02),
        Some(MidiMessage::SongPositionPointer { beats_16th: 0x101 })
    );
    // SPP cancelled by status
    assert_eq!(p2.feed(0xF2), None);
    assert_eq!(p2.feed(0x01), None);
    assert_eq!(p2.feed(0x90), None); // cancels pending spp
    assert_eq!(p2.feed(1), None);
    assert_eq!(
        p2.feed(2),
        Some(MidiMessage::NoteOn {
            ch: 0,
            note: 1,
            vel: 2
        })
    );

    // sysex discard and cancel
    let mut p3 = RawMidiParser::new();
    assert_eq!(p3.feed(0x90), None); // running status set
    assert_eq!(p3.feed(0xF0), None);
    assert!(p3.in_sysex());
    assert_eq!(p3.running_status(), None);
    for b in [0x00u8, 0x7F, 0x43, 0x12] {
        assert_eq!(p3.feed(b), None);
    }
    assert_eq!(p3.feed(0xF8), Some(MidiMessage::Clock)); // realtime inside sysex
    assert!(p3.in_sysex());
    assert_eq!(p3.feed(0xF7), None);
    assert!(!p3.in_sysex());
    // orphan data ignored after sysex end
    assert_eq!(p3.feed(0x40), None);

    p3.reset();
    assert_eq!(p3.running_status(), None);
    assert!(!p3.in_sysex());
}

#[test]
fn midi_filter_elapsed_wrap_and_stale_rules() {
    assert_eq!(elapsed_us_wrap_safe(100, 100), 0);
    assert_eq!(elapsed_us_wrap_safe(100, 99), 0); // skew/underflow saturates
    assert_eq!(elapsed_us_wrap_safe(100, 150), 50);
    // wraparound
    let before = u64::MAX - 10;
    let now = 20u64;
    assert_eq!(elapsed_us_wrap_safe(before, now), 31);

    let mut f = StaleMidiFilter::new();
    assert_eq!(f.max_age_us(), MIDI_STALE_DROP_US);
    assert_eq!(f.dropped_count(), 0);
    let note = MidiMessage::NoteOn {
        ch: 0,
        note: 60,
        vel: 1,
    };
    let cc = MidiMessage::ControlChange {
        ch: 0,
        cc: 1,
        val: 2,
    };
    let pc = MidiMessage::ProgramChange { ch: 0, program: 3 };
    let off = MidiMessage::NoteOff {
        ch: 0,
        note: 60,
        vel: 0,
    };

    // accepted fresh
    assert_eq!(f.filter_timestamped(note, 1000, 1000), Some((note, 1000)));
    // exact boundary accepted
    assert_eq!(f.filter(cc, 1000, 1000 + MIDI_STALE_DROP_US), Some(cc));
    // stale dropped
    assert_eq!(f.filter(pc, 1000, 1000 + MIDI_STALE_DROP_US + 1), None);
    assert_eq!(f.dropped_count(), 1);
    // realtime never dropped
    assert_eq!(
        f.filter(MidiMessage::Clock, 0, 999_999),
        Some(MidiMessage::Clock)
    );
    assert_eq!(
        f.filter(MidiMessage::Start, 0, 999_999),
        Some(MidiMessage::Start)
    );
    assert_eq!(
        f.filter(MidiMessage::Continue, 0, 999_999),
        Some(MidiMessage::Continue)
    );
    assert_eq!(
        f.filter(MidiMessage::Stop, 0, 999_999),
        Some(MidiMessage::Stop)
    );
    assert_eq!(f.dropped_count(), 1);

    // monotonic now high-water and timestamp clamp
    let mut f2 = StaleMidiFilter::with_max_age_us(100);
    assert_eq!(f2.filter_timestamped(note, 500, 500), Some((note, 500)));
    // now goes backward -> effective now stays 500, event age 0 accepted but timestamp clamped
    assert_eq!(f2.filter_timestamped(cc, 400, 450), Some((cc, 500)));
    assert_eq!(f2.last_now_us(), Some(500));
    assert_eq!(f2.last_emitted_ts_us(), Some(500));

    // reset
    let mut f3 = StaleMidiFilter::default();
    let _ = f3.filter(off, 1, 1);
    f3.reset();
    assert_eq!(f3.dropped_count(), 0);
    assert_eq!(f3.last_now_us(), None);
    assert_eq!(f3.last_emitted_ts_us(), None);
}

#[test]
fn midi_nrpn_din_budget_and_track_tx_profiles() {
    // NRPN
    let nrpn = NrpnMessage {
        channel: 2,
        param: 0x1234 & 0x3FFF,
        value: 0x2345 & 0x3FFF,
    };
    let ccs = nrpn.cc_messages();
    assert_eq!(ccs.len(), 4);
    assert_eq!(ccs, nrpn.to_ccs());
    assert_eq!(ccs, nrpn.encode());
    assert_eq!(ccs, nrpn.messages());
    assert_eq!(ccs, nrpn.as_ccs());
    let pairs = nrpn.to_cc_pairs();
    assert_eq!(pairs[0].0, 99);
    assert_eq!(pairs[1].0, 98);
    assert_eq!(pairs[2].0, 6);
    assert_eq!(pairs[3].0, 38);
    let bytes = nrpn.to_bytes();
    assert_eq!(bytes.len(), 12);
    assert_eq!(bytes[0] & 0xF0, 0xB0);
    assert_eq!(bytes[0] & 0x0F, 2);

    let mut asm = NrpnAssembler::new();
    assert_eq!(asm.channel(), 0);
    assert_eq!(asm.param(), None);
    assert_eq!(asm.value(), None);
    assert_eq!(asm.last(), None);
    assert_eq!(asm.assembled(), None);
    let mut out = None;
    for msg in nrpn.cc_messages() {
        out = asm.feed(msg);
    }
    let got = out.expect("nrpn assembled");
    assert_eq!(got.channel, 2);
    assert_eq!(got.param, nrpn.param);
    assert_eq!(got.value, nrpn.value);
    assert_eq!(asm.last(), Some(got));
    assert_eq!(asm.message(), Some(got));
    // feed_raw / aliases
    let mut asm2 = NrpnAssembler::default();
    assert_eq!(asm2.feed_raw(1, 99, 1), None);
    assert_eq!(asm2.feed_control_change(1, 98, 2), None);
    assert_eq!(asm2.push_cc(1, 6, 3), None);
    assert!(asm2.update_cc(1, 38, 4).is_some());
    asm2.reset();
    assert_eq!(asm2.last(), None);

    // DinBudget basic behavior
    let mut b = DinBudget::new(DinBudget::DEFAULT_CAPACITY_BYTES);
    assert_eq!(DinBudget::BYTES_PER_SEC, 3_125);
    assert_eq!(b.debt_bytes(), 0);
    b.reset(0);
    assert!(b.try_consume(0, 3));
    assert!(b.debt_bytes() >= 3);
    let pre = b.pre_roll_us(200);
    assert!(pre > 0);
    b.tick(1_000_000);
    assert!(b.debt_bytes() < 200);
    let mut d = DinBudget::default();
    d.tick(100);
    assert!(d.try_consume(100, 1));

    // MidiTrackTxGen / profile
    let gen = MidiTrackTxGen::new(MidiSynthProfile::PioneerAs1, 3);
    assert_eq!(gen.profile(), MidiSynthProfile::PioneerAs1);
    assert_eq!(gen.channel(), 3);
    let mut out_msgs = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];
    let n = gen.encode_chord_note_on(&[60, 64, 67, 72], 4, 120, &mut out_msgs);
    assert_eq!(n, 4);
    match out_msgs[0] {
        MidiMessage::NoteOn { ch, note, vel } => {
            assert_eq!(ch, 3);
            assert_eq!(note, 60);
            assert_eq!(vel, 120);
        }
        _ => panic!("expected note on"),
    }
    let n2 = gen.encode_chord_note_off(&[60, 64, 67, 72], 2, 0, &mut out_msgs);
    assert_eq!(n2, 2);
    let n3 = gen.encode_pitch_bend(-100, &mut out_msgs);
    assert_eq!(n3, 1);
    let n4 = gen.encode_aftertouch(60, 90, &mut out_msgs);
    assert_eq!(n4, 1);

    // bank/program mapping per profile
    assert_eq!(MidiSynthProfile::Generic.default_channel(), 0);
    assert_eq!(MidiSynthProfile::ExternalCc.default_channel(), 0);
    assert_eq!(MidiSynthProfile::PioneerAs1.bank_cc(1), Some(16));
    assert_eq!(MidiSynthProfile::PioneerAs1.bank_cc(2), Some(17));
    assert_eq!(MidiSynthProfile::Prophet6.bank_cc(1), Some(102));
    assert_eq!(MidiSynthProfile::Prophet6.bank_cc(2), Some(103));
    assert_eq!(MidiSynthProfile::ExternalCc.bank_cc(1), Some(74));
    assert_eq!(MidiSynthProfile::ExternalCc.bank_cc(2), Some(71));
    assert_eq!(MidiSynthProfile::Generic.bank_cc(1), Some(74));
    assert_eq!(MidiSynthProfile::Generic.bank_cc(2), Some(71));
    assert_eq!(MidiSynthProfile::Generic.bank_cc(9), None);

    let mut tmp = [MidiMessage::Clock; 3];
    let m = MidiSynthProfile::PioneerAs1.encode_as1_bank_program(2, 1, 2, 10, &mut tmp);
    assert_eq!(m, 3);
    let m2 = MidiSynthProfile::Generic.encode_as1_bank_program(2, 1, 2, 10, &mut tmp);
    assert_eq!(m2, 1);

    let perf = MidiTrackTxGen::new(MidiSynthProfile::PioneerAs1, 0);
    let mut buf = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];
    let count = perf.encode_performance(
        &[60, 64, 67, 71],
        4,
        100,
        0,
        1,
        Some(5),
        Some(10),
        Some(20),
        Some(100),
        Some((60, 90)),
        &mut buf,
    );
    assert!(count > 0);
    assert!(count <= MidiTrackTxGen::MAX_MSGS);
}

#[test]
fn panel_frame_encoding_crc_and_rx_decode() {
    // TX hard mute defaults
    let tx = PanelTxFrame::new_hard_mute();
    let sealed = tx.seal();
    assert_eq!(sealed[0], 0x02);
    assert_eq!(sealed[PANEL_TX_HARD_MUTE_IDX], 1);
    assert_eq!(sealed[PANEL_TX_SYNC_IDX], 0xAA);
    assert_eq!(sealed[110], 1);
    let crc = crc16_x25(&sealed[..124]);
    assert_eq!(u16::from_le_bytes([sealed[124], sealed[125]]), crc);
    let words = tx.seal_swab32();
    let round = unswab32_rx(&words);
    assert_eq!(round, sealed);
    assert_eq!(TX_HARD_MUTE_FRAME[0], 0x02);
    assert_eq!(unswab32_rx(&TX_HARD_MUTE_FRAME_SWAB32), TX_HARD_MUTE_FRAME);

    // LampFrame -> PanelTxFrame clamps and maps
    let mut lamp = LampFrame::new();
    lamp.pads_rgb[0] = [200, 10, 5];
    lamp.step_rgb[0] = [1, 2, 3];
    lamp.mono_leds = [0x11, 0x22, 0x33, 0x44, 0x55];
    lamp.dim_flags = [0x01, 0x02, 0x03];
    lamp.dimmer = 99;
    lamp.hard_mute = false;
    lamp.standby_req = true;
    lamp.button_leds = 0x00FF;
    let mut tx2 = PanelTxFrame::from_lamp_frame(&lamp);
    assert!(tx2.set_pad_rgb(15, [255, 255, 255]));
    assert!(tx2.set_step_rgb(15, [255, 255, 255]));
    assert!(!tx2.set_pad_rgb(16, [1, 2, 3]));
    assert!(!tx2.set_step_rgb(16, [1, 2, 3]));
    assert!(tx2.set_led(0, LedLevel::MAX));
    assert!(!tx2.set_led(PANEL_FRAME_LEN, LedLevel::MAX));
    tx2.set_mono_led(MonoLed::Play, true, true);
    tx2.set_mono_led(MonoLed::AfsActive, true, false);
    tx2.set_mono_led(MonoLed::AfsOver, false, false);
    tx2.set_strip_leds(0xA5);
    tx2.set_dim_flags([0xAA, 0x55, 0x0F]);
    tx2.set_dimmer(DimLevel::clamped(0));
    tx2.set_hard_mute(true);
    tx2.set_standby_ack(true);
    let sealed2 = tx2.seal();
    // clamped dimmer
    assert_eq!(sealed2[110], 1);
    // hard mute/standby bits present
    assert_eq!(sealed2[102] & 1, 1);
    assert_eq!(sealed2[103] & 1, 1);
    // sync marker
    assert_eq!(sealed2[119], 0xAA);
    // RGB clamp to 74
    assert!(sealed2[1..=96].iter().all(|&v| v <= 74));
    // mono leds/strip set
    assert_eq!(sealed2[98], 0xA5);
    assert_eq!(tx2.mono_leds()[1], 0xA5);
    assert_eq!(tx2.dim_flags(), [0xAA, 0x55, 0x0F]);

    // RX parse ok
    let raw = make_rx(false);
    let rx = PanelRxFrame::parse(&raw).expect("rx");
    assert_eq!(rx.raw_bytes()[0], 0x01);
    assert!(!rx.power_pressed());
    assert!(!rx.is_shift_pressed());
    assert!(!rx.hard_mute_echo());
    let words = {
        let mut w = [0u32; PANEL_FRAME_WORDS];
        for (i, chunk) in raw.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        w
    };
    assert!(PanelRxFrame::parse_swab32(&words).is_ok());

    // header / crc errors
    let mut bad = raw;
    bad[0] = 0x00;
    seal_rx(&mut bad);
    // seal_rx sets header back to 0x01, so test bad header directly
    let mut bad_header = raw;
    bad_header[0] = 0xFF;
    let err = PanelRxFrame::parse(&bad_header).unwrap_err();
    assert!(matches!(err, PanelRxError::InvalidHeader { found: 0xFF }));
    let mut bad_crc = raw;
    bad_crc[10] ^= 0x55;
    let err2 = PanelRxFrame::parse(&bad_crc).unwrap_err();
    assert!(matches!(err2, PanelRxError::CrcMismatch { .. }));

    // power/shift and control mapping
    let mut r2 = make_rx(true);
    r2[PANEL_SHIFT_RX_BYTE] |= PANEL_SHIFT_BIT_MASK; // shift pressed (active-HIGH)
                                                     // press SelectorPush (rx1 bit1), StepBtn(0) (rx3 bit0), BarBtn(2) (rx5 bit2), AfsActiveBtn (rx5 bit5)
    r2[1] |= 1 << 1;
    r2[3] |= 1 << 0;
    r2[5] |= 1 << 2;
    r2[5] |= 1 << 5;
    seal_rx(&mut r2);
    let rx2 = PanelRxFrame::parse(&r2).expect("rx2");
    assert!(rx2.power_pressed());
    assert!(rx2.is_shift_pressed());
    assert!(rx2.is_control_pressed(ControlId::PowerKey));
    assert!(rx2.is_control_pressed(ControlId::SelectorPush));
    assert!(rx2.is_control_pressed(ControlId::StepBtn(0)));
    assert!(rx2.is_control_pressed(ControlId::BarBtn(2)));
    assert!(rx2.is_control_pressed(ControlId::AfsActiveBtn));
    assert!(!rx2.is_control_pressed(ControlId::StepBtn(15)));
    assert_eq!(rx2.step_buttons_mask() & 0x0001, 0x0001);
    assert_eq!(rx2.bar_buttons_mask() & 0b0100, 0b0100);
    // bounds in is_button_pressed
    assert!(!rx2.is_button_pressed(0, 0));
    assert!(!rx2.is_button_pressed(6, 0));
    assert!(!rx2.is_button_pressed(1, 8));
}

#[test]
fn panel_decoders_edge_hysteresis_and_power_debounce() {
    // button edge tracker
    let mut raw = make_rx(false);
    // initial frame: baseline only
    let rx = PanelRxFrame::parse(&raw).expect("rx");
    let mut edges = [None; 36];
    let mut tracker = ButtonEdgeTracker::new();
    assert!(!tracker.is_initialized());
    let (n, shift_change) = tracker.update(&rx, &mut edges);
    assert_eq!(n, 0);
    assert_eq!(shift_change, Some(false));
    assert!(tracker.is_initialized());

    // press selector push (rx1 bit1) and shift (active-HIGH)
    raw[1] |= 1 << 1;
    raw[PANEL_SHIFT_RX_BYTE] |= PANEL_SHIFT_BIT_MASK;
    seal_rx(&mut raw);
    let rx2 = PanelRxFrame::parse(&raw).expect("rx2");
    let (n2, shift2) = tracker.update(&rx2, &mut edges);
    assert_eq!(shift2, Some(true));
    assert_eq!(n2, 1);
    let mut saw_selector = false;
    for e in edges.iter().flatten() {
        if e.control == ControlId::SelectorPush && e.pressed {
            saw_selector = true;
        }
    }
    assert!(saw_selector);
    tracker.reset();
    assert!(!tracker.is_initialized());

    // encoder delta tracker wrap-safe
    let mut enc = EncoderDeltaTracker::new();
    assert!(!enc.is_initialized());
    assert_eq!(enc.update([0; 7]), [0; 7]);
    assert!(enc.is_initialized());
    let d = enc.update([1, -1, 10, 0, 0, 0, 32767]);
    assert_eq!(d[0], 1);
    assert_eq!(d[1], -1);
    assert_eq!(d[2], 10);
    // wrap
    let d2 = enc.update([2, -2, 10, 0, 0, 0, -32768]);
    assert_eq!(d2[6], 1); // wrapped delta
    assert_eq!(enc.last_counters()[0], 2);
    let mut rxenc = make_rx(false);
    // put encoder 0 = 5 (big endian at 0x30)
    rxenc[0x30] = 0;
    rxenc[0x31] = 5;
    seal_rx(&mut rxenc);
    let rxenc = PanelRxFrame::parse(&rxenc).unwrap();
    let d3 = enc.update_from_rx(&rxenc);
    assert_eq!(d3[0], 3);

    // pot decoder polarity/deadband/endzones
    let mut pot = PotDecoder::new();
    let r0 = pot.update_pot(PotId::DsfDrive, 1023).unwrap(); // inverted => 0
    assert_eq!(r0.value_10bit, 0);
    assert!((r0.normalized - 0.0).abs() < 0.001);
    let r1 = pot.update_pot(PotId::MainVolume, 1023).unwrap();
    assert_eq!(r1.value_10bit, 1023);
    assert!((r1.normalized - 1.0).abs() < 0.001);
    // deadband: small move ignored
    let none = pot.update_pot(PotId::MainVolume, 1021);
    assert!(none.is_none());
    // endpoint snaps
    let r2 = pot.update_pot(PotId::DsfHpCutoff, 0).unwrap(); // inverted => 1023
    assert_eq!(r2.value_10bit, 1023);
    assert_eq!(PotDecoder::dsf_drive_gain(0) as i32, 1);
    assert!(PotDecoder::dsf_drive_gain(1023) > 3.9);

    let mut pot2 = PotDecoder::with_thresholds(1, 2);
    let all = pot2.update_all([0, 512, 1023]);
    assert!(all[0].is_some());
    assert!(all[1].is_some());
    assert!(all[2].is_some());
    assert_eq!(pot2.last_value(PotId::MainVolume), Some(512));
    pot2.reset();
    assert_eq!(pot2.last_value(PotId::MainVolume), None);
    let rxpot = PanelRxFrame::parse(&make_rx(false)).unwrap();
    let _ = pot2.update_from_rx(&rxpot);

    // pad velocity tracker
    let mut pads = PadVelocityTracker::new();
    assert!(!pads.is_held(0));
    assert!(!pads.is_held(99));
    // no event below threshold
    assert!(pads.update_pad(0, 10, 0).is_none());
    // strike
    let mut ev = None;
    for _ in 0..4 {
        ev = pads
            .update_pad(0, PAD_HIT_THRESHOLD + 100, PAD_CONTACT_ON_THRESHOLD + 10)
            .or(ev);
    }
    match ev {
        Some(PadEvent::NoteOn { pad, velocity }) => {
            assert_eq!(pad, 0);
            assert!((1..=127).contains(&velocity));
        }
        other => panic!("expected note on, got {other:?}"),
    }
    assert!(pads.is_held(0));
    // release
    let mut off = None;
    for _ in 0..20 {
        off = pads
            .update_pad(0, PAD_RELEASE_THRESHOLD - 1, PAD_CONTACT_OFF_THRESHOLD - 1)
            .or(off);
        if off.is_some() {
            break;
        }
    }
    assert!(matches!(off, Some(PadEvent::NoteOff { pad: 0 })));
    let mut out = [None; 16];
    let rxpads = PanelRxFrame::parse(&make_rx(false)).unwrap();
    let _count = pads.update_from_rx(&rxpads, &mut out);

    // velocity/aftertouch mapping edges
    assert_eq!(PadVelocityTracker::pressure_to_velocity(0), 16);
    assert_eq!(
        PadVelocityTracker::pressure_to_velocity(PAD_VELOCITY_FLOOR),
        16
    );
    assert_eq!(
        PadVelocityTracker::pressure_to_velocity(PAD_VELOCITY_CEILING),
        127
    );
    assert_eq!(PadVelocityTracker::pressure_to_velocity(500), 68);
    assert_eq!(PadVelocityTracker::pressure_to_aftertouch(0), 0);
    assert_eq!(
        PadVelocityTracker::pressure_to_aftertouch(PAD_RELEASE_THRESHOLD),
        0
    );
    assert_eq!(
        PadVelocityTracker::pressure_to_aftertouch(PAD_VELOCITY_CEILING),
        127
    );

    // power key debouncer
    let mut pwr = PowerKeyDebouncer::new();
    assert!(!pwr.idle_observed());
    assert!(!pwr.is_debounced_pressed());
    // pressed at boot is ignored until idle observed
    let pressed = PanelRxFrame::parse(&make_rx(true)).unwrap();
    let idle = PanelRxFrame::parse(&make_rx(false)).unwrap();
    assert_eq!(pwr.update(&pressed, PANEL_TICK_MS), PowerKeyEvent::None);
    assert_eq!(pwr.update(&idle, PANEL_TICK_MS), PowerKeyEvent::None);
    assert!(pwr.idle_observed());

    let mut got_press = false;
    let mut got_sheet = false;
    // hold for > 1500ms
    let frames = (POWER_SHEET_HOLD_MS as usize / PANEL_TICK_MS as usize)
        + POWER_DEBOUNCE_FRAMES as usize
        + 5;
    for _ in 0..frames {
        match pwr.update(&pressed, PANEL_TICK_MS) {
            PowerKeyEvent::DebouncedPress => got_press = true,
            PowerKeyEvent::PowerSheetRequested => got_sheet = true,
            _ => {}
        }
    }
    assert!(got_press);
    assert!(got_sheet);
    assert!(pwr.power_sheet_triggered());
    assert!(pwr.is_debounced_pressed());
    assert!(pwr.consecutive_frames() >= POWER_DEBOUNCE_FRAMES as u32);
    assert!(pwr.held_ms() >= POWER_SHEET_HOLD_MS as u32);
    assert_eq!(pwr.update_3ms(&idle), PowerKeyEvent::Released);
    assert!(!pwr.is_debounced_pressed());
    pwr.on_invalid_frame();
    // invalid frame only resets when not active
    let mut pwr2 = PowerKeyDebouncer::default();
    pwr2.on_invalid_frame();

    // strip live
    let mut s = StripLive::default();
    s.update(true, 100, 10);
    assert!(s.touched);
    assert_eq!(s.position, 100);
    assert_eq!(s.delta, 100);
    assert_eq!(s.last_touch_ms, 10);
    s.update(false, 120, 20);
    assert!(!s.touched);
    assert_eq!(s.delta, 20);
    assert_eq!(s.last_touch_ms, 10);

    // button mapping sanity
    assert!(PANEL_BUTTON_MAP.len() > 20);
    assert_eq!(PANEL_POWER_RX_BYTE, 5);
    assert_eq!(PANEL_POWER_BIT_MASK, 0x10);
    assert_eq!(PANEL_SHIFT_RX_BYTE, 2);
    assert_eq!(PANEL_SHIFT_BIT_MASK, 0x01);
}

#[test]
fn touch_calibration_and_dsx1128_debouncer_contract() {
    let cal = TouchCalibration::factory_default();
    // map corners-ish raw samples clamped to screen
    let p = cal.map(RawTouchSample::new(940, 87));
    assert!(p.x <= 799 && p.y <= 479);
    let p2 = cal.map(RawTouchSample::new(72, 866));
    assert!(p2.x <= 799 && p2.y <= 479);

    // invalid calibration rejected
    assert!(matches!(
        TouchCalibration::from_matrix([f32::NAN, 0.0, 0.0, 0.0, 1.0, 0.0]),
        Err(TouchCalError::NonFiniteInput)
    ));
    assert!(matches!(
        TouchCalibration::from_matrix([0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        Err(TouchCalError::SingularMatrix)
    ));

    // solve 5-point success and failures
    let targets = [
        (40.0, 29.0),
        (760.0, 29.0),
        (400.0, 232.0),
        (40.0, 434.0),
        (760.0, 434.0),
    ];
    let raw = [
        RawTouchSample::new(940, 87),
        RawTouchSample::new(72, 87),
        RawTouchSample::new(506, 476),
        RawTouchSample::new(940, 866),
        RawTouchSample::new(72, 866),
    ];
    let solved = TouchCalibration::solve_5_point(targets, raw).expect("solve");
    let mapped = solved.map(raw[2]);
    assert!(mapped.x.abs_diff(400) <= 20);
    assert!(mapped.y.abs_diff(232) <= 20);

    // bad inputs
    assert!(matches!(
        TouchCalibration::solve_5_point([(f32::NAN, 0.0); 5], raw),
        Err(TouchCalError::NonFiniteInput)
    ));
    // RawTouchSample::new clamps to 0..=1023, so construct an out-of-range sample
    // directly to exercise the is_in_range() guard.
    let bad_raw = [
        RawTouchSample { x: 1024, y: 0 },
        raw[1],
        raw[2],
        raw[3],
        raw[4],
    ];
    assert!(!bad_raw[0].is_in_range());
    assert!(matches!(
        TouchCalibration::solve_5_point(targets, bad_raw),
        Err(TouchCalError::RawOutOfRange)
    ));
    let tight = [RawTouchSample::new(100, 100); 5];
    assert!(matches!(
        TouchCalibration::solve_5_point(targets, tight),
        Err(TouchCalError::InsufficientRawSpan)
    ));

    // debouncer
    let mut db = Dsx1128Debouncer::default();
    assert!(!db.is_pressed());
    assert_eq!(db.last_point(), None);
    let idle = RawTouchSample::new(0, 0);
    assert_eq!(db.process(idle), TouchEvent::None);

    let active = RawTouchSample::new(500, 500);
    assert_eq!(db.process(active), TouchEvent::None); // 1
    assert_eq!(db.process(active), TouchEvent::None); // 2
    assert_eq!(db.process(active), TouchEvent::None); // 3
    match db.process(active) {
        // 4 -> down
        TouchEvent::Down(p) => {
            assert!(p.x <= 799);
            assert!(p.y <= 479);
        }
        other => panic!("expected down, got {other:?}"),
    }
    assert!(db.is_pressed());
    assert!(db.last_point().is_some());

    // small move suppressed, larger move emitted
    let near = RawTouchSample::new(501, 501);
    assert_eq!(db.process(near), TouchEvent::None);
    let moved = RawTouchSample::new(540, 540);
    match db.process(moved) {
        TouchEvent::Move(p) => {
            assert!(p.x <= 799);
        }
        other => panic!("expected move, got {other:?}"),
    }

    // jump rejection then reacquire
    let jump = RawTouchSample::new(900, 100);
    assert_eq!(db.process(jump), TouchEvent::None); // rejected
                                                    // release requires steady idle samples
    assert_eq!(db.process(idle), TouchEvent::None);
    assert_eq!(db.process(idle), TouchEvent::None);
    assert_eq!(db.process(idle), TouchEvent::None);
    assert_eq!(db.process(idle), TouchEvent::Up);
    assert!(!db.is_pressed());

    // set calibration/reset
    db.set_calibration(TouchCalibration::factory_default());
    db.reset();
    assert!(!db.is_pressed());
}

#[test]
fn encoder_accel_step_caps_and_direction_reset() {
    let mut a = EncoderAccel::new();
    assert_eq!(a.accelerate(0, 0, 128), 0);
    // first 2 detents warm-up
    assert_eq!(a.accelerate(1, 10, 128), 1);
    assert_eq!(a.accelerate(1, 20, 128), 1);
    // fast run increases multiplier
    let mut last = 1;
    for i in 0..10 {
        last = a.accelerate(1, 30 + i * 5, 128);
    }
    assert!(last >= 1);
    assert!(last <= 4); // 128 steps cap

    // direction change resets
    let r = a.accelerate(-1, 1000, 128);
    assert_eq!(r, -1);

    // idle reset
    let mut b = EncoderAccel::new();
    assert_eq!(b.accelerate(1, 0, 16), 1);
    assert_eq!(b.accelerate(1, 5000, 16), 1); // idle reset

    assert_eq!(EncoderAccel::max_multiplier_for_steps(8), 1);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(16), 1);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(32), 2);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(64), 2);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(128), 4);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(256), 4);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(512), 8);
}

#[test]
fn mono_led_wire_location_and_strip_led_exhaustive() {
    use sp16_core::panel::MonoLed;

    let all = [
        (MonoLed::BarPos1, 97usize, 0u8, Some(105usize)),
        (MonoLed::BarPos2, 97, 1, Some(105)),
        (MonoLed::BarPos3, 97, 2, Some(105)),
        (MonoLed::BarPos4, 97, 3, Some(105)),
        (MonoLed::Bar1, 97, 4, Some(105)),
        (MonoLed::Bar2, 97, 5, Some(105)),
        (MonoLed::Bar3, 97, 6, Some(105)),
        (MonoLed::Bar4, 97, 7, Some(105)),
        (MonoLed::StripLed1, 98, 0, None),
        (MonoLed::StripLed2, 98, 1, None),
        (MonoLed::StripLed3, 98, 2, None),
        (MonoLed::StripLed4, 98, 3, None),
        (MonoLed::StripLed5, 98, 4, None),
        (MonoLed::StripLed6, 98, 5, None),
        (MonoLed::StripLed7, 98, 6, None),
        (MonoLed::StripLed8, 98, 7, None),
        (MonoLed::StripHold, 99, 0, Some(106)),
        (MonoLed::Mute, 99, 1, Some(106)),
        (MonoLed::Slice, 99, 2, Some(106)),
        (MonoLed::Scale, 99, 3, Some(106)),
        (MonoLed::Track, 99, 4, Some(106)),
        (MonoLed::Stop, 99, 5, Some(106)),
        (MonoLed::Rec, 99, 6, Some(106)),
        (MonoLed::StripModePitch, 100, 0, None),
        (MonoLed::StripModeRepeat, 100, 1, None),
        (MonoLed::StripModeUser1, 100, 2, None),
        (MonoLed::StripModeUser2, 100, 3, None),
        (MonoLed::Play, 100, 4, Some(107)),
        (MonoLed::Pattern, 100, 5, Some(107)),
        (MonoLed::Scene, 100, 6, Some(107)),
        (MonoLed::AfsOver, 101, 1, None),
        (MonoLed::AfsActive, 101, 3, None),
    ];
    for (led, byte_idx, bit, dim) in all {
        assert_eq!(led.wire_location(), (byte_idx, bit, dim));
    }
    for i in 0..8u8 {
        let led = MonoLed::strip_led(i).expect("valid strip led");
        assert_eq!(led.wire_location(), (98, i, None));
    }
    assert_eq!(MonoLed::strip_led(8), None);
}

#[test]
fn ola_f_core_mutant_killers_hardware_params_xyfx_pdjl_and_touch_compose() {
    use sp16_core::prodjlink::{encode_beat_packet, SyncGuard, PRO_DJ_LINK_BEAT_LEN};
    use sp16_core::{LampFrame, LockSlot, TouchCalibration, XyFxMode};

    // 1. LampFrame::set_dim_bit clearing a previously-set bit (kills &= -> |= and delete !).
    let mut lf = LampFrame::new();
    lf.set_dim_bit(0, 2, true);
    assert_eq!(lf.dim_flags[0] & (1 << 2), 1 << 2);
    lf.set_dim_bit(0, 2, false);
    assert_eq!(lf.dim_flags[0] & (1 << 2), 0);

    // 2. LockSlot::name and XyFxMode::label/id exact strings (kills "xyzzy" return mutants).
    assert_ne!(LockSlot::from_index(0).unwrap().name(), "xyzzy");
    assert!(!LockSlot::from_index(0).unwrap().name().is_empty());
    assert_eq!(XyFxMode::Filter.label(), "Filter");
    assert_eq!(XyFxMode::Filter.id(), "filter");
    assert_eq!(XyFxMode::Delay.label(), "Delay");
    assert_eq!(XyFxMode::Delay.id(), "delay");

    // 3. Pro DJ Link SyncGuard defaults & encode_beat_packet exact length/validation.
    let mut guard = SyncGuard::new(12_000);
    assert!(guard.is_stage_locked());
    assert!(guard.is_sync_guard_enabled());
    guard.set_stage_lock(false);
    guard.set_sync_guard_enabled(false);
    assert!(!guard.is_stage_locked());
    assert!(!guard.is_sync_guard_enabled());
    assert!(guard.allows_source(1));
    assert!(guard.set_current_bpm_x100(0).is_err());
    assert!(guard.set_current_bpm_x100(12_800).is_ok());
    assert_eq!(guard.current_bpm_x100(), 12_800);

    let mut exact_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    assert_eq!(
        encode_beat_packet(&mut exact_buf, 1, b"SP16LIVE", 12_000, 1, 500),
        Ok(PRO_DJ_LINK_BEAT_LEN)
    );
    assert!(encode_beat_packet(&mut exact_buf, 0, b"SP16LIVE", 12_000, 1, 500).is_err());
    assert!(encode_beat_packet(&mut exact_buf, 1, b"SP16LIVE", 12_000, 5, 500).is_err());

    // 4. TouchCalibration::compose with full non-zero off-diagonal affine terms (kills all 14 compose mutants).
    let base =
        TouchCalibration::from_matrix([2.0, 0.3, 10.0, -0.4, 3.0, 20.0]).expect("valid base");
    let corr =
        TouchCalibration::from_matrix([1.5, -0.2, 5.0, 0.25, 0.8, -7.0]).expect("valid corr");
    let composed = base.compose(&corr);
    let m = composed.matrix();
    // [1.5*2.0 + (-0.2)*(-0.4), 1.5*0.3 + (-0.2)*3.0, 1.5*10.0 + (-0.2)*20.0 + 5.0,
    //  0.25*2.0 + 0.8*(-0.4),   0.25*0.3 + 0.8*3.0,   0.25*10.0 + 0.8*20.0 - 7.0]
    let expected = [3.08_f32, -0.15, 16.0, 0.18, 2.475, 11.5];
    for (got, exp) in m.iter().zip(expected.iter()) {
        assert!((got - exp).abs() < 1e-4, "compose mismatch: {got} vs {exp}");
    }
}

#[test]
fn ola_f_touch_is_plausible_mutant_killers() {
    use sp16_core::TouchCalibration;

    // 3-4-5 right triangle row: 0.3^2 + 0.4^2 = 0.25 exact lower scale^2 boundary.
    let min_scale = TouchCalibration::from_matrix([0.3, 0.4, 10.0, -0.4, 0.3, 20.0]).unwrap();
    let max_scale = TouchCalibration::from_matrix([1.2, 1.6, 10.0, -1.6, 1.2, 20.0]).unwrap(); // 1.44+2.56=4.0
    let too_small = TouchCalibration::from_matrix([0.2, 0.2, 10.0, -0.2, 0.2, 20.0]).unwrap(); // 0.08 < 0.25
    let too_large = TouchCalibration::from_matrix([1.5, 1.5, 10.0, -1.5, 1.5, 20.0]).unwrap(); // 4.5 > 4.0
    let unit = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 1.0, 20.0]).unwrap();

    // Exact boundaries pass (kills < -> <= and > -> >=) and out-of-range fail (kills < -> == and > -> ==).
    assert!(min_scale.is_plausible_against(&unit));
    assert!(max_scale.is_plausible_against(&unit));
    assert!(unit.is_plausible_against(&min_scale));
    assert!(unit.is_plausible_against(&max_scale));
    assert!(!too_small.is_plausible_against(&unit));
    assert!(!too_large.is_plausible_against(&unit));
    assert!(!unit.is_plausible_against(&too_small));
    assert!(!unit.is_plausible_against(&too_large));

    // Shift boundaries for unit scale (max_x=400, max_y=240).
    let shift_x_ok = TouchCalibration::from_matrix([1.0, 0.0, 405.0, 0.0, 1.0, 20.0]).unwrap();
    let shift_x_bad = TouchCalibration::from_matrix([1.0, 0.0, 415.0, 0.0, 1.0, 20.0]).unwrap();
    let shift_y_ok = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 1.0, 255.0]).unwrap();
    let shift_y_bad = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 1.0, 265.0]).unwrap();
    assert!(shift_x_ok.is_plausible_against(&unit));
    assert!(!shift_x_bad.is_plausible_against(&unit));
    assert!(shift_y_ok.is_plausible_against(&unit));
    assert!(!shift_y_bad.is_plausible_against(&unit));

    // Scaled shift with scale=2.0 (scale_sq=4.0 => max_x=800, max_y=480): shift 600 in X and 350 in Y must pass!
    let scaled_shift_ok =
        TouchCalibration::from_matrix([1.2, 1.6, 610.0, -1.6, 1.2, 370.0]).unwrap();
    assert!(scaled_shift_ok.is_plausible_against(&unit));
}

#[test]
fn ola_f_surface_panel_midi_mutant_killers() {
    use sp16_core::panel::MonoLed;
    use sp16_core::{MidiMessage, MidiTrackTxGen, PanelTxFrame, RawMidiParser, TimedHoldGuard};

    // 1. TimedHoldGuard: is_pressed, watchdog_tripped, threshold_ms exact boundaries (dt_ms deltas)
    let mut guard = TimedHoldGuard::new(250, 2_000);
    assert_eq!(guard.threshold_ms(), 250);
    assert!(!guard.is_pressed());
    assert!(!guard.watchdog_tripped());
    assert!(!guard.update(true, 100));
    assert!(guard.is_pressed());
    assert!(!guard.watchdog_tripped());
    // 100 + 149 = 249ms elapsed -> not yet fired
    assert!(!guard.update(true, 149));
    // +1ms = 250ms elapsed -> fires!
    assert!(guard.update(true, 1));
    // +1800ms = 2050ms elapsed -> watchdog trips
    assert!(!guard.update(true, 1_800));
    assert!(guard.watchdog_tripped());
    // Release clears pressed & watchdog
    assert!(!guard.update(false, 10));
    assert!(!guard.is_pressed());
    assert!(!guard.watchdog_tripped());

    // 2. PanelTxFrame::set_mono_led ON+dim then OFF (kills && -> ||, &= -> |= and delete !)
    let mut tx = PanelTxFrame::new_hard_mute();
    tx.set_mono_led(MonoLed::Play, true, true);
    let (byte_idx, bit_idx, dim_byte) = MonoLed::Play.wire_location();
    let bit_mask = 1u8 << bit_idx;
    let sealed_on = tx.seal();
    assert_ne!(sealed_on[byte_idx] & bit_mask, 0);
    if let Some(db) = dim_byte {
        assert_ne!(sealed_on[db] & bit_mask, 0);
    }
    tx.set_mono_led(MonoLed::Play, false, true);
    let sealed_off = tx.seal();
    assert_eq!(sealed_off[byte_idx] & bit_mask, 0);
    if let Some(db) = dim_byte {
        assert_eq!(sealed_off[db] & bit_mask, 0);
    }

    // 3. RawMidiParser::feed: Channel Pressure (0xD0) consumes 1 data byte without clobbering next status,
    //    and 14-bit PitchBend (0xE0) with non-zero LSB & MSB kills | -> ^
    let mut parser = RawMidiParser::new();
    assert_eq!(parser.feed(0xD2), None);
    assert_eq!(parser.feed(0x55), None);
    assert_eq!(parser.feed(0xE1), None);
    assert_eq!(parser.feed(0x7F), None);
    assert_eq!(
        parser.feed(0x40),
        Some(MidiMessage::PitchBend {
            channel: 1,
            value: ((0x40u16 << 7) | 0x7Fu16) as i16 - 8192
        })
    );

    // 4. MidiTrackTxGen::encode_chord_note_off: 7-bit note masking (& 0x7F), velocity clamp (127), and exact note count
    let tx_gen = MidiTrackTxGen::new(sp16_core::MidiSynthProfile::Generic, 0x13);
    let mut out = [MidiMessage::Clock; 32];
    let len0 = tx_gen.encode_chord_note_off(&[0xBC, 0xC0, 67, 72], 0, 0x93, &mut out);
    assert_eq!(len0, 0);
    let len2 = tx_gen.encode_chord_note_off(&[0xBC, 0xC0, 67, 72], 2, 0x93, &mut out);
    assert_eq!(len2, 2);
    assert_eq!(
        out[0],
        MidiMessage::NoteOff {
            ch: 3,
            note: 60,
            vel: 127
        }
    );
    assert_eq!(
        out[1],
        MidiMessage::NoteOff {
            ch: 3,
            note: 64,
            vel: 127
        }
    );
}

#[test]
fn ola_f_core_surface_midi_panel_deep_mutant_killers() {
    use sp16_core::focus::PadMode;
    use sp16_core::hardware::DimLevel;
    use sp16_core::lamp_rules::LampSchedule;
    use sp16_core::midi::{
        elapsed_us_wrap_safe, DinBudget, MidiMessage, MidiSynthProfile, MidiTrackTxGen,
        NrpnAssembler, StaleMidiFilter, MIDI_STALE_DROP_US,
    };
    use sp16_core::panel::{
        crc16_x25, PadEvent, PadVelocityTracker, PanelRxFrame, PanelTxFrame, PowerKeyDebouncer,
        PowerKeyEvent, PAD_CONTACT_ON_THRESHOLD, PAD_HIT_THRESHOLD, PAD_RELEASE_THRESHOLD,
        PAD_VELOCITY_CEILING, PAD_VELOCITY_FLOOR,
    };
    use sp16_core::surface::{EncoderAccel, PadModeHoldState, StepDebounce, TrackLengthAnchor};

    // --- surface.rs: StepDebounce exact debounce boundary ---
    let mut sd = StepDebounce::new();
    assert_eq!(sd.feed(1, 5), 1);
    assert_eq!(sd.stable_pressed_mask(), 1);
    assert_eq!(sd.feed(0, 14), 0);
    assert_eq!(sd.stable_pressed_mask(), 1);
    assert_eq!(sd.feed(0, 15), 1);
    assert_eq!(sd.stable_pressed_mask(), 0);

    // --- surface.rs: TrackLengthAnchor anchor/bar math ---
    let mut a = TrackLengthAnchor::new(2, 5);
    assert_eq!(a.len(), 4);
    assert!(!a.is_empty());
    a.set_start(10);
    assert_eq!(a.start, 5);
    assert_eq!(a.end, 5);
    a.set_end(3, 10);
    assert_eq!(a.end, 5);
    a.set_end(7, 6);
    assert_eq!(a.end, 6);
    assert!(TrackLengthAnchor::new(5, 2).is_empty());

    // --- surface.rs: PadModeHoldState press/hold/release transitions ---
    let mut pm = PadModeHoldState::new(PadMode::TrackTrigger);
    assert_eq!(pm.active(), PadMode::TrackTrigger);
    assert_eq!(pm.previous(), PadMode::TrackTrigger);
    assert!(!pm.is_engaged());
    pm.press(PadMode::Mute);
    assert_eq!(pm.active(), PadMode::TrackTrigger);
    pm.tick(299);
    assert!(!pm.is_engaged());
    assert_eq!(pm.active(), PadMode::TrackTrigger);
    pm.tick(1);
    assert!(pm.is_engaged());
    assert_eq!(pm.active(), PadMode::Mute);
    assert_eq!(pm.release(PadMode::Mute), PadMode::TrackTrigger);
    assert_eq!(pm.active(), PadMode::TrackTrigger);

    let mut pm2 = PadModeHoldState::new(PadMode::TrackTrigger);
    pm2.press(PadMode::Mute);
    pm2.tick(100);
    assert!(!pm2.is_engaged());
    assert_eq!(pm2.release(PadMode::Mute), PadMode::Mute);
    assert_eq!(pm2.active(), PadMode::Mute);

    // --- surface.rs: EncoderAccel exact step acceleration + reversal reset ---
    let mut enc = EncoderAccel::new();
    assert_eq!(enc.accelerate(1, 100, 64), 1);
    assert_eq!(enc.accelerate(1, 110, 64), 1);
    assert_eq!(enc.accelerate(1, 120, 64), 2);
    assert_eq!(enc.accelerate(-1, 125, 64), -1);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(8), 1);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(32), 2);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(128), 4);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(512), 8);

    // --- lamp_rules.rs: LampSchedule min_gap / heartbeat / standby resend ---
    let mut lamp = LampSchedule::with_timings(10, 250);
    assert!(lamp.should_send(0));
    lamp.record_sent(0);
    lamp.mark_dirty();
    assert!(!lamp.should_send(9));
    assert!(lamp.should_send(10));
    lamp.record_sent(10);
    assert!(!lamp.should_send(259));
    assert!(lamp.should_send(260));
    lamp.record_sent(260);
    lamp.standby_resend();
    assert!(lamp.should_send(260));

    // --- midi.rs: StaleMidiFilter exact 50_000us boundary + wrap-safe ordering ---
    assert_eq!(MIDI_STALE_DROP_US, 50_000);
    let msg_cc = MidiMessage::ControlChange {
        ch: 0,
        cc: 1,
        val: 2,
    };
    let mut f1 = StaleMidiFilter::new();
    assert!(f1.filter_timestamped(msg_cc, 0, 50_000).is_some());
    let mut f2 = StaleMidiFilter::new();
    assert!(f2.filter_timestamped(msg_cc, 0, 50_001).is_none());
    assert_eq!(f2.dropped_count(), 1);
    let mut f3 = StaleMidiFilter::new();
    assert!(f3.filter(MidiMessage::Clock, 0, 100_000).is_some());
    // monotonic ts clamp
    let mut f4 = StaleMidiFilter::new();
    assert_eq!(f4.filter_timestamped(msg_cc, 100, 100).unwrap().1, 100);
    assert_eq!(f4.filter_timestamped(msg_cc, 50, 100).unwrap().1, 100);
    // wrap-safe helpers
    assert_eq!(elapsed_us_wrap_safe(u64::MAX - 5, 4), 10);
    assert_eq!(elapsed_us_wrap_safe(5, 0), 0);

    // --- midi.rs: DinBudget byte pacing math ---
    let mut b = DinBudget::new(96);
    b.reset(1000);
    assert!(b.try_consume(1000, 10));
    assert_eq!(b.debt_bytes(), 10);
    assert_eq!(b.pre_roll_us(100), 4480);
    b.tick(1320);
    assert_eq!(b.debt_bytes(), 9);
    let mut b2 = DinBudget::default();
    b2.reset(0);
    assert!(b2.try_consume(0, 96));
    assert!(!b2.try_consume(0, 1));

    // --- midi.rs: NrpnAssembler 14-bit MSB/LSB assembly + stale drop ---
    let mut asm = NrpnAssembler::new();
    assert_eq!(asm.feed_cc(0, 99, 0x7F), None);
    assert_eq!(asm.feed_cc(0, 98, 0x7F), None);
    assert_eq!(asm.feed_cc(0, 6, 0x7F), None);
    let got = asm.feed_cc(0, 38, 0x7F).unwrap();
    assert_eq!(got.param, 0x3FFF);
    assert_eq!(got.value, 0x3FFF);
    // stale value drop
    assert_eq!(asm.feed_cc(0, 38, 5), None);
    assert_eq!(asm.feed_cc(0, 99, 5), None);
    assert_eq!(asm.feed_cc(0, 98, 6), None);
    assert_eq!(asm.feed_cc(0, 38, 7), None);

    // --- midi.rs: MidiTrackTxGen note-on/cc/program/pitchbend clamping ---
    let gen = MidiTrackTxGen::new(MidiSynthProfile::Generic, 3);
    let mut out = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];
    let n0 = gen.encode_chord_note_on(&[0xBC, 0xC0, 67, 72], 2, 0x93, &mut out);
    assert_eq!(n0, 2);
    assert_eq!(
        out[0],
        MidiMessage::NoteOn {
            ch: 3,
            note: 60,
            vel: 127
        }
    );
    assert_eq!(
        out[1],
        MidiMessage::NoteOn {
            ch: 3,
            note: 64,
            vel: 127
        }
    );
    let ncc = gen.encode_bank_cc(1, 0x93, &mut out);
    assert_eq!(ncc, 1);
    assert_eq!(
        out[0],
        MidiMessage::ControlChange {
            ch: 3,
            cc: 74,
            val: 0x13
        }
    );
    let np = gen.encode_program_preamble(0x90, 0x91, 0x92, &mut out);
    assert_eq!(np, 1);
    assert_eq!(
        out[0],
        MidiMessage::ProgramChange {
            ch: 3,
            program: 0x12
        }
    );
    let npb = gen.encode_pitch_bend(9000, &mut out);
    assert_eq!(npb, 1);
    assert_eq!(
        out[0],
        MidiMessage::PitchBend {
            channel: 3,
            value: 8191
        }
    );
    let npb2 = gen.encode_pitch_bend(-9000, &mut out);
    assert_eq!(npb2, 1);
    assert_eq!(
        out[0],
        MidiMessage::PitchBend {
            channel: 3,
            value: -8192
        }
    );

    // --- panel.rs: PanelTxFrame brightness/dim/CRC-16/X-25 ---
    let mut tx = PanelTxFrame::new_hard_mute();
    tx.set_pad_rgb(0, [200, 10, 20]);
    tx.set_dimmer(DimLevel::clamped(0));
    let sealed = tx.seal();
    assert_eq!(sealed[49], 74);
    assert_eq!(sealed[50], 10);
    assert_eq!(sealed[51], 20);
    assert_eq!(sealed[110], 1);
    assert_eq!(sealed[119], 0xAA);
    let crc = crc16_x25(&sealed[..124]);
    assert_eq!(sealed[124], (crc & 0xFF) as u8);
    assert_eq!(sealed[125], (crc >> 8) as u8);

    // --- panel.rs: PadVelocityTracker hysteresis & 3ms spike rejection ---
    let mut trk = PadVelocityTracker::new();
    // spike rejection: hit then immediate release within peak-hold window
    assert!(trk
        .update_pad(0, PAD_HIT_THRESHOLD, PAD_CONTACT_ON_THRESHOLD)
        .is_none());
    assert!(trk.update_pad(0, 0, 0).is_none());
    assert!(!trk.is_held(0));
    // sustained hit emits NoteOn
    trk.reset();
    assert!(trk.update_pad(0, 500, 200).is_none());
    let ev = trk.update_pad(0, 500, 200).unwrap();
    assert!(matches!(ev, PadEvent::NoteOn { .. }));
    // drain blanking
    for _ in 0..6 {
        trk.update_pad(0, 500, 200);
    }
    // small aftertouch change (< hysteresis) -> no event
    assert!(trk.update_pad(0, 505, 200).is_none());
    // large change -> aftertouch event
    let at = trk.update_pad(0, 600, 200).unwrap();
    assert!(matches!(at, PadEvent::Aftertouch { pressure: 83, .. }));
    // velocity mapping boundaries
    assert_eq!(
        PadVelocityTracker::pressure_to_velocity(PAD_VELOCITY_FLOOR),
        16
    );
    assert_eq!(
        PadVelocityTracker::pressure_to_velocity(PAD_VELOCITY_CEILING),
        127
    );
    assert_eq!(
        PadVelocityTracker::pressure_to_aftertouch(PAD_RELEASE_THRESHOLD),
        0
    );
    assert_eq!(
        PadVelocityTracker::pressure_to_aftertouch(PAD_VELOCITY_CEILING),
        127
    );

    // --- panel.rs: PowerKey debounce exact 50ms boundary (17 frames) ---
    let mut pk = PowerKeyDebouncer::new();
    let rx_idle = PanelRxFrame::parse(&make_rx(false)).unwrap();
    pk.update(&rx_idle, PANEL_TICK_MS);
    let rx_press = PanelRxFrame::parse(&make_rx(true)).unwrap();
    for _ in 0..16 {
        assert_eq!(pk.update(&rx_press, PANEL_TICK_MS), PowerKeyEvent::None);
    }
    assert_eq!(
        pk.update(&rx_press, PANEL_TICK_MS),
        PowerKeyEvent::DebouncedPress
    );
}

#[test]
fn ola_f_core_midi_nrpn_focus_and_txgen_mutant_killers() {
    use sp16_core::focus::{
        PadMode, RackLayer, RtFocusSnapshot, EPOCH_MASK, EPOCH_MAX, PADS_CAPTURED_BIT,
        PADS_SILENT_BIT, PAD_MODE_MASK, RACK_LAYER_MASK, RACK_MASK, TRACK_MASK,
    };
    use sp16_core::ids::{RackId, TrackId};
    use sp16_core::midi::{
        MidiMessage, MidiSynthProfile, MidiTrackTxGen, NrpnAssembler, NrpnMessage, RawMidiParser,
    };

    // (1) RtFocusSnapshot pack/unpack with non-zero high bits in every field.
    let snap = RtFocusSnapshot {
        focused_rack: RackId::from_const(15),
        selected_track: TrackId::from_const(15),
        pad_mode: PadMode::from_bits(7),
        rack_layer: RackLayer::from_bits(3),
        pads_captured: true,
        pads_silent: true,
        epoch: EPOCH_MAX,
    };
    let packed = snap.pack();
    assert_eq!(packed, u32::MAX);
    assert_ne!(packed & RACK_MASK, 0);
    assert_ne!(packed & TRACK_MASK, 0);
    assert_ne!(packed & PAD_MODE_MASK, 0);
    assert_ne!(packed & RACK_LAYER_MASK, 0);
    assert_ne!(packed & PADS_CAPTURED_BIT, 0);
    assert_ne!(packed & PADS_SILENT_BIT, 0);
    assert_ne!(packed & EPOCH_MASK, 0);
    let unpacked = RtFocusSnapshot::unpack(packed);
    assert_eq!(unpacked.focused_rack.get(), 15);
    assert_eq!(unpacked.selected_track.get(), 15);
    assert_eq!(unpacked.pad_mode.as_u8(), 7);
    assert_eq!(unpacked.rack_layer.as_u8(), 3);
    assert!(unpacked.pads_captured);
    assert!(unpacked.pads_silent);
    assert_eq!(unpacked.epoch, EPOCH_MAX);
    assert_eq!(unpacked.pack(), packed);

    // (2) RawMidiParser::feed Channel Pressure 0xD0..=0xDF: 1 data byte, multiple channels, running status.
    for ch in 0u8..16u8 {
        let mut p = RawMidiParser::new();
        let status = 0xD0 | ch;
        assert_eq!(p.feed(status), None);
        assert_eq!(p.running_status(), Some(status));
        assert_eq!(p.feed(0x55), None);
        assert_eq!(p.running_status(), Some(status));
        assert_eq!(p.feed(0x2A), None);
        assert_eq!(p.running_status(), Some(status));
    }

    // (3) NrpnAssembler non-zero channel, param/value Some vs None, assembled + to_bytes.
    let mut asm = NrpnAssembler::new();
    assert_eq!(asm.channel(), 0);
    assert_eq!(asm.param(), None);
    assert_eq!(asm.value(), None);
    assert_eq!(asm.assembled(), None);
    assert_eq!(asm.feed_cc(5, 99, 0x55), None);
    assert_eq!(asm.channel(), 5);
    assert_eq!(asm.param(), None); // incomplete (MSB only)
    assert_eq!(asm.feed_cc(5, 98, 0x2A), None);
    assert_eq!(asm.param(), Some((0x55u16 << 7) | 0x2A));
    assert_eq!(asm.value(), None);
    assert_eq!(asm.feed_cc(5, 6, 0x3C), None);
    assert_eq!(asm.value(), Some(0x3Cu16 << 7)); // MSB-only
                                                 // MSB+LSB value with distinct bits via a separate incomplete-param path.
    let mut asm2 = NrpnAssembler::new();
    assert_eq!(asm2.feed_cc(5, 6, 0x3C), None);
    assert_eq!(asm2.feed_cc(5, 38, 0x1E), None);
    assert_eq!(asm2.value(), Some((0x3Cu16 << 7) | 0x1E));
    assert_eq!(asm2.param(), None);
    // full assembly
    let mut asm3 = NrpnAssembler::new();
    assert_eq!(asm3.feed_cc(5, 99, 0x55), None);
    assert_eq!(asm3.feed_cc(5, 98, 0x2A), None);
    assert_eq!(asm3.feed_cc(5, 6, 0x3C), None);
    let got = asm3.feed_cc(5, 38, 0x1E);
    let expected = NrpnMessage {
        channel: 5,
        param: (0x55u16 << 7) | 0x2A,
        value: (0x3Cu16 << 7) | 0x1E,
    };
    assert_eq!(got, Some(expected));
    assert_eq!(asm3.assembled(), Some(expected));
    if let Some(m) = asm3.assembled() {
        assert_eq!(
            m.to_bytes(),
            [0xB5, 99, 0x55, 0xB5, 98, 0x2A, 0xB5, 6, 0x3C, 0xB5, 38, 0x1E]
        );
    } else {
        panic!("expected assembled nrpn");
    }

    // (4) MidiSynthProfile::default_channel.
    assert_eq!(MidiSynthProfile::Generic.default_channel(), 0);
    assert_eq!(MidiSynthProfile::Prophet6.default_channel(), 0);

    // (5) MidiTrackTxGen::encode_performance exact counts/bytes/truncation boundaries.
    let gen = MidiTrackTxGen::new(MidiSynthProfile::Generic, 3);
    let mut out = [MidiMessage::Clock; MidiTrackTxGen::MAX_MSGS];

    // 0 messages
    let n0 = gen.encode_performance(
        &[0, 0, 0, 0],
        0,
        0,
        0,
        0,
        None,
        None,
        None,
        None,
        None,
        &mut out,
    );
    assert_eq!(n0, 0);

    // 1 message (program only)
    let n1 = gen.encode_performance(
        &[0, 0, 0, 0],
        0,
        0,
        0,
        0,
        Some(5),
        None,
        None,
        None,
        None,
        &mut out,
    );
    assert_eq!(n1, 1);
    assert_eq!(out[0], MidiMessage::ProgramChange { ch: 3, program: 5 });

    // 2 messages (program + bank1)
    let n2 = gen.encode_performance(
        &[0, 0, 0, 0],
        0,
        0,
        0,
        0,
        Some(5),
        Some(10),
        None,
        None,
        None,
        &mut out,
    );
    assert_eq!(n2, 2);

    // 3 messages (program + bank1 + bank2)
    let n3 = gen.encode_performance(
        &[0, 0, 0, 0],
        0,
        0,
        0,
        0,
        Some(5),
        Some(10),
        Some(20),
        None,
        None,
        &mut out,
    );
    assert_eq!(n3, 3);

    // 5 messages (program + bank1 + bank2 + pitch bend + aftertouch)
    let n5 = gen.encode_performance(
        &[0, 0, 0, 0],
        0,
        0,
        0,
        0,
        Some(5),
        Some(10),
        Some(20),
        Some(100),
        Some((60, 90)),
        &mut out,
    );
    assert_eq!(n5, 5);

    // 6 messages (+ one note)
    let n6 = gen.encode_performance(
        &[60, 0, 0, 0],
        1,
        100,
        0,
        0,
        Some(5),
        Some(10),
        Some(20),
        Some(100),
        Some((60, 90)),
        &mut out,
    );
    assert_eq!(n6, 6);

    // full feature set
    let nfull = gen.encode_performance(
        &[60, 64, 67, 71],
        4,
        100,
        0,
        1,
        Some(5),
        Some(10),
        Some(20),
        Some(100),
        Some((60, 90)),
        &mut out,
    );
    assert_eq!(nfull, 9);
    assert_eq!(out[0], MidiMessage::ProgramChange { ch: 3, program: 5 });
    assert_eq!(
        out[1],
        MidiMessage::ControlChange {
            ch: 3,
            cc: 74,
            val: 10
        }
    );
    assert_eq!(
        out[2],
        MidiMessage::ControlChange {
            ch: 3,
            cc: 71,
            val: 20
        }
    );
    assert_eq!(
        out[3],
        MidiMessage::PitchBend {
            channel: 3,
            value: 100
        }
    );
    assert_eq!(
        out[4],
        MidiMessage::PolyAftertouch {
            channel: 3,
            note: 60,
            pressure: 90
        }
    );
    assert_eq!(
        out[5],
        MidiMessage::NoteOn {
            ch: 3,
            note: 60,
            vel: 100
        }
    );
    assert_eq!(
        out[6],
        MidiMessage::NoteOn {
            ch: 3,
            note: 64,
            vel: 100
        }
    );
    assert_eq!(
        out[7],
        MidiMessage::NoteOn {
            ch: 3,
            note: 67,
            vel: 100
        }
    );
    assert_eq!(
        out[8],
        MidiMessage::NoteOn {
            ch: 3,
            note: 71,
            vel: 100
        }
    );
    assert_eq!(out[9], MidiMessage::Clock);
}
