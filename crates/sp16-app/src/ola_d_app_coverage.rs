#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::hil_probe::{
    parse_sched_rt_runtime_us, parse_sdma_bool_param, parse_ssi_fifo_errors,
    probe_kernel_audio_telemetry, run_hil_probe,
};
use crate::lifecycle::{
    build_clean_exit_frame, execute_clean_exit, BootContractEnv, StandbyHandoff, StandbyRefusal,
    TestFaultKind, DEFAULT_NEXT_PATH, EXPECTED_RED_09_TEARDOWN_ORDER, STANDBY_EXIT_CODE,
};
use crate::self_check::{run_self_check, SELF_CHECK_COUNT};
use crate::telemetry_log::{
    copy_snapshot_to_stick, read_proc_rss_kb, validate_telemetry_dir, write_app_status_json,
    AppStatusSnapshot, TelemetryChannel, TelemetryKind, TelemetryRecord, TelemetrySnapshot,
    TelemetryStatus, TelemetryWriter, DEFAULT_MAX_FILES, DEFAULT_MAX_FILE_BYTES,
    TELEMETRY_CHANNEL_CAP,
};
use crate::wav_kit::{
    compute_waveform_peaks_i8, is_supported_audio_filename, load_audio_file_budgeted,
    load_starter_kit_and_samples, parse_wav_header, probe_audio_header_file, rescan_clap_plugins,
    rescan_clap_plugins_with_quarantine, resolve_browser_root, safe_join_browser_path,
    scan_browser_directory, scan_projects_dir, scan_samples_dir, scrub_pcm_sample,
    starter_groove_steps, synthesize_starter_pad, SampleLibrary, WavError, STARTER_KIT_PAD_COUNT,
    STARTER_KIT_SPECS, STARTER_SAMPLE_RATE_HZ, USB_STORAGE_CANDIDATE_ROOTS,
};
use sp16_core::MemoryBudget;
use sp16_model::{BrowserSortOrder, BrowserStorageRoot};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let pid = std::process::id();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("sp16_ola_d_{tag}_{pid}_{seq}_{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_wav_pcm16(path: &Path, sr: u32, channels: u16, samples: &[i16]) {
    let bits: u16 = 16;
    let block_align = channels * (bits / 8);
    let byte_rate = sr * u32::from(block_align);
    let data_len = (samples.len() * 2) as u32;
    let riff_len = 36 + data_len;
    let mut buf = Vec::with_capacity(44 + samples.len() * 2);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_len.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&channels.to_le_bytes());
    buf.extend_from_slice(&sr.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    fs::write(path, buf).unwrap();
}

fn write_wav_pcm24_mono(path: &Path, sr: u32, samples: &[i32]) {
    let channels: u16 = 1;
    let bits: u16 = 24;
    let block_align = channels * (bits / 8);
    let byte_rate = sr * u32::from(block_align);
    let data_len = (samples.len() * 3) as u32;
    let riff_len = 36 + data_len;
    let mut buf = Vec::new();
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_len.to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&channels.to_le_bytes());
    buf.extend_from_slice(&sr.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = *s;
        let bytes = [
            (v & 0xFF) as u8,
            ((v >> 8) & 0xFF) as u8,
            ((v >> 16) & 0xFF) as u8,
        ];
        buf.extend_from_slice(&bytes);
    }
    fs::write(path, buf).unwrap();
}

fn write_wav_f32_mono(path: &Path, sr: u32, samples: &[f32]) {
    let channels: u16 = 1;
    let bits: u16 = 32;
    let block_align = channels * (bits / 8);
    let byte_rate = sr * u32::from(block_align);
    let data_len = (samples.len() * 4) as u32;
    let riff_len = 36 + data_len;
    let mut buf = Vec::new();
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_len.to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    buf.extend_from_slice(&channels.to_le_bytes());
    buf.extend_from_slice(&sr.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    fs::write(path, buf).unwrap();
}

// ---------------------------------------------------------------------------
// hil_probe
// ---------------------------------------------------------------------------

#[test]
fn hil_probe_runs_without_hardware_and_is_non_destructive() {
    // On host/CI there is no SP-16 hardware; probe must still complete Ok (informational)
    // and must never touch /dev/* or /sys/* destructively.
    let res = run_hil_probe();
    assert!(
        res.is_ok(),
        "hil_probe should be informational-only: {res:?}"
    );
}

#[test]
fn hil_probe_repeated_runs_are_stable() {
    assert!(run_hil_probe().is_ok());
    assert!(run_hil_probe().is_ok());
}

// ---------------------------------------------------------------------------
// lifecycle
// ---------------------------------------------------------------------------

#[test]
fn lifecycle_build_clean_exit_frame_menu_and_poweroff() {
    let (sealed_menu, swab_menu, crc_menu) = build_clean_exit_frame("menu").unwrap();
    assert_eq!(sealed_menu[0], sp16_core::PANEL_TX_HEADER);
    assert_eq!(sealed_menu[sp16_core::PANEL_TX_HARD_MUTE_IDX], 1);
    assert_eq!(sealed_menu[sp16_core::PANEL_TX_STANDBY_ACK_IDX], 0);
    assert_eq!(
        sealed_menu[sp16_core::PANEL_TX_DIMMER_IDX],
        sp16_core::SPI_DIMMER_MIN
    );
    assert_eq!(
        sealed_menu[sp16_core::PANEL_TX_SYNC_IDX],
        sp16_core::PANEL_TX_SYNC_MARKER
    );
    let crc_wire = u16::from_le_bytes([sealed_menu[124], sealed_menu[125]]);
    assert_eq!(crc_menu, crc_wire);
    assert_eq!(sp16_core::unswab32_rx(&swab_menu), sealed_menu);

    let (sealed_off, _swab_off, _crc_off) = build_clean_exit_frame("poweroff").unwrap();
    assert_eq!(sealed_off[sp16_core::PANEL_TX_HARD_MUTE_IDX], 1);
    assert_eq!(sealed_off[sp16_core::PANEL_TX_STANDBY_ACK_IDX], 1);
}

#[test]
fn lifecycle_build_clean_exit_frame_rejects_invalid_target() {
    let err = build_clean_exit_frame("REBOOT").unwrap_err();
    assert!(err.contains("invalid"));
    let err = build_clean_exit_frame("").unwrap_err();
    assert!(err.contains("invalid"));
}

#[test]
fn lifecycle_execute_clean_exit_writes_next_and_reports() {
    let dir = temp_dir("life_exit");
    let next = dir.join("sp16-next");
    let next_str = next.to_str().unwrap();

    let report = execute_clean_exit("menu", next_str).unwrap();
    assert!(report.hard_mute);
    assert!(!report.standby_ack);
    assert_eq!(report.alsa_order, EXPECTED_RED_09_TEARDOWN_ORDER);
    assert_eq!(fs::read_to_string(&next).unwrap(), "menu\n");

    let report2 = execute_clean_exit("poweroff", next_str).unwrap();
    assert!(report2.hard_mute);
    assert!(report2.standby_ack);
    // LIF-01: poweroff is never written to /run/sp16-next (init would
    // treat the token as an app id); previous contents remain.
    assert_eq!(fs::read_to_string(&next).unwrap(), "menu\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn lifecycle_execute_clean_exit_rejects_bad_targets_and_paths() {
    let dir = temp_dir("life_bad");
    let next = dir.join("sp16-next");
    let next_str = next.to_str().unwrap();

    assert!(execute_clean_exit("BAD", next_str).is_err());
    assert!(execute_clean_exit("menu", "").is_err());
    // forbidden device path (ZERO-FLASH guard)
    assert!(execute_clean_exit("menu", concat!("/dev/", "mtd0")).is_err());
    assert!(execute_clean_exit("menu", concat!("/dev/", "watchdog")).is_err());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn lifecycle_test_fault_kind_parse() {
    assert_eq!(TestFaultKind::parse("abort"), Some(TestFaultKind::Abort));
    assert_eq!(TestFaultKind::parse("panic"), Some(TestFaultKind::Panic));
    assert_eq!(TestFaultKind::parse(""), None);
    assert_eq!(TestFaultKind::parse("SIGSEGV"), None);
}

#[test]
fn lifecycle_standby_handoff_success_and_receipt() {
    let dir = temp_dir("standby_ok");
    let receipt = dir.join("standby.ready");
    let handoff = StandbyHandoff::with_receipt_path(&receipt);
    assert!(handoff.offered());
    let mut persisted = false;
    let res = handoff.prepare(|| {
        persisted = true;
        Ok(())
    });
    assert_eq!(res, Ok(STANDBY_EXIT_CODE));
    assert!(persisted);
    assert!(receipt.exists());
    let body = fs::read_to_string(&receipt).unwrap();
    assert!(body.is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn lifecycle_standby_handoff_persist_fail_blocks_receipt() {
    let dir = temp_dir("standby_fail");
    let receipt = dir.join("standby.ready");
    let handoff = StandbyHandoff::from_handoff_path(&receipt);
    let res = handoff.prepare(|| Err("boom".to_string()));
    assert!(matches!(res, Err(StandbyRefusal::PersistFailed(_))));
    assert!(
        !receipt.exists(),
        "receipt must not be written on persist failure"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn lifecycle_standby_handoff_path_validation_errors() {
    let none = StandbyHandoff::with_path(None);
    assert_eq!(none.prepare(|| Ok(())), Err(StandbyRefusal::NoHandoffPath));

    let rel = StandbyHandoff::from_path("relative/receipt");
    assert_eq!(rel.prepare(|| Ok(())), Err(StandbyRefusal::RelativePath));

    let forbidden = StandbyHandoff::with_handoff_path(concat!("/dev/", "mtd0"));
    assert_eq!(
        forbidden.prepare(|| Ok(())),
        Err(StandbyRefusal::ForbiddenFlashPath)
    );
}

#[test]
fn lifecycle_standby_handoff_env_default_and_constructors() {
    std::env::remove_var("BOOTMENU_STANDBY_READY");
    let h = StandbyHandoff::new();
    assert!(!h.offered());
    assert_eq!(h.prepare(|| Ok(())), Err(StandbyRefusal::NoHandoffPath));

    let dir = temp_dir("standby_env");
    let p = dir.join("rdy");
    std::env::set_var("BOOTMENU_STANDBY_READY", &p);
    let h2 = StandbyHandoff::from_env();
    assert!(h2.offered());
    std::env::remove_var("BOOTMENU_STANDBY_READY");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn lifecycle_constants_sane() {
    assert_eq!(DEFAULT_NEXT_PATH, "/run/sp16-next");
    assert_eq!(STANDBY_EXIT_CODE, 76);
    assert_eq!(EXPECTED_RED_09_TEARDOWN_ORDER.len(), 5);
    assert!(EXPECTED_RED_09_TEARDOWN_ORDER[0].contains("ak4452"));
    assert!(EXPECTED_RED_09_TEARDOWN_ORDER[4].contains("ak4458"));
}

// ---------------------------------------------------------------------------
// self_check
// ---------------------------------------------------------------------------

#[test]
fn self_check_runs_and_passes_on_host() {
    // self_check exercises pure in-process invariants (guards, parsers, render, etc.)
    // and should pass on a normal Linux host without hardware.
    let res = run_self_check();
    assert!(res.is_ok(), "self_check failed: {res:?}");
}

#[test]
fn self_check_constant_matches_expected() {
    assert_eq!(SELF_CHECK_COUNT, 12);
}

// ---------------------------------------------------------------------------
// wav_kit helpers & parsing
// ---------------------------------------------------------------------------

#[test]
fn wav_scrub_and_waveform_peaks() {
    assert_eq!(scrub_pcm_sample(f32::NAN), 0.0);
    assert_eq!(scrub_pcm_sample(f32::INFINITY), 0.0);
    assert_eq!(scrub_pcm_sample(f32::NEG_INFINITY), 0.0);
    assert_eq!(scrub_pcm_sample(0.0), 0.0); // subnormal-ish zero treated as 0
    assert_eq!(scrub_pcm_sample(2.0), 1.0);
    assert_eq!(scrub_pcm_sample(-2.0), -1.0);
    assert!((scrub_pcm_sample(0.5) - 0.5).abs() < 1e-6);

    let left = vec![0.0, 0.5, -0.5, 1.0, -1.0, 0.25];
    let right = vec![0.0, -0.5, 0.5, -1.0, 1.0, -0.25];
    let peaks = compute_waveform_peaks_i8(&left, &right, 3);
    assert_eq!(peaks.len(), 3);
    for (lo, hi) in &peaks {
        assert!(*lo <= *hi);
        let _ = *hi;
    }
    // empty
    let empty: Vec<(i8, i8)> = compute_waveform_peaks_i8(&[], &[], 8);
    assert!(empty.is_empty());
}

#[test]
fn wav_is_supported_audio_filename() {
    assert!(is_supported_audio_filename("kick.WAV"));
    assert!(is_supported_audio_filename("pad.aif"));
    assert!(is_supported_audio_filename("pad.aiff"));
    assert!(is_supported_audio_filename("pad.aifc"));
    assert!(is_supported_audio_filename("loop.flac"));
    assert!(!is_supported_audio_filename("notes.txt"));
    assert!(!is_supported_audio_filename("image.png"));
}

#[test]
fn wav_parse_header_and_decode_pcm16_mono() {
    let dir = temp_dir("wav16");
    let p = dir.join("tone.wav");
    // 100 frames of a simple ramp
    let samples: Vec<i16> = (0..100).map(|i| (i * 100) as i16).collect();
    write_wav_pcm16(&p, 44100, 1, &samples);
    let bytes = fs::read(&p).unwrap();
    let hdr = parse_wav_header(&bytes).unwrap();
    assert_eq!(hdr.sample_rate_hz, 44100);
    assert_eq!(hdr.channels, 1);
    assert_eq!(hdr.bits_per_sample, 16);
    assert_eq!(hdr.frame_count, 100);
    assert!(hdr.duration_ms > 0);

    // probe via file API
    let meta = probe_audio_header_file(&p).unwrap();
    assert_eq!(meta.sample_rate_hz, 44100);
    assert_eq!(meta.channels, 1);
    assert!(meta.duration_ms > 0);

    // load via budgeted loader
    let budget = Arc::new(MemoryBudget::new());
    let loaded = load_audio_file_budgeted(&p, Arc::clone(&budget)).unwrap();
    assert_eq!(loaded.sample_rate_hz, 44100);
    assert_eq!(loaded.channels, 1);
    assert_eq!(loaded.frame_count, 100);
    assert!(!loaded.waveform_peaks.is_empty());
    assert!(loaded.disk_streamer.is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn wav_parse_header_pcm24_and_f32() {
    let dir = temp_dir("wav24f");
    let p24 = dir.join("s24.wav");
    write_wav_pcm24_mono(&p24, 22050, &[0, 1000, -1000, 8388607, -8388608]);
    let b24 = fs::read(&p24).unwrap();
    let h24 = parse_wav_header(&b24).unwrap();
    assert_eq!(h24.bits_per_sample, 24);
    assert_eq!(h24.frame_count, 5);

    let p32 = dir.join("sf32.wav");
    write_wav_f32_mono(&p32, 48000, &[0.0, 0.5, -0.5, 1.0, -1.0]);
    let b32 = fs::read(&p32).unwrap();
    let h32 = parse_wav_header(&b32).unwrap();
    assert_eq!(h32.bits_per_sample, 32);
    assert_eq!(h32.sample_rate_hz, 48000);

    let m32 = probe_audio_header_file(&p32).unwrap();
    assert_eq!(m32.sample_rate_hz, 48000);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn wav_invalid_and_corrupt_handling() {
    let dir = temp_dir("wavbad");
    // too small
    let small = dir.join("small.wav");
    fs::write(&small, b"RIFF").unwrap();
    assert!(matches!(
        parse_wav_header(b"RIFF"),
        Err(WavError::InvalidHeader)
    ));
    assert!(probe_audio_header_file(&small).is_none());

    // bad magic
    let bad = dir.join("bad.wav");
    let mut bytes = vec![0u8; 64];
    bytes[0..4].copy_from_slice(b"NOPE");
    bytes[8..12].copy_from_slice(b"WAVE");
    fs::write(&bad, &bytes).unwrap();
    assert!(parse_wav_header(&bytes).is_err());
    assert!(probe_audio_header_file(&bad).is_none());

    // unsupported format
    let mut hdr = Vec::new();
    hdr.extend_from_slice(b"RIFF");
    hdr.extend_from_slice(&36u32.to_le_bytes());
    hdr.extend_from_slice(b"WAVEfmt ");
    hdr.extend_from_slice(&16u32.to_le_bytes());
    hdr.extend_from_slice(&7u16.to_le_bytes()); // unknown format
    hdr.extend_from_slice(&1u16.to_le_bytes());
    hdr.extend_from_slice(&44100u32.to_le_bytes());
    hdr.extend_from_slice(&88200u32.to_le_bytes());
    hdr.extend_from_slice(&2u16.to_le_bytes());
    hdr.extend_from_slice(&16u16.to_le_bytes());
    hdr.extend_from_slice(b"data");
    hdr.extend_from_slice(&0u32.to_le_bytes());
    assert!(matches!(
        parse_wav_header(&hdr),
        Err(WavError::InvalidHeader)
            | Err(WavError::UnsupportedFormat { .. })
            | Err(WavError::MissingDataChunk)
            | Err(WavError::TruncatedData)
    ));

    // nonexistent file
    assert!(probe_audio_header_file(&dir.join("nope.wav")).is_none());
    let budget = Arc::new(MemoryBudget::new());
    let Err(err) = load_audio_file_budgeted(&dir.join("nope.wav"), budget) else {
        panic!("expected Err");
    };
    assert!(matches!(err, WavError::Io));
    let _ = fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------
// wav_kit scanning / browser / kit / sample library
// ---------------------------------------------------------------------------

#[test]
fn wav_scan_samples_dir_finds_wavs_and_skips_junk() {
    let dir = temp_dir("scan");
    // valid wav
    let good = dir.join("kick.wav");
    write_wav_pcm16(&good, 44100, 1, &[0i16, 100, -100, 200]);
    // nested valid
    let sub = dir.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let nested = sub.join("snare.WAV");
    write_wav_pcm16(&nested, 22050, 1, &[1, 2, 3, 4]);
    // unsupported file
    fs::write(dir.join("readme.txt"), b"hi").unwrap();
    // hidden
    write_wav_pcm16(&dir.join(".hidden.wav"), 44100, 1, &[0, 1]);
    // corrupt wav
    fs::write(dir.join("bad.wav"), b"not a wav").unwrap();

    let scanned = scan_samples_dir(&dir);
    // should include kick.wav and sub/snare.WAV only
    let ids: Vec<String> = scanned.iter().map(|s| s.rel_id.clone()).collect();
    assert!(ids.iter().any(|s| s.contains("kick.wav")));
    assert!(ids.iter().any(|s| s.to_ascii_lowercase().contains("snare")));
    assert!(!ids.iter().any(|s| s.contains("readme")));
    assert!(!ids.iter().any(|s| s.contains("hidden")));
    assert!(!ids.iter().any(|s| s.contains("bad.wav")));

    for s in &scanned {
        assert!(s.abs_path.exists());
        let _ = s.entry.duration_ms;
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn wav_scan_browser_and_safe_join_and_projects() {
    let dir = temp_dir("browser");
    let root = dir.join("samples");
    fs::create_dir_all(root.join("drums")).unwrap();
    write_wav_pcm16(&root.join("drums").join("k.wav"), 44100, 1, &[0, 1, 2, 3]);
    fs::write(root.join("drums").join("note.txt"), b"x").unwrap();

    let entries = scan_browser_directory(
        &root,
        BrowserStorageRoot::Emmc,
        "",
        BrowserSortOrder::NameAsc,
        "",
        true,
    );
    assert!(!entries.is_empty());
    // should contain folder and/or file
    let has_k = entries
        .iter()
        .any(|e| e.name.to_ascii_lowercase().contains("k"));
    let has_drums = entries
        .iter()
        .any(|e| e.name.to_ascii_lowercase().contains("drums"));
    assert!(has_k || has_drums);

    // safe_join_browser_path blocks traversal
    let ok = safe_join_browser_path(&root, "drums/k.wav");
    assert!(ok.is_some());
    let bad = safe_join_browser_path(&root, "../escape.wav");
    assert!(bad.is_none());
    let bad2 = safe_join_browser_path(&root, "/etc/passwd");
    assert!(bad2.is_none());
    let bad3 = safe_join_browser_path(&root, "drums/../../x");
    assert!(bad3.is_none());

    // resolve_browser_root
    let data = dir.join("data");
    let emmc = resolve_browser_root(&data, BrowserStorageRoot::Emmc);
    let usb = resolve_browser_root(&data, BrowserStorageRoot::Usb);
    assert!(emmc.to_string_lossy().contains("samples"));
    assert!(usb.to_string_lossy().contains("usb") || !usb.to_string_lossy().is_empty());
    assert!(!USB_STORAGE_CANDIDATE_ROOTS.is_empty());

    // projects scan
    let proj_root = dir.join("projects");
    fs::create_dir_all(&proj_root).unwrap();
    fs::write(proj_root.join("song1.sixteen"), b"dummy").unwrap();
    fs::create_dir_all(proj_root.join("album.sixteen")).unwrap();
    fs::write(proj_root.join("ignore.txt"), b"x").unwrap();
    let projects = scan_projects_dir(&proj_root);
    assert!(!projects.is_empty());
    assert!(projects
        .iter()
        .any(|p| p.name.contains("song1") || p.name.contains("album")));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn wav_starter_kit_and_load_into_app() {
    // synth basics
    assert_eq!(STARTER_KIT_SPECS.len(), STARTER_KIT_PAD_COUNT);
    assert_eq!(STARTER_SAMPLE_RATE_HZ, 44_100);
    let d0 = synthesize_starter_pad(0);
    assert!(d0.frame_count > 0);
    assert_eq!(d0.sample_rate_hz, STARTER_SAMPLE_RATE_HZ);
    let peaks = d0.waveform_peaks_i8();
    assert!(!peaks.is_empty());

    let groove = starter_groove_steps();
    assert!(!groove.is_empty());

    // load starter kit into a fresh app + engine
    let dir = temp_dir("kit");
    let budget = Arc::new(MemoryBudget::new());
    let mut engine = sp16_audio::AudioEngine::new();
    let mut app = sp16_model::AppModel::new();
    let (report, _streamers) =
        load_starter_kit_and_samples(&dir, &mut app, &mut engine, &budget, true);
    assert!(report.starter_pads_loaded == STARTER_KIT_PAD_COUNT);
    let _ = report.disk_wavs_discovered;
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn wav_sample_library_loads_and_caches() {
    let dir = temp_dir("lib");
    let wav = dir.join("hit.wav");
    write_wav_pcm16(&wav, 44100, 1, &[100, -100, 200, -200, 0, 50]);

    let _budget = Arc::new(MemoryBudget::new());
    let lib = SampleLibrary::index_dir(&dir);
    assert!(!lib.is_empty());
    assert!(!lib.find_by_name("hit").is_empty());
    assert!(lib.entries().iter().any(|e| e.name.contains("hit")));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn wav_clap_rescan_empty_dir() {
    let dir = temp_dir("clap");
    let (plugins, scanned) = rescan_clap_plugins(std::slice::from_ref(&dir));
    assert_eq!(scanned, 0);
    assert!(plugins.is_empty());

    let budget = sp16_core::MemoryBudget::new();
    let mut ledger = sp16_audio::ClapQuarantineLedger::new();
    let (p2, s2) =
        rescan_clap_plugins_with_quarantine(std::slice::from_ref(&dir), &budget, &mut ledger);
    assert_eq!(s2, 0);
    assert!(p2.is_empty());
    let _ = fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------
// telemetry_log
// ---------------------------------------------------------------------------

#[test]
fn telemetry_record_and_json_line() {
    let rec = TelemetryRecord::now(TelemetryKind::Boot).with_detail("hello \"world\"\n\t");
    let line = rec.to_json_line();
    assert!(line.ends_with('\n'));
    assert!(line.contains("\"kind\":\"Boot\""));
    assert!(line.contains("hello"));
    assert!(line.contains("\\\"world\\\""));
    assert!(line.contains("\\n"));
    assert!(line.contains("ts_us"));
    let detail = rec.detail_bytes();
    assert!(!detail.is_empty());

    // default
    let d = TelemetryRecord::default();
    assert_eq!(d.kind, TelemetryKind::AudioTick);
    assert_eq!(d.detail_len, 0);
}

#[test]
fn telemetry_channel_push_pop_and_drop() {
    let ch = TelemetryChannel::with_capacity(2);
    let (tx, rx) = ch.split();
    assert_eq!(rx.dropped_records(), 0);
    let r1 = TelemetryRecord::now(TelemetryKind::MidiEvent);
    let r2 = TelemetryRecord::now(TelemetryKind::PanelEvent);
    let r3 = TelemetryRecord::now(TelemetryKind::Xrun);
    assert!(tx.try_push(r1));
    assert!(tx.try_push(r2));
    // channel full -> drop
    let pushed = tx.try_push(r3);
    assert!(!pushed);
    assert!(tx.dropped_records() >= 1);
    assert!(rx.try_pop().is_some());
    assert!(rx.try_pop().is_some());
    assert!(rx.try_pop().is_none());
    assert_eq!(rx.dropped_records(), tx.dropped_records());
}

#[test]
fn telemetry_validate_dir_rejects_forbidden_and_traversal() {
    // forbidden flash/device paths
    assert!(validate_telemetry_dir(Path::new(concat!("/dev/", "mtd0"))).is_err());
    assert!(validate_telemetry_dir(Path::new(concat!("/dev/", "mmcblk0p1"))).is_err());
    assert!(validate_telemetry_dir(Path::new(concat!("/dev/", "watchdog"))).is_err());
    assert!(validate_telemetry_dir(Path::new("/boot/telemetry")).is_err());
    assert!(validate_telemetry_dir(Path::new("/sys/telemetry")).is_err());
    assert!(validate_telemetry_dir(Path::new("/proc/telemetry")).is_err());
    // empty / traversal
    assert!(validate_telemetry_dir(Path::new("")).is_err());
    assert!(validate_telemetry_dir(Path::new("/tmp/../etc")).is_err());
    // ok path (non-forbidden)
    let dir = temp_dir("tel_ok");
    assert!(validate_telemetry_dir(&dir).is_ok());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn telemetry_writer_writes_jsonl_and_rotates() {
    let dir = temp_dir("tel_write");
    let ch = TelemetryChannel::new();
    let (tx, rx) = ch.split();
    let mut writer = TelemetryWriter::new(
        rx,
        Some(dir.clone()),
        256, // small to force rotation
        2,
        false,
    )
    .unwrap();

    for i in 0..20u32 {
        let rec = TelemetryRecord::now(TelemetryKind::AudioTick).with_detail(&format!("r{i}"));
        assert!(tx.try_push(rec));
    }
    let written = writer.drain();
    assert!(written >= 1);
    let status = writer.status();
    assert!(status.enabled);
    assert!(status.written_records >= 1);
    assert!(status.active_path.contains("sp16live-"));

    // files exist
    let mut found = 0;
    for entry in fs::read_dir(&dir).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().and_then(|s| s.to_str()) == Some("jsonl") {
            let body = fs::read_to_string(&p).unwrap();
            if !body.is_empty() {
                assert!(body.contains("\"kind\":\"AudioTick\""));
                found += 1;
            }
        }
    }
    assert!(found >= 1);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn telemetry_writer_fail_closed_on_unmounted_path() {
    // A path under a forbidden dir is rejected at construction
    let ch = TelemetryChannel::new();
    let (_tx, rx) = ch.split();
    let bad = Some(PathBuf::from(concat!("/dev/", "mtdblock0")));
    let res = TelemetryWriter::new(rx, bad, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_FILES, false);
    assert!(res.is_err());
}

#[test]
fn telemetry_writer_stdout_mode_no_dir() {
    let ch = TelemetryChannel::new();
    let (tx, rx) = ch.split();
    let mut writer =
        TelemetryWriter::new(rx, None, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_FILES, false).unwrap();
    // not enabled for file, stdout false => enabled false
    let st = writer.status();
    assert!(!st.enabled);
    // drain on empty is fine
    tx.try_push(TelemetryRecord::now(TelemetryKind::ThermalRam));
    let w = writer.drain();
    // no file and no stdout -> record not "written" to outputs but drain processes; count may be 0
    let st2 = writer.status();
    assert!(st2.io_errors == 0 || st2.dropped_records == 0);
    let _ = w;
}

#[test]
fn telemetry_snapshot_json_and_atomic_write_and_copy() {
    let dir = temp_dir("snap");
    let snap = TelemetrySnapshot {
        cpu_core_pct: [10, 20, 30, 40],
        cpu_pct: 25,
        dsp_load_pct: 33,
        xruns: 1,
        periods: 100,
        period_frames: 128,
        rss_kb: read_proc_rss_kb(),
        temp_c: 45.5,
        scene: 1,
        pattern: 2,
        audio_dropped: 0,
        midi_dropped: 0,
        panel_dropped: 0,
        sample_pool_bytes: 1024,
        voice_dropped_events: 0,
    };
    let json = snap.to_json();
    assert!(json.contains("\"cpu_pct\":25"));
    assert!(json.contains("\"dsp_load_pct\":33"));
    assert!(json.contains("\"temp_c\":45.5"));

    let path = dir.join("telemetry.json");
    snap.write_snapshot_atomic(&path).unwrap();
    let body = fs::read_to_string(&path).unwrap();
    assert!(body.contains("\"xruns\":1"));

    // copy to stick (a normal dir is fine; validation checks forbidden prefixes)
    let stick = dir.join("stick");
    fs::create_dir_all(&stick).unwrap();
    let copied = copy_snapshot_to_stick(&path, &stick).unwrap();
    assert!(copied.exists());
    let cbody = fs::read_to_string(&copied).unwrap();
    assert!(cbody.contains("\"cpu_pct\":25"));

    // invalid destination (forbidden) should error
    let bad = PathBuf::from(concat!("/dev/", "mtd0"));
    let err = copy_snapshot_to_stick(&path, &bad);
    assert!(err.is_err());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn telemetry_read_proc_rss_kb_sane() {
    let kb = read_proc_rss_kb();
    // on linux this should be > 0; on other envs 0 is acceptable (function is fail-safe)
    // just assert it doesn't panic and is a sane number
    assert!(kb < 10_000_000);
}

#[test]
fn telemetry_snapshot_defaults_and_status_default() {
    let s = TelemetrySnapshot::default();
    assert_eq!(s.cpu_pct, 0);
    assert_eq!(s.xruns, 0);
    let st = TelemetryStatus::default();
    assert!(!st.enabled);
    assert_eq!(st.written_records, 0);
    assert_eq!(std::hint::black_box(TELEMETRY_CHANNEL_CAP), 512);
    assert!(std::hint::black_box(DEFAULT_MAX_FILE_BYTES) >= 1024);
    assert!(std::hint::black_box(DEFAULT_MAX_FILES) >= 1);
}

#[test]
fn ola_d_app_wav_usb_lifecycle_and_telemetry_edges() {
    let dir = temp_dir("app_edges");

    // 1. parse_wav_header malformed edge cases
    assert!(parse_wav_header(&[]).is_err());
    assert!(parse_wav_header(b"NOTARIFFHEADER_AT_ALL_012345678901234567890123456789").is_err());
    let mut bad_wave = [0u8; 44];
    bad_wave[0..4].copy_from_slice(b"RIFF");
    bad_wave[8..12].copy_from_slice(b"XXXX");
    assert!(parse_wav_header(&bad_wave).is_err());

    // Valid WAV header with 0 channels / 0 sample rate rejected
    let mut bad_fmt = [0u8; 44];
    bad_fmt[0..4].copy_from_slice(b"RIFF");
    bad_fmt[4..8].copy_from_slice(&36u32.to_le_bytes());
    bad_fmt[8..12].copy_from_slice(b"WAVE");
    bad_fmt[12..16].copy_from_slice(b"fmt ");
    bad_fmt[16..20].copy_from_slice(&16u32.to_le_bytes());
    bad_fmt[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    bad_fmt[22..24].copy_from_slice(&0u16.to_le_bytes()); // 0 channels
    bad_fmt[36..40].copy_from_slice(b"data");
    assert!(parse_wav_header(&bad_fmt).is_err());

    // 2. probe_audio_header_file missing & malformed files
    let missing = dir.join("missing.wav");
    assert!(probe_audio_header_file(&missing).is_none());
    let corrupt = dir.join("corrupt.wav");
    fs::write(&corrupt, b"junk").unwrap();
    assert!(probe_audio_header_file(&corrupt).is_none());
    let valid_wav = dir.join("ok.wav");
    write_wav_pcm16(&valid_wav, 44_100, 2, &[100, -100, 200, -200, 300, -300]);
    let hdr = probe_audio_header_file(&valid_wav).expect("valid wav probe");
    assert_eq!(hdr.sample_rate_hz, 44_100);
    assert_eq!(hdr.channels, 2);

    // 3. StandbyHandoff::from_receipt_path
    let receipt = dir.join("standby.receipt");
    let handoff = StandbyHandoff::from_receipt_path(receipt.clone());
    assert_eq!(handoff.receipt_path, Some(receipt));

    // 4. TelemetrySnapshot forbidden path rejection
    let snap = TelemetrySnapshot::default();
    let forbidden_mtd = PathBuf::from(concat!("/dev/", "mtdblock0"));
    assert!(snap.write_snapshot_atomic(&forbidden_mtd).is_err());
    let forbidden_mmc = PathBuf::from(concat!("/dev/", "mmcblk0"));
    assert!(snap.write_snapshot_atomic(&forbidden_mmc).is_err());

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ola_d_app_clap_quarantine_and_telemetry_channel_coverage() {
    let dir = temp_dir("app_clap_telem");

    // 1. rescan_clap_plugins_with_quarantine with non-ELF/corrupt .clap files and nested dirs
    let plugins_dir = dir.join("plugins");
    let nested_dir = plugins_dir.join("vendor");
    fs::create_dir_all(&nested_dir).unwrap();
    fs::write(plugins_dir.join("bad_tiny.clap"), b"NOT_ELF").unwrap();
    fs::write(plugins_dir.join("readme.txt"), b"hello").unwrap();
    let mut bad_elf = [0u8; 64];
    bad_elf[0..4].copy_from_slice(b"\x7FELF");
    bad_elf[4] = 2; // ELF64 (wrong for armhf)
    fs::write(nested_dir.join("x86_64.clap"), bad_elf).unwrap();

    let budget = MemoryBudget::new();
    let mut ledger = sp16_audio::ClapQuarantineLedger::new();
    let (discovered, quarantined) = rescan_clap_plugins_with_quarantine(
        std::slice::from_ref(&plugins_dir),
        &budget,
        &mut ledger,
    );
    assert!(discovered.is_empty());
    let _ = quarantined;

    // 2. SampleLibrary nested directories + non-audio files + corrupt wavs
    let samples_dir = dir.join("samples");
    let sub_a = samples_dir.join("kicks");
    let sub_b = samples_dir.join("snares").join("acoustic");
    fs::create_dir_all(&sub_a).unwrap();
    fs::create_dir_all(&sub_b).unwrap();
    write_wav_pcm16(
        &sub_a.join("kick_909.wav"),
        44_100,
        1,
        &[500, -500, 250, -250],
    );
    write_wav_pcm16(
        &sub_b.join("snare_01.wav"),
        48_000,
        2,
        &[100, -100, 200, -200],
    );
    fs::write(sub_a.join("notes.txt"), b"ignore").unwrap();
    fs::write(sub_b.join("broken.wav"), b"bad").unwrap();
    let lib = SampleLibrary::index_dir(&samples_dir);
    assert!(lib.entries().len() >= 2);
    assert!(!lib.find_by_name("kick").is_empty());
    assert!(!lib.find_by_name("snare").is_empty());

    // 3. TelemetryChannel::sender + TelemetryRecord::to_json_line + TelemetryWriter file write
    let ch = TelemetryChannel::default();
    let tx_extra = ch.sender();
    let (_tx, rx) = ch.split();
    let rec = TelemetryRecord::now(TelemetryKind::ThermalRam);
    let json_line = rec.to_json_line();
    assert!(json_line.contains("\"ThermalRam\""));
    assert!(tx_extra.try_push(rec));

    let log_dir = dir.join("logs");
    let mut writer =
        TelemetryWriter::new(rx, Some(log_dir.clone()), 4096, 3, false).expect("open writer");
    assert_eq!(writer.drain(), 1);
    assert!(writer.status().written_records >= 1);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ola_d_app_self_check_hil_probe_and_wav_kit_edges() {
    // self_check: aggregate run covering all 12 internal invariant checks.
    assert_eq!(run_self_check(), Ok(()));
    assert_eq!(SELF_CHECK_COUNT, 12);

    // hil_probe: safe informational run (ZERO-FLASH, H-05, no hardware required).
    assert!(run_hil_probe().is_ok());

    let dir = temp_dir("self_hil_wav");
    let budget = Arc::new(MemoryBudget::new());

    // --- malformed / truncated WAV headers ---
    assert!(parse_wav_header(&[]).is_err());
    assert!(parse_wav_header(b"short").is_err());
    let mut bad_riff = [0u8; 44];
    bad_riff[0..4].copy_from_slice(b"RIFF");
    bad_riff[8..12].copy_from_slice(b"NOPE");
    assert!(parse_wav_header(&bad_riff).is_err());

    let wav_path = dir.join("ok.wav");
    write_wav_pcm16(&wav_path, 44_100, 1, &[1, 2, 3, 4, 5, 6, 7, 8]);
    let wav_bytes = fs::read(&wav_path).unwrap();

    // zero sample rate
    let mut zero_sr = wav_bytes.clone();
    zero_sr[24..28].copy_from_slice(&0u32.to_le_bytes());
    assert!(parse_wav_header(&zero_sr).is_err());
    // zero channels
    let mut zero_ch = wav_bytes.clone();
    zero_ch[22..24].copy_from_slice(&0u16.to_le_bytes());
    assert!(parse_wav_header(&zero_ch).is_err());
    // 3 channels (unsupported)
    let mut three_ch = wav_bytes.clone();
    three_ch[22..24].copy_from_slice(&3u16.to_le_bytes());
    assert!(parse_wav_header(&three_ch).is_err());
    // unsupported format tag
    let mut bad_fmt = wav_bytes.clone();
    bad_fmt[20..22].copy_from_slice(&2u16.to_le_bytes());
    assert!(parse_wav_header(&bad_fmt).is_err());
    // missing data chunk: overwrite the "data" chunk id magic.
    let mut no_data = wav_bytes.clone();
    let pos = no_data.windows(4).position(|w| w == b"data").unwrap();
    no_data[pos..pos + 4].copy_from_slice(b"junk");
    assert!(parse_wav_header(&no_data).is_err());

    // decode edges
    assert!(crate::wav_kit::decode_wav_bytes(&wav_bytes, &MemoryBudget::new()).is_ok());
    assert!(crate::wav_kit::decode_wav_bytes(b"short", &MemoryBudget::new()).is_err());
    // budget exceeded
    let reserve = sp16_core::BudgetPool::SamplePool.ceiling_bytes();
    let held = budget
        .try_reserve(sp16_core::BudgetPool::SamplePool, reserve)
        .unwrap();
    assert!(crate::wav_kit::decode_wav_bytes(&wav_bytes, &budget).is_err());
    drop(held);
    assert_eq!(budget.total_used(), 0);

    // --- load_audio_file_budgeted edge handling ---
    let missing = dir.join("missing.wav");
    assert!(matches!(
        load_audio_file_budgeted(&missing, Arc::clone(&budget)),
        Err(WavError::Io)
    ));
    let corrupt = dir.join("corrupt.wav");
    fs::write(&corrupt, b"not a wav").unwrap();
    assert!(matches!(
        load_audio_file_budgeted(&corrupt, Arc::clone(&budget)),
        Err(WavError::InvalidHeader)
    ));
    let truncated = dir.join("trunc.wav");
    fs::write(&truncated, &wav_bytes[..20]).unwrap();
    assert!(load_audio_file_budgeted(&truncated, Arc::clone(&budget)).is_err());
    #[cfg(unix)]
    {
        let link = dir.join("link.wav");
        let _ = std::os::unix::fs::symlink(&wav_path, &link);
        assert!(matches!(
            load_audio_file_budgeted(&link, Arc::clone(&budget)),
            Err(WavError::SymlinkNotAllowed)
        ));
    }
    assert!(matches!(
        load_audio_file_budgeted(&dir, Arc::clone(&budget)),
        Err(WavError::Io)
    ));

    // --- empty / nested directories ---
    let samples = dir.join("samples");
    let nested = samples.join("a").join("b");
    fs::create_dir_all(&nested).unwrap();
    write_wav_pcm16(&nested.join("x.wav"), 48_000, 2, &[10, -10, 20, -20]);
    write_wav_pcm16(&samples.join("y.WAV"), 44_100, 1, &[5, -5]);
    fs::write(samples.join("readme.txt"), b"x").unwrap();

    let scanned = scan_samples_dir(&samples);
    assert!(!scanned.is_empty());
    assert!(scanned.iter().any(|s| s.rel_id.ends_with("x.wav")));
    assert!(scan_samples_dir(&dir.join("nope")).is_empty());
    assert!(scan_samples_dir(&samples.join("y.WAV")).is_empty());

    // --- sample kit indexing + metadata clamping ---
    let lib = SampleLibrary::index_dir(&samples);
    assert!(!lib.is_empty());
    assert!(lib.len() >= 2);
    assert!(!lib.find_by_name("x").is_empty() || !lib.find_by_name("y").is_empty());
    if let Some(m) = lib.entries().iter().find(|m| m.name == "x.wav") {
        assert_eq!(m.sample_rate, 48_000);
        assert_eq!(m.channels, 2);
        assert!(m.frames > 0);
        assert_eq!(m.bpm_hint, None);
        assert_eq!(m.sha256_prefix.len(), 8);
        assert!(m.sha256_prefix.chars().all(|c| c.is_ascii_hexdigit()));
    }
    // probe_audio_header_file edges
    assert!(probe_audio_header_file(&missing).is_none());
    let probe = probe_audio_header_file(&wav_path).unwrap();
    assert_eq!(probe.sample_rate_hz, 44_100);
    assert_eq!(probe.channels, 1);

    // safe_join browser path edges
    assert_eq!(safe_join_browser_path(&samples, ""), Some(samples.clone()));
    assert!(safe_join_browser_path(&samples, "../etc").is_none());
    assert!(safe_join_browser_path(&samples, "a//b").is_none());
    assert!(safe_join_browser_path(&samples, "a/./b").is_none());

    // browser directory scan (cover sort/search branches)
    for order in [
        BrowserSortOrder::DirsFirst,
        BrowserSortOrder::NameAsc,
        BrowserSortOrder::NameDesc,
        BrowserSortOrder::DurationAsc,
        BrowserSortOrder::DurationDesc,
    ] {
        let _ = scan_browser_directory(&dir, BrowserStorageRoot::Emmc, "", order, "", false);
    }
    let _ = scan_browser_directory(
        &dir,
        BrowserStorageRoot::Emmc,
        "../escape",
        BrowserSortOrder::NameAsc,
        "",
        false,
    );

    // projects dir edges
    let projects = dir.join("projects");
    fs::create_dir_all(projects.join("alpha.sixteen")).unwrap();
    fs::write(projects.join("live.prj"), b"x").unwrap();
    let listed = scan_projects_dir(&projects);
    assert!(!listed.is_empty());
    assert!(scan_projects_dir(&dir.join("no_projects")).is_empty());

    // resolve browser root
    assert_eq!(
        resolve_browser_root(&dir, BrowserStorageRoot::Emmc),
        dir.join("samples")
    );

    // waveform peaks + scrub edges
    assert!(compute_waveform_peaks_i8(&[], &[], 256).is_empty());
    let peaks = compute_waveform_peaks_i8(
        &[0.5, -0.5, f32::NAN, 2.5],
        &[-0.5, 0.5, f32::INFINITY, -2.5],
        0,
    );
    assert_eq!(peaks.len(), 1);
    let many = compute_waveform_peaks_i8(
        &[0.5, -0.5, f32::NAN, 2.5],
        &[-0.5, 0.5, f32::INFINITY, -2.5],
        100_000,
    );
    assert_eq!(many.len(), 4);
    assert_eq!(scrub_pcm_sample(f32::NAN), 0.0);
    assert_eq!(scrub_pcm_sample(f32::NEG_INFINITY), 0.0);
    assert_eq!(scrub_pcm_sample(f32::from_bits(1)), 0.0);
    assert_eq!(scrub_pcm_sample(2.0), 1.0);
    assert_eq!(scrub_pcm_sample(-2.0), -1.0);

    // starter kit indexing + metadata clamping
    let pad = synthesize_starter_pad(0);
    assert!(pad.frame_count > 1_000);
    let mut peak = 0.0f32;
    for &s in pad.left.iter().chain(pad.right.iter()) {
        assert!(s.is_finite());
        assert!((-1.0..=1.0).contains(&s));
        peak = peak.max(s.abs());
    }
    assert!(peak > 0.15);

    let kit_root = dir.join("kit");
    let kit_samples = kit_root.join("samples");
    fs::create_dir_all(&kit_samples).unwrap();
    let mut model = sp16_model::AppModel::new();
    let mut engine = sp16_audio::AudioEngine::new();
    let (report, _streamers) = load_starter_kit_and_samples(
        &kit_root,
        &mut model,
        &mut engine,
        &Arc::new(MemoryBudget::new()),
        false,
    );
    assert_eq!(report.starter_pads_loaded, 16);
    assert_eq!(report.disk_wavs_discovered, 0);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn wave_h1_h4_boot_contract_status_json_and_gc320_cli() {
    // is_forbidden_pioneer_stock_path
    assert!(crate::wav_kit::is_forbidden_pioneer_stock_path(
        std::path::Path::new("/mnt/emmc/PIONEER DJ SAMPLER/x")
    ));
    assert!(!crate::wav_kit::is_forbidden_pioneer_stock_path(
        std::path::Path::new("/mnt/emmc/sp16live")
    ));
    assert!(!crate::wav_kit::is_forbidden_pioneer_stock_path(
        std::path::Path::new("/mnt/sp16/sp16live")
    ));

    // BootContractEnv
    let env = BootContractEnv::from_env();
    let _ = env.primary_data_dir();
    assert_eq!(BootContractEnv::resolve_next_target("menu"), "menu");
    // LIF-01: "poweroff" must never be emitted as a /run/sp16-next token.
    assert_eq!(BootContractEnv::resolve_next_target("poweroff"), "menu");
    assert_eq!(BootContractEnv::resolve_next_target("sp16live"), "sp16live");
    assert_eq!(BootContractEnv::resolve_next_target("bogus"), "menu");
    assert_eq!(BootContractEnv::resolve_next_target(""), "menu");

    // write_app_status_json with quotes in screen name
    let dir = temp_dir("status_json");
    let snap = AppStatusSnapshot {
        app: "sp16live".to_owned(),
        version: "1.0".to_owned(),
        unit: "unit".to_owned(),
        screen: "foo\"bar".to_owned(),
        render_backend: "gc320".to_owned(),
        audio_rate: 48000,
        audio_period: 128,
        xruns: 0,
        ssi_faults: 0,
        rt_p99_us: 10,
        rt_max_us: 20,
        rss_mib: 1,
        budget_mib: 2,
        soc_temp_c: 42.0,
        uptime_s: 5,
        panel_crc_errors: 0,
        thermal_status: "normal".to_owned(),
        eth0_carrier: false,
    };
    let path = dir.join("status.json");
    write_app_status_json(&path, &snap).unwrap();
    let body = fs::read_to_string(&path).unwrap();
    assert!(body.contains("\\\""));
    assert!(body.contains("\"screen\""));
    assert!(body.contains("\"app\""));
    assert!(body.len() <= 65536);
    let _ = fs::remove_dir_all(dir);

    // parse_cli_args
    let r1 = super::parse_cli_args(vec![
        "--render-backend".to_owned(),
        "gc320".to_owned(),
        "--self-check".to_owned(),
    ]);
    let _ = r1;
    let r2 = super::parse_cli_args(vec![
        "--render-backend=software".to_owned(),
        "--self-check".to_owned(),
    ]);
    let _ = r2;
    let r3 = super::parse_cli_args(vec!["--gc320-check".to_owned(), "all".to_owned()]);
    assert!(matches!(
        r3,
        Ok(super::CliAction::Gc320Check { mode }) if mode == "all"
    ));

    let _ = super::run_gc320_check("all");

    // hil_probe
    let snap = probe_kernel_audio_telemetry();
    let _ = snap;
    assert_eq!(parse_ssi_fifo_errors("tue0=3 roe0=5"), Some((3, 5)));
    assert_eq!(parse_sdma_bool_param("y"), Some(true));
    assert_eq!(parse_sdma_bool_param("n"), Some(false));
    assert_eq!(parse_sched_rt_runtime_us("  123\n"), Some(123));
}

#[test]
fn wave_h1_h4_edge_branches_coverage() {
    // parse_cli_args
    let _ = super::parse_cli_args(vec!["--render-backend".to_owned(), "auto".to_owned()]);
    let _ = super::parse_cli_args(vec!["--render-backend".to_owned(), "gles2".to_owned()]);
    assert!(super::parse_cli_args(vec!["--render-backend=invalid".to_owned(),]).is_err());
    let gc_default = super::parse_cli_args(vec!["--gc320-check".to_owned()]);
    assert!(matches!(
        gc_default,
        Ok(super::CliAction::Gc320Check { mode }) if mode == "check"
    ));
    let gc_scale = super::parse_cli_args(vec!["--gc320-check".to_owned(), "scale".to_owned()]);
    assert!(matches!(
        gc_scale,
        Ok(super::CliAction::Gc320Check { mode }) if mode == "scale"
    ));

    // write_app_status_json with special characters
    let dir = temp_dir("status_json_edges");
    let snap = AppStatusSnapshot {
        app: "sp16live".to_owned(),
        version: "1.0".to_owned(),
        unit: "unit\n\r\t".to_owned(),
        screen: "a\"b\\c\n\r\t".to_owned(),
        render_backend: "gc320".to_owned(),
        audio_rate: 48000,
        audio_period: 128,
        xruns: 0,
        ssi_faults: 0,
        rt_p99_us: 10,
        rt_max_us: 20,
        rss_mib: 1,
        budget_mib: 2,
        soc_temp_c: 42.0,
        uptime_s: 5,
        panel_crc_errors: 0,
        thermal_status: "normal".to_owned(),
        eth0_carrier: false,
    };
    let path = dir.join("status.json");
    write_app_status_json(&path, &snap).unwrap();
    let body = fs::read_to_string(&path).unwrap();
    assert!(body.contains("\\\\"));
    assert!(body.contains("\\\""));
    let _ = fs::remove_dir_all(&dir);

    // invalid directory path
    let bad_path = PathBuf::from("/nonexistent_sp16_dir_xyz/status.json");
    assert!(write_app_status_json(&bad_path, &snap).is_err());

    // parse_ssi_fifo_errors
    assert_eq!(parse_ssi_fifo_errors("tue0=3 roe0=1"), Some((3, 1)));
    assert_eq!(parse_ssi_fifo_errors("garbage"), None);
    // parse_sdma_bool_param
    assert_eq!(parse_sdma_bool_param("Y"), Some(true));
    assert_eq!(parse_sdma_bool_param("N"), Some(false));
    assert_eq!(parse_sdma_bool_param("1"), Some(true));
    assert_eq!(parse_sdma_bool_param("0"), Some(false));
    assert_eq!(parse_sdma_bool_param("true"), Some(true));
    assert_eq!(parse_sdma_bool_param("false"), Some(false));
    assert_eq!(parse_sdma_bool_param("invalid"), None);
    // parse_sched_rt_runtime_us
    assert_eq!(parse_sched_rt_runtime_us("950000"), Some(950000));
    assert_eq!(parse_sched_rt_runtime_us("-1"), Some(-1));
    assert_eq!(parse_sched_rt_runtime_us("bad"), None);

    // BootContractEnv data_dir
    let env_home = BootContractEnv {
        unit: "u".to_owned(),
        app_id: "a".to_owned(),
        app_dir: ".".to_owned(),
        stick: String::new(),
        home: "/tmp/home".to_owned(),
        kernel: "6.12".to_owned(),
    };
    assert_eq!(env_home.data_dir(), PathBuf::from("/tmp/home"));
    let env_stick = BootContractEnv {
        unit: "u".to_owned(),
        app_id: "a".to_owned(),
        app_dir: ".".to_owned(),
        stick: "/tmp/stick".to_owned(),
        home: String::new(),
        kernel: "6.12".to_owned(),
    };
    assert_eq!(
        env_stick.data_dir(),
        PathBuf::from("/tmp/stick").join("sp16live")
    );
    let env_none = BootContractEnv {
        unit: "u".to_owned(),
        app_id: "a".to_owned(),
        app_dir: ".".to_owned(),
        stick: String::new(),
        home: String::new(),
        kernel: "6.12".to_owned(),
    };
    assert_eq!(env_none.data_dir(), PathBuf::from("./sp16live-data"));

    // sp16_render
    assert_eq!(
        sp16_render::RenderBackend::parse("auto"),
        Some(sp16_render::RenderBackend::Auto)
    );
    assert_eq!(
        sp16_render::RenderBackend::parse("gc320"),
        Some(sp16_render::RenderBackend::Gc320)
    );
    assert_eq!(
        sp16_render::RenderBackend::parse("software"),
        Some(sp16_render::RenderBackend::Software)
    );
    assert_eq!(
        sp16_render::RenderBackend::parse("gles2"),
        Some(sp16_render::RenderBackend::Gles2)
    );
    assert_eq!(sp16_render::RenderBackend::parse("bad"), None);
    assert_eq!(sp16_render::RenderBackend::Auto.as_str(), "auto");
    let _cal = sp16_render::Gc320Calibration::default();
    let (ok, mm) = sp16_render::gc320_pixels_within_tolerance(&[1, 2, 3, 4], &[1, 2, 3, 4], 0);
    assert!(ok && mm == 0);
    let (ok, mm) = sp16_render::gc320_pixels_within_tolerance(&[1, 2, 3, 4], &[2, 2, 3, 4], 1);
    assert!(ok && mm == 0);
    let (ok, mm) = sp16_render::gc320_pixels_within_tolerance(&[1, 2, 3, 4], &[5, 2, 3, 4], 1);
    assert!(!ok && mm == 1);
    let (ok, mm) = sp16_render::gc320_pixels_within_tolerance(&[1, 2, 3, 4], &[1, 2, 3], 0);
    assert!(!ok && mm == usize::MAX);
}

#[test]
fn ola_d_app_hil_probe_parsers_and_snapshot_coverage() {
    let s = crate::hil_probe::KernelAudioTelemetrySnapshot::default();
    assert_eq!(s, crate::hil_probe::KernelAudioTelemetrySnapshot::default());
    let _ = format!("{:?}", s);

    assert_eq!(parse_sched_rt_runtime_us("950000\n"), Some(950000));
    assert_eq!(parse_sched_rt_runtime_us("-1\n"), Some(-1));
    assert_eq!(parse_sched_rt_runtime_us("garbage"), None);
    assert_eq!(parse_sched_rt_runtime_us("  123\n"), Some(123));

    assert_eq!(parse_sdma_bool_param("Y\n"), Some(true));
    assert_eq!(parse_sdma_bool_param("N\n"), Some(false));
    assert_eq!(parse_sdma_bool_param("1"), Some(true));
    assert_eq!(parse_sdma_bool_param("0"), Some(false));
    assert_eq!(parse_sdma_bool_param("maybe"), None);

    assert_eq!(parse_ssi_fifo_errors("tue0=3 roe0=1"), Some((3, 1)));
    assert_eq!(parse_ssi_fifo_errors("foo tue0=7 bar"), Some((7, 0)));
    assert_eq!(parse_ssi_fifo_errors("nothing here"), None);

    let snap = probe_kernel_audio_telemetry();
    let _ = format!("{:?}", snap);

    let mut snap2 = crate::hil_probe::KernelAudioTelemetrySnapshot {
        sched_rt_runtime_us: Some(42),
        ssi_direct_irq: Some(true),
        ssi_highpri: Some(false),
        xrun_on_dma_error: Some(true),
        pcm_progress: Some("RUNNING".to_owned()),
        fifo_tue0: Some(1),
        fifo_roe0: Some(2),
        fifo_errors: Some((1, 2)),
        cyclic_errors: Some(3),
    };
    assert_eq!(snap2.sched_rt_runtime_us, Some(42));
    assert_eq!(snap2.fifo_errors, Some((1, 2)));
    let _ = &mut snap2;

    assert!(run_hil_probe().is_ok());
    assert!(run_hil_probe().is_ok());
}

#[test]
fn ola_d_app_lifecycle_boot_contract_env_parsing_coverage() {
    use std::env;

    struct EnvRestore {
        key: &'static str,
        prev: Option<std::ffi::OsString>,
    }
    impl EnvRestore {
        fn capture(key: &'static str) -> Self {
            Self {
                key,
                prev: env::var_os(key),
            }
        }
    }
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => env::set_var(self.key, v),
                None => env::remove_var(self.key),
            }
        }
    }

    let _guards = [
        EnvRestore::capture("BOOTMENU_UNIT"),
        EnvRestore::capture("BOOTMENU_APP_ID"),
        EnvRestore::capture("BOOTMENU_APP_DIR"),
        EnvRestore::capture("BOOTMENU_STICK"),
        EnvRestore::capture("BOOTMENU_KERNEL"),
        EnvRestore::capture("BOOTMENU_STANDBY_READY"),
        EnvRestore::capture("HOME"),
    ];

    env::set_var("BOOTMENU_UNIT", "unitx");
    env::set_var("BOOTMENU_APP_ID", "my_app-1");
    env::set_var("BOOTMENU_APP_DIR", "/tmp/appdir");
    env::set_var("BOOTMENU_STICK", "/mnt/stick");
    env::set_var("HOME", "/mnt/emmc/sp16live");
    env::set_var("BOOTMENU_KERNEL", "6.12");

    let envv = BootContractEnv::from_env();
    assert_eq!(envv.unit, "unitx");
    assert_eq!(envv.app_id, "my_app-1");
    assert_eq!(envv.app_dir, "/tmp/appdir");
    assert_eq!(envv.stick, "/mnt/stick");
    assert_eq!(envv.home, "/mnt/emmc/sp16live");
    assert_eq!(envv.kernel, "6.12");
    assert_eq!(envv.primary_data_dir(), PathBuf::from("/mnt/emmc/sp16live"));
    assert_eq!(envv.data_dir(), envv.primary_data_dir());

    env::set_var("BOOTMENU_APP_ID", "Bad ID!");
    let env2 = BootContractEnv::from_env();
    assert_eq!(env2.app_id, "sp16live");

    env::set_var("BOOTMENU_UNIT", "");
    env::set_var("BOOTMENU_APP_ID", "");
    env::set_var("BOOTMENU_APP_DIR", "");
    env::set_var("BOOTMENU_KERNEL", "");
    let env3 = BootContractEnv::from_env();
    assert_eq!(env3.unit, "sp16live");
    assert_eq!(env3.app_id, "sp16live");
    assert_eq!(env3.app_dir, ".");
    assert_eq!(env3.kernel, "6.12");

    env::set_var("HOME", "");
    env::set_var("BOOTMENU_STICK", "/mnt/stick2");
    let env4 = BootContractEnv::from_env();
    assert_eq!(
        env4.primary_data_dir(),
        PathBuf::from("/mnt/stick2").join("sp16live")
    );

    env::set_var("BOOTMENU_STICK", "");
    let env5 = BootContractEnv::from_env();
    assert_eq!(env5.primary_data_dir(), PathBuf::from("./sp16live-data"));

    // StandbyHandoff constructors and offered()
    let dir = temp_dir("standby_ctor");
    let p = dir.join("rdy");
    let h1 = StandbyHandoff::with_path(Some(p.clone()));
    assert!(h1.offered());
    let h2 = StandbyHandoff::with_receipt_path(&p);
    assert!(h2.offered());
    let h3 = StandbyHandoff::with_handoff_path(&p);
    assert!(h3.offered());
    let h4 = StandbyHandoff::from_path(&p);
    assert!(h4.offered());
    let h5 = StandbyHandoff::from_receipt_path(&p);
    assert!(h5.offered());
    let h6 = StandbyHandoff::from_handoff_path(&p);
    assert!(h6.offered());
    let h7 = StandbyHandoff::new();
    let _ = h7;
    let h8 = StandbyHandoff::default();
    let _ = h8;

    // ReceiptWriteFailed when parent is a file
    let file_parent = dir.join("notdir");
    fs::write(&file_parent, b"x").unwrap();
    let bad_path = file_parent.join("receipt");
    let handoff = StandbyHandoff::with_path(Some(bad_path));
    let res = handoff.prepare(|| Ok(()));
    assert!(matches!(res, Err(StandbyRefusal::ReceiptWriteFailed(_))));

    // env default no handoff
    env::remove_var("BOOTMENU_STANDBY_READY");
    let h9 = StandbyHandoff::from_env();
    assert!(!h9.offered());

    // TestFaultKind parse
    assert_eq!(TestFaultKind::parse("abort"), Some(TestFaultKind::Abort));
    assert_eq!(TestFaultKind::parse("panic"), Some(TestFaultKind::Panic));
    assert_eq!(TestFaultKind::parse(""), None);

    // resolve_next_target
    assert_eq!(BootContractEnv::resolve_next_target("menu"), "menu");
    // LIF-01: "poweroff" must never be emitted as a /run/sp16-next token.
    assert_eq!(BootContractEnv::resolve_next_target("poweroff"), "menu");
    assert_eq!(BootContractEnv::resolve_next_target("sp16live"), "sp16live");
    assert_eq!(BootContractEnv::resolve_next_target("bogus"), "menu");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ola_d_app_telemetry_app_status_json_coverage() {
    let snap = AppStatusSnapshot {
        app: "sp16live".to_owned(),
        version: "1.0".to_owned(),
        unit: "unit".to_owned(),
        screen: "foo\"bar".to_owned(),
        render_backend: "gc320".to_owned(),
        audio_rate: 48000,
        audio_period: 128,
        xruns: 0,
        ssi_faults: 0,
        rt_p99_us: 10,
        rt_max_us: 20,
        rss_mib: 1,
        budget_mib: 2,
        soc_temp_c: 42.0,
        uptime_s: 5,
        panel_crc_errors: 0,
        thermal_status: "normal".to_owned(),
        eth0_carrier: false,
    };
    let json = snap.to_json();
    assert!(json.len() <= 65536);
    for field in [
        "\"app\"",
        "\"version\"",
        "\"unit\"",
        "\"screen\"",
        "\"render_backend\"",
        "\"audio_rate\"",
        "\"audio_period\"",
        "\"xruns\"",
        "\"ssi_faults\"",
        "\"rt_p99_us\"",
        "\"rt_max_us\"",
        "\"rss_mib\"",
        "\"budget_mib\"",
        "\"soc_temp_c\"",
        "\"uptime_s\"",
    ] {
        assert!(json.contains(field));
    }
    assert!(json.contains("\\\""));

    let snap_nan = AppStatusSnapshot {
        soc_temp_c: f64::NAN,
        ..snap.clone()
    };
    let json_nan = snap_nan.to_json();
    assert!(json_nan.contains("\"soc_temp_c\":null"));

    let snap_inf = AppStatusSnapshot {
        soc_temp_c: f64::INFINITY,
        ..snap.clone()
    };
    let json_inf = snap_inf.to_json();
    assert!(json_inf.contains("\"soc_temp_c\":null"));

    let dir = temp_dir("status_json");
    let path = dir.join("status.json");
    write_app_status_json(&path, &snap).unwrap();
    assert!(path.exists());
    let body = fs::read_to_string(&path).unwrap();
    assert_eq!(body, json);
    assert!(!dir.join("status.json.tmp").exists());

    // empty path
    assert!(write_app_status_json(Path::new(""), &snap).is_err());

    // too-large json
    let big = AppStatusSnapshot {
        screen: "x".repeat(70000),
        ..snap.clone()
    };
    let big_path = dir.join("big.json");
    assert!(write_app_status_json(&big_path, &big).is_err());

    // unwritable dir
    let ro = temp_dir("status_ro");
    fs::create_dir_all(&ro).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o555)).unwrap();
    let ro_path = ro.join("status.json");
    assert!(write_app_status_json(&ro_path, &snap).is_err());
    fs::set_permissions(&ro, fs::Permissions::from_mode(0o755)).unwrap();
    let _ = fs::remove_dir_all(&ro);

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ola_d_app_live_rawmidi_wave_h4_coverage() {
    use sp16_core::midi::{MidiClockJitterTracker, MidiPortDomain, UsbBContentionGuard};

    assert_eq!(
        crate::live::midi_card_index_from_dev_name("midiC0D0"),
        Some(0)
    );
    assert_eq!(
        crate::live::midi_card_index_from_dev_name("midiC12D3"),
        Some(12)
    );
    assert_eq!(crate::live::midi_card_index_from_dev_name("notmidi"), None);
    assert_eq!(crate::live::midi_card_index_from_dev_name("midiCD0"), None);
    assert_eq!(crate::live::midi_card_index_from_dev_name(""), None);

    assert!(crate::live::midi_card_id_is_din("imxaudiomidi"));
    assert!(crate::live::midi_card_id_is_din("IMXAUDIO"));
    assert!(crate::live::midi_card_id_is_din("sp16live"));
    assert!(!crate::live::midi_card_id_is_din("usb audio"));
    assert!(!crate::live::midi_card_id_is_din("ak4458audio"));

    assert_eq!(
        MidiPortDomain::classify_card_id("UART2"),
        MidiPortDomain::DinSerial
    );
    assert_eq!(
        MidiPortDomain::classify_card_id("serial0"),
        MidiPortDomain::DinSerial
    );
    assert_eq!(
        MidiPortDomain::classify_card_id("DIN-MIDI"),
        MidiPortDomain::DinSerial
    );
    assert_eq!(
        MidiPortDomain::classify_card_id("s1r72v27"),
        MidiPortDomain::UsbGadget
    );
    assert_eq!(
        MidiPortDomain::classify_card_id("tsp-16"),
        MidiPortDomain::UsbGadget
    );
    assert_eq!(
        MidiPortDomain::classify_card_id("gadget"),
        MidiPortDomain::UsbGadget
    );
    assert_eq!(
        MidiPortDomain::classify_card_id("f_midi"),
        MidiPortDomain::UsbGadget
    );
    assert_eq!(
        MidiPortDomain::classify_card_id("USB-A"),
        MidiPortDomain::UsbHost
    );

    let mut j = MidiClockJitterTracker::new();
    assert_eq!(j.mean_jitter_us(), 0);
    assert_eq!(j.samples, 0);
    j.record_clock_us(1000, 1000);
    assert_eq!(j.samples, 0);
    j.record_clock_us(2000, 1000);
    assert_eq!(j.samples, 1);
    assert_eq!(j.max_jitter_us, 0);
    assert_eq!(j.mean_jitter_us(), 0);
    j.record_clock_us(3500, 1000);
    assert_eq!(j.samples, 2);
    assert_eq!(j.max_jitter_us, 500);
    assert!(j.mean_jitter_us() > 0);
    let snap = j;
    assert_eq!(snap.last_clock_us, Some(3500));
    assert_eq!(snap.expected_period_us, 1000);

    let mut g = UsbBContentionGuard::new();
    assert!(g.allow_sysex_tx(0, 32));
    assert!(g.allow_sysex_tx(1000, 64));
    assert!(!g.allow_sysex_tx(2000, 65));
    assert_eq!(g.stalls, 1);
    let g2 = UsbBContentionGuard::default();
    assert_eq!(g2.max_sysex_chunk_bytes, 64);
    assert_eq!(g2.min_sysex_gap_us, 500);
    assert_eq!(g2.stalls, 0);
}

#[test]
fn ola_d_app_wav_kit_storage_roots_and_safe_join_coverage() {
    use crate::wav_kit::USB_STORAGE_CANDIDATE_ROOTS;

    assert!(USB_STORAGE_CANDIDATE_ROOTS.contains(&"/mnt/sp16"));
    assert!(!USB_STORAGE_CANDIDATE_ROOTS.contains(&"/mnt/emmc"));
    assert!(USB_STORAGE_CANDIDATE_ROOTS.contains(&"/mnt/usb"));
    assert!(USB_STORAGE_CANDIDATE_ROOTS.contains(&"/media/usb"));
    assert!(USB_STORAGE_CANDIDATE_ROOTS.contains(&"/run/media"));

    assert!(crate::wav_kit::is_forbidden_pioneer_stock_path(Path::new(
        "/mnt/emmc/PIONEER DJ SAMPLER/x"
    )));
    assert!(crate::wav_kit::is_forbidden_pioneer_stock_path(Path::new(
        "/mnt/sp16/pioneer dj sampler"
    )));
    assert!(!crate::wav_kit::is_forbidden_pioneer_stock_path(Path::new(
        "/mnt/emmc/sp16live"
    )));
    assert!(!crate::wav_kit::is_forbidden_pioneer_stock_path(Path::new(
        "/mnt/sp16/sp16live"
    )));

    let root = PathBuf::from("/tmp/root");
    assert_eq!(
        crate::wav_kit::safe_join_browser_path(&root, ""),
        Some(root.clone())
    );
    assert_eq!(
        crate::wav_kit::safe_join_browser_path(&root, "a/b.wav"),
        Some(root.join("a").join("b.wav"))
    );
    assert!(crate::wav_kit::safe_join_browser_path(&root, "../x").is_none());
    assert!(crate::wav_kit::safe_join_browser_path(&root, "/abs").is_none());
    assert!(crate::wav_kit::safe_join_browser_path(&root, "a\0b").is_none());
    assert!(crate::wav_kit::safe_join_browser_path(&root, "a\\b").is_none());
    assert!(crate::wav_kit::safe_join_browser_path(&root, "a/./b").is_none());
    assert!(crate::wav_kit::safe_join_browser_path(&root, "a/../b").is_none());
}

#[test]
fn inv23_preview_slot_256_is_dedicated_and_never_collides_with_rack16_track16_slot_255() {
    use sp16_core::{RackId, TrackId, RACK_COUNT, TRACK_COUNT};

    const PREVIEW_SLOT: u16 = 256;
    assert_eq!(sp16_audio::MAX_SAMPLE_SLOTS, 257);
    assert_eq!(PREVIEW_SLOT, 256);
    assert_eq!(usize::from(PREVIEW_SLOT), sp16_audio::MAX_SAMPLE_SLOTS - 1);
    assert_eq!(RACK_COUNT * TRACK_COUNT, 256);

    let rack16 = RackId::from_const(15);
    let track16 = TrackId::from_const(15);
    let rack16_track16_slot = (rack16.index() * TRACK_COUNT + track16.index()) as u16;
    assert_eq!(rack16_track16_slot, 255);
    assert_ne!(rack16_track16_slot, PREVIEW_SLOT);
    assert!(usize::from(rack16_track16_slot) < sp16_audio::MAX_SAMPLE_SLOTS);
    assert!(usize::from(PREVIEW_SLOT) < sp16_audio::MAX_SAMPLE_SLOTS);

    let mut bank = sp16_audio::SampleBank::new();
    let track_sample = sp16_audio::SampleBuffer::from_mono(&[0.5; 4]);
    let preview_sample = sp16_audio::SampleBuffer::from_mono(&[0.25; 2]);
    assert!(bank.insert(rack16_track16_slot, track_sample));
    assert!(bank.insert(PREVIEW_SLOT, preview_sample));
    assert_eq!(bank.get(rack16_track16_slot).map(|s| s.len()), Some(4));
    assert_eq!(bank.get(PREVIEW_SLOT).map(|s| s.len()), Some(2));
    assert!(bank.get(257).is_none());
}
