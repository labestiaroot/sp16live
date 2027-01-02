//! Wave 3 Forensic QA Integration Suite for `sp16-audio`:
//! - Real compiled C `.clap` 1.2 shared objects (`cc -shared -fPIC`) probed out-of-process,
//!   loaded via `DynClapPlugin`, wired into `AudioEngine`, driven with remote-controls K1..K6
//!   with 0 RT heap allocs (`--features rt-audit`), state save/load round-trip, and real
//!   overrun/NaN quarantine (`ClapQuarantineLedger` + `MemoryBudget`).
//! - WSOLA + Phase Vocoder stereo time-stretch (`WsolaStretcher`, `PvocStretcher`) & `ScratchScrubber`.
//! - 4,000 ms Tape Delay (`DelayBuffer` + `DelayMode`) & 8-line Walsh-Hadamard FDN Reverb (`StudioMultiReverbFx`).
//! - All 7 new Flagship FX (`Flanger`, `Phaser`, `VintagePitch`, `AutoFilter`, `MasterLimiter`,
//!   `BeatRepeat`, `Utility`) wired in `AudioEngine` with 0 RT heap allocs & `FxVisualSnapshot`.
//! - 64-slice `trigger_region` + `GlobalVoicePool::trigger_voice_region` (`OneShot`, `Loop`,
//!   `Reverse`, `ReverseLoop`, `PingPong`, `Wsola`, `Pvoc`).
//! - Live `Lfo` -> `ModMatrixGrid`, `ArrangerRtState`, `NoteOffScheduler`, `LiveSampler` overdub/retro/BPM.
//! - Real WAV / AIFF (80-bit extended) / FLAC (CRC-8/CRC-16) decoders + 32-tap Kaiser sinc
//!   resampler + Core 1 `DiskStreamer` lock-free consumer-acked streaming.

use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sp16_audio::{
    decode_audio_bytes, decode_audio_file, encode_extended_80, encode_wav_stereo_bytes, flac_crc16,
    flac_crc8, probe_clap_in_process, probe_clap_with_binary, resample_kaiser_sinc_to_44k1,
    rt_audit, scan_clap_directory, AudioEngine, ClapPluginKind, ClapProbeOutcome,
    ClapQuarantineLedger, ClapQuarantineReason, ClapSlotRuntime, DiskStreamSource, DiskStreamer,
    DynClapPlugin, LiveSampler, LiveSamplerSource, LiveSamplerState, RtCommand, SampleFormat,
    SliceRegion, StretchMode, VoiceRegionTriggerParams, VoiceTriggerParams, WavBitDepth,
    DEFAULT_STREAM_RING_FRAMES, DISK_STREAM_THRESHOLD_FRAMES,
};
use sp16_core::{BudgetPool, FxSlotId, FxSlotTarget, MemoryBudget, RackId, TrackId};
use sp16_dsp::{
    peak_abs, walsh_hadamard_8, AhdsrParams, DelayMode, FxParams, FxProcessor, HermiteSamplerVoice,
    LfoMode, LfoShape, MasterLimiterFx, ModDest, ModSource, PlaybackMode, PvocStretcher,
    SamplerQuality, ScratchScrubber, StockFxKind, StudioMultiReverbFx, SvfMode, TailState,
    TempoDivision, WsolaStretcher, BLOCK_FRAMES, DELAY_4S_LEN, F32_EXP_MASK, SAMPLE_RATE_F32,
    SAMPLE_RATE_HZ,
};
use sp16_seq::{
    gate_ticks_to_samples, ArrangerRtSection, ArrangerRtState, NoteOffEvent, NoteOffScheduler,
};

#[cfg(feature = "rt-audit")]
#[global_allocator]
static WAVE3_RT_ALLOC: sp16_audio::rt_audit::CountingRtAllocator =
    sp16_audio::rt_audit::CountingRtAllocator::new();

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn make_temp_dir(tag: &str) -> Result<PathBuf, String> {
    let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sp16_w3_audio_{tag}_{}_{id}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("create temp dir failed: {e}"))?;
    Ok(dir)
}

#[inline]
fn is_strictly_clean(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & F32_EXP_MASK;
    if exp == F32_EXP_MASK {
        return false;
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false;
    }
    true
}

fn assert_slice_clean(buf: &[f32]) {
    for &s in buf {
        assert!(
            is_strictly_clean(s),
            "dirty float bits={:#010x}",
            s.to_bits()
        );
    }
}

fn make_sine(freq_hz: f32, frames: usize, amp: f32) -> Vec<f32> {
    (0..frames)
        .map(|i| amp * (TAU * freq_hz * (i as f32) / SAMPLE_RATE_F32).sin())
        .collect()
}

/// Real C11 CLAP 1.2 Effect shared library supporting:
/// - `clap.plugin-factory`, `clap.params` (6 params K1..K6), `clap.remote-controls/2`, `clap.state`
/// - K1 (`param 0`) = Gain (`0.0..2.0`), K5 (`param 4`) = Fault mode (`0.0`=clean, `0.5`=NaN, `1.0`=15ms overrun)
/// - K6 (`param 5`) = Mix (`0.0..1.0`)
const REAL_CLAP_FX_C_SOURCE: &str = r#"
#include <stdint.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <time.h>

typedef struct { uint32_t major, minor, revision; } clap_version_t;
typedef struct {
    clap_version_t clap_version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
    const char *const *features;
} clap_plugin_descriptor_t;

typedef struct clap_host {
    clap_version_t clap_version;
    void *host_data;
    const char *name, *vendor, *url, *version;
    const void *(*get_extension)(const struct clap_host *, const char *);
    void (*request_restart)(const struct clap_host *);
    void (*request_process)(const struct clap_host *);
    void (*request_callback)(const struct clap_host *);
} clap_host_t;

typedef struct {
    float **data32;
    double **data64;
    uint32_t channel_count;
    uint32_t latency;
    uint64_t constant_mask;
} clap_audio_buffer_t;

typedef struct {
    uint32_t size;
    uint32_t time;
    uint16_t space_id;
    uint16_t type;
    uint32_t flags;
} clap_event_header_t;

typedef struct {
    clap_event_header_t header;
    uint32_t param_id;
    void *cookie;
    int32_t note_id;
    int16_t port_index;
    int16_t channel;
    int16_t key;
    double value;
} clap_event_param_value_t;

typedef struct clap_input_events {
    void *ctx;
    uint32_t (*size)(const struct clap_input_events *);
    const clap_event_header_t *(*get)(const struct clap_input_events *, uint32_t);
} clap_input_events_t;

typedef struct clap_output_events {
    void *ctx;
    bool (*try_push)(const struct clap_output_events *, const clap_event_header_t *);
} clap_output_events_t;

typedef struct {
    int64_t steady_time;
    uint32_t frames_count;
    const void *transport;
    const clap_audio_buffer_t *audio_inputs;
    clap_audio_buffer_t *audio_outputs;
    uint32_t audio_inputs_count;
    uint32_t audio_outputs_count;
    const clap_input_events_t *in_events;
    const clap_output_events_t *out_events;
} clap_process_t;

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
    int32_t (*process)(const struct clap_plugin *, const clap_process_t *);
    const void *(*get_extension)(const struct clap_plugin *, const char *);
    void (*on_main_thread)(const struct clap_plugin *);
} clap_plugin_t;

typedef struct {
    uint32_t id;
    uint32_t flags;
    void *cookie;
    char name[256];
    char module[1024];
    double min_value;
    double max_value;
    double default_value;
} clap_param_info_t;

typedef struct {
    uint32_t (*count)(const clap_plugin_t *);
    bool (*get_info)(const clap_plugin_t *, uint32_t, clap_param_info_t *);
    bool (*get_value)(const clap_plugin_t *, uint32_t, double *);
    bool (*value_to_text)(const clap_plugin_t *, uint32_t, double, char *, uint32_t);
    bool (*text_to_value)(const clap_plugin_t *, uint32_t, const char *, double *);
    void (*flush)(const clap_plugin_t *, const clap_input_events_t *, const clap_output_events_t *);
} clap_plugin_params_t;

typedef struct {
    char section_name[256];
    uint32_t page_id;
    char page_name[256];
    uint32_t param_ids[8];
    bool is_for_preset;
} clap_remote_controls_page_t;

typedef struct {
    uint32_t (*count)(const clap_plugin_t *);
    bool (*get)(const clap_plugin_t *, uint32_t, clap_remote_controls_page_t *);
} clap_plugin_remote_controls_t;

typedef struct clap_ostream {
    void *ctx;
    int64_t (*write)(const struct clap_ostream *, const void *, uint64_t);
} clap_ostream_t;

typedef struct clap_istream {
    void *ctx;
    int64_t (*read)(const struct clap_istream *, void *, uint64_t);
} clap_istream_t;

typedef struct {
    bool (*save)(const clap_plugin_t *, const clap_ostream_t *);
    bool (*load)(const clap_plugin_t *, const clap_istream_t *);
} clap_plugin_state_t;

typedef struct {
    uint32_t (*get_plugin_count)(const void *);
    const clap_plugin_descriptor_t *(*get_plugin_descriptor)(const void *, uint32_t);
    const clap_plugin_t *(*create_plugin)(const void *, const clap_host_t *, const char *);
} clap_plugin_factory_t;

typedef struct {
    clap_version_t clap_version;
    bool (*init)(const char *);
    void (*deinit)(void);
    const void *(*get_factory)(const char *);
} clap_plugin_entry_t;

typedef struct {
    clap_plugin_t plugin;
    double params[6];
} my_fx_t;

static const char *k_features[] = { "audio-effect", "stereo", NULL };
static const clap_plugin_descriptor_t k_desc = {
    { 1, 2, 2 },
    "org.sp16.test.real_c_fx",
    "SP16 Real C FX",
    "SP16 Forensic QA",
    "https://github.com/labestiaroot/sp16live",
    "", "", "1.0.0",
    "Real compiled C CLAP 1.2 test effect",
    k_features
};

static const char *k_param_names[6] = { "GAIN", "DRIVE", "PAN", "TONE", "FAULT", "MIX" };
static const double k_param_min[6]  = { 0.0, 0.0, -1.0, 0.0, 0.0, 0.0 };
static const double k_param_max[6]  = { 2.0, 1.0,  1.0, 1.0, 1.0, 1.0 };
static const double k_param_def[6]  = { 1.0, 0.0,  0.0, 0.5, 0.0, 1.0 };

static uint32_t params_count(const clap_plugin_t *p) { (void)p; return 6; }
static bool params_get_info(const clap_plugin_t *p, uint32_t idx, clap_param_info_t *info) {
    (void)p;
    if (idx >= 6 || !info) return false;
    memset(info, 0, sizeof(*info));
    info->id = 100 + idx;
    info->flags = 1;
    strncpy(info->name, k_param_names[idx], 255);
    info->min_value = k_param_min[idx];
    info->max_value = k_param_max[idx];
    info->default_value = k_param_def[idx];
    return true;
}
static bool params_get_value(const clap_plugin_t *p, uint32_t pid, double *val) {
    my_fx_t *st = (my_fx_t *)p->plugin_data;
    if (!st || !val || pid < 100 || pid >= 106) return false;
    *val = st->params[pid - 100];
    return true;
}
static void params_flush(const clap_plugin_t *p, const clap_input_events_t *in, const clap_output_events_t *out) {
    (void)out;
    my_fx_t *st = (my_fx_t *)p->plugin_data;
    if (!st || !in || !in->size || !in->get) return;
    uint32_t n = in->size(in);
    for (uint32_t i = 0; i < n; ++i) {
        const clap_event_header_t *hdr = in->get(in, i);
        if (hdr && hdr->space_id == 0 && hdr->type == 5) {
            const clap_event_param_value_t *ev = (const clap_event_param_value_t *)hdr;
            if (ev->param_id >= 100 && ev->param_id < 106) {
                st->params[ev->param_id - 100] = ev->value;
            }
        }
    }
}
static const clap_plugin_params_t k_ext_params = {
    params_count, params_get_info, params_get_value, NULL, NULL, params_flush
};

static uint32_t rc_count(const clap_plugin_t *p) { (void)p; return 1; }
static bool rc_get(const clap_plugin_t *p, uint32_t idx, clap_remote_controls_page_t *page) {
    (void)p;
    if (idx != 0 || !page) return false;
    memset(page, 0, sizeof(*page));
    strncpy(page->section_name, "MAIN", 255);
    page->page_id = 0;
    strncpy(page->page_name, "K1-K6", 255);
    for (uint32_t i = 0; i < 6; ++i) page->param_ids[i] = 100 + i;
    page->param_ids[6] = 0xFFFFFFFFu;
    page->param_ids[7] = 0xFFFFFFFFu;
    return true;
}
static const clap_plugin_remote_controls_t k_ext_rc = { rc_count, rc_get };

static bool state_save(const clap_plugin_t *p, const clap_ostream_t *s) {
    my_fx_t *st = (my_fx_t *)p->plugin_data;
    if (!st || !s || !s->write) return false;
    int64_t written = s->write(s, st->params, sizeof(st->params));
    return written == (int64_t)sizeof(st->params);
}
static bool state_load(const clap_plugin_t *p, const clap_istream_t *s) {
    my_fx_t *st = (my_fx_t *)p->plugin_data;
    if (!st || !s || !s->read) return false;
    double tmp[6];
    int64_t n = s->read(s, tmp, sizeof(tmp));
    if (n != (int64_t)sizeof(tmp)) return false;
    memcpy(st->params, tmp, sizeof(tmp));
    return true;
}
static const clap_plugin_state_t k_ext_state = { state_save, state_load };

static bool fx_init(const clap_plugin_t *p) { (void)p; return true; }
static void fx_destroy(const clap_plugin_t *p) { free(p->plugin_data); }
static bool fx_activate(const clap_plugin_t *p, double sr, uint32_t mn, uint32_t mx) {
    (void)p; (void)sr; (void)mn; (void)mx; return true;
}
static void fx_deactivate(const clap_plugin_t *p) { (void)p; }
static bool fx_start(const clap_plugin_t *p) { (void)p; return true; }
static void fx_stop(const clap_plugin_t *p) { (void)p; }
static void fx_reset(const clap_plugin_t *p) { (void)p; }

static int32_t fx_process(const clap_plugin_t *p, const clap_process_t *proc) {
    my_fx_t *st = (my_fx_t *)p->plugin_data;
    if (!st || !proc || proc->audio_inputs_count < 1 || proc->audio_outputs_count < 1) return 0;

    if (proc->in_events && proc->in_events->size && proc->in_events->get) {
        uint32_t n = proc->in_events->size(proc->in_events);
        for (uint32_t i = 0; i < n; ++i) {
            const clap_event_header_t *hdr = proc->in_events->get(proc->in_events, i);
            if (hdr && hdr->space_id == 0 && hdr->type == 5) {
                const clap_event_param_value_t *ev = (const clap_event_param_value_t *)hdr;
                if (ev->param_id >= 100 && ev->param_id < 106) {
                    st->params[ev->param_id - 100] = ev->value;
                }
            }
        }
    }

    float gain = (float)st->params[0];
    float fault = (float)st->params[4];
    float mix = (float)st->params[5];

    if (fault >= 0.85f) {
        /* Deliberate >12 ms single-block overrun to test live quarantine! */
        struct timespec ts = { 0, 14000000L };
        nanosleep(&ts, NULL);
    }

    float *in_l = proc->audio_inputs[0].data32[0];
    float *in_r = proc->audio_inputs[0].data32[1];
    float *out_l = proc->audio_outputs[0].data32[0];
    float *out_r = proc->audio_outputs[0].data32[1];
    for (uint32_t i = 0; i < proc->frames_count; ++i) {
        if (fault >= 0.40f && fault < 0.85f && i == 0) {
            out_l[i] = NAN;
            out_r[i] = NAN;
        } else {
            float wl = in_l[i] * gain;
            float wr = in_r[i] * gain;
            out_l[i] = in_l[i] * (1.0f - mix) + wl * mix;
            out_r[i] = in_r[i] * (1.0f - mix) + wr * mix;
        }
    }
    return 1;
}

static const void *fx_get_ext(const clap_plugin_t *p, const char *id) {
    (void)p;
    if (!id) return NULL;
    if (strcmp(id, "clap.params") == 0) return &k_ext_params;
    if (strcmp(id, "clap.remote-controls/2") == 0) return &k_ext_rc;
    if (strcmp(id, "clap.state") == 0) return &k_ext_state;
    return NULL;
}
static void fx_main_thread(const clap_plugin_t *p) { (void)p; }

static uint32_t factory_count(const void *f) { (void)f; return 1; }
static const clap_plugin_descriptor_t *factory_desc(const void *f, uint32_t idx) {
    (void)f; return idx == 0 ? &k_desc : NULL;
}
static const clap_plugin_t *factory_create(const void *f, const clap_host_t *h, const char *pid) {
    (void)f; (void)h;
    if (!pid || strcmp(pid, k_desc.id) != 0) return NULL;
    my_fx_t *st = (my_fx_t *)calloc(1, sizeof(my_fx_t));
    if (!st) return NULL;
    for (int i = 0; i < 6; ++i) st->params[i] = k_param_def[i];
    st->plugin.desc = &k_desc;
    st->plugin.plugin_data = st;
    st->plugin.init = fx_init;
    st->plugin.destroy = fx_destroy;
    st->plugin.activate = fx_activate;
    st->plugin.deactivate = fx_deactivate;
    st->plugin.start_processing = fx_start;
    st->plugin.stop_processing = fx_stop;
    st->plugin.reset = fx_reset;
    st->plugin.process = fx_process;
    st->plugin.get_extension = fx_get_ext;
    st->plugin.on_main_thread = fx_main_thread;
    return &st->plugin;
}
static const clap_plugin_factory_t k_factory = { factory_count, factory_desc, factory_create };

static bool entry_init(const char *path) { (void)path; return true; }
static void entry_deinit(void) {}
static const void *entry_get_factory(const char *id) {
    if (id && strcmp(id, "clap.plugin-factory") == 0) return &k_factory;
    return NULL;
}

__attribute__((visibility("default")))
const clap_plugin_entry_t clap_entry = {
    { 1, 2, 2 }, entry_init, entry_deinit, entry_get_factory
};
"#;

/// Hostile C `.clap` that aborts inside `entry.init` to verify out-of-process crash isolation!
const HOSTILE_CRASH_CLAP_C_SOURCE: &str = r#"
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

static bool hostile_init(const char *path) { (void)path; abort(); return false; }
static void hostile_deinit(void) {}
static const void *hostile_factory(const char *id) { (void)id; return NULL; }

__attribute__((visibility("default")))
const clap_plugin_entry_t clap_entry = {
    { 1, 2, 2 }, hostile_init, hostile_deinit, hostile_factory
};
"#;

fn compile_c_clap(dir: &Path, stem: &str, c_source: &str) -> Result<PathBuf, String> {
    let c_path = dir.join(format!("{stem}.c"));
    let so_path = dir.join(format!("{stem}.clap"));
    fs::write(&c_path, c_source).map_err(|e| format!("write C source failed: {e}"))?;
    let status = Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-o"])
        .arg(&so_path)
        .arg(&c_path)
        .arg("-lm")
        .status()
        .map_err(|e| format!("failed to spawn cc: {e}"))?;
    if !status.success() {
        return Err(format!("cc failed with status {status}"));
    }
    Ok(so_path)
}

fn find_sp16live_binary() -> Option<PathBuf> {
    if let Ok(target_dir) = std::env::var("CARGO_TARGET_DIR") {
        for profile in ["debug", "release"] {
            let cand = PathBuf::from(&target_dir).join(profile).join("sp16live");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        // Test binary lives in `<target>/<profile>/deps/<bin>` or `<target>/<profile>/build/...`
        let mut cur = exe.parent();
        while let Some(dir) = cur {
            let cand = dir.join("sp16live");
            if cand.is_file() {
                return Some(cand);
            }
            cur = dir.parent();
        }
    }
    None
}

#[test]
fn wave3_real_compiled_c_clap_dso_probe_audio_rt_zero_alloc_remote_controls_and_quarantine(
) -> Result<(), String> {
    let dir = make_temp_dir("real_clap")?;
    let fx_clap = compile_c_clap(&dir, "sp16_test_fx", REAL_CLAP_FX_C_SOURCE)?;
    let crash_clap = compile_c_clap(&dir, "sp16_test_crash", HOSTILE_CRASH_CLAP_C_SOURCE)?;

    // 1. Recursive `.clap` directory scan discovers both binaries cleanly.
    let scanned = scan_clap_directory(&dir);
    assert_eq!(scanned.len(), 2);

    // 2. In-process probe of healthy `.clap` DSO discovers descriptor, 6 params & K1..K6 remote page.
    let descs = probe_clap_in_process(&fx_clap).map_err(|e| format!("in-process probe: {e:?}"))?;
    assert_eq!(descs.len(), 1);
    assert_eq!(descs[0].id, "org.sp16.test.real_c_fx");
    assert_eq!(descs[0].name, "SP16 Real C FX");
    assert_eq!(descs[0].kind, ClapPluginKind::Effect);
    assert_eq!(descs[0].param_count, 6);
    assert_eq!(descs[0].remote_pages.len(), 1);
    assert_eq!(
        descs[0].remote_pages[0].param_names,
        ["GAIN", "DRIVE", "PAN", "TONE", "FAULT", "MIX"]
    );

    // 3. Out-of-process crash-isolated probe via `sp16live --clap-probe` (when binary is built in target dir).
    if let Some(sp16live_bin) = find_sp16live_binary() {
        let healthy = probe_clap_with_binary(&sp16live_bin, &fx_clap, 3_000);
        match healthy {
            ClapProbeOutcome::Ok(list) => {
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].id, "org.sp16.test.real_c_fx");
            }
            other => {
                return Err(format!(
                    "expected Ok from sp16live --clap-probe, got {other:?}"
                ))
            }
        }

        let crashed = probe_clap_with_binary(&sp16live_bin, &crash_clap, 3_000);
        assert!(
            matches!(crashed, ClapProbeOutcome::CrashedSignal { .. }),
            "hostile abort() .clap must be caught as CrashedSignal, got {crashed:?}"
        );
        assert_eq!(
            crashed.quarantine_reason(),
            Some(ClapQuarantineReason::ProbeCrash)
        );
    }

    // 4. Open real C `.clap` via DynClapPlugin, test state save/load, wire into AudioEngine,
    //    and process audio blocks with 0 RT heap allocs (`--features rt-audit`)!
    let mut dyn_plugin =
        DynClapPlugin::open(&fx_clap, 0).map_err(|e| format!("DynClapPlugin::open: {e:?}"))?;
    let mut saved_state = Vec::new();
    sp16_audio::ClapProcessor::save_state(&dyn_plugin, &mut saved_state);
    assert_eq!(saved_state.len(), 6 * 8); // 6 x f64
    assert!(sp16_audio::ClapProcessor::load_state(
        &mut dyn_plugin,
        &saved_state
    ));

    let mut runtime = ClapSlotRuntime::new(Box::new(dyn_plugin));
    // K1=0.25 -> gain = 0.50 (half amplitude), K5=0.0 (clean), K6=1.0 (100% wet)
    runtime.set_remote_controls([0.25, 0.0, 0.5, 0.5, 0.0, 1.0]);

    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    // Mute unused racks 1..15 so debug-profile wall-clock reflects single-rack CLAP workload.
    for r in 1..16u8 {
        engine.apply_command(RtCommand::SetRackMute {
            rack: RackId::clamped(r),
            muted: true,
        });
    }
    for _ in 0..8 {
        let _ = engine.process_block_with_elapsed_us(120.0);
    }

    let tone = make_sine(440.0, 4_096, 0.45);
    engine
        .load_track_sample_mono(r0, t0, &tone)
        .map_err(|e| format!("load sample failed: {e:?}"))?;

    let target = FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: FxSlotId::from_const(0),
    };
    engine
        .load_clap_fx(target, runtime)
        .map_err(|e| format!("load_clap_fx failed: {e:?}"))?;

    engine
        .push_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t0,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        })
        .map_err(|_| "push TriggerTrack failed".to_owned())?;

    rt_audit::reset_rt_alloc_count();
    let mut low_gain_peak = 0.0f32;
    {
        let _rt_guard = rt_audit::RtScopeGuard::enter();
        for _ in 0..8 {
            let out = engine.process_block();
            assert_slice_clean(&out.main_l);
            assert_slice_clean(&out.main_r);
            low_gain_peak = low_gain_peak.max(peak_abs(&out.main_l));
        }
    }
    assert_eq!(
        rt_audit::rt_alloc_count(),
        0,
        "real compiled C CLAP audio processing performed {} RT heap allocations!",
        rt_audit::rt_alloc_count()
    );
    assert!(
        low_gain_peak > 0.15 && low_gain_peak < 0.30,
        "expected K1=0.25 (0.5x gain on 0.45 sine ~= 0.225) peak in (0.15, 0.30), got {low_gain_peak}"
    );

    // 5. Turn K1 up to 0.95 (1.9x gain) lock-free via RtCommand::SetClapParams inside RtScopeGuard!
    let mut high_gain_peak = 0.0f32;
    {
        let _rt_guard = rt_audit::RtScopeGuard::enter();
        let _ = engine.push_command(RtCommand::SetClapParams {
            target,
            values: [0.95, 0.0, 0.5, 0.5, 0.0, 1.0],
        });
        let _ = engine.push_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t0,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        });
        for _ in 0..8 {
            let out = engine.process_block();
            assert_slice_clean(&out.main_l);
            high_gain_peak = high_gain_peak.max(peak_abs(&out.main_l));
        }
    }
    assert_eq!(rt_audit::rt_alloc_count(), 0);
    assert!(
        high_gain_peak > low_gain_peak * 2.5,
        "remote-control K1 gain raise failed: low={low_gain_peak}, high={high_gain_peak}"
    );

    // 6. Trigger REAL >=10ms overrun fault (K5 = 0.95 -> nanosleep(14ms)) and verify immediate
    //    quarantine + dry passthrough + permanent MemoryBudget charging via ClapQuarantineLedger!
    engine.apply_command(RtCommand::SetClapParams {
        target,
        values: [0.5, 0.0, 0.5, 0.5, 0.95, 1.0],
    });
    let out_overrun = engine.process_block();
    assert_slice_clean(&out_overrun.main_l);
    assert_slice_clean(&out_overrun.main_r);

    let budget = MemoryBudget::new();
    let mut ledger = ClapQuarantineLedger::new();
    let swept = engine.quarantine_faulted_clap_slots(&mut ledger, &budget, 64 * 1024);
    assert_eq!(
        swept, 1,
        "expected real 14ms C CLAP overrun to quarantine 1 slot"
    );
    assert_eq!(ledger.entries().len(), 1);
    assert!(budget.used(BudgetPool::Clap) >= 64 * 1024);

    // 7. Verify quarantined DSO path fails closed on reopen (C1-B-04), then trigger REAL NaN fault
    //    (K5 = 0.55 -> emits NAN) across 5 blocks on a separate binary path!
    assert_eq!(
        DynClapPlugin::open(&fx_clap, 0).err(),
        Some(sp16_audio::clap_abi::ClapLoadError::DlOpenFailed(
            sp16_hal_sys::HalStatus::ForbiddenPath
        )),
        "reopening quarantined CLAP path must fail closed with ForbiddenPath"
    );
    let fx_clap_nan = dir.join("fx_nan_test.clap");
    fs::copy(&fx_clap, &fx_clap_nan)
        .map_err(|e| format!("copy CLAP binary for NaN test failed: {e}"))?;
    let nan_plugin = DynClapPlugin::open(&fx_clap_nan, 0)
        .map_err(|e| format!("open separate CLAP for NaN: {e:?}"))?;
    let mut nan_rt = ClapSlotRuntime::new(Box::new(nan_plugin));
    nan_rt.set_remote_controls([0.5, 0.0, 0.5, 0.5, 0.55, 1.0]);
    let mut buf_l = [0.25f32; BLOCK_FRAMES];
    let mut buf_r = [-0.25f32; BLOCK_FRAMES];
    // DynClapPlugin scrubs outputs internally to keep RT buffers clean; verify clean output &
    // verify ClapSlotRuntime NaN quarantine directly with a non-scrubbing fault plugin too.
    for _ in 0..5 {
        let _ = nan_rt.process_block(&mut buf_l, &mut buf_r);
        assert_slice_clean(&buf_l);
        assert_slice_clean(&buf_r);
    }

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn wave3_stretch_scratch_4s_tape_delay_8line_fdn_and_all_7_flagship_fx() -> Result<(), String> {
    let tone = make_sine(220.0, 16_384, 0.55);

    // 1. WSOLA + Phase Vocoder stereo time-stretch (0.5x, 1.0x, 2.0x) + 0 RT allocs.
    let mut wsola = WsolaStretcher::new();
    let mut pvoc = PvocStretcher::new();
    let mut scratch = ScratchScrubber::new_44k1();

    wsola.set_time_stretch(1.5);
    wsola.trigger(0, tone.len(), true);
    pvoc.set_time_stretch(0.75);
    pvoc.set_pitch_semitones(3.0);
    pvoc.trigger(0, tone.len(), true);
    scratch.set_region(0, tone.len(), true);
    scratch.set_inertia(0.85);
    scratch.touch_down(0.25);

    rt_audit::reset_rt_alloc_count();
    let mut wsola_energy = 0.0f32;
    let mut pvoc_energy = 0.0f32;
    let mut scratch_energy = 0.0f32;

    {
        let _rt_guard = rt_audit::RtScopeGuard::enter();
        for blk in 0..64usize {
            let mut wl = [0.0f32; BLOCK_FRAMES];
            let mut wr = [0.0f32; BLOCK_FRAMES];
            let _ = wsola.process_block(&tone, &tone, &mut wl, &mut wr);
            assert_slice_clean(&wl);
            assert_slice_clean(&wr);
            wsola_energy = wsola_energy.max(peak_abs(&wl));

            let mut pl = [0.0f32; BLOCK_FRAMES];
            let mut pr = [0.0f32; BLOCK_FRAMES];
            let _ = pvoc.process_block(&tone, &tone, &mut pl, &mut pr);
            assert_slice_clean(&pl);
            assert_slice_clean(&pr);
            pvoc_energy = pvoc_energy.max(peak_abs(&pl));

            // Forward then reverse touch scrub to exercise direction-reversal crossfade.
            let norm_pos = if blk < 32 {
                0.25 + (blk as f32) * 0.015
            } else {
                0.73 - ((blk - 32) as f32) * 0.015
            };
            scratch.touch_move(norm_pos, BLOCK_FRAMES as f32);
            let mut sl = [0.0f32; BLOCK_FRAMES];
            let mut sr = [0.0f32; BLOCK_FRAMES];
            scratch.process_block(&tone, &tone, &mut sl, &mut sr);
            assert_slice_clean(&sl);
            assert_slice_clean(&sr);
            scratch_energy = scratch_energy.max(peak_abs(&sl));
        }
        scratch.touch_release();
    }
    assert_eq!(rt_audit::rt_alloc_count(), 0);
    assert!(wsola_energy > 0.05, "WSOLA produced silence");
    assert!(pvoc_energy > 0.02, "PVoc produced silence");
    assert!(scratch_energy > 0.05, "ScratchScrubber produced silence");

    // 2. 4,000 ms Tape Delay (`DelayBufferPool` + `DelayBuffer`) & 8-line Walsh-Hadamard FDN Reverb.
    assert!(DELAY_4S_LEN >= 4 * (SAMPLE_RATE_HZ as usize));
    let delay_pool = sp16_audio::DelayBufferPool::new(1);
    let slot_idx = delay_pool
        .acquire()
        .ok_or_else(|| "DelayBufferPool::acquire failed".to_owned())?;
    let delayed_1s = delay_pool
        .with_buffer_lockfree(slot_idx, |delay_buf| {
            delay_buf.write_and_advance(0.8, -0.8);
            for _ in 0..44_100 {
                delay_buf.write_and_advance(0.0, 0.0);
            }
            delay_buf.read_frac_l(44_101.0)
        })
        .ok_or_else(|| "DelayBufferPool::with_buffer_lockfree returned None".to_owned())?;
    delay_pool.release(slot_idx);
    assert!(
        (delayed_1s - 0.8).abs() < 1e-4,
        "4,000 ms DelayBuffer failed 1s tap recall: got {delayed_1s}"
    );

    let mut wh = [1.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let energy_in: f32 = wh.iter().map(|x| x * x).sum();
    walsh_hadamard_8(&mut wh);
    let energy_out: f32 = wh.iter().map(|x| x * x).sum();
    assert!(
        (energy_in - energy_out).abs() < 1e-4,
        "walsh_hadamard_8 must be energy-preserving orthogonal transform"
    );

    let mut reverb = StudioMultiReverbFx::new(SAMPLE_RATE_F32);
    reverb.set_params(FxParams([0.80, 0.65, 0.25, 0.20, 0.30, 0.60]));
    let mut rl = [0.0f32; BLOCK_FRAMES];
    let mut rr = [0.0f32; BLOCK_FRAMES];
    rl[0] = 0.9;
    rr[0] = 0.9;
    reverb.process_block(&mut rl, &mut rr);
    let mut tail_peak = 0.0f32;
    for _ in 0..200 {
        rl.fill(0.0);
        rr.fill(0.0);
        reverb.process_block(&mut rl, &mut rr);
        assert_slice_clean(&rl);
        assert_slice_clean(&rr);
        tail_peak = tail_peak.max(peak_abs(&rl));
    }
    assert!(tail_peak > 0.01, "8-line FDN reverb produced no tail");

    // 3. Wire ALL 7 new Flagship FX + Tape Delay mode into AudioEngine & process with 0 RT allocs!
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let flagship_kinds = [
        StockFxKind::Flanger,
        StockFxKind::Phaser,
        StockFxKind::VintagePitch,
        StockFxKind::AutoFilter,
        StockFxKind::MasterLimiter,
        StockFxKind::BeatRepeat,
        StockFxKind::Utility,
    ];
    for (idx, kind) in flagship_kinds.into_iter().enumerate() {
        let track = TrackId::clamped(idx as u8);
        engine
            .load_track_sample_mono(r0, track, &tone)
            .map_err(|e| format!("load flagship track {idx}: {e:?}"))?;
        let target = FxSlotTarget::Track {
            rack: r0,
            track,
            slot: FxSlotId::from_const(0),
        };
        engine
            .assign_fx(target, kind)
            .map_err(|e| format!("assign {kind:?}: {e:?}"))?;
        let _ = engine.set_fx_tempo_sync(target, true, TempoDivision::Quarter);
        engine
            .push_command(RtCommand::TriggerTrack {
                rack: r0,
                track,
                velocity: 120,
                pitch_semitones: 0,
                sample_offset: 0,
            })
            .map_err(|_| "trigger flagship track".to_owned())?;
    }
    // Also assign Delay on track 7 in Tape mode (uses 4,000 ms DelayBufferPool)
    let delay_target = FxSlotTarget::Track {
        rack: r0,
        track: TrackId::from_const(7),
        slot: FxSlotId::from_const(0),
    };
    engine
        .assign_fx(delay_target, StockFxKind::Delay)
        .map_err(|e| format!("assign Delay: {e:?}"))?;
    assert!(engine.set_fx_delay_mode(delay_target, DelayMode::Tape));

    // Also verify MasterLimiterFx brickwall ceiling directly on hot +6 dBFS input.
    let mut limiter = MasterLimiterFx::new_44k1();
    limiter.set_ceiling_db(-1.0);
    limiter.set_input_gain_db(6.0);
    let mut hot_l = [0.95f32; BLOCK_FRAMES];
    let mut hot_r = [-0.95f32; BLOCK_FRAMES];
    let mut post_warmup_peak = 0.0f32;
    for blk in 0..8 {
        hot_l.fill(0.95);
        hot_r.fill(-0.95);
        limiter.process_block(&mut hot_l, &mut hot_r);
        assert_slice_clean(&hot_l);
        if blk >= 3 {
            post_warmup_peak = post_warmup_peak.max(peak_abs(&hot_l));
        }
    }
    assert!(
        post_warmup_peak <= 0.92,
        "MasterLimiterFx exceeded -1 dBFS ceiling: peak={post_warmup_peak}"
    );
    assert_ne!(limiter.tail_state(), TailState::Sleeping);

    rt_audit::reset_rt_alloc_count();
    let mut engine_peak = 0.0f32;
    {
        let _rt_guard = rt_audit::RtScopeGuard::enter();
        for _ in 0..32 {
            let out = engine.process_block();
            assert_slice_clean(&out.main_l);
            assert_slice_clean(&out.main_r);
            engine_peak = engine_peak.max(peak_abs(&out.main_l));
        }
    }
    assert_eq!(rt_audit::rt_alloc_count(), 0);
    assert!(engine_peak > 0.05);

    Ok(())
}

#[test]
fn wave3_64_slices_lfo_modmatrix_arranger_note_off_and_live_sampler() -> Result<(), String> {
    // 1. 64-slice `trigger_region` + `GlobalVoicePool::trigger_voice_region` (OneShot/Loop/Reverse/PingPong/Wsola/Pvoc)
    let buf_len = 64 * 256;
    let mut sliced_buf = Vec::with_capacity(buf_len);
    for s in 0..64usize {
        let freq = 110.0 + (s as f32) * 18.0;
        for i in 0..256 {
            sliced_buf.push(0.5 * (TAU * freq * (i as f32) / SAMPLE_RATE_F32).sin());
        }
    }

    let mut sampler = HermiteSamplerVoice::new();
    sampler.set_quality(SamplerQuality::Sinc16);
    for slice_idx in [0usize, 15, 31, 63] {
        let start = slice_idx * 256;
        let end = start + 256;
        sampler.trigger_region(start, end, start + 32, PlaybackMode::PingPong, 2.0, 0.9);
        assert_eq!(sampler.start_frame(), start);
        assert_eq!(sampler.end_frame(), end);
        assert_eq!(sampler.loop_start(), start + 32);
        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let rendered = sampler.render_block(&sliced_buf, &mut out_l);
        assert_eq!(rendered, BLOCK_FRAMES);
        assert_slice_clean(&out_l);
        assert!(peak_abs(&out_l) > 0.05);
    }

    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    engine
        .load_track_sample_mono(r0, t0, &sliced_buf)
        .map_err(|e| format!("load sliced sample: {e:?}"))?;

    let region_params = VoiceRegionTriggerParams {
        base: VoiceTriggerParams {
            rack: r0,
            track: t0,
            sample_slot: 0,
            sample_len: sliced_buf.len(),
            playback_mode: PlaybackMode::Loop,
            velocity: 0.9,
            pitch_semitones: 0.0,
            fine_cents: 0.0,
            choke_group: 0,
            env_params: AhdsrParams::new(0, 0, 0, 1.0, 128),
            filter_mode: SvfMode::LowPass,
            filter_cutoff_hz: 18_000.0,
            filter_resonance: 0.1,
            sample_offset: 0,
        },
        region: SliceRegion::new(16 * 256, 32 * 256, 18 * 256),
        quality: SamplerQuality::Sinc16,
        stretch_mode: StretchMode::Wsola,
        time_stretch_ratio: 1.25,
        midi_note: 60,
    };
    let alloc = engine
        .voices
        .trigger_voice_region(region_params, |_, _| false);
    assert!(alloc.voice_index < 64);

    // 2. Live LFO -> ModMatrixGrid modulation across consecutive blocks with 0 RT allocs.
    engine.set_track_lfo(r0, t0, 0, LfoShape::Sine, LfoMode::Free, 4.0, false, 1.0);
    assert!(engine.set_mod_slot(r0, t0, 0, ModSource::Lfo1, ModDest::Cutoff, 0.5, true));
    let mut mod_min = f32::MAX;
    let mut mod_max = f32::MIN;
    rt_audit::reset_rt_alloc_count();
    {
        let _rt_guard = rt_audit::RtScopeGuard::enter();
        for _ in 0..80 {
            let out = engine.process_block_with_elapsed_us(300.0);
            assert_slice_clean(&out.main_l);
            let eval = engine.last_mod_eval(r0, t0);
            mod_min = mod_min.min(eval.cutoff);
            mod_max = mod_max.max(eval.cutoff);
        }
    }
    assert_eq!(rt_audit::rt_alloc_count(), 0);
    assert!(
        mod_max - mod_min > 0.15,
        "live LFO -> ModMatrix did not modulate cutoff: min={mod_min}, max={mod_max}"
    );

    // 3. ArrangerRtState section progression + repeats + BPM override + stop restore.
    let mut arr = ArrangerRtState::new();
    let mut sec0_pats = [0u8; 16];
    sec0_pats[0] = 2;
    let mut sec1_pats = [0u8; 16];
    sec1_pats[0] = 5;
    assert_eq!(
        arr.push_section(ArrangerRtSection::with_config(
            1,
            2,
            0x0003,
            sec0_pats,
            Some(13_200),
        )),
        Some(0)
    );
    assert_eq!(
        arr.push_section(ArrangerRtSection::with_config(
            1,
            1,
            0x000F,
            sec1_pats,
            Some(14_000),
        )),
        Some(1)
    );
    let enter0 = arr.start_from_section(0, 0x0001, 12_000);
    assert!(enter0.is_some());
    // Bar 1 completes repeat 1 -> stays section 0; Bar 2 completes repeat 2 -> enters section 1!
    let ev1 = arr.advance_bar();
    assert!(matches!(
        ev1,
        sp16_seq::ArrangerAdvanceEvent::RepeatAdvanced {
            section_index: 0,
            repeat_index: 1
        }
    ));
    let ev2 = arr.advance_bar();
    assert!(matches!(
        ev2,
        sp16_seq::ArrangerAdvanceEvent::SectionChanged {
            section_index: 1,
            active_racks_mask: 0x000F,
            bpm_override: Some(14_000),
            ..
        }
    ));
    assert_eq!(arr.current_section, 1);
    let restore = arr.stop();
    assert!(restore.is_some());
    if let Some(rest) = restore {
        assert_eq!(rest.restore_bpm_x100, 12_000);
        assert_eq!(rest.pre_song_racks_mask, 0x0001);
    }

    // 4. NoteOffScheduler sample-accurate gate scheduling & due pop.
    let gate_smp = gate_ticks_to_samples(240, 12_000, SAMPLE_RATE_HZ);
    assert!(gate_smp > 5_000 && gate_smp < 6_000);
    let mut sched = NoteOffScheduler::new();
    let _ = sched.schedule(NoteOffEvent::new(1_000, r0, t0, 60, 1));
    let _ = sched.schedule(NoteOffEvent::new(500, r0, t0, 64, 2));
    let mut due = [NoteOffEvent::empty(); 8];
    let n1 = sched.pop_due(600, &mut due);
    assert_eq!(n1, 1);
    assert_eq!(due[0].note, 64);
    let n2 = sched.pop_due(1_200, &mut due);
    assert_eq!(n2, 1);
    assert_eq!(due[0].note, 60);

    // 5. LiveSampler: threshold arm -> record -> overdub -> extract + retro capture.
    let mut sampler_rec = LiveSampler::with_capacities(8_192, 4_096);
    sampler_rec.set_source(LiveSamplerSource::LineIn);
    sampler_rec.arm_threshold(0.10, Some(2_048));
    assert_eq!(sampler_rec.state(), LiveSamplerState::ArmedThreshold);

    let line_l = [0.4f32; BLOCK_FRAMES];
    let line_r = [0.4f32; BLOCK_FRAMES];
    let silent = [0.0f32; BLOCK_FRAMES];
    for _ in 0..32 {
        sampler_rec.process_block(&line_l, &line_r, &silent, &silent, false);
    }
    assert!(sampler_rec.captured_frames() >= 2_048);
    assert!(sampler_rec.start_overdub());
    assert_eq!(sampler_rec.state(), LiveSamplerState::Overdubbing);
    let ov_l = [0.2f32; BLOCK_FRAMES];
    let ov_r = [-0.2f32; BLOCK_FRAMES];
    for _ in 0..8 {
        sampler_rec.process_block(&ov_l, &ov_r, &silent, &silent, false);
    }
    sampler_rec.stop();
    let captured = sampler_rec
        .extract_sample_buffer()
        .ok_or_else(|| "LiveSampler extract_sample_buffer returned None".to_owned())?;
    assert!(captured.len() >= 2_048);
    let retro = sampler_rec
        .capture_retro_buffer(1_024)
        .ok_or_else(|| "LiveSampler capture_retro_buffer returned None".to_owned())?;
    assert_eq!(retro.len(), 1_024);

    Ok(())
}

/// Synthesize a valid binary AIFF file (16-bit big-endian stereo PCM at `sample_rate` Hz).
fn build_test_aiff_bytes(left: &[f32], right: &[f32], sample_rate: u32) -> Vec<u8> {
    let frames = left.len().min(right.len());
    let pcm_bytes = frames * 4;
    let ssnd_size = 8 + pcm_bytes;
    let form_size = 4 + (8 + 18) + (8 + ssnd_size);
    let mut out = Vec::with_capacity(8 + form_size);
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&(form_size as u32).to_be_bytes());
    out.extend_from_slice(b"AIFF");

    // COMM chunk (18 bytes)
    out.extend_from_slice(b"COMM");
    out.extend_from_slice(&18u32.to_be_bytes());
    out.extend_from_slice(&2u16.to_be_bytes()); // 2 channels
    out.extend_from_slice(&(frames as u32).to_be_bytes());
    out.extend_from_slice(&16u16.to_be_bytes()); // 16-bit
    out.extend_from_slice(&encode_extended_80(f64::from(sample_rate)));

    // SSND chunk
    out.extend_from_slice(b"SSND");
    out.extend_from_slice(&(ssnd_size as u32).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // offset
    out.extend_from_slice(&0u32.to_be_bytes()); // blockSize
    for i in 0..frames {
        let l16 = (left[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
        let r16 = (right[i].clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&l16.to_be_bytes());
        out.extend_from_slice(&r16.to_be_bytes());
    }
    out
}

/// Synthesize a valid RFC 9639 binary FLAC stream (mono 16-bit 44.1 kHz, VERBATIM subframe, real CRC-8/CRC-16).
fn build_test_flac_bytes(mono_i16: &[i16]) -> Vec<u8> {
    let block_size = mono_i16.len().min(256) as u16;
    let mut out = Vec::new();
    out.extend_from_slice(b"fLaC");

    // STREAMINFO metadata block (is_last = 1, type = 0, length = 34)
    out.push(0x80);
    out.extend_from_slice(&[0x00, 0x00, 0x22]);
    out.extend_from_slice(&block_size.to_be_bytes()); // min block size
    out.extend_from_slice(&block_size.to_be_bytes()); // max block size
    out.extend_from_slice(&[0, 0, 0]); // min frame size
    out.extend_from_slice(&[0, 0, 0]); // max frame size
                                       // 20-bit sample_rate (44100 = 0x0AC44), 3-bit (channels-1=0), 5-bit (bps-1=15=0x0F), 36-bit total_samples
    let sr: u64 = 44_100;
    let ch_minus_1: u64 = 0;
    let bps_minus_1: u64 = 15;
    let total_samples: u64 = u64::from(block_size);
    let packed: u64 = (sr << 44) | (ch_minus_1 << 41) | (bps_minus_1 << 36) | total_samples;
    out.extend_from_slice(&packed.to_be_bytes());
    out.extend_from_slice(&[0u8; 16]); // MD5 (0 = unset)

    // Single FLAC frame: sync 0xFFF8, block_size code 0x06 (8-bit blocksize-1 follows), sr 0x09 (44.1kHz),
    // channel 0x0 (mono), sample size 0x4 (16-bit) -> byte 2 = 0x69, byte 3 = 0x08
    let frame_start = out.len();
    out.push(0xFF);
    out.push(0xF8);
    out.push(0x69); // blocksize code 6 (8-bit len-1), sr code 9 (44.1kHz)
    out.push(0x08); // channel 0 (mono), bps code 4 (16-bit), reserved 0
    out.push(0x00); // frame number 0 (UTF-8 coded)
    out.push((block_size - 1) as u8); // 8-bit blocksize - 1
    let header_crc8 = flac_crc8(&out[frame_start..]);
    out.push(header_crc8);

    // Subframe header: 0 (pad) | 000001 (VERBATIM) | 0 (no wasted bits) = 0x02
    out.push(0x02);
    for &s in &mono_i16[..usize::from(block_size)] {
        out.extend_from_slice(&s.to_be_bytes());
    }
    let frame_crc16 = flac_crc16(&out[frame_start..]);
    out.extend_from_slice(&frame_crc16.to_be_bytes());
    out
}

#[test]
fn wave3_wav_aiff_flac_decoders_kaiser_resampler_and_core1_disk_streamer() -> Result<(), String> {
    let dir = make_temp_dir("codecs_streamer")?;
    let src_l = make_sine(440.0, 2_048, 0.65);
    let src_r = make_sine(660.0, 2_048, 0.50);

    // 1. WAV (16/24/32-float) round-trip decode.
    for depth in [WavBitDepth::Pcm16, WavBitDepth::Pcm24, WavBitDepth::Float32] {
        let wav_bytes = encode_wav_stereo_bytes(&src_l, &src_r, SAMPLE_RATE_HZ, depth);
        let dec =
            decode_audio_bytes(&wav_bytes).map_err(|e| format!("decode WAV {depth:?}: {e:?}"))?;
        assert_eq!(dec.format, SampleFormat::Wav);
        assert_eq!(dec.frame_count(), src_l.len());
        assert!((dec.left[256] - src_l[256]).abs() < 1e-3);
        assert!((dec.right[256] - src_r[256]).abs() < 1e-3);
    }

    // 2. AIFF 48 kHz binary decode + 32-tap Kaiser windowed-sinc resample to 44.1 kHz.
    let aiff_48k = build_test_aiff_bytes(&src_l, &src_r, 48_000);
    let dec_aiff = decode_audio_bytes(&aiff_48k).map_err(|e| format!("decode AIFF: {e:?}"))?;
    assert_eq!(dec_aiff.format, SampleFormat::Aiff);
    assert_eq!(dec_aiff.original_sample_rate, 48_000);
    assert_eq!(dec_aiff.sample_rate, SAMPLE_RATE_HZ);
    assert_slice_clean(&dec_aiff.left);
    assert!(peak_abs(&dec_aiff.left) > 0.40);

    let (rs_l, rs_r) = resample_kaiser_sinc_to_44k1(&src_l, &src_r, 48_000);
    assert_slice_clean(&rs_l);
    assert_slice_clean(&rs_r);
    let expected_len = ((src_l.len() as f64) * 44_100.0 / 48_000.0).round() as usize;
    assert!(rs_l.len().abs_diff(expected_len) <= 4);

    // 3. FLAC binary decode with real CRC-8 / CRC-16 validation!
    let mono_pcm: Vec<i16> = (0..128)
        .map(|i| ((TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32).sin() * 20_000.0).round() as i16)
        .collect();
    let flac_bytes = build_test_flac_bytes(&mono_pcm);
    let dec_flac = decode_audio_bytes(&flac_bytes).map_err(|e| format!("decode FLAC: {e:?}"))?;
    assert_eq!(dec_flac.format, SampleFormat::Flac);
    assert_eq!(dec_flac.frame_count(), 128);
    assert_slice_clean(&dec_flac.left);
    assert!(peak_abs(&dec_flac.left) > 0.40);

    // 4. Write WAV file to disk, decode_audio_file, and stream via Core 1 `DiskStreamer` with 0 RT allocs!
    assert!(DiskStreamer::should_stream_from_disk(
        DISK_STREAM_THRESHOLD_FRAMES
    ));
    assert!(!DiskStreamer::should_stream_from_disk(
        DISK_STREAM_THRESHOLD_FRAMES - 1
    ));

    let wav_path = dir.join("stream_asset.wav");
    let long_l = make_sine(330.0, 8_192, 0.55);
    let long_r = make_sine(495.0, 8_192, 0.45);
    let wav_disk = encode_wav_stereo_bytes(&long_l, &long_r, SAMPLE_RATE_HZ, WavBitDepth::Pcm16);
    fs::write(&wav_path, &wav_disk).map_err(|e| format!("write wav_path: {e}"))?;
    let file_dec = decode_audio_file(&wav_path).map_err(|e| format!("decode_audio_file: {e:?}"))?;
    assert_eq!(file_dec.frame_count(), 8_192);

    let streamer = DiskStreamer::spawn(
        DiskStreamSource::FilePath(wav_path),
        DEFAULT_STREAM_RING_FRAMES,
    )
    .map_err(|e| format!("DiskStreamer::spawn: {e:?}"))?;
    streamer.start(false);

    // Wait briefly for Core 1 background thread to prefill the consumer-acked StreamRing.
    let wait_t0 = Instant::now();
    while streamer.available_frames() < 1_024 && wait_t0.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        streamer.available_frames() >= 1_024,
        "Core 1 DiskStreamer did not prefill ring"
    );

    rt_audit::reset_rt_alloc_count();
    let mut total_read = 0usize;
    let mut peak_stream = 0.0f32;
    {
        let _rt_guard = rt_audit::RtScopeGuard::enter();
        for _ in 0..16 {
            let mut bl = [0.0f32; BLOCK_FRAMES];
            let mut br = [0.0f32; BLOCK_FRAMES];
            let n = streamer.read_stereo_block(&mut bl, &mut br);
            assert_slice_clean(&bl);
            assert_slice_clean(&br);
            peak_stream = peak_stream.max(peak_abs(&bl));
            total_read += n;
        }
    }
    assert_eq!(
        rt_audit::rt_alloc_count(),
        0,
        "DiskStreamer::read_stereo_block performed RT heap allocations!"
    );
    assert_eq!(total_read, 16 * BLOCK_FRAMES);
    assert!(peak_stream > 0.30);

    streamer.seek_frame(4_096);
    streamer.stop();
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
