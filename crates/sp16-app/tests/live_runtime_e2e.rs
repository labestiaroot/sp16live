//! End-to-end Forensic QA Suite for the real `sp16live` 4-core live runtime.
//!
//! Spawns the compiled `sp16live` binary (`CARGO_BIN_EXE_sp16live`) against a
//! real temporary `--data-dir` seeded with a synthesized 16-bit PCM stereo WAV
//! (`samples/user_kick.wav`), verifying:
//! - Headless live execution (`--headless-live-frames 20`) with real Core 3
//!   audio blocks (`audio_blocks > 0`, `xruns=0`), zero mocks, exit code `0`.
//! - Discovery and preloading of `<data-dir>/samples/user_kick.wav`.
//! - Atomic persistence and reload of `config/sp16live.cbor` via
//!   `sp16_model::PlatformConfig::load_from_file` and `projects/autosave.sixteen`
//!   via `sp16_model::AtomicFs::load_bundle`.
//! - Four real `800x480` PNG captures (`live-boot-home.png`, `live-mixer.png`,
//!   `live-track-fx.png`, `live-arranger.png`) with valid PNG signature, IHDR
//!   dimensions, IEND trailer, and pairwise-distinct rendered framebuffers.
//! - Seamless second-boot reload (`--headless-live-frames 6`) of both persisted
//!   `config/sp16live.cbor` and `projects/autosave.sixteen`.

use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_model::{AlsaBufferFrames, AtomicFs, PlatformConfig};
use sp16_render::PNG_SIGNATURE;

const BIN_PATH: &str = env!("CARGO_BIN_EXE_sp16live");
const EXPECTED_PNG_WIDTH: u32 = 800;
const EXPECTED_PNG_HEIGHT: u32 = 480;
const PNG_IEND_CHUNK: [u8; 12] = [
    0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
];

static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create(tag: &str) -> Result<Self, std::io::Error> {
        let pid = std::process::id();
        let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("sp16_live_e2e_{tag}_{pid}_{seq}"));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Builds a genuine 44.1 kHz 16-bit PCM stereo RIFF/WAVE kick sample on disk.
fn write_stereo_pcm16_kick_wav(path: &Path) -> Result<(), std::io::Error> {
    const SAMPLE_RATE: u32 = 44_100;
    const CHANNELS: u16 = 2;
    const BITS_PER_SAMPLE: u16 = 16;
    const FRAMES: usize = 4_410; // 100 ms stereo kick

    let block_align: u16 = CHANNELS * (BITS_PER_SAMPLE / 8);
    let byte_rate: u32 = SAMPLE_RATE * u32::from(block_align);
    let data_bytes: u32 = (FRAMES * usize::from(block_align)) as u32;
    let riff_size: u32 = 36 + data_bytes;

    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_size.to_le_bytes());
    wav.extend_from_slice(b"WAVE");

    // fmt  chunk (PCM = 1)
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&CHANNELS.to_le_bytes());
    wav.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&BITS_PER_SAMPLE.to_le_bytes());

    // data chunk
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());

    let mut phase = 0.0f32;
    for i in 0..FRAMES {
        let t = i as f32 / SAMPLE_RATE as f32;
        let freq = 48.0 + 132.0 * (-t * 28.0).exp();
        phase += TAU * freq / SAMPLE_RATE as f32;
        let env = (-t * 18.0).exp();
        let left = (phase.sin() * env * 0.90).clamp(-1.0, 1.0);
        let right = ((phase + 0.03).sin() * env * 0.88).clamp(-1.0, 1.0);
        let l_i16 = (left * 32_767.0).round() as i16;
        let r_i16 = (right * 32_767.0).round() as i16;
        wav.extend_from_slice(&l_i16.to_le_bytes());
        wav.extend_from_slice(&r_i16.to_le_bytes());
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, &wav)
}

/// Extracts an unsigned integer value from `key=<digits>` in runtime output.
fn parse_kv_u64(text: &str, key: &str) -> Option<u64> {
    let idx = text.find(key)?;
    let rest = &text[idx + key.len()..];
    let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    rest[..digits_len].parse::<u64>().ok()
}

/// Validates PNG magic, IHDR chunk (`800x480`), and IEND trailer.
fn validate_png_800x480(bytes: &[u8], name: &str) {
    assert!(
        bytes.len() >= 45,
        "{name}: PNG file unexpectedly small ({} bytes)",
        bytes.len()
    );
    assert_eq!(
        &bytes[0..8],
        &PNG_SIGNATURE,
        "{name}: invalid PNG magic signature"
    );
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    assert_eq!(ihdr_len, 13, "{name}: IHDR chunk length must be 13");
    assert_eq!(&bytes[12..16], b"IHDR", "{name}: first chunk must be IHDR");
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    assert_eq!(
        width, EXPECTED_PNG_WIDTH,
        "{name}: expected PNG width {EXPECTED_PNG_WIDTH}, got {width}"
    );
    assert_eq!(
        height, EXPECTED_PNG_HEIGHT,
        "{name}: expected PNG height {EXPECTED_PNG_HEIGHT}, got {height}"
    );
    assert_eq!(
        &bytes[bytes.len() - PNG_IEND_CHUNK.len()..],
        &PNG_IEND_CHUNK,
        "{name}: missing canonical PNG IEND trailer"
    );
}

#[test]
fn live_runtime_headless_boots_renders_audio_captures_4_distinct_pngs_persists_and_reloads(
) -> Result<(), Box<dyn std::error::Error>> {
    let temp = TempDirGuard::create("full_cycle")?;
    let data_dir = temp.path().join("data");
    let samples_dir = data_dir.join("samples");
    let capture_dir = temp.path().join("caps");

    // 1. Seed a real 16-bit PCM stereo WAV under <data_dir>/samples/user_kick.wav.
    let user_wav = samples_dir.join("user_kick.wav");
    write_stereo_pcm16_kick_wav(&user_wav)?;
    assert!(user_wav.is_file());

    // 2. First run: 20 headless live frames + 4 canonical 800x480 screen captures.
    let first_out = Command::new(BIN_PATH)
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--headless-live-frames")
        .arg("20")
        .arg("--capture-dir")
        .arg(&capture_dir)
        .output()?;

    let first_stdout = String::from_utf8_lossy(&first_out.stdout);
    let first_stderr = String::from_utf8_lossy(&first_out.stderr);

    assert_eq!(
        first_out.status.code(),
        Some(0),
        "first sp16live run failed (status={:?})\nstdout: {first_stdout}\nstderr: {first_stderr}",
        first_out.status
    );
    assert!(
        first_stdout.contains("sp16live --headless-live-frames: PASS"),
        "expected PASS banner in stdout, got: {first_stdout}"
    );
    assert!(
        first_stdout.contains("frames=20") && first_stderr.contains("frames=20"),
        "expected frames=20 in output\nstdout: {first_stdout}\nstderr: {first_stderr}"
    );
    assert!(
        first_stdout.contains("xruns=0") && first_stderr.contains("xruns=0"),
        "expected xruns=0 in output\nstdout: {first_stdout}\nstderr: {first_stderr}"
    );
    assert!(
        first_stdout.contains("captures=4") && first_stdout.contains("autosaved=true"),
        "expected captures=4 and autosaved=true in stdout, got: {first_stdout}"
    );

    let first_blocks = parse_kv_u64(&first_stdout, "audio_blocks=");
    assert!(
        matches!(first_blocks, Some(n) if n > 0),
        "expected audio_blocks > 0 in stdout, got: {first_stdout}"
    );
    let first_stderr_blocks = parse_kv_u64(&first_stderr, "audio_blocks=");
    assert_eq!(
        first_blocks, first_stderr_blocks,
        "stdout and stderr audio_blocks telemetry diverged"
    );

    // Confirm real user_kick.wav discovery and preloading in runtime logs.
    assert!(
        first_stderr.contains("disk_wavs=1, preloaded=1"),
        "expected user_kick.wav discovery/preload in stderr, got: {first_stderr}"
    );

    // 3. Verify <data_dir>/config/sp16live.cbor exists and parses cleanly via sp16_model.
    let config_path = data_dir.join("config").join("sp16live.cbor");
    assert!(
        config_path.is_file(),
        "expected config file at {}",
        config_path.display()
    );
    let loaded_cfg = PlatformConfig::load_from_file(&config_path)?;
    assert_eq!(loaded_cfg.validate(), Ok(()));
    assert!((1..=5).contains(&loaded_cfg.backlight_level));
    assert!((1..=4).contains(&loaded_cfg.led_dimmer));
    assert_eq!(loaded_cfg.buffer_frames, AlsaBufferFrames::F64);

    // 4. Verify <data_dir>/projects/autosave.sixteen exists and loads via AtomicFs::load_bundle.
    let autosave_path = data_dir.join("projects").join("autosave.sixteen");
    assert!(
        autosave_path.is_dir(),
        "expected autosave bundle dir at {}",
        autosave_path.display()
    );
    let loaded_bundle = AtomicFs::load_bundle(&autosave_path)?;
    assert_eq!(loaded_bundle.manifest.project_name, "SP16:LIVE STARTER");
    assert_eq!(loaded_bundle.model.bpm_x100(), 12_400);
    assert_eq!(loaded_bundle.model.racks()[0].tracks[0].name, "KICK 808");

    // 5. Verify all 4 captured PNGs exist, have valid PNG magic + 800x480 IHDR, and are pairwise distinct.
    let expected_pngs = [
        "live-boot-home.png",
        "live-mixer.png",
        "live-track-fx.png",
        "live-arranger.png",
    ];
    let mut captured_bytes: Vec<(&str, Vec<u8>)> = Vec::with_capacity(expected_pngs.len());
    for name in expected_pngs {
        let png_path = capture_dir.join(name);
        assert!(
            png_path.is_file(),
            "expected captured PNG at {}",
            png_path.display()
        );
        let bytes = fs::read(&png_path)?;
        validate_png_800x480(&bytes, name);
        captured_bytes.push((name, bytes));
    }

    for i in 0..captured_bytes.len() {
        for j in (i + 1)..captured_bytes.len() {
            assert_ne!(
                captured_bytes[i].1, captured_bytes[j].1,
                "captured PNGs '{}' and '{}' must be pairwise distinct",
                captured_bytes[i].0, captured_bytes[j].0
            );
        }
    }

    // 6. Second run: 6 headless live frames reloading persisted config & autosave.sixteen.
    let second_out = Command::new(BIN_PATH)
        .arg("--headless-live-frames")
        .arg("6")
        .arg("--data-dir")
        .arg(&data_dir)
        .output()?;

    let second_stdout = String::from_utf8_lossy(&second_out.stdout);
    let second_stderr = String::from_utf8_lossy(&second_out.stderr);

    assert_eq!(
        second_out.status.code(),
        Some(0),
        "second sp16live reload run failed (status={:?})\nstdout: {second_stdout}\nstderr: {second_stderr}",
        second_out.status
    );
    assert!(
        second_stdout.contains("sp16live --headless-live-frames: PASS"),
        "expected PASS banner on second run, got: {second_stdout}"
    );
    assert!(
        second_stdout.contains("frames=6")
            && second_stdout.contains("xruns=0")
            && second_stdout.contains("autosaved=true"),
        "unexpected second run summary: {second_stdout}"
    );
    let second_blocks = parse_kv_u64(&second_stdout, "audio_blocks=");
    assert!(
        matches!(second_blocks, Some(n) if n > 0),
        "expected audio_blocks > 0 on second run, got: {second_stdout}"
    );
    assert!(
        second_stderr.contains("sp16live: config loaded ("),
        "expected persisted config reload log in stderr, got: {second_stderr}"
    );
    assert!(
        second_stderr.contains("sp16live: loaded autosave 'SP16:LIVE STARTER'"),
        "expected persisted autosave reload log in stderr, got: {second_stderr}"
    );
    assert!(
        second_stderr.contains("disk_wavs=1, preloaded=1"),
        "expected user_kick.wav still discovered/preloaded on reload, got: {second_stderr}"
    );

    // Re-verify persisted artifacts remain intact and valid after second clean shutdown.
    let reloaded_cfg = PlatformConfig::load_from_file(&config_path)?;
    assert_eq!(reloaded_cfg, loaded_cfg);
    let reloaded_bundle = AtomicFs::load_bundle(&autosave_path)?;
    assert_eq!(reloaded_bundle.manifest.project_name, "SP16:LIVE STARTER");
    assert_eq!(reloaded_bundle.model.bpm_x100(), 12_400);

    Ok(())
}
