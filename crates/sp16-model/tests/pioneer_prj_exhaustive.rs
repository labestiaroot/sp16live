//! PR #18 — Exhaustive integration suite for `sp16-model` Pioneer `.prj`
//! (`vltrgzip` + JUCE binary `ValueTree` + legacy text) and `.sp16`/`.tpkg`/`.scn`
//! PKWARE ZIP import/export edge cases.

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId};
use sp16_model::{
    clap_descriptor_id, decode_pioneer_binary_prj, decode_pioneer_package_bytes,
    decode_pioneer_sp16_zip_bytes, decode_value_tree, encode_pioneer_binary_prj, encode_value_tree,
    export_pioneer_binary_prj, export_pioneer_prj, export_pioneer_sp16_zip,
    export_pioneer_tpkg_zip, import_pioneer_package, import_pioneer_prj, import_pioneer_prj_into,
    import_pioneer_prj_with_limit, import_pioneer_sp16_zip, looks_like_vltrgzip, read_zip,
    write_zip, zlib_compress, zlib_compress_vltrgzip, AdsrConfig, AppModel, Command,
    FxDescriptorId, FxSlotTarget, LaunchMode, LfoConfig, LfoDest, LfoMode, LfoShape, MidiConfig,
    MidiTrackConfig, ModMatrixSlot, ModSource, OutputRoute, PrjError, Prophet6Owner, StepData,
    StepKind, StretchMode, TrigCondition, ValueTreeLimits, ValueTreeNode, VtVar, ZipEntry,
    ZipLimits, PAT_HEADER_MAGIC, PRJ_HEADER_MAGIC, PRJ_MAX_INFLATE_BYTES, SCN_HEADER_MAGIC,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sp16_prj_exhaustive_{label}_{}_{seq}",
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

fn build_rich_model() -> AppModel {
    let mut model = AppModel::new();
    let r0 = RackId::ZERO;
    let r1 = RackId::from_const(1);
    let t0 = TrackId::ZERO;
    let t1 = TrackId::from_const(1);
    let t2 = TrackId::from_const(2);
    let t3 = TrackId::from_const(3);

    model.dispatch(Command::SetProjectName("ExhaustiveClub".to_owned()));
    model.dispatch(Command::SetBpmX100(29_900));
    model.dispatch(Command::AdjustKnob {
        col: 5,
        delta: 25,
        fine: false,
    });
    model.dispatch(Command::SelectRack(r1));
    model.dispatch(Command::SelectTrack(t2));
    model.dispatch(Command::SetRackName {
        rack: r0,
        name: "DrumsRack".to_owned(),
    });
    model.dispatch(Command::RackVolume {
        rack: r0,
        volume: 0.83,
    });
    model.dispatch(Command::RackMute {
        rack: r0,
        muted: false,
    });
    model.dispatch(Command::RackSolo {
        rack: r0,
        solo: false,
    });
    model.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 3,
    });

    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "Kick808".to_owned(),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/kick.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t0,
        volume: 0.88,
    });
    model.dispatch(Command::TrackPan {
        rack: r0,
        track: t0,
        pan: -0.35,
    });
    model.dispatch(Command::TrackSendA {
        rack: r0,
        track: t0,
        send_a: 0.45,
    });
    model.dispatch(Command::TrackSendB {
        rack: r0,
        track: t0,
        send_b: 0.15,
    });
    model.dispatch(Command::TrackOutputRoute {
        rack: r0,
        track: t0,
        route: OutputRoute::Out78,
    });
    model.dispatch(Command::SetTrackChokeGroup {
        rack: r0,
        track: t0,
        choke_group: 4,
    });
    model.dispatch(Command::SetTrackLoop {
        rack: r0,
        track: t0,
        loop_start: 128,
        loop_end: 4_096,
    });
    model.dispatch(Command::SetTrackReverse {
        rack: r0,
        track: t0,
        reverse: true,
    });
    model.dispatch(Command::SetTrackStretchMode {
        rack: r0,
        track: t0,
        mode: StretchMode::Pvoc,
    });
    model.dispatch(Command::SetTrackStretchRatio {
        rack: r0,
        track: t0,
        ratio: 1.25,
        source_bpm_x100: Some(12_800),
    });
    model.dispatch(Command::SetTrackSidechainSource {
        rack: r0,
        track: t0,
        source: Some((1, 3)),
    });
    model.dispatch(Command::SetTrackSamplerQuality {
        rack: r0,
        track: t0,
        sinc16: true,
    });
    model.dispatch(Command::SetTrackAdsr {
        rack: r0,
        track: t0,
        adsr: AdsrConfig {
            attack_ms: 250.0,
            hold_ms: 50.0,
            decay_ms: 500.0,
            sustain: 0.7,
            release_ms: 300.0,
            curve: 0.4,
            ..AdsrConfig::default()
        },
    });
    model.dispatch(Command::SetTrackLfo {
        rack: r0,
        track: t0,
        lfo: LfoConfig {
            shape: LfoShape::Square,
            mode: LfoMode::Sync,
            sync: true,
            rate_hz: 6.0,
            sync_div: 4,
            depth: 0.6,
            dest: LfoDest::Cutoff,
            phase_deg: 90,
            ..LfoConfig::default()
        },
    });
    model.dispatch(Command::SetTrackModSlot {
        rack: r0,
        track: t0,
        slot: 0,
        mod_slot: ModMatrixSlot {
            source: ModSource::Velocity,
            dest: LfoDest::Volume,
            amount: 0.5,
            enabled: true,
        },
    });
    model.dispatch(Command::SetTrackModSlot {
        rack: r0,
        track: t0,
        slot: 1,
        mod_slot: ModMatrixSlot::empty(),
    });
    let mut midi_cfg = MidiTrackConfig::new(0);
    midi_cfg.is_midi_track = true;
    midi_cfg.midi_channel = 3;
    midi_cfg.bank_msb = Some(1);
    midi_cfg.bank_lsb = Some(2);
    midi_cfg.program_change = Some(4);
    model.dispatch(Command::SetTrackMidiConfig {
        rack: r0,
        track: t0,
        midi: midi_cfg,
    });
    model.dispatch(Command::SetTrackSlices {
        rack: r0,
        track: t0,
        markers: vec![0, 512, 2_048, 4_096],
    });

    // Polymeter + empty pattern length variants.
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t1,
        len: 7,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t2,
        len: 24,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t3,
        len: 64,
    });

    // Pattern 3 (active) steps, p-locks, motion, swing.
    model.dispatch(Command::ToggleStep {
        rack: r0,
        track: t0,
        pattern: 3,
        step: 0,
    });
    let mut step_data = StepData::trigger(112);
    step_data.kind = StepKind::Accent;
    step_data.pitch = 5;
    step_data.micro_offset = 12;
    step_data.ratchet = 2;
    step_data.condition = TrigCondition::Ratio { num: 2, den: 4 };
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 3,
        step: 2,
        data: step_data,
    });
    for (param_idx, value) in [(0u8, 0.25f32), (1, 0.75), (5, 0.5)] {
        model.dispatch(Command::SetStepPLock {
            rack: r0,
            track: t0,
            pattern: 3,
            step: 2,
            param_idx,
            value: Some(value),
        });
    }
    model.dispatch(Command::SetStepCondition {
        rack: r0,
        track: t0,
        pattern: 3,
        step: 0,
        condition: TrigCondition::Fill,
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t0,
        pattern: 3,
        lane: 1,
        step: 4,
        value: 99,
    });
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t0,
        pattern: 3,
        lane: 1,
        enabled: true,
    });
    model.dispatch(Command::SetPatternSwing {
        rack: r0,
        track: t0,
        pattern: 3,
        swing_pct: Some(70),
    });

    // FX across track/rack/send/master slots (Stock + Studio + CLAP + FX3 warning).
    let targets_and_descs: [(FxSlotTarget, FxDescriptorId); 8] = [
        (
            FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            FxDescriptorId::STOCK_FILTER,
        ),
        (
            FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 1,
            },
            FxDescriptorId::STOCK_TAPE_ECHO,
        ),
        (
            FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 2,
            },
            FxDescriptorId::STUDIO_EQ,
        ),
        (
            FxSlotTarget::Rack { rack: r0, slot: 0 },
            FxDescriptorId::STOCK_DELAY,
        ),
        (
            FxSlotTarget::Rack { rack: r0, slot: 1 },
            FxDescriptorId::STUDIO_COMP,
        ),
        (
            FxSlotTarget::SendA { slot: 0 },
            FxDescriptorId::STOCK_REVERB,
        ),
        (
            FxSlotTarget::SendB { slot: 0 },
            FxDescriptorId::STUDIO_REVERB,
        ),
        (
            FxSlotTarget::Master { slot: 0 },
            FxDescriptorId::STOCK_LIMITER,
        ),
    ];
    for (target, desc) in targets_and_descs {
        model.dispatch(Command::AssignFxSlot {
            target,
            descriptor: desc,
        });
    }
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Master { slot: 1 },
        descriptor: clap_descriptor_id("org.sp16.test.master.clap"),
    });
    model.dispatch(Command::SetFxSlotParam {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        param_idx: 1,
        value: 0.625,
    });
    model.dispatch(Command::SetFxSlotBypass {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        bypassed: true,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: FxSlotTarget::Rack { rack: r0, slot: 0 },
        param_idx: 2,
        value: 0.4,
    });

    // Prophet-6 ownership + bypass.
    model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
    model.dispatch(Command::Prophet6SetBypass(false));

    // Arranger scene masks, bars, rack patterns, tempo override.
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerSetSectionBars {
        section: 0,
        bars: 5,
    });
    model.dispatch(Command::ArrangerSetSectionBars {
        section: 1,
        bars: 9,
    });
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r0,
    });
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: RackId::from_const(4),
    });
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 1,
        rack: r1,
    });
    model.dispatch(Command::ArrangerSetRackPattern {
        section: 0,
        rack: r0,
        pattern: 2,
    });
    model.dispatch(Command::ArrangerSetTempoOverride {
        section: 0,
        tempo_override_x100: Some(13_456),
    });

    // MIDI config flags.
    let mut midi = MidiConfig::new();
    midi.din_in = true;
    midi.din_out = true;
    midi.clock_rx = true;
    midi.clock_tx = true;
    midi.transport_rx = true;
    midi.transport_tx = true;
    model.dispatch(Command::SetMidiConfig(midi));
    model
}

#[test]
fn binary_prj_roundtrips_scene_masks_swing_bpm_plocks_slices_fx_and_empty_lengths() {
    let dir = TempDir::new("binary_roundtrip");
    assert!(fs::create_dir_all(dir.path()).is_ok());
    let model = build_rich_model();
    let expected_swing = model.swing_pct();

    // 1. In-memory encode/decode.
    let encoded = encode_pioneer_binary_prj(&model);
    assert!(encoded.is_ok(), "binary encode failed: {encoded:?}");
    if let Ok((bytes, report)) = encoded {
        assert!(bytes.starts_with(b"vltrgzip"));
        assert!(looks_like_vltrgzip(&bytes));
        assert!(report.exported_scenes == 16);
        assert!(report.exported_tracks == 256);
        assert!(report.exported_patterns == 16);
        assert!(report.warnings.iter().any(|w| w.contains("Concurrent")));
        assert!(report.warnings.iter().any(|w| w.contains("Studio FX")));
        assert!(report.warnings.iter().any(|w| w.contains("CLAP")));
        assert!(report.warnings.iter().any(|w| w.contains("FX3")));
        assert!(report.warnings.iter().any(|w| w.contains("polymeter")));
        assert!(report
            .warnings
            .iter()
            .any(|w| w.contains("multi-rack mask")));

        let decoded = decode_pioneer_binary_prj(&bytes, PRJ_MAX_INFLATE_BYTES);
        assert!(decoded.is_ok(), "binary decode failed: {decoded:?}");
        if let Ok(m) = decoded {
            assert_eq!(m.launch_mode(), LaunchMode::Exclusive);
            assert_eq!(m.project_name(), "ExhaustiveClub");
            assert_eq!(m.bpm_x100(), 29_900);
            assert_eq!(m.swing_pct(), expected_swing);
            assert_eq!(m.prophet6().owner, Prophet6Owner::Master);
            assert!(!m.prophet6().bypassed);
            assert!(m.source_prj_bytes().is_some());
            assert_eq!(m.rack(RackId::ZERO).name, "DrumsRack");
            assert!(m.rack(RackId::ZERO).volume > 0.8);
            assert_eq!(m.rack(RackId::ZERO).active_pattern, 3);

            // Arranger sections + masks + tempo override.
            assert_eq!(m.arranger().sections.len(), 2);
            let sec0 = &m.arranger().sections[0];
            assert_eq!(sec0.bars, 5);
            assert_eq!(sec0.tempo_override_x100, Some(13_456));
            assert_eq!(sec0.rack_pattern(RackId::ZERO), 2);
            assert_eq!(m.arranger().sections[1].bars, 9);

            // Track 0 rich fields.
            let trk = m.track(RackId::ZERO, TrackId::ZERO);
            assert_eq!(trk.name, "Kick808");
            assert_eq!(trk.sample_id.as_deref(), Some("samples/kick.wav"));
            assert_eq!(trk.output_route, OutputRoute::Out78);
            assert_eq!(trk.choke_group, 4);
            assert_eq!(trk.loop_start, 128);
            assert_eq!(trk.loop_end, 4_096);
            assert!(trk.reverse);
            assert_eq!(trk.stretch_mode, StretchMode::Pvoc);
            assert_eq!(trk.slice_markers, vec![0, 512, 2_048, 4_096]);
            assert!(trk.midi_track.is_midi_track);
            assert_eq!(trk.midi_track.midi_channel, 3);
            assert_eq!(trk.midi_track.bank_msb, Some(1));
            assert_eq!(trk.midi_track.bank_lsb, Some(2));
            assert_eq!(trk.midi_track.program_change, Some(4));
            assert!((trk.adsr.attack_ms - 250.0).abs() < 1.0);
            assert!((trk.adsr.release_ms - 300.0).abs() < 5.0);
            assert_eq!(trk.lfo.dest, LfoDest::Cutoff);
            assert_eq!(trk.lfo.shape, LfoShape::Square);
            assert_eq!(trk.lfo.mode, LfoMode::Trigger);
            assert!((trk.lfo.depth - 0.6).abs() < 0.02);
            assert_eq!(
                trk.fx_slots[0].descriptor,
                Some(FxDescriptorId::STOCK_FILTER)
            );
            assert!((trk.fx_slots[0].params[1] - 0.625).abs() < 1e-3);
            assert!(trk.fx_slots[0].bypassed);
            assert_eq!(
                trk.fx_slots[1].descriptor,
                Some(FxDescriptorId::STOCK_TAPE_ECHO)
            );
            assert!(trk.fx_slots[1].tape_mode);
            assert!(trk.fx_slots[2].is_empty());

            // Pattern 3 step/p-lock preservation.
            let pat = trk.pattern_or_default(3);
            assert!(pat.steps[0].active);
            assert_eq!(pat.steps[0].condition, TrigCondition::Always);
            let st2 = pat.steps[2];
            assert!(st2.active);
            assert_eq!(st2.kind, StepKind::Accent);
            assert_eq!(st2.velocity, 112);
            assert_eq!(st2.pitch, 5);
            assert_eq!(st2.micro_offset, 12);
            assert_eq!(st2.ratchet, 2);
            assert!(st2.p_locks[0].is_some_and(|v| (v - 0.25).abs() < 1e-3));
            assert!(st2.p_locks[1].is_some_and(|v| (v - 0.75).abs() < 1e-3));
            assert!(st2.p_locks[5].is_some_and(|v| (v - 0.5).abs() < 1e-3));

            // Send-A / Master FX preservation (stock `.prj` has no per-rack FX node).
            assert_eq!(
                m.global_buses().send_a_fx[0].descriptor,
                Some(FxDescriptorId::STOCK_REVERB)
            );
            assert_eq!(
                m.global_buses().master_fx[0].descriptor,
                Some(FxDescriptorId::STOCK_LIMITER)
            );
        }

        // 2. Export to `.prj` file and auto-detect import via `import_pioneer_prj`.
        let prj_path = dir.path().join("exhaustive.prj");
        let rep = export_pioneer_binary_prj(&model, &prj_path);
        assert!(rep.is_ok(), "export_pioneer_binary_prj failed: {rep:?}");
        let raw = fs::read(&prj_path);
        assert!(raw.is_ok());
        if let Ok(raw_bytes) = raw {
            // Raw RFC 1950 zlib container (without `vltrgzip` magic) also auto-detects.
            let inflated = sp16_model::zlib_decompress_vltrgzip(&raw_bytes, PRJ_MAX_INFLATE_BYTES);
            assert!(inflated.is_ok(), "inflate failed: {inflated:?}");
            if let Ok(vt_bytes) = inflated {
                let recompressed = zlib_compress(&vt_bytes);
                let from_raw_zlib = decode_pioneer_binary_prj(&recompressed, PRJ_MAX_INFLATE_BYTES);
                assert!(from_raw_zlib.is_ok());
                if let Ok(m) = from_raw_zlib {
                    assert_eq!(m.project_name(), "ExhaustiveClub");
                    assert_eq!(m.bpm_x100(), 29_900);
                }
                let from_raw_vt = decode_pioneer_binary_prj(&vt_bytes, PRJ_MAX_INFLATE_BYTES);
                assert!(from_raw_vt.is_ok());
                if let Ok(m) = from_raw_vt {
                    assert_eq!(m.launch_mode(), LaunchMode::Exclusive);
                }

                // 3. Empty pattern with custom non-stock length + TrackMutes/TrackSolos + swing.
                let tree = decode_value_tree(&vt_bytes, ValueTreeLimits::default());
                assert!(tree.is_ok());
                if let Ok(mut root) = tree {
                    assert_eq!(root.tag, "ProjectData");
                    if let Some(scene1) = root.children.iter_mut().find(|c| c.tag == "SceneData1") {
                        if let Some(p0) =
                            scene1.children.iter_mut().find(|c| c.tag == "PatternData0")
                        {
                            p0.props.retain(|(k, _)| k != "Steps");
                            p0.set_prop("Length", VtVar::Int(24));
                            p0.set_prop("Swing", VtVar::Int(61));
                            let mutes: Vec<VtVar> = (0..16).map(|_| VtVar::Bool(true)).collect();
                            p0.set_prop("TrackMutes", VtVar::Array(mutes));
                        }
                        scene1.set_prop("patternIndex", VtVar::Int(0));
                    }
                    let mutated = encode_value_tree(&root);
                    assert!(mutated.is_ok());
                    if let Ok(vt2) = mutated {
                        let repacked = zlib_compress_vltrgzip(&vt2);
                        let decoded_mut =
                            decode_pioneer_binary_prj(&repacked, PRJ_MAX_INFLATE_BYTES);
                        assert!(
                            decoded_mut.is_ok(),
                            "mutated decode failed: {decoded_mut:?}"
                        );
                        if let Ok(m2) = decoded_mut {
                            let rack1 = m2.rack(RackId::from_const(1));
                            assert_eq!(rack1.active_pattern, 0);
                            for track in &rack1.tracks {
                                assert_eq!(track.pattern_length, 24);
                                let pat = track.pattern_or_default(0);
                                assert_eq!(pat.length, 24);
                                assert_eq!(pat.swing_pct, Some(61));
                                assert_eq!(pat.active_step_count(), 0);
                                assert!(track.mute);
                            }
                        }
                    }
                }
            }
        }
        let imported = import_pioneer_prj(&prj_path);
        assert!(imported.is_ok(), "auto import failed: {imported:?}");
        if let Ok(m) = imported {
            assert_eq!(m.project_name(), "ExhaustiveClub");
            assert!(m.source_prj_bytes().is_some());
        }
    }
}

#[test]
fn value_tree_codec_covers_all_var_types_limits_trailing_and_truncation() {
    let mut root = ValueTreeNode::new("Root");
    root.set_prop("void", VtVar::Void);
    root.set_prop("i32", VtVar::Int(-42));
    root.set_prop("i64", VtVar::Int64(-9_000_000_000));
    root.set_prop("btrue", VtVar::Bool(true));
    root.set_prop("bfalse", VtVar::Bool(false));
    root.set_prop("dbl", VtVar::Double(3.25));
    root.set_prop("nan_dbl", VtVar::Double(f64::NAN));
    root.set_prop("text", VtVar::String("hello".to_owned()));
    root.set_prop("bytes", VtVar::Binary(vec![1, 2, 3, 4]));
    root.set_prop(
        "arr",
        VtVar::Array(vec![
            VtVar::Int(1),
            VtVar::String("2".to_owned()),
            VtVar::Bool(true),
            VtVar::Double(1.5),
            VtVar::Int64(3),
            VtVar::Array(vec![VtVar::Void, VtVar::Binary(vec![9])]),
        ]),
    );
    let mut child = ValueTreeNode::new("Child");
    child.set_prop("k", VtVar::Int(7));
    root.add_child(child);

    let encoded = encode_value_tree(&root);
    assert!(encoded.is_ok());
    if let Ok(bytes) = encoded {
        let decoded = decode_value_tree(&bytes, ValueTreeLimits::default());
        assert!(decoded.is_ok(), "decode failed: {decoded:?}");
        if let Ok(node) = decoded {
            assert_eq!(node.tag, "Root");
            assert!(node.prop("void").is_some());
            assert_eq!(node.prop("i32").and_then(VtVar::as_i64), Some(-42));
            assert_eq!(
                node.prop("i64").and_then(VtVar::as_i64),
                Some(-9_000_000_000)
            );
            assert_eq!(node.prop("btrue").and_then(VtVar::as_bool), Some(true));
            assert_eq!(node.prop("bfalse").and_then(VtVar::as_bool), Some(false));
            assert_eq!(node.prop("dbl").and_then(VtVar::as_f64), Some(3.25));
            assert_eq!(node.prop("nan_dbl").and_then(VtVar::as_f64), Some(0.0));
            assert_eq!(node.prop("text").and_then(VtVar::as_str), Some("hello"));
            assert_eq!(
                node.prop("bytes").and_then(VtVar::as_binary),
                Some(&[1u8, 2, 3, 4][..])
            );
            let arr = node.prop("arr").and_then(VtVar::as_array);
            assert!(arr.is_some());
            if let Some(items) = arr {
                assert_eq!(items.len(), 6);
                assert_eq!(items[0].as_i64(), Some(1));
                assert_eq!(items[1].as_i64(), Some(2));
                assert_eq!(items[1].as_f64(), Some(2.0));
                assert_eq!(items[2].as_bool(), Some(true));
                assert_eq!(items[3].as_i64(), Some(2));
                assert_eq!(items[4].as_f64(), Some(3.0));
                assert!(items[5].as_array().is_some());
                assert!(items[0].as_str().is_none());
                assert_eq!(items[0].as_bool(), Some(true));
                assert!(items[0].as_binary().is_none());
                assert!(items[0].as_array().is_none());
            }
            assert!(node.child("Child").is_some());
            assert!(node.child("Missing").is_none());
            assert!(node.prop("missing").is_none());
        }

        // Trailing bytes rejected.
        let mut trailing = bytes.clone();
        trailing.push(0xAA);
        assert!(matches!(
            decode_value_tree(&trailing, ValueTreeLimits::default()),
            Err(PrjError::InvalidValueTree(_))
        ));

        // Truncated stream rejected.
        let mut truncated = bytes.clone();
        truncated.truncate(bytes.len().saturating_sub(3));
        assert!(matches!(
            decode_value_tree(&truncated, ValueTreeLimits::default()),
            Err(PrjError::InvalidValueTree(_))
        ));

        // Tight caps reject cleanly at every ceiling.
        let tight_string = ValueTreeLimits {
            max_string_bytes: 2,
            ..ValueTreeLimits::default()
        };
        assert!(matches!(
            decode_value_tree(&bytes, tight_string),
            Err(PrjError::InvalidValueTree(_))
        ));
        let tight_props = ValueTreeLimits {
            max_props_per_node: 2,
            ..ValueTreeLimits::default()
        };
        assert!(matches!(
            decode_value_tree(&bytes, tight_props),
            Err(PrjError::InvalidValueTree(_))
        ));
        let tight_vars = ValueTreeLimits {
            max_total_vars: 3,
            ..ValueTreeLimits::default()
        };
        assert!(matches!(
            decode_value_tree(&bytes, tight_vars),
            Err(PrjError::InvalidValueTree(_))
        ));
        let tight_bin = ValueTreeLimits {
            max_binary_bytes: 2,
            ..ValueTreeLimits::default()
        };
        assert!(matches!(
            decode_value_tree(&bytes, tight_bin),
            Err(PrjError::InvalidValueTree(_))
        ));
    }

    // Deep variant nesting rejected by both encoder and decoder limits.
    let mut deep_val = VtVar::Int(1);
    for _ in 0..70 {
        deep_val = VtVar::Array(vec![deep_val]);
    }
    let mut deep_node = ValueTreeNode::new("Deep");
    deep_node.set_prop("v", deep_val);
    assert!(matches!(
        encode_value_tree(&deep_node),
        Err(PrjError::InvalidValueTree(_))
    ));

    // Many children rejected by tight `max_children`.
    let mut wide = ValueTreeNode::new("Wide");
    for i in 0..8 {
        wide.add_child(ValueTreeNode::new(format!("C{i}")));
    }
    let wide_bytes = encode_value_tree(&wide);
    assert!(wide_bytes.is_ok());
    if let Ok(bytes) = wide_bytes {
        let tight_children = ValueTreeLimits {
            max_children: 3,
            ..ValueTreeLimits::default()
        };
        assert!(matches!(
            decode_value_tree(&bytes, tight_children),
            Err(PrjError::InvalidValueTree(_))
        ));
        let tight_nodes = ValueTreeLimits {
            max_total_nodes: 4,
            ..ValueTreeLimits::default()
        };
        assert!(matches!(
            decode_value_tree(&bytes, tight_nodes),
            Err(PrjError::InvalidValueTree(_))
        ));
    }

    // Malformed header bytes (negative child count / bad var lengths / invalid UTF-8 tag).
    let mut neg_children = Vec::new();
    neg_children.extend_from_slice(b"Root\0");
    neg_children.push(0x00); // 0 props
    neg_children.push(0x81); // negative count -1
    assert!(matches!(
        decode_value_tree(&neg_children, ValueTreeLimits::default()),
        Err(PrjError::InvalidValueTree(_))
    ));
}

fn build_raw_zip(entries: &[(&str, &[u8], u16, u32)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data, version_made_by, ext_attr) in entries {
        let local_off = out.len() as u32;
        let crc = sp16_model::crc32_ieee(data);
        let name_b = name.as_bytes();
        // Local file header.
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_b);
        out.extend_from_slice(data);
        // Central directory header.
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&version_made_by.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&ext_attr.to_le_bytes());
        central.extend_from_slice(&local_off.to_le_bytes());
        central.extend_from_slice(name_b);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn sp16_zip_and_tpkg_export_import_cover_samples_sidecars_scene_pkg_and_archives() {
    let dir = TempDir::new("sp16_zip");
    let samples_root = dir.path().join("samples");
    let nested = samples_root.join("nested");
    assert!(fs::create_dir_all(&nested).is_ok());

    let kick_wav = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00KICK".to_vec();
    let snare_wav = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00SNARE".to_vec();
    let hat_aiff = b"FORM\x00\x00\x00\x18AIFFHAT".to_vec();
    let pad_flac = b"fLaC\x00\x00\x00\x22PAD".to_vec();
    assert!(fs::write(samples_root.join("kick.wav"), &kick_wav).is_ok());
    // Duplicate bare name exercises `unique_bare_name` in `.tpkg` export.
    assert!(fs::write(nested.join("hat.wav"), &snare_wav).is_ok());
    assert!(fs::write(nested.join("kick.wav"), &snare_wav).is_ok());
    assert!(fs::write(samples_root.join("hat.aiff"), &hat_aiff).is_ok());
    assert!(fs::write(samples_root.join("pad.flac"), &pad_flac).is_ok());

    let mut model = AppModel::new();
    model.dispatch(Command::SetProjectName("ZipTour".to_owned()));
    model.dispatch(Command::SetBpmX100(12_600));
    model.dispatch(Command::SetTrackSample {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        sample_id: Some("samples/kick.wav".to_owned()),
    });
    model.dispatch(Command::SetTrackSample {
        rack: RackId::ZERO,
        track: TrackId::from_const(1),
        sample_id: Some("samples/nested/hat.wav".to_owned()),
    });
    model.dispatch(Command::SetTrackSample {
        rack: RackId::ZERO,
        track: TrackId::from_const(2),
        sample_id: Some("samples/hat.aiff".to_owned()),
    });
    model.dispatch(Command::SetTrackSample {
        rack: RackId::ZERO,
        track: TrackId::from_const(3),
        sample_id: Some("samples/pad.flac".to_owned()),
    });
    model.dispatch(Command::SetTrackSample {
        rack: RackId::ZERO,
        track: TrackId::from_const(4),
        sample_id: Some("samples/missing.wav".to_owned()),
    });
    model.dispatch(Command::SetTrackSample {
        rack: RackId::ZERO,
        track: TrackId::from_const(5),
        sample_id: Some("samples/nested/kick.wav".to_owned()),
    });

    // 1. `.sp16` export with samples root -> import_pioneer_package extracts samples.
    let sp16_path = dir.path().join("tour.sp16");
    let zip_rep = export_pioneer_sp16_zip(&model, &sp16_path, Some(dir.path()));
    assert!(zip_rep.is_ok(), "sp16 export failed: {zip_rep:?}");
    let imported_pkg = import_pioneer_package(&sp16_path, PRJ_MAX_INFLATE_BYTES);
    assert!(imported_pkg.is_ok(), "sp16 import failed: {imported_pkg:?}");
    if let Ok(rep) = imported_pkg {
        assert!(!rep.is_scene_package);
        assert_eq!(rep.project_entry_name.as_deref(), Some("project.prj"));
        assert!(!rep.extracted_samples.is_empty());
        assert!(rep
            .extracted_samples
            .iter()
            .any(|(n, b)| n == "samples/kick.wav" && b == &kick_wav));
        assert!(rep
            .extracted_samples
            .iter()
            .any(|(n, b)| n == "samples/nested/hat.wav" && b == &snare_wav));
        assert_eq!(rep.model.project_name(), "ZipTour");
        assert_eq!(rep.model.bpm_x100(), 12_600);
        assert_eq!(rep.model.launch_mode(), LaunchMode::Exclusive);
    }
    let imported_zip = import_pioneer_sp16_zip(&sp16_path, PRJ_MAX_INFLATE_BYTES);
    assert!(imported_zip.is_ok());
    if let Ok(m) = imported_zip {
        assert_eq!(m.project_name(), "ZipTour");
    }
    let raw_sp16 = fs::read(&sp16_path);
    assert!(raw_sp16.is_ok());
    if let Ok(raw) = raw_sp16 {
        let from_bytes = decode_pioneer_sp16_zip_bytes(&raw, PRJ_MAX_INFLATE_BYTES);
        assert!(from_bytes.is_ok());

        // Corrupt / truncated archive paths.
        assert!(matches!(
            decode_pioneer_package_bytes(b"short", PRJ_MAX_INFLATE_BYTES),
            Err(PrjError::Compression(_))
        ));
        let mut truncated = raw.clone();
        truncated.truncate(raw.len() / 2);
        assert!(matches!(
            decode_pioneer_package_bytes(&truncated, PRJ_MAX_INFLATE_BYTES),
            Err(PrjError::Compression(_))
        ));
        let mut crc_flipped = raw.clone();
        if let Some(last) = crc_flipped.last_mut() {
            *last ^= 0xFF;
        }
        assert!(matches!(
            decode_pioneer_package_bytes(&crc_flipped, PRJ_MAX_INFLATE_BYTES),
            Err(PrjError::Compression(_))
        ));
        // Tight inflate cap.
        assert!(matches!(
            import_pioneer_package(&sp16_path, 16),
            Err(PrjError::InflateCapExceeded { .. })
        ));
        assert!(matches!(
            decode_pioneer_package_bytes(&raw, 16),
            Err(PrjError::InflateCapExceeded { .. })
        ));
        // Entry count limit via read_zip directly.
        let read_ok = read_zip(
            &raw,
            ZipLimits {
                max_entries: 1,
                max_total_uncompressed: PRJ_MAX_INFLATE_BYTES,
            },
        );
        assert!(read_ok.is_err());
    }

    // 2. `.tpkg` / `.scn` scene package with uid.spid and flat sample URLs.
    let scn_path = dir.path().join("Scene01.scn");
    let scn_rep = export_pioneer_tpkg_zip(&model, &scn_path, Some(dir.path()), Some(0));
    assert!(scn_rep.is_ok(), "tpkg export failed: {scn_rep:?}");
    let imported_scn = import_pioneer_package(&scn_path, PRJ_MAX_INFLATE_BYTES);
    assert!(imported_scn.is_ok());
    if let Ok(rep) = imported_scn {
        assert!(rep.is_scene_package);
        assert_eq!(rep.project_entry_name.as_deref(), Some("ZipTour.prj"));
        assert!(rep.warnings.iter().any(|w| w.contains("uid.spid")));
        assert!(rep.extracted_samples.len() >= 4);
        // Duplicate bare names are disambiguated rather than clobbered.
        let names: Vec<&str> = rep
            .extracted_samples
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        assert!(names.contains(&"kick.wav"));
        assert!(names.iter().filter(|n| n.starts_with("kick")).count() >= 2);
        assert!(names.contains(&"hat.aiff"));
        assert!(names.contains(&"pad.flac"));
        assert!(names.iter().filter(|n| n.contains("hat")).count() >= 2);
    }
    // Invalid scene index rejected; full multi-scene tpkg also works.
    assert_eq!(
        export_pioneer_tpkg_zip(&model, &dir.path().join("bad.scn"), None, Some(16)).err(),
        Some(PrjError::InvalidHeader)
    );
    let full_tpkg = dir.path().join("tour.tpkg");
    let full_rep = export_pioneer_tpkg_zip(&model, &full_tpkg, None, None);
    assert!(full_rep.is_ok());

    // 3. Crafted ZIPs: `.dat` sidecar, legacy text `.prj`, uid.spid variances, missing prj.
    let prj_bytes_res = encode_pioneer_binary_prj(&model);
    assert!(prj_bytes_res.is_ok());
    if let Ok((prj_bytes, _)) = prj_bytes_res {
        let zip_bytes = write_zip(&[
            ZipEntry {
                name: "project.prj".to_owned(),
                data: prj_bytes.clone(),
            },
            ZipEntry {
                name: "notes.dat".to_owned(),
                data: b"sidecar".to_vec(),
            },
            ZipEntry {
                name: "one.wav".to_owned(),
                data: kick_wav.clone(),
            },
        ]);
        assert!(zip_bytes.is_ok());
        if let Ok(zb) = zip_bytes {
            let decoded = decode_pioneer_package_bytes(&zb, PRJ_MAX_INFLATE_BYTES);
            assert!(decoded.is_ok(), "sidecar zip failed: {decoded:?}");
            if let Ok(rep) = decoded {
                assert_eq!(rep.extracted_samples.len(), 1);
                assert_eq!(rep.extracted_sidecars.len(), 1);
                assert_eq!(rep.extracted_sidecars[0].0, "notes.dat");
                assert_eq!(rep.extracted_sidecars[0].1, b"sidecar");
            }
        }

        // uid.spid with wrong root tag rejected.
        let bad_spid_tree = encode_value_tree(&ValueTreeNode::new("WrongTag"));
        assert!(bad_spid_tree.is_ok());
        if let Ok(spid_vt) = bad_spid_tree {
            let bad_zip = write_zip(&[
                ZipEntry {
                    name: "project.prj".to_owned(),
                    data: prj_bytes.clone(),
                },
                ZipEntry {
                    name: "uid.spid".to_owned(),
                    data: zlib_compress_vltrgzip(&spid_vt),
                },
            ]);
            assert!(bad_zip.is_ok());
            if let Ok(zb) = bad_zip {
                assert!(matches!(
                    decode_pioneer_package_bytes(&zb, PRJ_MAX_INFLATE_BYTES),
                    Err(PrjError::InvalidValueTree(_))
                ));
            }
        }

        // Valid uid.spid as vltrgzip, raw zlib, and raw ValueTree.
        let spid_vt_res = encode_value_tree(&ValueTreeNode::new("ScenePackId"));
        assert!(spid_vt_res.is_ok());
        if let Ok(spid_vt) = spid_vt_res {
            let variants = [
                zlib_compress_vltrgzip(&spid_vt),
                zlib_compress(&spid_vt),
                spid_vt,
            ];
            for spid_data in variants {
                let zb = write_zip(&[
                    ZipEntry {
                        name: "project.prj".to_owned(),
                        data: prj_bytes.clone(),
                    },
                    ZipEntry {
                        name: "uid.spid".to_owned(),
                        data: spid_data,
                    },
                ]);
                assert!(zb.is_ok());
                if let Ok(bytes) = zb {
                    let decoded = decode_pioneer_package_bytes(&bytes, PRJ_MAX_INFLATE_BYTES);
                    assert!(decoded.is_ok(), "spid variant failed: {decoded:?}");
                    if let Ok(rep) = decoded {
                        assert!(rep.is_scene_package);
                    }
                }
            }
        }

        // Legacy text project.prj inside a ZIP.
        let legacy_text = format!(
            "{PRJ_HEADER_MAGIC}\nname=LegacyZip\nbpm_x100=12400\nswing_pct=55\nmaster_volume=0.9\n"
        );
        let legacy_zip = write_zip(&[ZipEntry {
            name: "project.prj".to_owned(),
            data: legacy_text.into_bytes(),
        }]);
        assert!(legacy_zip.is_ok());
        if let Ok(zb) = legacy_zip {
            let decoded = decode_pioneer_package_bytes(&zb, PRJ_MAX_INFLATE_BYTES);
            assert!(decoded.is_ok());
            if let Ok(rep) = decoded {
                assert_eq!(rep.model.project_name(), "LegacyZip");
                assert_eq!(rep.model.bpm_x100(), 12_400);
                assert_eq!(rep.model.swing_pct(), 55);
            }
        }

        // Missing `.prj` entry -> InvalidHeader.
        let no_prj = write_zip(&[ZipEntry {
            name: "readme.txt".to_owned(),
            data: b"hi".to_vec(),
        }]);
        assert!(no_prj.is_ok());
        if let Ok(zb) = no_prj {
            assert_eq!(
                decode_pioneer_package_bytes(&zb, PRJ_MAX_INFLATE_BYTES).err(),
                Some(PrjError::InvalidHeader)
            );
        }
    }

    // 4. ZIP writer rejects unsafe traversal, duplicate and symlink entries.
    for bad_name in [
        "../evil.prj",
        "/abs.prj",
        "a\\b.prj",
        "a//b.prj",
        "a:b.prj",
        "",
    ] {
        let res = write_zip(&[ZipEntry {
            name: bad_name.to_owned(),
            data: vec![1],
        }]);
        assert!(
            res.is_err(),
            "unsafe zip name '{bad_name}' must be rejected"
        );
    }
    let dup = write_zip(&[
        ZipEntry {
            name: "project.prj".to_owned(),
            data: vec![1],
        },
        ZipEntry {
            name: "PROJECT.PRJ".to_owned(),
            data: vec![2],
        },
    ]);
    assert!(dup.is_err());

    // 5. Raw crafted ZIP: path traversal and Unix symlink entries -> PathTraversal.
    if let Ok((prj_bytes, _)) = encode_pioneer_binary_prj(&model) {
        let evil_zip = build_raw_zip(&[
            ("project.prj", &prj_bytes, 20, 0),
            ("../escape.txt", b"x", 20, 0),
        ]);
        assert_eq!(
            decode_pioneer_package_bytes(&evil_zip, PRJ_MAX_INFLATE_BYTES).err(),
            Some(PrjError::PathTraversal)
        );
        let symlink_mode = 0o120777u32 << 16;
        let symlink_zip = build_raw_zip(&[
            ("project.prj", &prj_bytes, 20, 0),
            ("link.wav", b"x", (3u16 << 8) | 20, symlink_mode),
        ]);
        assert_eq!(
            decode_pioneer_package_bytes(&symlink_zip, PRJ_MAX_INFLATE_BYTES).err(),
            Some(PrjError::PathTraversal)
        );
    }
}

#[test]
fn legacy_text_export_import_edge_cases_path_traversal_and_stage_lock() {
    let dir = TempDir::new("legacy_text");
    let samples_root = dir.path().join("samples");
    assert!(fs::create_dir_all(&samples_root).is_ok());
    assert!(fs::write(samples_root.join("kick.wav"), b"RIFF-data").is_ok());
    let out = dir.path().join("project_out");
    let model = build_rich_model();
    let report = export_pioneer_prj(&model, &out);
    assert!(report.is_ok(), "legacy export failed: {report:?}");
    if let Ok(rep) = report {
        assert_eq!(rep.exported_scenes, 16);
        assert_eq!(rep.exported_tracks, 256);
        assert_eq!(rep.exported_patterns, 16);
        assert!(!rep.format_text().is_empty());
    }
    for name in [
        "project.prj",
        "project.bin.prj",
        "scene_01.scn",
        "scene_16.scn",
        "pattern_01.pat",
        "pattern_16.pat",
        "compat_report.txt",
    ] {
        assert!(out.join(name).is_file(), "missing exported file {name}");
    }
    let imported = import_pioneer_prj(&out);
    assert!(imported.is_ok(), "legacy import failed: {imported:?}");
    if let Ok(m) = imported {
        assert_eq!(m.launch_mode(), LaunchMode::Exclusive);
        assert_eq!(m.project_name(), "ExhaustiveClub");
        assert_eq!(m.bpm_x100(), 29_900);
        assert_eq!(
            m.track(RackId::ZERO, TrackId::ZERO).sample_id.as_deref(),
            Some("samples/kick.wav")
        );
        assert_eq!(
            m.track(RackId::ZERO, TrackId::ZERO).output_route,
            OutputRoute::Out78
        );
        assert_eq!(
            m.track(RackId::ZERO, TrackId::ZERO).fx_slots[0].descriptor,
            Some(FxDescriptorId::STOCK_FILTER)
        );
        // Stock text export rounds polymeter 7 -> 16 / 24 -> 32.
        assert_eq!(
            m.track(RackId::ZERO, TrackId::from_const(1)).pattern_length,
            16
        );
        assert_eq!(
            m.track(RackId::ZERO, TrackId::from_const(2)).pattern_length,
            32
        );
        // Pattern text file sets active pattern / lengths for scene.
        assert_eq!(m.rack(RackId::ZERO).active_pattern, 3);
    }

    // Hand-crafted legacy text edge branches (comments, bad numeric lines, true/1 flags,
    // invalid track ids, sample paths, fx1/fx2 variants).
    let edge = dir.path().join("edge");
    assert!(fs::create_dir_all(edge.join("samples")).is_ok());
    let prj_text = format!(
        "{PRJ_HEADER_MAGIC}\n\
         # comment line\n\
         no_equals_line\n\
         name=EdgeProject\n\
         bpm_x100=11500\n\
         swing_pct=200\n\
         focused_scene=16\n\
         selected_track=15\n\
         master_volume=1.5\n"
    );
    assert!(fs::write(edge.join("project.prj"), prj_text).is_ok());
    let scn_text = format!(
        "{SCN_HEADER_MAGIC}\n\
         # scene comment\n\
         broken line\n\
         name=SceneEdge\n\
         volume=3.0\n\
         mute=true\n\
         solo=1\n\
         active_pattern=99\n\
         track.00.name=ignored\n\
         track.17.name=ignored\n\
         track.01.name=TrackOne\n\
         track.01.sample=\n\
         track.01.volume=0.5\n\
         track.01.pan=-0.25\n\
         track.01.send_a=0.4\n\
         track.01.send_b=0.6\n\
         track.01.mute=1\n\
         track.01.solo=true\n\
         track.01.choke_group=200\n\
         track.01.pattern_length=200\n\
         track.01.output_route=out34\n\
         track.01.output_route=unknown_route\n\
         track.01.fx1=1:1:0.1,0.2,0.3,0.4,0.5,0.6\n\
         track.01.fx2=9999:0:0.5\n\
         track.02.sample=samples/ok.wav\n\
         track.02.fx1=garbage\n\
         track.02.fx2=2:true:notfloat\n\
         track.03.name=BadNumber\n\
         track.03.volume=notfloat\n\
         track.03.choke_group=notnum\n\
         track.03.fx1=1:0\n\
         track.03.unknown_field=whatever\n\
         track.bad.name=ignored\n\
         track.16.name=Sixteen\n"
    );
    assert!(fs::write(edge.join("scene_01.scn"), scn_text).is_ok());
    let pat_text = format!(
        "{PAT_HEADER_MAGIC}\n\
         # pattern comment\n\
         broken\n\
         scene=99\n\
         scene=1\n\
         pattern=200\n\
         track.00.length=16\n\
         track.17.length=32\n\
         track.02.length=48\n\
         track.bad.length=16\n\
         track.03.notlength=16\n"
    );
    assert!(fs::write(edge.join("pattern_01.pat"), pat_text).is_ok());
    let edge_imported = import_pioneer_prj(&edge);
    assert!(
        edge_imported.is_ok(),
        "edge import failed: {edge_imported:?}"
    );
    if let Ok(m) = edge_imported {
        assert_eq!(m.project_name(), "EdgeProject");
        assert_eq!(m.bpm_x100(), 11_500);
        assert_eq!(m.swing_pct(), 75);
        assert_eq!(m.focus().focused_rack, RackId::from_const(15));
        assert_eq!(m.focus().selected_track, TrackId::from_const(14));
        assert!((m.global_buses().master_volume - 1.5).abs() < 1e-3);
        let rack = m.rack(RackId::ZERO);
        assert_eq!(rack.name, "SceneEdge");
        assert!(rack.mute);
        assert!(rack.solo);
        assert_eq!(rack.active_pattern, 15);
        let t1 = &rack.tracks[0];
        assert_eq!(t1.name, "TrackOne");
        assert!(t1.sample_id.is_none());
        assert!((t1.send_a - 0.4).abs() < 1e-3);
        assert!((t1.send_b - 0.6).abs() < 1e-3);
        assert!(t1.mute && t1.solo);
        assert_eq!(t1.choke_group, 8);
        assert_eq!(t1.pattern_length, 64);
        assert_eq!(t1.output_route, OutputRoute::Out34);
        assert_eq!(
            t1.fx_slots[0].descriptor,
            Some(FxDescriptorId::STOCK_FILTER)
        );
        assert!(t1.fx_slots[0].bypassed);
        assert!((t1.fx_slots[0].params[0] - 0.1).abs() < 1e-3);
        // Non-stock FX id ignored for fx2.
        assert!(t1.fx_slots[1].is_empty());
        let t2 = &rack.tracks[1];
        assert_eq!(t2.sample_id.as_deref(), Some("samples/ok.wav"));
        assert!(t2.fx_slots[0].is_empty());
        assert_eq!(t2.fx_slots[1].descriptor, Some(FxDescriptorId::STOCK_DELAY));
        assert_eq!(t2.pattern_length, 48);
        assert_eq!(rack.tracks[15].name, "Sixteen");
    }

    // Legacy input method variants: `bpm=` float and `tempo=` float.
    let floats = dir.path().join("floats");
    assert!(fs::create_dir_all(&floats).is_ok());
    assert!(fs::write(
        floats.join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=FloatBpm\nbpm=128.75\n")
    )
    .is_ok());
    let imported_float = import_pioneer_prj(&floats);
    assert!(imported_float.is_ok());
    if let Ok(m) = imported_float {
        assert_eq!(m.bpm_x100(), 12_875);
    }
    let tempo_dir = dir.path().join("tempo");
    assert!(fs::create_dir_all(&tempo_dir).is_ok());
    assert!(fs::write(
        tempo_dir.join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=TempoBpm\ntempo=99.5\n")
    )
    .is_ok());
    let imported_tempo = import_pioneer_prj(&tempo_dir);
    assert!(imported_tempo.is_ok());
    if let Ok(m) = imported_tempo {
        assert_eq!(m.bpm_x100(), 9_950);
    }

    // Directory without project.prj but with a `<Name>.prj` file.
    let named = dir.path().join("named_dir");
    assert!(fs::create_dir_all(&named).is_ok());
    assert!(fs::write(
        named.join("MySet.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=NamedPrj\nbpm_x100=12000\n")
    )
    .is_ok());
    let imported_named = import_pioneer_prj(&named);
    assert!(imported_named.is_ok());
    if let Ok(m) = imported_named {
        assert_eq!(m.project_name(), "NamedPrj");
    }

    // Path traversal & symlink rejections.
    assert_eq!(
        import_pioneer_prj(Path::new("../escape.prj")).err(),
        Some(PrjError::PathTraversal)
    );
    assert_eq!(
        import_pioneer_prj(Path::new("/dev/mmcblk0")).err(),
        Some(PrjError::PathTraversal)
    );
    assert_eq!(
        export_pioneer_binary_prj(&model, Path::new("/dev/mmcblk0")).err(),
        Some(PrjError::PathTraversal)
    );
    let sym_root = dir.path().join("symlink_root");
    std::os::unix::fs::symlink(&out, &sym_root).ok();
    assert_eq!(
        import_pioneer_prj(&sym_root).err(),
        Some(PrjError::PathTraversal)
    );
    // Symlink project.prj inside a dir.
    let sym_prj_dir = dir.path().join("sym_prj");
    assert!(fs::create_dir_all(&sym_prj_dir).is_ok());
    std::os::unix::fs::symlink(out.join("project.prj"), sym_prj_dir.join("project.prj")).ok();
    assert_eq!(
        import_pioneer_prj(&sym_prj_dir).err(),
        Some(PrjError::PathTraversal)
    );
    // Symlink samples folder / symlink inside samples.
    let sym_samples_root = dir.path().join("sym_samples_root");
    assert!(fs::create_dir_all(sym_samples_root.join("samples")).is_ok());
    assert!(fs::write(
        sym_samples_root.join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=SymSamples\n")
    )
    .is_ok());
    std::os::unix::fs::symlink(
        samples_root.join("kick.wav"),
        sym_samples_root.join("samples/link.wav"),
    )
    .ok();
    assert_eq!(
        import_pioneer_prj(&sym_samples_root).err(),
        Some(PrjError::PathTraversal)
    );
    // Scene/pattern sample path traversal and sample path symlink rejection.
    let trav = dir.path().join("trav_sample");
    assert!(fs::create_dir_all(&trav).is_ok());
    assert!(fs::write(
        trav.join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=Trav\n")
    )
    .is_ok());
    assert!(fs::write(
        trav.join("scene_01.scn"),
        format!("{SCN_HEADER_MAGIC}\ntrack.01.sample=../../etc/passwd\n")
    )
    .is_ok());
    assert_eq!(
        import_pioneer_prj(&trav).err(),
        Some(PrjError::PathTraversal)
    );
    let sym_sample = dir.path().join("sym_sample");
    assert!(fs::create_dir_all(sym_sample.join("samples")).is_ok());
    assert!(fs::write(
        sym_sample.join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=SymSample\n")
    )
    .is_ok());
    assert!(fs::write(
        sym_sample.join("scene_01.scn"),
        format!("{SCN_HEADER_MAGIC}\ntrack.01.sample=samples/link.wav\n")
    )
    .is_ok());
    std::os::unix::fs::symlink(
        samples_root.join("kick.wav"),
        sym_sample.join("samples/link.wav"),
    )
    .ok();
    assert_eq!(
        import_pioneer_prj(&sym_sample).err(),
        Some(PrjError::PathTraversal)
    );
    // Export samples root symlink -> PathTraversal.
    let sym_export_samples = dir.path().join("sym_export_samples");
    assert!(fs::create_dir_all(sym_export_samples.join("samples")).is_ok());
    std::os::unix::fs::symlink(
        samples_root.join("kick.wav"),
        sym_export_samples.join("samples/kick.wav"),
    )
    .ok();
    let zip_path = dir.path().join("sym.sp16");
    assert_eq!(
        export_pioneer_sp16_zip(&model, &zip_path, Some(&sym_export_samples)).err(),
        Some(PrjError::PathTraversal)
    );
    let tpkg_path = dir.path().join("sym.scn");
    assert_eq!(
        export_pioneer_tpkg_zip(&model, &tpkg_path, Some(&sym_export_samples), Some(0)).err(),
        Some(PrjError::PathTraversal)
    );

    // StageLock blocks every .prj/.sp16/.tpkg export & import mutation.
    let mut locked = build_rich_model();
    locked.dispatch(Command::SetStageLock(true));
    assert_eq!(
        encode_pioneer_binary_prj(&locked).err(),
        Some(PrjError::StageLockActive)
    );
    assert_eq!(
        export_pioneer_binary_prj(&locked, &dir.path().join("locked.prj")).err(),
        Some(PrjError::StageLockActive)
    );
    assert_eq!(
        export_pioneer_prj(&locked, &dir.path().join("locked_dir")).err(),
        Some(PrjError::StageLockActive)
    );
    assert_eq!(
        export_pioneer_sp16_zip(&locked, &dir.path().join("locked.sp16"), None).err(),
        Some(PrjError::StageLockActive)
    );
    assert_eq!(
        export_pioneer_tpkg_zip(&locked, &dir.path().join("locked.scn"), None, Some(0)).err(),
        Some(PrjError::StageLockActive)
    );
    assert_eq!(
        import_pioneer_prj_into(&mut locked, &out).err(),
        Some(PrjError::StageLockActive)
    );

    // Successful import_into replaces unlocked model.
    let mut target = AppModel::new();
    let into_res = import_pioneer_prj_into(&mut target, &out);
    assert!(into_res.is_ok(), "import_into failed: {into_res:?}");
    assert_eq!(target.project_name(), "ExhaustiveClub");
    assert_eq!(target.launch_mode(), LaunchMode::Exclusive);

    // `import_pioneer_prj_with_limit` rejects inflate/read cap.
    assert!(matches!(
        import_pioneer_prj_with_limit(&out, 16),
        Err(PrjError::InflateCapExceeded { .. })
    ));
    // Export to an existing symlink path rejected via checked writer/path validation.
    let sym_out_file = dir.path().join("existing_link.prj");
    std::os::unix::fs::symlink(out.join("project.prj"), &sym_out_file).ok();
    assert_eq!(
        export_pioneer_binary_prj(&model, &sym_out_file).err(),
        Some(PrjError::PathTraversal)
    );
    // Invalid headers / UTF-8 / empty directory.
    let empty_dir = dir.path().join("empty_dir");
    assert!(fs::create_dir_all(&empty_dir).is_ok());
    assert!(matches!(
        import_pioneer_prj(&empty_dir),
        Err(PrjError::Io(_)) | Err(PrjError::PathTraversal)
    ));
    let bad_utf8 = dir.path().join("bad_utf8");
    assert!(fs::create_dir_all(&bad_utf8).is_ok());
    assert!(fs::write(bad_utf8.join("project.prj"), [0xFFu8, 0xFE, 0x00, 0x80]).is_ok());
    assert_eq!(
        import_pioneer_prj(&bad_utf8).err(),
        Some(PrjError::InvalidUtf8)
    );
    let bad_hdr = dir.path().join("bad_hdr");
    assert!(fs::create_dir_all(&bad_hdr).is_ok());
    assert!(fs::write(bad_hdr.join("project.prj"), b"NOT_A_PRJ\n").is_ok());
    assert_eq!(
        import_pioneer_prj(&bad_hdr).err(),
        Some(PrjError::InvalidHeader)
    );
    // Wrong magic for scene/pattern text ignored or rejected as header.
    let bad_scn = dir.path().join("bad_scn");
    assert!(fs::create_dir_all(&bad_scn).is_ok());
    assert!(fs::write(
        bad_scn.join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=BadScn\n")
    )
    .is_ok());
    assert!(fs::write(bad_scn.join("scene_01.scn"), "JUNK\n").is_ok());
    assert_eq!(
        import_pioneer_prj(&bad_scn).err(),
        Some(PrjError::InvalidHeader)
    );
    let bad_pat = dir.path().join("bad_pat");
    assert!(fs::create_dir_all(&bad_pat).is_ok());
    assert!(fs::write(
        bad_pat.join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=BadPat\n")
    )
    .is_ok());
    assert!(fs::write(bad_pat.join("pattern_01.pat"), "JUNK\n").is_ok());
    assert_eq!(
        import_pioneer_prj(&bad_pat).err(),
        Some(PrjError::InvalidHeader)
    );
    // Rack-level Mute/Solo/Volume in scene text.
    let rack_fields = dir.path().join("rack_fields");
    assert!(fs::create_dir_all(&rack_fields).is_ok());
    assert!(fs::write(
        rack_fields.join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=RackFields\n")
    )
    .is_ok());
    assert!(fs::write(
        rack_fields.join("scene_01.scn"),
        format!("{SCN_HEADER_MAGIC}\nname=CustomRack\nvolume=0.5\nmute=0\nsolo=true\n")
    )
    .is_ok());
    let rack_imp = import_pioneer_prj(&rack_fields);
    assert!(rack_imp.is_ok());
    if let Ok(m) = rack_imp {
        let rack = m.rack(RackId::ZERO);
        assert_eq!(rack.name, "CustomRack");
        assert!((rack.volume - 0.5).abs() < 1e-3);
        assert!(!rack.mute);
        assert!(rack.solo);
    }
}
