#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
use super::*;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicU32;
use std::sync::mpsc;

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("sp16_live_cov_{tag}_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&p);
    p
}

#[derive(Default)]
struct FakeStorageBackend {
    usb_host: bool,
    sync_ok: bool,
    remount_ro_ok: bool,
    remount_rw_ok: bool,
    unmount_ok: bool,
    bind_ok: bool,
    disable_ok: bool,
    sync_calls: u32,
    ro_calls: u32,
    rw_calls: u32,
    unmount_calls: u32,
    bind_calls: u32,
    disable_calls: u32,
}

impl sp16_model::StorageOsBackend for FakeStorageBackend {
    fn is_usb_host_configured(&self) -> bool {
        self.usb_host
    }
    fn sync_all(&mut self) -> Result<(), sp16_model::StorageLeaseError> {
        self.sync_calls += 1;
        if self.sync_ok {
            Ok(())
        } else {
            Err(sp16_model::StorageLeaseError::BackendIo("sync".to_string()))
        }
    }
    fn remount_readonly(
        &mut self,
        _mount_point: &str,
    ) -> Result<(), sp16_model::StorageLeaseError> {
        self.ro_calls += 1;
        if self.remount_ro_ok {
            Ok(())
        } else {
            Err(sp16_model::StorageLeaseError::BackendIo("ro".to_string()))
        }
    }
    fn remount_readwrite(
        &mut self,
        _mount_point: &str,
    ) -> Result<(), sp16_model::StorageLeaseError> {
        self.rw_calls += 1;
        if self.remount_rw_ok {
            Ok(())
        } else {
            Err(sp16_model::StorageLeaseError::BackendIo("rw".to_string()))
        }
    }
    fn unmount(
        &mut self,
        _mount_point: &str,
        _flags: StorageUnmountFlags,
    ) -> Result<(), sp16_model::StorageLeaseError> {
        self.unmount_calls += 1;
        if self.unmount_ok {
            Ok(())
        } else {
            Err(sp16_model::StorageLeaseError::BackendIo(
                "umount".to_string(),
            ))
        }
    }
    fn bind_usb_lun(
        &mut self,
        _target: &sp16_model::StorageExportTarget,
    ) -> Result<(), sp16_model::StorageLeaseError> {
        self.bind_calls += 1;
        if self.bind_ok {
            Ok(())
        } else {
            Err(sp16_model::StorageLeaseError::BackendIo("bind".to_string()))
        }
    }
    fn unbind_usb_lun(&mut self) -> Result<(), sp16_model::StorageLeaseError> {
        self.disable_calls += 1;
        if self.disable_ok {
            Ok(())
        } else {
            Err(sp16_model::StorageLeaseError::BackendIo(
                "unbind".to_string(),
            ))
        }
    }
}

fn fake_backend(ok: bool, usb_host: bool) -> FakeStorageBackend {
    FakeStorageBackend {
        usb_host,
        sync_ok: ok,
        remount_ro_ok: ok,
        remount_rw_ok: ok,
        unmount_ok: ok,
        bind_ok: ok,
        disable_ok: ok,
        ..Default::default()
    }
}

#[test]
fn map_fx_descriptor_covers_stock_studio_plugin_and_unknown() {
    use FxDescriptorId as D;
    let stock = [
        (D::STOCK_FILTER, StockFxKind::Filter),
        (D::STOCK_FORMANT_FILTER, StockFxKind::Filter),
        (D::STOCK_DELAY, StockFxKind::Delay),
        (D::STOCK_TAPE_ECHO, StockFxKind::Delay),
        (D::STOCK_REVERB, StockFxKind::Reverb),
        (D::STOCK_SHIMMER_REVERB, StockFxKind::Reverb),
        (D::STOCK_DRIVE, StockFxKind::Drive),
        (D::STOCK_BITCRUSHER, StockFxKind::Bitcrusher),
        (D::STOCK_LOFI_VINYL, StockFxKind::Bitcrusher),
        (D::STOCK_CHORUS, StockFxKind::Chorus),
        (D::STOCK_STEREO_WIDTH, StockFxKind::StereoWidth),
        (D::STOCK_MID_SIDE_EQ, StockFxKind::StereoWidth),
        (D::STOCK_PHASER, StockFxKind::Phaser),
        (D::STOCK_FLANGER, StockFxKind::Flanger),
        (D::STOCK_RING_MOD, StockFxKind::VintagePitch),
        (D::STOCK_TREMOLO, StockFxKind::AutoFilter),
        (D::STOCK_ISOLATOR, StockFxKind::Utility),
        (D::STOCK_LIMITER, StockFxKind::MasterLimiter),
        (D::STOCK_TRANSIENT_SHAPER, StockFxKind::MasterLimiter),
        (D::STOCK_MULTIBAND_COMP, StockFxKind::MasterLimiter),
    ];
    for (id, kind) in stock {
        assert_eq!(map_fx_descriptor(id), Some(MappedFxKind::Stock(kind)));
    }
    let studio = [
        (D::STUDIO_EQ, StudioFxKind::Eq),
        (D::STUDIO_MID_SIDE_EQ, StudioFxKind::Eq),
        (D::STUDIO_COMP, StudioFxKind::Compressor),
        (D::STUDIO_TRANSIENT_SHAPER, StudioFxKind::Compressor),
        (D::STUDIO_MULTIBAND_COMP, StudioFxKind::Compressor),
        (D::STUDIO_DUCKER, StudioFxKind::Ducker),
        (D::STUDIO_MULTI_DELAY, StudioFxKind::MultiDelay),
        (D::STUDIO_TAPE_ECHO, StudioFxKind::MultiDelay),
        (D::STUDIO_REVERB, StudioFxKind::MultiReverb),
        (D::STUDIO_SHIMMER_REVERB, StudioFxKind::MultiReverb),
        (D::STUDIO_SATURATOR, StudioFxKind::Saturator),
        (D::STUDIO_FORMANT_FILTER, StudioFxKind::Saturator),
    ];
    for (id, kind) in studio {
        assert_eq!(map_fx_descriptor(id), Some(MappedFxKind::Studio(kind)));
    }
    assert_eq!(
        map_fx_descriptor(D::STUDIO_LIMITER),
        Some(MappedFxKind::Stock(StockFxKind::MasterLimiter))
    );
    let plugin = D(D::PLUGIN_ID_BASE);
    assert_eq!(
        map_fx_descriptor(plugin),
        Some(MappedFxKind::Plugin(plugin))
    );
    assert_eq!(map_fx_descriptor(D(0x0FFF)), None);
}

#[test]
fn converters_cover_all_enum_variants() {
    assert_eq!(
        convert_output_route(ModelOutputRoute::Main),
        AudioOutputRoute::Main
    );
    assert_eq!(
        convert_output_route(ModelOutputRoute::Out12),
        AudioOutputRoute::Out12
    );
    assert_eq!(
        convert_output_route(ModelOutputRoute::Out34),
        AudioOutputRoute::Out34
    );
    assert_eq!(
        convert_output_route(ModelOutputRoute::Out56),
        AudioOutputRoute::Out56
    );
    assert_eq!(
        convert_output_route(ModelOutputRoute::Out78),
        AudioOutputRoute::Out78
    );
    assert_eq!(
        convert_output_route(ModelOutputRoute::Cue),
        AudioOutputRoute::Cue
    );

    assert_eq!(
        convert_prophet6_owner(ModelProphet6Owner::None),
        AudioProphet6Owner::None
    );
    assert_eq!(
        convert_prophet6_owner(ModelProphet6Owner::Master),
        AudioProphet6Owner::Master
    );
    assert_eq!(
        convert_prophet6_owner(ModelProphet6Owner::Rack(RackId::from_const(1))),
        AudioProphet6Owner::Rack(RackId::from_const(1))
    );
    let tr = (RackId::from_const(0), TrackId::from_const(2));
    assert_eq!(
        convert_prophet6_owner(ModelProphet6Owner::Track(tr.0, tr.1)),
        AudioProphet6Owner::Track(tr.0, tr.1)
    );

    assert_eq!(convert_lfo_shape(ModelLfoShape::Sine), DspLfoShape::Sine);
    assert_eq!(
        convert_lfo_shape(ModelLfoShape::Triangle),
        DspLfoShape::Triangle
    );
    assert_eq!(convert_lfo_shape(ModelLfoShape::SawUp), DspLfoShape::Saw);
    assert_eq!(
        convert_lfo_shape(ModelLfoShape::SawDown),
        DspLfoShape::SawDown
    );
    assert_eq!(
        convert_lfo_shape(ModelLfoShape::Square),
        DspLfoShape::Square
    );
    assert_eq!(
        convert_lfo_shape(ModelLfoShape::SampleAndHold),
        DspLfoShape::SampleHold
    );
    assert_eq!(
        convert_lfo_shape(ModelLfoShape::RandomSmooth),
        DspLfoShape::SampleHold
    );
    assert_eq!(
        convert_lfo_shape(ModelLfoShape::Exponential),
        DspLfoShape::Pulse25
    );

    assert_eq!(convert_lfo_mode(ModelLfoMode::Free), DspLfoMode::Free);
    assert_eq!(convert_lfo_mode(ModelLfoMode::Sync), DspLfoMode::Free);
    assert_eq!(convert_lfo_mode(ModelLfoMode::Trigger), DspLfoMode::Trigger);
    assert_eq!(convert_lfo_mode(ModelLfoMode::OneShot), DspLfoMode::OneShot);

    assert_eq!(convert_mod_source(ModelModSource::Lfo1), DspModSource::Lfo1);
    assert_eq!(
        convert_mod_source(ModelModSource::Env1),
        DspModSource::Ahdsr
    );
    assert_eq!(
        convert_mod_source(ModelModSource::Velocity),
        DspModSource::Velocity
    );
    assert_eq!(
        convert_mod_source(ModelModSource::TouchStrip),
        DspModSource::TouchStrip
    );
    assert_eq!(
        convert_mod_source(ModelModSource::Aftertouch),
        DspModSource::Macro1
    );
    assert_eq!(
        convert_mod_source(ModelModSource::ModWheel),
        DspModSource::Macro1
    );
    assert_eq!(
        convert_mod_source(ModelModSource::KeyTrack),
        DspModSource::Macro2
    );
    assert_eq!(
        convert_mod_source(ModelModSource::Random),
        DspModSource::Macro2
    );

    assert_eq!(convert_mod_dest(LfoDest::None), None);
    assert_eq!(convert_mod_dest(LfoDest::Pitch), Some(ModDest::Pitch));
    assert_eq!(convert_mod_dest(LfoDest::Cutoff), Some(ModDest::Cutoff));
    assert_eq!(
        convert_mod_dest(LfoDest::Resonance),
        Some(ModDest::Resonance)
    );
    assert_eq!(convert_mod_dest(LfoDest::Volume), Some(ModDest::Level));
    assert_eq!(convert_mod_dest(LfoDest::Pan), Some(ModDest::Pan));
    assert_eq!(convert_mod_dest(LfoDest::SendA), Some(ModDest::SendA));
    assert_eq!(convert_mod_dest(LfoDest::SendB), Some(ModDest::SendB));
    assert_eq!(
        convert_mod_dest(LfoDest::SampleStart),
        Some(ModDest::FxParam(0))
    );
    assert_eq!(
        convert_mod_dest(LfoDest::Fx1Param1),
        Some(ModDest::FxParam(0))
    );

    assert_eq!(
        convert_stretch_mode(ModelStretchMode::Off),
        AudioStretchMode::Off
    );
    assert_eq!(
        convert_stretch_mode(ModelStretchMode::Wsola),
        AudioStretchMode::Wsola
    );
    assert_eq!(
        convert_stretch_mode(ModelStretchMode::Pvoc),
        AudioStretchMode::Pvoc
    );
    assert_eq!(
        convert_stretch_mode(ModelStretchMode::MasterTempo),
        AudioStretchMode::MasterTempo
    );

    assert_eq!(
        convert_scale_kind(ScaleType::Chromatic),
        ScaleKind::Chromatic
    );
    assert_eq!(convert_scale_kind(ScaleType::Major), ScaleKind::Major);
    assert_eq!(
        convert_scale_kind(ScaleType::Minor),
        ScaleKind::NaturalMinor
    );
    assert_eq!(
        convert_scale_kind(ScaleType::HarmonicMinor),
        ScaleKind::HarmonicMinor
    );
    assert_eq!(
        convert_scale_kind(ScaleType::MelodicMinor),
        ScaleKind::MelodicMinor
    );
    assert_eq!(convert_scale_kind(ScaleType::Dorian), ScaleKind::Dorian);
    assert_eq!(convert_scale_kind(ScaleType::Phrygian), ScaleKind::Phrygian);
    assert_eq!(convert_scale_kind(ScaleType::Lydian), ScaleKind::Lydian);
    assert_eq!(
        convert_scale_kind(ScaleType::Mixolydian),
        ScaleKind::Mixolydian
    );
    assert_eq!(convert_scale_kind(ScaleType::Locrian), ScaleKind::Locrian);
    assert_eq!(
        convert_scale_kind(ScaleType::PentatonicMajor),
        ScaleKind::PentatonicMajor
    );
    assert_eq!(
        convert_scale_kind(ScaleType::PentatonicMinor),
        ScaleKind::PentatonicMinor
    );
    assert_eq!(convert_scale_kind(ScaleType::Blues), ScaleKind::Blues);
    assert_eq!(
        convert_scale_kind(ScaleType::WholeTone),
        ScaleKind::WholeTone
    );
    assert_eq!(
        convert_scale_kind(ScaleType::Diminished),
        ScaleKind::PhrygianDominant
    );
    assert_eq!(
        convert_scale_kind(ScaleType::Hirajoshi),
        ScaleKind::Hirajoshi
    );

    assert_eq!(convert_chord_type(ChordMode::Off), ChordType::Off);
    assert_eq!(convert_chord_type(ChordMode::Triad), ChordType::Triad);
    assert_eq!(convert_chord_type(ChordMode::Seventh), ChordType::Seventh);
    assert_eq!(convert_chord_type(ChordMode::Ninth), ChordType::Ninth);
    assert_eq!(convert_chord_type(ChordMode::Sus2), ChordType::Sus2);
    assert_eq!(convert_chord_type(ChordMode::Sus4), ChordType::Sus4);
    assert_eq!(convert_chord_type(ChordMode::Power), ChordType::Power);
    assert_eq!(convert_chord_type(ChordMode::Octave), ChordType::Octave);
}

#[test]
fn convert_step_data_and_hash_helpers_cover_branches() {
    let mut step = sp16_model::StepData {
        active: true,
        kind: sp16_model::StepKind::Accent,
        velocity: 90,
        probability: 120,
        micro_offset: 12,
        ratchet: 9,
        pitch: 40,
        gate_ticks: 0,
        condition: sp16_model::TrigCondition::Ratio { num: 9, den: 0 },
        ..Default::default()
    };
    step.p_locks[0] = Some(0.25);
    let ev = convert_step_data(&step);
    assert!(ev.active);
    assert_eq!(ev.kind, sp16_seq::StepKind::Full);
    assert_eq!(ev.velocity, 114);
    assert_eq!(ev.probability, 100);
    assert_eq!(ev.ratchet, 8);
    assert_eq!(ev.pitch_semitones, 24);
    assert_eq!(ev.gate_ticks, 1);
    assert_eq!(ev.condition, sp16_seq::TrigCondition::Ratio(1, 1));
    assert!(ev.has_plock(0));
    assert!((ev.plock_values[0] - 0.25).abs() < 1e-6);

    step.kind = sp16_model::StepKind::Tie;
    step.condition = sp16_model::TrigCondition::Pre;
    assert_eq!(convert_step_data(&step).kind, sp16_seq::StepKind::Tie);
    step.condition = sp16_model::TrigCondition::NotNei;
    assert_eq!(
        convert_step_data(&step).condition,
        sp16_seq::TrigCondition::NotPre
    );
    step.active = false;
    step.kind = sp16_model::StepKind::Trigger;
    let off = convert_step_data(&step);
    assert!(!off.active);
    assert_eq!(off.kind, sp16_seq::StepKind::Off);

    assert_eq!(sync_div_to_beats(0), 0.25);
    assert_eq!(sync_div_to_beats(7), 32.0);
    assert_eq!(sync_div_to_beats(99), 2.0); // default fallback

    let mut pat = sp16_model::TrackPatternData::default();
    pat.steps[0].active = true;
    pat.steps[0].velocity = 77;
    let h1 = hash_track_pattern(&pat);
    pat.motion_lanes[0][0] = 5;
    let h2 = hash_track_pattern(&pat);
    assert_ne!(h1, h2);

    let mut arr = sp16_model::ArrangerState::default();
    let h0 = hash_arranger(&arr);
    arr.sections.push(sp16_model::ArrangerSection {
        bars: 8,
        repeat_count: 1,
        rack_mask: 0xA5,
        rack_patterns: [1; RACK_COUNT],
        tempo_override_x100: Some(12_345),
        name: "INTRO".to_string(),
    });
    let h3 = hash_arranger(&arr);
    assert_ne!(h0, h3);
}

#[test]
fn dither_and_packers_cover_finite_nan_and_ranges() {
    let mut d = TpdfDither::seeded(0);
    let a = d.next_lsb();
    let b = d.next_lsb();
    assert!(a.abs() <= 1.0 && b.abs() <= 1.0);
    assert_ne!(a, b);
    let mut d2 = TpdfDither::seeded(123);
    let s0 = d2.state_snapshot();
    let _ = d2.next_lsb();
    assert_ne!(s0, d2.state_snapshot());

    let mut out = sp16_audio::BlockOutput::default();
    out.tdm[0][0] = 0.5;
    out.tdm[1][0] = -0.5;
    out.tdm[2][0] = f32::NAN;
    out.tdm[3][0] = f32::INFINITY;
    out.main_l[0] = 1.0;
    out.main_r[0] = -1.0;
    out.cue_l[0] = 0.25;
    out.cue_r[0] = f32::NAN;
    let mut d3 = TpdfDither::seeded(42);
    let mut tdm = [0i16; AUDIO_BLOCK_FRAMES * TDM_CHANNELS];
    pack_tdm16_s16le(&out, &mut tdm, &mut d3);
    assert_ne!(tdm[0], 0);
    assert_ne!(tdm[1], 0);
    assert!(tdm[2].abs() <= 1); // NaN scrubbed (0 ± 1 LSB TPDF dither)
    assert!(tdm[3].abs() <= 1); // Inf scrubbed (0 ± 1 LSB TPDF dither)

    let mut d4 = TpdfDither::seeded(42);
    let mut master = [0i32; AUDIO_BLOCK_FRAMES * 2];
    let mut cue = [0i32; AUDIO_BLOCK_FRAMES * 2];
    pack_stereo_s24_le(&out.main_l, &out.main_r, &mut master, &mut d4);
    pack_stereo_s24_le(&out.cue_l, &out.cue_r, &mut cue, &mut d4);
    assert_ne!(master[0], 0);
    assert_ne!(master[1], 0);
    assert!(cue[1].abs() <= 1); // NaN scrubbed (0 ± 1 LSB TPDF dither)

    let mut src = [0i32; AUDIO_BLOCK_FRAMES * 2];
    src[0] = 123456;
    src[1] = -654321;
    let mut dst_l = [0.0f32; AUDIO_BLOCK_FRAMES];
    let mut dst_r = [0.0f32; AUDIO_BLOCK_FRAMES];
    let peak = unpack_stereo_s24_le(&src, &mut dst_l, &mut dst_r);
    assert!(peak > 0.0);
    assert!(dst_l[0] > 0.0 && dst_l[0] < 0.02);
    assert!(dst_r[0] < 0.0 && dst_r[0] > -0.1);
}

#[test]
fn midi_helpers_cover_encode_filter_pack_order_and_pacing() {
    let (b, n) = encode_midi_out_event(MidiOutEvent::NoteOn {
        channel: 1,
        note: 64,
        velocity: 100,
        sample_offset: 3,
    });
    assert_eq!((n, b[0], b[1], b[2]), (3, 0x91, 64, 100));
    let (b, n) = encode_midi_out_event(MidiOutEvent::NoteOff {
        channel: 2,
        note: 65,
        sample_offset: 0,
    });
    assert_eq!((n, b[0], b[1], b[2]), (3, 0x82, 65, 0));
    let (b, n) = encode_midi_out_event(MidiOutEvent::ControlChange {
        channel: 0,
        cc: 74,
        value: 10,
        sample_offset: 0,
    });
    assert_eq!((n, b[0], b[1], b[2]), (3, 0xB0, 74, 10));
    let (b, n) = encode_midi_out_event(MidiOutEvent::Clock { sample_offset: 1 });
    assert_eq!((n, b[0]), (1, 0xF8));
    assert_eq!(encode_midi_out_event(MidiOutEvent::Start).1, 1);
    assert_eq!(encode_midi_out_event(MidiOutEvent::Continue).1, 1);
    assert_eq!(encode_midi_out_event(MidiOutEvent::Stop).1, 1);
    let (b, n) = encode_midi_out_event(MidiOutEvent::SongPositionPointer { beats_16th: 0x1234 });
    assert_eq!((n, b[0], b[1], b[2]), (3, 0xF2, 0x34, 0x24));
    let (b, n) = encode_midi_out_event(MidiOutEvent::SongPosition { beats16: 1 });
    assert_eq!((n, b[0]), (3, 0xF2));
    let (b, n) = encode_midi_out_event(MidiOutEvent::Nrpn {
        channel: 3,
        param: 0x1234,
        value: 0x2000,
    });
    assert_eq!(n, 12);
    assert_eq!(b[0], 0xB3);
    let (b, n) = encode_midi_out_event(MidiOutEvent::BankProgram {
        channel: 2,
        bank_msb: 1,
        bank_lsb: 2,
        program: 3,
    });
    assert_eq!((n, b[6], b[7]), (8, 0xC2, 3));

    assert_eq!(midi_card_index_from_dev_name("midiC2D0"), Some(2));
    assert_eq!(midi_card_index_from_dev_name("bad"), None);
    assert!(midi_card_id_is_din("imxaudiomidi"));
    assert!(midi_card_id_is_din("IMX7D"));
    assert!(midi_card_id_is_din("sp16midi"));
    assert!(!midi_card_id_is_din("usb-midi"));

    let mut evs = [
        MidiOutEvent::Clock { sample_offset: 20 },
        MidiOutEvent::NoteOn {
            channel: 0,
            note: 1,
            velocity: 1,
            sample_offset: 2,
        },
        MidiOutEvent::Stop,
    ];
    order_midi_out_events_by_offset(&mut evs);
    assert_eq!(midi_out_event_sample_offset(&evs[0]), 0);
    assert_eq!(midi_out_event_sample_offset(&evs[1]), 2);

    assert_eq!(midi_out_sample_delta_us(10), 227);
    assert_eq!(midi_out_pacing_wait_us(0, 10, 0), 227);
    assert_eq!(midi_out_pacing_wait_us(0, 10, 10_000), 0);

    let cfg_off = MidiConfig {
        din_in: false,
        din_out: false,
        usb_b_in: false,
        usb_b_out: false,
        clock_tx: false,
        clock_rx: false,
        transport_rx: false,
        transport_tx: false,
    };
    let cfg_on = MidiConfig {
        clock_tx: true,
        transport_tx: true,
        ..cfg_off
    };
    assert!(!midi_out_event_allowed(
        &MidiOutEvent::Clock { sample_offset: 0 },
        &cfg_off
    ));
    assert!(midi_out_event_allowed(
        &MidiOutEvent::Clock { sample_offset: 0 },
        &cfg_on
    ));
    assert!(!midi_out_event_allowed(&MidiOutEvent::Start, &cfg_off));
    assert!(midi_out_event_allowed(&MidiOutEvent::Start, &cfg_on));
    assert!(!midi_out_event_allowed(
        &MidiOutEvent::SongPositionPointer { beats_16th: 0 },
        &cfg_off
    ));
    assert!(midi_out_event_allowed(
        &MidiOutEvent::NoteOn {
            channel: 0,
            note: 1,
            velocity: 1,
            sample_offset: 0,
        },
        &cfg_off
    ));

    let flags = MidiConfig {
        din_in: true,
        din_out: true,
        usb_b_in: true,
        usb_b_out: true,
        clock_tx: true,
        clock_rx: true,
        transport_rx: true,
        transport_tx: true,
    };
    assert_eq!(pack_midi_flags(&flags), 0xFF);
}

#[test]
fn panel_gesture_state_and_dispatch_helpers() {
    let mut g = PanelGestureState::new();
    assert!(!g.is_down(ControlId::TransportPlay));
    // immediate press control (TransportPlay not combo modifier) => Tap on press
    let e = g.on_edge(
        ButtonEdge {
            control: ControlId::TransportPlay,
            pressed: true,
        },
        10,
    );
    assert_eq!(e, Some(PanelGestureEvent::Tap(ControlId::TransportPlay)));
    assert!(g.is_down(ControlId::TransportPlay));
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::TransportPlay,
            pressed: false,
        },
        20,
    );
    assert!(!g.is_down(ControlId::TransportPlay));
    // double tap
    let e2 = g.on_edge(
        ButtonEdge {
            control: ControlId::TransportPlay,
            pressed: true,
        },
        100,
    );
    assert_eq!(
        e2,
        Some(PanelGestureEvent::DoubleTap(ControlId::TransportPlay))
    );
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::TransportPlay,
            pressed: false,
        },
        120,
    );

    // combo modifier (SceneBtn) fires on release, and can be consumed
    let e3 = g.on_edge(
        ButtonEdge {
            control: ControlId::SceneBtn,
            pressed: true,
        },
        200,
    );
    assert_eq!(e3, None);
    assert!(g.is_held_modifier(ControlId::SceneBtn));
    g.consume_modifier(ControlId::SceneBtn);
    let e4 = g.on_edge(
        ButtonEdge {
            control: ControlId::SceneBtn,
            pressed: false,
        },
        250,
    );
    assert_eq!(e4, None); // consumed

    // held step + long press poll
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::StepBtn(3),
            pressed: true,
        },
        1000,
    );
    assert_eq!(g.held_step(), Some(3));
    let mut out = [None; 4];
    let n = g.poll_long_presses(1700, &mut out); // >= 600ms
    assert_eq!(n, 1);
    assert_eq!(
        out[0],
        Some(PanelGestureEvent::LongPress(ControlId::StepBtn(3)))
    );
    assert_eq!(g.held_duration_ms(ControlId::StepBtn(3), 1800), 800);
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::StepBtn(3),
            pressed: false,
        },
        1810,
    );
    assert_eq!(g.held_step(), None);

    // HomeBtn immediate tap on press, no long press
    let h = g.on_edge(
        ButtonEdge {
            control: ControlId::HomeBtn,
            pressed: true,
        },
        10,
    );
    assert_eq!(h, Some(PanelGestureEvent::Tap(ControlId::HomeBtn)));
    let mut out2 = [None; 4];
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::HomeBtn,
            pressed: false,
        },
        20,
    );
    let n2 = g.poll_long_presses(5000, &mut out2);
    assert_eq!(n2, 0);

    // dispatch helpers
    let (tx, rx) = mpsc::sync_channel::<Core2Event>(8);
    dispatch_hold_mute_pad(true, 2, &tx);
    dispatch_hold_mute_pad(false, 3, &tx);
    dispatch_bar_button(1, false, &tx);
    dispatch_bar_button(2, true, &tx);
    let mut msgs = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        msgs.push(ev);
    }
    assert_eq!(msgs.len(), 4);
    match &msgs[0] {
        Core2Event::Ui(UiMsg::ToggleRackSolo(r)) => assert_eq!(r.index(), 2),
        _ => panic!("wrong"),
    }
    match &msgs[1] {
        Core2Event::Ui(UiMsg::ToggleTrackSolo(t)) => assert_eq!(t.index(), 3),
        _ => panic!("wrong"),
    }
    match &msgs[2] {
        Core2Event::Ui(UiMsg::SetSequencerPage(p)) => assert_eq!(*p, 1),
        _ => panic!("wrong"),
    }
    match &msgs[3] {
        Core2Event::Ui(UiMsg::SetTrackPatternLength(l)) => assert_eq!(*l, 48),
        _ => panic!("wrong"),
    }

    assert!(is_generic_long_press_excluded_control(ControlId::SceneBtn));
    assert!(!is_generic_long_press_excluded_control(
        ControlId::TransportPlay
    ));
    assert!(!pad_noteon_allowed(true, false));
    assert!(pad_noteon_allowed(true, true));
    assert!(pad_noteon_allowed(false, false));
    assert!(dac7811_should_transmit(None, 10));
    assert!(!dac7811_should_transmit(Some(10), 10));
    assert!(dac7811_should_transmit(Some(10), 11));
}

#[test]
fn touch_strip_target_command_and_dispatch_cover_modes() {
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(1);
    let mut t = sp16_model::TouchStripTarget {
        enabled: true,
        dest: LfoDest::None,
        rack,
        track,
        min: 0.0,
        max: 1.0,
        label: String::new(),
    };
    assert!(touch_strip_target_command(&t, 0.5, (0.2, 0.3)).is_none());
    t.dest = LfoDest::Pitch;
    assert!(matches!(
        touch_strip_target_command(&t, 0.5, (0.2, 0.3)),
        Some(RtCommand::SetTrackPitch { .. })
    ));
    t.dest = LfoDest::Cutoff;
    assert!(matches!(
        touch_strip_target_command(&t, 1.0, (0.2, 0.3)),
        Some(RtCommand::SetTrackFilter { .. })
    ));
    t.dest = LfoDest::Resonance;
    assert!(matches!(
        touch_strip_target_command(&t, 0.7, (0.2, 0.3)),
        Some(RtCommand::SetTrackFilter { .. })
    ));
    t.dest = LfoDest::Volume;
    assert!(matches!(
        touch_strip_target_command(&t, 0.8, (0.2, 0.3)),
        Some(RtCommand::SetTrackGain { .. })
    ));
    t.dest = LfoDest::Pan;
    assert!(matches!(
        touch_strip_target_command(&t, 0.0, (0.2, 0.3)),
        Some(RtCommand::SetTrackPan { .. })
    ));
    t.dest = LfoDest::SendA;
    assert!(
        matches!(touch_strip_target_command(&t, 0.9, (0.2, 0.3)), Some(RtCommand::SetTrackSends { send_a, .. }) if (send_a - 0.9).abs() < 1e-6)
    );
    t.dest = LfoDest::SendB;
    assert!(
        matches!(touch_strip_target_command(&t, 0.9, (0.2, 0.3)), Some(RtCommand::SetTrackSends { send_b, .. }) if (send_b - 0.9).abs() < 1e-6)
    );
    t.dest = LfoDest::SampleStart;
    assert!(matches!(
        touch_strip_target_command(&t, 0.4, (0.2, 0.3)),
        Some(RtCommand::SetTrackTouchStrip { .. })
    ));
    t.dest = LfoDest::Fx1Param1;
    assert!(matches!(
        touch_strip_target_command(&t, 0.4, (0.2, 0.3)),
        Some(RtCommand::SetTrackTouchStrip { .. })
    ));
    t.enabled = false;
    assert!(touch_strip_target_command(&t, 0.4, (0.2, 0.3)).is_none());

    let model = AppModel::new();
    let ring = RtRing::<RtCommand, 256>::new();
    let mut ts = model.touch_strip().clone();
    ts.mode = TouchStripMode::Pitch;
    ts.position = 0.75;
    dispatch_ui_touch_strip(&model, &ts, &ring);
    ts.mode = TouchStripMode::Repeat;
    dispatch_ui_touch_strip(&model, &ts, &ring);
    ts.mode = TouchStripMode::Scratch;
    dispatch_ui_touch_strip(&model, &ts, &ring);
    ts.mode = TouchStripMode::User1;
    ts.user_targets[0] = sp16_model::TouchStripTarget {
        enabled: true,
        dest: LfoDest::Volume,
        rack,
        track,
        min: 0.0,
        max: 1.0,
        label: "VOL".to_string(),
    };
    dispatch_ui_touch_strip(&model, &ts, &ring);
    let mut n = 0;
    while ring.try_pop().is_some() {
        n += 1;
        if n > 10 {
            break;
        }
    }
    assert!(n >= 4);
}

#[test]
fn apply_core2_event_covers_ui_dsf_and_plock() {
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let fx = apply_core2_event(
        Core2Event::Ui(UiMsg::SetBpmX100(12_345)),
        &mut model,
        &mut ui,
    );
    let _ = fx;
    assert_eq!(model.bpm_x100(), 12_345);

    // DSF drive clamp + nan
    let _ = apply_core2_event(Core2Event::SetDsfDrive(2.0), &mut model, &mut ui);
    assert!((model.prophet6().drive - 1.0).abs() < 1e-6);
    let _ = apply_core2_event(Core2Event::SetDsfDrive(f32::NAN), &mut model, &mut ui);
    assert!((model.prophet6().drive - 0.0).abs() < 1e-6);

    // AdjustStepPLock
    let focused_rack = model.focus().focused_rack;
    let selected_track = model.focus().selected_track;
    let rack_idx = focused_rack.index();
    let active = model.racks()[rack_idx].active_pattern;
    let ev = Core2Event::AdjustStepPLock {
        step: 0,
        param_idx: 0,
        delta: 4,
        fine: false,
    };
    let _ = apply_core2_event(ev, &mut model, &mut ui);
    let v = model
        .track(focused_rack, selected_track)
        .pattern_or_default(active)
        .steps[0]
        .p_locks[0];
    assert!(v.is_some());
    // fine delta
    let ev2 = Core2Event::AdjustStepPLock {
        step: 0,
        param_idx: 0,
        delta: -1,
        fine: true,
    };
    let _ = apply_core2_event(ev2, &mut model, &mut ui);
}

#[test]
fn sync_storage_lease_phase_transitions() {
    let mount = tmp_dir("lease").to_string_lossy().to_string();

    // LiveMounted -> Quiescing
    let mut model = AppModel::new();
    let mut lease = StorageLease::new();
    model.dispatch(Command::StorageLeaseBegin);
    let mut backend = fake_backend(true, true);
    sync_storage_lease_phase(&model, &mount, &mut lease, &mut backend);

    // Quiescing -> Synced
    let mut lease3 = StorageLease::new();
    let _ = lease3.begin_quiesce();
    let mut m3 = AppModel::new();
    m3.dispatch(Command::StorageLeaseBegin);
    m3.dispatch(Command::StorageLeaseAdvance);
    let mut b2 = fake_backend(true, false);
    sync_storage_lease_phase(&m3, &mount, &mut lease3, &mut b2);
    assert!(b2.ro_calls >= 1 || lease3.phase() != StorageLeasePhase::Quiescing);

    // Synced -> Unmounted
    let mut lease4 = StorageLease::new();
    let _ = lease4.begin_quiesce();
    let _ = lease4.mark_synced();
    let mut m4 = AppModel::new();
    m4.dispatch(Command::StorageLeaseBegin);
    m4.dispatch(Command::StorageLeaseAdvance);
    m4.dispatch(Command::StorageLeaseAdvance);
    let mut b4 = fake_backend(true, false);
    sync_storage_lease_phase(&m4, &mount, &mut lease4, &mut b4);
    assert!(
        b4.unmount_calls >= 1
            || lease4.phase() == StorageLeasePhase::Unmounted
            || lease4.phase() == StorageLeasePhase::Faulted
    );

    // LiveMounted -> Unmounted (direct safe eject)
    let mut lease5 = StorageLease::new();
    let mut b5 = fake_backend(true, false);
    sync_storage_lease_phase(&m4, &mount, &mut lease5, &mut b5);

    // Faulted -> LiveMounted recover
    let mut lease6 = StorageLease::new();
    lease6.fail_closed("boom");
    let m6 = AppModel::new();
    let mut b6 = fake_backend(true, false);
    sync_storage_lease_phase(&m6, &mount, &mut lease6, &mut b6);
    assert!(b6.rw_calls >= 1);

    // cancel quiesce: Quiescing -> LiveMounted
    let mut lease7 = StorageLease::new();
    let _ = lease7.begin_quiesce();
    let m7 = AppModel::new();
    let mut b7 = fake_backend(true, false);
    sync_storage_lease_phase(&m7, &mount, &mut lease7, &mut b7);
    assert!(b7.rw_calls >= 1);
}

#[test]
fn audio_control_channel_and_bridge_sync_smoke() {
    let mut engine = AudioEngine::new();
    let chan = AudioControlChannel::new();
    let buf = sp16_audio::SampleBuffer::from_mono(&[0.0, 0.1, -0.1, 0.2]);
    chan.push(AudioControlMsg::InsertSample {
        slot: 1,
        buffer: buf,
        assign_to: Some((RackId::from_const(0), TrackId::from_const(0))),
        trigger_preview: false,
    });
    let steps = Box::new([sp16_seq::StepEvent::empty(); 64]);
    chan.push(AudioControlMsg::SyncTrackPattern {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        length_steps: 16,
        swing_pct: 10,
        steps,
    });
    chan.push(AudioControlMsg::SyncArrangerSections {
        sections: Vec::new(),
    });
    chan.push(AudioControlMsg::RemoveClapFx {
        target: sp16_core::FxSlotTarget::Master {
            slot: FxSlotId::clamped(0),
        },
    });
    chan.drain_into(&mut engine);

    let mut model2 = AppModel::new();
    model2.dispatch(Command::TrackVolume {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        volume: 0.7,
    });
    model2.dispatch(Command::TrackPan {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        pan: -0.2,
    });
    model2.dispatch(Command::TrackSendA {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        send_a: 0.3,
    });
    model2.dispatch(Command::TrackSendB {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        send_b: 0.4,
    });
    model2.dispatch(Command::TrackMute {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        muted: true,
    });
    model2.dispatch(Command::TrackSolo {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        solo: true,
    });
    let mut engine2 = AudioEngine::new();
    sync_full_model_to_engine(&model2, &mut engine2);

    // incremental bridge diff
    let mut bridge = ModelAudioBridge::from_model(&model2);
    let ring = RtRing::<RtCommand, 256>::new();
    let ctrl = AudioControlChannel::new();
    let reg: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();
    let dac = AtomicU32::new(0);
    model2.dispatch(Command::TogglePlay);
    model2.dispatch(Command::SetBpmX100(14_000));
    model2.dispatch(Command::TrackVolume {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        volume: 0.5,
    });
    model2.dispatch(Command::TrackPan {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        pan: 0.5,
    });
    model2.dispatch(Command::TrackMute {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        muted: false,
    });
    bridge.sync_diff(&model2, &ring, &ctrl, &reg, &dac, true);
    let mut c = 0;
    while ring.try_pop().is_some() {
        c += 1;
        if c > 500 {
            break;
        }
    }
    assert!(c > 0);
}

#[test]
fn apply_and_sync_fx_slots_cover_stock_studio_and_bypass_paths() {
    let mut engine = AudioEngine::new();
    let target = sp16_core::FxSlotTarget::Master {
        slot: FxSlotId::clamped(0),
    };
    let mut fx = FxSlotState::empty();
    fx.descriptor = Some(FxDescriptorId::STOCK_DELAY);
    fx.params = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
    fx.bypassed = true;
    fx.tempo_sync = true;
    fx.tape_mode = true;
    apply_fx_slot_direct(&mut engine, target, FxDescriptorId::STOCK_DELAY, &fx);

    let mut fx2 = fx;
    fx2.descriptor = Some(FxDescriptorId::STUDIO_EQ);
    fx2.bypassed = false;
    fx2.tape_mode = false;
    apply_fx_slot_direct(&mut engine, target, FxDescriptorId::STUDIO_EQ, &fx2);

    // plugin/none should return early safely
    apply_fx_slot_direct(&mut engine, target, FxDescriptorId(9000), &fx2);

    // sync_fx_slot_diff: assign stock then change to studio then remove
    let ring = RtRing::<RtCommand, 256>::new();
    let ctrl = AudioControlChannel::new();
    let reg: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();
    let mut cached = FxSlotState::empty();
    let mut current = FxSlotState::empty();
    current.descriptor = Some(FxDescriptorId::STOCK_REVERB);
    current.params = [0.5; 6];
    current.bypassed = false;
    current.tempo_sync = true;
    current.tape_mode = false;
    sync_fx_slot_diff(target, &mut cached, &current, &ring, &ctrl, &reg);
    assert_eq!(cached.descriptor, current.descriptor);

    // change params/bypass/tempo/tape only
    let mut current2 = current;
    current2.params[0] = 0.9;
    current2.bypassed = true;
    current2.tempo_sync = false;
    current2.tape_mode = true;
    sync_fx_slot_diff(target, &mut cached, &current2, &ring, &ctrl, &reg);

    // switch to studio
    let mut current3 = current2;
    current3.descriptor = Some(FxDescriptorId::STUDIO_COMP);
    sync_fx_slot_diff(target, &mut cached, &current3, &ring, &ctrl, &reg);

    // remove
    let current4 = FxSlotState::empty();
    sync_fx_slot_diff(target, &mut cached, &current4, &ring, &ctrl, &reg);

    // plugin descriptor path (no registry entry) - should not panic
    let mut cached_p = FxSlotState::empty();
    let mut cur_p = FxSlotState::empty();
    cur_p.descriptor = Some(FxDescriptorId(9001));
    sync_fx_slot_diff(target, &mut cached_p, &cur_p, &ring, &ctrl, &reg);

    // drain ring/ctrl for side effects
    let mut engine2 = AudioEngine::new();
    while ring.try_pop().is_some() {}
    ctrl.drain_into(&mut engine2);
}

#[test]
fn telemetry_and_net_helpers() {
    let mut rt = sp16_audio::RtTelemetry::default();
    rt.master_vu.peak_l = 0.5;
    rt.master_vu.peak_r = 0.25;
    rt.detected_input_bpm = Some(120.0);
    let ui = rt_to_ui_telemetry(&rt);
    assert!(ui.master_vu > 0);
    assert!(ui.ram_budget_mib == 832);

    let step = rt_playhead_abs_step(&rt, false);
    assert_eq!(step, 0);
    let rt2 = sp16_audio::RtTelemetry {
        global_tick: 960,
        ..Default::default()
    };
    assert_eq!(rt_playhead_abs_step(&rt2, true), 4);

    assert_eq!(thermal_c_to_millicelsius(f32::NAN), 0);
    assert_eq!(thermal_c_to_millicelsius(25.5), 25_500);
    assert_eq!(thermal_c_to_millicelsius(-1.0), 0);

    let mut model = AppModel::new();
    model.dispatch(Command::QueuePattern {
        rack: RackId::from_const(0),
        pattern: 1,
    });
    let mut last = 0u32;
    let tel = sp16_audio::RtTelemetry {
        pattern_launches_committed: 1,
        global_tick: 0,
        ..Default::default()
    };
    commit_rt_pattern_launches_into_model(&mut model, 0, &tel, &mut last);
    assert_eq!(last, 1);

    // net helpers
    let bcast = directed_broadcast_ipv4([169, 254, 16, 16], [255, 255, 0, 0]);
    assert_eq!(bcast, [169, 254, 255, 255]);
    let bcast2 = directed_broadcast_ipv4([10, 0, 0, 1], [0, 0, 0, 0]);
    assert_eq!(bcast2, [255, 255, 255, 255]);

    let route = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\neth0\t0000FEA9\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0\n";
    let mask = parse_proc_net_route_netmask(route, "eth0", [169, 254, 16, 16]);
    let _ = mask;

    let mut agg = TelemetryAggregator::default();
    let ui2 = agg.build(&rt2, &model);
    assert_eq!(ui2.bar, 1);
}

fn write_ola_wav(path: &std::path::Path, frames: usize) {
    let data_len = (frames * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + frames * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36u32 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&44_100u32.to_le_bytes());
    bytes.extend_from_slice(&(44_100u32 * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..frames {
        let sample = if i % 2 == 0 { 8_000i16 } else { -8_000i16 };
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    let _ = std::fs::write(path, bytes);
}

#[test]
fn live_browser_selection_loads_starter_files_preview_and_missing_fallbacks() {
    let base = tmp_dir("browser_audio");
    let samples = base.join("samples");
    assert!(std::fs::create_dir_all(&samples).is_ok());
    write_ola_wav(&samples.join("hit.wav"), 128);
    assert!(std::fs::write(samples.join("bad.wav"), b"not a wav").is_ok());

    let rack = RackId::from_const(1);
    let track = TrackId::from_const(2);
    let budget = Arc::new(MemoryBudget::new());

    // Empty selection and directory selection are ignored cleanly.
    let mut model = AppModel::new();
    let ctrl = AudioControlChannel::new();
    let mut streamers = BTreeMap::new();
    load_browser_selection_into_audio(&base, &mut model, &budget, &ctrl, &mut streamers, false);
    model.dispatch(Command::SetBrowserEntries(vec![
        sp16_model::BrowserEntry::dir("drums", "DRUMS"),
    ]));
    load_browser_selection_into_audio(&base, &mut model, &budget, &ctrl, &mut streamers, false);

    // Embedded starter-kit sample load updates wave editor + assigns track slot.
    let starter_id = STARTER_KIT_SPECS[0].sample_id.to_owned();
    let starter_frames = synthesize_starter_pad(0).frame_count;
    model.dispatch(Command::OpenSampleBrowser { rack, track });
    model.dispatch(Command::SetBrowserEntries(vec![
        sp16_model::BrowserEntry::sample(starter_id, "KICK", 400, 44_100, 2),
    ]));
    load_browser_selection_into_audio(&base, &mut model, &budget, &ctrl, &mut streamers, false);
    let mut engine = AudioEngine::new();
    ctrl.drain_into(&mut engine);
    let expected_slot = (rack.index() * TRACK_COUNT + track.index()) as u16;
    assert_eq!(
        engine.track_config(rack, track).sample_slot,
        Some(expected_slot)
    );
    assert_eq!(model.wave_edit().total_frames, starter_frames);
    assert!(!model.wave_edit().waveform_peaks.is_empty());

    // Starter preview triggers preview slot without permanently assigning target.
    let preview_model = &mut AppModel::new();
    let preview_rack = RackId::ZERO;
    let preview_track = TrackId::from_const(1);
    preview_model.dispatch(Command::OpenSampleBrowser {
        rack: preview_rack,
        track: preview_track,
    });
    preview_model.dispatch(Command::SetBrowserEntries(vec![
        sp16_model::BrowserEntry::sample(STARTER_KIT_SPECS[1].sample_id, "SNARE", 400, 44_100, 2),
    ]));
    let preview_ctrl = AudioControlChannel::new();
    load_browser_selection_into_audio(
        &base,
        preview_model,
        &budget,
        &preview_ctrl,
        &mut streamers,
        true,
    );
    let mut preview_engine = AudioEngine::new();
    preview_engine.apply_command(RtCommand::SetTrackSampleSlot {
        rack: preview_rack,
        track: preview_track,
        sample_slot: Some(42),
    });
    preview_ctrl.drain_into(&mut preview_engine);
    assert_eq!(
        preview_engine
            .track_config(preview_rack, preview_track)
            .sample_slot,
        Some(42)
    );

    // Filesystem WAV load into audio engine.
    let mut file_model = AppModel::new();
    let file_rack = RackId::ZERO;
    let file_track = TrackId::from_const(3);
    file_model.dispatch(Command::OpenSampleBrowser {
        rack: file_rack,
        track: file_track,
    });
    file_model.dispatch(Command::SetBrowserEntries(vec![
        sp16_model::BrowserEntry::sample("hit.wav", "HIT.WAV", 100, 44_100, 1),
    ]));
    let file_ctrl = AudioControlChannel::new();
    load_browser_selection_into_audio(
        &base,
        &mut file_model,
        &budget,
        &file_ctrl,
        &mut streamers,
        false,
    );
    let mut file_engine = AudioEngine::new();
    file_engine.apply_command(RtCommand::SetTrackSampleSlot {
        rack: file_rack,
        track: file_track,
        sample_slot: Some(77),
    });
    file_ctrl.drain_into(&mut file_engine);
    assert_eq!(
        file_engine.track_config(file_rack, file_track).sample_slot,
        Some(file_track.index() as u16)
    );
    assert!(file_model.wave_edit().total_frames > 0);
    assert!(!file_model.wave_edit().waveform_peaks.is_empty());

    // Preview-only filesystem WAV load leaves the track unassigned.
    let preview_file_model = &mut AppModel::new();
    preview_file_model.dispatch(Command::OpenSampleBrowser {
        rack: preview_rack,
        track: preview_track,
    });
    preview_file_model.dispatch(Command::SetBrowserEntries(vec![
        sp16_model::BrowserEntry::sample("hit.wav", "HIT.WAV", 100, 44_100, 1),
    ]));
    let preview_file_ctrl = AudioControlChannel::new();
    load_browser_selection_into_audio(
        &base,
        preview_file_model,
        &budget,
        &preview_file_ctrl,
        &mut streamers,
        true,
    );
    let mut preview_file_engine = AudioEngine::new();
    preview_file_engine.apply_command(RtCommand::SetTrackSampleSlot {
        rack: preview_rack,
        track: preview_track,
        sample_slot: Some(42),
    });
    preview_file_ctrl.drain_into(&mut preview_file_engine);
    assert_eq!(
        preview_file_engine
            .track_config(preview_rack, preview_track)
            .sample_slot,
        Some(42)
    );

    // Missing, invalid, and traversal-unsafe files fail closed without audio insert.
    for (bad_id, bad_name) in [
        ("missing.wav", "MISSING.WAV"),
        ("bad.wav", "BAD.WAV"),
        ("../escape.wav", "ESCAPE.WAV"),
    ] {
        let mut bad_model = AppModel::new();
        let bad_track = TrackId::ZERO;
        bad_model.dispatch(Command::OpenSampleBrowser {
            rack: RackId::ZERO,
            track: bad_track,
        });
        bad_model.dispatch(Command::SetBrowserEntries(vec![
            sp16_model::BrowserEntry::sample(bad_id, bad_name, 10, 44_100, 1),
        ]));
        let bad_ctrl = AudioControlChannel::new();
        load_browser_selection_into_audio(
            &base,
            &mut bad_model,
            &budget,
            &bad_ctrl,
            &mut streamers,
            false,
        );
        let mut bad_engine = AudioEngine::new();
        bad_engine.apply_command(RtCommand::SetTrackSampleSlot {
            rack: RackId::ZERO,
            track: bad_track,
            sample_slot: Some(55),
        });
        bad_ctrl.drain_into(&mut bad_engine);
        assert_eq!(
            bad_engine.track_config(RackId::ZERO, bad_track).sample_slot,
            Some(55)
        );
        assert_eq!(bad_model.wave_edit().total_frames, 0);
    }

    assert!(streamers.is_empty());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn live_preset_save_as_covers_empty_invalid_success_and_clap_state() {
    let base = tmp_dir("preset_save_as");
    let mut model = AppModel::new();
    let mut ui_state = UiState::new();

    // Out-of-range target returns silently.
    let invalid_target = FxSlotTarget::Master { slot: 99 };
    finish_live_preset_save_as(&base, &mut model, &mut ui_state, invalid_target, "Ignored");
    assert!(ui_state.toast_message.is_none());

    // Empty slot surfaces NO FX IN SLOT.
    let target = FxSlotTarget::Track {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        slot: 0,
    };
    finish_live_preset_save_as(&base, &mut model, &mut ui_state, target, "Empty");
    assert_eq!(ui_state.toast_message.as_deref(), Some("NO FX IN SLOT"));
    assert_eq!(ui_state.toast_kind, 2);

    // Valid stock FX save refreshes preset list + toast.
    model.dispatch(Command::AssignFxSlot {
        target,
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::SetFxSlotParam {
        target,
        param_idx: 0,
        value: 0.75,
    });
    finish_live_preset_save_as(&base, &mut model, &mut ui_state, target, "Warm Pad");
    assert_eq!(
        ui_state.toast_message.as_deref(),
        Some("PRESET SAVED: Warm Pad")
    );
    assert_eq!(ui_state.toast_kind, 1);
    assert_eq!(model.fx_presets().len(), 1);
    assert_eq!(model.fx_presets()[0].name, "Warm Pad");

    // Empty and whitespace-only names fail preset encoding cleanly.
    for bad_name in ["", "   "] {
        finish_live_preset_save_as(&base, &mut model, &mut ui_state, target, bad_name);
        assert_eq!(
            ui_state.toast_message.as_deref(),
            Some("PRESET SAVE FAILED")
        );
        assert_eq!(ui_state.toast_kind, 3);
    }

    // CLAP slot preset carries plugin_id + opaque state through save/load.
    let clap_target = FxSlotTarget::Track {
        rack: RackId::ZERO,
        track: TrackId::from_const(1),
        slot: 0,
    };
    let opaque = vec![0xDE, 0xAD, 0xBE, 0xEF];
    model.dispatch(Command::SetClapSlotOpaqueState {
        target: clap_target,
        plugin_id: "org.sp16live.test.fx".to_owned(),
        state: opaque.clone(),
        missing: false,
    });
    finish_live_preset_save_as(&base, &mut model, &mut ui_state, clap_target, "Clap State");
    assert_eq!(
        ui_state.toast_message.as_deref(),
        Some("PRESET SAVED: Clap State")
    );
    let clap_id = model
        .clap_slot(clap_target)
        .map(|c| c.plugin_id.clone())
        .unwrap_or_default();
    let expected_desc = sp16_model::clap_descriptor_id(&clap_id).raw().to_string();
    let preset_path = base
        .join("presets")
        .join("fx")
        .join(expected_desc)
        .join("Clap_State.preset");
    assert!(preset_path.is_file());
    let loaded = sp16_model::PresetStore::load_preset(&preset_path);
    assert!(loaded.is_ok());
    if let Ok(preset) = loaded {
        assert_eq!(preset.plugin_id.as_deref(), Some("org.sp16live.test.fx"));
        assert_eq!(preset.opaque_state, opaque);
    }

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn live_tempo_feedback_covers_tap_clamps_feedback_and_clearing() {
    let mut model = AppModel::new();
    let mut ui_state = UiState::new();
    let mut last_tap_ms = None;

    // First tap arms and asks for another tap.
    apply_live_tempo_feedback(
        Some(&UiMsg::TapTempo),
        &mut model,
        &mut ui_state,
        1_000,
        &mut last_tap_ms,
    );
    assert_eq!(last_tap_ms, Some(1_000));
    assert_eq!(
        ui_state.toast_message.as_deref(),
        Some("TAP TEMPO · TAP AGAIN")
    );
    assert_eq!(ui_state.toast_kind, 0);

    // 500 ms interval -> 120.00 BPM feedback into store + toast.
    apply_live_tempo_feedback(
        Some(&UiMsg::TapTempo),
        &mut model,
        &mut ui_state,
        1_500,
        &mut last_tap_ms,
    );
    assert_eq!(model.bpm_x100(), 12_000);
    assert_eq!(
        ui_state.toast_message.as_deref(),
        Some("TAP TEMPO · 120.0 BPM")
    );
    assert_eq!(ui_state.toast_kind, 1);

    // Too-short interval rejects update and keeps last tap timestamp.
    apply_live_tempo_feedback(
        Some(&UiMsg::TapTempo),
        &mut model,
        &mut ui_state,
        1_600,
        &mut last_tap_ms,
    );
    assert_eq!(model.bpm_x100(), 12_000);
    assert_eq!(
        ui_state.toast_message.as_deref(),
        Some("TAP TEMPO · TAP AGAIN")
    );
    assert_eq!(last_tap_ms, Some(1_600));

    // Fastest valid tap (200 ms -> 300.0 BPM) and slowest (2000 ms -> 30.0 BPM).
    apply_live_tempo_feedback(
        Some(&UiMsg::TapTempo),
        &mut model,
        &mut ui_state,
        1_800,
        &mut last_tap_ms,
    );
    assert_eq!(model.bpm_x100(), 30_000);
    assert_eq!(
        ui_state.toast_message.as_deref(),
        Some("TAP TEMPO · 300.0 BPM")
    );
    apply_live_tempo_feedback(
        Some(&UiMsg::TapTempo),
        &mut model,
        &mut ui_state,
        3_800,
        &mut last_tap_ms,
    );
    assert_eq!(model.bpm_x100(), 3_000);
    assert_eq!(
        ui_state.toast_message.as_deref(),
        Some("TAP TEMPO · 30.0 BPM")
    );

    // Too-slow interval leaves BPM untouched.
    apply_live_tempo_feedback(
        Some(&UiMsg::TapTempo),
        &mut model,
        &mut ui_state,
        6_000,
        &mut last_tap_ms,
    );
    assert_eq!(model.bpm_x100(), 3_000);
    assert_eq!(last_tap_ms, Some(6_000));

    // Adjust/Set BPM messages clear tap tracking; unrelated messages do not.
    apply_live_tempo_feedback(None, &mut model, &mut ui_state, 6_100, &mut last_tap_ms);
    assert_eq!(last_tap_ms, Some(6_000));
    apply_live_tempo_feedback(
        Some(&UiMsg::AdjustBpm(100)),
        &mut model,
        &mut ui_state,
        6_200,
        &mut last_tap_ms,
    );
    assert_eq!(last_tap_ms, None);
    last_tap_ms = Some(7_000);
    apply_live_tempo_feedback(
        Some(&UiMsg::SetBpmX100(12_500)),
        &mut model,
        &mut ui_state,
        7_100,
        &mut last_tap_ms,
    );
    assert_eq!(last_tap_ms, None);

    // Store clamps direct extreme BPM dispatch to 20..300 BPM.
    model.dispatch(Command::SetBpmX100(500));
    assert_eq!(model.bpm_x100(), 2_000);
    model.dispatch(Command::SetBpmX100(60_000));
    assert_eq!(model.bpm_x100(), 30_000);
}

fn offline_cfg(
    mode: RenderMode,
    bit_depth: RenderBitDepth,
    tail_mode: RenderTailMode,
) -> sp16_model::OfflineRenderConfig {
    sp16_model::OfflineRenderConfig {
        bit_depth,
        mode,
        tail_mode,
        normalize: true,
        start_bar: 1,
        end_bar: 1,
        output_name: "ola_render".to_owned(),
        active: false,
        progress_pct: 0,
    }
}

#[test]
fn offline_render_inner_covers_error_short_bar_and_all_mode_branches() {
    let base = tmp_dir("offline_inner");

    // Error path: renders path is a regular file so create_dir_all fails.
    let err_dir = base.join("err_data");
    assert!(std::fs::create_dir_all(&err_dir).is_ok());
    assert!(std::fs::write(err_dir.join("renders"), b"block").is_ok());
    let budget = Arc::new(MemoryBudget::new());
    let mut err_model = AppModel::new();
    let err = execute_offline_render_inner(&err_dir, &mut err_model, &budget);
    assert!(err.is_err());
    assert!(err
        .err()
        .is_some_and(|msg| msg.contains("create renders dir failed")));

    // MasterMix + Pcm16 + CutAtEnd, short 1-bar render into tempdir.
    let mm_dir = base.join("master");
    assert!(std::fs::create_dir_all(&mm_dir).is_ok());
    let mut mm_model = AppModel::new();
    mm_model.dispatch(Command::SetBpmX100(30_000));
    mm_model.dispatch(Command::SetOfflineRenderConfig(offline_cfg(
        RenderMode::MasterMix,
        RenderBitDepth::Pcm16,
        RenderTailMode::CutAtEnd,
    )));
    let mm_res = execute_offline_render_inner(&mm_dir, &mut mm_model, &budget);
    assert!(mm_res.is_ok(), "master render failed: {mm_res:?}");
    if let Ok(path) = mm_res {
        assert!(path.is_file());
        assert!(path.starts_with(mm_dir.join("renders")));
        assert!(path.to_string_lossy().contains("master"));
    }

    // RackStems + Pcm24 + LeaveTail; mute all racks except rack 0 for speed.
    let stems_dir = base.join("rack_stems");
    assert!(std::fs::create_dir_all(&stems_dir).is_ok());
    let mut stems_model = AppModel::new();
    stems_model.dispatch(Command::SetBpmX100(30_000));
    for r in 1..RACK_COUNT {
        stems_model.dispatch(Command::RackMute {
            rack: RackId::from_const(r as u8),
            muted: true,
        });
    }
    stems_model.dispatch(Command::SetOfflineRenderConfig(offline_cfg(
        RenderMode::RackStems,
        RenderBitDepth::Pcm24,
        RenderTailMode::LeaveTail { max_tail_secs: 1 },
    )));
    let stems_res = execute_offline_render_inner(&stems_dir, &mut stems_model, &budget);
    assert!(stems_res.is_ok(), "rack stems render failed: {stems_res:?}");
    if let Ok(path) = stems_res {
        assert!(path.is_file());
        assert!(path.starts_with(stems_dir.join("renders")));
    }

    // TrackStems + Float32 + WrapAround covers remaining enum branches.
    let track_dir = base.join("track_stems");
    assert!(std::fs::create_dir_all(&track_dir).is_ok());
    let mut track_model = AppModel::new();
    track_model.dispatch(Command::SetBpmX100(30_000));
    track_model.dispatch(Command::SetOfflineRenderConfig(offline_cfg(
        RenderMode::TrackStems,
        RenderBitDepth::Float32,
        RenderTailMode::WrapAround,
    )));
    let track_res = execute_offline_render_inner(&track_dir, &mut track_model, &budget);
    assert!(
        track_res.is_ok(),
        "track stems render failed: {track_res:?}"
    );
    if let Ok(path) = track_res {
        assert!(path.is_file());
        assert!(path.starts_with(track_dir.join("renders")));
    }

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn discover_eth0_ipv4_returns_valid_non_loopback_address() {
    let ip = discover_eth0_ipv4();
    assert_ne!(ip, [0, 0, 0, 0]);
    assert_ne!(ip, [127, 0, 0, 1]);
    assert_eq!(ip.len(), 4);
    assert!(ip[1] != 0 || ip[2] != 0 || ip[3] != 0);
}

#[test]
fn handle_ui_effects_covers_offline_render_success_export_failure_and_exit() {
    let base = tmp_dir("ui_effects_extra");
    let data_dir = base.join("data");
    let config_dir = data_dir.join("config");
    let projects_dir = data_dir.join("projects");
    let plugins_dir = data_dir.join("plugins");
    let samples_dir = data_dir.join("samples");
    assert!(std::fs::create_dir_all(&config_dir).is_ok());
    assert!(std::fs::create_dir_all(&projects_dir).is_ok());
    assert!(std::fs::create_dir_all(&plugins_dir).is_ok());
    assert!(std::fs::create_dir_all(&samples_dir).is_ok());
    let config_path = config_dir.join("sp16live.cbor");

    let mut model = AppModel::new();
    model.dispatch(Command::SetBpmX100(30_000));
    model.dispatch(Command::SetOfflineRenderConfig(offline_cfg(
        RenderMode::MasterMix,
        RenderBitDepth::Pcm16,
        RenderTailMode::CutAtEnd,
    )));
    let mut ui_state = UiState::new();
    let atomic_fs = AtomicFs::new();
    let budget = Arc::new(MemoryBudget::new());
    let ui_audio_ring = RtRing::<RtCommand, 256>::new();
    let shared_touch_cal = Mutex::new(TouchCalibration::factory_default());
    let mut clap_registry: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();
    let mut clap_ledger = ClapQuarantineLedger::new();
    let mut pending_exit: Option<&'static str> = None;

    let fx = UiEffects {
        write_next_target: Some("poweroff"),
        save_config: true,
        request_clap_rescan: true,
        request_offline_render: true,
        request_prj_export: true,
        ..UiEffects::default()
    };
    handle_ui_effects(
        fx,
        &data_dir,
        &config_path,
        &projects_dir,
        &plugins_dir,
        &mut model,
        &mut ui_state,
        &atomic_fs,
        &budget,
        &ui_audio_ring,
        &shared_touch_cal,
        &mut clap_registry,
        &mut clap_ledger,
        &mut pending_exit,
        true,
    );
    assert_eq!(pending_exit, Some("poweroff"));
    assert!(config_path.is_file());
    assert!(ui_state
        .toast_message
        .as_deref()
        .is_some_and(|t| t.starts_with("RENDERED:")));
    assert_eq!(ui_state.toast_kind, 1);
    assert!(data_dir.join("renders").is_dir());

    // Export failure branch: projects path is a regular file, so both exports fail.
    let fail_base = tmp_dir("ui_effects_export_fail");
    let fail_data = fail_base.join("data");
    assert!(std::fs::create_dir_all(&fail_data).is_ok());
    let fail_projects = fail_base.join("projects_as_file");
    assert!(std::fs::write(&fail_projects, b"block").is_ok());
    let mut fail_model = AppModel::new();
    let mut fail_ui = UiState::new();
    let fail_atomic = AtomicFs::new();
    let fail_budget = Arc::new(MemoryBudget::new());
    let fail_ring = RtRing::<RtCommand, 256>::new();
    let fail_touch = Mutex::new(TouchCalibration::factory_default());
    let mut fail_registry: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();
    let mut fail_ledger = ClapQuarantineLedger::new();
    let mut fail_exit: Option<&'static str> = None;
    handle_ui_effects(
        UiEffects {
            request_prj_export: true,
            ..UiEffects::default()
        },
        &fail_data,
        &fail_data.join("config").join("sp16live.cbor"),
        &fail_projects,
        &fail_data.join("plugins"),
        &mut fail_model,
        &mut fail_ui,
        &fail_atomic,
        &fail_budget,
        &fail_ring,
        &fail_touch,
        &mut fail_registry,
        &mut fail_ledger,
        &mut fail_exit,
        true,
    );
    assert!(fail_ui
        .toast_message
        .as_deref()
        .is_some_and(|t| t.starts_with("EXPORT FAILED:")));
    assert_eq!(fail_ui.toast_kind, 3);

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&fail_base);
}

#[test]
fn ola_d_live_helpers_net_midi_backlight_and_capture_coverage() {
    // 1. rawmidi_port_is_din classification (no-filename, non-midi name, missing /proc/asound)
    assert!(!rawmidi_port_is_din(Path::new("/")));
    assert!(!rawmidi_port_is_din(Path::new("/dev/snd/notmidi")));
    assert!(!rawmidi_port_is_din(Path::new("/dev/snd/midiC99D0")));

    // 2. parse_proc_net_route_netmask: exact match, subnet match, non-matching iface, malformed lines
    let route_table = "\
Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT
eth0\t0000FEA9\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0
wlan0\t00000000\t0100000A\t0003\t0\t0\t0\t00000000\t0\t0\t0
eth0\tBADHEX\t00000000\t0001\t0\t0\t0\t0000FFFF
";
    let mask = parse_proc_net_route_netmask(route_table, "eth0", [169, 254, 16, 16]);
    assert_eq!(mask, Some([255, 255, 0, 0]));
    assert_eq!(
        parse_proc_net_route_netmask(route_table, "eth9", [169, 254, 16, 16]),
        None
    );

    // 3. discover_eth0_netmask fallback & resolve_default_data_dir
    let netmask = discover_eth0_netmask([169, 254, 16, 16]);
    assert_ne!(netmask, [0, 0, 0, 0]);
    let data_dir = resolve_default_data_dir();
    assert!(!data_dir.as_os_str().is_empty());

    // 4. apply_backlight_gracefully (safe no-op on host without /sys/class/backlight/pwm-backlight*)
    apply_backlight_gracefully(2);

    // 5. save_capture_png: valid 800x480 RGBA frame + invalid buffer length error
    let dir = std::env::temp_dir().join(format!("sp16_live_capture_png_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rgba = vec![0x22u8; 800 * 480 * 4];
    let saved = save_capture_png(&dir, "test_frame.png", &rgba).expect("save 800x480 png");
    assert!(saved.exists());
    assert!(std::fs::metadata(&saved).expect("meta").len() > 64);
    assert!(save_capture_png(&dir, "bad.png", &[0u8; 16]).is_err());

    // 6. rescan_rawmidi_ports on host (safe empty/non-crashing scan)
    let mut ports = Vec::new();
    rescan_rawmidi_ports(&mut ports);

    // 7. telemetry_log::read_proc_rss_kb & TelemetryChannel::default
    let rss = crate::telemetry_log::read_proc_rss_kb();
    assert!(rss > 0);
    let _ch = crate::telemetry_log::TelemetryChannel::default();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ola_d_sync_diff_and_wave_edit_coverage() {
    use sp16_model::StepData;
    // (1) sync_diff coverage
    let mut model = AppModel::new();
    let mut bridge = ModelAudioBridge::from_model(&model);
    let ring = RtRing::<RtCommand, 256>::new();
    let ctrl = AudioControlChannel::new();
    let reg: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();
    let dac = AtomicU32::new(0);

    model.dispatch(Command::SetBpmX100(14_000));
    model.dispatch(Command::SetGlobalBusVolume {
        bus_idx: 2,
        volume: 85,
    });
    model.dispatch(Command::RackMute {
        rack: RackId::from_const(0),
        muted: true,
    });
    model.dispatch(Command::TrackVolume {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        volume: 0.5,
    });
    model.dispatch(Command::TrackPan {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        pan: 0.5,
    });
    model.dispatch(Command::TrackMute {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        muted: true,
    });
    model.dispatch(Command::TrackSolo {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        solo: true,
    });
    model.dispatch(Command::TrackSendA {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        send_a: 0.25,
    });
    model.dispatch(Command::TrackSendB {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        send_b: 0.75,
    });
    let mut sd = StepData::empty();
    sd.active = true;
    sd.velocity = 90;
    model.dispatch(Command::SetStepData {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        pattern: 0,
        step: 0,
        data: sd,
    });
    model.dispatch(Command::Prophet6Claim(sp16_model::Prophet6Owner::Master));
    model.dispatch(Command::Prophet6SetBypass(true));
    model.dispatch(Command::Prophet6SetParam {
        index: 0,
        value: 0.5,
    });
    model.dispatch(Command::Prophet6SetParam {
        index: 2,
        value: 0.4,
    });

    bridge.sync_diff(&model, &ring, &ctrl, &reg, &dac, true);

    let mut cmds = Vec::new();
    let mut saw_master_gain = false;
    while let Some(c) = ring.try_pop() {
        if matches!(c, RtCommand::SetMasterGain { .. }) {
            saw_master_gain = true;
        }
        cmds.push(c);
    }
    assert!(!cmds.is_empty());
    assert!(saw_master_gain);

    let mut engine = AudioEngine::new();
    for c in cmds {
        engine.apply_command(c);
    }
    ctrl.drain_into(&mut engine);

    assert_eq!(engine.seq.effective_bpm_x100(), 14_000);
    assert!(engine.seq.is_rack_muted(RackId::from_const(0)));
    let tc = engine.track_config(RackId::from_const(0), TrackId::from_const(0));
    assert!((tc.gain - 0.5).abs() < 1e-4);
    assert!((tc.pan - 0.5).abs() < 1e-4);
    assert!((tc.send_a - 0.25).abs() < 1e-4);
    assert!((tc.send_b - 0.75).abs() < 1e-4);
    assert!(
        engine
            .seq
            .track(RackId::from_const(0), TrackId::from_const(0))
            .muted
    );
    assert!(
        engine
            .seq
            .track(RackId::from_const(0), TrackId::from_const(0))
            .solo
    );
    assert!(
        engine
            .pattern_data(RackId::from_const(0), TrackId::from_const(0))
            .steps[0]
            .active
    );
    assert_eq!(
        engine
            .pattern_data(RackId::from_const(0), TrackId::from_const(0))
            .steps[0]
            .velocity,
        90
    );
    assert_eq!(dac.load(std::sync::atomic::Ordering::Relaxed), 512);

    // (2) destructive wave edits
    let input: Vec<f32> = (0..64).map(|i| i as f32 / 64.0).collect();
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);

    // Reverse
    {
        let mut m = AppModel::new();
        m.dispatch(Command::WaveEditLoadBuffer {
            rack,
            track,
            total_frames: input.len(),
        });
        let dir = tmp_dir("wave_rev");
        let rel = apply_destructive_wave_edit_to_track(
            &mut m,
            rack,
            track,
            DestructiveWaveEdit::Reverse,
            &input,
            &dir,
        )
        .expect("reverse");
        let dec = sp16_audio::decode_wav_bytes(&std::fs::read(dir.join(&rel)).unwrap()).unwrap();
        assert_eq!(dec.left.len(), input.len());
        assert!((dec.left[0] - input[63]).abs() < 1e-5);
    }
    // Normalize
    {
        let mut m = AppModel::new();
        m.dispatch(Command::WaveEditLoadBuffer {
            rack,
            track,
            total_frames: input.len(),
        });
        let dir = tmp_dir("wave_norm");
        let rel = apply_destructive_wave_edit_to_track(
            &mut m,
            rack,
            track,
            DestructiveWaveEdit::Normalize,
            &input,
            &dir,
        )
        .expect("normalize");
        let dec = sp16_audio::decode_wav_bytes(&std::fs::read(dir.join(&rel)).unwrap()).unwrap();
        let peak = dec.left.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!((peak - 0.99).abs() < 1e-3);
    }
    // Trim
    {
        let mut m = AppModel::new();
        m.dispatch(Command::WaveEditLoadBuffer {
            rack,
            track,
            total_frames: input.len(),
        });
        m.dispatch(Command::WaveEditTrim { start: 10, end: 54 });
        let dir = tmp_dir("wave_trim");
        let rel = apply_destructive_wave_edit_to_track(
            &mut m,
            rack,
            track,
            DestructiveWaveEdit::Trim,
            &input,
            &dir,
        )
        .expect("trim");
        let dec = sp16_audio::decode_wav_bytes(&std::fs::read(dir.join(&rel)).unwrap()).unwrap();
        assert_eq!(dec.left.len(), 44);
        assert!((dec.left[0] - input[10]).abs() < 1e-5);
    }
    // FadeIn
    {
        let mut m = AppModel::new();
        m.dispatch(Command::WaveEditLoadBuffer {
            rack,
            track,
            total_frames: input.len(),
        });
        let dir = tmp_dir("wave_fi");
        let rel = apply_destructive_wave_edit_to_track(
            &mut m,
            rack,
            track,
            DestructiveWaveEdit::FadeIn,
            &input,
            &dir,
        )
        .expect("fadein");
        let dec = sp16_audio::decode_wav_bytes(&std::fs::read(dir.join(&rel)).unwrap()).unwrap();
        assert_eq!(dec.left[0], 0.0);
    }
    // FadeOut
    {
        let mut m = AppModel::new();
        m.dispatch(Command::WaveEditLoadBuffer {
            rack,
            track,
            total_frames: input.len(),
        });
        let dir = tmp_dir("wave_fo");
        let rel = apply_destructive_wave_edit_to_track(
            &mut m,
            rack,
            track,
            DestructiveWaveEdit::FadeOut,
            &input,
            &dir,
        )
        .expect("fadeout");
        let dec = sp16_audio::decode_wav_bytes(&std::fs::read(dir.join(&rel)).unwrap()).unwrap();
        assert_eq!(dec.left[63], 0.0);
    }
}

#[test]
fn ola_d_live_effects_gestures_and_core2_events_coverage() {
    let base = tmp_dir("ola_d_live_effects_gestures_and_core2_events_coverage");
    let data_dir = base.join("data");
    let config_dir = data_dir.join("config");
    let projects_dir = data_dir.join("projects");
    let plugins_dir = data_dir.join("plugins");
    let samples_dir = data_dir.join("samples");
    assert!(std::fs::create_dir_all(&config_dir).is_ok());
    assert!(std::fs::create_dir_all(&projects_dir).is_ok());
    assert!(std::fs::create_dir_all(&plugins_dir).is_ok());
    assert!(std::fs::create_dir_all(&samples_dir).is_ok());
    let config_path = config_dir.join("sp16live.cbor");

    let mut model = AppModel::new();
    model.dispatch(Command::SetBpmX100(30_000));
    model.dispatch(Command::SetOfflineRenderConfig(offline_cfg(
        RenderMode::MasterMix,
        RenderBitDepth::Pcm16,
        RenderTailMode::CutAtEnd,
    )));
    let slot_target = FxSlotTarget::Master { slot: 0 };
    model.dispatch(Command::AssignFxSlot {
        target: slot_target,
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: slot_target,
        param_idx: 0,
        value: 0.5,
    });

    let mut ui_state = UiState::new();
    let atomic_fs = AtomicFs::new();
    let budget = Arc::new(MemoryBudget::new());
    let ring = RtRing::<RtCommand, 256>::new();
    let touch = Mutex::new(TouchCalibration::factory_default());
    let mut registry: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();
    let mut ledger = ClapQuarantineLedger::new();
    let mut pending_exit: Option<&'static str> = None;

    ui_state.keyboard.open = true;
    ui_state.keyboard.target = Some(KeyboardTarget::PresetRename);
    ui_state.keyboard.buffer = "Renamed Preset".to_owned();
    ui_state.preset_selected_idx = 1;
    model.dispatch(Command::LoadProject {
        project_name: "demo.sixteen".to_owned(),
    });

    let ui_msgs = [
        UiMsg::PowerReturnToBootmenu,
        UiMsg::PowerSafeOff,
        UiMsg::PowerCancel,
        UiMsg::ProjectSaveCurrent,
        UiMsg::ProjectDeleteSelected,
        UiMsg::RequestPrjImport,
        UiMsg::RequestPrjExport,
        UiMsg::StartOfflineRender,
        UiMsg::RescanClapPlugins,
        UiMsg::RunProphet6PingCal,
        UiMsg::RunProphet6Calibration {
            lag_samples: 36,
            signed_corr: 0.5,
            polarity_ok: true,
        },
        UiMsg::StartTouchCal,
        UiMsg::SaveTouchCal,
        UiMsg::ResetTouchCalDefault,
        UiMsg::AbortTouchCal,
        UiMsg::DeleteSelectedPreset,
        UiMsg::RenameSelectedPreset,
        UiMsg::ApplyFxPresetIndex(0),
        UiMsg::LoadSelectedPreset,
        UiMsg::SaveSelectedPreset,
        UiMsg::StorageLeaseBegin,
        UiMsg::StorageLeaseAdvance,
        UiMsg::StorageLeaseReturnLive,
        UiMsg::SetHeaderTelemetry(sp16_model::HeaderTelemetryMode::Off),
        UiMsg::SetHeaderTelemetry(sp16_model::HeaderTelemetryMode::Cpu),
        UiMsg::SetHeaderTelemetry(sp16_model::HeaderTelemetryMode::Dsp),
        UiMsg::ToggleBrowserPreview,
        UiMsg::BrowserLoadSelected,
        UiMsg::SelectSidechainSource(0),
        UiMsg::SelectSidechainSource(2),
        UiMsg::Surface(sp16_core::SurfaceAction::UsbSafeEject),
        UiMsg::Surface(sp16_core::SurfaceAction::RequestStandby),
        UiMsg::Surface(sp16_core::SurfaceAction::RequestPowerSheet),
        UiMsg::Surface(sp16_core::SurfaceAction::OpenStripAssignSheet),
        UiMsg::Surface(sp16_core::SurfaceAction::CycleStripMode),
        UiMsg::Surface(sp16_core::SurfaceAction::SaveProject),
        UiMsg::Surface(sp16_core::SurfaceAction::OpenScreen(ScreenId::Utility)),
        UiMsg::NavScreen(ScreenId::Home),
        UiMsg::TogglePlay,
        UiMsg::SetShift(true),
        UiMsg::SetShift(false),
        UiMsg::KeyboardSubmit,
    ];
    for msg in ui_msgs {
        let fx = apply_core2_event(Core2Event::Ui(msg), &mut model, &mut ui_state);
        handle_ui_effects(
            fx,
            &data_dir,
            &config_path,
            &projects_dir,
            &plugins_dir,
            &mut model,
            &mut ui_state,
            &atomic_fs,
            &budget,
            &ring,
            &touch,
            &mut registry,
            &mut ledger,
            &mut pending_exit,
            false,
        );
    }

    let combined = UiEffects {
        write_next_target: Some("poweroff"),
        save_config: true,
        request_panic: true,
        request_browser_refresh: true,
        request_usb_rescan: true,
        request_project_save: true,
        request_prj_import: true,
        request_prj_export: true,
        request_offline_render: true,
        request_prophet6_ping_cal: true,
        request_clap_rescan: true,
        ..UiEffects::default()
    };
    handle_ui_effects(
        combined,
        &data_dir,
        &config_path,
        &projects_dir,
        &plugins_dir,
        &mut model,
        &mut ui_state,
        &atomic_fs,
        &budget,
        &ring,
        &touch,
        &mut registry,
        &mut ledger,
        &mut pending_exit,
        true,
    );
    assert_eq!(pending_exit, Some("poweroff"));

    let mut model2 = AppModel::new();
    let mut ui2 = UiState::default();
    let core2_msgs = [
        UiMsg::SetShift(true),
        UiMsg::SetShift(false),
        UiMsg::TapKnobCol(0),
        UiMsg::TurnKnob { col: 0, delta: 3 },
        UiMsg::TurnKnob { col: 1, delta: -2 },
        UiMsg::TouchDown(TouchPoint { x: 10, y: 20 }),
        UiMsg::TouchMove(TouchPoint { x: 12, y: 24 }),
        UiMsg::TouchUp(TouchPoint { x: 14, y: 26 }),
        UiMsg::Surface(sp16_core::SurfaceAction::TriggerPad {
            index: 0,
            velocity: 100,
        }),
        UiMsg::Surface(sp16_core::SurfaceAction::SetPadMode(PadMode::TrackTrigger)),
        UiMsg::Surface(sp16_core::SurfaceAction::TransportToggle),
        UiMsg::Surface(sp16_core::SurfaceAction::TransportRestart),
        UiMsg::Surface(sp16_core::SurfaceAction::TransportStop),
        UiMsg::TogglePlay,
        UiMsg::NavScreen(ScreenId::Sequencer),
        UiMsg::OpenPowerSheet,
        UiMsg::PowerCancel,
        UiMsg::SetMidiDinIn(true),
        UiMsg::SetMidiDinOut(true),
        UiMsg::SetMidiUsbBIn(true),
        UiMsg::SetMidiUsbBOut(true),
        UiMsg::SetMidiClockTx(true),
        UiMsg::SetMidiClockRx(true),
        UiMsg::SetMidiTransportTx(true),
        UiMsg::SetMidiTransportRx(true),
        UiMsg::SetBpmX100(12_000),
        UiMsg::AdjustBpm(100),
        UiMsg::TapTempo,
        UiMsg::StorageLeaseBegin,
        UiMsg::StorageLeaseAdvance,
        UiMsg::SelectSidechainSource(1),
        UiMsg::Surface(sp16_core::SurfaceAction::OpenStripAssignSheet),
    ];
    for msg in core2_msgs {
        let _ = apply_core2_event(Core2Event::Ui(msg), &mut model2, &mut ui2);
    }
    let _ = apply_core2_event(Core2Event::SetDsfDrive(0.75), &mut model2, &mut ui2);
    let _ = apply_core2_event(Core2Event::SetDsfDrive(f32::NAN), &mut model2, &mut ui2);
    let _ = apply_core2_event(
        Core2Event::AdjustStepPLock {
            step: 1,
            param_idx: 2,
            delta: -3,
            fine: false,
        },
        &mut model2,
        &mut ui2,
    );
    let _ = apply_core2_event(
        Core2Event::AdjustStepPLock {
            step: 2,
            param_idx: 0,
            delta: 1,
            fine: true,
        },
        &mut model2,
        &mut ui2,
    );

    let mut power = PowerKeyDebouncer::new();
    power.on_invalid_frame();
    let mut tracker = PadVelocityTracker::new();
    let _ = tracker.update_pad(0, 1000, 1000);
    let _ = tracker.update_pad(0, 0, 0);
    let _ = PadVelocityTracker::pressure_to_velocity(500);
    let _ = PadVelocityTracker::pressure_to_aftertouch(500);

    let mut accel = EncoderAccel::new();
    let a1 = accel.accelerate(1, 10, 64);
    let a2 = accel.accelerate(1, 20, 64);
    assert!(a1.abs() <= 64 && a2.abs() <= 64);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(8), 1);
    assert_eq!(EncoderAccel::max_multiplier_for_steps(1000), 8);

    let mut g = PanelGestureState::new();
    assert!(!g.is_down(ControlId::TransportPlay));
    let e = g.on_edge(
        ButtonEdge {
            control: ControlId::TransportPlay,
            pressed: true,
        },
        5,
    );
    assert!(matches!(e, Some(PanelGestureEvent::Tap(_))));
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::TransportPlay,
            pressed: false,
        },
        10,
    );
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::SceneBtn,
            pressed: true,
        },
        20,
    );
    assert!(g.is_held_modifier(ControlId::SceneBtn));
    g.consume_modifier(ControlId::SceneBtn);
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::SceneBtn,
            pressed: false,
        },
        30,
    );
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::StepBtn(4),
            pressed: true,
        },
        100,
    );
    assert_eq!(g.held_step(), Some(4));
    let mut out = [None; 4];
    let n = g.poll_long_presses(800, &mut out);
    assert!(n <= 4);
    assert_eq!(g.held_duration_ms(ControlId::StepBtn(4), 900), 800);
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::StepBtn(4),
            pressed: false,
        },
        910,
    );
    assert_eq!(g.held_step(), None);
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::PatternBtn,
            pressed: true,
        },
        1000,
    );
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::PatternBtn,
            pressed: false,
        },
        1010,
    );
    let dt = g.on_edge(
        ButtonEdge {
            control: ControlId::PatternBtn,
            pressed: true,
        },
        1050,
    );
    assert!(matches!(dt, Some(PanelGestureEvent::DoubleTap(_)) | None));
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::PatternBtn,
            pressed: false,
        },
        1060,
    );
    let h = g.on_edge(
        ButtonEdge {
            control: ControlId::HomeBtn,
            pressed: true,
        },
        1100,
    );
    assert!(matches!(
        h,
        Some(PanelGestureEvent::Tap(ControlId::HomeBtn))
    ));
    let _ = g.on_edge(
        ButtonEdge {
            control: ControlId::HomeBtn,
            pressed: false,
        },
        1110,
    );

    let mut sync_model = AppModel::new();
    sync_model.dispatch(Command::SetBpmX100(14_000));
    sync_model.dispatch(Command::TogglePlay);
    let mut sync_engine = AudioEngine::new();
    sync_full_model_to_engine(&sync_model, &mut sync_engine);
    assert_eq!(sync_engine.seq.effective_bpm_x100(), 14_000);

    let sync_target = sp16_core::FxSlotTarget::Master {
        slot: FxSlotId::clamped(0),
    };
    let ring2 = RtRing::<RtCommand, 256>::new();
    let ctrl = AudioControlChannel::new();
    let reg: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();

    let mut cached = FxSlotState::empty();
    let mut current = FxSlotState::empty();
    current.descriptor = Some(FxDescriptorId::STOCK_REVERB);
    current.params = [0.5; 6];
    current.bypassed = false;
    current.tempo_sync = true;
    current.tape_mode = false;
    sync_fx_slot_diff(sync_target, &mut cached, &current, &ring2, &ctrl, &reg);
    assert_eq!(cached.descriptor, current.descriptor);

    let mut current2 = current;
    current2.params[0] = 0.9;
    current2.bypassed = true;
    current2.tempo_sync = false;
    current2.tape_mode = true;
    sync_fx_slot_diff(sync_target, &mut cached, &current2, &ring2, &ctrl, &reg);

    let mut current3 = current2;
    current3.descriptor = Some(FxDescriptorId::STUDIO_COMP);
    sync_fx_slot_diff(sync_target, &mut cached, &current3, &ring2, &ctrl, &reg);

    let mut cached_p = FxSlotState::empty();
    let mut cur_p = FxSlotState::empty();
    cur_p.descriptor = Some(FxDescriptorId(9001));
    sync_fx_slot_diff(sync_target, &mut cached_p, &cur_p, &ring2, &ctrl, &reg);

    let empty = FxSlotState::empty();
    sync_fx_slot_diff(sync_target, &mut cached, &empty, &ring2, &ctrl, &reg);

    let mut engine2 = AudioEngine::new();
    while ring2.try_pop().is_some() {}
    ctrl.drain_into(&mut engine2);

    let _ = std::fs::remove_dir_all(&base);
}
