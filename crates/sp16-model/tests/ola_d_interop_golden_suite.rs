#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId};
use sp16_model::{
    decode_pioneer_binary_prj, encode_pioneer_binary_prj, AdsrConfig, AppModel, AtomicFs, Command,
    FixedFreeSpaceChecker, FreeSpaceGuard, FxDescriptorId, FxSlotTarget, LaunchMode, LfoConfig,
    LfoDest, LfoMode, LfoShape, MidiTrackConfig, StepData, TrigCondition, PRJ_MAX_INFLATE_BYTES,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sp16_interop_golden_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_fs() -> AtomicFs {
    AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(u64::MAX / 2)),
    )
}

fn assert_bit_exact_second_roundtrip(model: &AppModel) {
    let (bytes1, _r1) = encode_pioneer_binary_prj(model).expect("encode round1");
    let imported1 =
        decode_pioneer_binary_prj(&bytes1, PRJ_MAX_INFLATE_BYTES).expect("decode round1");
    let (bytes2, _r2) = encode_pioneer_binary_prj(&imported1).expect("encode round2");
    let imported2 =
        decode_pioneer_binary_prj(&bytes2, PRJ_MAX_INFLATE_BYTES).expect("decode round2");
    let (bytes3, _r3) = encode_pioneer_binary_prj(&imported2).expect("encode round3");
    assert_eq!(
        bytes2, bytes3,
        "serialized .prj bytes must be bit-exact on 2nd run"
    );
}

fn assert_source_prj_archived_in_bundle(model: &AppModel, label: &str) {
    let (bytes, _r) = encode_pioneer_binary_prj(model).expect("encode for archival");
    let mut imported =
        decode_pioneer_binary_prj(&bytes, PRJ_MAX_INFLATE_BYTES).expect("decode for archival");
    // decode_pioneer_binary_prj preserves original raw bytes on model.
    let src = imported
        .source_prj_bytes()
        .expect("source_prj_bytes set by decode");
    assert_eq!(
        src,
        bytes.as_slice(),
        "decoded model must preserve original .prj bytes"
    );

    // Also verify bundle save archives it as source/original.prj.
    let dir = TempDir::new(label);
    let bundle = dir.path().join("interop.sixteen");
    let fs = make_fs();
    fs.save_bundle(&imported, &bundle).expect("save bundle");
    let archived = bundle.join("source").join("original.prj");
    assert!(
        archived.is_file(),
        "source/original.prj must exist in bundle"
    );
    let archived_bytes = fs::read(&archived).expect("read archived original.prj");
    assert_eq!(
        archived_bytes, bytes,
        "archived source/original.prj must match imported bytes"
    );

    // Roundtrip through bundle load keeps source bytes.
    let loaded = AtomicFs::load_bundle(&bundle).expect("load bundle");
    let loaded_src = loaded
        .model
        .source_prj_bytes()
        .expect("loaded model keeps source_prj_bytes");
    assert_eq!(loaded_src, bytes.as_slice());

    // keep imported used to avoid accidental optimizations in debug builds
    imported.set_source_prj_bytes(None);
    assert!(imported.source_prj_bytes().is_none());
}

#[test]
fn interop_golden_basic_project_roundtrip() {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    model.dispatch(Command::SetProjectName("BasicInterop".to_owned()));
    model.dispatch(Command::SetBpmX100(12_345));
    model.dispatch(Command::AdjustKnob {
        col: 5,
        delta: 12,
        fine: false,
    }); // swing
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "Kick".to_owned(),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/kick.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t0,
        volume: 0.9,
    });
    model.dispatch(Command::TrackPan {
        rack: r0,
        track: t0,
        pan: -0.25,
    });
    let mut step = StepData::trigger(110);
    step.pitch = 2;
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        data: step,
    });

    let (bytes, report) = encode_pioneer_binary_prj(&model).expect("encode basic");
    assert_eq!(report.exported_scenes, 16);
    let imported = decode_pioneer_binary_prj(&bytes, PRJ_MAX_INFLATE_BYTES).expect("decode basic");

    assert_eq!(imported.project_name(), "BasicInterop");
    assert_eq!(imported.bpm_x100(), 12_345);
    assert_eq!(imported.swing_pct(), model.swing_pct());
    assert_eq!(imported.launch_mode(), LaunchMode::Exclusive);
    let t = &imported.racks()[0].tracks[0];
    assert_eq!(t.name, "Kick");
    assert_eq!(t.sample_id.as_deref(), Some("samples/kick.wav"));
    assert!((t.volume - 0.9).abs() < 0.02);
    assert!((t.pan - (-0.25)).abs() < 0.02);
    let s = t.patterns[0].as_ref().expect("pattern 0").steps[0];
    assert!(s.active);
    assert_eq!(s.velocity, 110);
    assert_eq!(s.pitch, 2);

    assert_bit_exact_second_roundtrip(&model);
    assert_source_prj_archived_in_bundle(&model, "basic");
}

#[test]
fn interop_golden_full_16track_populated_roundtrip() {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);

    model.dispatch(Command::SetProjectName("Full16".to_owned()));
    model.dispatch(Command::SetBpmX100(14_000));
    model.dispatch(Command::AdjustKnob {
        col: 5,
        delta: 30,
        fine: false,
    });

    for i in 0..16u8 {
        let t = TrackId::from_const(i);
        model.dispatch(Command::SetTrackName {
            rack: r0,
            track: t,
            name: format!("T{i:02}"),
        });
        model.dispatch(Command::SetTrackSample {
            rack: r0,
            track: t,
            sample_id: Some(format!("samples/t{i:02}.wav")),
        });
        model.dispatch(Command::TrackVolume {
            rack: r0,
            track: t,
            volume: 0.5 + (f32::from(i) * 0.02),
        });
        model.dispatch(Command::TrackPan {
            rack: r0,
            track: t,
            pan: -1.0 + (f32::from(i) * (2.0 / 15.0)),
        });
        model.dispatch(Command::TrackSendA {
            rack: r0,
            track: t,
            send_a: f32::from(i) / 20.0,
        });
        model.dispatch(Command::TrackSendB {
            rack: r0,
            track: t,
            send_b: f32::from(15 - i) / 20.0,
        });
        let mut step = StepData::trigger(80 + i);
        step.pitch = (i as i8) - 8;
        step.condition = TrigCondition::Ratio {
            num: 1,
            den: ((i % 4) + 2),
        };
        model.dispatch(Command::SetStepData {
            rack: r0,
            track: t,
            pattern: 0,
            step: i * 2,
            data: step,
        });
    }

    let (bytes, _r) = encode_pioneer_binary_prj(&model).expect("encode full");
    let imported = decode_pioneer_binary_prj(&bytes, PRJ_MAX_INFLATE_BYTES).expect("decode full");

    assert_eq!(imported.project_name(), "Full16");
    assert_eq!(imported.bpm_x100(), 14_000);
    for i in 0..16usize {
        let t = &imported.racks()[0].tracks[i];
        assert_eq!(t.name, format!("T{i:02}"));
        assert_eq!(
            t.sample_id.as_deref(),
            Some(format!("samples/t{i:02}.wav").as_str())
        );
        let expected_vol = 0.5 + (i as f32 * 0.02);
        assert!((t.volume - expected_vol).abs() < 0.03, "track {i} volume");
        let s = t.patterns[0].as_ref().expect("pattern 0").steps[i * 2];
        assert!(s.active, "track {i} step active");
        assert_eq!(s.velocity, 80 + i as u8);
        assert_eq!(s.pitch, (i as i8) - 8);
        assert_eq!(s.condition, TrigCondition::Always);
    }

    assert_bit_exact_second_roundtrip(&model);
    assert_source_prj_archived_in_bundle(&model, "full");
}

#[test]
fn interop_golden_legacy_exclusive_launch_mode() {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    model.dispatch(Command::SetProjectName("LegacyExcl".to_owned()));
    model.dispatch(Command::SetBpmX100(13_333));
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "LegacyKick".to_owned(),
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        data: StepData::trigger(100),
    });

    // Model default is Concurrent; export/import must force Exclusive (Pioneer import contract).
    assert_eq!(model.launch_mode(), LaunchMode::Concurrent);
    let (bytes, _r) = encode_pioneer_binary_prj(&model).expect("encode legacy");
    let imported = decode_pioneer_binary_prj(&bytes, PRJ_MAX_INFLATE_BYTES).expect("decode legacy");
    assert_eq!(imported.launch_mode(), LaunchMode::Exclusive);
    assert!(imported.prophet6().pin133_locked_zero);

    // Even if we persist via bundle, launch mode is a runtime/import semantic preserved by model field;
    // re-exported bytes must remain stable.
    let (bytes2, _r2) = encode_pioneer_binary_prj(&imported).expect("encode2");
    let imported2 = decode_pioneer_binary_prj(&bytes2, PRJ_MAX_INFLATE_BYTES).expect("decode2");
    assert_eq!(imported2.launch_mode(), LaunchMode::Exclusive);
    assert_eq!(imported2.project_name(), "LegacyExcl");
    assert_eq!(imported2.bpm_x100(), 13_333);
    assert_eq!(imported2.racks()[0].tracks[0].name, "LegacyKick");

    assert_bit_exact_second_roundtrip(&model);
    assert_source_prj_archived_in_bundle(&model, "legacy");
}

#[test]
fn interop_golden_lfo_and_adsr_envelope_roundtrip() {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    model.dispatch(Command::SetProjectName("LfoAdsr".to_owned()));
    model.dispatch(Command::SetBpmX100(12_800));
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "Synth".to_owned(),
    });

    let adsr = AdsrConfig {
        attack_ms: 1000.0,
        hold_ms: 500.0,
        decay_ms: 250.0,
        sustain: 1.0,
        release_ms: 2000.0,
        ..AdsrConfig::new()
    };
    model.dispatch(Command::SetTrackAdsr {
        rack: r0,
        track: t0,
        adsr,
    });

    let lfo = LfoConfig {
        shape: LfoShape::Triangle,
        mode: LfoMode::Trigger,
        sync: true,
        rate_hz: 10.0,
        depth: 64.0 / 127.0,
        dest: LfoDest::Cutoff,
        phase_deg: 90,
        ..LfoConfig::new()
    };
    model.dispatch(Command::SetTrackLfo {
        rack: r0,
        track: t0,
        lfo,
    });

    let (bytes, _r) = encode_pioneer_binary_prj(&model).expect("encode lfo/adsr");
    let imported =
        decode_pioneer_binary_prj(&bytes, PRJ_MAX_INFLATE_BYTES).expect("decode lfo/adsr");

    let t = &imported.racks()[0].tracks[0];
    assert!(
        (t.adsr.attack_ms - 1000.0).abs() < 2.0,
        "attack {}",
        t.adsr.attack_ms
    );
    assert!(
        (t.adsr.hold_ms - 500.0).abs() < 2.0,
        "hold {}",
        t.adsr.hold_ms
    );
    assert!(
        (t.adsr.release_ms - 2000.0).abs() < 2.0,
        "release {}",
        t.adsr.release_ms
    );
    assert_eq!(t.lfo.shape, LfoShape::Triangle);
    assert_eq!(t.lfo.mode, LfoMode::Trigger);
    assert!(t.lfo.sync);
    assert!(
        (t.lfo.rate_hz - 10.0).abs() < 0.05,
        "rate {}",
        t.lfo.rate_hz
    );
    assert!(
        (t.lfo.depth - (64.0 / 127.0)).abs() < 0.01,
        "depth {}",
        t.lfo.depth
    );
    assert_eq!(t.lfo.dest, LfoDest::Cutoff);
    // phase quantized through 0..127 MIDI-like encoding in .prj
    let phase_err = (i32::from(t.lfo.phase_deg) - 90).abs();
    assert!(phase_err <= 3, "phase {}", t.lfo.phase_deg);

    assert_bit_exact_second_roundtrip(&model);
    assert_source_prj_archived_in_bundle(&model, "lfo_adsr");
}

#[test]
fn interop_golden_midi_track_and_scale_roundtrip() {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    model.dispatch(Command::SetProjectName("MidiScale".to_owned()));
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "MidiOut".to_owned(),
    });

    let midi = MidiTrackConfig {
        midi_channel: 7,
        bank_msb: Some(12),
        bank_lsb: Some(34),
        program_change: Some(56),
        ..MidiTrackConfig::new(0)
    };
    model.dispatch(Command::SetTrackMidiConfig {
        rack: r0,
        track: t0,
        midi,
    });

    // Scale/chord is a SP16 model field; Pioneer .prj interop does not carry it.
    // We still assert the model field is set before export and that import yields
    // the deterministic default (interop contract) while other fields roundtrip.
    model.dispatch(Command::SetScaleChordConfig(sp16_model::ScaleChordConfig {
        enabled: true,
        root_note: 2,
        scale: sp16_model::ScaleType::Minor,
        chord_mode: sp16_model::ChordMode::Triad,
        octave: 4,
    }));

    let (bytes, _r) = encode_pioneer_binary_prj(&model).expect("encode midi/scale");
    let imported =
        decode_pioneer_binary_prj(&bytes, PRJ_MAX_INFLATE_BYTES).expect("decode midi/scale");

    let t = &imported.racks()[0].tracks[0];
    assert_eq!(t.midi_track.midi_channel, 7);
    assert_eq!(t.midi_track.bank_msb, Some(12));
    assert_eq!(t.midi_track.bank_lsb, Some(34));
    assert_eq!(t.midi_track.program_change, Some(56));
    // Pioneer .prj has no ScaleSetting semantic mapping in our importer; expect default.
    assert_eq!(imported.scale_chord(), &sp16_model::ScaleChordConfig::new());

    assert_bit_exact_second_roundtrip(&model);
    assert_source_prj_archived_in_bundle(&model, "midi_scale");
}

#[test]
fn interop_golden_observed_fx_and_slice_grid_roundtrip() {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    model.dispatch(Command::SetProjectName("FxSlices".to_owned()));
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "Break".to_owned(),
    });

    // Slice grid markers (interop-preserved via SliceData.grids).
    model.dispatch(Command::SetTrackSlices {
        rack: r0,
        track: t0,
        markers: vec![0, 1200, 4800, 9600, 14400],
    });

    // Observed FX slots (interop-preserved for stock descriptors).
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        param_idx: 0,
        value: 0.33,
    });
    model.dispatch(Command::SetFxSlotBypass {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        bypassed: true,
    });

    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::SendA { slot: 0 },
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: FxSlotTarget::SendA { slot: 0 },
        param_idx: 1,
        value: 0.75,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Master { slot: 0 },
        descriptor: FxDescriptorId::STOCK_LIMITER,
    });

    let (bytes, _r) = encode_pioneer_binary_prj(&model).expect("encode fx/slices");
    let imported =
        decode_pioneer_binary_prj(&bytes, PRJ_MAX_INFLATE_BYTES).expect("decode fx/slices");

    let t = &imported.racks()[0].tracks[0];
    assert_eq!(t.slice_markers, vec![0, 1200, 4800, 9600, 14400]);
    let fx0 = t.fx_slots[0];
    assert_eq!(fx0.descriptor, Some(FxDescriptorId::STOCK_FILTER));
    assert!(fx0.bypassed);
    assert!(
        (fx0.params[0] - 0.33).abs() < 0.02,
        "fx param {}",
        fx0.params[0]
    );

    let send_a = imported.global_buses().send_a_fx[0];
    assert_eq!(send_a.descriptor, Some(FxDescriptorId::STOCK_DELAY));
    assert!(
        (send_a.params[1] - 0.75).abs() < 0.02,
        "send fx param {}",
        send_a.params[1]
    );

    let master0 = imported.global_buses().master_fx[0];
    assert_eq!(master0.descriptor, Some(FxDescriptorId::STOCK_LIMITER));

    assert_bit_exact_second_roundtrip(&model);
    assert_source_prj_archived_in_bundle(&model, "fx_slices");
}
