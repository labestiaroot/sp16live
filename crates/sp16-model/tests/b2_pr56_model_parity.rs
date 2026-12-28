use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{LockSlot, RackId, TrackId};
use sp16_model::presets::{FX_FACTORY_FAMILIES, FX_FACTORY_PRESETS};
use sp16_model::{
    apply_fx_preset, crc32c, decode_cbor_with_limits, encode_cbor, factory_fx_presets,
    factory_fx_presets_for_family, sha256_hex, AdsrConfig, AfsSettings, AppModel, AtomicFs,
    BundleManifest, CborLimits, CborValue, ChunkDigest, FixedFreeSpaceChecker, FreeSpaceGuard,
    FxDescriptorId, FxFactoryPreset, FxSlotState, FxSlotTarget, LfoConfig, LfoDest, LfoMode,
    LfoShape, MidiTrackConfig, ModelStepLock, MuteMode, PluginInstrumentConfig, SampleRef,
    ScaleAssignConfig, SliceSettings, TrackPatternData, TrackSeqSettings,
};
use sp16_seq::LockChange;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> Result<PathBuf, String> {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("sp16_b2_pr56_{tag}_{}_{}", std::process::id(), seq));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("create_dir_all: {e}"))?;
    Ok(dir)
}

fn test_fs() -> AtomicFs {
    AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(1_024 * 1024 * 1024)),
    )
}

fn save_roundtrip(model: &AppModel, tag: &str) -> Result<AppModel, String> {
    let dir = temp_dir(tag)?;
    let bundle = dir.join("b2.sixteen");
    test_fs()
        .save_bundle(model, &bundle)
        .map_err(|e| format!("save_bundle: {e:?}"))?;
    let loaded = AtomicFs::load_bundle(&bundle).map_err(|e| format!("load_bundle: {e:?}"))?;
    let result = loaded.model;
    let _ = fs::remove_dir_all(&dir);
    Ok(result)
}

fn map_entries_mut(value: &mut CborValue) -> Option<&mut Vec<(CborValue, CborValue)>> {
    match value {
        CborValue::Map(entries) => Some(entries),
        _ => None,
    }
}

fn remove_keys(value: &mut CborValue, keys: &[&str]) {
    if let Some(entries) = map_entries_mut(value) {
        entries.retain(|(k, _)| !keys.iter().any(|key| k.as_text() == Some(*key)));
    }
}

fn map_get_mut<'a>(value: &'a mut CborValue, key: &str) -> Option<&'a mut CborValue> {
    map_entries_mut(value)?
        .iter_mut()
        .find(|(k, _)| k.as_text() == Some(key))
        .map(|(_, v)| v)
}

fn as_array_mut(value: &mut CborValue) -> Option<&mut Vec<CborValue>> {
    match value {
        CborValue::Array(items) => Some(items),
        _ => None,
    }
}

fn strip_new_fields_from_chunks(bundle: &Path, manifest: &BundleManifest) -> Result<(), String> {
    const PROJECT_NEW: [&str; 10] = [
        "afs",
        "soft_limiter",
        "play_arrangement",
        "pattern_quantize",
        "pad_quantize",
        "rec_quantize",
        "pad_starts_sequence",
        "headphone_volume",
        "monitor_volume",
        "sample_pool",
    ];
    const RACK_NEW: [&str; 9] = [
        "pan",
        "send_a",
        "send_b",
        "send_a_pre_fader",
        "send_b_pre_fader",
        "output_assign",
        "launch_quantize",
        "launch_mode",
        "colour",
    ];
    const TRACK_NEW: [&str; 14] = [
        "seq_settings",
        "slice_settings",
        "pad_scale",
        "midi_scale",
        "send_a_pre_fader",
        "send_b_pre_fader",
        "send_channel",
        "plugin_instrument",
        "motion_rec",
        "mute_mode",
        "colour",
        "category",
        "input_source",
        "thru_bypass",
    ];
    const ADSR_NEW: [&str; 6] = [
        "velocity_sensitive",
        "retrigger",
        "attack_curve",
        "release_curve",
        "tempo_sync",
        "bypass",
    ];
    const LFO_NEW: [&str; 5] = [
        "extra_targets",
        "trigger_on",
        "random_seed_count",
        "bypass",
        "sync_table",
    ];
    const MIDI_NEW: [&str; 7] = [
        "notes",
        "velocity",
        "note_length",
        "note_bypass",
        "pitch_bend",
        "aftertouch",
        "cc_bank2",
    ];

    let mut digests: Vec<ChunkDigest> = Vec::with_capacity(manifest.chunks.len());
    for digest in &manifest.chunks {
        let path = bundle.join(&digest.path);
        let raw = fs::read(&path).map_err(|e| format!("read {}: {e}", digest.path))?;
        let mut value = decode_cbor_with_limits(&raw, CborLimits::default())
            .map_err(|e| format!("decode {}: {e:?}", digest.path))?;
        if digest.path == "project.cbor" {
            remove_keys(&mut value, &PROJECT_NEW);
        } else if digest.path.starts_with("scene-") && digest.path.ends_with(".cbor") {
            remove_keys(&mut value, &RACK_NEW);
            if let Some(tracks) = map_get_mut(&mut value, "tracks").and_then(as_array_mut) {
                for track in tracks.iter_mut() {
                    remove_keys(track, &TRACK_NEW);
                    if let Some(adsr) = map_get_mut(track, "adsr") {
                        remove_keys(adsr, &ADSR_NEW);
                    }
                    if let Some(lfo) = map_get_mut(track, "lfo") {
                        remove_keys(lfo, &LFO_NEW);
                    }
                    if let Some(midi) = map_get_mut(track, "midi_track") {
                        remove_keys(midi, &MIDI_NEW);
                    }
                    if let Some(patterns) = map_get_mut(track, "patterns").and_then(as_array_mut) {
                        for pat in patterns.iter_mut() {
                            remove_keys(pat, &["step_locks"]);
                        }
                    }
                }
            }
        }
        let clean = encode_cbor(&value).map_err(|e| format!("encode {}: {e:?}", digest.path))?;
        fs::write(&path, &clean).map_err(|e| format!("write {}: {e}", digest.path))?;
        digests.push(ChunkDigest {
            path: digest.path.clone(),
            bytes: clean.len() as u64,
            crc32c: crc32c(&clean),
            sha256: sha256_hex(&clean),
        });
    }

    let mut sorted: Vec<&ChunkDigest> = digests.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut buf = Vec::new();
    for c in sorted {
        buf.extend_from_slice(c.path.as_bytes());
        buf.push(b':');
        buf.extend_from_slice(&c.bytes.to_be_bytes());
        buf.extend_from_slice(&c.crc32c.to_be_bytes());
        buf.extend_from_slice(c.sha256.as_bytes());
        buf.push(b'\n');
    }
    let sha256_tree = sha256_hex(&buf);

    let chunks_cbor: Vec<CborValue> = digests
        .iter()
        .map(|c| {
            CborValue::Map(vec![
                (
                    CborValue::Text("path".to_owned()),
                    CborValue::Text(c.path.clone()),
                ),
                (
                    CborValue::Text("bytes".to_owned()),
                    CborValue::Unsigned(c.bytes),
                ),
                (
                    CborValue::Text("crc32c".to_owned()),
                    CborValue::Unsigned(u64::from(c.crc32c)),
                ),
                (
                    CborValue::Text("sha256".to_owned()),
                    CborValue::Text(c.sha256.clone()),
                ),
            ])
        })
        .collect();
    let manifest_cbor = CborValue::Map(vec![
        (
            CborValue::Text("magic".to_owned()),
            CborValue::Text(sp16_model::BUNDLE_MAGIC.to_owned()),
        ),
        (
            CborValue::Text("format_version".to_owned()),
            CborValue::Unsigned(manifest.format_version),
        ),
        (
            CborValue::Text("project_name".to_owned()),
            CborValue::Text(manifest.project_name.clone()),
        ),
        (
            CborValue::Text("created_unix_ms".to_owned()),
            CborValue::Unsigned(manifest.created_unix_ms),
        ),
        (
            CborValue::Text("saved_unix_ms".to_owned()),
            CborValue::Unsigned(manifest.saved_unix_ms),
        ),
        (
            CborValue::Text("chunks".to_owned()),
            CborValue::Array(chunks_cbor),
        ),
        (
            CborValue::Text("sha256_tree".to_owned()),
            CborValue::Text(sha256_tree),
        ),
    ]);
    let manifest_bytes =
        encode_cbor(&manifest_cbor).map_err(|e| format!("encode manifest: {e:?}"))?;
    fs::write(bundle.join("manifest.cbor"), &manifest_bytes)
        .map_err(|e| format!("write manifest: {e}"))
}

#[test]
fn sparse_step_locks_insert_dedupe_sort_clear_and_bundle_roundtrip() -> Result<(), String> {
    let mut pat = TrackPatternData::new();
    let pairs: [(u8, LockSlot, f32, LockChange); 10] = [
        (42, LockSlot::FilterCutoff, 0.81, LockChange::Glide),
        (3, LockSlot::TrackPan, 0.25, LockChange::Hold),
        (17, LockSlot::AmpAttack, 0.40, LockChange::Revert),
        (3, LockSlot::TrackVolume, 0.90, LockChange::Ring),
        (61, LockSlot::LfoDepth, 0.55, LockChange::Hold),
        (17, LockSlot::FilterResonance, 0.62, LockChange::Glide),
        (8, LockSlot::SendDelay, 0.33, LockChange::Revert),
        (25, LockSlot::PitchFine, 0.47, LockChange::Ring),
        (56, LockSlot::Fx1Mix, 0.78, LockChange::Hold),
        (12, LockSlot::TrackMute, 1.0, LockChange::Revert),
    ];
    for &(step, slot, value, change) in &pairs {
        if !pat.set_step_lock(ModelStepLock {
            step,
            slot,
            value,
            change,
        }) {
            return Err(format!("set_step_lock failed at ({step}, {slot:?})"));
        }
    }
    if pat.step_locks.len() != 10 {
        return Err(format!(
            "expected 10 sparse locks, got {}",
            pat.step_locks.len()
        ));
    }

    let duplicate = ModelStepLock {
        step: 3,
        slot: LockSlot::TrackPan,
        value: 0.66,
        change: LockChange::Glide,
    };
    if !pat.set_step_lock(duplicate) || pat.step_locks.len() != 10 {
        return Err("duplicate step lock was not deduped in place".to_owned());
    }
    if !pat.set_step_lock(ModelStepLock {
        value: f32::NAN,
        ..duplicate
    }) || pat.step_locks.len() != 10
    {
        return Err("non-finite step lock value must be sanitized in place".to_owned());
    }
    if pat.step_locks_for_step(3)[1].value != 0.0 {
        return Err("non-finite step lock value was not clamped to 0.0".to_owned());
    }

    for win in pat.step_locks.windows(2) {
        let a = (win[0].step, win[0].slot);
        let b = (win[1].step, win[1].slot);
        if a >= b {
            return Err(format!("step locks not strictly sorted: {a:?} >= {b:?}"));
        }
    }
    let step3 = pat.step_locks_for_step(3);
    let sanitized_duplicate = ModelStepLock {
        value: 0.0,
        ..duplicate
    };
    if step3.len() != 2 || step3[0].slot != LockSlot::TrackVolume || step3[1] != sanitized_duplicate
    {
        return Err(format!("unexpected step-3 locks: {step3:?}"));
    }
    if !pat.step_locks_for_step(99).is_empty() {
        return Err("unused step must have zero locks".to_owned());
    }
    if !pat.clear_step_lock(3, LockSlot::TrackPan) || pat.clear_step_lock(3, LockSlot::TrackPan) {
        return Err("clear_step_lock must report actual removal".to_owned());
    }
    if pat.step_locks.len() != 9 {
        return Err("clear_step_lock removed wrong count".to_owned());
    }
    pat.clear_step_locks_for_step(17);
    if pat.step_locks.len() != 7 || !pat.step_locks_for_step(17).is_empty() {
        return Err("clear_step_locks_for_step failed".to_owned());
    }
    pat.clear();
    if !pat.step_locks.is_empty() || !pat.is_default_empty() {
        return Err("clear must reset sparse step locks".to_owned());
    }

    let mut model = AppModel::new();
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;
    {
        let track = model.track_mut(r0, t0);
        let pattern = track.pattern_mut(0);
        for &(step, slot, value, change) in &pairs {
            pattern.set_step_lock(ModelStepLock {
                step,
                slot,
                value,
                change,
            });
        }
        pattern.set_step_lock(duplicate);
    }
    let loaded = save_roundtrip(&model, "step_locks")?;
    let saved_locks = model.track(r0, t0).pattern_or_default(0).step_locks.clone();
    let loaded_locks = loaded
        .track(r0, t0)
        .pattern_or_default(0)
        .step_locks
        .clone();
    if saved_locks.len() != 10 || saved_locks != loaded_locks {
        return Err("sparse step locks did not survive .sixteen CBOR v2 roundtrip".to_owned());
    }
    Ok(())
}

#[test]
fn new_model_fields_survive_sixteen_cbor_v2_roundtrip() -> Result<(), String> {
    let mut model = AppModel::new();
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;

    let expected_afs = AfsSettings {
        enabled: true,
        route_mode: 2,
        send_mode: 1,
        send_track: 3,
        target_kind: 1,
        target_rack: 4,
    };
    model.set_afs(expected_afs.clone());
    model.set_soft_limiter(true);
    model.set_play_arrangement(true);
    model.set_pattern_quantize(3);
    model.set_pad_quantize(4);
    model.set_rec_quantize(2);
    model.set_pad_starts_sequence(true);
    model.set_headphone_volume(0.75);
    model.set_monitor_volume(0.62);
    let expected_pool = vec![
        SampleRef {
            id: "s-01".to_owned(),
            path: "samples/kick.wav".to_owned(),
            name: "Kick".to_owned(),
        },
        SampleRef {
            id: "s-02".to_owned(),
            path: "samples/snare.wav".to_owned(),
            name: "Snare".to_owned(),
        },
    ];
    model.set_sample_pool(expected_pool.clone());

    {
        let rack = model.rack_mut(r0);
        rack.pan = 0.35;
        rack.send_a = 0.42;
        rack.send_b = 0.58;
        rack.send_a_pre_fader = true;
        rack.send_b_pre_fader = true;
        rack.output_assign = 3;
        rack.launch_quantize = 2;
        rack.launch_mode = 1;
        rack.colour = 7;
    }

    let expected_seq = TrackSeqSettings {
        retrigger_count: 4,
        retrigger_speed_idx: 1,
        offset: -5,
        step_shift_area: 3,
        transpose: 7,
        step_prob: 75,
        step_mute: true,
    };
    let expected_slice = SliceSettings {
        grid_count: 32,
        window_offset: -128,
        colour_scheme: 2,
    };
    let expected_pad_scale = ScaleAssignConfig {
        scale_type: 3,
        key_shift: 5,
        window_offset: -2,
        position: 4,
        root_note: 62,
    };
    let expected_midi_scale = ScaleAssignConfig {
        scale_type: 2,
        key_shift: -3,
        window_offset: 1,
        position: 6,
        root_note: 55,
    };
    let expected_plugin = PluginInstrumentConfig {
        id: "org.sp16.test.synth".to_owned(),
        name: "Test Synth".to_owned(),
        state: "baseline-state".to_owned(),
        bypass: true,
        preset: "Init".to_owned(),
    };
    {
        let track = model.track_mut(r0, t0);
        track.seq_settings = expected_seq;
        track.slice_settings = expected_slice.clone();
        track.pad_scale = expected_pad_scale;
        track.midi_scale = expected_midi_scale;
        track.send_a_pre_fader = true;
        track.send_b_pre_fader = true;
        track.send_channel = 9;
        track.plugin_instrument = Some(expected_plugin.clone());
        track.motion_rec = true;
        track.mute_mode = MuteMode::Steps;
        track.colour = 11;
        track.category = 4;
        track.input_source = 2;
        track.thru_bypass = true;

        track.adsr = AdsrConfig {
            attack_ms: 12.0,
            hold_ms: 30.0,
            decay_ms: 210.0,
            sustain: 0.72,
            release_ms: 140.0,
            curve: -0.35,
            velocity_sensitive: false,
            retrigger: true,
            attack_curve: -0.5,
            release_curve: 0.75,
            tempo_sync: true,
            bypass: true,
        };
        track.lfo = LfoConfig {
            shape: LfoShape::Triangle,
            mode: LfoMode::Sync,
            sync: true,
            rate_hz: 4.5,
            sync_div: 6,
            depth: 0.45,
            dest: LfoDest::Cutoff,
            phase_deg: 45,
            extra_targets: [3, 7, 11],
            trigger_on: true,
            random_seed_count: 9,
            bypass: true,
            sync_table: 5,
        };
        track.midi_track = MidiTrackConfig {
            is_midi_track: true,
            as1_mode: false,
            midi_channel: 5,
            program_change: Some(42),
            bank_msb: Some(1),
            bank_lsb: Some(2),
            cc_map: [74, 71, 73, 72, 91, 93],
            notes: [60, 64, 67, 72],
            velocity: 111,
            note_length: 32,
            note_bypass: true,
            pitch_bend: -4096,
            aftertouch: 77,
            cc_bank2: [1, 2, 3, 4, 5, 6],
        };
        track.pattern_mut(0).set_step_lock(ModelStepLock {
            step: 7,
            slot: LockSlot::FilterCutoff,
            value: 0.64,
            change: LockChange::Glide,
        });
    }

    let loaded = save_roundtrip(&model, "new_fields")?;

    if loaded.afs() != &expected_afs
        || !loaded.soft_limiter()
        || !loaded.play_arrangement()
        || loaded.pattern_quantize() != 3
        || loaded.pad_quantize() != 4
        || loaded.rec_quantize() != 2
        || !loaded.pad_starts_sequence()
        || (loaded.headphone_volume() - 0.75).abs() > 1e-6
        || (loaded.monitor_volume() - 0.62).abs() > 1e-6
        || loaded.sample_pool() != expected_pool.as_slice()
    {
        return Err("project-level new fields did not survive bundle roundtrip".to_owned());
    }

    let rack = loaded.rack(r0);
    if (rack.pan - 0.35).abs() > 1e-6
        || (rack.send_a - 0.42).abs() > 1e-6
        || (rack.send_b - 0.58).abs() > 1e-6
        || !rack.send_a_pre_fader
        || !rack.send_b_pre_fader
        || rack.output_assign != 3
        || rack.launch_quantize != 2
        || rack.launch_mode != 1
        || rack.colour != 7
    {
        return Err("RackModel new fields did not survive bundle roundtrip".to_owned());
    }

    let track = loaded.track(r0, t0);
    if track.seq_settings != expected_seq
        || track.slice_settings != expected_slice
        || track.pad_scale != expected_pad_scale
        || track.midi_scale != expected_midi_scale
        || !track.send_a_pre_fader
        || !track.send_b_pre_fader
        || track.send_channel != 9
        || track.plugin_instrument.as_ref() != Some(&expected_plugin)
        || !track.motion_rec
        || track.mute_mode != MuteMode::Steps
        || track.colour != 11
        || track.category != 4
        || track.input_source != 2
        || !track.thru_bypass
    {
        return Err("TrackModel new fields did not survive bundle roundtrip".to_owned());
    }
    if track.adsr.velocity_sensitive
        || !track.adsr.retrigger
        || (track.adsr.attack_curve + 0.5).abs() > 1e-6
        || (track.adsr.release_curve - 0.75).abs() > 1e-6
        || !track.adsr.tempo_sync
        || !track.adsr.bypass
    {
        return Err(format!(
            "AdsrConfig new fields did not survive bundle roundtrip: {:?}",
            track.adsr
        ));
    }
    if track.lfo.extra_targets != [3, 7, 11]
        || !track.lfo.trigger_on
        || track.lfo.random_seed_count != 9
        || !track.lfo.bypass
        || track.lfo.sync_table != 5
    {
        return Err("LfoConfig new fields did not survive bundle roundtrip".to_owned());
    }
    let midi = &track.midi_track;
    if midi.notes != [60, 64, 67, 72]
        || midi.velocity != 111
        || midi.note_length != 32
        || !midi.note_bypass
        || midi.pitch_bend != -4096
        || midi.aftertouch != 77
        || midi.cc_bank2 != [1, 2, 3, 4, 5, 6]
    {
        return Err("MidiTrackConfig new fields did not survive bundle roundtrip".to_owned());
    }
    let locks = track.pattern_or_default(0).step_locks.clone();
    if locks.len() != 1 || locks[0].slot != LockSlot::FilterCutoff {
        return Err("step lock did not survive bundle roundtrip".to_owned());
    }
    Ok(())
}

#[test]
fn absent_new_fields_default_cleanly_on_sixteen_cbor_v2_load() -> Result<(), String> {
    let dir = temp_dir("absent_fields")?;
    let bundle = dir.join("legacy_shape.sixteen");
    let manifest = test_fs()
        .save_bundle(&AppModel::new(), &bundle)
        .map_err(|e| format!("initial save_bundle: {e:?}"))?;
    strip_new_fields_from_chunks(&bundle, &manifest)?;

    let loaded = AtomicFs::load_bundle(&bundle).map_err(|e| format!("load_bundle: {e:?}"))?;
    let fresh = AppModel::new();
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;

    if loaded.model.afs() != fresh.afs()
        || loaded.model.soft_limiter() != fresh.soft_limiter()
        || loaded.model.play_arrangement() != fresh.play_arrangement()
        || loaded.model.pattern_quantize() != fresh.pattern_quantize()
        || loaded.model.pad_quantize() != fresh.pad_quantize()
        || loaded.model.rec_quantize() != fresh.rec_quantize()
        || loaded.model.pad_starts_sequence() != fresh.pad_starts_sequence()
        || loaded.model.headphone_volume() != fresh.headphone_volume()
        || loaded.model.monitor_volume() != fresh.monitor_volume()
        || !loaded.model.sample_pool().is_empty()
    {
        return Err("absent project new fields did not default cleanly".to_owned());
    }

    let loaded_rack = loaded.model.rack(r0);
    let fresh_rack = fresh.rack(r0);
    if loaded_rack.pan != fresh_rack.pan
        || loaded_rack.send_a != fresh_rack.send_a
        || loaded_rack.send_b != fresh_rack.send_b
        || loaded_rack.send_a_pre_fader != fresh_rack.send_a_pre_fader
        || loaded_rack.send_b_pre_fader != fresh_rack.send_b_pre_fader
        || loaded_rack.output_assign != fresh_rack.output_assign
        || loaded_rack.launch_quantize != fresh_rack.launch_quantize
        || loaded_rack.launch_mode != fresh_rack.launch_mode
        || loaded_rack.colour != fresh_rack.colour
    {
        return Err("absent RackModel new fields did not default cleanly".to_owned());
    }

    let loaded_track = loaded.model.track(r0, t0);
    let fresh_track = fresh.track(r0, t0);
    if loaded_track.seq_settings != fresh_track.seq_settings
        || loaded_track.slice_settings != fresh_track.slice_settings
        || loaded_track.pad_scale != fresh_track.pad_scale
        || loaded_track.midi_scale != fresh_track.midi_scale
        || loaded_track.send_a_pre_fader != fresh_track.send_a_pre_fader
        || loaded_track.send_b_pre_fader != fresh_track.send_b_pre_fader
        || loaded_track.send_channel != fresh_track.send_channel
        || loaded_track.plugin_instrument != fresh_track.plugin_instrument
        || loaded_track.motion_rec != fresh_track.motion_rec
        || loaded_track.mute_mode != fresh_track.mute_mode
        || loaded_track.colour != fresh_track.colour
        || loaded_track.category != fresh_track.category
        || loaded_track.input_source != fresh_track.input_source
        || loaded_track.thru_bypass != fresh_track.thru_bypass
        || loaded_track.adsr != fresh_track.adsr
        || loaded_track.lfo != fresh_track.lfo
        || loaded_track.midi_track != fresh_track.midi_track
    {
        return Err(
            "absent TrackModel/ADSR/LFO/MIDI new fields did not default cleanly".to_owned(),
        );
    }

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn fx_factory_preset_catalog_covers_12_families_and_applies_cleanly() -> Result<(), String> {
    let catalog = factory_fx_presets();
    if catalog.is_empty() || catalog != FX_FACTORY_PRESETS {
        return Err("factory FX catalog must be non-empty and canonical".to_owned());
    }
    for &family in &FX_FACTORY_FAMILIES {
        let entries = factory_fx_presets_for_family(family);
        if entries.is_empty() {
            return Err(format!("missing factory FX presets for family {family}"));
        }
        if factory_fx_presets_for_family(&family.to_ascii_lowercase()) != entries {
            return Err(format!(
                "case-insensitive family lookup failed for {family}"
            ));
        }
        for preset in entries {
            if preset.family != family || preset.name.is_empty() {
                return Err(format!("malformed factory preset in family {family}"));
            }
            for &v in &preset.params {
                if !v.is_finite() || v < 0.0 || v > 1.0 {
                    return Err(format!(
                        "out-of-bounds factory param {v} in {}",
                        preset.name
                    ));
                }
            }
            let mut slot = FxSlotState::empty();
            apply_fx_preset(&mut slot, &preset)
                .map_err(|e| format!("apply_fx_preset({}): {e}", preset.name))?;
            if slot.descriptor != Some(preset.descriptor)
                || slot.params != preset.params
                || slot.bypassed
            {
                return Err(format!("apply_fx_preset did not populate {}", preset.name));
            }
            let user_preset = preset.to_fx_preset();
            if user_preset.params != preset.params
                || user_preset.category != family
                || user_preset.descriptor != preset.descriptor
            {
                return Err(format!("to_fx_preset mismatch for {}", preset.name));
            }
        }
    }
    if !factory_fx_presets_for_family("Nonexistent").is_empty() {
        return Err("unknown family must return zero presets".to_owned());
    }

    let mut slot = FxSlotState::with_descriptor(FxDescriptorId::STOCK_FILTER);
    slot.bypassed = true;
    let tape: &FxFactoryPreset = catalog
        .iter()
        .find(|p| p.descriptor == FxDescriptorId::STOCK_TAPE_DELAY)
        .ok_or("missing tape delay factory preset")?;
    apply_fx_preset(&mut slot, tape).map_err(|e| format!("apply tape preset: {e}"))?;
    if !slot.tape_mode {
        return Err("tape mode must be enabled by tape delay factory preset".to_owned());
    }
    let _ = FxSlotTarget::Master { slot: 0 };
    Ok(())
}
