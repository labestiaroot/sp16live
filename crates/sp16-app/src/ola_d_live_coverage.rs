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

#[test]
fn dev_ctl_parser_exhaustive_matrix_and_executor_rejections() {
    // 1. Every ScreenId alias, case-insensitive NAV, and unknown screen.
    let screens = [
        ("HOME", ScreenId::Home, DevCtlCommand::Nav(ScreenId::Home)),
        (
            "TRACKVIEW",
            ScreenId::TrackView,
            DevCtlCommand::Nav(ScreenId::TrackView),
        ),
        (
            "MIXER",
            ScreenId::Mixer,
            DevCtlCommand::Nav(ScreenId::Mixer),
        ),
        (
            "FXBUSES",
            ScreenId::FxBuses,
            DevCtlCommand::Nav(ScreenId::FxBuses),
        ),
        (
            "SEQUENCER",
            ScreenId::Sequencer,
            DevCtlCommand::Nav(ScreenId::Sequencer),
        ),
        (
            "ARRANGER",
            ScreenId::Arranger,
            DevCtlCommand::Nav(ScreenId::Arranger),
        ),
        (
            "SAMPLING",
            ScreenId::Sampling,
            DevCtlCommand::Nav(ScreenId::Sampling),
        ),
        (
            "UTILITY",
            ScreenId::Utility,
            DevCtlCommand::Nav(ScreenId::Utility),
        ),
        (
            "SAMPLEBROWSER",
            ScreenId::SampleBrowser,
            DevCtlCommand::Nav(ScreenId::SampleBrowser),
        ),
        (
            "TOUCHCAL",
            ScreenId::TouchCal,
            DevCtlCommand::Nav(ScreenId::TouchCal),
        ),
    ];
    for (token, screen, expected) in screens {
        assert_eq!(parse_dev_ctl_screen(token), Some(screen));
        assert_eq!(
            parse_dev_ctl_screen(&token.to_ascii_lowercase()),
            Some(screen)
        );
        assert_eq!(
            parse_dev_ctl_line(&format!("NAV {token}")),
            Some(expected.clone())
        );
        assert_eq!(
            parse_dev_ctl_line(&format!("  nav {}  ", token.to_ascii_lowercase())),
            Some(expected)
        );
    }
    let screen_aliases = [
        ("TRACK_VIEW", ScreenId::TrackView),
        ("FX_BUSES", ScreenId::FxBuses),
        ("SEQ", ScreenId::Sequencer),
        ("SAMPLE_BROWSER", ScreenId::SampleBrowser),
        ("TOUCH_CAL", ScreenId::TouchCal),
    ];
    for (token, screen) in screen_aliases {
        assert_eq!(parse_dev_ctl_screen(token), Some(screen));
        assert_eq!(
            parse_dev_ctl_line(&format!("NAV {token}")),
            Some(DevCtlCommand::Nav(screen))
        );
    }
    assert_eq!(parse_dev_ctl_screen("UNKNOWN"), None);
    assert_eq!(parse_dev_ctl_screen(""), None);

    // 2. TOUCH valid bounds, out-of-range values, and malformed args.
    for (line, x, y) in [
        ("TOUCH 0 0", 0u16, 0u16),
        ("TOUCH 400 240", 400, 240),
        ("TOUCH 799 479", 799, 479),
        ("touch 65535 65535", 65_535, 65_535),
        ("\tTOUCH\t1\t2\r", 1, 2),
    ] {
        assert_eq!(
            parse_dev_ctl_line(line),
            Some(DevCtlCommand::Touch { x, y })
        );
    }
    for bad in [
        "TOUCH",
        "TOUCH 1",
        "TOUCH -1 2",
        "TOUCH 1 -2",
        "TOUCH 65536 0",
        "TOUCH 0 65536",
        "TOUCH x 1",
        "TOUCH 1 x",
        "TOUCH 1 2 3",
    ] {
        assert_eq!(parse_dev_ctl_line(bad), None, "bad touch: {bad}");
    }

    // 3. KNOB 1..=6 every valid column and invalid 0/7/out-of-range/i16 overflow.
    for col in 1..=6u8 {
        for delta in [0i16, 1, -1, 7, i16::MIN, i16::MAX] {
            let line = format!("KNOB {col} {delta}");
            assert_eq!(
                parse_dev_ctl_line(&line),
                Some(DevCtlCommand::Knob {
                    col: col - 1,
                    delta,
                })
            );
        }
    }
    for bad in [
        "KNOB",
        "KNOB 1",
        "KNOB 0 1",
        "KNOB 7 1",
        "KNOB 255 1",
        "KNOB -1 1",
        "KNOB 1 x",
        "KNOB x 1",
        "KNOB 1 32768",
        "KNOB 1 -32769",
        "KNOB 1 2 3",
    ] {
        assert_eq!(parse_dev_ctl_line(bad), None, "bad knob: {bad}");
    }

    // 4. SEL full i8 range boundaries and malformed input.
    for delta in [-128i8, -1, 0, 1, 127] {
        assert_eq!(
            parse_dev_ctl_line(&format!("sel {delta}")),
            Some(DevCtlCommand::Sel(delta))
        );
    }
    for bad in [
        "SEL", "SEL 1 2", "SEL abc", "SEL 128", "SEL -129", "SEL 999",
    ] {
        assert_eq!(parse_dev_ctl_line(bad), None, "bad sel: {bad}");
    }

    // 5. PAD indices 0..=15 valid with/without velocity, 16+ invalid.
    for index in 0..=15u8 {
        assert_eq!(
            parse_dev_ctl_line(&format!("PAD {index}")),
            Some(DevCtlCommand::Pad {
                index,
                velocity: 100,
            })
        );
        for velocity in [1u8, 64, 127] {
            assert_eq!(
                parse_dev_ctl_line(&format!("PAD {index} {velocity}")),
                Some(DevCtlCommand::Pad { index, velocity })
            );
        }
    }
    for bad in [
        "PAD",
        "PAD 16",
        "PAD 17",
        "PAD 255",
        "PAD -1",
        "PAD x",
        "PAD 0 0",
        "PAD 0 128",
        "PAD 0 255",
        "PAD 0 x",
        "PAD 0 127 1",
    ] {
        assert_eq!(parse_dev_ctl_line(bad), None, "bad pad: {bad}");
    }

    // 6. BACKLIGHT 0..=6 (1..=5 accepted, 0/6 rejected).
    for level in 1..=5u8 {
        assert_eq!(
            parse_dev_ctl_line(&format!("backlight {level}")),
            Some(DevCtlCommand::Backlight(level))
        );
    }
    for bad in [
        "BACKLIGHT",
        "BACKLIGHT 0",
        "BACKLIGHT 6",
        "BACKLIGHT 255",
        "BACKLIGHT -1",
        "BACKLIGHT x",
        "BACKLIGHT 1 2",
    ] {
        assert_eq!(parse_dev_ctl_line(bad), None, "bad backlight: {bad}");
    }

    // 7. BTN every token plus unknown, direct helper and mixed case.
    let buttons = [
        ("PLAY", DevCtlButton::Play),
        ("STOP", DevCtlButton::Stop),
        ("REC", DevCtlButton::Rec),
        ("UNDO", DevCtlButton::Undo),
        ("REDO", DevCtlButton::Redo),
        ("BACK", DevCtlButton::Back),
        ("CONTEXT", DevCtlButton::Context),
        ("FX_PICKER", DevCtlButton::FxPicker),
        ("POWER_SHEET", DevCtlButton::PowerSheet),
        ("RACK_LAYER", DevCtlButton::RackLayer),
        ("HOME_DUAL", DevCtlButton::HomeDual),
    ];
    for (token, button) in buttons {
        assert_eq!(parse_dev_ctl_button(token), Some(button));
        assert_eq!(
            parse_dev_ctl_button(&token.to_ascii_lowercase()),
            Some(button)
        );
        assert_eq!(
            parse_dev_ctl_line(&format!("BTN {token}")),
            Some(DevCtlCommand::Btn(button))
        );
        assert_eq!(
            parse_dev_ctl_line(&format!("btn {}", token.to_ascii_lowercase())),
            Some(DevCtlCommand::Btn(button))
        );
    }
    assert_eq!(parse_dev_ctl_button("UNKNOWN"), None);
    assert_eq!(parse_dev_ctl_button(""), None);
    for bad in ["BTN", "BTN UNKNOWN", "BTN PLAY EXTRA", "BTN PLAY STOP"] {
        assert_eq!(parse_dev_ctl_line(bad), None, "bad btn: {bad}");
    }

    // 8. SCREENSHOT jail: valid /tmp/*.png and rejected traversal/non-/tmp paths.
    for ok in [
        "/tmp/a.png",
        "/tmp/sp16-capture.png",
        "/tmp/frame_0123456789.png",
        "/tmp/sp16.devctl.png",
    ] {
        assert!(is_dev_ctl_screenshot_path(ok));
        assert_eq!(
            parse_dev_ctl_line(&format!("SCREENSHOT {ok}")),
            Some(DevCtlCommand::Screenshot(ok.to_owned()))
        );
        assert_eq!(
            parse_dev_ctl_line(&format!("screenshot {ok}")),
            Some(DevCtlCommand::Screenshot(ok.to_owned()))
        );
    }
    for bad_path in [
        "",
        "/etc/passwd",
        "/tmp/../etc/x.png",
        "/tmp/./x.png",
        "/tmp/nested/x.png",
        "/tmp//x.png",
        "/mnt/sp16/a.png",
        "tmp/x.png",
        "/tmp/x.jpg",
        "/tmp/x.PNG",
        "/tmp/.png",
        "/tmp/a\\b.png",
        "/tmp/x.png.tmp",
        "/tmp/x\0.png",
    ] {
        assert!(
            !is_dev_ctl_screenshot_path(bad_path),
            "bad path: {bad_path:?}"
        );
    }
    for bad in [
        "SCREENSHOT",
        "SCREENSHOT /etc/passwd",
        "SCREENSHOT /tmp/../etc/x.png",
        "SCREENSHOT /tmp/nested/x.png",
        "SCREENSHOT /tmp/x.jpg",
        "SCREENSHOT /tmp/x.png extra",
    ] {
        assert_eq!(parse_dev_ctl_line(bad), None, "bad screenshot: {bad}");
    }

    // 9. Blank/comment/malformed lines.
    for bad in [
        "",
        "   ",
        "\t",
        "# comment",
        "// comment",
        "; comment",
        "BOGUS",
        "NAV",
        "NAV UNKNOWN",
        "NAV MIXER EXTRA",
        "NAVX MIXER",
        "TOUCHX 1 2",
        "KNO 1 1",
        "PADD 0",
    ] {
        assert_eq!(parse_dev_ctl_line(bad), None, "bad line: {bad}");
    }

    // 10. Executor: every parsed command string dispatches cleanly; invalid never dispatches.
    let valid_commands = [
        "NAV HOME",
        "NAV TRACKVIEW",
        "NAV MIXER",
        "NAV FXBUSES",
        "NAV SEQUENCER",
        "NAV ARRANGER",
        "NAV SAMPLING",
        "NAV UTILITY",
        "NAV SAMPLEBROWSER",
        "NAV TOUCHCAL",
        "TOUCH 0 0",
        "TOUCH 400 240",
        "TOUCH 799 479",
        "TOUCH 65535 65535",
        "KNOB 1 0",
        "KNOB 2 1",
        "KNOB 3 -1",
        "KNOB 4 10",
        "KNOB 5 -10",
        "KNOB 6 32767",
        "SEL -128",
        "SEL 0",
        "SEL 127",
        "PAD 0",
        "PAD 15 127",
        "BACKLIGHT 1",
        "BACKLIGHT 5",
        "BTN PLAY",
        "BTN STOP",
        "BTN REC",
        "BTN UNDO",
        "BTN REDO",
        "BTN BACK",
        "BTN CONTEXT",
        "BTN FX_PICKER",
        "BTN POWER_SHEET",
        "BTN RACK_LAYER",
        "BTN HOME_DUAL",
        "SCREENSHOT /tmp/sp16_dispatch_noop.png",
    ];
    for line in valid_commands {
        let Some(command) = parse_dev_ctl_line(line) else {
            panic!("expected command to parse: {line}");
        };
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let effects = dispatch_dev_ctl_command(command.clone(), &mut model, &mut ui);
        match command {
            DevCtlCommand::Screenshot(_) => assert!(effects.is_empty()),
            DevCtlCommand::Nav(screen) => {
                assert_eq!(effects.len(), 1);
                assert_eq!(model.active_screen(), screen);
            }
            DevCtlCommand::Touch { .. } => assert_eq!(effects.len(), 2),
            DevCtlCommand::Backlight(_) => {
                assert_eq!(effects.len(), 1);
                assert!(effects[0].save_config);
            }
            DevCtlCommand::Btn(DevCtlButton::HomeDual) => assert_eq!(effects.len(), 2),
            _ => assert_eq!(effects.len(), 1),
        }
    }
    for line in [
        "NAV UNKNOWN",
        "TOUCH 1",
        "KNOB 0 1",
        "PAD 16",
        "BACKLIGHT 0",
        "BTN NOPE",
        "SCREENSHOT /tmp/../x.png",
    ] {
        assert!(parse_dev_ctl_line(line).is_none());
    }
}

#[test]
fn dev_ctl_ack_and_atomic_png_write_error_paths() {
    let dir = tmp_dir("dev_ctl_ack_png");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(std::fs::create_dir_all(&dir).is_ok());

    // OK / PARTIAL / ERR ack classification + exact wire format.
    let ack = dir.join("ack.txt");
    let ack_str = ack.to_string_lossy().into_owned();
    assert!(write_dev_ctl_ack(&ack_str, 2, 0, 0, ScreenId::Mixer, 7).is_ok());
    assert_eq!(
        std::fs::read_to_string(&ack).unwrap_or_default(),
        "OK ok=2 bad=0 err=0 screen=Mixer frames=7\n"
    );
    assert!(write_dev_ctl_ack(&ack_str, 3, 1, 0, ScreenId::Home, 8).is_ok());
    assert_eq!(
        std::fs::read_to_string(&ack).unwrap_or_default(),
        "PARTIAL ok=3 bad=1 err=0 screen=Home frames=8\n"
    );
    assert!(write_dev_ctl_ack(&ack_str, 1, 2, 1, ScreenId::Utility, 9).is_ok());
    assert_eq!(
        std::fs::read_to_string(&ack).unwrap_or_default(),
        "ERR ok=1 bad=2 err=1 screen=Utility frames=9\n"
    );
    assert!(!Path::new(&format!("{ack_str}.tmp")).exists());

    // Missing ack parent directory fails cleanly without creating a file.
    let missing = dir.join("missing").join("ack.txt");
    assert!(write_dev_ctl_ack(&missing.to_string_lossy(), 0, 0, 0, ScreenId::Home, 1).is_err());

    // Atomic PNG writer: stale temp cleanup, overwrite, symlink/temp/commit failures.
    let pid = std::process::id();
    let base_path = format!("/tmp/sp16_ola_devctl_{pid}");
    let png_path = format!("{base_path}.png");
    let tmp_path = format!("{png_path}.tmp");
    let _ = std::fs::remove_file(&png_path);
    let _ = std::fs::remove_file(&tmp_path);
    let _ = std::fs::remove_dir_all(&png_path);

    // Stale regular temp file is removed before a fresh atomic write.
    assert!(std::fs::write(&tmp_path, b"stale").is_ok());
    assert!(write_dev_ctl_png_atomic(&png_path, b"\x89PNG\r\n\x1a\npayload").is_ok());
    assert!(!Path::new(&tmp_path).exists());
    assert_eq!(
        std::fs::read(&png_path).unwrap_or_default(),
        b"\x89PNG\r\n\x1a\npayload".to_vec()
    );
    // Overwrite an existing regular destination.
    assert!(write_dev_ctl_png_atomic(&png_path, b"\x89PNG\r\n\x1a\nsecond").is_ok());
    assert_eq!(
        std::fs::read(&png_path).unwrap_or_default(),
        b"\x89PNG\r\n\x1a\nsecond".to_vec()
    );

    // Rejected paths fail before opening any temp file.
    for bad in [
        "",
        "/etc/x.png",
        "/tmp/../x.png",
        "/tmp/sub/x.png",
        "/tmp/x.jpg",
    ] {
        assert!(write_dev_ctl_png_atomic(bad, b"data").is_err());
    }

    // Commit failure: destination is a directory -> tmp removed, Err returned.
    let commit_dir = format!("{base_path}_commitdir.png");
    let commit_tmp = format!("{commit_dir}.tmp");
    let _ = std::fs::remove_file(&commit_tmp);
    let _ = std::fs::remove_dir_all(&commit_dir);
    assert!(std::fs::create_dir_all(&commit_dir).is_ok());
    assert!(write_dev_ctl_png_atomic(&commit_dir, b"\x89PNG\r\n\x1a\nx").is_err());
    assert!(!Path::new(&commit_tmp).exists());
    let _ = std::fs::remove_dir_all(&commit_dir);

    // Symlink destination and symlink temp are refused without touching targets.
    #[cfg(unix)]
    {
        let victim = dir.join("victim.bin");
        assert!(std::fs::write(&victim, b"untouched").is_ok());
        let sym_dest = format!("{base_path}_symdest.png");
        let _ = std::fs::remove_file(&sym_dest);
        assert!(std::os::unix::fs::symlink(&victim, &sym_dest).is_ok());
        assert!(write_dev_ctl_png_atomic(&sym_dest, b"data").is_err());
        assert_eq!(
            std::fs::read(&victim).unwrap_or_default(),
            b"untouched".to_vec()
        );
        let _ = std::fs::remove_file(&sym_dest);

        let sym_tmp_dest = format!("{base_path}_symtmp.png");
        let sym_tmp = format!("{sym_tmp_dest}.tmp");
        let _ = std::fs::remove_file(&sym_tmp_dest);
        let _ = std::fs::remove_file(&sym_tmp);
        assert!(std::os::unix::fs::symlink(&victim, &sym_tmp).is_ok());
        assert!(write_dev_ctl_png_atomic(&sym_tmp_dest, b"data").is_err());
        assert_eq!(
            std::fs::read(&victim).unwrap_or_default(),
            b"untouched".to_vec()
        );
        let _ = std::fs::remove_file(&sym_tmp);
    }

    let _ = std::fs::remove_file(&png_path);
    let _ = std::fs::remove_file(&tmp_path);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn quantized_telemetry_key_idle_jitter_and_gating_matrix() {
    let mut rt = RtTelemetry {
        muted_zero_cost_mask: 0x1234,
        active_voices: 0,
        active_racks_mask: 0,
        xrun_count: 7,
        live_rec_active: true,
        global_tick: SEQ_STEP_TICKS * 12,
        dsp_load_pct: 42.9,
        detected_input_bpm: Some(124.5),
        focused_fx_visual: sp16_dsp::FxVisualSnapshot {
            lfo_phase: 0.37,
            comp_gr_db: 7.5,
            ..RtTelemetry::default().focused_fx_visual
        },
        ..RtTelemetry::default()
    };
    rt.master_vu.peak_l = 0.8;
    rt.master_vu.peak_r = 0.4;
    rt.rack_vu[2].peak_l = 0.25;
    rt.active_rack_track_vu[5].peak_r = 0.75;

    let idle = QuantizedTelemetryKey::from_state(true, &rt, false, 51.2, 384, true);
    assert!(idle.seen_rt_tel);
    assert!(!idle.playing);
    assert_eq!(idle.playhead_abs_step, 0);
    assert_eq!(idle.dsp_load_pct, 40);
    assert_eq!(idle.muted_zero_cost_mask, 0x1234);
    assert_eq!(idle.active_voices, 0);
    assert_eq!(idle.xrun_count, 7);
    assert_eq!(idle.master_vu_l, 80);
    assert_eq!(idle.master_vu_r, 40);
    assert_eq!(idle.rack_vu[2], (25, 0));
    assert_eq!(idle.track_vu[5], (0, 75));
    assert_eq!(idle.temp_tenths_c, 510);
    assert_eq!(idle.ram_used_mib, 384);
    assert_eq!(idle.detected_input_bpm_x10, 1245);
    assert!(idle.live_rec_active);
    // Idle visualizer gating suppresses lfo/comp when stopped with zero voices.
    assert_eq!(idle.lfo_phase_pct, 0);
    assert_eq!(idle.comp_gr_pct, 0);
    assert!(!idle.vu_all_zero());

    // Thermal rounding jitter suppression and range clamps.
    let key = |rt: &RtTelemetry, playing: bool, thermal: f32, bpm: bool| {
        QuantizedTelemetryKey::from_state(true, rt, playing, thermal, 0, bpm)
    };
    assert_eq!(key(&rt, false, 51.2, false).temp_tenths_c, 510);
    assert_eq!(key(&rt, false, 51.4, false).temp_tenths_c, 510);
    assert_eq!(key(&rt, false, 51.6, false).temp_tenths_c, 520);
    assert_eq!(key(&rt, false, -1.6, false).temp_tenths_c, -20);
    assert_eq!(key(&rt, false, -300.0, false).temp_tenths_c, -1000);
    assert_eq!(key(&rt, false, 300.0, false).temp_tenths_c, 2000);
    assert_eq!(key(&rt, false, f32::NAN, false).temp_tenths_c, 0);
    assert_eq!(key(&rt, false, f32::INFINITY, false).temp_tenths_c, 0);
    assert_eq!(key(&rt, false, f32::NEG_INFINITY, false).temp_tenths_c, 0);

    // DSP load bucket (idle 5% steps) vs fine-grained active/playing paths.
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 40);
    rt.dsp_load_pct = 47.9;
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 45);
    rt.dsp_load_pct = 4.99;
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 0);
    rt.dsp_load_pct = 100.0;
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 100);
    rt.dsp_load_pct = 142.0;
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 100);
    rt.dsp_load_pct = -3.0;
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 0);
    rt.dsp_load_pct = f32::NAN;
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 0);
    rt.dsp_load_pct = f32::INFINITY;
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 0);
    rt.dsp_load_pct = 42.9;
    assert_eq!(key(&rt, true, 0.0, false).dsp_load_pct, 42);
    rt.active_racks_mask = 1;
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 42);
    rt.active_racks_mask = 0;
    rt.active_voices = 1;
    assert_eq!(key(&rt, false, 0.0, false).dsp_load_pct, 42);
    rt.active_voices = 0;

    // Playhead advances only while playing.
    assert_eq!(key(&rt, true, 0.0, false).playhead_abs_step, 12);
    assert_eq!(key(&rt, false, 0.0, false).playhead_abs_step, 0);

    // Detected BPM gating, clamping, and non-finite fallbacks.
    assert_eq!(key(&rt, false, 0.0, true).detected_input_bpm_x10, 1245);
    assert_eq!(key(&rt, false, 0.0, false).detected_input_bpm_x10, 0);
    rt.detected_input_bpm = Some(1234.5);
    assert_eq!(key(&rt, false, 0.0, true).detected_input_bpm_x10, 9999);
    rt.detected_input_bpm = Some(-10.0);
    assert_eq!(key(&rt, false, 0.0, true).detected_input_bpm_x10, 0);
    rt.detected_input_bpm = Some(f32::NAN);
    assert_eq!(key(&rt, false, 0.0, true).detected_input_bpm_x10, 0);
    rt.detected_input_bpm = Some(f32::INFINITY);
    assert_eq!(key(&rt, false, 0.0, true).detected_input_bpm_x10, 0);
    rt.detected_input_bpm = None;
    assert_eq!(key(&rt, false, 0.0, true).detected_input_bpm_x10, 0);

    // LFO/comp gating: active while playing OR while voices are active.
    let playing = key(&rt, true, 0.0, false);
    assert_eq!(playing.lfo_phase_pct, 37);
    assert_eq!(playing.comp_gr_pct, 30);
    rt.active_voices = 2;
    let voiced = key(&rt, false, 0.0, false);
    assert_eq!(voiced.lfo_phase_pct, 37);
    assert_eq!(voiced.comp_gr_pct, 30);
    rt.active_voices = 0;
    rt.focused_fx_visual.lfo_phase = 1.5;
    rt.focused_fx_visual.comp_gr_db = 30.0;
    let clamped = key(&rt, true, 0.0, false);
    assert_eq!(clamped.lfo_phase_pct, 100);
    assert_eq!(clamped.comp_gr_pct, 96);
    rt.focused_fx_visual.lfo_phase = -0.5;
    rt.focused_fx_visual.comp_gr_db = -3.0;
    let low = key(&rt, true, 0.0, false);
    assert_eq!(low.lfo_phase_pct, 0);
    assert_eq!(low.comp_gr_pct, 0);
    rt.focused_fx_visual.lfo_phase = f32::NAN;
    rt.focused_fx_visual.comp_gr_db = f32::INFINITY;
    let nonfinite = key(&rt, true, 0.0, false);
    assert_eq!(nonfinite.lfo_phase_pct, 0);
    assert_eq!(nonfinite.comp_gr_pct, 0);
    assert_ne!(idle, clamped);

    // VU zero detection across master/rack/track channels.
    let mut clear = RtTelemetry::default();
    assert!(key(&clear, false, 0.0, false).vu_all_zero());
    clear.master_vu.peak_l = 0.25;
    assert!(!key(&clear, false, 0.0, false).vu_all_zero());
    clear.master_vu.peak_l = 0.0;
    clear.master_vu.peak_r = 0.25;
    assert!(!key(&clear, false, 0.0, false).vu_all_zero());
    clear.master_vu.peak_r = 0.0;
    clear.rack_vu[7].peak_r = 0.25;
    assert!(!key(&clear, false, 0.0, false).vu_all_zero());
    clear.rack_vu[7].peak_r = 0.0;
    clear.active_rack_track_vu[15].peak_l = 0.25;
    assert!(!key(&clear, false, 0.0, false).vu_all_zero());

    // peak_to_pct / db_to_unit_level boundary and non-finite branches.
    assert_eq!(peak_to_pct(f32::NAN), 0);
    assert_eq!(peak_to_pct(f32::INFINITY), 0);
    assert_eq!(peak_to_pct(-0.5), 0);
    assert_eq!(peak_to_pct(0.0), 0);
    assert_eq!(peak_to_pct(0.5), 50);
    assert_eq!(peak_to_pct(1.0), 100);
    assert_eq!(peak_to_pct(2.5), 100);
    assert_eq!(db_to_unit_level(f32::NAN), 0.0);
    assert_eq!(db_to_unit_level(f32::INFINITY), 0.0);
    assert_eq!(db_to_unit_level(-60.0), 0.0);
    assert_eq!(db_to_unit_level(-61.0), 0.0);
    assert!((db_to_unit_level(-30.0) - 0.5).abs() < 1e-6);
    assert_eq!(db_to_unit_level(0.0), 1.0);
    assert_eq!(db_to_unit_level(12.0), 1.0);
}

#[test]
fn telemetry_aggregator_conversion_and_overlay_guards() {
    let mut rt = RtTelemetry {
        global_tick: SEQ_STEP_TICKS * 20,
        dsp_load_pct: 42.9,
        muted_zero_cost_mask: 0x0055,
        detected_input_bpm: Some(128.0),
        live_rec_active: true,
        xrun_count: 3,
        ..RtTelemetry::default()
    };
    rt.master_vu.peak_l = 0.8;
    rt.master_vu.peak_r = 0.4;
    rt.rack_vu[0].peak_l = 0.5;
    rt.active_rack_track_vu[2].peak_r = 0.25;

    let mut model = AppModel::new();
    model.dispatch(Command::TogglePlay);
    let mut agg = TelemetryAggregator::default();
    assert!(agg.peak_holds_all_zero());
    let ui = agg.build(&rt, &model);
    assert_eq!(ui.master_vu, 80);
    assert_eq!(ui.master_vu_r, 40);
    assert_eq!(ui.master_peak_hold, 80);
    assert_eq!(ui.rack_vu[0], 50);
    assert_eq!(ui.rack_peak_hold[0], 50);
    assert_eq!(ui.track_vu_r[2], 25);
    assert_eq!(ui.track_peak_hold[2], 25);
    assert_eq!(ui.muted_zero_cost_mask, 0x0055);
    assert_eq!(ui.dsp_load_pct, 42);
    assert_eq!(ui.playhead_step, 20);
    assert_eq!(ui.bar, 2);
    assert_eq!(ui.beat, 2);
    assert_eq!(ui.step, 1);
    assert_eq!(ui.ram_budget_mib, 832);
    assert_eq!(ui.detected_input_bpm, Some(128.0));
    assert!(!agg.peak_holds_all_zero());

    // Peak holds decay by 2 per frame and never go negative.
    rt.master_vu = sp16_audio::VuMeter::SILENT;
    rt.rack_vu[0] = sp16_audio::VuMeter::SILENT;
    rt.active_rack_track_vu[2] = sp16_audio::VuMeter::SILENT;
    let decayed = agg.build(&rt, &model);
    assert_eq!(decayed.master_peak_hold, 78);
    assert_eq!(decayed.rack_peak_hold[0], 48);
    assert_eq!(decayed.track_peak_hold[2], 23);
    for _ in 0..40 {
        let _ = agg.build(&rt, &model);
    }
    assert!(agg.peak_holds_all_zero());

    // Detected input BPM is hidden when audio beat sync is disabled.
    let mut ui_state = UiState::new();
    let _ = update_ui(&mut model, &mut ui_state, UiMsg::ToggleAudioBeatSync);
    let hidden = agg.build(&rt, &model);
    assert_eq!(hidden.detected_input_bpm, None);

    // Bar readout clamps to 999 on very large tick positions.
    let mut far = RtTelemetry {
        global_tick: SEQ_STEP_TICKS * 16 * 1500,
        ..RtTelemetry::default()
    };
    far.master_vu.peak_l = f32::NAN;
    let clamped = agg.build(&far, &model);
    assert_eq!(clamped.bar, 999);
    assert_eq!(clamped.master_vu, 0);

    // rt_to_ui_telemetry finite and non-finite visualizer/telemetry branches.
    let mut conv = RtTelemetry {
        dsp_load_pct: 55.5,
        muted_zero_cost_mask: 0x00AA,
        ..RtTelemetry::default()
    };
    conv.last_eq_spectrum[3] = 0.75;
    conv.master_vu.peak_l = 0.9;
    conv.focused_fx_visual.comp_in_db = 0.0;
    conv.focused_fx_visual.comp_out_db = -30.0;
    conv.focused_fx_visual.comp_gr_db = 6.0;
    conv.focused_fx_visual.lfo_phase = 0.5;
    conv.focused_fx_visual.stereo_correlation = -0.5;
    let finite_ui = rt_to_ui_telemetry(&conv);
    assert_eq!(finite_ui.dsp_load_pct, 55);
    assert_eq!(finite_ui.muted_zero_cost_mask, 0x00AA);
    assert_eq!(finite_ui.master_vu, 90);
    assert_eq!(finite_ui.eq_spectrum[3], 0.75);
    assert!((finite_ui.fx_visual.input_level - 1.0).abs() < 1e-6);
    assert!((finite_ui.fx_visual.output_level - 0.5).abs() < 1e-6);
    assert!((finite_ui.fx_visual.gain_reduction_db - 6.0).abs() < 1e-6);
    assert!((finite_ui.fx_visual.lfo_phase_01 - 0.5).abs() < 1e-6);
    assert!((finite_ui.fx_visual.stereo_corr + 0.5).abs() < 1e-6);
    assert!((finite_ui.fx_visual.sidechain_env - 0.25).abs() < 1e-6);

    conv.dsp_load_pct = f32::NAN;
    conv.focused_fx_visual.comp_in_db = f32::NAN;
    conv.focused_fx_visual.comp_out_db = f32::NEG_INFINITY;
    conv.focused_fx_visual.comp_gr_db = f32::NAN;
    conv.focused_fx_visual.lfo_phase = f32::INFINITY;
    conv.focused_fx_visual.stereo_correlation = f32::NAN;
    let fallback_ui = rt_to_ui_telemetry(&conv);
    assert_eq!(fallback_ui.dsp_load_pct, 0);
    assert_eq!(fallback_ui.fx_visual.input_level, 0.0);
    assert_eq!(fallback_ui.fx_visual.output_level, 0.0);
    assert_eq!(fallback_ui.fx_visual.gain_reduction_db, 0.0);
    assert_eq!(fallback_ui.fx_visual.lfo_phase_01, 0.0);
    assert!((fallback_ui.fx_visual.stereo_corr - 0.85).abs() < 1e-6);
    assert_eq!(fallback_ui.fx_visual.sidechain_env, 0.0);

    // ui_has_active_overlay covers every overlay source independently.
    let mut ui = UiState::new();
    assert!(!ui_has_active_overlay(&ui));
    ui.progress_modal = Some(("Saving".to_owned(), 50));
    assert!(ui_has_active_overlay(&ui));
    ui.progress_modal = None;
    ui.confirm_dialog = Some(sp16_ui::ConfirmDialogKind::DeleteTrack);
    assert!(ui_has_active_overlay(&ui));
    ui.confirm_dialog = None;
    ui.toast_message = Some("Toast".to_owned());
    assert!(ui_has_active_overlay(&ui));
    ui.toast_message = None;
    ui.keyboard.open = true;
    assert!(ui_has_active_overlay(&ui));
    ui.keyboard.open = false;
    ui.active_drag = Some(sp16_ui::ActiveDrag {
        rect: RectI16::FULL_SCREEN,
        kind: sp16_ui::DragKind::TouchStripBar,
        last_y: 0,
        down_y: 0,
    });
    assert!(ui_has_active_overlay(&ui));
    ui.active_drag = None;
    ui.clap_gui = Some(sp16_ui::ClapGuiFrame {
        target: FxSlotTarget::default(),
        width: 1,
        height: 1,
        pixels: vec![],
    });
    assert!(ui_has_active_overlay(&ui));

    // commit_rt_pattern_launches_into_model no-op and guard branches.
    let mut model = AppModel::new();
    let mut last_seen = 0u32;
    let tel = RtTelemetry::default();
    assert!(!commit_rt_pattern_launches_into_model(
        &mut model,
        0,
        &tel,
        &mut last_seen
    ));
    let tel = RtTelemetry {
        pattern_launches_committed: 2,
        ..RtTelemetry::default()
    };
    assert!(!commit_rt_pattern_launches_into_model(
        &mut model,
        0,
        &tel,
        &mut last_seen
    ));
    assert_eq!(last_seen, 2);
    model.dispatch(Command::QueuePattern {
        rack: RackId::ZERO,
        pattern: 4,
    });
    assert!(!commit_rt_pattern_launches_into_model(
        &mut model,
        0,
        &tel,
        &mut last_seen
    ));
    let crossed = RtTelemetry {
        pattern_launches_committed: 2,
        global_tick: (PPQ_PER_QUARTER as u64) * 4,
        ..RtTelemetry::default()
    };
    assert!(commit_rt_pattern_launches_into_model(
        &mut model,
        0,
        &crossed,
        &mut last_seen
    ));
    assert_eq!(model.rack(RackId::ZERO).active_pattern, 4);
}

#[test]
fn misc_helpers_config_parsing_and_error_recovery() {
    // hal_statvfs_hook error mapping and success path.
    let forbidden = hal_statvfs_hook(Path::new("/dev/mtd0"));
    assert!(matches!(forbidden, Err(BundleError::ForbiddenPath)));
    let unsupported = hal_statvfs_hook(Path::new(""));
    assert!(matches!(
        unsupported,
        Err(BundleError::Io(ErrorKind::Unsupported))
    ));
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bad = PathBuf::from(std::ffi::OsStr::from_bytes(b"/tmp/\xFF"));
        let non_utf8 = hal_statvfs_hook(&bad);
        assert!(matches!(non_utf8, Err(BundleError::InvalidPath)));
    }
    let temp = std::env::temp_dir();
    let stats = hal_statvfs_hook(&temp);
    assert!(stats.is_ok());
    if let Ok(avail) = stats {
        assert!(avail > 0);
    }

    // Timestamp, micro-timing converter, tap tempo, project stem/path guards.
    assert!(current_unix_ms() > 1_000_000_000_000);
    assert_eq!(model_micro_offset_to_ticks(-128), -120);
    assert_eq!(model_micro_offset_to_ticks(-24), -120);
    assert_eq!(model_micro_offset_to_ticks(-23), -115);
    assert_eq!(model_micro_offset_to_ticks(0), 0);
    assert_eq!(model_micro_offset_to_ticks(23), 115);
    assert_eq!(model_micro_offset_to_ticks(24), 119);
    assert_eq!(model_micro_offset_to_ticks(127), 119);

    assert_eq!(tap_tempo_bpm_x100(0), None);
    assert_eq!(tap_tempo_bpm_x100(199), None);
    assert_eq!(tap_tempo_bpm_x100(200), Some(30_000));
    assert_eq!(tap_tempo_bpm_x100(500), Some(12_000));
    assert_eq!(tap_tempo_bpm_x100(2_000), Some(3_000));
    assert_eq!(tap_tempo_bpm_x100(2_001), None);

    for bad in ["", "   ", "a/b", "a\\b", "/abs", ".", "..", "a\0b", "!!!"] {
        assert_eq!(sanitize_project_stem(bad), None, "bad stem: {bad:?}");
    }
    assert_eq!(
        sanitize_project_stem("  My Song!!  "),
        Some("MySong".to_owned())
    );
    assert_eq!(
        sanitize_project_stem("safe_name-01"),
        Some("safe_name-01".to_owned())
    );
    let long = "a".repeat(80);
    assert_eq!(sanitize_project_stem(&long), Some("a".repeat(48)));

    let root_base = tmp_dir("project_parent_guard");
    let root = root_base.join("root");
    let sub = root.join("sub");
    let outside = root_base.join("outside");
    assert!(std::fs::create_dir_all(&sub).is_ok());
    assert!(std::fs::create_dir_all(&outside).is_ok());
    assert!(project_parent_within_root(
        &root.join("child.sixteen"),
        &root
    ));
    assert!(project_parent_within_root(&sub.join("new.sixteen"), &root));
    assert!(!project_parent_within_root(
        &outside.join("x.sixteen"),
        &root
    ));
    assert!(!project_parent_within_root(
        &root.join("missing").join("x"),
        &root
    ));
    assert!(!project_parent_within_root(
        &root.join("child"),
        &root_base.join("absent")
    ));
    assert!(!project_parent_within_root(
        Path::new("relative.sixteen"),
        &root
    ));
    assert!(!project_parent_within_root(Path::new("/"), &root));
    let _ = std::fs::remove_dir_all(&root_base);

    // Host /proc and /sys helpers plus MIDI domain classification.
    assert!(read_self_rss_mib().is_some_and(|mib| mib < 1_048_576));
    let carrier = read_eth0_carrier();
    if let Ok(raw) = fs::read_to_string("/sys/class/net/eth0/carrier") {
        assert_eq!(carrier, raw.trim() == "1");
    } else {
        assert!(!carrier);
    }
    assert!(rawmidi_disconnect_error(&std::io::Error::new(
        ErrorKind::BrokenPipe,
        "gone"
    )));
    for code in [19, 5, 108] {
        assert!(rawmidi_disconnect_error(
            &std::io::Error::from_raw_os_error(code)
        ));
    }
    assert!(!rawmidi_disconnect_error(
        &std::io::Error::from_raw_os_error(11)
    ));
    assert!(!rawmidi_disconnect_error(&std::io::Error::new(
        ErrorKind::WouldBlock,
        "again"
    )));
    assert_eq!(
        rawmidi_port_domain(Path::new("/")),
        sp16_core::midi::MidiPortDomain::UsbHost
    );
    assert_eq!(
        rawmidi_port_domain(Path::new("/dev/snd/notmidi")),
        sp16_core::midi::MidiPortDomain::UsbHost
    );
    assert_eq!(
        rawmidi_port_domain(Path::new("/dev/snd/midiC99D0")),
        sp16_core::midi::MidiPortDomain::UsbHost
    );

    // rescan_rawmidi_ports removes stale handles not present under /dev/snd.
    let scan_base = tmp_dir("midi_scan");
    let fake_path = scan_base.join("midiC99D0");
    if let Ok(file) = File::create(&fake_path) {
        let mut ports = vec![MidiPortHandle {
            path: fake_path.clone(),
            is_usb: true,
            domain: sp16_core::midi::MidiPortDomain::UsbHost,
            file,
            writable: false,
            dead: false,
        }];
        rescan_rawmidi_ports(&mut ports);
        assert!(!ports.iter().any(|h| h.path == fake_path));
    }
    let _ = std::fs::remove_dir_all(&scan_base);

    // Preset directory helpers and refresh/load error/success paths.
    let base = tmp_dir("preset_helpers_extra");
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(
        fx_presets_dir(&base, "7").to_string_lossy(),
        base.join("presets").join("fx").join("7").to_string_lossy()
    );
    assert_eq!(
        clap_presets_dir(&base, "org.x").to_string_lossy(),
        base.join("presets")
            .join("clap")
            .join("org.x")
            .to_string_lossy()
    );
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    refresh_fx_presets(&mut model, &base, "999");
    let missing = load_and_apply_fx_preset(
        &base,
        &mut model,
        "999",
        "missing.preset",
        FxSlotTarget::default(),
    );
    assert!(missing.is_err());

    let target = focused_track_fx_target(&model);
    model.dispatch(Command::AssignFxSlot {
        target,
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::SetFxSlotParam {
        target,
        param_idx: 0,
        value: 0.4,
    });
    finish_live_preset_save(&base, &mut model, &mut ui, target);
    assert_eq!(ui.toast_message.as_deref(), Some("PRESET SAVED: INIT"));
    assert_eq!(model.fx_presets().len(), 1);
    ui.preset_selected_idx = 1;
    model.dispatch(Command::SetFxSlotParam {
        target,
        param_idx: 0,
        value: 0.9,
    });
    finish_live_preset_save(&base, &mut model, &mut ui, target);
    assert_eq!(ui.toast_message.as_deref(), Some("PRESET SAVED: INIT"));
    ui.preset_selected_idx = 99;
    finish_live_preset_save(&base, &mut model, &mut ui, target);
    assert_eq!(
        ui.toast_message.as_deref(),
        Some("PRESET SAVED: USER PRESET")
    );

    // CLAP slot `finish_live_preset_save` carries opaque state.
    let clap_target = FxSlotTarget::Track {
        rack: RackId::ZERO,
        track: TrackId::from_const(1),
        slot: 0,
    };
    model.dispatch(Command::SetClapSlotOpaqueState {
        target: clap_target,
        plugin_id: "org.sp16live.cover.fx".to_owned(),
        state: vec![1, 2, 3, 4],
        missing: false,
    });
    ui.preset_selected_idx = 0;
    finish_live_preset_save(&base, &mut model, &mut ui, clap_target);
    assert_eq!(ui.toast_message.as_deref(), Some("PRESET SAVED: INIT"));

    // Invalid target (out of range) returns silently for both save helpers.
    ui.toast_message = None;
    let invalid_target = FxSlotTarget::Master { slot: 99 };
    finish_live_preset_save(&base, &mut model, &mut ui, invalid_target);
    finish_live_preset_save_as(&base, &mut model, &mut ui, invalid_target, "Nope");
    assert!(ui.toast_message.is_none());

    // Save failure path: presets path is a regular file.
    let bad_base = base.join("bad_save_base");
    assert!(std::fs::create_dir_all(&bad_base).is_ok());
    assert!(std::fs::write(bad_base.join("presets"), b"block").is_ok());
    finish_live_preset_save(&bad_base, &mut model, &mut ui, target);
    assert_eq!(ui.toast_message.as_deref(), Some("PRESET SAVE FAILED"));
    assert_eq!(ui.toast_kind, 3);

    // Delete clamps out-of-range preset selection index back into range.
    let entry = model.fx_presets().first().cloned();
    ui.preset_selected_idx = 99;
    finish_live_preset_delete(&base, &mut model, &mut ui, entry);
    assert!(ui
        .toast_message
        .as_deref()
        .is_some_and(|t| t.starts_with("PRESET DELETED:")));
    assert!(ui.preset_selected_idx <= model.fx_presets().len());
    finish_live_preset_delete(&base, &mut model, &mut ui, None);
    finish_live_preset_load(&base, &mut model, &mut ui, target, None);
    finish_live_preset_rename(&base, &mut model, &mut ui, None, "Ignored");
    let _ = std::fs::remove_dir_all(&base);

    // Shutdown HardMute assertion atomically mutates shared LampFrame.
    let lamp = Mutex::new(LampFrame::new());
    assert_shutdown_hard_mute(&lamp);
    let Ok(guard) = lamp.lock() else {
        panic!("lamp mutex poisoned");
    };
    assert!(guard.hard_mute);
}

#[test]
fn storage_lease_sync_error_and_recovery_branches() {
    let mount = "/tmp/sp16_fake_mount";

    // 1. LiveMounted -> Quiescing sync_all failure faults the lease.
    let mut model = AppModel::new();
    model.dispatch(Command::StorageLeaseBegin);
    let mut live = StorageLease::new();
    let mut backend = fake_backend(true, true);
    backend.sync_ok = false;
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::Faulted);
    assert!(live
        .fault_reason()
        .is_some_and(|r| r.contains("sync_all failed")));

    // 2. Quiescing -> Synced remount_readonly failure faults the lease.
    let mut model = AppModel::new();
    model.dispatch(Command::StorageLeaseBegin);
    model.dispatch(Command::StorageLeaseAdvance);
    let mut live = StorageLease::new();
    let _ = live.begin_quiesce();
    let mut backend = fake_backend(true, false);
    backend.remount_ro_ok = false;
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::Faulted);
    assert!(live
        .fault_reason()
        .is_some_and(|r| r.contains("remount_readonly failed")));

    // 3. Synced -> Unmounted unmount failure faults the lease.
    let mut model = AppModel::new();
    for _ in 0..3 {
        model.dispatch(Command::StorageLeaseAdvance);
    }
    let mut live = StorageLease::new();
    let _ = live.begin_quiesce();
    let _ = live.mark_synced();
    let mut backend = fake_backend(true, false);
    backend.unmount_ok = false;
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::Faulted);
    assert!(live
        .fault_reason()
        .is_some_and(|r| r.contains("unmount failed")));

    // 4. Unmounted -> UsbExported bind_usb_lun failure faults the lease.
    let mut model = AppModel::new();
    for _ in 0..4 {
        model.dispatch(Command::StorageLeaseAdvance);
    }
    let mut live = StorageLease::new();
    let _ = live.begin_quiesce();
    let _ = live.mark_synced();
    let _ = live.unmount(StorageUnmountFlags::clean());
    let mut backend = fake_backend(true, false);
    backend.bind_ok = false;
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::Faulted);
    assert!(live
        .fault_reason()
        .is_some_and(|r| r.contains("bind_usb_lun failed")));

    // 5. UsbExported/Unmounted -> Reclaiming unbind_usb_lun failure faults the lease.
    let mut model = AppModel::new();
    for _ in 0..5 {
        model.dispatch(Command::StorageLeaseAdvance);
    }
    let mut live = StorageLease::new();
    let _ = live.begin_quiesce();
    let _ = live.mark_synced();
    let _ = live.unmount(StorageUnmountFlags::clean());
    let mut backend = fake_backend(true, false);
    backend.disable_ok = false;
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::Faulted);
    assert!(live
        .fault_reason()
        .is_some_and(|r| r.contains("unbind_usb_lun failed")));

    // 6. Direct reclaim failure on remount_readwrite faults the lease.
    let model = AppModel::new();
    let mut live = StorageLease::new();
    let _ = live.begin_quiesce();
    let _ = live.mark_synced();
    let _ = live.unmount(StorageUnmountFlags::clean());
    let mut backend = fake_backend(true, false);
    backend.remount_rw_ok = false;
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::Faulted);
    assert!(live
        .fault_reason()
        .is_some_and(|r| r.contains("remount_readwrite failed")));

    // 7. Cancel-quiesce and fault-recovery ignore remount failure and still recover.
    let model = AppModel::new();
    let mut live = StorageLease::new();
    let _ = live.begin_quiesce();
    let mut backend = fake_backend(true, false);
    backend.remount_rw_ok = false;
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::LiveMounted);

    let mut live = StorageLease::new();
    live.fail_closed("boom");
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::LiveMounted);
    assert!(live.fault_reason().is_none());

    // 8. Direct LiveMounted -> Unmounted safe eject failure path (sync error).
    let mut model = AppModel::new();
    for _ in 0..3 {
        model.dispatch(Command::StorageLeaseAdvance);
    }
    let mut live = StorageLease::new();
    let mut backend = fake_backend(true, true);
    backend.sync_ok = false;
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::Faulted);

    // 9. LiveMounted -> UsbExported direct export with backend bind failure.
    let mut model = AppModel::new();
    for _ in 0..4 {
        model.dispatch(Command::StorageLeaseAdvance);
    }
    let mut live = StorageLease::new();
    let mut backend = fake_backend(true, true);
    backend.bind_ok = false;
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(live.phase(), StorageLeasePhase::Faulted);
    assert!(live
        .fault_reason()
        .is_some_and(|r| r.contains("bind_usb_lun failed")));

    // 10. Equal phases short-circuit with zero backend calls.
    let model = AppModel::new();
    let mut live = StorageLease::new();
    let mut backend = fake_backend(true, false);
    sync_storage_lease_phase(&model, mount, &mut live, &mut backend);
    assert_eq!(backend.sync_calls + backend.ro_calls + backend.rw_calls, 0);
    assert_eq!(live.phase(), StorageLeasePhase::LiveMounted);
}

#[test]
fn panel_config_cues_gesture_pad_and_midi_dispatch_branches() {
    // SharedPanelConfig from_model / update / midi_config / rename context.
    let mut model = AppModel::new();
    model.dispatch(Command::TrackSendA {
        rack: RackId::ZERO,
        track: TrackId::from_const(1),
        send_a: 0.3,
    });
    model.dispatch(Command::TrackSendB {
        rack: RackId::ZERO,
        track: TrackId::from_const(1),
        send_b: 0.7,
    });
    let panel_cfg = SharedPanelConfig::from_model(&model);
    let sends = snapshot_track_sends(&model);
    assert_eq!(
        paired_track_sends(&sends, RackId::ZERO, TrackId::from_const(1)),
        (0.3, 0.7)
    );
    assert_eq!(panel_cfg.midi_config(), *model.midi());
    panel_cfg.update(&model, 9, true);
    assert_eq!(panel_cfg.seq_page.load(Ordering::Relaxed), 3);
    assert!(panel_cfg.live_rec_armed.load(Ordering::Relaxed));
    panel_cfg.set_rename_or_color_context(true);
    assert!(panel_cfg.rename_or_color_ctx.load(Ordering::Relaxed));
    panel_cfg.set_rename_or_color_context(false);
    assert!(!panel_cfg.rename_or_color_ctx.load(Ordering::Relaxed));
    panel_cfg.midi_flags.store(0xFF, Ordering::Relaxed);
    let all_on = panel_cfg.midi_config();
    assert!(
        all_on.din_in
            && all_on.din_out
            && all_on.usb_b_in
            && all_on.usb_b_out
            && all_on.clock_tx
            && all_on.clock_rx
            && all_on.transport_rx
            && all_on.transport_tx
    );
    panel_cfg.midi_flags.store(0x00, Ordering::Relaxed);
    let all_off = panel_cfg.midi_config();
    assert!(
        !all_off.din_in
            && !all_off.din_out
            && !all_off.usb_b_in
            && !all_off.usb_b_out
            && !all_off.clock_tx
            && !all_off.clock_rx
            && !all_off.transport_rx
            && !all_off.transport_tx
    );

    // SharedPanelCues CRC counter, pad masking, clamping, and drained reads.
    let cues = SharedPanelCues::new();
    assert_eq!(cues.take_pad_hit(0), None);
    assert_eq!(cues.take_pad_hit(99), None);
    cues.record_panel_crc_error();
    cues.record_panel_crc_error();
    assert_eq!(cues.panel_crc_errors.load(Ordering::Relaxed), 2);
    cues.record_pad_hit(3, 80);
    assert_eq!(cues.take_pad_hit(3), Some(80));
    assert_eq!(cues.take_pad_hit(3), None);
    cues.record_pad_hit(19, 200);
    assert_eq!(cues.take_pad_hit(3), Some(127));
    cues.record_pad_hit(4, 0);
    assert_eq!(cues.take_pad_hit(4), Some(0));

    // parse_panel_rx_pots clamps raw ADC > 1023 to full scale before inversion.
    let mut rx = [0u8; PANEL_FRAME_LEN];
    rx[0x26..=0x27].copy_from_slice(&0xFFFFu16.to_be_bytes());
    rx[0x28..=0x29].copy_from_slice(&0xFFFFu16.to_be_bytes());
    rx[0x2A..=0x2B].copy_from_slice(&0xFFFFu16.to_be_bytes());
    let Some(pots) = parse_panel_rx_pots(&rx) else {
        panic!("expected pot readings");
    };
    assert_eq!(pots.dsf_drive_raw, 0);
    assert_eq!(pots.main_volume_raw, 1023);
    assert_eq!(pots.dsf_hp_cutoff_raw, 0);

    // dispatch_panel_gesture LongPress fallback no-op and SelectorPush suppression.
    let router = InputRouter::new();
    let (ui_tx, ui_rx) = mpsc::sync_channel::<Core2Event>(16);
    dispatch_panel_gesture(
        PanelGestureEvent::LongPress(ControlId::PowerKey),
        &router,
        modifier::NONE,
        PadMode::TrackTrigger,
        false,
        0,
        RackId::ZERO,
        &ui_tx,
    );
    assert!(ui_rx.try_recv().is_err());
    dispatch_panel_gesture(
        PanelGestureEvent::Tap(ControlId::SelectorPush),
        &router,
        modifier::SHIFT,
        PadMode::TrackTrigger,
        true,
        0,
        RackId::ZERO,
        &ui_tx,
    );
    assert!(matches!(
        ui_rx.try_recv(),
        Ok(Core2Event::Ui(UiMsg::Surface(
            sp16_core::SurfaceAction::OpenContextActionSheet
        )))
    ));
    dispatch_panel_gesture(
        PanelGestureEvent::Tap(ControlId::HomeBtn),
        &router,
        modifier::NONE,
        PadMode::TrackTrigger,
        false,
        0,
        RackId::ZERO,
        &ui_tx,
    );
    assert!(matches!(
        ui_rx.try_recv(),
        Ok(Core2Event::Ui(UiMsg::Surface(
            sp16_core::SurfaceAction::OpenScreen(ScreenId::Home)
        )))
    ));

    // dispatch_pad_aftertouch_or_noteoff remaining branches.
    let cmd_ring = RtRing::<RtCommand, 128>::new();
    let rack = RackId::clamped(2);
    let selected = TrackId::clamped(5);
    // Aftertouch suppressed in rack layer view.
    dispatch_pad_aftertouch_or_noteoff(
        PadEvent::Aftertouch {
            pad: 3,
            pressure: 100,
        },
        rack,
        selected,
        PadMode::TrackTrigger,
        true,
        false,
        false,
        &cmd_ring,
    );
    assert!(cmd_ring.try_pop().is_none());
    // Aftertouch in non-TrackTrigger mode targets selected track and clamps >127.
    dispatch_pad_aftertouch_or_noteoff(
        PadEvent::Aftertouch {
            pad: 3,
            pressure: 255,
        },
        rack,
        selected,
        PadMode::Chromatic,
        false,
        false,
        false,
        &cmd_ring,
    );
    assert!(matches!(
        cmd_ring.try_pop(),
        Some(RtCommand::SetTrackModSources { track, inputs, .. })
            if track == selected && (inputs.macro1 - 1.0).abs() < 1e-6
    ));
    assert!(matches!(
        cmd_ring.try_pop(),
        Some(RtCommand::SetTrackAftertouch { track, pressure, .. })
            if track == selected && (pressure - 1.0).abs() < 1e-6
    ));
    // NoteOff TrackTrigger releases the pad's own track; Slice releases selected.
    dispatch_pad_aftertouch_or_noteoff(
        PadEvent::NoteOff { pad: 7 },
        rack,
        selected,
        PadMode::TrackTrigger,
        false,
        false,
        false,
        &cmd_ring,
    );
    assert!(matches!(
        cmd_ring.try_pop(),
        Some(RtCommand::ReleaseTrack { track, .. }) if track == TrackId::clamped(7)
    ));
    dispatch_pad_aftertouch_or_noteoff(
        PadEvent::NoteOff { pad: 7 },
        rack,
        selected,
        PadMode::Slice,
        false,
        false,
        false,
        &cmd_ring,
    );
    assert!(matches!(
        cmd_ring.try_pop(),
        Some(RtCommand::ReleaseTrack { track, .. }) if track == selected
    ));
    // rack_layer_view and pads_silent suppress NoteOff; NoteOn is a no-op.
    for (rack_layer, silent, event) in [
        (true, false, PadEvent::NoteOff { pad: 1 }),
        (false, true, PadEvent::NoteOff { pad: 1 }),
        (
            false,
            false,
            PadEvent::NoteOn {
                pad: 1,
                velocity: 90,
            },
        ),
    ] {
        dispatch_pad_aftertouch_or_noteoff(
            event,
            rack,
            selected,
            PadMode::TrackTrigger,
            rack_layer,
            false,
            silent,
            &cmd_ring,
        );
        assert!(cmd_ring.try_pop().is_none());
    }

    // Touch strip target non-finite sanitization and paired-send preservation.
    let mut target = sp16_model::TouchStripTarget {
        enabled: true,
        dest: LfoDest::Pitch,
        rack,
        track: selected,
        min: f32::NAN,
        max: f32::INFINITY,
        label: String::new(),
    };
    assert!(matches!(
        touch_strip_target_command(&target, f32::NAN, (0.1, 0.2)),
        Some(RtCommand::SetTrackPitch { semitones, fine_cents, .. })
            if semitones.abs() < 1e-4 && fine_cents == 0.0
    ));
    target.dest = LfoDest::SendA;
    target.min = 0.0;
    target.max = 1.0;
    assert!(matches!(
        touch_strip_target_command(&target, 0.7, (0.1, 0.2)),
        Some(RtCommand::SetTrackSends { send_a, send_b, .. })
            if (send_a - 0.7).abs() < 1e-6 && (send_b - 0.2).abs() < 1e-6
    ));
    target.dest = LfoDest::SendB;
    assert!(matches!(
        touch_strip_target_command(&target, 0.7, (0.1, 0.2)),
        Some(RtCommand::SetTrackSends { send_a, send_b, .. })
            if (send_a - 0.1).abs() < 1e-6 && (send_b - 0.7).abs() < 1e-6
    ));
    target.dest = LfoDest::Volume;
    target.min = 0.2;
    target.max = 0.8;
    assert!(matches!(
        touch_strip_target_command(&target, 0.5, (0.1, 0.2)),
        Some(RtCommand::SetTrackGain { gain, .. }) if (gain - 0.5).abs() < 1e-6
    ));

    // dispatch_ui_touch_strip User2 mode emits enabled target commands.
    let ts_model = AppModel::new();
    let ring = RtRing::<RtCommand, 256>::new();
    let mut ts = ts_model.touch_strip().clone();
    ts.mode = TouchStripMode::User2;
    ts.position = 0.6;
    ts.user_targets[0] = sp16_model::TouchStripTarget {
        enabled: true,
        dest: LfoDest::Volume,
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        min: 0.0,
        max: 1.0,
        label: "VOL2".to_owned(),
    };
    ts.user_targets[1].enabled = false;
    dispatch_ui_touch_strip(&ts_model, &ts, &ring);
    assert!(matches!(
        ring.try_pop(),
        Some(RtCommand::SetTrackGain { gain, .. }) if (gain - 0.6).abs() < 1e-4
    ));
    assert!(ring.try_pop().is_none());

    // MIDI profile + transport gating, no-op messages, and default CC macro mapping.
    let cmd_ring = RtRing::<RtCommand, 128>::new();
    let mut clk_prev = 0u64;
    let mut clk_ema = 0.0f64;
    let mut rack_sends = [(0.0f32, 0.0f32); RACK_COUNT];
    let sel = TrackId::clamped(4);
    let default_profile = ExternalControllerProfile::default();
    route_incoming_midi_with_profile_and_transport(
        MidiMessage::PolyAftertouch {
            channel: 1,
            note: 60,
            pressure: 100,
        },
        sel,
        true,
        true,
        1_000,
        &mut clk_prev,
        &mut clk_ema,
        &mut rack_sends,
        &cmd_ring,
        &default_profile,
    );
    route_incoming_midi_with_profile_and_transport(
        MidiMessage::PitchBend {
            channel: 1,
            value: 0,
        },
        sel,
        true,
        true,
        1_100,
        &mut clk_prev,
        &mut clk_ema,
        &mut rack_sends,
        &cmd_ring,
        &default_profile,
    );
    assert!(cmd_ring.try_pop().is_none());
    // Default generic profile maps CC 1/2 to macro1/macro2.
    route_incoming_midi_with_profile_and_transport(
        MidiMessage::ControlChange {
            ch: 0,
            cc: 1,
            val: 127,
        },
        sel,
        true,
        true,
        1_200,
        &mut clk_prev,
        &mut clk_ema,
        &mut rack_sends,
        &cmd_ring,
        &default_profile,
    );
    assert!(matches!(
        cmd_ring.try_pop(),
        Some(RtCommand::SetTrackModSources { inputs, .. })
            if (inputs.macro1 - 1.0).abs() < 1e-6
    ));
    route_incoming_midi_with_profile_and_transport(
        MidiMessage::ControlChange {
            ch: 0,
            cc: 2,
            val: 64,
        },
        sel,
        true,
        true,
        1_300,
        &mut clk_prev,
        &mut clk_ema,
        &mut rack_sends,
        &cmd_ring,
        &default_profile,
    );
    assert!(matches!(
        cmd_ring.try_pop(),
        Some(RtCommand::SetTrackModSources { inputs, .. })
            if (inputs.macro2 - (64.0 / 127.0)).abs() < 1e-4
    ));
    // Unknown CC on default profile emits nothing.
    route_incoming_midi_with_profile_and_transport(
        MidiMessage::ControlChange {
            ch: 0,
            cc: 55,
            val: 64,
        },
        sel,
        true,
        true,
        1_400,
        &mut clk_prev,
        &mut clk_ema,
        &mut rack_sends,
        &cmd_ring,
        &default_profile,
    );
    assert!(cmd_ring.try_pop().is_none());
    // CC 91 / 93 update paired rack sends.
    route_incoming_midi_with_profile_and_transport(
        MidiMessage::ControlChange {
            ch: 0,
            cc: 91,
            val: 64,
        },
        sel,
        true,
        true,
        1_500,
        &mut clk_prev,
        &mut clk_ema,
        &mut rack_sends,
        &cmd_ring,
        &default_profile,
    );
    assert!(matches!(
        cmd_ring.try_pop(),
        Some(RtCommand::SetTrackSends { send_a, send_b, .. })
            if (send_a - (64.0 / 127.0)).abs() < 1e-4 && send_b == 0.0
    ));
    route_incoming_midi_with_profile_and_transport(
        MidiMessage::ControlChange {
            ch: 0,
            cc: 93,
            val: 127,
        },
        sel,
        true,
        true,
        1_600,
        &mut clk_prev,
        &mut clk_ema,
        &mut rack_sends,
        &cmd_ring,
        &default_profile,
    );
    assert!(matches!(
        cmd_ring.try_pop(),
        Some(RtCommand::SetTrackSends { send_a, send_b, .. })
            if (send_a - (64.0 / 127.0)).abs() < 1e-4 && (send_b - 1.0).abs() < 1e-6
    ));
    // Low NoteOn clamps pitch to -48 and clamps rack channel.
    route_incoming_midi_with_profile_and_transport(
        MidiMessage::NoteOn {
            ch: 255,
            note: 0,
            vel: 1,
        },
        sel,
        true,
        true,
        1_700,
        &mut clk_prev,
        &mut clk_ema,
        &mut rack_sends,
        &cmd_ring,
        &default_profile,
    );
    assert!(matches!(
        cmd_ring.try_pop(),
        Some(RtCommand::TriggerTrack {
            rack,
            pitch_semitones: -48,
            velocity: 1,
            ..
        }) if rack == RackId::clamped(255)
    ));
    // transport_rx=false suppresses Start/Continue/Stop/SPP; clock_rx=false suppresses clock.
    for msg in [
        MidiMessage::Start,
        MidiMessage::Continue,
        MidiMessage::Stop,
        MidiMessage::SongPositionPointer { beats_16th: 4 },
        MidiMessage::Clock,
    ] {
        route_incoming_midi_with_profile_and_transport(
            msg,
            sel,
            false,
            false,
            2_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
            &default_profile,
        );
    }
    assert!(cmd_ring.try_pop().is_none());
}

#[test]
fn wave_edit_validation_silence_and_audio_control_retirement_branches() {
    let base = tmp_dir("wave_edit_extra");
    let _ = std::fs::remove_dir_all(&base);
    assert!(std::fs::create_dir_all(&base).is_ok());
    let mut model = AppModel::new();
    let rack = RackId::ZERO;
    let track = TrackId::ZERO;
    let input = [0.25f32, -0.5, 0.75, -0.25];

    // validate_safe_wave_bundle_root rejection branches.
    assert!(validate_safe_wave_bundle_root(Path::new("")).is_err());
    assert!(validate_safe_wave_bundle_root(Path::new("bad\0path")).is_err());
    assert!(validate_safe_wave_bundle_root(Path::new("/dev/null")).is_err());
    assert!(validate_safe_wave_bundle_root(Path::new("/sys/kernel")).is_err());
    assert!(validate_safe_wave_bundle_root(Path::new("/proc/self")).is_err());
    let file_root = base.join("not_a_dir");
    assert!(std::fs::write(&file_root, b"file").is_ok());
    assert!(validate_safe_wave_bundle_root(&file_root).is_err());
    #[cfg(unix)]
    {
        let real = base.join("real");
        assert!(std::fs::create_dir_all(&real).is_ok());
        let link = base.join("link");
        assert!(std::os::unix::fs::symlink(&real, &link).is_ok());
        assert!(validate_safe_wave_bundle_root(&link).is_err());
        assert!(validate_safe_wave_bundle_root(&link.join("sub")).is_err());
    }

    // Non-directory and symlink samples dir rejection.
    let non_dir_bundle = base.join("non_dir_bundle");
    assert!(std::fs::create_dir_all(&non_dir_bundle).is_ok());
    assert!(std::fs::write(non_dir_bundle.join("samples"), b"block").is_ok());
    assert!(apply_destructive_wave_edit_to_track(
        &mut model,
        rack,
        track,
        DestructiveWaveEdit::Silence,
        &input,
        &non_dir_bundle
    )
    .is_err());
    #[cfg(unix)]
    {
        let sym_bundle = base.join("sym_bundle");
        let real_samples = base.join("real_samples");
        assert!(std::fs::create_dir_all(&sym_bundle).is_ok());
        assert!(std::fs::create_dir_all(&real_samples).is_ok());
        assert!(std::os::unix::fs::symlink(&real_samples, sym_bundle.join("samples")).is_ok());
        assert!(apply_destructive_wave_edit_to_track(
            &mut model,
            rack,
            track,
            DestructiveWaveEdit::Silence,
            &input,
            &sym_bundle
        )
        .is_err());
    }

    // wav target / temp path non-regular rejection branches.
    let wav_dir_bundle = base.join("wav_dir_bundle");
    assert!(std::fs::create_dir_all(wav_dir_bundle.join("samples").join("track-0-0.wav")).is_ok());
    assert!(apply_destructive_wave_edit_to_track(
        &mut model,
        rack,
        track,
        DestructiveWaveEdit::Silence,
        &input,
        &wav_dir_bundle
    )
    .is_err());

    let tmp_dir_bundle = base.join("tmp_dir_bundle");
    assert!(
        std::fs::create_dir_all(tmp_dir_bundle.join("samples").join("track-0-0.wav.tmp")).is_ok()
    );
    assert!(apply_destructive_wave_edit_to_track(
        &mut model,
        rack,
        track,
        DestructiveWaveEdit::Silence,
        &input,
        &tmp_dir_bundle
    )
    .is_err());

    #[cfg(unix)]
    {
        let sym_tmp_bundle = base.join("sym_tmp_bundle");
        assert!(std::fs::create_dir_all(sym_tmp_bundle.join("samples")).is_ok());
        let sentinel = sym_tmp_bundle.join("sentinel");
        assert!(std::fs::write(&sentinel, b"keep").is_ok());
        assert!(std::os::unix::fs::symlink(
            &sentinel,
            sym_tmp_bundle.join("samples").join("track-0-0.wav.tmp")
        )
        .is_ok());
        assert!(apply_destructive_wave_edit_to_track(
            &mut model,
            rack,
            track,
            DestructiveWaveEdit::Silence,
            &input,
            &sym_tmp_bundle
        )
        .is_err());
        assert_eq!(
            std::fs::read(&sentinel).unwrap_or_default(),
            b"keep".to_vec()
        );
    }

    // Stale regular temp cleaned + Silence zeroes output; Trim end<=start is a no-op.
    let ok_bundle = base.join("ok_bundle");
    let samples_dir = ok_bundle.join("samples");
    assert!(std::fs::create_dir_all(&samples_dir).is_ok());
    let stale_tmp = samples_dir.join("track-0-0.wav.tmp");
    assert!(std::fs::write(&stale_tmp, b"stale").is_ok());
    let rel = apply_destructive_wave_edit_to_track(
        &mut model,
        rack,
        track,
        DestructiveWaveEdit::Silence,
        &input,
        &ok_bundle,
    );
    assert_eq!(rel.as_deref(), Ok("samples/track-0-0.wav"));
    assert!(!stale_tmp.exists());
    let decoded = std::fs::read(samples_dir.join("track-0-0.wav"))
        .ok()
        .and_then(|b| sp16_audio::decode_wav_bytes(&b).ok());
    assert!(decoded.is_some());
    if let Some(dec) = decoded {
        assert_eq!(dec.left.len(), input.len());
        assert!(dec.left.iter().all(|&s| s == 0.0));
    }

    let mut trim_model = AppModel::new();
    trim_model.dispatch(Command::WaveEditLoadBuffer {
        rack,
        track,
        total_frames: input.len(),
    });
    trim_model.dispatch(Command::WaveEditTrim { start: 0, end: 0 });
    let trim_rel = apply_destructive_wave_edit_to_track(
        &mut trim_model,
        rack,
        track,
        DestructiveWaveEdit::Trim,
        &input,
        &ok_bundle,
    );
    assert!(trim_rel.is_ok());
    if let Ok(rel) = trim_rel {
        let dec = std::fs::read(ok_bundle.join(&rel))
            .ok()
            .and_then(|b| sp16_audio::decode_wav_bytes(&b).ok());
        assert!(dec.is_some_and(|d| d.left.len() == input.len()));
    }

    // AudioControlChannel displaced/rejected retirement, preview restore, CLAP,
    // arranger, and retirement-ring overflow drop branches.
    let chan = AudioControlChannel::new();
    let mut engine = AudioEngine::new();
    let sample_a = sp16_audio::SampleBuffer::from_mono(&[0.1, -0.1]);
    let sample_a_bytes = sample_a.resident_bytes();
    let sample_b = sp16_audio::SampleBuffer::from_mono(&[0.2, -0.2]);
    chan.push(AudioControlMsg::InsertSample {
        slot: 5,
        buffer: sample_a,
        assign_to: Some((RackId::ZERO, TrackId::from_const(2))),
        trigger_preview: false,
    });
    chan.drain_into(&mut engine);
    assert!(engine.samples.get(5).is_some());
    assert_eq!(engine.samples.total_resident_bytes(), sample_a_bytes);
    assert_eq!(
        engine
            .track_config(RackId::ZERO, TrackId::from_const(2))
            .sample_slot,
        Some(5)
    );
    assert_eq!(chan.drain_retired(), 0);

    chan.push(AudioControlMsg::InsertSample {
        slot: 5,
        buffer: sample_b,
        assign_to: None,
        trigger_preview: false,
    });
    chan.drain_into(&mut engine);
    assert_eq!(chan.drain_retired(), 1);

    chan.push(AudioControlMsg::InsertSample {
        slot: 5000,
        buffer: sp16_audio::SampleBuffer::from_mono(&[0.0]),
        assign_to: None,
        trigger_preview: false,
    });
    chan.drain_into(&mut engine);
    assert_eq!(chan.drain_retired(), 1);

    // Preview path sets track 15 temporarily then restores prior assignment.
    engine.apply_command(RtCommand::SetTrackSampleSlot {
        rack: RackId::ZERO,
        track: TrackId::from_const(15),
        sample_slot: Some(42),
    });
    chan.push(AudioControlMsg::InsertSample {
        slot: 7,
        buffer: sp16_audio::SampleBuffer::from_mono(&[0.3, -0.3]),
        assign_to: None,
        trigger_preview: true,
    });
    chan.drain_into(&mut engine);
    assert_eq!(
        engine
            .track_config(RackId::ZERO, TrackId::from_const(15))
            .sample_slot,
        Some(42)
    );

    // CLAP load/remove retirement path.
    let target = sp16_core::FxSlotTarget::Master {
        slot: FxSlotId::clamped(0),
    };
    let runtime = sp16_audio::ClapSlotRuntime::missing_placeholder(
        "org.sp16live.cover.clap",
        sp16_audio::ClapPluginKind::Effect,
        [0.5; 6],
        vec![1, 2, 3],
    );
    chan.push(AudioControlMsg::LoadClapFx { target, runtime });
    chan.drain_into(&mut engine);
    chan.push(AudioControlMsg::RemoveClapFx { target });
    chan.drain_into(&mut engine);
    assert_eq!(chan.drain_retired(), 1);
    // Removing a missing CLAP slot does not retire anything.
    chan.push(AudioControlMsg::RemoveClapFx { target });
    chan.drain_into(&mut engine);
    assert_eq!(chan.drain_retired(), 0);

    // Arranger sync retires its owned section list.
    chan.push(AudioControlMsg::SyncArrangerSections {
        sections: vec![ArrangerRtSection::with_config(4, 1, 0xFFFF, [0; 16], None)],
    });
    chan.drain_into(&mut engine);
    assert_eq!(chan.drain_retired(), 1);

    // Retirement ring overflow fallback drops excess payloads cleanly.
    for _ in 0..260 {
        chan.retire(RetiredControlPayload::TrackSteps(Box::new(
            [sp16_seq::StepEvent::empty(); 64],
        )));
    }
    assert_eq!(chan.drain_retired(), 256);

    // save_capture_png rejects a non-directory capture root.
    let cap_file = base.join("capture_is_file");
    assert!(std::fs::write(&cap_file, b"not a dir").is_ok());
    let rgba = vec![0x11u8; usize::from(SCREEN_W) * usize::from(SCREEN_H) * 4];
    assert!(save_capture_png(&cap_file, "frame.png", &rgba).is_err());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn inv23_read_dev_ctl_cmd_bounded_valid_missing_oversized_directory_and_symlink() {
    let base = tmp_dir("inv23_dev_ctl_bounded");
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::create_dir_all(&base);

    // Valid small regular file read.
    let small = base.join("small.cmd");
    let small_body = "NAV MIXER\nTOUCH 10 20\n";
    assert!(std::fs::write(&small, small_body).is_ok());
    assert_eq!(read_dev_ctl_cmd_bounded(&small), Ok(small_body.to_owned()));

    // Exact 64 KiB ceiling is accepted (strict `>` rejection only).
    let exact = base.join("exact.cmd");
    let exact_body = "A".repeat(DEV_CTL_MAX_CMD_BYTES as usize);
    assert!(std::fs::write(&exact, &exact_body).is_ok());
    assert_eq!(read_dev_ctl_cmd_bounded(&exact), Ok(exact_body));

    // Missing file returns an open error.
    let missing = base.join("missing.cmd");
    let missing_err = read_dev_ctl_cmd_bounded(&missing);
    assert!(missing_err.is_err());
    if let Err(msg) = missing_err {
        assert!(msg.contains("failed to open dev ctl command"));
    }

    // Oversized file (> 64 KiB) is rejected before reading.
    let oversized = base.join("oversized.cmd");
    let oversized_body = vec![b'A'; DEV_CTL_MAX_CMD_BYTES as usize + 1];
    assert!(std::fs::write(&oversized, &oversized_body).is_ok());
    let oversized_err = read_dev_ctl_cmd_bounded(&oversized);
    assert!(oversized_err.is_err());
    if let Err(msg) = oversized_err {
        assert!(msg.contains("exceeds"));
        assert!(msg.contains(&DEV_CTL_MAX_CMD_BYTES.to_string()));
    }

    // Directory is not a regular file.
    let directory = base.join("cmd_dir");
    assert!(std::fs::create_dir_all(&directory).is_ok());
    let directory_err = read_dev_ctl_cmd_bounded(&directory);
    assert!(directory_err.is_err());
    if let Err(msg) = directory_err {
        assert!(msg.contains("not a regular file"));
    }

    // Invalid UTF-8 in a regular file surfaces as a read error.
    let invalid_utf8 = base.join("invalid_utf8.cmd");
    assert!(std::fs::write(&invalid_utf8, [0xFFu8, 0xFE, 0xFD]).is_ok());
    let invalid_err = read_dev_ctl_cmd_bounded(&invalid_utf8);
    assert!(invalid_err.is_err());
    if let Err(msg) = invalid_err {
        assert!(msg.contains("failed to read dev ctl command"));
    }

    // Unix O_NOFOLLOW rejects a symlink to a regular command file.
    #[cfg(unix)]
    {
        let symlink = base.join("symlink.cmd");
        assert!(std::os::unix::fs::symlink(&small, &symlink).is_ok());
        let symlink_err = read_dev_ctl_cmd_bounded(&symlink);
        assert!(symlink_err.is_err());
        if let Err(msg) = symlink_err {
            assert!(msg.contains("failed to open dev ctl command"));
        }
    }

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn inv23_preview_sample_slot_256_is_dedicated_and_does_not_collide_with_rack16_track16() {
    assert_eq!(PREVIEW_SAMPLE_SLOT, 256);
    assert_eq!(sp16_audio::MAX_SAMPLE_SLOTS, 257);
    assert_eq!(
        usize::from(PREVIEW_SAMPLE_SLOT),
        sp16_audio::MAX_SAMPLE_SLOTS - 1
    );

    let rack16 = RackId::from_const(15);
    let track16 = TrackId::from_const(15);
    let rack16_track16_slot = (rack16.index() * TRACK_COUNT + track16.index()) as u16;
    assert_eq!(rack16_track16_slot, 255);
    assert_ne!(rack16_track16_slot, PREVIEW_SAMPLE_SLOT);
    assert!(usize::from(rack16_track16_slot) < sp16_audio::MAX_SAMPLE_SLOTS);
    assert!(usize::from(PREVIEW_SAMPLE_SLOT) < sp16_audio::MAX_SAMPLE_SLOTS);

    let mut bank = sp16_audio::SampleBank::new();
    let track_sample = sp16_audio::SampleBuffer::from_mono(&[0.5; 4]);
    let preview_sample = sp16_audio::SampleBuffer::from_mono(&[0.25; 2]);
    assert!(bank.insert(rack16_track16_slot, track_sample));
    assert!(bank.insert(PREVIEW_SAMPLE_SLOT, preview_sample));
    assert_eq!(bank.get(rack16_track16_slot).map(|s| s.len()), Some(4));
    assert_eq!(bank.get(PREVIEW_SAMPLE_SLOT).map(|s| s.len()), Some(2));
    assert!(bank.get(255).is_some());
    assert!(bank.get(256).is_some());
    assert!(bank.get(257).is_none());
}
