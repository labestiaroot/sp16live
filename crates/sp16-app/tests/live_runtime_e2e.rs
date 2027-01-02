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
//!   `live-track-fx.png`, `live-arranger.png`) from the headless software
//!   (`SoftwareAa` + `FrameDiff`) path with valid chunk CRCs, decoded pixel
//!   variance, IEND trailer, and pairwise-distinct rendered framebuffers.
//!   Physical DRM/etna presentation is outside this headless scope.
//! - Seamless second-boot reload (`--headless-live-frames 6`) of both persisted
//!   `config/sp16live.cbor` and `projects/autosave.sixteen`.

use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_model::{AlsaBufferFrames, AtomicFs, PlatformConfig};
use sp16_render::{adler32, crc32_chunk, PNG_SIGNATURE};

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

/// Validates the complete PNG chunk stream for headless software captures
/// (signature, IHDR `800x480` RGBA8, CRC-32 for every chunk, zlib stored-block adler32,
/// non-uniform decoded pixels, and canonical IEND trailer).
///
/// Scope note: this certifies the headless `SoftwareAa` + `FrameDiff` capture path only;
/// physical DRM/etna hardware presentation is covered by separate QEMU/device diagnostics.
fn validate_png_800x480(bytes: &[u8], name: &str) {
    assert!(
        bytes.len() >= 8 + 25 + 12 + 12,
        "{name}: PNG file unexpectedly small ({} bytes)",
        bytes.len()
    );
    assert_eq!(
        &bytes[0..8],
        &PNG_SIGNATURE,
        "{name}: invalid PNG magic signature"
    );
    let mut offset = 8usize;
    let mut saw_ihdr = false;
    let mut saw_iend = false;
    let mut idat = Vec::new();
    let mut chunk_count = 0usize;
    while offset < bytes.len() {
        assert!(
            offset + 12 <= bytes.len(),
            "{name}: truncated PNG chunk header at offset {offset}"
        );
        let len = u32::from_be_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        let ctype: [u8; 4] = [
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ];
        let data_start = offset + 8;
        assert!(
            data_start.checked_add(len).is_some(),
            "{name}: chunk length overflow in test PNG"
        );
        let data_end = data_start + len;
        assert!(
            data_end + 4 <= bytes.len(),
            "{name}: PNG chunk {:?} exceeds file bounds",
            String::from_utf8_lossy(&ctype)
        );
        let data = &bytes[data_start..data_end];
        let stored_crc = u32::from_be_bytes([
            bytes[data_end],
            bytes[data_end + 1],
            bytes[data_end + 2],
            bytes[data_end + 3],
        ]);
        assert_eq!(
            crc32_chunk(&ctype, data),
            stored_crc,
            "{name}: CRC-32 mismatch in chunk {:?}",
            String::from_utf8_lossy(&ctype)
        );
        assert!(!saw_iend, "{name}: chunk found after IEND");
        if chunk_count == 0 {
            assert_eq!(&ctype, b"IHDR", "{name}: first chunk must be IHDR");
            assert_eq!(len, 13, "{name}: IHDR chunk length must be 13");
            let width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
            let height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
            assert_eq!(
                width, EXPECTED_PNG_WIDTH,
                "{name}: expected PNG width {EXPECTED_PNG_WIDTH}, got {width}"
            );
            assert_eq!(
                height, EXPECTED_PNG_HEIGHT,
                "{name}: expected PNG height {EXPECTED_PNG_HEIGHT}, got {height}"
            );
            assert_eq!(data[8], 8, "{name}: expected 8-bit PNG");
            assert_eq!(data[9], 6, "{name}: expected RGBA PNG color type 6");
            saw_ihdr = true;
        } else if &ctype == b"IDAT" {
            idat.extend_from_slice(data);
        } else if &ctype == b"IEND" {
            assert_eq!(len, 0, "{name}: IEND chunk must be empty");
            assert_eq!(
                &bytes[data_end..data_end + 4],
                &PNG_IEND_CHUNK[8..12],
                "{name}: IEND CRC must be canonical"
            );
            saw_iend = true;
        }
        chunk_count += 1;
        offset = data_end + 4;
    }
    assert!(saw_ihdr && saw_iend, "{name}: missing IHDR or IEND");
    assert_eq!(
        offset,
        bytes.len(),
        "{name}: trailing bytes after IEND chunk"
    );
    assert_eq!(
        &bytes[bytes.len() - PNG_IEND_CHUNK.len()..],
        &PNG_IEND_CHUNK,
        "{name}: missing canonical PNG IEND trailer"
    );

    // Decode the zlib stored-block stream and verify adler32 + pixel color variance.
    let expected_raw_len =
        (usize::from(EXPECTED_PNG_WIDTH as u16) * 4 + 1) * usize::from(EXPECTED_PNG_HEIGHT as u16);
    assert!(
        idat.len() >= 6 && idat[0] == 0x78,
        "{name}: IDAT missing zlib header"
    );
    let mut pos = 2usize;
    let mut raw = Vec::with_capacity(expected_raw_len);
    loop {
        assert!(
            pos + 5 <= idat.len(),
            "{name}: truncated deflate stored block header"
        );
        let header = idat[pos];
        assert_eq!(
            header & 0x06,
            0,
            "{name}: expected stored deflate block (BTYPE=00)"
        );
        let final_block = (header & 1) != 0;
        let block_len = usize::from(u16::from_le_bytes([idat[pos + 1], idat[pos + 2]]));
        let nlen = u16::from_le_bytes([idat[pos + 3], idat[pos + 4]]);
        assert_eq!(
            nlen,
            !(block_len as u16),
            "{name}: stored deflate NLEN mismatch"
        );
        pos += 5;
        assert!(
            pos + block_len <= idat.len(),
            "{name}: stored deflate block overruns IDAT"
        );
        raw.extend_from_slice(&idat[pos..pos + block_len]);
        pos += block_len;
        if final_block {
            break;
        }
    }
    assert_eq!(
        raw.len(),
        expected_raw_len,
        "{name}: decoded scanline size mismatch"
    );
    assert_eq!(
        pos + 4,
        idat.len(),
        "{name}: unexpected trailing zlib bytes"
    );
    let stored_adler = u32::from_be_bytes([idat[pos], idat[pos + 1], idat[pos + 2], idat[pos + 3]]);
    assert_eq!(adler32(&raw), stored_adler, "{name}: zlib adler32 mismatch");
    let row_bytes = usize::from(EXPECTED_PNG_WIDTH as u16) * 4;
    let mut seen_colors = [false; 256];
    for row in raw.chunks_exact(row_bytes + 1) {
        assert_eq!(row[0], 0, "{name}: expected PNG filter type 0");
        for &byte in &row[1..] {
            seen_colors[usize::from(byte)] = true;
        }
    }
    let distinct = seen_colors.iter().filter(|seen| **seen).count();
    assert!(
        distinct > 4,
        "{name}: decoded framebuffer lacks pixel variance (distinct byte values={distinct})"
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

#[test]
fn clap_probe_cli_isolates_real_compiled_c_clap_and_hostile_crash(
) -> Result<(), Box<dyn std::error::Error>> {
    use std::path::Path;

    let temp_dir = TempDirGuard::create("clap_probe_e2e")?;
    let root = temp_dir.path();

    const HEALTHY_CLAP_C: &str = r#"
#include <stdint.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

typedef struct { uint32_t major, minor, revision; } clap_version_t;
typedef struct {
    clap_version_t clap_version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
    const char *const *features;
} clap_plugin_descriptor_t;
typedef struct clap_plugin {
    const clap_plugin_descriptor_t *desc;
    void *plugin_data;
    bool (*init)(const struct clap_plugin *);
    void (*destroy)(const struct clap_plugin *);
    bool (*activate)(const struct clap_plugin *, double, uint32_t, uint32_t);
    void (*deactivate)(const struct clap_plugin *);
    bool (*start_processing)(const struct clap_plugin *);
    void (*stop_processing)(const struct clap_plugin *);
    void (*reset)(const struct clap_plugin *);
    int32_t (*process)(const struct clap_plugin *, const void *);
    const void *(*get_extension)(const struct clap_plugin *, const char *);
    void (*on_main_thread)(const struct clap_plugin *);
} clap_plugin_t;
typedef struct {
    uint32_t (*get_plugin_count)(const void *);
    const clap_plugin_descriptor_t *(*get_plugin_descriptor)(const void *, uint32_t);
    const clap_plugin_t *(*create_plugin)(const void *, const void *, const char *);
} clap_plugin_factory_t;
typedef struct {
    clap_version_t clap_version;
    bool (*init)(const char *);
    void (*deinit)(void);
    const void *(*get_factory)(const char *);
} clap_plugin_entry_t;

static const char *k_feats[] = { "audio-effect", NULL };
static const clap_plugin_descriptor_t k_desc = {
    {1, 2, 2}, "org.sp16.app.probe_fx", "App Probe FX", "SP16 QA",
    "", "", "", "1.0.0", "Out-of-process probe test", k_feats
};
static bool p_init(const clap_plugin_t *p) { (void)p; return true; }
static void p_destroy(const clap_plugin_t *p) { free((void *)p); }
static bool p_act(const clap_plugin_t *p, double sr, uint32_t a, uint32_t b) { (void)p;(void)sr;(void)a;(void)b; return true; }
static void p_deact(const clap_plugin_t *p) { (void)p; }
static bool p_start(const clap_plugin_t *p) { (void)p; return true; }
static void p_stop(const clap_plugin_t *p) { (void)p; }
static void p_reset(const clap_plugin_t *p) { (void)p; }
static int32_t p_proc(const clap_plugin_t *p, const void *x) { (void)p;(void)x; return 1; }
static const void *p_ext(const clap_plugin_t *p, const char *id) { (void)p;(void)id; return NULL; }
static void p_main(const clap_plugin_t *p) { (void)p; }
static uint32_t f_cnt(const void *f) { (void)f; return 1; }
static const clap_plugin_descriptor_t *f_desc(const void *f, uint32_t i) { (void)f; return i == 0 ? &k_desc : NULL; }
static const clap_plugin_t *f_create(const void *f, const void *h, const char *id) {
    (void)f; (void)h;
    if (!id || strcmp(id, k_desc.id) != 0) return NULL;
    clap_plugin_t *p = (clap_plugin_t *)calloc(1, sizeof(clap_plugin_t));
    if (!p) return NULL;
    p->desc = &k_desc; p->init = p_init; p->destroy = p_destroy;
    p->activate = p_act; p->deactivate = p_deact;
    p->start_processing = p_start; p->stop_processing = p_stop;
    p->reset = p_reset; p->process = p_proc;
    p->get_extension = p_ext; p->on_main_thread = p_main;
    return p;
}
static const clap_plugin_factory_t k_fac = { f_cnt, f_desc, f_create };
static bool e_init(const char *p) { (void)p; return true; }
static void e_deinit(void) {}
static const void *e_fac(const char *id) { return (id && strcmp(id, "clap.plugin-factory") == 0) ? &k_fac : NULL; }
__attribute__((visibility("default")))
const clap_plugin_entry_t clap_entry = { {1, 2, 2}, e_init, e_deinit, e_fac };
"#;

    const CRASH_CLAP_C: &str = r#"
#include <stdint.h>
#include <stdbool.h>
#include <stdlib.h>
typedef struct { uint32_t major, minor, revision; } clap_version_t;
typedef struct {
    clap_version_t clap_version;
    bool (*init)(const char *);
    void (*deinit)(void);
    const void *(*get_factory)(const char *);
} clap_plugin_entry_t;
static bool bad_init(const char *p) { (void)p; abort(); return false; }
static void bad_deinit(void) {}
static const void *bad_fac(const char *id) { (void)id; return NULL; }
__attribute__((visibility("default")))
const clap_plugin_entry_t clap_entry = { {1, 2, 2}, bad_init, bad_deinit, bad_fac };
"#;

    let healthy_c = root.join("healthy.c");
    let healthy_so = root.join("healthy.clap");
    fs::write(&healthy_c, HEALTHY_CLAP_C)?;
    let cc1 = Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-o"])
        .arg(&healthy_so)
        .arg(&healthy_c)
        .status()?;
    assert!(cc1.success(), "cc failed compiling healthy.clap");

    let crash_c = root.join("crash.c");
    let crash_so = root.join("crash.clap");
    fs::write(&crash_c, CRASH_CLAP_C)?;
    let cc2 = Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-o"])
        .arg(&crash_so)
        .arg(&crash_c)
        .status()?;
    assert!(cc2.success(), "cc failed compiling crash.clap");

    // 1. Out-of-process probe of healthy compiled C .clap via `sp16live --clap-probe`
    let bin = Path::new(BIN_PATH);
    let ok_res = sp16_audio::probe_clap_with_binary(bin, &healthy_so, 3_000);
    match ok_res {
        sp16_audio::ClapProbeOutcome::Ok(descs) => {
            assert_eq!(descs.len(), 1);
            assert_eq!(descs[0].id, "org.sp16.app.probe_fx");
            assert_eq!(descs[0].name, "App Probe FX");
        }
        other => return Err(format!("expected Ok probe outcome, got {other:?}").into()),
    }

    // 2. Out-of-process probe of hostile abort() .clap is cleanly isolated as CrashedSignal!
    let bad_res = sp16_audio::probe_clap_with_binary(bin, &crash_so, 3_000);
    assert!(
        matches!(bad_res, sp16_audio::ClapProbeOutcome::CrashedSignal { .. }),
        "expected CrashedSignal for hostile abort() .clap, got {bad_res:?}"
    );
    assert_eq!(
        bad_res.quarantine_reason(),
        Some(sp16_audio::ClapQuarantineReason::ProbeCrash)
    );

    Ok(())
}

#[test]
fn w1_d01_c7_render_backend_gles2_produces_non_black_capture_png(
) -> Result<(), Box<dyn std::error::Error>> {
    for backend in ["gles2", "gc320"] {
        let temp = TempDirGuard::create(&format!("c7_backend_{backend}"))?;
        let data_dir = temp.path().join("data");
        let capture_dir = temp.path().join("caps");

        let out = Command::new(BIN_PATH)
            .arg("--data-dir")
            .arg(&data_dir)
            .arg("--render-backend")
            .arg(backend)
            .arg("--headless-live-frames")
            .arg("3")
            .arg("--capture-dir")
            .arg(&capture_dir)
            .output()?;

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);

        assert_eq!(
            out.status.code(),
            Some(0),
            "--render-backend {backend} run failed (status={:?})\nstdout: {stdout}\nstderr: {stderr}",
            out.status
        );
        assert!(
            stdout.contains("sp16live --headless-live-frames: PASS")
                && stdout.contains("frames=3")
                && stdout.contains("captures=1"),
            "--render-backend {backend} missing expected PASS/frames=3/captures=1 banner\nstdout: {stdout}\nstderr: {stderr}"
        );

        let png_path = capture_dir.join("live-boot-home.png");
        assert!(
            png_path.is_file(),
            "--render-backend {backend}: expected captured PNG at {}",
            png_path.display()
        );
        let bytes = fs::read(&png_path)?;
        assert!(
            !bytes.is_empty(),
            "--render-backend {backend}: captured PNG live-boot-home.png is empty"
        );
        // Validates PNG signature, 800x480 RGBA8 IHDR, all chunk CRCs, zlib adler32,
        // canonical IEND, and > 4 distinct pixel channel byte values (proving non-black output).
        validate_png_800x480(&bytes, &format!("{backend}:live-boot-home.png"));
    }

    Ok(())
}

#[test]
fn wave2_dev_ctl_e2e_navigation_and_screenshot() -> Result<(), Box<dyn std::error::Error>> {
    let temp = TempDirGuard::create("wave2_dev_ctl")?;
    let data_dir = temp.path().join("data");
    fs::create_dir_all(&data_dir)?;
    let cmd_path = temp.path().join("dev_ctl.cmd");
    let ack_path = temp.path().join("dev_ctl.ack");
    let screenshot = format!("/tmp/sp16_e2e_devctl_{}.png", std::process::id());
    let screenshot_path = PathBuf::from(&screenshot);

    let commands = format!("NAV Sequencer\nTOUCH 400 240\nBTN PLAY\nSCREENSHOT {screenshot}\n");
    fs::write(&cmd_path, commands)?;

    let output = Command::new(BIN_PATH)
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--headless-live-frames")
        .arg("8")
        .env("SP16_DEV_CTL", "1")
        .env("SP16_DEV_CTL_CMD", &cmd_path)
        .env("SP16_DEV_CTL_ACK", &ack_path)
        .output()?;

    let png_bytes = fs::read(&screenshot_path).ok();
    let ack_bytes = fs::read(&ack_path).ok();

    // Clean up temp artifacts before asserting.
    let _ = fs::remove_file(&screenshot_path);
    let _ = fs::remove_file(format!("{screenshot}.tmp"));
    let _ = fs::remove_file(&cmd_path);
    let _ = fs::remove_file(&ack_path);
    let _ = fs::remove_file(format!("{}.tmp", ack_path.display()));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "dev-ctl run failed (status={:?})\nstdout: {stdout}\nstderr: {stderr}",
        output.status
    );

    let png = match png_bytes {
        Some(bytes) => bytes,
        None => {
            return Err(format!(
                "expected dev-ctl screenshot at {}",
                screenshot_path.display()
            )
            .into());
        }
    };
    assert!(
        png.len() >= PNG_SIGNATURE.len(),
        "dev-ctl screenshot too small ({} bytes)",
        png.len()
    );
    assert_eq!(
        &png[..PNG_SIGNATURE.len()],
        &PNG_SIGNATURE,
        "dev-ctl screenshot missing PNG signature"
    );

    let ack = match ack_bytes {
        Some(bytes) => bytes,
        None => return Err("expected dev-ctl ack file to exist".into()),
    };
    assert!(!ack.is_empty(), "dev-ctl ack file must be non-empty");

    Ok(())
}

#[test]
fn wave2_dev_ctl_e2e_partial_ack_batch_and_screenshot_jail() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = TempDirGuard::create("wave2_dev_ctl_batch")?;
    let data_dir = temp.path().join("data");
    fs::create_dir_all(&data_dir)?;
    let cmd_path = temp.path().join("dev_ctl_batch.cmd");
    let ack_path = temp.path().join("dev_ctl_batch.ack");
    let screenshot = format!("/tmp/sp16_e2e_devctl_batch_{}.png", std::process::id());
    let screenshot_path = PathBuf::from(&screenshot);
    let screenshot_tmp = format!("{screenshot}.tmp");
    let _ = fs::remove_file(&screenshot_path);
    let _ = fs::remove_file(&screenshot_tmp);

    let commands = format!(
        "\
NAV Mixer

   
TOUCH 200 200
KNOB 6 -2
SEL -128
PAD 15 127
PAD 0
BACKLIGHT 5
BTN PLAY
BTN STOP
BTN REC
BTN UNDO
BTN REDO
BTN BACK
BTN CONTEXT
BTN FX_PICKER
BTN POWER_SHEET
BTN RACK_LAYER
BTN HOME_DUAL
SCREENSHOT {screenshot}
# comment
BOGUS
NAV UNKNOWN
TOUCH 1 2 3
KNOB 0 1
KNOB 7 1
PAD 16
PAD 0 0
BACKLIGHT 0
BACKLIGHT 6
BTN UNKNOWN
SCREENSHOT /etc/passwd
SCREENSHOT /tmp/../x.png
SCREENSHOT /tmp/x.jpg
"
    );
    fs::write(&cmd_path, commands)?;

    let output = Command::new(BIN_PATH)
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--headless-live-frames")
        .arg("8")
        .env("SP16_DEV_CTL", "1")
        .env("SP16_DEV_CTL_CMD", &cmd_path)
        .env("SP16_DEV_CTL_ACK", &ack_path)
        .output()?;

    let png_bytes = fs::read(&screenshot_path).ok();
    let ack_bytes = fs::read(&ack_path).ok();
    let cmd_still_exists = cmd_path.exists();
    let ack_tmp_exists = PathBuf::from(format!("{}.tmp", ack_path.display())).exists();
    let screenshot_tmp_exists = PathBuf::from(&screenshot_tmp).exists();
    let _ = fs::remove_file(&screenshot_path);
    let _ = fs::remove_file(&screenshot_tmp);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "dev-ctl batch run failed (status={:?})\nstdout: {stdout}\nstderr: {stderr}",
        output.status
    );
    assert!(
        stdout.contains("sp16live --headless-live-frames: PASS")
            && stdout.contains("frames=8"),
        "missing PASS/frames=8 banner\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        !cmd_still_exists,
        "dev-ctl command file must be consumed and removed"
    );
    assert!(
        !screenshot_tmp_exists,
        "dev-ctl screenshot temp file must be cleaned up"
    );

    let png = match png_bytes {
        Some(bytes) => bytes,
        None => {
            return Err(format!(
                "expected dev-ctl screenshot at {}",
                screenshot_path.display()
            )
            .into());
        }
    };
    validate_png_800x480(&png, "wave2_dev_ctl_batch.png");

    let ack = match ack_bytes {
        Some(bytes) => String::from_utf8(bytes)?,
        None => return Err("expected dev-ctl batch ack file to exist".into()),
    };
    assert!(
        ack.starts_with("PARTIAL ok=19 bad=14 err=0 screen=Home frames="),
        "unexpected dev-ctl PARTIAL ack: {ack:?}"
    );
    assert!(ack.ends_with('\n'), "ack must be LF-terminated: {ack:?}");
    assert!(
        !ack_tmp_exists,
        "dev-ctl ack temp file must be cleaned up after commit"
    );

    Ok(())
}

#[test]
fn live_runtime_config_fallback_and_dev_ctl_error_ack() -> Result<(), Box<dyn std::error::Error>> {
    let temp = TempDirGuard::create("dev_ctl_err_config_fallback")?;
    let data_dir = temp.path().join("data");
    let config_dir = data_dir.join("config");
    fs::create_dir_all(&config_dir)?;
    let config_path = config_dir.join("sp16live.cbor");
    // Corrupt persisted config must fall back to defaults and be rewritten cleanly.
    fs::write(&config_path, b"not-valid-cbor-config")?;

    let cmd_path = temp.path().join("dev_ctl_err.cmd");
    let ack_path = temp.path().join("dev_ctl_err.ack");
    let collision_dir = format!("/tmp/sp16_e2e_devctl_dir_{}.png", std::process::id());
    let collision_tmp = format!("{collision_dir}.tmp");
    let _ = fs::remove_dir_all(&collision_dir);
    let _ = fs::remove_file(&collision_tmp);
    fs::create_dir_all(&collision_dir)?;

    let commands = format!("NAV Utility\nBOGUS\nSCREENSHOT {collision_dir}\n");
    fs::write(&cmd_path, commands)?;

    let output = Command::new(BIN_PATH)
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--headless-live-frames")
        .arg("4")
        .env("SP16_DEV_CTL", "1")
        .env("SP16_DEV_CTL_CMD", &cmd_path)
        .env("SP16_DEV_CTL_ACK", &ack_path)
        .output()?;

    let ack_bytes = fs::read(&ack_path).ok();
    let cmd_still_exists = cmd_path.exists();
    let collision_tmp_exists = PathBuf::from(&collision_tmp).exists();
    let collision_still_dir = PathBuf::from(&collision_dir).is_dir();
    let _ = fs::remove_dir_all(&collision_dir);
    let _ = fs::remove_file(&collision_tmp);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "config fallback run failed (status={:?})\nstdout: {stdout}\nstderr: {stderr}",
        output.status
    );
    assert!(
        stdout.contains("sp16live --headless-live-frames: PASS"),
        "missing PASS banner\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stderr.contains("sp16live: config initialized with defaults"),
        "expected config fallback log in stderr, got: {stderr}"
    );

    let loaded = PlatformConfig::load_from_file(&config_path)?;
    assert_eq!(loaded.validate(), Ok(()));
    assert_eq!(loaded, PlatformConfig::default());
    assert!((1..=5).contains(&loaded.backlight_level));
    assert!(!cmd_still_exists, "dev-ctl command file must be removed");
    assert!(
        collision_still_dir,
        "screenshot collision directory must remain untouched"
    );
    assert!(
        !collision_tmp_exists,
        "failed screenshot write must clean up its temp file"
    );

    let ack = match ack_bytes {
        Some(bytes) => String::from_utf8(bytes)?,
        None => return Err("expected dev-ctl ERR ack file to exist".into()),
    };
    assert!(
        ack.starts_with("ERR ok=1 bad=1 err=1 screen=Utility frames="),
        "unexpected dev-ctl ERR ack: {ack:?}"
    );
    assert!(ack.ends_with('\n'), "ack must be LF-terminated: {ack:?}");

    Ok(())
}

#[test]
fn live_runtime_dev_ctl_missing_ack_dir_and_disabled_channel(
) -> Result<(), Box<dyn std::error::Error>> {
    let temp = TempDirGuard::create("dev_ctl_missing_ack")?;
    let data_dir = temp.path().join("data");
    fs::create_dir_all(&data_dir)?;
    let cmd_path = temp.path().join("dev_ctl_missing_ack.cmd");
    let missing_ack = temp.path().join("missing_ack_dir").join("ack.txt");
    fs::write(&cmd_path, "NAV HOME\nBOGUS\n")?;

    let output = Command::new(BIN_PATH)
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--headless-live-frames")
        .arg("3")
        .env("SP16_DEV_CTL", "1")
        .env("SP16_DEV_CTL_CMD", &cmd_path)
        .env("SP16_DEV_CTL_ACK", &missing_ack)
        .output()?;

    let cmd_still_exists = cmd_path.exists();
    let ack_exists = missing_ack.exists();
    let ack_parent_exists = missing_ack
        .parent()
        .is_some_and(|parent| parent.exists());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "missing ack dir run failed (status={:?})\nstdout: {stdout}\nstderr: {stderr}",
        output.status
    );
    assert!(
        stdout.contains("sp16live --headless-live-frames: PASS"),
        "missing PASS banner\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        !cmd_still_exists,
        "dev-ctl cmd file must still be consumed even if ack dir is missing"
    );
    assert!(!ack_exists, "ack file must not be created in missing dir");
    assert!(
        !ack_parent_exists,
        "ack writer must not create missing parent directories"
    );

    // With `SP16_DEV_CTL` unset, the command file must be ignored and untouched.
    let disabled_cmd = temp.path().join("dev_ctl_disabled.cmd");
    let disabled_ack = temp.path().join("dev_ctl_disabled.ack");
    fs::write(&disabled_cmd, "NAV MIXER\n")?;
    let output_disabled = Command::new(BIN_PATH)
        .arg("--data-dir")
        .arg(&data_dir)
        .arg("--headless-live-frames")
        .arg("2")
        .env_remove("SP16_DEV_CTL")
        .env("SP16_DEV_CTL_CMD", &disabled_cmd)
        .env("SP16_DEV_CTL_ACK", &disabled_ack)
        .output()?;
    let stdout_disabled = String::from_utf8_lossy(&output_disabled.stdout);
    let stderr_disabled = String::from_utf8_lossy(&output_disabled.stderr);
    assert_eq!(
        output_disabled.status.code(),
        Some(0),
        "disabled dev-ctl run failed (status={:?})\nstdout: {stdout_disabled}\nstderr: {stderr_disabled}",
        output_disabled.status
    );
    assert!(
        disabled_cmd.exists(),
        "disabled dev-ctl channel must not consume the command file"
    );
    assert!(
        !disabled_ack.exists(),
        "disabled dev-ctl channel must not write an ack file"
    );

    Ok(())
}
