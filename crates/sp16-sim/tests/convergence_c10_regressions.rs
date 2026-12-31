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
