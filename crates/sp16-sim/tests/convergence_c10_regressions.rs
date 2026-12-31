//! Convergence C10 behavioral regression suite (`W1-B-01`, `W1-C-01`).
//!
//! - `w1_b01_wav_and_aiff_u32_max_chunk_and_ssnd_offset_no_wraparound`:
//!   Passes malformed WAV (`RIFF...WAVEJUNK\xff\xff\xff\xff`, `0xFFFF_FFFE`,
//!   `0xFFFF_FFFD`, `0xFFFF_FFFF` sizes with trailing bytes) and malformed AIFF
//!   (`FORM...AIFFJUNK\xff\xff\xff\xff`, `0xFFFF_FFFE`, plus valid `COMM` +
//!   `SSND` with `offset = 0xFFFF_FFFF`) to `decode_wav_bytes`,
//!   `decode_aiff_bytes`, and `decode_audio_bytes`, asserting clean `Err(_)`
//!   with zero panic or infinite loop.
//! - `w1_b01_wav_and_aiff_valid_header_followed_by_u32_max_chunk_no_wraparound`:
//!   Verifies that a valid WAV `fmt ` chunk followed by a `JUNK` chunk with
//!   `size = u32::MAX` (and trailing bytes) returns `Err(_)` without looping,
//!   and that a valid AIFF `COMM` chunk followed by an `SSND` chunk with
//!   `size = u32::MAX` and `offset = 0xFFFF_FFF8` (32-bit `8 + offset`
//!   overflow boundary) returns `Err(_)` cleanly.
//! - `w1_c01_preset_store_case_only_rename_and_distinct_rename`:
//!   Exercises `PresetStore::{save_preset, rename_preset, load_preset, list_presets}`
//!   with a case-only rename (`"bass"` -> `"Bass"`) followed by a distinct
//!   rename (`"Bass"` -> `"Lead"`), verifying preservation on case-only rename
//!   and old-file cleanup on distinct rename.

use std::fs;
use std::time::{Duration, Instant};

use sp16_audio::sample_io::{decode_aiff_bytes, decode_audio_bytes, decode_wav_bytes};
use sp16_model::presets::{FxPreset, PresetStore};
use sp16_model::project::FxDescriptorId;

fn build_wav_with_junk_chunk(junk_size: u32, trailing: &[u8]) -> Vec<u8> {
    let mut wav = Vec::with_capacity(20 + trailing.len());
    wav.extend_from_slice(b"RIFF");
    let riff_size = (12 + trailing.len()) as u32;
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"JUNK");
    wav.extend_from_slice(&junk_size.to_le_bytes());
    wav.extend_from_slice(trailing);
    wav
}

fn build_aiff_with_junk_chunk(junk_size: u32, trailing: &[u8]) -> Vec<u8> {
    let mut aiff = Vec::with_capacity(20 + trailing.len());
    aiff.extend_from_slice(b"FORM");
    let form_size = (12 + trailing.len()) as u32;
    aiff.extend_from_slice(&form_size.to_be_bytes());
    aiff.extend_from_slice(b"AIFF");
    aiff.extend_from_slice(b"JUNK");
    aiff.extend_from_slice(&junk_size.to_be_bytes());
    aiff.extend_from_slice(trailing);
    aiff
}

fn build_aiff_with_comm_and_ssnd(ssnd_chunk_size: u32, ssnd_offset: u32) -> Vec<u8> {
    // 18-byte COMM payload: 2 channels, 4 frames, 16-bit, 44100 Hz IEEE 80-bit extended.
    let mut comm = Vec::with_capacity(18);
    comm.extend_from_slice(&2u16.to_be_bytes());
    comm.extend_from_slice(&4u32.to_be_bytes());
    comm.extend_from_slice(&16u16.to_be_bytes());
    comm.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);

    // SSND payload: 4-byte offset, 4-byte blockSize, 16 bytes of PCM data.
    let mut ssnd_payload = Vec::with_capacity(24);
    ssnd_payload.extend_from_slice(&ssnd_offset.to_be_bytes());
    ssnd_payload.extend_from_slice(&0u32.to_be_bytes());
    ssnd_payload.extend_from_slice(&[0u8; 16]);

    let body_len = 4 + (8 + comm.len()) + (8 + ssnd_payload.len());
    let mut aiff = Vec::with_capacity(8 + body_len);
    aiff.extend_from_slice(b"FORM");
    aiff.extend_from_slice(&(body_len as u32).to_be_bytes());
    aiff.extend_from_slice(b"AIFF");
    aiff.extend_from_slice(b"COMM");
    aiff.extend_from_slice(&(comm.len() as u32).to_be_bytes());
    aiff.extend_from_slice(&comm);
    aiff.extend_from_slice(b"SSND");
    aiff.extend_from_slice(&ssnd_chunk_size.to_be_bytes());
    aiff.extend_from_slice(&ssnd_payload);
    aiff
}

#[test]
fn w1_b01_wav_and_aiff_u32_max_chunk_and_ssnd_offset_no_wraparound() {
    let trailing = [0u8; 64];

    // Malformed WAV cases: u32::MAX (bare + trailing), 0xFFFF_FFFE, 0xFFFF_FFFD.
    let wav_cases = [
        build_wav_with_junk_chunk(u32::MAX, &[]),
        build_wav_with_junk_chunk(u32::MAX, &trailing),
        build_wav_with_junk_chunk(0xFFFF_FFFE, &trailing),
        build_wav_with_junk_chunk(0xFFFF_FFFD, &trailing),
    ];

    for (idx, wav) in wav_cases.iter().enumerate() {
        let start = Instant::now();
        let res_wav = decode_wav_bytes(wav);
        let res_auto = decode_audio_bytes(wav);
        let elapsed = start.elapsed();

        assert!(
            res_wav.is_err(),
            "WAV case {idx}: decode_wav_bytes must return Err, got {res_wav:?}"
        );
        assert!(
            res_auto.is_err(),
            "WAV case {idx}: decode_audio_bytes must return Err, got {res_auto:?}"
        );
        assert!(
            elapsed < Duration::from_millis(50),
            "WAV case {idx}: decoding took {elapsed:?}, expected < 50 ms"
        );
    }

    // Malformed AIFF cases: u32::MAX JUNK (bare + trailing), 0xFFFF_FFFE JUNK,
    // and valid COMM + SSND with offset = u32::MAX.
    let aiff_cases = [
        build_aiff_with_junk_chunk(u32::MAX, &[]),
        build_aiff_with_junk_chunk(u32::MAX, &trailing),
        build_aiff_with_junk_chunk(0xFFFF_FFFE, &trailing),
        build_aiff_with_comm_and_ssnd(24, u32::MAX),
    ];

    for (idx, aiff) in aiff_cases.iter().enumerate() {
        let start = Instant::now();
        let res_aiff = decode_aiff_bytes(aiff);
        let res_auto = decode_audio_bytes(aiff);
        let elapsed = start.elapsed();

        assert!(
            res_aiff.is_err(),
            "AIFF case {idx}: decode_aiff_bytes must return Err, got {res_aiff:?}"
        );
        assert!(
            res_auto.is_err(),
            "AIFF case {idx}: decode_audio_bytes must return Err, got {res_auto:?}"
        );
        assert!(
            elapsed < Duration::from_millis(50),
            "AIFF case {idx}: decoding took {elapsed:?}, expected < 50 ms"
        );
    }
}

#[test]
fn w1_b01_wav_and_aiff_valid_header_followed_by_u32_max_chunk_no_wraparound() {
    // Valid WAV fmt chunk (PCM 16-bit stereo 44.1 kHz) followed by JUNK(u32::MAX) + trailing bytes.
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&128u32.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
    wav.extend_from_slice(&44_100u32.to_le_bytes()); // sample rate
    wav.extend_from_slice(&(44_100u32 * 4).to_le_bytes()); // byte rate
    wav.extend_from_slice(&4u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"JUNK");
    wav.extend_from_slice(&u32::MAX.to_le_bytes());
    wav.extend_from_slice(&[0u8; 64]);

    let start_wav = Instant::now();
    assert!(
        decode_wav_bytes(&wav).is_err(),
        "WAV with valid fmt and u32::MAX JUNK chunk must fail cleanly without data chunk"
    );
    assert!(
        decode_audio_bytes(&wav).is_err(),
        "decode_audio_bytes must reject WAV with u32::MAX JUNK and no data chunk"
    );
    assert!(
        start_wav.elapsed() < Duration::from_millis(50),
        "WAV valid-fmt + u32::MAX JUNK took too long"
    );

    // Valid AIFF COMM followed by SSND with chunk size u32::MAX and offset 0xFFFF_FFF8
    // (where 8usize.checked_add(offset) overflows on 32-bit targets).
    let aiff = build_aiff_with_comm_and_ssnd(u32::MAX, 0xFFFF_FFF8);
    let start_aiff = Instant::now();
    assert!(
        decode_aiff_bytes(&aiff).is_err(),
        "AIFF SSND with u32::MAX size and 0xFFFF_FFF8 offset must return Err"
    );
    assert!(
        decode_audio_bytes(&aiff).is_err(),
        "decode_audio_bytes must reject AIFF SSND with 0xFFFF_FFF8 offset"
    );
    assert!(
        start_aiff.elapsed() < Duration::from_millis(50),
        "AIFF SSND boundary offset check took too long"
    );
}

#[test]
fn w1_c01_preset_store_case_only_rename_and_distinct_rename() {
    let dir = std::env::temp_dir().join(format!("sp16_c10_preset_rename_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    assert!(
        fs::create_dir_all(&dir).is_ok(),
        "failed to create temp preset directory"
    );

    let expected_params = [0.25, 0.5, 0.75, 0.1, 0.9, 0.5];
    let original = FxPreset::new(
        "bass",
        "Filter",
        FxDescriptorId::STOCK_FILTER,
        expected_params,
    );

    let saved_res = PresetStore::save_preset(&dir, &original);
    assert!(
        saved_res.is_ok(),
        "save_preset('bass') failed: {saved_res:?}"
    );
    if let Ok(saved_path) = saved_res {
        assert_eq!(
            saved_path.file_name().and_then(|n| n.to_str()),
            Some("bass.preset")
        );
        assert!(saved_path.exists(), "saved bass.preset must exist on disk");
    }

    // 1. Case-only rename: "bass" -> "Bass"
    let case_renamed = PresetStore::rename_preset(&dir, "bass.preset", "Bass");
    assert!(
        case_renamed.is_ok(),
        "case-only rename_preset('bass.preset' -> 'Bass') failed: {case_renamed:?}"
    );
    let bass_upper_path = if let Ok(path) = case_renamed {
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("Bass.preset")
        );
        assert!(
            path.exists(),
            "Bass.preset must exist after case-only rename"
        );
        let loaded = PresetStore::load_preset(&path);
        assert!(
            loaded.is_ok(),
            "load_preset('Bass.preset') failed: {loaded:?}"
        );
        if let Ok(preset) = loaded {
            assert_eq!(preset.name, "Bass");
            assert_eq!(preset.category, "Filter");
            assert_eq!(preset.descriptor, FxDescriptorId::STOCK_FILTER);
            assert_eq!(preset.params, expected_params);
        }
        Some(path)
    } else {
        None
    };

    let list_after_case = PresetStore::list_presets(&dir);
    assert!(
        list_after_case.is_ok(),
        "list_presets after case-only rename failed: {list_after_case:?}"
    );
    if let Ok(entries) = list_after_case {
        assert_eq!(
            entries.len(),
            1,
            "expected exactly 1 preset after case-only rename"
        );
        assert_eq!(entries[0].filename, "Bass.preset");
        assert_eq!(entries[0].name, "Bass");
    }

    // 2. Distinct rename: "Bass" -> "Lead"
    let distinct_renamed = PresetStore::rename_preset(&dir, "Bass.preset", "Lead");
    assert!(
        distinct_renamed.is_ok(),
        "distinct rename_preset('Bass.preset' -> 'Lead') failed: {distinct_renamed:?}"
    );
    if let Ok(lead_path) = distinct_renamed {
        assert_eq!(
            lead_path.file_name().and_then(|n| n.to_str()),
            Some("Lead.preset")
        );
        assert!(
            lead_path.exists(),
            "Lead.preset must exist after distinct rename"
        );
        if let Some(old_path) = bass_upper_path {
            assert!(
                !old_path.exists(),
                "old Bass.preset must be removed after distinct rename to Lead"
            );
        }
        let loaded_lead = PresetStore::load_preset(&lead_path);
        assert!(
            loaded_lead.is_ok(),
            "load_preset('Lead.preset') failed: {loaded_lead:?}"
        );
        if let Ok(preset) = loaded_lead {
            assert_eq!(preset.name, "Lead");
            assert_eq!(preset.category, "Filter");
            assert_eq!(preset.descriptor, FxDescriptorId::STOCK_FILTER);
            assert_eq!(preset.params, expected_params);
        }
    }

    let list_after_distinct = PresetStore::list_presets(&dir);
    assert!(
        list_after_distinct.is_ok(),
        "list_presets after distinct rename failed: {list_after_distinct:?}"
    );
    if let Ok(entries) = list_after_distinct {
        assert_eq!(
            entries.len(),
            1,
            "expected exactly 1 preset after distinct rename"
        );
        assert_eq!(entries[0].filename, "Lead.preset");
        assert_eq!(entries[0].name, "Lead");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn w1_c12_sim_cli_error_and_fail_exit_paths() {
    use std::process::Command;

    let bin = env!("CARGO_BIN_EXE_sp16-sim");

    // Empty --render-parity-suite positional value and empty --out-dir value -> exit 2.
    let out_empty_rps = Command::new(bin)
        .args(["--render-parity-suite", ""])
        .output();
    assert!(out_empty_rps.is_ok());
    if let Ok(out) = out_empty_rps {
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be empty"));
    }

    let out_empty_dir = Command::new(bin)
        .args(["--headless-smoke", "--out-dir", ""])
        .output();
    assert!(out_empty_dir.is_ok());
    if let Ok(out) = out_empty_dir {
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be empty"));
    }

    // Passing a regular file as --out-dir causes directory creation failure -> exit 1.
    let blocker = std::env::temp_dir().join(format!("sp16_c12_cli_blocker_{}", std::process::id()));
    let _ = fs::remove_file(&blocker);
    assert!(fs::write(&blocker, b"not-a-directory").is_ok());

    let fail_smoke = Command::new(bin)
        .args(["--headless-smoke", "--wf", "m0", "--out-dir"])
        .arg(&blocker)
        .output();
    assert!(fail_smoke.is_ok());
    if let Ok(out) = fail_smoke {
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("--headless-smoke: FAIL"));
    }

    let fail_parity = Command::new(bin)
        .arg("--render-parity-suite")
        .arg(&blocker)
        .output();
    assert!(fail_parity.is_ok());
    if let Ok(out) = fail_parity {
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains("--render-parity-suite: FAIL"));
    }

    let _ = fs::remove_file(&blocker);
}

#[test]
fn w1_c12_model_project_clap_prophet6_sync_and_undo_surface() {
    use sp16_core::{RackId, TrackId};
    use sp16_model::clap::{ClapPluginKind, ClapSlotRecord};
    use sp16_model::project::{
        builtin_fx_name, AfsSettings, FxCategoryChip, FxPickerTab, FxSlotState, LfoMode, ModSource,
        OfflineRenderConfig, ProjectFormat, RenderBitDepth, ScaleAssignConfig, SliceSettings,
        SoundTarget, StepData, TrackPatternData, TrackSeqSettings,
    };
    use sp16_model::prophet6::{Prophet6CalState, Prophet6Owner, Prophet6State};
    use sp16_model::sync::{As1NrpnParam, ChordMode, ScaleChordConfig};
    use sp16_model::{AppModel, UndoLog};

    // project.rs: builtin_fx_name, Default impls, enum codecs & labels, SoundTarget From.
    assert!(builtin_fx_name(FxDescriptorId::STOCK_FILTER).is_some());
    assert_eq!(
        builtin_fx_name(FxDescriptorId::STUDIO_LIMITER),
        Some("MASTER LIMITER")
    );
    assert_eq!(builtin_fx_name(FxDescriptorId::new(0xFFFF_FFFF)), None);

    assert_eq!(FxSlotState::default(), FxSlotState::empty());
    assert_eq!(StepData::default(), StepData::empty());
    assert_eq!(TrackPatternData::default(), TrackPatternData::new());
    assert_eq!(OfflineRenderConfig::default(), OfflineRenderConfig::new());
    assert_eq!(TrackSeqSettings::default(), TrackSeqSettings::new());
    assert_eq!(SliceSettings::default(), SliceSettings::new());
    assert_eq!(ScaleAssignConfig::default(), ScaleAssignConfig::new());
    assert_eq!(AfsSettings::default(), AfsSettings::new());

    for (mode, code) in [
        (LfoMode::Free, 0u8),
        (LfoMode::Trigger, 1),
        (LfoMode::OneShot, 2),
        (LfoMode::Sync, 3),
    ] {
        assert_eq!(mode.as_u8(), code);
        assert_eq!(LfoMode::from_u8(code), mode);
    }
    assert_eq!(LfoMode::from_u8(99), LfoMode::Free);

    for (src, code) in [
        (ModSource::Lfo1, 0u8),
        (ModSource::Env1, 1),
        (ModSource::Velocity, 2),
        (ModSource::Aftertouch, 3),
        (ModSource::ModWheel, 4),
        (ModSource::TouchStrip, 5),
        (ModSource::KeyTrack, 6),
        (ModSource::Random, 7),
    ] {
        assert_eq!(src.as_u8(), code);
        assert_eq!(ModSource::from_u8(code), src);
    }
    assert_eq!(ModSource::from_u8(99), ModSource::Lfo1);

    assert_eq!(ProjectFormat::SixteenV2.label(), ".sixteen v2");
    assert_eq!(ProjectFormat::SixteenV1.label(), ".sixteen v1");
    assert_eq!(ProjectFormat::PioneerPrj.label(), ".prj");
    assert_eq!(ProjectFormat::PioneerSp16Zip.label(), ".sp16");

    assert_eq!(RenderBitDepth::Pcm16.label(), "16-BIT PCM");
    assert_eq!(RenderBitDepth::Pcm24.label(), "24-BIT PCM");
    assert_eq!(RenderBitDepth::Float32.label(), "32-BIT FLOAT");

    if let (Some(r), Some(t)) = (RackId::new(1), TrackId::new(2)) {
        let core_target: sp16_core::SoundTarget = SoundTarget::new(r, t).into();
        assert_eq!(
            core_target,
            sp16_core::SoundTarget::Track { rack: r, track: t }
        );
    }

    // clap.rs: ClapPluginKind & ClapSlotRecord::sanitize_remote_values.
    assert_eq!(ClapPluginKind::Instrument.as_str(), "instrument");
    assert_eq!(ClapPluginKind::Effect.as_str(), "effect");
    assert_eq!(
        ClapPluginKind::from_token("instrument"),
        Some(ClapPluginKind::Instrument)
    );
    assert_eq!(
        ClapPluginKind::from_token("effect"),
        Some(ClapPluginKind::Effect)
    );
    assert_eq!(ClapPluginKind::from_token("unknown"), None);

    let sanitized =
        ClapSlotRecord::sanitize_remote_values([f32::NAN, f32::INFINITY, -2.0, 2.5, 0.25, 0.75]);
    assert_eq!(sanitized[2], 0.0);
    assert_eq!(sanitized[3], 1.0);
    assert_eq!(sanitized[4], 0.25);
    assert_eq!(sanitized[5], 0.75);

    // prophet6.rs: Prophet6Owner::label & Default impls.
    assert_eq!(Prophet6Owner::None.label(), "NONE");
    assert_eq!(Prophet6Owner::Master.label(), "MASTER");
    if let (Some(r), Some(t)) = (RackId::new(0), TrackId::new(3)) {
        assert_eq!(Prophet6Owner::Rack(r).label(), "R01");
        assert_eq!(Prophet6Owner::Track(r, t).label(), "R01·T04");
    }
    assert_eq!(Prophet6CalState::default(), Prophet6CalState::new());
    let mut p6 = Prophet6State::default();
    assert!(!p6.set_param(99, 0.5));

    // sync.rs: ChordMode::label, ScaleChordConfig::default/sanitized, As1NrpnParam.
    for mode in ChordMode::ALL {
        assert!(!mode.label().is_empty());
    }
    let sc_def = ScaleChordConfig::default();
    assert_eq!(sc_def, ScaleChordConfig::new());
    let sc_low = ScaleChordConfig {
        octave: -9,
        ..sc_def
    }
    .sanitized();
    assert_eq!(sc_low.octave, -2);
    for param in As1NrpnParam::ALL {
        assert_eq!(param.param_number(), param.nrpn_param());
    }

    // lib.rs: UndoLog surface & AppModel catalog/saved_unix_ms.
    let mut undo = UndoLog::new();
    assert_eq!(undo.evicted_count(), 0);
    let initial_id = undo.state_id();
    undo.touch();
    assert_eq!(undo.state_id(), initial_id.wrapping_add(1));
    undo.seal();
    undo.clear_redo();
    undo.mark_clean_at(undo.state_id());

    let app = AppModel::new();
    let catalog = app.fx_picker_catalog(FxPickerTab::All, FxCategoryChip::All);
    assert!(!catalog.is_empty());
    let snap = app.snapshot();
    assert!(!snap
        .fx_picker_catalog(FxPickerTab::All, FxCategoryChip::All)
        .is_empty());
    assert_eq!(app.saved_unix_ms(), 0);
}

#[test]
fn w1_c12_model_presets_prefs_and_storage_lease_error_paths() {
    use sp16_model::cbor::{encode_cbor, CborError, CborValue};
    use sp16_model::prefs::MachinePrefsStore;
    use sp16_model::presets::{
        PresetError, MAX_PRESET_FILE_BYTES, MAX_PRESET_OPAQUE_STATE_BYTES, PRESET_MAGIC,
        PRESET_SCHEMA_VERSION,
    };
    use sp16_model::storage_lease::{
        NoopStorageOsBackend, StorageExportTarget, StorageLease, StorageLeaseError,
        StorageLeasePhase, StorageOsBackend, StorageUnmountFlags,
    };

    // 1. PresetError From impls & FxPreset CBOR encode/decode error branches.
    let cbor_err: PresetError = CborError::UnexpectedEof.into();
    assert_eq!(cbor_err, PresetError::Cbor(CborError::UnexpectedEof));
    let io_err: PresetError = std::io::Error::new(std::io::ErrorKind::NotFound, "missing").into();
    assert_eq!(io_err, PresetError::Io(std::io::ErrorKind::NotFound));

    let bad_name = FxPreset::new("", "Filter", FxDescriptorId::STOCK_FILTER, [0.5; 6]);
    assert_eq!(
        bad_name.encode_cbor_bytes(),
        Err(PresetError::InvalidField("name"))
    );

    let big_opaque = FxPreset::new("Big", "Plugin", FxDescriptorId::STOCK_FILTER, [0.5; 6])
        .with_clap_state("org.test.big", vec![0u8; MAX_PRESET_OPAQUE_STATE_BYTES + 1]);
    assert_eq!(
        big_opaque.encode_cbor_bytes(),
        Err(PresetError::FileTooLarge)
    );

    assert_eq!(
        FxPreset::decode_cbor_bytes(&vec![0u8; MAX_PRESET_FILE_BYTES + 1]),
        Err(PresetError::FileTooLarge)
    );
    if let Ok(non_map) = encode_cbor(&CborValue::Unsigned(42)) {
        assert_eq!(
            FxPreset::decode_cbor_bytes(&non_map),
            Err(PresetError::InvalidField("root"))
        );
    }
    if let Ok(bad_magic) = encode_cbor(&CborValue::Map(vec![(
        CborValue::Text("magic".to_owned()),
        CborValue::Text("WRONG".to_owned()),
    )])) {
        assert_eq!(
            FxPreset::decode_cbor_bytes(&bad_magic),
            Err(PresetError::InvalidMagic)
        );
    }
    if let Ok(bad_ver) = encode_cbor(&CborValue::Map(vec![
        (
            CborValue::Text("magic".to_owned()),
            CborValue::Text(PRESET_MAGIC.to_owned()),
        ),
        (
            CborValue::Text("version".to_owned()),
            CborValue::Unsigned(PRESET_SCHEMA_VERSION + 99),
        ),
    ])) {
        assert_eq!(
            FxPreset::decode_cbor_bytes(&bad_ver),
            Err(PresetError::UnsupportedVersion(PRESET_SCHEMA_VERSION + 99))
        );
    }
    if let Ok(empty_name_cbor) = encode_cbor(&CborValue::Map(vec![
        (
            CborValue::Text("magic".to_owned()),
            CborValue::Text(PRESET_MAGIC.to_owned()),
        ),
        (
            CborValue::Text("version".to_owned()),
            CborValue::Unsigned(PRESET_SCHEMA_VERSION),
        ),
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text(String::new()),
        ),
    ])) {
        assert_eq!(
            FxPreset::decode_cbor_bytes(&empty_name_cbor),
            Err(PresetError::InvalidField("name"))
        );
    }
    if let Ok(bad_params_cbor) = encode_cbor(&CborValue::Map(vec![
        (
            CborValue::Text("magic".to_owned()),
            CborValue::Text(PRESET_MAGIC.to_owned()),
        ),
        (
            CborValue::Text("version".to_owned()),
            CborValue::Unsigned(PRESET_SCHEMA_VERSION),
        ),
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text("BadParams".to_owned()),
        ),
        (
            CborValue::Text("descriptor".to_owned()),
            CborValue::Unsigned(1),
        ),
        (
            CborValue::Text("params".to_owned()),
            CborValue::Array(vec![CborValue::Float64(0.5)]),
        ),
    ])) {
        assert_eq!(
            FxPreset::decode_cbor_bytes(&bad_params_cbor),
            Err(PresetError::InvalidField("params"))
        );
    }

    // PresetStore filesystem error & symlink guards.
    let dir = std::env::temp_dir().join(format!("sp16_c12_presets_prefs_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    assert!(fs::create_dir_all(&dir).is_ok());

    let missing_dir = dir.join("does_not_exist");
    assert_eq!(PresetStore::list_presets(&missing_dir), Ok(Vec::new()));
    assert_eq!(
        PresetStore::save_preset(&dir, &bad_name),
        Err(PresetError::InvalidField("name"))
    );
    assert_eq!(
        PresetStore::rename_preset(&dir, "../escape.preset", "Ok"),
        Err(PresetError::InvalidPath)
    );
    assert_eq!(
        PresetStore::delete_preset(&dir, "../escape.preset"),
        Err(PresetError::InvalidPath)
    );

    let big_file = dir.join("oversized.preset");
    assert!(fs::write(&big_file, vec![0u8; MAX_PRESET_FILE_BYTES + 1]).is_ok());
    assert_eq!(
        PresetStore::load_preset(&big_file),
        Err(PresetError::FileTooLarge)
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link_file = dir.join("link.preset");
        assert!(symlink(&big_file, &link_file).is_ok());
        assert_eq!(
            PresetStore::load_preset(&link_file),
            Err(PresetError::SymlinkNotAllowed)
        );
        assert_eq!(
            PresetStore::delete_preset(&dir, "link.preset"),
            Err(PresetError::SymlinkNotAllowed)
        );

        let link_dir = dir.join("dir_link");
        assert!(symlink(&dir, &link_dir).is_ok());
        assert_eq!(
            PresetStore::list_presets(&link_dir),
            Err(PresetError::SymlinkNotAllowed)
        );
        let good = FxPreset::new("Valid", "Filter", FxDescriptorId::STOCK_FILTER, [0.5; 6]);
        assert_eq!(
            PresetStore::save_preset(&link_dir, &good),
            Err(PresetError::SymlinkNotAllowed)
        );

        // MachinePrefsStore symlink, directory, and oversized file rejections.
        let mut prefs = MachinePrefsStore::new();
        prefs.set_list("recent", ["a", "b"]);
        prefs.set_list("recent", ["a", "b"]);
        assert!(prefs.is_dirty());
        assert!(prefs.save_atomic(&link_file).is_err());
        assert!(prefs.save_atomic(&dir).is_err());
        assert!(MachinePrefsStore::load_from_file(&link_file).is_err());
        let big_prefs = dir.join("big_prefs.cbor");
        assert!(fs::write(&big_prefs, vec![0u8; 300 * 1024]).is_ok());
        assert!(MachinePrefsStore::load_from_file(&big_prefs).is_err());
    }

    // 2. StorageLease invalid transitions & fail-closed backend error propagation.
    let mut lease = StorageLease::default();
    assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);
    assert!(matches!(
        lease.begin_reclaim(),
        Err(StorageLeaseError::InvalidTransition { .. })
    ));
    assert!(matches!(
        lease.complete_remount(),
        Err(StorageLeaseError::InvalidTransition { .. })
    ));
    assert!(matches!(
        lease.cancel_quiesce(),
        Err(StorageLeaseError::InvalidTransition { .. })
    ));
    assert_eq!(lease.begin_quiesce(), Ok(()));
    assert!(matches!(
        lease.begin_quiesce(),
        Err(StorageLeaseError::InvalidTransition { .. })
    ));
    assert_eq!(lease.cancel_quiesce(), Ok(()));

    let mut noop = NoopStorageOsBackend::default();
    assert_eq!(
        noop.unmount(
            "/mnt/sp16",
            StorageUnmountFlags {
                force_detach_mnt_detach: true,
            }
        ),
        Err(StorageLeaseError::ForbiddenMntDetach)
    );
    assert_eq!(
        lease.export_usb_with_backend("/mnt/sp16", "/dev/mmcblk0p1", true, &mut noop),
        Err(StorageLeaseError::WalInFlight)
    );

    #[derive(Copy, Clone)]
    enum FailStep {
        Sync,
        RemountRo,
        Unmount,
        BindLun,
        UnbindLun,
        RemountRw,
    }
    struct FailingBackend(FailStep);
    impl StorageOsBackend for FailingBackend {
        fn sync_all(&mut self) -> Result<(), StorageLeaseError> {
            if matches!(self.0, FailStep::Sync) {
                return Err(StorageLeaseError::BackendIo("sync".to_owned()));
            }
            Ok(())
        }
        fn remount_readonly(&mut self, _mp: &str) -> Result<(), StorageLeaseError> {
            if matches!(self.0, FailStep::RemountRo) {
                return Err(StorageLeaseError::BackendIo("ro".to_owned()));
            }
            Ok(())
        }
        fn unmount(
            &mut self,
            _mp: &str,
            _flags: StorageUnmountFlags,
        ) -> Result<(), StorageLeaseError> {
            if matches!(self.0, FailStep::Unmount) {
                return Err(StorageLeaseError::BackendIo("umount".to_owned()));
            }
            Ok(())
        }
        fn bind_usb_lun(&mut self, _t: &StorageExportTarget) -> Result<(), StorageLeaseError> {
            if matches!(self.0, FailStep::BindLun) {
                return Err(StorageLeaseError::BackendIo("bind".to_owned()));
            }
            Ok(())
        }
        fn unbind_usb_lun(&mut self) -> Result<(), StorageLeaseError> {
            if matches!(self.0, FailStep::UnbindLun) {
                return Err(StorageLeaseError::BackendIo("unbind".to_owned()));
            }
            Ok(())
        }
        fn remount_readwrite(&mut self, _mp: &str) -> Result<(), StorageLeaseError> {
            if matches!(self.0, FailStep::RemountRw) {
                return Err(StorageLeaseError::BackendIo("rw".to_owned()));
            }
            Ok(())
        }
        fn is_usb_host_configured(&self) -> bool {
            false
        }
    }

    for step in [FailStep::Sync, FailStep::RemountRo, FailStep::Unmount] {
        let mut l = StorageLease::new();
        let mut b = FailingBackend(step);
        assert!(l.safe_eject_with_backend("/mnt/sp16", &mut b).is_err());
        assert_eq!(l.phase(), StorageLeasePhase::Faulted);
    }
    {
        let mut l = StorageLease::new();
        let mut b = FailingBackend(FailStep::BindLun);
        assert!(l
            .export_usb_with_backend("/mnt/sp16", "/dev/mmcblk0p1", false, &mut b)
            .is_err());
        assert_eq!(l.phase(), StorageLeasePhase::Faulted);
    }
    for step in [FailStep::UnbindLun, FailStep::RemountRw] {
        let mut l = StorageLease::new();
        assert!(l
            .export_usb_with_backend("/mnt/sp16", "/dev/mmcblk0p1", false, &mut noop)
            .is_ok());
        let mut b = FailingBackend(step);
        assert!(l.reclaim_with_backend("/mnt/sp16", &mut b).is_err());
        assert_eq!(l.phase(), StorageLeasePhase::Faulted);
    }

    let _ = fs::remove_dir_all(&dir);
}
