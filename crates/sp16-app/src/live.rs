//! Real 4-Core Live Hardware Runtime for SP16:LIVE v3 (Mainline Linux `6.12 LTS`).
//!
//! Thread topology (`ADR-V3 §3.1`):
//! - **Core 0 (`ui-main`, `SCHED_OTHER`):** Elm/TEA UI reducer (`sp16_ui::update_ui`),
//!   `800×480` `FrameDiff` + `Gles2Runtime` / `SoftwareRasterizer` partial dirty-rect presenter
//!   (skipping zero-damage idle frames), DRM/KMS dumb-buffer / `fb0` presentation (`HwDisplay`),
//!   expressive `LampRules` LED synthesis, full `ModelAudioBridge`, periodic `AtomicFs` autosave,
//!   thermal (`>= 80 °C`) & USB-OC polling, clean `SIGTERM` handling, `ResumeGuard`, and
//!   `BOOT-CONTRACT v0.2` exit (`/run/sp16-next`).
//! - **Core 1 (`ForkJoin` + `DiskStreamer`):** Lazy-wake parallel rack DSP inside `AudioEngine`
//!   plus Core 1 background `DiskStreamer` for samples `>= 60 s`.
//! - **Core 2 (`panel-io`, `SCHED_FIFO 90` + bounded `3 ms` sleep):** Verified active-LOW
//!   37-button `ButtonEdgeTracker` + active-LOW `POWER` `PowerKeyDebouncer`, `Tap`/`Hold`/
//!   `DoubleTap`/`LongPress` gesture FSM, `EncoderDeltaTracker` + `EncoderAccel`, mode-aware
//!   `PadVelocityTracker` (+ Aftertouch & Note-Off), `PotDecoder` (all 3 pots), `DSX1128`
//!   `Down`/`Move`/`Up` touch drag, 5-mode `AD7147` Touch Strip, `DAC7811` Prophet-6 cutoff
//!   slew (`>= 50 ms`, `SEL_xDSF_THRU=0`), and frame-0 `HardMute` held until Core 3 flags
//!   `audio_ready` (pop-free boot). ZERO `/dev/snd/` scanning or MIDI I/O on this thread!
//! - **Core 2 (`sp16-midi`, `SCHED_FIFO 75` + bounded `2.5 ms` sleep):** ALL bidirectional
//!   DIN/USB RawMIDI (`O_RDWR | O_NONBLOCK`, `/proc/asound/card{N}/id` DIN-vs-USB
//!   classification, hotplug rescan, real `event_ts_us` `StaleMidiFilter`,
//!   `midi_out_ring` drain) isolated from the `FIFO 90` panel SPI thread.
//! - **Core 3 (`audio-rt`, `SCHED_FIFO 95`, `nohz_full=3`):** `spawn_rt_thread` trampoline
//!   (`FPSCR.FZ|DN = 0x0300_0000`, `mlockall(MCL_CURRENT)`, `>= 1 MiB` stack), full 5-stream
//!   Triple-SSI ALSA (`ak4458` TDM16 + `ak4452` `0p`/`0c`/`1p`/`1c` `S24_LE`), `process_block_io`,
//!   real hardware Prophet-6 ping calibration, and strict `RED-09` slave-first Drop.
//! - **Non-RT Network Thread (`prodjlink-net`, Core 0 `SCHED_OTHER`):** Dedicated UDP
//!   `50000..=50002` Pro DJ Link listener with 5 s peer expiry, `SyncGuard`, BPM + Beat-Grid
//!   phase steering, and SP-16 KeepAlive TX stamped with the live `eth0` IPv4 address.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::net::UdpSocket;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::lamp_rules::{LampDynamicContext, LampRules};
use crate::lifecycle::DEFAULT_NEXT_PATH;
use crate::telemetry_log::{
    write_app_status_json, AppStatusSnapshot, TelemetryChannel, TelemetryKind, TelemetryRecord,
    TelemetryWriter, DEFAULT_MAX_FILES, DEFAULT_MAX_FILE_BYTES,
};
use crate::wav_kit::{
    load_audio_file_budgeted, load_starter_kit_and_samples, rescan_clap_plugins_with_quarantine,
    resolve_browser_root, safe_join_browser_path, scan_browser_directory, scan_projects_dir,
    synthesize_starter_pad, DiscoveredClapPlugin, LinuxStorageOsBackend, STARTER_KIT_SPECS,
};
use sp16_audio::offline_render;
use sp16_audio::{
    spawn_rt_thread, AudioBeatSync, AudioEngine, BlockOutput, ClapQuarantineLedger,
    ClapSlotRuntime, DiskStreamer, DynClapPlugin, LiveSamplerSource, MidiOutEvent,
    OffRtBpmAnalyzer, OutputRoute as AudioOutputRoute, OwnedBudgetGuard,
    Prophet6Owner as AudioProphet6Owner, Prophet6PingReport, RetiredObject, RtCommand, RtRing,
    RtTelemetry, RtThreadConfig, RtThreadRole, SampleBuffer, SliceRegion,
    StretchMode as AudioStretchMode, TrackAudioConfig, BPM_ANALYSIS_RING_CHUNKS,
    BPM_BLOCK_DOWNSAMPLED_SAMPLES, TDM_CHANNELS,
};
use sp16_core::panel::{
    ButtonEdge, ButtonEdgeTracker, EncoderDeltaTracker, PadEvent, PadVelocityTracker,
    PANEL_BUTTON_MAP,
};
use sp16_core::{
    encode_keepalive_packet, modifier, parse_packet, BudgetPool, ControlId, Dsx1128Debouncer,
    EncoderAccel, FxSlotId, FxSlotTarget as CoreFxSlotTarget, GestureTrigger, InputRouter,
    LampFrame, LampSchedule, MemoryBudget, MidiMessage, PadMode, PadModeHoldState, PanelRxFrame,
    PanelTxFrame, PatternId, PowerKeyDebouncer, PowerKeyEvent, ProDjLinkPacket, RackId,
    RawMidiParser, RtFocusWord, ScreenId, SendBusId, StaleMidiFilter, StepDebounce, StepIdx,
    SurfaceAction, SyncGuard, ThermalMonitor, ThermalState, TimedHoldGuard, TouchCalibration,
    TouchEvent, TouchPoint, TrackId, TrackLengthAnchor, MIB, PANEL_FRAME_LEN, PPQ_PER_QUARTER,
    PRO_DJ_LINK_BEAT_LEN, PRO_DJ_LINK_BEAT_PORT, PRO_DJ_LINK_KEEPALIVE_PORT,
    PRO_DJ_LINK_MAX_PACKET_LEN, PRO_DJ_LINK_STATUS_PORT, RACK_COUNT, TRACK_COUNT,
};
use sp16_dsp::{
    AhdsrParams, DelayMode, FxParams, LfoMode as DspLfoMode, LfoShape as DspLfoShape, ModDest,
    ModSource as DspModSource, ModSourcesInput, PlaybackMode, SamplerQuality, SidechainNode,
    StockFxKind, StudioFxKind, SvfMode, TempoDivision,
};
use sp16_hal_sys::{
    crash_guard_install, crash_guard_register_fds, dac7811_lut_code, dac7811_slew_step,
    hw_backlight_set_step, hw_gpio_release_all, hw_gpio_set_limiter, hw_gpio_set_midi_pass,
    hw_read_thermal_millic, hw_read_usb_overcurrent, hw_rt_set_fifo, hw_sleep_us,
    is_valid_next_target, release_boot_display_hold, rt_set_cpu_affinity, shutdown_clear,
    shutdown_requested, sys_sched_set_other, sys_statvfs, sys_sync_all, validate_device_path,
    write_next_target, Gles2DrawRunC, HalStatus, HwAlsa, HwDac, HwDirtyRect, HwDisplay,
    HwGles2Presenter, HwPanel, HwStrip, GLES2_VBO_SLOTS, HW_DISPLAY_RGBA_BYTES, HW_MAX_DIRTY_RECTS,
};
use sp16_model::{
    export_pioneer_prj, export_pioneer_sp16_zip, import_pioneer_prj_into, import_pioneer_sp16_zip,
    register_statvfs_hook, AdsrConfig, AppModel, AtomicFs, BundleError, ChordMode, Command,
    ExitRequest, ExternalControllerProfile, FxDescriptorId, FxPreset, FxSlotState, FxSlotTarget,
    LfoConfig, LfoDest, LfoMode as ModelLfoMode, LfoShape as ModelLfoShape, MidiConfig,
    ModMatrixSlot, ModSource as ModelModSource, OutputRoute as ModelOutputRoute,
    PatternLaunchScope as ModelLaunchScope, PlatformConfig, PresetStore, ProjectBrowserAction,
    Prophet6Owner as ModelProphet6Owner, RenderBitDepth, RenderMode, RenderTailMode,
    ResumeDecision, ResumeGuard, ScaleChordConfig, ScaleType, StepKind as ModelStepKind,
    StorageLease, StorageLeasePhase, StorageOsBackend, StorageUnmountFlags,
    StretchMode as ModelStretchMode, TouchStripMode, TrigCondition as ModelTrigCondition,
    MASTER_FX_SLOT_COUNT, MOD_MATRIX_SLOT_COUNT, PRJ_MAX_INFLATE_BYTES, PROPHET6_PARAM_DRIVE,
    RACK_FX_SLOT_COUNT, SEND_FX_SLOT_COUNT, TRACK_FX_SLOT_COUNT,
};
use sp16_render::RenderBackend;
use sp16_render::{
    encode_png_rgba8, ActiveRenderBackend, Gles2Capabilities, Gles2FrameOutput, Gles2Runtime,
    GlyphAtlas, ShaderKind, UI_VERTEX_STRIDE_BYTES,
};
use sp16_seq::{
    ArrangerRtSection, ChordType, LaunchQuantize, PatternLaunchScope as SeqLaunchScope, ScaleKind,
    StepEvent, StepKind as SeqStepKind, TrigCondition as SeqTrigCondition,
};
use sp16_ui::{
    update_ui, view_ui, FxVisualSnapshot as UiFxVisualSnapshot, HomeViewMode, KeyboardTarget,
    RectI16, TelemetrySnapshot, UiEffects, UiMsg, UiState, SCREEN_H, SCREEN_W,
};

pub const AUDIO_BLOCK_FRAMES: usize = 64;
pub const AUDIO_SAMPLE_RATE_HZ: u32 = 44_100;
/// Ticks per `16th`-note sequencer step (`960 PPQ / 4`).
const SEQ_STEP_TICKS: u64 = (PPQ_PER_QUARTER / 4) as u64;
const PANEL_TICK_SLEEP_US: u32 = 3_000;
const AUDIO_HEADLESS_SLEEP_US: u32 = 1_451;
const UI_CHANNEL_CAPACITY: usize = 256;
const O_NONBLOCK_LINUX: i32 = 0o4000;
/// Dedicated DSP modulation slot for per-track `LfoConfig::dest` (slot 4, outside user
/// `mod_matrix[0..MOD_MATRIX_SLOT_COUNT]` = `0..=3` so it never clobbers slot 3!).
const LFO_DEDICATED_MOD_SLOT: u8 = MOD_MATRIX_SLOT_COUNT as u8;

// Hardware & Safety intervals (`SP16-HARDWARE-TRUTH-612.md`, `THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md`).
const AUTOSAVE_IDLE_INTERVAL_MS: u64 = 60_000;
const AUTOSAVE_PLAYING_INTERVAL_MS: u64 = 300_000;
const HEALTH_POLL_INTERVAL_MS: u64 = 2_000;
#[cfg(test)]
const THERMAL_CAUTION_MILLIC: i32 = 80_000; // 80.0 °C
const RESUME_GOOD_RUNTIME_MS: u64 = 10_000;
const MIDI_TICK_SLEEP_US: u32 = 2_500; // bounded `sp16-midi` tick (`SCHED_FIFO 75`)
const MIDI_RESCAN_INTERVAL_TICKS: u32 = 800; // ~2 s @ 2.5 ms MIDI tick
/// Audio DSP block length in frames (`64` frames @ `44,100 Hz` = `1,451.25 us`).
const MIDI_OUT_BLOCK_FRAMES: u16 = 64;
/// Audio engine nominal sample rate used for MIDI-out sample-offset pacing.
const MIDI_OUT_SAMPLE_RATE_HZ: u64 = 44_100;
/// Maximum total intra-block MIDI-out pacing wait (`64` frames @ `44.1 kHz`).
const MIDI_OUT_MAX_BATCH_DELAY_US: u32 = 1_451;
/// Realistic long-lived pool footprints reserved against the `832 MiB` App budget
/// (`THREAT-MODEL` §3.1): Core/Audio engine buffers, FX + 8x4 s `DelayBufferPool`,
/// `800x480` UI framebuffers, `UndoLog` cap, CLAP host baseline and parser scratch.
const INITIAL_POOL_FOOTPRINTS: [(BudgetPool, usize); 6] = [
    (BudgetPool::Ui, 4 * MIB),
    (BudgetPool::Fx, 12 * MIB),
    (BudgetPool::Clap, 8 * MIB),
    (BudgetPool::Undo, 8 * MIB),
    (BudgetPool::Core, 8 * MIB),
    (BudgetPool::Import, 4 * MIB),
];
const PRODJLINK_PEER_EXPIRY_US: u64 = 5_000_000; // 5 s peer expiry
const PRODJLINK_KEEPALIVE_INTERVAL_US: u64 = 1_500_000; // 1.5 s KeepAlive TX
const PRODJLINK_IPV4_REFRESH_INTERVAL_US: u64 = 10_000_000; // 10 s DHCP IPv4 refresh
/// Linux `O_NOFOLLOW` flag value (architecture-specific: `0o100000` on ARM/AArch64,
/// `0o400000` on x86/x86_64).
#[cfg(all(unix, any(target_arch = "arm", target_arch = "aarch64")))]
const O_NOFOLLOW_FLAG: i32 = 0o100000;
#[cfg(all(unix, any(target_arch = "x86", target_arch = "x86_64")))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(all(
    unix,
    not(any(
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "x86",
        target_arch = "x86_64"
    ))
))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
pub(crate) const USB_OVERCURRENT_GPIO_LINE: u32 = 14; // GPIO4_IO14 -> /dev/gpiochip3 line 14
/// Frame-0 panel `HardMute` smooth release ramp: `~24 ms` of LED fade-in over 8 ticks
/// after Core 3 `audio-rt` flags `audio_ready` (first clean ALSA block).
const STARTUP_MUTE_RELEASE_TICKS: u32 = 8;
/// SP-16 Pro DJ Link link-local IPv4 fallback (`169.254.16.16`, the canonical
/// `sp16_core` KeepAlive address; NEVER an RFC 1918 private address per `INV-FW-03`).
const PRODJLINK_LINKLOCAL_IPV4: [u8; 4] = [169, 254, 16, 16];
/// AK4458/AK4452 DAC output-stage gain applied before quantization: `-6.02 dB` (`0.5x`)
/// with `180°` polarity inversion matching the analog output stage calibration
/// (`SP16-HARDWARE-TRUTH-612.md` Prophet-6 DSF polarity contract).
pub(crate) const OUTPUT_STAGE_GAIN: f32 = -0.5;
/// Deterministic xorshift32 seed for Core 3 TDM16 TPDF dither (golden-ratio derived).
pub(crate) const TPDF_SEED_TDM: u32 = 0x6D2B_79F5;
/// Deterministic xorshift32 seed for `ak4452audio,0` (Phones) TPDF dither.
pub(crate) const TPDF_SEED_PHONES: u32 = 0x9E37_79B9;
/// Deterministic xorshift32 seed for `ak4452audio,1` (Prophet-6 Send) TPDF dither.
pub(crate) const TPDF_SEED_P6_SEND: u32 = 0x2545_F491;

// Canonical Linux 6.12 hardware device paths (`SP16-HARDWARE-TRUTH-612.md`).
pub(crate) const DRM_CARD_PATH: &str = "/dev/dri/card0";
pub(crate) const FB0_PATH: &str = "/dev/fb0";
pub(crate) const PANEL_SPIDEV_PATH: &str = "/dev/spidev0.1";
pub(crate) const PANEL_GPIOCHIP_PATH: &str = "/dev/gpiochip4";
pub(crate) const PANEL_XREADY2_LINE: u32 = 31;
pub(crate) const STRIP_SPIDEV_PATH: &str = "/dev/spidev2.0";
pub(crate) const DAC_SPIDEV_PATH: &str = "/dev/spidev4.0";
pub(crate) const DAC_GPIOCHIP_PATH: &str = "/dev/gpiochip4";
pub(crate) const DAC_SEL_DSF_THRU_LINE: u32 = 5;
pub(crate) const BACKLIGHT_PRIMARY_DIR: &str = "/sys/class/backlight/pwm-backlight";
pub(crate) const BACKLIGHT_ALT_DIR: &str = "/sys/class/backlight/pwm-backlight.1";

// Gesture timing thresholds (milliseconds).
const GESTURE_HOLD_MS: u64 = 300;
const GESTURE_DOUBLE_TAP_MS: u64 = 280;
const GESTURE_LONG_PRESS_MS: u64 = 600;

// Dedicated preview sample slot at the top of `SampleBank` (slot 256), separate from the
// 16 Racks x 16 Tracks (`0..=255`) so SampleBrowser audition never overwrites Rack 16 Track 16.
const PREVIEW_SAMPLE_SLOT: u16 = 256;

/// Runtime configuration parsed from CLI flags or environment defaults.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct LiveOptions {
    pub data_dir: PathBuf,
    pub next_path: String,
    pub headless_frames: Option<u32>,
    pub capture_dir: Option<PathBuf>,
    pub telemetry_stdout: bool,
    pub telemetry_dir: Option<PathBuf>,
    pub render_backend: RenderBackend,
}

impl Default for LiveOptions {
    fn default() -> Self {
        Self {
            data_dir: resolve_default_data_dir(),
            next_path: DEFAULT_NEXT_PATH.to_owned(),
            headless_frames: None,
            capture_dir: None,
            telemetry_stdout: false,
            telemetry_dir: None,
            render_backend: RenderBackend::Auto,
        }
    }
}

/// Resolves default `--data-dir`: `$SP16LIVE_DATA_DIR`, fallback `$HOME`, fallback `./sp16live-data`.
pub fn resolve_default_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("SP16LIVE_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join("sp16live-data");
        }
    }
    PathBuf::from("./sp16live-data")
}

/// Resolves the requested CLI [`RenderBackend`] into the runtime [`ActiveRenderBackend`].
///
/// Selects [`ActiveRenderBackend::Gles2Etnaviv`] for both `RenderBackend::Auto` and
/// `RenderBackend::Gles2` when a real Vivante GC2000 `etnaviv` GLES 2.0 presenter is ready
/// (`hw_gles2_ready`); otherwise keeps [`ActiveRenderBackend::SoftwareAa`] synchronized for
/// DRM dumb-buffer presentation and PNG captures. `RenderBackend::Software` and
/// `RenderBackend::Gc320` always use [`ActiveRenderBackend::SoftwareAa`].
pub(crate) const fn resolve_preferred_render_backend(
    requested: RenderBackend,
    hw_gles2_ready: bool,
) -> ActiveRenderBackend {
    if hw_gles2_ready && matches!(requested, RenderBackend::Auto | RenderBackend::Gles2) {
        ActiveRenderBackend::Gles2Etnaviv
    } else {
        ActiveRenderBackend::SoftwareAa
    }
}

/// Formats the active render backend for `/run/sp16-app-status.json`.
pub(crate) const fn render_backend_status_name(active: ActiveRenderBackend) -> &'static str {
    match active {
        ActiveRenderBackend::SoftwareAa => "software",
        ActiveRenderBackend::Gles2Etnaviv => "gles2",
    }
}

enum LiveSessionOutcome {
    Finished,
    GlesFallback,
}

trait LiveFramePresenter {
    fn present_frame(
        &mut self,
        runtime: &Gles2Runtime,
        frame_out: &Gles2FrameOutput,
    ) -> Result<(), ()>;

    fn capture_rgba(&mut self, runtime: &Gles2Runtime, out: &mut [u8]) -> Result<(), ()>;

    fn screenshot_png(&mut self, runtime: &Gles2Runtime) -> Result<Vec<u8>, ()>;
}

fn read_f32_le_at(bytes: &[u8], offset: usize) -> f32 {
    let mut raw = [0u8; 4];
    if let Some(slice) = bytes.get(offset..offset.saturating_add(4)) {
        raw.copy_from_slice(slice);
    }
    f32::from_le_bytes(raw)
}

fn append_gles_vertices_xyuvrgba(vertex_bytes: &[u8], out: &mut Vec<f32>) {
    out.clear();
    let vertex_count = vertex_bytes.len() / UI_VERTEX_STRIDE_BYTES;
    out.reserve(vertex_count.saturating_mul(8));
    for chunk in vertex_bytes.chunks_exact(UI_VERTEX_STRIDE_BYTES) {
        let x = read_f32_le_at(chunk, 0);
        let y = read_f32_le_at(chunk, 4);
        let u = read_f32_le_at(chunk, 8);
        let v = read_f32_le_at(chunk, 12);
        let inv = 1.0 / 255.0;
        let r = f32::from(chunk.get(16).copied().unwrap_or(0)) * inv;
        let g = f32::from(chunk.get(17).copied().unwrap_or(0)) * inv;
        let b = f32::from(chunk.get(18).copied().unwrap_or(0)) * inv;
        let a = f32::from(chunk.get(19).copied().unwrap_or(0)) * inv;
        out.extend_from_slice(&[x, y, u, v, r, g, b, a]);
    }
}

fn copy_software_frame_rgba(runtime: &Gles2Runtime, out: &mut [u8]) -> Result<(), ()> {
    let fb = runtime.framebuffer();
    if out.len() != fb.len() {
        return Err(());
    }
    out.copy_from_slice(fb);
    Ok(())
}

struct GlesFramePresenter<'a> {
    hw_gles2: HwGles2Presenter<'a>,
    vbo_slot: u32,
}

impl<'a> GlesFramePresenter<'a> {
    fn new(hw_gles2: HwGles2Presenter<'a>) -> Self {
        Self {
            hw_gles2,
            vbo_slot: 0,
        }
    }
}

impl LiveFramePresenter for GlesFramePresenter<'_> {
    fn present_frame(
        &mut self,
        runtime: &Gles2Runtime,
        frame_out: &Gles2FrameOutput,
    ) -> Result<(), ()> {
        let (draw_runs, egl_damage_rects) = if let Some(pro_batch) = &frame_out.pro_batch {
            (
                &pro_batch.draw_runs[..],
                &pro_batch.base.egl_damage_rects[..],
            )
        } else if let Some(batch) = &frame_out.batch {
            (&batch.draw_runs[..], &batch.egl_damage_rects[..])
        } else {
            return Ok(());
        };

        let mut vertices_xyuvrgba = Vec::new();
        append_gles_vertices_xyuvrgba(
            runtime.compiler().vbo_ring().active_bytes(),
            &mut vertices_xyuvrgba,
        );

        let mut c_runs = Vec::with_capacity(draw_runs.len());
        for run in draw_runs {
            let Ok(first_vertex) = u32::try_from(run.first_vertex) else {
                return Err(());
            };
            let Ok(vertex_count) = u32::try_from(run.vertex_count) else {
                return Err(());
            };
            let pipeline = match run.shader {
                ShaderKind::GlyphAtlas => 1,
                ShaderKind::Solid | ShaderKind::SdfRoundedRect | ShaderKind::RgbaImage => 0,
            };
            c_runs.push(Gles2DrawRunC {
                pipeline,
                first_vertex,
                vertex_count,
                scissor_x: 0,
                scissor_y: 0,
                scissor_w: 0,
                scissor_h: 0,
                has_scissor: 0,
            });
        }

        let mut damage_flat = Vec::with_capacity(egl_damage_rects.len().saturating_mul(4));
        for rect in egl_damage_rects {
            damage_flat.extend_from_slice(rect);
        }

        let slot = self.vbo_slot;
        self.vbo_slot = (self.vbo_slot + 1) % GLES2_VBO_SLOTS;
        self.hw_gles2
            .present(&vertices_xyuvrgba, &c_runs, &damage_flat, slot)
            .map_err(|_| ())
    }

    fn capture_rgba(&mut self, _runtime: &Gles2Runtime, out: &mut [u8]) -> Result<(), ()> {
        self.hw_gles2.read_rgba8888(out).map_err(|_| ())
    }

    fn screenshot_png(&mut self, _runtime: &Gles2Runtime) -> Result<Vec<u8>, ()> {
        let mut buf = vec![0u8; HW_DISPLAY_RGBA_BYTES];
        self.hw_gles2.read_rgba8888(&mut buf).map_err(|_| ())?;
        encode_png_rgba8(u32::from(SCREEN_W), u32::from(SCREEN_H), &buf).map_err(|_| ())
    }
}

struct SoftwareFramePresenter<'a> {
    display: &'a mut HwDisplay,
}

impl LiveFramePresenter for SoftwareFramePresenter<'_> {
    fn present_frame(
        &mut self,
        runtime: &Gles2Runtime,
        frame_out: &Gles2FrameOutput,
    ) -> Result<(), ()> {
        let damage = frame_out.damage.rects();
        let full_dirty =
            damage.len() > HW_MAX_DIRTY_RECTS || damage.contains(&RectI16::FULL_SCREEN);
        if full_dirty {
            let _ = self.display.present_rgba8888(runtime.framebuffer());
        } else {
            let mut rects = [HwDirtyRect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            }; HW_MAX_DIRTY_RECTS];
            let mut rect_count = 0usize;
            for r in damage {
                if rect_count >= HW_MAX_DIRTY_RECTS {
                    break;
                }
                rects[rect_count] = HwDirtyRect {
                    x: r.x.max(0) as u16,
                    y: r.y.max(0) as u16,
                    w: r.w,
                    h: r.h,
                };
                rect_count += 1;
            }
            let _ = self
                .display
                .present_rgba8888_dirty(runtime.framebuffer(), &rects[..rect_count]);
        }
        Ok(())
    }

    fn capture_rgba(&mut self, runtime: &Gles2Runtime, out: &mut [u8]) -> Result<(), ()> {
        copy_software_frame_rgba(runtime, out)
    }

    fn screenshot_png(&mut self, runtime: &Gles2Runtime) -> Result<Vec<u8>, ()> {
        runtime.to_png().map_err(|_| ())
    }
}

struct NullFramePresenter;

impl LiveFramePresenter for NullFramePresenter {
    fn present_frame(
        &mut self,
        _runtime: &Gles2Runtime,
        _frame_out: &Gles2FrameOutput,
    ) -> Result<(), ()> {
        Ok(())
    }

    fn capture_rgba(&mut self, runtime: &Gles2Runtime, out: &mut [u8]) -> Result<(), ()> {
        copy_software_frame_rgba(runtime, out)
    }

    fn screenshot_png(&mut self, runtime: &Gles2Runtime) -> Result<Vec<u8>, ()> {
        runtime.to_png().map_err(|_| ())
    }
}

/// Summary returned after a clean live or headless-live shutdown.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct LiveRunSummary {
    pub frames_rendered: u32,
    pub audio_blocks_processed: u64,
    pub alsa_xruns: u64,
    pub captures_written: usize,
    pub autosaved: bool,
    pub exit_target: Option<String>,
}

/// Safe `statvfs` hook registered once into `sp16_model::register_statvfs_hook` at boot.
fn hal_statvfs_hook(path: &Path) -> Result<u64, BundleError> {
    let Some(path_str) = path.to_str() else {
        return Err(BundleError::InvalidPath);
    };
    match sys_statvfs(path_str) {
        Ok(stats) => Ok(stats.avail_bytes),
        Err(HalStatus::ForbiddenPath) => Err(BundleError::ForbiddenPath),
        Err(_) => Err(BundleError::Io(ErrorKind::Unsupported)),
    }
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u128::from(u64::MAX)) as u64)
}

// ============================================================================
// PCM Packing / Unpacking (TDM16 `S16_LE` + `ak4452` Stereo `S24_LE`)
// ============================================================================

/// Deterministic lock-free xorshift32 TPDF dither generator (`1 LSB` triangular amplitude).
///
/// Each call to [`TpdfDither::next_lsb`] returns the sum of two uniform `[-0.5, 0.5)` LSB
/// samples (triangular over `[-1, 1)` LSB). State is owned per calling thread (no atomics,
/// no locks) and advances across blocks, so identical seeds yield reproducible sequences
/// while consecutive audio blocks stay decorrelated.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct TpdfDither {
    state: u32,
}

impl TpdfDither {
    /// Creates a generator from `seed` (any non-zero fallback applied for the
    /// degenerate all-zero xorshift32 fixed point).
    #[inline]
    pub const fn seeded(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x9E37_79B9 } else { seed },
        }
    }

    #[inline]
    fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    /// One TPDF dither sample in `[-1.0, 1.0)` LSB (sum of two uniform `[-0.5, 0.5)` LSBs).
    #[inline]
    pub fn next_lsb(&mut self) -> f32 {
        const INV_U32: f32 = 1.0 / u32::MAX as f32;
        let a = (self.next_u32() as f32) * INV_U32 - 0.5;
        let b = (self.next_u32() as f32) * INV_U32 - 0.5;
        a + b
    }

    /// Current raw xorshift32 state (deterministic-seed verification for tests).
    #[cfg(test)]
    #[inline]
    pub const fn state_snapshot(&self) -> u32 {
        self.state
    }
}

/// Scrubs a non-finite sample to silence, applies the AK4458/AK4452 DAC output-stage gain
/// (`-0.5f` = `-6.02 dB` + `180°` polarity inversion), and quantizes with `1 LSB` TPDF
/// dither into `i16` (clamped to the signed 16-bit range).
#[inline]
fn quantize_s16_dithered(sample: f32, dither: &mut TpdfDither) -> i16 {
    let clean = if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let scaled = clean * OUTPUT_STAGE_GAIN * 32_767.0 + dither.next_lsb();
    scaled.round().clamp(-32_768.0, 32_767.0) as i16
}

/// Scrubs a non-finite sample to silence, applies the AK4458/AK4452 DAC output-stage gain
/// (`-0.5f` = `-6.02 dB` + `180°` polarity inversion), and quantizes with `1 LSB` TPDF
/// dither into signed 24-bit (clamped to `[-8_388_608, +8_388_607]`).
#[inline]
fn quantize_s24_dithered(sample: f32, dither: &mut TpdfDither) -> i32 {
    const SCALE_24: f32 = 8_388_607.0;
    let clean = if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let scaled = clean * OUTPUT_STAGE_GAIN * SCALE_24 + dither.next_lsb();
    scaled.round().clamp(-8_388_608.0, 8_388_607.0) as i32
}

/// Packs a 64-frame, 16-channel floating-point `BlockOutput::tdm` into an
/// interleaved `S16_LE` TDM256 buffer (`[i16; 64 * 16]`), scrubbing non-finite values,
/// applying the `-0.5f` DAC output-stage polarity/gain, and adding deterministic `1 LSB`
/// TPDF dither (xorshift32 state passed in) before quantization.
pub fn pack_tdm16_s16le(
    out: &BlockOutput,
    dst: &mut [i16; AUDIO_BLOCK_FRAMES * TDM_CHANNELS],
    dither: &mut TpdfDither,
) {
    for (frame, frame_out) in dst.chunks_exact_mut(TDM_CHANNELS).enumerate() {
        for (ch, slot) in frame_out.iter_mut().enumerate() {
            *slot = quantize_s16_dithered(out.tdm[ch][frame], dither);
        }
    }
}

/// Packs 64-frame stereo `f32` channels into interleaved `S24_LE` (`i32` container,
/// signed 24-bit range `[-8_388_607, +8_388_607]`) for `hw:ak4452audio,0p` / `1p`,
/// scrubbing non-finite values, applying the `-0.5f` DAC output-stage polarity/gain,
/// and adding deterministic `1 LSB` TPDF dither before quantization.
pub fn pack_stereo_s24_le(
    left: &[f32; AUDIO_BLOCK_FRAMES],
    right: &[f32; AUDIO_BLOCK_FRAMES],
    dst: &mut [i32; AUDIO_BLOCK_FRAMES * 2],
    dither: &mut TpdfDither,
) {
    for i in 0..AUDIO_BLOCK_FRAMES {
        dst[i * 2] = quantize_s24_dithered(left[i], dither);
        dst[i * 2 + 1] = quantize_s24_dithered(right[i], dither);
    }
}

/// Unpacks interleaved `S24_LE` (`i32` container) from `hw:ak4452audio,0c` / `1c`
/// into NaN/subnormal-free stereo `f32` buffers, returning the block's peak amplitude.
pub fn unpack_stereo_s24_le(
    src: &[i32; AUDIO_BLOCK_FRAMES * 2],
    left: &mut [f32; AUDIO_BLOCK_FRAMES],
    right: &mut [f32; AUDIO_BLOCK_FRAMES],
) -> f32 {
    const INV_SCALE_24: f32 = 1.0 / 8_388_608.0;
    let mut peak = 0.0f32;
    for i in 0..AUDIO_BLOCK_FRAMES {
        // Sign-extend lower 24 bits safely in case ALSA leaves upper byte dirty.
        let raw_l = (src[i * 2] << 8) >> 8;
        let raw_r = (src[i * 2 + 1] << 8) >> 8;
        let l = ((raw_l as f32) * INV_SCALE_24).clamp(-1.0, 1.0);
        let r = ((raw_r as f32) * INV_SCALE_24).clamp(-1.0, 1.0);
        left[i] = if l.abs() < f32::MIN_POSITIVE { 0.0 } else { l };
        right[i] = if r.abs() < f32::MIN_POSITIVE { 0.0 } else { r };
        peak = peak.max(left[i].abs()).max(right[i].abs());
    }
    peak
}

// ============================================================================
// Stereo Peak-Hold Telemetry Converter (`RtTelemetry` -> `TelemetrySnapshot`)
// ============================================================================

/// Tracks decaying stereo peak-hold markers and live system telemetry across UI frames.
struct TelemetryAggregator {
    rack_hold: [u8; RACK_COUNT],
    track_hold: [u8; TRACK_COUNT],
    master_hold: u8,
    thermal_c: f32,
    ram_used_mib: u16,
    detected_input_bpm: Option<f32>,
}

impl Default for TelemetryAggregator {
    fn default() -> Self {
        Self {
            rack_hold: [0; RACK_COUNT],
            track_hold: [0; TRACK_COUNT],
            master_hold: 0,
            thermal_c: 0.0,
            ram_used_mib: 0,
            detected_input_bpm: None,
        }
    }
}

impl TelemetryAggregator {
    fn build(&mut self, rt: &RtTelemetry, model: &AppModel) -> TelemetrySnapshot {
        let mut ui = rt_to_ui_telemetry(rt);

        for (i, meter) in rt.rack_vu.iter().enumerate() {
            let l = peak_to_pct(meter.peak_l);
            let r = peak_to_pct(meter.peak_r);
            let peak = l.max(r);
            self.rack_hold[i] = self.rack_hold[i].saturating_sub(2).max(peak);
            ui.rack_vu[i] = l;
            ui.rack_vu_r[i] = r;
            ui.rack_peak_hold[i] = self.rack_hold[i];
        }
        for (i, meter) in rt.active_rack_track_vu.iter().enumerate() {
            let l = peak_to_pct(meter.peak_l);
            let r = peak_to_pct(meter.peak_r);
            let peak = l.max(r);
            self.track_hold[i] = self.track_hold[i].saturating_sub(2).max(peak);
            ui.track_vu[i] = l;
            ui.track_vu_r[i] = r;
            ui.track_peak_hold[i] = self.track_hold[i];
        }
        let ml = peak_to_pct(rt.master_vu.peak_l);
        let mr = peak_to_pct(rt.master_vu.peak_r);
        self.master_hold = self.master_hold.saturating_sub(2).max(ml.max(mr));
        ui.master_vu = ml;
        ui.master_vu_r = mr;
        ui.master_peak_hold = self.master_hold;

        // Derive deterministic Bar:Beat:Step playhead from RT sequencer `global_tick`
        // (never from `blocks_processed`, which advances even while transport is stopped).
        let abs_step = rt_playhead_abs_step(rt, model.is_playing());
        let step_in_64 = (abs_step % 64) as u8;
        ui.playhead_step = step_in_64;
        ui.bar = ((abs_step / 16) + 1).min(999) as u16;
        ui.beat = (((abs_step / 4) % 4) + 1) as u8;
        ui.step = ((abs_step % 4) + 1) as u8;

        ui.thermal_c = self.thermal_c;
        ui.ram_used_mib = self.ram_used_mib;
        ui.ram_budget_mib = 832;
        self.detected_input_bpm = rt.detected_input_bpm;
        ui.detected_input_bpm = if model.pro_dj_link().audio_beat_sync_enabled {
            rt.detected_input_bpm
        } else {
            None
        };
        ui
    }

    #[inline]
    fn peak_holds_all_zero(&self) -> bool {
        self.master_hold == 0
            && self.rack_hold.iter().all(|&v| v == 0)
            && self.track_hold.iter().all(|&v| v == 0)
    }
}

/// Compact `Copy + Eq` quantized telemetry key for Core 0 idle frame skipping.
/// Any change in a visible readout (VU meters, DSP load, muted-zero-cost badges, playhead,
/// voices, XRUNs, thermal/RAM, detected BPM, live-rec, or FX visualizers) alters this key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct QuantizedTelemetryKey {
    seen_rt_tel: bool,
    playing: bool,
    playhead_abs_step: u64,
    dsp_load_pct: u8,
    muted_zero_cost_mask: u16,
    active_voices: u16,
    xrun_count: u32,
    master_vu_l: u8,
    master_vu_r: u8,
    rack_vu: [(u8, u8); RACK_COUNT],
    track_vu: [(u8, u8); TRACK_COUNT],
    temp_tenths_c: i16,
    ram_used_mib: u16,
    detected_input_bpm_x10: u16,
    live_rec_active: bool,
    lfo_phase_pct: u8,
    comp_gr_pct: u8,
}

impl QuantizedTelemetryKey {
    fn from_state(
        seen_rt_tel: bool,
        rt: &RtTelemetry,
        playing: bool,
        thermal_c: f32,
        ram_used_mib: u16,
        audio_beat_sync_enabled: bool,
    ) -> Self {
        let mut rack_vu = [(0u8, 0u8); RACK_COUNT];
        for (i, meter) in rt.rack_vu.iter().enumerate() {
            rack_vu[i] = (peak_to_pct(meter.peak_l), peak_to_pct(meter.peak_r));
        }
        let mut track_vu = [(0u8, 0u8); TRACK_COUNT];
        for (i, meter) in rt.active_rack_track_vu.iter().enumerate() {
            track_vu[i] = (peak_to_pct(meter.peak_l), peak_to_pct(meter.peak_r));
        }
        let raw_dsp_load_pct = if rt.dsp_load_pct.is_finite() {
            rt.dsp_load_pct.clamp(0.0, 100.0) as u8
        } else {
            0
        };
        let dsp_load_pct = if !playing && rt.active_racks_mask == 0 && rt.active_voices == 0 {
            (raw_dsp_load_pct / 5) * 5
        } else {
            raw_dsp_load_pct
        };
        let temp_tenths_c = if thermal_c.is_finite() {
            thermal_c.round().clamp(-100.0, 200.0) as i16 * 10
        } else {
            0
        };
        let detected_input_bpm_x10 = if audio_beat_sync_enabled {
            match rt.detected_input_bpm {
                Some(bpm) if bpm.is_finite() => (bpm.clamp(0.0, 999.9) * 10.0).round() as u16,
                _ => 0,
            }
        } else {
            0
        };
        let fv = &rt.focused_fx_visual;
        let idle_silent = !playing && rt.active_voices == 0;
        let lfo_phase_pct = if idle_silent {
            0
        } else if fv.lfo_phase.is_finite() {
            (fv.lfo_phase.clamp(0.0, 1.0) * 100.0).round() as u8
        } else {
            0
        };
        let comp_gr_pct = if idle_silent {
            0
        } else if fv.comp_gr_db.is_finite() {
            (fv.comp_gr_db.clamp(0.0, 24.0) * 4.0).round() as u8
        } else {
            0
        };
        Self {
            seen_rt_tel,
            playing,
            playhead_abs_step: rt_playhead_abs_step(rt, playing),
            dsp_load_pct,
            muted_zero_cost_mask: rt.muted_zero_cost_mask,
            active_voices: rt.active_voices,
            xrun_count: rt.xrun_count,
            master_vu_l: peak_to_pct(rt.master_vu.peak_l),
            master_vu_r: peak_to_pct(rt.master_vu.peak_r),
            rack_vu,
            track_vu,
            temp_tenths_c,
            ram_used_mib,
            detected_input_bpm_x10,
            live_rec_active: rt.live_rec_active,
            lfo_phase_pct,
            comp_gr_pct,
        }
    }

    #[inline]
    fn vu_all_zero(&self) -> bool {
        self.master_vu_l == 0
            && self.master_vu_r == 0
            && self.rack_vu.iter().all(|&(l, r)| l == 0 && r == 0)
            && self.track_vu.iter().all(|&(l, r)| l == 0 && r == 0)
    }
}

#[inline]
fn ui_has_active_overlay(ui_state: &UiState) -> bool {
    ui_state.progress_modal.is_some()
        || ui_state.confirm_dialog.is_some()
        || ui_state.toast_message.is_some()
        || ui_state.keyboard.open
        || ui_state.active_drag.is_some()
        || ui_state.clap_gui.is_some()
}

/// Reflects a quantized Core 3 pattern launch back into `AppModel` so UI/model
/// `active_pattern`/`queued_pattern` remain in sync with the RT sequencer. Triggers either
/// when the monotonic RT launch counter advances or when a bar boundary is crossed.
fn commit_rt_pattern_launches_into_model(
    model: &mut AppModel,
    prev_tick: u64,
    telemetry: &RtTelemetry,
    last_launches_seen: &mut u32,
) -> bool {
    let launches_changed = telemetry.pattern_launches_committed != *last_launches_seen;
    *last_launches_seen = telemetry.pattern_launches_committed;
    let bar_ticks = (PPQ_PER_QUARTER as u64).saturating_mul(4).max(1);
    let bar_crossed = prev_tick / bar_ticks != telemetry.global_tick / bar_ticks;
    if (launches_changed || bar_crossed)
        && model
            .racks()
            .iter()
            .any(|rack| rack.queued_pattern.is_some())
    {
        model.dispatch(Command::CommitQueuedPatterns);
        return true;
    }
    false
}

/// Converts degrees Celsius to millicelsius without the legacy `65 °C` clamp, preserving
/// over-temperature readings (`>= 80_000 mC`) in telemetry records.
fn thermal_c_to_millicelsius(temp_c: f32) -> u32 {
    if !temp_c.is_finite() {
        return 0;
    }
    let scaled = (temp_c.max(0.0) * 1000.0).round();
    scaled.min(u32::MAX as f32) as u32
}

/// Converts the RT sequencer `global_tick` (`960 PPQ`) into an absolute `16th`-note step.
fn rt_playhead_abs_step(rt: &RtTelemetry, playing: bool) -> u64 {
    if playing {
        rt.global_tick / SEQ_STEP_TICKS.max(1)
    } else {
        0
    }
}

/// Converts a live Core 3 `RtTelemetry` packet into the `sp16-ui` `TelemetrySnapshot`.
pub fn rt_to_ui_telemetry(rt: &RtTelemetry) -> TelemetrySnapshot {
    let mut ui = TelemetrySnapshot {
        detected_input_bpm: rt.detected_input_bpm,
        ..TelemetrySnapshot::default()
    };
    for (i, meter) in rt.rack_vu.iter().enumerate() {
        ui.rack_vu[i] = peak_to_pct(meter.peak_l);
        ui.rack_vu_r[i] = peak_to_pct(meter.peak_r);
        ui.rack_peak_hold[i] = peak_to_pct(meter.max_peak());
    }
    for (i, meter) in rt.active_rack_track_vu.iter().enumerate() {
        ui.track_vu[i] = peak_to_pct(meter.peak_l);
        ui.track_vu_r[i] = peak_to_pct(meter.peak_r);
        ui.track_peak_hold[i] = peak_to_pct(meter.max_peak());
    }
    ui.master_vu = peak_to_pct(rt.master_vu.peak_l);
    ui.master_vu_r = peak_to_pct(rt.master_vu.peak_r);
    ui.master_peak_hold = peak_to_pct(rt.master_vu.max_peak());
    ui.muted_zero_cost_mask = rt.muted_zero_cost_mask;
    ui.dsp_load_pct = if rt.dsp_load_pct.is_finite() {
        rt.dsp_load_pct.clamp(0.0, 100.0) as u8
    } else {
        0
    };
    ui.eq_spectrum = rt.last_eq_spectrum;

    let fv = &rt.focused_fx_visual;
    ui.fx_visual = UiFxVisualSnapshot {
        input_level: db_to_unit_level(fv.comp_in_db),
        output_level: db_to_unit_level(fv.comp_out_db),
        gain_reduction_db: if fv.comp_gr_db.is_finite() {
            fv.comp_gr_db.clamp(0.0, 24.0)
        } else {
            0.0
        },
        lfo_phase_01: if fv.lfo_phase.is_finite() {
            fv.lfo_phase.clamp(0.0, 1.0)
        } else {
            0.0
        },
        stereo_corr: if fv.stereo_correlation.is_finite() {
            fv.stereo_correlation.clamp(-1.0, 1.0)
        } else {
            0.85
        },
        sidechain_env: (fv.comp_gr_db.max(0.0) / 24.0).clamp(0.0, 1.0),
    };
    ui
}

#[inline]
fn peak_to_pct(peak: f32) -> u8 {
    if !peak.is_finite() || peak <= 0.0 {
        return 0;
    }
    (peak.clamp(0.0, 1.0) * 100.0).round() as u8
}

#[inline]
fn db_to_unit_level(db: f32) -> f32 {
    if !db.is_finite() || db <= -60.0 {
        return 0.0;
    }
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

// ============================================================================
// Type Converters (`sp16-model` <-> `sp16-dsp` / `sp16-seq` / `sp16-audio`)
// ============================================================================

#[inline]
fn convert_output_route(route: ModelOutputRoute) -> AudioOutputRoute {
    match route {
        ModelOutputRoute::Main => AudioOutputRoute::Main,
        ModelOutputRoute::Out12 => AudioOutputRoute::Out12,
        ModelOutputRoute::Out34 => AudioOutputRoute::Out34,
        ModelOutputRoute::Out56 => AudioOutputRoute::Out56,
        ModelOutputRoute::Out78 => AudioOutputRoute::Out78,
        ModelOutputRoute::Cue => AudioOutputRoute::Cue,
    }
}

#[inline]
fn convert_prophet6_owner(owner: ModelProphet6Owner) -> AudioProphet6Owner {
    match owner {
        ModelProphet6Owner::None => AudioProphet6Owner::None,
        ModelProphet6Owner::Master => AudioProphet6Owner::Master,
        ModelProphet6Owner::Rack(r) => AudioProphet6Owner::Rack(r),
        ModelProphet6Owner::Track(r, t) => AudioProphet6Owner::Track(r, t),
    }
}

fn map_fx_descriptor(id: FxDescriptorId) -> Option<MappedFxKind> {
    match id {
        FxDescriptorId::STOCK_FILTER | FxDescriptorId::STOCK_FORMANT_FILTER => {
            Some(MappedFxKind::Stock(StockFxKind::Filter))
        }
        FxDescriptorId::STOCK_DELAY | FxDescriptorId::STOCK_TAPE_ECHO => {
            Some(MappedFxKind::Stock(StockFxKind::Delay))
        }
        FxDescriptorId::STOCK_REVERB | FxDescriptorId::STOCK_SHIMMER_REVERB => {
            Some(MappedFxKind::Stock(StockFxKind::Reverb))
        }
        FxDescriptorId::STOCK_DRIVE => Some(MappedFxKind::Stock(StockFxKind::Drive)),
        FxDescriptorId::STOCK_BITCRUSHER | FxDescriptorId::STOCK_LOFI_VINYL => {
            Some(MappedFxKind::Stock(StockFxKind::Bitcrusher))
        }
        FxDescriptorId::STOCK_CHORUS => Some(MappedFxKind::Stock(StockFxKind::Chorus)),
        FxDescriptorId::STOCK_STEREO_WIDTH | FxDescriptorId::STOCK_MID_SIDE_EQ => {
            Some(MappedFxKind::Stock(StockFxKind::StereoWidth))
        }
        FxDescriptorId::STOCK_PHASER => Some(MappedFxKind::Stock(StockFxKind::Phaser)),
        FxDescriptorId::STOCK_FLANGER => Some(MappedFxKind::Stock(StockFxKind::Flanger)),
        FxDescriptorId::STOCK_RING_MOD => Some(MappedFxKind::Stock(StockFxKind::VintagePitch)),
        FxDescriptorId::STOCK_TREMOLO => Some(MappedFxKind::Stock(StockFxKind::AutoFilter)),
        FxDescriptorId::STOCK_ISOLATOR => Some(MappedFxKind::Stock(StockFxKind::Utility)),
        FxDescriptorId::STOCK_LIMITER
        | FxDescriptorId::STOCK_TRANSIENT_SHAPER
        | FxDescriptorId::STOCK_MULTIBAND_COMP => {
            Some(MappedFxKind::Stock(StockFxKind::MasterLimiter))
        }
        FxDescriptorId::STUDIO_EQ | FxDescriptorId::STUDIO_MID_SIDE_EQ => {
            Some(MappedFxKind::Studio(StudioFxKind::Eq))
        }
        FxDescriptorId::STUDIO_COMP
        | FxDescriptorId::STUDIO_TRANSIENT_SHAPER
        | FxDescriptorId::STUDIO_MULTIBAND_COMP => {
            Some(MappedFxKind::Studio(StudioFxKind::Compressor))
        }
        FxDescriptorId::STUDIO_DUCKER => Some(MappedFxKind::Studio(StudioFxKind::Ducker)),
        FxDescriptorId::STUDIO_MULTI_DELAY | FxDescriptorId::STUDIO_TAPE_ECHO => {
            Some(MappedFxKind::Studio(StudioFxKind::MultiDelay))
        }
        FxDescriptorId::STUDIO_REVERB | FxDescriptorId::STUDIO_SHIMMER_REVERB => {
            Some(MappedFxKind::Studio(StudioFxKind::MultiReverb))
        }
        FxDescriptorId::STUDIO_SATURATOR | FxDescriptorId::STUDIO_FORMANT_FILTER => {
            Some(MappedFxKind::Studio(StudioFxKind::Saturator))
        }
        FxDescriptorId::STUDIO_LIMITER => Some(MappedFxKind::Stock(StockFxKind::MasterLimiter)),
        other if other.is_plugin() => Some(MappedFxKind::Plugin(other)),
        _ => None,
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum MappedFxKind {
    Stock(StockFxKind),
    Studio(StudioFxKind),
    Plugin(FxDescriptorId),
}

fn convert_adsr(adsr: AdsrConfig) -> AhdsrParams {
    let ms_to_samples = |ms: f32| -> u32 {
        let clamped = ms.clamp(0.0, 10_000.0);
        if clamped <= 0.0 {
            0
        } else {
            ((clamped * (AUDIO_SAMPLE_RATE_HZ as f32) / 1_000.0).round() as u32).max(1)
        }
    };
    AhdsrParams::new(
        ms_to_samples(adsr.attack_ms),
        ms_to_samples(adsr.hold_ms),
        ms_to_samples(adsr.decay_ms),
        adsr.sustain.clamp(0.0, 1.0),
        ms_to_samples(adsr.release_ms),
    )
    .with_curve(adsr.curve)
}

/// Scales model micro-timing (`-24..=24`) onto sequencer PPQ tick offsets
/// (`-120..=119`, factor `5`, clamped).
fn model_micro_offset_to_ticks(raw: i8) -> i16 {
    (i16::from(raw.clamp(-24, 24)) * 5).clamp(-120, 119)
}

fn convert_lfo_shape(shape: ModelLfoShape) -> DspLfoShape {
    match shape {
        ModelLfoShape::Sine => DspLfoShape::Sine,
        ModelLfoShape::Triangle => DspLfoShape::Triangle,
        ModelLfoShape::SawUp => DspLfoShape::Saw,
        ModelLfoShape::SawDown => DspLfoShape::SawDown,
        ModelLfoShape::Square => DspLfoShape::Square,
        ModelLfoShape::SampleAndHold | ModelLfoShape::RandomSmooth => DspLfoShape::SampleHold,
        ModelLfoShape::Exponential => DspLfoShape::Pulse25,
    }
}

fn convert_lfo_mode(mode: ModelLfoMode) -> DspLfoMode {
    match mode {
        ModelLfoMode::Free | ModelLfoMode::Sync => DspLfoMode::Free,
        ModelLfoMode::Trigger => DspLfoMode::Trigger,
        ModelLfoMode::OneShot => DspLfoMode::OneShot,
    }
}

fn convert_mod_source(src: ModelModSource) -> DspModSource {
    match src {
        ModelModSource::Lfo1 => DspModSource::Lfo1,
        ModelModSource::Env1 => DspModSource::Ahdsr,
        ModelModSource::Velocity => DspModSource::Velocity,
        ModelModSource::TouchStrip => DspModSource::TouchStrip,
        ModelModSource::Aftertouch | ModelModSource::ModWheel => DspModSource::Macro1,
        ModelModSource::KeyTrack | ModelModSource::Random => DspModSource::Macro2,
    }
}

fn convert_mod_dest(dest: LfoDest) -> Option<ModDest> {
    match dest {
        LfoDest::None => None,
        LfoDest::Pitch => Some(ModDest::Pitch),
        LfoDest::Cutoff => Some(ModDest::Cutoff),
        LfoDest::Resonance => Some(ModDest::Resonance),
        LfoDest::Volume => Some(ModDest::Level),
        LfoDest::Pan => Some(ModDest::Pan),
        LfoDest::SendA => Some(ModDest::SendA),
        LfoDest::SendB => Some(ModDest::SendB),
        LfoDest::SampleStart | LfoDest::Fx1Param1 => Some(ModDest::FxParam(0)),
    }
}

fn convert_stretch_mode(mode: ModelStretchMode) -> AudioStretchMode {
    match mode {
        ModelStretchMode::Off => AudioStretchMode::Off,
        ModelStretchMode::Wsola => AudioStretchMode::Wsola,
        ModelStretchMode::Pvoc => AudioStretchMode::Pvoc,
        ModelStretchMode::MasterTempo => AudioStretchMode::MasterTempo,
    }
}

fn convert_scale_kind(scale: ScaleType) -> ScaleKind {
    match scale {
        ScaleType::Chromatic => ScaleKind::Chromatic,
        ScaleType::Major => ScaleKind::Major,
        ScaleType::Minor => ScaleKind::NaturalMinor,
        ScaleType::HarmonicMinor => ScaleKind::HarmonicMinor,
        ScaleType::MelodicMinor => ScaleKind::MelodicMinor,
        ScaleType::Dorian => ScaleKind::Dorian,
        ScaleType::Phrygian => ScaleKind::Phrygian,
        ScaleType::Lydian => ScaleKind::Lydian,
        ScaleType::Mixolydian => ScaleKind::Mixolydian,
        ScaleType::Locrian => ScaleKind::Locrian,
        ScaleType::PentatonicMajor => ScaleKind::PentatonicMajor,
        ScaleType::PentatonicMinor => ScaleKind::PentatonicMinor,
        ScaleType::Blues => ScaleKind::Blues,
        ScaleType::WholeTone => ScaleKind::WholeTone,
        ScaleType::Diminished => ScaleKind::PhrygianDominant,
        ScaleType::Hirajoshi => ScaleKind::Hirajoshi,
    }
}

fn convert_chord_type(mode: ChordMode) -> ChordType {
    match mode {
        ChordMode::Off => ChordType::Off,
        ChordMode::Triad => ChordType::Triad,
        ChordMode::Seventh => ChordType::Seventh,
        ChordMode::Ninth => ChordType::Ninth,
        ChordMode::Sus2 => ChordType::Sus2,
        ChordMode::Sus4 => ChordType::Sus4,
        ChordMode::Power => ChordType::Power,
        ChordMode::Octave => ChordType::Octave,
    }
}

/// Converts a model `StepData` into the RT `sp16_seq::StepEvent`:
/// `Trigger -> Full`, `Accent -> Full (+24 velocity)`, `Tie -> Tie` (sustain, no retrigger),
/// `Skip`/`Off -> Off`. Neighbour conditions map onto the closest per-track `Pre`/`NotPre` rule.
fn convert_step_data(step: &sp16_model::StepData) -> StepEvent {
    let mut ev = StepEvent::empty();
    let (active, kind, vel_boost) = if !step.active {
        (false, SeqStepKind::Off, 0u8)
    } else {
        match step.kind {
            ModelStepKind::Off | ModelStepKind::Skip => (false, SeqStepKind::Off, 0),
            ModelStepKind::Trigger => (true, SeqStepKind::Full, 0),
            ModelStepKind::Accent => (true, SeqStepKind::Full, 24),
            ModelStepKind::Tie => (true, SeqStepKind::Tie, 0),
        }
    };
    ev.active = active;
    ev.kind = kind;
    ev.velocity = step.velocity.saturating_add(vel_boost).clamp(1, 127);
    ev.probability = step.probability.min(100);
    ev.micro_offset_ticks = model_micro_offset_to_ticks(step.micro_offset);
    ev.ratchet = step.ratchet.clamp(1, 8);
    ev.pitch_semitones = step.pitch.clamp(-24, 24);
    ev.gate_ticks = step.gate_ticks.clamp(1, 3_840);
    ev.condition = match step.condition {
        ModelTrigCondition::Always => SeqTrigCondition::Always,
        ModelTrigCondition::First => SeqTrigCondition::First,
        ModelTrigCondition::Fill => SeqTrigCondition::Fill,
        ModelTrigCondition::NotFill => SeqTrigCondition::NotFill,
        ModelTrigCondition::Pre | ModelTrigCondition::Nei => SeqTrigCondition::Pre,
        ModelTrigCondition::NotPre | ModelTrigCondition::NotNei => SeqTrigCondition::NotPre,
        ModelTrigCondition::Ratio { num, den } => {
            SeqTrigCondition::Ratio(num.clamp(1, 8), den.clamp(1, 8))
        }
    };
    for (k, &val) in step.p_locks.iter().enumerate() {
        if let Some(v) = val {
            let _ = ev.set_plock(k, v);
        }
    }
    ev.sanitized()
}

fn sync_div_to_beats(sync_div: u8) -> f32 {
    const TABLE: [f32; 8] = [0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];
    TABLE[usize::from(sync_div) % TABLE.len()]
}

fn apply_backlight_gracefully(step: u8) {
    if hw_backlight_set_step(BACKLIGHT_PRIMARY_DIR, step).is_ok() {
        return;
    }
    let _ = hw_backlight_set_step(BACKLIGHT_ALT_DIR, step);
}

// ============================================================================
// Core 2 -> Core 0 Event Bus & Persistent `StorageLease` Synchronization
// ============================================================================

/// Events sent from Core 2 (`panel-io`) to Core 0 (`ui-main`), preserving absolute
/// potentiometer readings and relative step p-lock deltas accurately.
#[derive(Clone, Debug)]
enum Core2Event {
    Ui(UiMsg),
    /// Absolute normalized `PotId::DsfDrive` (`0.0..=1.0`) -> `Command::Prophet6SetParam { index: 1, value }`.
    SetDsfDrive(f32),
    /// Relative `HOLD STEP + Turn Knob` p-lock increment accumulated against current `step.p_locks[col]`.
    AdjustStepPLock {
        step: u8,
        param_idx: u8,
        delta: i16,
        fine: bool,
    },
}

/// Applies one Core 2 event onto `AppModel` + `UiState` cleanly on Core 0.
fn apply_core2_event(event: Core2Event, model: &mut AppModel, ui_state: &mut UiState) -> UiEffects {
    match event {
        Core2Event::Ui(msg) => update_ui(model, ui_state, msg),
        Core2Event::SetDsfDrive(norm) => {
            let value = if norm.is_finite() {
                norm.clamp(0.0, 1.0)
            } else {
                0.0
            };
            model.dispatch(Command::Prophet6SetParam {
                index: PROPHET6_PARAM_DRIVE,
                value,
            });
            UiEffects::default()
        }
        Core2Event::AdjustStepPLock {
            step,
            param_idx,
            delta,
            fine,
        } => {
            let focus = model.focus();
            let rack_idx = focus.focused_rack.index();
            let active_pat = model.racks()[rack_idx].active_pattern;
            let s_idx = usize::from(step.min(63));
            let p_idx = usize::from(param_idx.min(5));
            let current = model
                .track(focus.focused_rack, focus.selected_track)
                .pattern_or_default(active_pat)
                .steps[s_idx]
                .p_locks[p_idx]
                .unwrap_or(0.5);
            let step_inc = if fine { 0.005f32 } else { 0.025f32 };
            let next = (current + f32::from(delta) * step_inc).clamp(0.0, 1.0);
            update_ui(
                model,
                ui_state,
                UiMsg::SetStepPLock {
                    step: s_idx as u8,
                    param_idx: p_idx as u8,
                    value: Some(next),
                },
            )
        }
    }
}

/// Synchronizes the persistent Core 0 `live_lease: StorageLease` and `LinuxStorageOsBackend`
/// across ticks whenever `model.storage_lease().phase()` advances (covering both UI Utility
/// buttons and physical `UsbStopBtn` -> `SurfaceAction::UsbSafeEject`).
fn sync_storage_lease_phase(
    model: &AppModel,
    mount_point: &str,
    live_lease: &mut StorageLease,
    backend: &mut dyn StorageOsBackend,
) {
    let model_lease = model.storage_lease();
    let target = model_lease.phase();
    live_lease.set_stage_lock(model.pro_dj_link().stage_lock);
    live_lease.set_host_configured(backend.is_usb_host_configured());

    let current = live_lease.phase();
    if current == target {
        return;
    }

    match (current, target) {
        (StorageLeasePhase::LiveMounted, StorageLeasePhase::Quiescing) => {
            if live_lease.begin_quiesce().is_ok() {
                if let Err(err) = backend.sync_all() {
                    live_lease.fail_closed(format!("sync_all failed: {err}"));
                }
            }
        }
        (StorageLeasePhase::Quiescing, StorageLeasePhase::Synced) => {
            match backend.remount_readonly(mount_point) {
                Ok(()) => {
                    let _ = live_lease.mark_synced();
                }
                Err(err) => {
                    live_lease.fail_closed(format!("remount_readonly failed: {err}"));
                }
            }
        }
        (StorageLeasePhase::Synced, StorageLeasePhase::Unmounted) => {
            let flags = StorageUnmountFlags::clean();
            match backend.unmount(mount_point, flags) {
                Ok(()) => {
                    let _ = live_lease.unmount(flags);
                }
                Err(err) => {
                    live_lease.fail_closed(format!("unmount failed: {err}"));
                }
            }
        }
        (StorageLeasePhase::LiveMounted, StorageLeasePhase::Unmounted) => {
            let _ = live_lease.safe_eject_with_backend(mount_point, backend);
        }
        (StorageLeasePhase::Unmounted, StorageLeasePhase::UsbExported) => {
            if let Some(exp) = model_lease.exported_target() {
                match backend.bind_usb_lun(exp) {
                    Ok(()) => {
                        let _ = live_lease.export_usb(exp.device_path());
                    }
                    Err(err) => {
                        live_lease.fail_closed(format!("bind_usb_lun failed: {err}"));
                    }
                }
            }
        }
        (StorageLeasePhase::LiveMounted, StorageLeasePhase::UsbExported) => {
            if let Some(exp) = model_lease.exported_target() {
                let _ = live_lease.export_usb_with_backend(
                    mount_point,
                    exp.device_path(),
                    false,
                    backend,
                );
            }
        }
        (
            StorageLeasePhase::UsbExported | StorageLeasePhase::Unmounted,
            StorageLeasePhase::Reclaiming,
        ) => {
            if let Err(err) = backend.unbind_usb_lun() {
                live_lease.fail_closed(format!("unbind_usb_lun failed: {err}"));
            } else {
                let _ = live_lease.begin_reclaim();
            }
        }
        (StorageLeasePhase::Reclaiming, StorageLeasePhase::LiveMounted) => {
            match backend.remount_readwrite(mount_point) {
                Ok(()) => {
                    let _ = live_lease.complete_remount();
                }
                Err(err) => {
                    live_lease.fail_closed(format!("remount_readwrite failed: {err}"));
                }
            }
        }
        (
            StorageLeasePhase::UsbExported | StorageLeasePhase::Unmounted,
            StorageLeasePhase::LiveMounted,
        ) => {
            let _ = live_lease.reclaim_with_backend(mount_point, backend);
        }
        (
            StorageLeasePhase::Quiescing | StorageLeasePhase::Synced,
            StorageLeasePhase::LiveMounted,
        ) => {
            let _ = backend.remount_readwrite(mount_point);
            let _ = live_lease.cancel_quiesce();
        }
        (StorageLeasePhase::Faulted, StorageLeasePhase::LiveMounted) => {
            let _ = backend.remount_readwrite(mount_point);
            let _ = live_lease.recover_from_fault();
        }
        (_, StorageLeasePhase::Faulted) => {
            live_lease.fail_closed(
                model_lease
                    .fault_reason()
                    .unwrap_or("storage lease faulted"),
            );
        }
        _ => {}
    }
}

/// Maps a `TouchStripTarget` destination to its concrete RT command using `target.min..target.max`.
fn touch_strip_target_command(
    target: &sp16_model::TouchStripTarget,
    norm: f32,
    active_sends: (f32, f32),
) -> Option<RtCommand> {
    if !target.enabled {
        return None;
    }
    let pos = if norm.is_finite() {
        norm.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let min = if target.min.is_finite() {
        target.min
    } else {
        0.0
    };
    let max = if target.max.is_finite() {
        target.max
    } else {
        1.0
    };
    let value = (min + pos * (max - min)).clamp(0.0, 1.0);
    let rack = target.rack;
    let track = target.track;
    match target.dest {
        LfoDest::None => None,
        LfoDest::Pitch => Some(RtCommand::SetTrackPitch {
            rack,
            track,
            semitones: (value * 2.0 - 1.0) * 12.0,
            fine_cents: 0.0,
        }),
        LfoDest::Cutoff => Some(RtCommand::SetTrackFilter {
            rack,
            track,
            mode: SvfMode::LowPass,
            cutoff_hz: 60.0 * (20_000.0f32 / 60.0).powf(value),
            resonance: 0.18,
        }),
        LfoDest::Resonance => Some(RtCommand::SetTrackFilter {
            rack,
            track,
            mode: SvfMode::LowPass,
            cutoff_hz: 60.0 * (20_000.0f32 / 60.0).powf(value),
            resonance: (value * 0.98).clamp(0.0, 0.98),
        }),
        LfoDest::Volume => Some(RtCommand::SetTrackGain {
            rack,
            track,
            gain: value,
        }),
        LfoDest::Pan => Some(RtCommand::SetTrackPan {
            rack,
            track,
            pan: (value * 2.0 - 1.0).clamp(-1.0, 1.0),
        }),
        LfoDest::SendA => Some(RtCommand::SetTrackSends {
            rack,
            track,
            send_a: value,
            send_b: active_sends.1,
        }),
        LfoDest::SendB => Some(RtCommand::SetTrackSends {
            rack,
            track,
            send_a: active_sends.0,
            send_b: value,
        }),
        LfoDest::SampleStart | LfoDest::Fx1Param1 => {
            Some(RtCommand::SetTrackTouchStrip { rack, track, value })
        }
    }
}

/// Emits mode-specific UI Touch Strip commands (Pitch/Repeat/Scratch/User1/User2).
fn dispatch_ui_touch_strip(
    model: &AppModel,
    ts: &sp16_model::TouchStripConfig,
    cmd_ring: &RtRing<RtCommand, 256>,
) {
    let rack = model.focus().focused_rack;
    let track = model.focus().selected_track;
    let pos = ts.position.clamp(0.0, 1.0);
    match ts.mode {
        TouchStripMode::Pitch => {
            let _ = cmd_ring.try_push(RtCommand::SetTrackPitch {
                rack,
                track,
                semitones: (pos * 2.0 - 1.0) * 12.0,
                fine_cents: 0.0,
            });
        }
        TouchStripMode::Repeat => {
            let _ = cmd_ring.try_push(RtCommand::TriggerTrack {
                rack,
                track,
                velocity: 112,
                pitch_semitones: 0,
                sample_offset: 0,
            });
        }
        TouchStripMode::Scratch => {
            let _ = cmd_ring.try_push(RtCommand::ScratchTouchMove {
                rack,
                track,
                norm_pos: pos,
            });
        }
        TouchStripMode::User1 | TouchStripMode::User2 => {
            for target in &ts.user_targets {
                let trk = model.track(target.rack, target.track);
                if let Some(cmd) = touch_strip_target_command(target, pos, (trk.send_a, trk.send_b))
                {
                    let _ = cmd_ring.try_push(cmd);
                }
            }
        }
    }
}

/// Compute nearest-rank p99 latency in microseconds from a Core 0 rolling RT sample window.
fn compute_rt_p99_us(samples: &[u32]) -> u64 {
    if samples.is_empty() {
        return 0;
    }
    let mut sorted: Vec<u32> = samples.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let rank = (n.saturating_mul(99)).div_ceil(100).clamp(1, n);
    u64::from(sorted[rank - 1])
}

// ============================================================================
// Off-RT Non-Copy Audio Control Queue (Samples, CLAP Load, Patterns, Arranger)
// ============================================================================

enum AudioControlMsg {
    InsertSample {
        slot: u16,
        buffer: SampleBuffer,
        assign_to: Option<(RackId, TrackId)>,
        trigger_preview: bool,
    },
    /// CLAP plugin already `dlopen`ed + armhf-verified OFF-RT on Core 0 (never on Core 3!).
    LoadClapFx {
        target: CoreFxSlotTarget,
        runtime: ClapSlotRuntime,
    },
    RemoveClapFx {
        target: CoreFxSlotTarget,
    },
    /// Lossless bulk 64-step pattern upload (avoids overflowing the 256-slot `RtRing`!).
    SyncTrackPattern {
        rack: RackId,
        track: TrackId,
        length_steps: u8,
        swing_pct: u8,
        steps: Box<[StepEvent; 64]>,
    },
    SyncArrangerSections {
        sections: Vec<ArrangerRtSection>,
    },
}

/// Heap-backed control payloads retired by Core 3 during `AudioControlChannel::drain_into`
/// so ALL `free()` / `dlclose()` calls execute strictly off-RT on Core 0 (`CW1-D-01`).
#[allow(dead_code)]
enum RetiredControlPayload {
    Sample(SampleBuffer),
    ClapSlot(ClapSlotRuntime),
    TrackSteps(Box<[StepEvent; 64]>),
    ArrangerSections(Vec<ArrangerRtSection>),
}

/// Lock-free SPSC control + retirement channel between Core 0 (UI/Model) and Core 3 (`audio-rt`).
struct AudioControlChannel {
    queue: RtRing<AudioControlMsg, 256>,
    retired: RtRing<RetiredControlPayload, 256>,
}

impl AudioControlChannel {
    fn new() -> Self {
        Self {
            queue: RtRing::new(),
            retired: RtRing::new(),
        }
    }

    fn push(&self, msg: AudioControlMsg) {
        // Lock-free SPSC push; payloads are dropped here (off-RT) only if the ring is full.
        let _ = self.queue.try_push(msg);
    }

    #[inline]
    fn retire(&self, payload: RetiredControlPayload) {
        if let Err(returned) = self.retired.try_push(payload) {
            // Only falls back to drop if Core 0 completely failed to drain 256 retired payloads.
            drop(returned);
        }
    }

    /// Drain all retired control payloads on Core 0 (off-RT) so Core 3 never calls `free()`.
    fn drain_retired(&self) -> usize {
        let mut count = 0usize;
        while let Some(payload) = self.retired.try_pop() {
            drop(payload);
            count += 1;
        }
        count
    }

    fn drain_into(&self, engine: &mut AudioEngine) {
        while let Some(msg) = self.queue.try_pop() {
            match msg {
                AudioControlMsg::InsertSample {
                    slot,
                    buffer,
                    assign_to,
                    trigger_preview,
                } => {
                    match engine.samples.replace(slot, buffer) {
                        Ok(Some(displaced)) => {
                            self.retire(RetiredControlPayload::Sample(displaced));
                        }
                        Ok(None) => {}
                        Err(rejected) => {
                            self.retire(RetiredControlPayload::Sample(rejected));
                        }
                    }
                    if let Some((rack, track)) = assign_to {
                        engine.apply_command(RtCommand::SetTrackSampleSlot {
                            rack,
                            track,
                            sample_slot: Some(slot),
                        });
                    }
                    if trigger_preview {
                        let r = RackId::ZERO;
                        let t = TrackId::from_const(15);
                        let prior_slot = engine.track_config(r, t).sample_slot;
                        engine.apply_command(RtCommand::SetTrackSampleSlot {
                            rack: r,
                            track: t,
                            sample_slot: Some(slot),
                        });
                        engine.apply_command(RtCommand::TriggerTrack {
                            rack: r,
                            track: t,
                            velocity: 112,
                            pitch_semitones: 0,
                            sample_offset: 0,
                        });
                        // Preview is non-destructive: restore Track 15's prior assignment
                        // after the voice has captured the preview sample buffer.
                        engine.apply_command(RtCommand::SetTrackSampleSlot {
                            rack: r,
                            track: t,
                            sample_slot: prior_slot,
                        });
                    }
                }
                AudioControlMsg::LoadClapFx { target, runtime } => {
                    // Any displaced or rejected ClapSlotRuntime is retired onto
                    // `engine.retired_ring` for Core 0 off-RT deallocation.
                    let _ = engine.load_clap_fx(target, runtime);
                }
                AudioControlMsg::RemoveClapFx { target } => {
                    if let Some(removed) = engine.remove_clap_fx(target) {
                        self.retire(RetiredControlPayload::ClapSlot(removed));
                    }
                }
                AudioControlMsg::SyncTrackPattern {
                    rack,
                    track,
                    length_steps,
                    swing_pct,
                    steps,
                } => {
                    engine.apply_command(RtCommand::SetPatternLength {
                        rack,
                        track,
                        length_steps,
                    });
                    engine.apply_command(RtCommand::SetPatternSwing {
                        rack,
                        track,
                        swing_pct,
                    });
                    for (s_idx, &event) in steps.iter().enumerate() {
                        engine.apply_command(RtCommand::SetStepEvent {
                            rack,
                            track,
                            step: StepIdx::clamped(s_idx as u8),
                            event,
                        });
                    }
                    self.retire(RetiredControlPayload::TrackSteps(steps));
                }
                AudioControlMsg::SyncArrangerSections { sections } => {
                    engine.sync_arranger_sections(&sections);
                    self.retire(RetiredControlPayload::ArrangerSections(sections));
                }
            }
        }
    }
}

// ============================================================================
// Full `ModelAudioBridge` (Syncing ALL Model / UI Edits -> Core 3 `AudioEngine`)
// ============================================================================

#[derive(Clone, PartialEq)]
struct TrackSyncCache {
    mute: bool,
    solo: bool,
    volume: f32,
    pan: f32,
    send_a: f32,
    send_b: f32,
    choke_group: u8,
    output_route: ModelOutputRoute,
    pattern_length: u8,
    swing_pct: u8,
    reverse: bool,
    loop_start: usize,
    loop_end: usize,
    stretch_mode: ModelStretchMode,
    stretch_ratio: f32,
    sidechain_source: Option<(u8, u8)>,
    sampler_sinc16: bool,
    adsr: AdsrConfig,
    lfo: LfoConfig,
    mod_matrix: [ModMatrixSlot; MOD_MATRIX_SLOT_COUNT],
    fx_slots: [FxSlotState; TRACK_FX_SLOT_COUNT],
    pattern_hash: u64,
}

struct ModelAudioBridge {
    playing: bool,
    bpm_x100: u16,
    focused_rack: RackId,
    selected_track: TrackId,
    focused_fx_target: CoreFxSlotTarget,
    knobs: [i32; 6],
    knob_sends: Option<(RackId, TrackId, f32, f32)>,
    rack_mutes: [bool; RACK_COUNT],
    rack_solos: [bool; RACK_COUNT],
    rack_vols: [f32; RACK_COUNT],
    rack_active_pattern: [u8; RACK_COUNT],
    rack_queued_pattern: [Option<u8>; RACK_COUNT],
    rack_fx: [[FxSlotState; RACK_FX_SLOT_COUNT]; RACK_COUNT],
    tracks: Box<[[TrackSyncCache; TRACK_COUNT]; RACK_COUNT]>,
    send_a_fx: [FxSlotState; SEND_FX_SLOT_COUNT],
    send_b_fx: [FxSlotState; SEND_FX_SLOT_COUNT],
    master_fx: [FxSlotState; MASTER_FX_SLOT_COUNT],
    send_a_vol: u8,
    send_b_vol: u8,
    master_vol_u8: u8,
    send_a_ret: f32,
    send_b_ret: f32,
    master_vol: f32,
    send_a_post: bool,
    send_b_post: bool,
    p6_owner: ModelProphet6Owner,
    p6_bypass: bool,
    p6_cutoff: f32,
    p6_drive: f32,
    xy_fx: sp16_model::XyFxParams,
    scale_chord: ScaleChordConfig,
    arranger_playing: bool,
    arranger_section_count: usize,
    arranger_active_section: usize,
    arranger_hash: u64,
    touch_strip_position: f32,
    wave_recording: bool,
    wave_resample_armed: bool,
    analog_limiter: bool,
    midi_pass: bool,
    arm_mute_armed: bool,
    staged_rack_mask: u16,
    staged_track_masks: [u16; RACK_COUNT],
}

fn hash_track_pattern(pat: &sp16_model::TrackPatternData) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    let mix = |h: &mut u64, b: u8| {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0000_0100_0000_01B3);
    };
    mix(&mut h, pat.length);
    match pat.swing_pct {
        Some(sw) => {
            mix(&mut h, 1);
            mix(&mut h, sw);
        }
        None => {
            mix(&mut h, 0);
            mix(&mut h, 0);
        }
    }
    for &enabled in &pat.motion_enabled {
        mix(&mut h, u8::from(enabled));
    }
    for step in &pat.steps {
        mix(&mut h, u8::from(step.active));
        mix(&mut h, step.kind.as_u8());
        mix(&mut h, step.velocity);
        mix(&mut h, step.probability);
        mix(&mut h, step.micro_offset as u8);
        mix(&mut h, step.ratchet);
        mix(&mut h, step.pitch as u8);
        mix(&mut h, (step.gate_ticks & 0xFF) as u8);
        mix(&mut h, (step.gate_ticks >> 8) as u8);
        let (ck, cn, cd) = step.condition.to_code();
        mix(&mut h, ck);
        mix(&mut h, cn);
        mix(&mut h, cd);
        for p in &step.p_locks {
            if let Some(v) = *p {
                for b in v.to_bits().to_le_bytes() {
                    mix(&mut h, b);
                }
            } else {
                mix(&mut h, 0xFF);
            }
        }
    }
    for lane in &pat.motion_lanes {
        for &v in lane {
            mix(&mut h, v);
        }
    }
    h
}

fn hash_arranger(arr: &sp16_model::ArrangerState) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x0000_0100_0000_01B3);
    };
    mix(&mut h, arr.sections.len() as u64);
    for s in &arr.sections {
        mix(&mut h, u64::from(s.bars));
        mix(&mut h, u64::from(s.rack_mask));
        mix(&mut h, u64::from(s.tempo_override_x100.unwrap_or(0)));
        for &p in &s.rack_patterns {
            mix(&mut h, u64::from(p));
        }
    }
    h
}

/// Pushes a complete initial sync of `AppModel` mix/routing/DSP/FX/patterns into `AudioEngine`.
fn sync_full_model_to_engine(model: &AppModel, engine: &mut AudioEngine) {
    engine.apply_command(RtCommand::SetBpmX100(u32::from(model.bpm_x100())));
    if model.is_playing() {
        engine.apply_command(RtCommand::Play);
    }
    engine.apply_command(RtCommand::SetFocusedRack(model.focus().focused_rack));
    engine.apply_command(RtCommand::SetFocusedFxTarget(
        model.focus().selected_fx_slot,
    ));
    engine.apply_command(RtCommand::SetMasterGain {
        gain: sp16_model::bus_vol_u8_to_linear(model.master_vol()),
    });
    engine.apply_command(RtCommand::SetSendReturnGain {
        bus: SendBusId::from_const(0),
        gain: sp16_model::bus_vol_u8_to_linear(model.send_a_vol()),
    });
    engine.apply_command(RtCommand::SetSendReturnGain {
        bus: SendBusId::from_const(1),
        gain: sp16_model::bus_vol_u8_to_linear(model.send_b_vol()),
    });
    engine.apply_command(RtCommand::SetSendPrePost {
        send_a_post: model.send_a_post(),
        send_b_post: model.send_b_post(),
    });

    let sc = model.scale_chord();
    engine.apply_command(RtCommand::SetScale {
        kind: convert_scale_kind(sc.scale),
        root: sc.root_note,
        octave_shift: sc.octave.saturating_sub(3),
        chord: convert_chord_type(sc.chord_mode),
        inversion: 0,
    });

    engine.apply_command(RtCommand::SetXyFx(*model.xy_fx()));

    for (r_idx, rack) in model.racks().iter().enumerate() {
        let r = RackId::clamped(r_idx as u8);
        engine.apply_command(RtCommand::SetRackGain {
            rack: r,
            gain: rack.volume,
        });
        engine.apply_command(RtCommand::SetRackMute {
            rack: r,
            muted: rack.mute,
        });
        engine.apply_command(RtCommand::SetRackSolo {
            rack: r,
            solo: rack.solo,
        });

        for (s_idx, fx) in rack.fx_slots.iter().enumerate() {
            if let Some(desc) = fx.descriptor {
                let target = CoreFxSlotTarget::RackBus {
                    rack: r,
                    slot: FxSlotId::clamped(s_idx as u8),
                };
                apply_fx_slot_direct(engine, target, desc, fx);
            }
        }

        for (t_idx, trk) in rack.tracks.iter().enumerate() {
            let t = TrackId::clamped(t_idx as u8);
            engine.apply_command(RtCommand::SetTrackGain {
                rack: r,
                track: t,
                gain: trk.volume,
            });
            engine.apply_command(RtCommand::SetTrackPan {
                rack: r,
                track: t,
                pan: trk.pan,
            });
            engine.apply_command(RtCommand::SetTrackSends {
                rack: r,
                track: t,
                send_a: trk.send_a,
                send_b: trk.send_b,
            });
            engine.apply_command(RtCommand::SetTrackMute {
                rack: r,
                track: t,
                muted: trk.mute,
            });
            engine.apply_command(RtCommand::SetTrackSolo {
                rack: r,
                track: t,
                solo: trk.solo,
            });
            engine.apply_command(RtCommand::SetTrackChokeGroup {
                rack: r,
                track: t,
                group: trk.choke_group,
            });
            engine.apply_command(RtCommand::SetTrackOutputRoute {
                rack: r,
                track: t,
                route: convert_output_route(trk.output_route),
            });
            engine.apply_command(RtCommand::SetTrackEnv {
                rack: r,
                track: t,
                params: convert_adsr(trk.adsr),
            });
            let init_pb_mode = if trk.reverse {
                PlaybackMode::Reverse
            } else if trk.loop_end > trk.loop_start {
                PlaybackMode::Loop
            } else {
                PlaybackMode::OneShot
            };
            engine.apply_command(RtCommand::SetTrackPlaybackMode {
                rack: r,
                track: t,
                mode: init_pb_mode,
            });
            let init_region = if trk.loop_end > trk.loop_start {
                SliceRegion {
                    start_frame: trk.loop_start,
                    end_frame: trk.loop_end,
                    loop_start: trk.loop_start,
                }
            } else {
                SliceRegion::FULL
            };
            engine.apply_command(RtCommand::SetTrackRegion {
                rack: r,
                track: t,
                region: init_region,
            });
            engine.apply_command(RtCommand::SetTrackStretch {
                rack: r,
                track: t,
                mode: convert_stretch_mode(trk.stretch_mode),
                ratio: trk.stretch_ratio,
            });
            engine.apply_command(RtCommand::SetTrackSamplerQuality {
                rack: r,
                track: t,
                quality: if trk.sampler_sinc16 {
                    SamplerQuality::Sinc16
                } else {
                    SamplerQuality::Hermite4
                },
            });
            if let Some((src_rack, src_track)) = trk.sidechain_source {
                engine.apply_command(RtCommand::ConnectSidechain {
                    src: SidechainNode::Track {
                        rack: RackId::clamped(src_rack),
                        track: TrackId::clamped(src_track),
                    },
                    dst: SidechainNode::Track { rack: r, track: t },
                });
            }
            engine.apply_command(RtCommand::SetTrackLfo {
                rack: r,
                track: t,
                lfo_index: 0,
                shape: convert_lfo_shape(trk.lfo.shape),
                mode: convert_lfo_mode(trk.lfo.mode),
                rate_hz: trk.lfo.rate_hz,
                tempo_sync: trk.lfo.sync,
                beats_per_cycle: sync_div_to_beats(trk.lfo.sync_div),
            });
            if let Some(dest) = convert_mod_dest(trk.lfo.dest) {
                if trk.lfo.depth.abs() > 1e-4 {
                    engine.apply_command(RtCommand::SetModSlot {
                        rack: r,
                        track: t,
                        slot_idx: LFO_DEDICATED_MOD_SLOT,
                        source: DspModSource::Lfo1,
                        dest,
                        depth: trk.lfo.depth,
                        enabled: true,
                    });
                } else {
                    engine.apply_command(RtCommand::ClearModSlot {
                        rack: r,
                        track: t,
                        slot_idx: LFO_DEDICATED_MOD_SLOT,
                    });
                }
            } else {
                engine.apply_command(RtCommand::ClearModSlot {
                    rack: r,
                    track: t,
                    slot_idx: LFO_DEDICATED_MOD_SLOT,
                });
            }
            for (slot_i, m) in trk.mod_matrix.iter().enumerate() {
                if m.enabled {
                    if let Some(dest) = convert_mod_dest(m.dest) {
                        engine.apply_command(RtCommand::SetModSlot {
                            rack: r,
                            track: t,
                            slot_idx: slot_i as u8,
                            source: convert_mod_source(m.source),
                            dest,
                            depth: m.amount,
                            enabled: true,
                        });
                    }
                }
            }
            for (s_idx, fx) in trk.fx_slots.iter().enumerate() {
                if let Some(desc) = fx.descriptor {
                    let target = CoreFxSlotTarget::Track {
                        rack: r,
                        track: t,
                        slot: FxSlotId::clamped(s_idx as u8),
                    };
                    apply_fx_slot_direct(engine, target, desc, fx);
                }
            }
            let pat_or_default = trk.pattern_or_default(rack.active_pattern);
            let eff_swing = pat_or_default
                .swing_pct
                .unwrap_or_else(|| model.swing_pct());
            engine.apply_command(RtCommand::SetPatternSwing {
                rack: r,
                track: t,
                swing_pct: eff_swing,
            });
            if let Some(pat) = trk.pattern(rack.active_pattern) {
                engine.apply_command(RtCommand::SetPatternLength {
                    rack: r,
                    track: t,
                    length_steps: trk.pattern_length,
                });
                for (s_idx, step) in pat.steps.iter().enumerate() {
                    if !step.is_default_empty() {
                        engine.apply_command(RtCommand::SetStepEvent {
                            rack: r,
                            track: t,
                            step: StepIdx::clamped(s_idx as u8),
                            event: convert_step_data(step),
                        });
                    }
                }
            }
        }
    }

    let gb = model.global_buses();
    for (s_idx, fx) in gb.send_a_fx.iter().enumerate() {
        if let Some(desc) = fx.descriptor {
            apply_fx_slot_direct(
                engine,
                CoreFxSlotTarget::SendBus {
                    bus: SendBusId::from_const(0),
                    slot: FxSlotId::clamped(s_idx as u8),
                },
                desc,
                fx,
            );
        }
    }
    for (s_idx, fx) in gb.send_b_fx.iter().enumerate() {
        if let Some(desc) = fx.descriptor {
            apply_fx_slot_direct(
                engine,
                CoreFxSlotTarget::SendBus {
                    bus: SendBusId::from_const(1),
                    slot: FxSlotId::clamped(s_idx as u8),
                },
                desc,
                fx,
            );
        }
    }
    for (s_idx, fx) in gb.master_fx.iter().enumerate() {
        if let Some(desc) = fx.descriptor {
            apply_fx_slot_direct(
                engine,
                CoreFxSlotTarget::Master {
                    slot: FxSlotId::clamped(s_idx as u8),
                },
                desc,
                fx,
            );
        }
    }

    let arr = model.arranger();
    let rt_sections: Vec<ArrangerRtSection> = arr
        .sections
        .iter()
        .map(|s| {
            ArrangerRtSection::with_config(
                s.bars,
                1,
                s.rack_mask,
                s.rack_patterns,
                s.tempo_override_x100.map(|v| v.min(30_000) as u16),
            )
        })
        .collect();
    engine.sync_arranger_sections(&rt_sections);
    if arr.playing_song {
        let start_idx = arr.active_section.min(u8::MAX as usize) as u8;
        engine.apply_command(RtCommand::StartSongFromSection(start_idx));
    } else {
        engine.apply_command(RtCommand::StopSong);
    }

    let p6 = model.prophet6();
    if p6.owner != ModelProphet6Owner::None {
        engine.apply_command(RtCommand::ClaimProphet6(convert_prophet6_owner(p6.owner)));
    }
    engine.apply_command(RtCommand::SetProphet6Bypass(p6.bypassed));
    engine.apply_command(RtCommand::SetProphet6Drive(p6.drive));
}

fn apply_fx_slot_direct(
    engine: &mut AudioEngine,
    target: CoreFxSlotTarget,
    desc: FxDescriptorId,
    fx: &FxSlotState,
) {
    match map_fx_descriptor(desc) {
        Some(MappedFxKind::Stock(kind)) => {
            engine.apply_command(RtCommand::AssignFx { target, kind });
            engine.apply_command(RtCommand::SetFxParams {
                target,
                params: FxParams::normalized(fx.params),
            });
            engine.apply_command(RtCommand::SetFxBypass {
                target,
                bypassed: fx.bypassed,
            });
        }
        Some(MappedFxKind::Studio(kind)) => {
            engine.apply_command(RtCommand::AssignStudioFx { target, kind });
            engine.apply_command(RtCommand::SetFxParams {
                target,
                params: FxParams::normalized(fx.params),
            });
            engine.apply_command(RtCommand::SetFxBypass {
                target,
                bypassed: fx.bypassed,
            });
        }
        Some(MappedFxKind::Plugin(_)) | None => return,
    }
    engine.apply_command(RtCommand::SetFxTempoSync {
        target,
        enabled: fx.tempo_sync,
        division: TempoDivision::default(),
    });
    engine.apply_command(RtCommand::SetFxDelayMode {
        target,
        mode: if fx.tape_mode {
            DelayMode::Tape
        } else {
            DelayMode::Digital
        },
    });
}

impl ModelAudioBridge {
    fn from_model(model: &AppModel) -> Self {
        let mut rack_mutes = [false; RACK_COUNT];
        let mut rack_solos = [false; RACK_COUNT];
        let mut rack_vols = [1.0f32; RACK_COUNT];
        let mut rack_active_pattern = [0u8; RACK_COUNT];
        let mut rack_queued_pattern = [None; RACK_COUNT];
        let mut rack_fx = [[FxSlotState::empty(); RACK_FX_SLOT_COUNT]; RACK_COUNT];

        let tracks = Box::new(core::array::from_fn(|r| {
            let rack = &model.racks()[r];
            core::array::from_fn(|t| {
                let trk = &rack.tracks[t];
                let pat_for_swing = trk.pattern_or_default(rack.active_pattern);
                TrackSyncCache {
                    mute: trk.mute,
                    solo: trk.solo,
                    volume: trk.volume,
                    pan: trk.pan,
                    send_a: trk.send_a,
                    send_b: trk.send_b,
                    choke_group: trk.choke_group,
                    output_route: trk.output_route,
                    pattern_length: trk.pattern_length,
                    swing_pct: pat_for_swing.swing_pct.unwrap_or_else(|| model.swing_pct()),
                    reverse: trk.reverse,
                    loop_start: trk.loop_start,
                    loop_end: trk.loop_end,
                    stretch_mode: trk.stretch_mode,
                    stretch_ratio: trk.stretch_ratio,
                    sidechain_source: trk.sidechain_source,
                    sampler_sinc16: trk.sampler_sinc16,
                    adsr: trk.adsr,
                    lfo: trk.lfo,
                    mod_matrix: trk.mod_matrix,
                    fx_slots: trk.fx_slots,
                    pattern_hash: hash_track_pattern(trk.pattern_or_default(rack.active_pattern)),
                }
            })
        }));

        for (r, rack) in model.racks().iter().enumerate() {
            rack_mutes[r] = rack.mute;
            rack_solos[r] = rack.solo;
            rack_vols[r] = rack.volume;
            rack_active_pattern[r] = rack.active_pattern;
            rack_queued_pattern[r] = rack.queued_pattern;
            rack_fx[r] = rack.fx_slots;
        }

        let knobs = core::array::from_fn(|i| model.knobs()[i].value);
        let gb = model.global_buses();
        let arr = model.arranger();
        let latch = model.arm_mute_latch();

        Self {
            playing: model.is_playing(),
            bpm_x100: model.bpm_x100(),
            focused_rack: model.focus().focused_rack,
            selected_track: model.focus().selected_track,
            focused_fx_target: model.focus().selected_fx_slot,
            knobs,
            knob_sends: None,
            rack_mutes,
            rack_solos,
            rack_vols,
            rack_active_pattern,
            rack_queued_pattern,
            rack_fx,
            tracks,
            send_a_fx: gb.send_a_fx,
            send_b_fx: gb.send_b_fx,
            master_fx: gb.master_fx,
            send_a_vol: model.send_a_vol(),
            send_b_vol: model.send_b_vol(),
            master_vol_u8: model.master_vol(),
            send_a_ret: gb.send_a_return,
            send_b_ret: gb.send_b_return,
            master_vol: gb.master_volume,
            send_a_post: model.send_a_post(),
            send_b_post: model.send_b_post(),
            p6_owner: model.prophet6().owner,
            p6_bypass: model.prophet6().bypassed,
            p6_cutoff: model.prophet6().cutoff,
            p6_drive: model.prophet6().drive,
            xy_fx: *model.xy_fx(),
            scale_chord: *model.scale_chord(),
            arranger_playing: arr.playing_song,
            arranger_section_count: arr.sections.len(),
            arranger_active_section: arr.active_section,
            arranger_hash: hash_arranger(arr),
            touch_strip_position: model.touch_strip().position,
            wave_recording: model.wave_edit().recording,
            wave_resample_armed: model.wave_edit().resample_armed,
            analog_limiter: model.config().analog_limiter,
            midi_pass: model.config().midi_pass,
            arm_mute_armed: latch.armed,
            staged_rack_mask: latch.staged_rack_toggle_mask,
            staged_track_masks: latch.staged_track_toggle_masks,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_diff(
        &mut self,
        model: &AppModel,
        cmd_ring: &RtRing<RtCommand, 256>,
        ctrl_chan: &AudioControlChannel,
        clap_registry: &BTreeMap<FxDescriptorId, DiscoveredClapPlugin>,
        shared_dac_target: &AtomicU32,
        headless: bool,
    ) {
        // 1. Transport, BPM, Focus & Focused FX target (drives live `FxVisualSnapshot`!).
        if model.is_playing() != self.playing {
            self.playing = model.is_playing();
            let _ = cmd_ring.try_push(if self.playing {
                RtCommand::Play
            } else {
                RtCommand::Stop
            });
        }
        if model.bpm_x100() != self.bpm_x100 {
            self.bpm_x100 = model.bpm_x100();
            let _ = cmd_ring.try_push(RtCommand::SetBpmX100(u32::from(self.bpm_x100)));
        }
        if model.focus().focused_rack != self.focused_rack {
            self.focused_rack = model.focus().focused_rack;
            let _ = cmd_ring.try_push(RtCommand::SetFocusedRack(self.focused_rack));
        }
        self.selected_track = model.focus().selected_track;
        if model.focus().selected_fx_slot != self.focused_fx_target {
            self.focused_fx_target = model.focus().selected_fx_slot;
            let _ = cmd_ring.try_push(RtCommand::SetFocusedFxTarget(self.focused_fx_target));
        }

        // 2. Dynamic K1..K6 rotary knobs matching `DEFAULT_HOME_KNOBS`:
        //    K1 = RACK VOL (0..=127), K2 = PAN (-64..=64), K3 = SEND A (0..=127),
        //    K4 = SEND B (0..=127), K5 = CUTOFF (0..=127), K6 = SWING (handled by seq).
        let lp_mode = TrackAudioConfig::with_default_slot(0).filter_mode;
        let focused_rack_idx = self.focused_rack.index();
        let selected_track_idx = self.selected_track.index();
        let mut knob_drove_rack_vol = false;
        let mut knob_drove_pan = false;
        let mut knob_drove_send_a = false;
        let mut knob_drove_send_b = false;
        let mut eff_send_a = self.tracks[focused_rack_idx][selected_track_idx].send_a;
        let mut eff_send_b = self.tracks[focused_rack_idx][selected_track_idx].send_b;
        if let Some((kr, kt, ka, kb)) = self.knob_sends {
            if kr == self.focused_rack && kt == self.selected_track {
                eff_send_a = ka;
                eff_send_b = kb;
            }
        }
        for col in 0..6usize {
            let cur = model.knobs()[col].value;
            if cur != self.knobs[col] {
                self.knobs[col] = cur;
                match col {
                    0 => {
                        let gain = (cur.clamp(0, 127) as f32 / 100.0).clamp(0.0, 1.5);
                        knob_drove_rack_vol = true;
                        let _ = cmd_ring.try_push(RtCommand::SetRackGain {
                            rack: self.focused_rack,
                            gain,
                        });
                    }
                    1 => {
                        let pan = (cur.clamp(-64, 64) as f32 / 64.0).clamp(-1.0, 1.0);
                        knob_drove_pan = true;
                        let _ = cmd_ring.try_push(RtCommand::SetTrackPan {
                            rack: self.focused_rack,
                            track: self.selected_track,
                            pan,
                        });
                    }
                    2 => {
                        let send_a = (cur.clamp(0, 127) as f32 / 127.0).clamp(0.0, 1.0);
                        eff_send_a = send_a;
                        knob_drove_send_a = true;
                        self.knob_sends = Some((
                            self.focused_rack,
                            self.selected_track,
                            eff_send_a,
                            eff_send_b,
                        ));
                        let _ = cmd_ring.try_push(RtCommand::SetTrackSends {
                            rack: self.focused_rack,
                            track: self.selected_track,
                            send_a: eff_send_a,
                            send_b: eff_send_b,
                        });
                    }
                    3 => {
                        let send_b = (cur.clamp(0, 127) as f32 / 127.0).clamp(0.0, 1.0);
                        eff_send_b = send_b;
                        knob_drove_send_b = true;
                        self.knob_sends = Some((
                            self.focused_rack,
                            self.selected_track,
                            eff_send_a,
                            eff_send_b,
                        ));
                        let _ = cmd_ring.try_push(RtCommand::SetTrackSends {
                            rack: self.focused_rack,
                            track: self.selected_track,
                            send_a: eff_send_a,
                            send_b: eff_send_b,
                        });
                    }
                    4 => {
                        let norm = (cur.clamp(0, 127) as f32) / 127.0;
                        let cutoff_hz = 60.0 * (20_000.0f32 / 60.0).powf(norm);
                        let _ = cmd_ring.try_push(RtCommand::SetTrackFilter {
                            rack: self.focused_rack,
                            track: self.selected_track,
                            mode: lp_mode,
                            cutoff_hz,
                            resonance: 0.18,
                        });
                    }
                    _ => {}
                }
            }
        }

        // 3. Global buses (Master / Send A / Send B + Bus FX slots).
        let gb = model.global_buses();
        let cur_master_vol = model.master_vol();
        if cur_master_vol != self.master_vol_u8 || (gb.master_volume - self.master_vol).abs() > 1e-4
        {
            let gain = if cur_master_vol != self.master_vol_u8 {
                sp16_model::bus_vol_u8_to_linear(cur_master_vol)
            } else {
                gb.master_volume
            };
            self.master_vol_u8 = cur_master_vol;
            self.master_vol = gain;
            let _ = cmd_ring.try_push(RtCommand::SetMasterGain { gain });
        }
        let cur_send_a_vol = model.send_a_vol();
        if cur_send_a_vol != self.send_a_vol || (gb.send_a_return - self.send_a_ret).abs() > 1e-4 {
            let gain = if cur_send_a_vol != self.send_a_vol {
                sp16_model::bus_vol_u8_to_linear(cur_send_a_vol)
            } else {
                gb.send_a_return
            };
            self.send_a_vol = cur_send_a_vol;
            self.send_a_ret = gain;
            let _ = cmd_ring.try_push(RtCommand::SetSendReturnGain {
                bus: SendBusId::from_const(0),
                gain,
            });
        }
        let cur_send_b_vol = model.send_b_vol();
        if cur_send_b_vol != self.send_b_vol || (gb.send_b_return - self.send_b_ret).abs() > 1e-4 {
            let gain = if cur_send_b_vol != self.send_b_vol {
                sp16_model::bus_vol_u8_to_linear(cur_send_b_vol)
            } else {
                gb.send_b_return
            };
            self.send_b_vol = cur_send_b_vol;
            self.send_b_ret = gain;
            let _ = cmd_ring.try_push(RtCommand::SetSendReturnGain {
                bus: SendBusId::from_const(1),
                gain,
            });
        }
        let cur_send_a_post = model.send_a_post();
        let cur_send_b_post = model.send_b_post();
        if cur_send_a_post != self.send_a_post || cur_send_b_post != self.send_b_post {
            self.send_a_post = cur_send_a_post;
            self.send_b_post = cur_send_b_post;
            let _ = cmd_ring.try_push(RtCommand::SetSendPrePost {
                send_a_post: cur_send_a_post,
                send_b_post: cur_send_b_post,
            });
        }
        for s_idx in 0..SEND_FX_SLOT_COUNT {
            sync_fx_slot_diff(
                CoreFxSlotTarget::SendBus {
                    bus: SendBusId::from_const(0),
                    slot: FxSlotId::clamped(s_idx as u8),
                },
                &mut self.send_a_fx[s_idx],
                &gb.send_a_fx[s_idx],
                cmd_ring,
                ctrl_chan,
                clap_registry,
            );
            sync_fx_slot_diff(
                CoreFxSlotTarget::SendBus {
                    bus: SendBusId::from_const(1),
                    slot: FxSlotId::clamped(s_idx as u8),
                },
                &mut self.send_b_fx[s_idx],
                &gb.send_b_fx[s_idx],
                cmd_ring,
                ctrl_chan,
                clap_registry,
            );
        }
        for s_idx in 0..MASTER_FX_SLOT_COUNT {
            sync_fx_slot_diff(
                CoreFxSlotTarget::Master {
                    slot: FxSlotId::clamped(s_idx as u8),
                },
                &mut self.master_fx[s_idx],
                &gb.master_fx[s_idx],
                cmd_ring,
                ctrl_chan,
                clap_registry,
            );
        }

        // 4. Scale / Chord engine config.
        let cur_scale = *model.scale_chord();
        if cur_scale != self.scale_chord {
            self.scale_chord = cur_scale;
            let _ = cmd_ring.try_push(RtCommand::SetScale {
                kind: convert_scale_kind(cur_scale.scale),
                root: cur_scale.root_note,
                octave_shift: cur_scale.octave.saturating_sub(3),
                chord: convert_chord_type(cur_scale.chord_mode),
                inversion: 0,
            });
        }

        // 5. Arm Mute Latch staging -> Core 3 RT (quantized bar-boundary atomic mute commits).
        let latch = model.arm_mute_latch();
        if latch.armed != self.arm_mute_armed {
            self.arm_mute_armed = latch.armed;
            let _ = cmd_ring.try_push(RtCommand::ArmMuteLatch { armed: latch.armed });
        }
        if latch.armed {
            let rack_diff = latch.staged_rack_toggle_mask ^ self.staged_rack_mask;
            if rack_diff != 0 {
                self.staged_rack_mask = latch.staged_rack_toggle_mask;
                for r_idx in 0..RACK_COUNT {
                    if (rack_diff & (1u16 << r_idx)) != 0 {
                        if let Some(rack) = RackId::new(r_idx as u8) {
                            let _ = cmd_ring.try_push(RtCommand::StageRackMute { rack });
                        }
                    }
                }
            }
            for r_idx in 0..RACK_COUNT {
                let diff = latch.staged_track_toggle_masks[r_idx] ^ self.staged_track_masks[r_idx];
                if diff == 0 {
                    continue;
                }
                self.staged_track_masks[r_idx] = latch.staged_track_toggle_masks[r_idx];
                if let Some(rack) = RackId::new(r_idx as u8) {
                    for t_idx in 0..TRACK_COUNT {
                        if (diff & (1u16 << t_idx)) != 0 {
                            if let Some(track) = TrackId::new(t_idx as u8) {
                                let _ =
                                    cmd_ring.try_push(RtCommand::StageTrackMute { rack, track });
                            }
                        }
                    }
                }
            }
        } else {
            self.staged_rack_mask = 0;
            self.staged_track_masks = [0; RACK_COUNT];
        }

        // 6. All 16 Racks + 256 Tracks (mix, sends, routes, ADSR, LFO, ModMatrix, FX, Stretch, Patterns).
        let launch_scope = match model.pattern_launch_scope() {
            ModelLaunchScope::All => SeqLaunchScope::All,
            ModelLaunchScope::Rack => SeqLaunchScope::Rack(self.focused_rack),
            ModelLaunchScope::Track => {
                SeqLaunchScope::Track(self.focused_rack, self.selected_track)
            }
        };

        for (r_idx, rack) in model.racks().iter().enumerate() {
            let r = RackId::clamped(r_idx as u8);
            if rack.mute != self.rack_mutes[r_idx] {
                self.rack_mutes[r_idx] = rack.mute;
                let _ = cmd_ring.try_push(RtCommand::SetRackMute {
                    rack: r,
                    muted: rack.mute,
                });
            }
            if rack.solo != self.rack_solos[r_idx] {
                self.rack_solos[r_idx] = rack.solo;
                let _ = cmd_ring.try_push(RtCommand::SetRackSolo {
                    rack: r,
                    solo: rack.solo,
                });
            }
            if !(knob_drove_rack_vol && r_idx == focused_rack_idx)
                && (rack.volume - self.rack_vols[r_idx]).abs() > 1e-4
            {
                self.rack_vols[r_idx] = rack.volume;
                let _ = cmd_ring.try_push(RtCommand::SetRackGain {
                    rack: r,
                    gain: rack.volume,
                });
            }
            if rack.queued_pattern != self.rack_queued_pattern[r_idx] {
                self.rack_queued_pattern[r_idx] = rack.queued_pattern;
                if let Some(pat) = rack.queued_pattern {
                    let _ = cmd_ring.try_push(RtCommand::QueuePatternLaunch {
                        scope: launch_scope,
                        pattern: PatternId::clamped(pat),
                        quantize: LaunchQuantize::Bar,
                    });
                }
            }
            let pattern_switched = rack.active_pattern != self.rack_active_pattern[r_idx];
            if pattern_switched {
                self.rack_active_pattern[r_idx] = rack.active_pattern;
            }

            for s_idx in 0..RACK_FX_SLOT_COUNT {
                sync_fx_slot_diff(
                    CoreFxSlotTarget::RackBus {
                        rack: r,
                        slot: FxSlotId::clamped(s_idx as u8),
                    },
                    &mut self.rack_fx[r_idx][s_idx],
                    &rack.fx_slots[s_idx],
                    cmd_ring,
                    ctrl_chan,
                    clap_registry,
                );
            }

            for (t_idx, trk) in rack.tracks.iter().enumerate() {
                let t = TrackId::clamped(t_idx as u8);
                let cache = &mut self.tracks[r_idx][t_idx];

                if trk.mute != cache.mute {
                    cache.mute = trk.mute;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackMute {
                        rack: r,
                        track: t,
                        muted: trk.mute,
                    });
                }
                if trk.solo != cache.solo {
                    cache.solo = trk.solo;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackSolo {
                        rack: r,
                        track: t,
                        solo: trk.solo,
                    });
                }
                if (trk.volume - cache.volume).abs() > 1e-4 {
                    cache.volume = trk.volume;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackGain {
                        rack: r,
                        track: t,
                        gain: trk.volume,
                    });
                }
                let knob_focused_track = r_idx == focused_rack_idx && t_idx == selected_track_idx;
                if !(knob_drove_pan && knob_focused_track) && (trk.pan - cache.pan).abs() > 1e-4 {
                    cache.pan = trk.pan;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackPan {
                        rack: r,
                        track: t,
                        pan: trk.pan,
                    });
                }
                if !((knob_drove_send_a || knob_drove_send_b) && knob_focused_track)
                    && ((trk.send_a - cache.send_a).abs() > 1e-4
                        || (trk.send_b - cache.send_b).abs() > 1e-4)
                {
                    cache.send_a = trk.send_a;
                    cache.send_b = trk.send_b;
                    if let Some((kr, kt, _, _)) = self.knob_sends {
                        if kr == r && kt == t {
                            self.knob_sends = None;
                        }
                    }
                    let _ = cmd_ring.try_push(RtCommand::SetTrackSends {
                        rack: r,
                        track: t,
                        send_a: trk.send_a,
                        send_b: trk.send_b,
                    });
                }
                if trk.choke_group != cache.choke_group {
                    cache.choke_group = trk.choke_group;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackChokeGroup {
                        rack: r,
                        track: t,
                        group: trk.choke_group,
                    });
                }
                if trk.output_route != cache.output_route {
                    cache.output_route = trk.output_route;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackOutputRoute {
                        rack: r,
                        track: t,
                        route: convert_output_route(trk.output_route),
                    });
                }
                if trk.pattern_length != cache.pattern_length {
                    cache.pattern_length = trk.pattern_length;
                    let _ = cmd_ring.try_push(RtCommand::SetPatternLength {
                        rack: r,
                        track: t,
                        length_steps: trk.pattern_length,
                    });
                }
                if trk.reverse != cache.reverse
                    || trk.loop_start != cache.loop_start
                    || trk.loop_end != cache.loop_end
                {
                    cache.reverse = trk.reverse;
                    cache.loop_start = trk.loop_start;
                    cache.loop_end = trk.loop_end;
                    let mode = if trk.reverse {
                        PlaybackMode::Reverse
                    } else if trk.loop_end > trk.loop_start {
                        PlaybackMode::Loop
                    } else {
                        PlaybackMode::OneShot
                    };
                    let _ = cmd_ring.try_push(RtCommand::SetTrackPlaybackMode {
                        rack: r,
                        track: t,
                        mode,
                    });
                    let region = if trk.loop_end > trk.loop_start {
                        SliceRegion {
                            start_frame: trk.loop_start,
                            end_frame: trk.loop_end,
                            loop_start: trk.loop_start,
                        }
                    } else {
                        SliceRegion::FULL
                    };
                    let _ = cmd_ring.try_push(RtCommand::SetTrackRegion {
                        rack: r,
                        track: t,
                        region,
                    });
                }
                if trk.stretch_mode != cache.stretch_mode
                    || (trk.stretch_ratio - cache.stretch_ratio).abs() > 1e-6
                {
                    cache.stretch_mode = trk.stretch_mode;
                    cache.stretch_ratio = trk.stretch_ratio;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackStretch {
                        rack: r,
                        track: t,
                        mode: convert_stretch_mode(trk.stretch_mode),
                        ratio: trk.stretch_ratio,
                    });
                }
                if trk.sidechain_source != cache.sidechain_source {
                    if let Some((src_rack, src_track)) = cache.sidechain_source {
                        let _ = cmd_ring.try_push(RtCommand::DisconnectSidechain {
                            src: SidechainNode::Track {
                                rack: RackId::clamped(src_rack),
                                track: TrackId::clamped(src_track),
                            },
                            dst: SidechainNode::Track { rack: r, track: t },
                        });
                    }
                    cache.sidechain_source = trk.sidechain_source;
                    if let Some((src_rack, src_track)) = trk.sidechain_source {
                        let _ = cmd_ring.try_push(RtCommand::ConnectSidechain {
                            src: SidechainNode::Track {
                                rack: RackId::clamped(src_rack),
                                track: TrackId::clamped(src_track),
                            },
                            dst: SidechainNode::Track { rack: r, track: t },
                        });
                    }
                }
                if trk.sampler_sinc16 != cache.sampler_sinc16 {
                    cache.sampler_sinc16 = trk.sampler_sinc16;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackSamplerQuality {
                        rack: r,
                        track: t,
                        quality: if trk.sampler_sinc16 {
                            SamplerQuality::Sinc16
                        } else {
                            SamplerQuality::Hermite4
                        },
                    });
                }
                if trk.adsr != cache.adsr {
                    cache.adsr = trk.adsr;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackEnv {
                        rack: r,
                        track: t,
                        params: convert_adsr(trk.adsr),
                    });
                }
                if trk.lfo != cache.lfo {
                    cache.lfo = trk.lfo;
                    let _ = cmd_ring.try_push(RtCommand::SetTrackLfo {
                        rack: r,
                        track: t,
                        lfo_index: 0,
                        shape: convert_lfo_shape(trk.lfo.shape),
                        mode: convert_lfo_mode(trk.lfo.mode),
                        rate_hz: trk.lfo.rate_hz,
                        tempo_sync: trk.lfo.sync,
                        beats_per_cycle: sync_div_to_beats(trk.lfo.sync_div),
                    });
                    if let Some(dest) = convert_mod_dest(trk.lfo.dest) {
                        if trk.lfo.depth.abs() > 1e-4 {
                            let _ = cmd_ring.try_push(RtCommand::SetModSlot {
                                rack: r,
                                track: t,
                                slot_idx: LFO_DEDICATED_MOD_SLOT,
                                source: DspModSource::Lfo1,
                                dest,
                                depth: trk.lfo.depth,
                                enabled: true,
                            });
                        } else {
                            let _ = cmd_ring.try_push(RtCommand::ClearModSlot {
                                rack: r,
                                track: t,
                                slot_idx: LFO_DEDICATED_MOD_SLOT,
                            });
                        }
                    } else {
                        let _ = cmd_ring.try_push(RtCommand::ClearModSlot {
                            rack: r,
                            track: t,
                            slot_idx: LFO_DEDICATED_MOD_SLOT,
                        });
                    }
                }
                for slot_i in 0..MOD_MATRIX_SLOT_COUNT {
                    if trk.mod_matrix[slot_i] != cache.mod_matrix[slot_i] {
                        cache.mod_matrix[slot_i] = trk.mod_matrix[slot_i];
                        let m = trk.mod_matrix[slot_i];
                        if m.enabled {
                            if let Some(dest) = convert_mod_dest(m.dest) {
                                let _ = cmd_ring.try_push(RtCommand::SetModSlot {
                                    rack: r,
                                    track: t,
                                    slot_idx: slot_i as u8,
                                    source: convert_mod_source(m.source),
                                    dest,
                                    depth: m.amount,
                                    enabled: true,
                                });
                            }
                        } else {
                            let _ = cmd_ring.try_push(RtCommand::ClearModSlot {
                                rack: r,
                                track: t,
                                slot_idx: slot_i as u8,
                            });
                        }
                    }
                }
                for s_idx in 0..TRACK_FX_SLOT_COUNT {
                    sync_fx_slot_diff(
                        CoreFxSlotTarget::Track {
                            rack: r,
                            track: t,
                            slot: FxSlotId::clamped(s_idx as u8),
                        },
                        &mut cache.fx_slots[s_idx],
                        &trk.fx_slots[s_idx],
                        cmd_ring,
                        ctrl_chan,
                        clap_registry,
                    );
                }

                // Sync 64-step pattern edits/p-locks/motion/swing length-losslessly via
                // `AudioControlChannel` so full-rack pattern switches / project loads NEVER
                // overflow the 256-slot `RtRing`!
                let pat = trk.pattern_or_default(rack.active_pattern);
                let eff_swing = pat.swing_pct.unwrap_or_else(|| model.swing_pct());
                if eff_swing != cache.swing_pct {
                    cache.swing_pct = eff_swing;
                    let _ = cmd_ring.try_push(RtCommand::SetPatternSwing {
                        rack: r,
                        track: t,
                        swing_pct: eff_swing,
                    });
                }
                let pat_h = hash_track_pattern(pat);
                if pattern_switched || pat_h != cache.pattern_hash {
                    cache.pattern_hash = pat_h;
                    let steps = Box::new(core::array::from_fn(|s_idx| {
                        convert_step_data(&pat.steps[s_idx])
                    }));
                    ctrl_chan.push(AudioControlMsg::SyncTrackPattern {
                        rack: r,
                        track: t,
                        length_steps: trk.pattern_length,
                        swing_pct: eff_swing,
                        steps,
                    });
                }
            }
        }

        // 6. Arranger sections & Song Playback.
        let arr = model.arranger();
        let arr_h = hash_arranger(arr);
        if arr.sections.len() != self.arranger_section_count || arr_h != self.arranger_hash {
            self.arranger_section_count = arr.sections.len();
            self.arranger_hash = arr_h;
            let rt_sections: Vec<ArrangerRtSection> = arr
                .sections
                .iter()
                .map(|s| {
                    ArrangerRtSection::with_config(
                        s.bars,
                        1,
                        s.rack_mask,
                        s.rack_patterns,
                        s.tempo_override_x100.map(|v| v.min(30_000) as u16),
                    )
                })
                .collect();
            ctrl_chan.push(AudioControlMsg::SyncArrangerSections {
                sections: rt_sections,
            });
        }
        if arr.playing_song != self.arranger_playing {
            self.arranger_playing = arr.playing_song;
            self.arranger_active_section = arr.active_section;
            if self.arranger_playing {
                let start_idx = arr.active_section.min(u8::MAX as usize) as u8;
                let _ = cmd_ring.try_push(RtCommand::StartSongFromSection(start_idx));
            } else {
                let _ = cmd_ring.try_push(RtCommand::StopSong);
            }
        } else if arr.playing_song && arr.active_section != self.arranger_active_section {
            self.arranger_active_section = arr.active_section;
            let start_idx = arr.active_section.min(u8::MAX as usize) as u8;
            let _ = cmd_ring.try_push(RtCommand::StartSongFromSection(start_idx));
        } else if arr.active_section != self.arranger_active_section {
            self.arranger_active_section = arr.active_section;
        }

        // 6b. UI Touch Strip ribbon -> mode-specific RT commands (and User1/User2 multi-target).
        let ts = model.touch_strip();
        if (ts.position - self.touch_strip_position).abs() > 1e-4 {
            self.touch_strip_position = ts.position;
            dispatch_ui_touch_strip(model, ts, cmd_ring);
        }

        // 7. LiveSampler rec/resample state from WaveEdit.
        let we = model.wave_edit();
        if we.resample_armed != self.wave_resample_armed {
            self.wave_resample_armed = we.resample_armed;
            let src = if we.resample_armed {
                LiveSamplerSource::MasterResample
            } else {
                LiveSamplerSource::LineIn
            };
            let _ = cmd_ring.try_push(RtCommand::SetLiveSamplerSource(src));
        }
        if we.recording != self.wave_recording {
            self.wave_recording = we.recording;
            let _ = cmd_ring.try_push(RtCommand::SetLiveRecArmed(we.recording));
            if we.recording {
                let _ = cmd_ring.try_push(RtCommand::StartLiveSamplerNow {
                    target_frames: None,
                });
            } else {
                let _ = cmd_ring.try_push(RtCommand::StopLiveSampler);
            }
        }

        // 8. Prophet-6 AFS owner, bypass & cutoff DAC7811 target.
        let p6 = model.prophet6();
        if p6.owner != self.p6_owner {
            self.p6_owner = p6.owner;
            if p6.owner == ModelProphet6Owner::None {
                let _ = cmd_ring.try_push(RtCommand::ReleaseProphet6);
            } else {
                let _ =
                    cmd_ring.try_push(RtCommand::ClaimProphet6(convert_prophet6_owner(p6.owner)));
            }
        }
        if p6.bypassed != self.p6_bypass {
            self.p6_bypass = p6.bypassed;
            let _ = cmd_ring.try_push(RtCommand::SetProphet6Bypass(p6.bypassed));
        }
        if (p6.cutoff - self.p6_cutoff).abs() > 1e-4 {
            self.p6_cutoff = p6.cutoff;
            let raw_10bit = (self.p6_cutoff.clamp(0.0, 1.0) * 1023.0).round() as u32;
            shared_dac_target.store(raw_10bit, Ordering::Relaxed);
        }
        if (p6.drive - self.p6_drive).abs() > 1e-4 {
            self.p6_drive = p6.drive;
            let _ = cmd_ring.try_push(RtCommand::SetProphet6Drive(p6.drive));
        }

        if *model.xy_fx() != self.xy_fx {
            self.xy_fx = *model.xy_fx();
            let _ = cmd_ring.try_push(RtCommand::SetXyFx(self.xy_fx));
        }

        // 9. Hardware GPIO_V2 output sync (`LMT_xOFF_ON` & `MIDI_PASS`).
        let cfg = model.config();
        if cfg.analog_limiter != self.analog_limiter {
            self.analog_limiter = cfg.analog_limiter;
            if !headless {
                let _ = hw_gpio_set_limiter(self.analog_limiter);
            }
        }
        if cfg.midi_pass != self.midi_pass {
            self.midi_pass = cfg.midi_pass;
            if !headless {
                let _ = hw_gpio_set_midi_pass(self.midi_pass);
            }
        }
    }
}

fn sync_fx_slot_diff(
    target: CoreFxSlotTarget,
    cached: &mut FxSlotState,
    current: &FxSlotState,
    cmd_ring: &RtRing<RtCommand, 256>,
    ctrl_chan: &AudioControlChannel,
    clap_registry: &BTreeMap<FxDescriptorId, DiscoveredClapPlugin>,
) {
    if cached == current {
        return;
    }
    let desc_changed = cached.descriptor != current.descriptor;
    let prev_was_plugin = cached.descriptor.is_some_and(FxDescriptorId::is_plugin);
    let tempo_sync_changed = cached.tempo_sync != current.tempo_sync;
    let tape_mode_changed = cached.tape_mode != current.tape_mode;
    *cached = *current;

    if desc_changed {
        if prev_was_plugin {
            ctrl_chan.push(AudioControlMsg::RemoveClapFx { target });
        }
        match current.descriptor.and_then(map_fx_descriptor) {
            None => {
                let _ = cmd_ring.try_push(RtCommand::RemoveFx { target });
                return;
            }
            Some(MappedFxKind::Stock(kind)) => {
                let _ = cmd_ring.try_push(RtCommand::AssignFx { target, kind });
            }
            Some(MappedFxKind::Studio(kind)) => {
                let _ = cmd_ring.try_push(RtCommand::AssignStudioFx { target, kind });
            }
            Some(MappedFxKind::Plugin(desc_id)) => {
                if let Some(info) = clap_registry.get(&desc_id) {
                    // Open & activate CLAP DSO off-RT on Core 0; hand ready ClapSlotRuntime to Core 3!
                    if let Ok(plugin) = DynClapPlugin::open(&info.binary_path, info.plugin_index) {
                        ctrl_chan.push(AudioControlMsg::LoadClapFx {
                            target,
                            runtime: ClapSlotRuntime::new(Box::new(plugin)),
                        });
                    }
                }
            }
        }
    }

    if let Some(desc_id) = current.descriptor {
        if desc_id.is_plugin() {
            let _ = cmd_ring.try_push(RtCommand::SetClapParams {
                target,
                values: current.params,
            });
            let _ = cmd_ring.try_push(RtCommand::SetClapBypass {
                target,
                bypassed: current.bypassed,
            });
        } else {
            let _ = cmd_ring.try_push(RtCommand::SetFxParams {
                target,
                params: FxParams::normalized(current.params),
            });
            let _ = cmd_ring.try_push(RtCommand::SetFxBypass {
                target,
                bypassed: current.bypassed,
            });
        }
    }

    if tempo_sync_changed {
        let _ = cmd_ring.try_push(RtCommand::SetFxTempoSync {
            target,
            enabled: current.tempo_sync,
            division: TempoDivision::default(),
        });
    }
    if tape_mode_changed {
        let _ = cmd_ring.try_push(RtCommand::SetFxDelayMode {
            target,
            mode: if current.tape_mode {
                DelayMode::Tape
            } else {
                DelayMode::Digital
            },
        });
    }
}

// ============================================================================
// Core 2 Gesture State Machine & Velocity-Sensitive `EncoderAccel`
// ============================================================================

/// Gesture event emitted by [`PanelGestureState`] for tactile panel buttons.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum PanelGestureEvent {
    Tap(ControlId),
    DoubleTap(ControlId),
    LongPress(ControlId),
}

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
struct ButtonTrackSlot {
    down: bool,
    down_ms: u64,
    last_tap_ms: u64,
    long_emitted: bool,
    consumed_as_modifier: bool,
}

/// Stateful `Tap` / `Hold` / `DoubleTap` / `LongPress` gesture state machine for all
/// active-LOW SP-16 panel keys (`PANEL_BUTTON_MAP`), preserving `INV-V3-04` (zero hidden
/// timers on `HomeBtn`: immediate Tap on press!).
#[derive(Clone, Debug)]
pub struct PanelGestureState {
    slots: [ButtonTrackSlot; 36],
}

impl Default for PanelGestureState {
    fn default() -> Self {
        Self::new()
    }
}

impl PanelGestureState {
    pub const fn new() -> Self {
        Self {
            slots: [ButtonTrackSlot {
                down: false,
                down_ms: 0,
                last_tap_ms: 0,
                long_emitted: false,
                consumed_as_modifier: false,
            }; 36],
        }
    }

    fn slot_index(control: ControlId) -> Option<usize> {
        PANEL_BUTTON_MAP
            .iter()
            .position(|m| m.control == control)
            .filter(|&i| i < 36)
    }

    /// Returns `true` if `control` is currently physically held down.
    pub fn is_down(&self, control: ControlId) -> bool {
        Self::slot_index(control).is_some_and(|i| self.slots[i].down)
    }

    /// Returns `true` if `control` has been held down for at least `GESTURE_HOLD_MS` (or is
    /// actively down when used as an instant combo modifier such as `HOLD SCENE + Pad`).
    pub fn is_held_modifier(&self, control: ControlId) -> bool {
        self.is_down(control)
    }

    /// Returns the first currently held physical `StepBtn(0..15)` (for `HOLD STEP + Turn Knob` p-lock).
    pub fn held_step(&self) -> Option<u8> {
        (0..16u8).find(|&s| self.is_down(ControlId::StepBtn(s)))
    }

    /// Marks `control` as consumed by a combo (`HOLD SCENE + Pad`, `HOLD STEP + Knob`, etc.)
    /// so releasing it does NOT trigger a stray `Tap` action!
    pub fn consume_modifier(&mut self, control: ControlId) {
        if let Some(i) = Self::slot_index(control) {
            self.slots[i].consumed_as_modifier = true;
        }
    }

    /// Feeds one `ButtonEdge` from `ButtonEdgeTracker` at timestamp `now_ms`.
    pub fn on_edge(&mut self, edge: ButtonEdge, now_ms: u64) -> Option<PanelGestureEvent> {
        let idx = Self::slot_index(edge.control)?;
        let slot = &mut self.slots[idx];

        // `INV-V3-04`: `HomeBtn` fires immediately on press with ZERO timers/double-tap!
        if edge.control == ControlId::HomeBtn {
            slot.down = edge.pressed;
            slot.down_ms = now_ms;
            return if edge.pressed {
                Some(PanelGestureEvent::Tap(ControlId::HomeBtn))
            } else {
                None
            };
        }

        // Immediate-response transport/bar/nav controls fire on press; combo-capable modifier
        // buttons (`SceneBtn`, `TrackBtn`, `PatternBtn`, `MuteBtn`, `StepBtn(_)`) fire on release
        // unless consumed as a combo modifier!
        let is_combo_modifier = matches!(
            edge.control,
            ControlId::SceneBtn
                | ControlId::TrackBtn
                | ControlId::PatternBtn
                | ControlId::MuteBtn
                | ControlId::StepBtn(_)
        );

        if edge.pressed {
            slot.down = true;
            slot.down_ms = now_ms;
            slot.long_emitted = false;
            slot.consumed_as_modifier = false;
            if !is_combo_modifier {
                let is_double = slot.last_tap_ms > 0
                    && now_ms.saturating_sub(slot.last_tap_ms) <= GESTURE_DOUBLE_TAP_MS;
                slot.last_tap_ms = now_ms;
                return Some(if is_double {
                    PanelGestureEvent::DoubleTap(edge.control)
                } else {
                    PanelGestureEvent::Tap(edge.control)
                });
            }
            None
        } else {
            let was_consumed = slot.consumed_as_modifier || slot.long_emitted;
            slot.down = false;
            slot.consumed_as_modifier = false;
            slot.long_emitted = false;
            if is_combo_modifier && !was_consumed {
                let is_double = slot.last_tap_ms > 0
                    && now_ms.saturating_sub(slot.last_tap_ms) <= GESTURE_DOUBLE_TAP_MS;
                slot.last_tap_ms = now_ms;
                return Some(if is_double {
                    PanelGestureEvent::DoubleTap(edge.control)
                } else {
                    PanelGestureEvent::Tap(edge.control)
                });
            }
            None
        }
    }

    /// Polls held buttons for `LongPress` (`>= GESTURE_LONG_PRESS_MS`), skipping `HomeBtn` (`INV-V3-04`).
    pub fn poll_long_presses(
        &mut self,
        now_ms: u64,
        out: &mut [Option<PanelGestureEvent>; 4],
    ) -> usize {
        let mut n = 0usize;
        for (idx, mapping) in PANEL_BUTTON_MAP.iter().enumerate() {
            if idx >= self.slots.len() || n >= out.len() {
                break;
            }
            if mapping.control == ControlId::HomeBtn
                || is_generic_long_press_excluded_control(mapping.control)
            {
                continue;
            }
            let slot = &mut self.slots[idx];
            if slot.down
                && !slot.long_emitted
                && !slot.consumed_as_modifier
                && now_ms.saturating_sub(slot.down_ms) >= GESTURE_LONG_PRESS_MS
            {
                slot.long_emitted = true;
                out[n] = Some(PanelGestureEvent::LongPress(mapping.control));
                n += 1;
            }
        }
        for slot in out.iter_mut().skip(n) {
            *slot = None;
        }
        n
    }

    /// Returns whether `control` has been held past `GESTURE_HOLD_MS`.
    pub fn held_duration_ms(&self, control: ControlId, now_ms: u64) -> u64 {
        Self::slot_index(control)
            .filter(|&i| self.slots[i].down)
            .map_or(0, |i| now_ms.saturating_sub(self.slots[i].down_ms))
    }
}

// ============================================================================
// Bidirectional RawMIDI (Hotplug Rescan, Real `event_ts_us`, MIDI Out Encoding)
// ============================================================================

struct MidiPortHandle {
    path: PathBuf,
    is_usb: bool,
    domain: sp16_core::midi::MidiPortDomain,
    file: File,
    writable: bool,
    dead: bool,
}

/// Encodes one [`MidiOutEvent`] into wire MIDI bytes `(bytes, len)`.
pub fn encode_midi_out_event(ev: MidiOutEvent) -> ([u8; 12], usize) {
    let mut bytes = [0u8; 12];
    match ev {
        MidiOutEvent::NoteOn {
            channel,
            note,
            velocity,
            ..
        } => {
            bytes[0] = 0x90 | (channel & 0x0F);
            bytes[1] = note & 0x7F;
            bytes[2] = velocity & 0x7F;
            (bytes, 3)
        }
        MidiOutEvent::NoteOff { channel, note, .. } => {
            bytes[0] = 0x80 | (channel & 0x0F);
            bytes[1] = note & 0x7F;
            bytes[2] = 0;
            (bytes, 3)
        }
        MidiOutEvent::ControlChange {
            channel, cc, value, ..
        } => {
            bytes[0] = 0xB0 | (channel & 0x0F);
            bytes[1] = cc & 0x7F;
            bytes[2] = value & 0x7F;
            (bytes, 3)
        }
        MidiOutEvent::Clock { .. } => {
            bytes[0] = 0xF8;
            (bytes, 1)
        }
        MidiOutEvent::Start => {
            bytes[0] = 0xFA;
            (bytes, 1)
        }
        MidiOutEvent::Continue => {
            bytes[0] = 0xFB;
            (bytes, 1)
        }
        MidiOutEvent::Stop => {
            bytes[0] = 0xFC;
            (bytes, 1)
        }
        MidiOutEvent::SongPositionPointer { beats_16th } => {
            let lsb = (beats_16th & 0x7F) as u8;
            let msb = ((beats_16th >> 7) & 0x7F) as u8;
            bytes[0] = 0xF2;
            bytes[1] = lsb;
            bytes[2] = msb;
            (bytes, 3)
        }
        MidiOutEvent::SongPosition { beats16 } => {
            let lsb = (beats16 & 0x7F) as u8;
            let msb = ((beats16 >> 7) & 0x7F) as u8;
            bytes[0] = 0xF2;
            bytes[1] = lsb;
            bytes[2] = msb;
            (bytes, 3)
        }
        MidiOutEvent::Nrpn {
            channel,
            param,
            value,
        } => {
            let ch = channel & 0x0F;
            let status = 0xB0 | ch;
            let mut i = 0;
            // CC 99 param MSB
            bytes[i] = status;
            bytes[i + 1] = 99;
            bytes[i + 2] = ((param >> 7) & 0x7F) as u8;
            i += 3;
            // CC 98 param LSB
            bytes[i] = status;
            bytes[i + 1] = 98;
            bytes[i + 2] = (param & 0x7F) as u8;
            i += 3;
            // CC 6 data MSB
            bytes[i] = status;
            bytes[i + 1] = 6;
            bytes[i + 2] = ((value >> 7) & 0x7F) as u8;
            i += 3;
            // CC 38 data LSB
            bytes[i] = status;
            bytes[i + 1] = 38;
            bytes[i + 2] = (value & 0x7F) as u8;
            i += 3;
            (bytes, i)
        }
        MidiOutEvent::BankProgram {
            channel,
            bank_msb,
            bank_lsb,
            program,
        } => {
            let ch = channel & 0x0F;
            let status = 0xB0 | ch;
            bytes[0] = status;
            bytes[1] = 0;
            bytes[2] = bank_msb & 0x7F;
            bytes[3] = status;
            bytes[4] = 32;
            bytes[5] = bank_lsb & 0x7F;
            bytes[6] = 0xC0 | ch;
            bytes[7] = program & 0x7F;
            (bytes, 8)
        }
    }
}

/// Extracts the ALSA card index from a RawMIDI node name (`midiC{card}D{device}`).
pub fn midi_card_index_from_dev_name(name: &str) -> Option<u32> {
    let card_str = name.strip_prefix("midiC")?;
    let card_str = card_str.split('D').next()?;
    card_str.parse::<u32>().ok()
}

/// Pure classifier: returns `true` when an ALSA card id identifies the SP-16 UART DIN-MIDI
/// card (`imxaudiomidi` / any `imx*` / `sp16*` kernel card id). USB MIDI adapters enumerate
/// under their own vendor card ids and classify as USB.
pub fn midi_card_id_is_din(card_id: &str) -> bool {
    let id = card_id.trim().to_ascii_lowercase();
    id == "imxaudiomidi" || id.starts_with("imx") || id.starts_with("sp16")
}

/// Classifies a `/dev/snd/midiC{card}D{device}` RawMIDI node into a distinct
/// [`sp16_core::midi::MidiPortDomain`] (DIN / USB-A host / USB-B gadget) by reading the
/// owning card identity from `/proc/asound/card{N}/id`.
fn rawmidi_port_domain(path: &Path) -> sp16_core::midi::MidiPortDomain {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return sp16_core::midi::MidiPortDomain::UsbHost;
    };
    let Some(card) = midi_card_index_from_dev_name(name) else {
        return sp16_core::midi::MidiPortDomain::UsbHost;
    };
    let id_path = Path::new("/proc/asound")
        .join(format!("card{card}"))
        .join("id");
    let Ok(card_id) = fs::read_to_string(id_path) else {
        return sp16_core::midi::MidiPortDomain::classify_card_id("");
    };
    let card_id = card_id.trim();
    if midi_card_id_is_din(card_id) {
        sp16_core::midi::MidiPortDomain::DinSerial
    } else {
        sp16_core::midi::MidiPortDomain::classify_card_id(card_id)
    }
}

/// Returns `true` for RawMIDI errors that indicate a device disconnect / shutdown.
/// Retained for classification/tests; the MIDI-01 hotplug path now marks
/// a port dead on *any* non-`WouldBlock`/non-`Interrupted` error.
#[allow(dead_code)]
fn rawmidi_disconnect_error(err: &std::io::Error) -> bool {
    if err.kind() == ErrorKind::BrokenPipe {
        return true;
    }
    matches!(err.raw_os_error(), Some(19 | 5 | 108))
}

#[cfg(test)]
/// Classifies a `/dev/snd/midiC{card}D{device}` RawMIDI node as DIN vs USB by reading the
/// owning card identity from `/proc/asound/card{N}/id` (NEVER a hardcoded `midiC0D0`
/// device index). Unresolvable nodes classify conservatively as USB.
fn rawmidi_port_is_din(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(card) = midi_card_index_from_dev_name(name) else {
        return false;
    };
    let id_path = Path::new("/proc/asound")
        .join(format!("card{card}"))
        .join("id");
    let Ok(card_id) = fs::read_to_string(id_path) else {
        return false;
    };
    midi_card_id_is_din(&card_id)
}

/// Scans `/dev/snd/` for ALSA RawMIDI nodes (`midiC*D*`) and opens them `O_RDWR | O_NONBLOCK`
/// (gracefully falling back to `O_RDONLY | O_NONBLOCK` if write-protected). Each port is
/// classified DIN vs USB via `/proc/asound/card{N}/id` (see [`rawmidi_port_is_din`]).
fn rescan_rawmidi_ports(ports: &mut Vec<MidiPortHandle>) {
    let Ok(read_dir) = fs::read_dir("/dev/snd") else {
        ports.clear();
        return;
    };
    let mut present: Vec<PathBuf> = Vec::new();
    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("midiC") {
            continue;
        }
        let path = entry.path();
        if let Some(path_str) = path.to_str() {
            if validate_device_path(path_str).is_err() {
                continue;
            }
        }
        present.push(path);
    }

    // Remove unplugged handles.
    ports.retain(|h| present.contains(&h.path));

    // Open newly plugged RawMIDI devices (capped at 4).
    for path in present {
        if ports.len() >= 4 {
            break;
        }
        if ports.iter().any(|h| h.path == path) {
            continue;
        }
        let domain = rawmidi_port_domain(&path);
        let is_usb = domain != sp16_core::midi::MidiPortDomain::DinSerial;
        if let Ok(file) = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(O_NONBLOCK_LINUX)
            .open(&path)
        {
            ports.push(MidiPortHandle {
                path,
                is_usb,
                domain,
                file,
                writable: true,
                dead: false,
            });
        } else if let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK_LINUX)
            .open(&path)
        {
            ports.push(MidiPortHandle {
                path,
                is_usb,
                domain,
                file,
                writable: false,
                dead: false,
            });
        }
    }
}

/// Returns `true` when audio beat-sync BPM emission from off-RT analysis is enabled.
fn beat_sync_should_emit_detected_bpm(enabled: bool) -> bool {
    enabled
}

/// Returns `true` when the off-RT beat-sync analyzer should be fed a new chunk.
fn beat_sync_should_feed(enabled: bool) -> bool {
    enabled
}

/// Shared runtime mirror of Core 0 `MidiConfig` & `TouchStripConfig` read lock-free by Core 2.
struct SharedPanelConfig {
    strip_mode: AtomicU8,
    strip_hold: AtomicBool,
    seq_page: AtomicU8,
    /// bit0=din_in, 1=din_out, 2=usb_in, 3=usb_out, 4=clk_tx, 5=clk_rx,
    /// 6=transport_rx, 7=transport_tx.
    midi_flags: AtomicU8,
    rack_layer_view: AtomicBool,
    live_rec_armed: AtomicBool,
    /// True when Core 0 is in a Rename/Color pad context (`SHIFT + Pad` swatch selection).
    rename_or_color_ctx: AtomicBool,
    xy_strip_enabled: AtomicBool,
    xy_fx: Mutex<sp16_model::XyFxParams>,
    touch_strip: Mutex<sp16_model::TouchStripConfig>,
    track_sends: Mutex<[(f32, f32); RACK_COUNT * TRACK_COUNT]>,
}

fn snapshot_track_sends(model: &AppModel) -> [(f32, f32); RACK_COUNT * TRACK_COUNT] {
    let mut sends = [(0.0f32, 0.0f32); RACK_COUNT * TRACK_COUNT];
    for (r_idx, rack) in model.racks().iter().enumerate() {
        if r_idx >= RACK_COUNT {
            break;
        }
        for (t_idx, trk) in rack.tracks.iter().enumerate() {
            if t_idx >= TRACK_COUNT {
                break;
            }
            sends[r_idx * TRACK_COUNT + t_idx] = (trk.send_a, trk.send_b);
        }
    }
    sends
}

#[inline]
fn paired_track_sends(
    sends: &[(f32, f32); RACK_COUNT * TRACK_COUNT],
    rack: RackId,
    track: TrackId,
) -> (f32, f32) {
    sends[rack.index() * TRACK_COUNT + track.index()]
}

impl SharedPanelConfig {
    fn from_model(model: &AppModel) -> Self {
        let s = Self {
            strip_mode: AtomicU8::new(model.touch_strip().mode.as_u8()),
            strip_hold: AtomicBool::new(model.touch_strip().hold),
            seq_page: AtomicU8::new(0),
            midi_flags: AtomicU8::new(pack_midi_flags(model.midi())),
            rack_layer_view: AtomicBool::new(model.rack_layer_view()),
            live_rec_armed: AtomicBool::new(false),
            rename_or_color_ctx: AtomicBool::new(false),
            xy_strip_enabled: AtomicBool::new(model.xy_fx().strip_enabled),
            xy_fx: Mutex::new(*model.xy_fx()),
            touch_strip: Mutex::new(model.touch_strip().clone()),
            track_sends: Mutex::new(snapshot_track_sends(model)),
        };
        s
    }

    fn update(&self, model: &AppModel, seq_page: u8, live_rec_armed: bool) {
        self.strip_mode
            .store(model.touch_strip().mode.as_u8(), Ordering::Relaxed);
        self.strip_hold
            .store(model.touch_strip().hold, Ordering::Relaxed);
        self.seq_page.store(seq_page.min(3), Ordering::Relaxed);
        self.midi_flags
            .store(pack_midi_flags(model.midi()), Ordering::Relaxed);
        self.rack_layer_view
            .store(model.rack_layer_view(), Ordering::Relaxed);
        self.live_rec_armed.store(live_rec_armed, Ordering::Relaxed);
        self.xy_strip_enabled
            .store(model.xy_fx().strip_enabled, Ordering::Relaxed);
        if let Ok(mut g) = self.xy_fx.lock() {
            *g = *model.xy_fx();
        }
        if let Ok(mut g) = self.touch_strip.lock() {
            *g = model.touch_strip().clone();
        }
        if let Ok(mut g) = self.track_sends.lock() {
            *g = snapshot_track_sends(model);
        }
    }

    fn set_rename_or_color_context(&self, active: bool) {
        self.rename_or_color_ctx.store(active, Ordering::Relaxed);
    }

    fn midi_config(&self) -> MidiConfig {
        let f = self.midi_flags.load(Ordering::Relaxed);
        MidiConfig {
            din_in: (f & 0x01) != 0,
            din_out: (f & 0x02) != 0,
            usb_b_in: (f & 0x04) != 0,
            usb_b_out: (f & 0x08) != 0,
            clock_tx: (f & 0x10) != 0,
            clock_rx: (f & 0x20) != 0,
            transport_rx: (f & 0x40) != 0,
            transport_tx: (f & 0x80) != 0,
        }
    }
}

#[inline]
fn pack_midi_flags(m: &MidiConfig) -> u8 {
    u8::from(m.din_in)
        | (u8::from(m.din_out) << 1)
        | (u8::from(m.usb_b_in) << 2)
        | (u8::from(m.usb_b_out) << 3)
        | (u8::from(m.clock_tx) << 4)
        | (u8::from(m.clock_rx) << 5)
        | (u8::from(m.transport_rx) << 6)
        | (u8::from(m.transport_tx) << 7)
}

/// Returns the intra-block sample offset of a [`MidiOutEvent`], clamped to one `64`-frame
/// block (`0` for transport events without an explicit offset).
pub fn midi_out_event_sample_offset(ev: &MidiOutEvent) -> u16 {
    let raw = match *ev {
        MidiOutEvent::NoteOn { sample_offset, .. }
        | MidiOutEvent::NoteOff { sample_offset, .. }
        | MidiOutEvent::ControlChange { sample_offset, .. }
        | MidiOutEvent::Clock { sample_offset } => sample_offset,
        MidiOutEvent::Start
        | MidiOutEvent::Continue
        | MidiOutEvent::Stop
        | MidiOutEvent::SongPositionPointer { .. }
        | MidiOutEvent::SongPosition { .. }
        | MidiOutEvent::Nrpn { .. }
        | MidiOutEvent::BankProgram { .. } => 0,
    };
    raw.min(MIDI_OUT_BLOCK_FRAMES - 1)
}

/// Converts a delta in audio frames within one `64`-frame block into microseconds
/// (`~22.67 us/sample` @ `44,100 Hz`), rounded to nearest and bounded to one block.
pub fn midi_out_sample_delta_us(delta_frames: u16) -> u32 {
    let capped = u64::from(delta_frames.min(MIDI_OUT_BLOCK_FRAMES));
    let us = (capped * 1_000_000 + MIDI_OUT_SAMPLE_RATE_HZ / 2) / MIDI_OUT_SAMPLE_RATE_HZ;
    us.min(u64::from(MIDI_OUT_MAX_BATCH_DELAY_US)) as u32
}

/// Orders drained `midi_out_ring` events stably by intra-block `sample_offset`.
pub fn order_midi_out_events_by_offset(events: &mut [MidiOutEvent]) {
    events.sort_by_key(midi_out_event_sample_offset);
}

/// Computes the bounded pacing sleep (us) between consecutive MIDI-out events given the
/// batch delay already consumed (`elapsed_us`), never exceeding one `64`-frame block.
pub fn midi_out_pacing_wait_us(prev_offset: u16, next_offset: u16, elapsed_us: u32) -> u32 {
    let delta_us = midi_out_sample_delta_us(next_offset.saturating_sub(prev_offset));
    let remaining_us = MIDI_OUT_MAX_BATCH_DELAY_US.saturating_sub(elapsed_us);
    delta_us.min(remaining_us)
}

/// Returns `true` if an outgoing RT MIDI event is permitted by `MidiConfig`:
/// `Clock` requires `clock_tx`, Transport (`Start/Continue/Stop/SPP`) requires `transport_tx`.
fn midi_out_event_allowed(ev: &MidiOutEvent, cfg: &MidiConfig) -> bool {
    if matches!(ev, MidiOutEvent::Clock { .. }) {
        return cfg.clock_tx;
    }
    if matches!(
        ev,
        MidiOutEvent::Start
            | MidiOutEvent::Continue
            | MidiOutEvent::Stop
            | MidiOutEvent::SongPositionPointer { .. }
            | MidiOutEvent::SongPosition { .. }
    ) {
        return cfg.transport_tx;
    }
    true
}

/// Returns `true` when the UI is currently in a Rename / Color sheet context where
/// `SHIFT + Pad 1..16` selects a swatch rather than being suppressed as a no-op.
fn is_rename_or_color_context(ui: &UiState) -> bool {
    ui.keyboard.open
        && matches!(
            ui.keyboard.target,
            Some(KeyboardTarget::RenameTrack | KeyboardTarget::RenameRack)
        )
}

/// Returns `true` when a Pad `NoteOn` should proceed (suppressed on `SHIFT + Pad`
/// outside Rename/Color context to prevent accidental audio triggers).
fn pad_noteon_allowed(shift_held: bool, in_rename_or_color_context: bool) -> bool {
    !shift_held || in_rename_or_color_context
}

/// Returns `true` when the DAC7811 should transmit `next_code` on the wire. The first tick
/// always transmits (`last_sent == None`) so the hardware is driven even when the initial
/// slew code equals the nominal power-on value.
fn dac7811_should_transmit(last_sent: Option<u16>, next_code: u16) -> bool {
    last_sent != Some(next_code)
}

/// Combo-modifier keys (`SceneBtn`, `TrackBtn`, `PatternBtn`, `MuteBtn`) never emit generic
/// Tap-fallback `LongPress` events; their long-press behavior is reserved for explicit combos.
fn is_generic_long_press_excluded_control(control: ControlId) -> bool {
    matches!(
        control,
        ControlId::SceneBtn | ControlId::TrackBtn | ControlId::PatternBtn | ControlId::MuteBtn
    )
}

/// Dispatches `HOLD MUTE + Pad N`: Solo toggle on Rack layer or Track layer.
fn dispatch_hold_mute_pad(rack_layer_view: bool, pad: u8, ui_tx: &SyncSender<Core2Event>) {
    let msg = if rack_layer_view {
        UiMsg::ToggleRackSolo(RackId::clamped(pad))
    } else {
        UiMsg::ToggleTrackSolo(TrackId::clamped(pad))
    };
    let _ = ui_tx.try_send(Core2Event::Ui(msg));
}

/// Dispatches `BAR 1..4`: `SHIFT + BAR` sets pattern length (`16/32/48/64`),
/// while plain `BAR` selects the sequencer page (`0..=3`).
fn dispatch_bar_button(bar_idx: u8, shift_held: bool, ui_tx: &SyncSender<Core2Event>) {
    let clamped_bar = bar_idx.min(3);
    let msg = if shift_held {
        UiMsg::SetTrackPatternLength((clamped_bar + 1) * 16)
    } else {
        UiMsg::SetSequencerPage(clamped_bar)
    };
    let _ = ui_tx.try_send(Core2Event::Ui(msg));
}

/// Shared panel telemetry cues pushed from Core 2 -> Core 0 for expressive `LampRules`.
struct SharedPanelCues {
    /// Bitmask of held modifier keys: bit0=scene, 1=track, 2=pattern, 3=mute, 4=strip_contact.
    flags: AtomicU8,
    /// Currently held physical step (`0..=15`) or `0xFF` when none.
    held_step: AtomicU8,
    /// Last touch-strip 7-bit position (`0..=127`).
    strip_pos: AtomicU8,
    /// Per-pad pending hit packed as `(vel << 8) | 0x8000_0000` (each drained independently).
    pad_hits: [AtomicU32; 16],
    /// Cumulative panel RX CRC-16/X-25 mismatch count surfaced in app status JSON.
    panel_crc_errors: AtomicU64,
}

impl SharedPanelCues {
    const fn new() -> Self {
        Self {
            flags: AtomicU8::new(0),
            held_step: AtomicU8::new(0xFF),
            strip_pos: AtomicU8::new(64),
            pad_hits: [const { AtomicU32::new(0) }; 16],
            panel_crc_errors: AtomicU64::new(0),
        }
    }

    fn record_panel_crc_error(&self) {
        self.panel_crc_errors.fetch_add(1, Ordering::Relaxed);
    }

    fn record_pad_hit(&self, pad: u8, vel: u8) {
        let pad_idx = usize::from(pad & 0x0F);
        let word = 0x8000_0000u32 | (u32::from(vel.min(127)) << 8);
        self.pad_hits[pad_idx].store(word, Ordering::Release);
    }

    fn take_pad_hit(&self, pad_idx: usize) -> Option<u8> {
        let slot = self.pad_hits.get(pad_idx)?;
        let word = slot.swap(0, Ordering::AcqRel);
        if (word & 0x8000_0000) != 0 {
            Some(((word >> 8) & 0x7F) as u8)
        } else {
            None
        }
    }
}

// ============================================================================
// Dedicated Low-Priority Non-RT Pro DJ Link `BeatGrid` Thread (Core 0, `SCHED_OTHER`)
// ============================================================================

/// Pure parser: extracts the first usable non-loopback IPv4 `A.B.C.D` host address from a
/// `/proc/net/fib_trie` dump, preferring the Pro DJ Link link-local `169.254.x.x` segment.
pub fn parse_fib_trie_local_ipv4(fib_trie_text: &str) -> Option<[u8; 4]> {
    let mut link_local: Option<[u8; 4]> = None;
    let mut other: Option<[u8; 4]> = None;
    let lines: Vec<&str> = fib_trie_text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        // Local host addresses appear as `-- A.B.C.D` entries followed by `/32 host LOCAL`.
        let Some(rest) = line.trim_start().strip_prefix("|-- ") else {
            continue;
        };
        let addr_str = rest.trim();
        let mut parts = addr_str.split('.');
        let Some(a) = parts.next().and_then(|p| p.parse::<u8>().ok()) else {
            continue;
        };
        let (Some(b), Some(c), Some(d), None) = (
            parts.next().and_then(|p| p.parse::<u8>().ok()),
            parts.next().and_then(|p| p.parse::<u8>().ok()),
            parts.next().and_then(|p| p.parse::<u8>().ok()),
            parts.next(),
        ) else {
            continue;
        };
        // Verify the associated route line is `/32 host LOCAL` so subnet/network addresses
        // (e.g. `169.254.0.0` with `/16 link UNICAST`) are never chosen as local hosts.
        let route_line = lines
            .iter()
            .skip(idx + 1)
            .find(|candidate| !candidate.trim().is_empty())
            .map(|candidate| candidate.trim().trim_start_matches('|').trim());
        let route_ok = route_line.is_some_and(|route| {
            route
                .split_whitespace()
                .eq(["/32", "host", "LOCAL"].iter().copied())
        });
        if !route_ok {
            continue;
        }
        // Skip loopback (127.0.0.0/8) and the unspecified address.
        if a == 127 || (a == 0 && b == 0 && c == 0 && d == 0) {
            continue;
        }
        let octets = [a, b, c, d];
        if a == 169 && b == 254 {
            // Pro DJ Link operates on the IPv4 link-local segment: prefer it.
            link_local = Some(octets);
        } else if other.is_none() {
            other = Some(octets);
        }
    }
    link_local.or(other)
}

/// Computes the directed subnet broadcast address for an interface IPv4 + netmask
/// (`169.254.16.16/16 -> 169.254.255.255`). Non-contiguous or zero netmasks fall back
/// to the limited broadcast `255.255.255.255`.
pub fn directed_broadcast_ipv4(ip: [u8; 4], netmask: [u8; 4]) -> [u8; 4] {
    let mask = u32::from_be_bytes(netmask);
    let host_mask = !mask;
    if mask == 0 || (host_mask & host_mask.wrapping_add(1)) != 0 {
        return [255, 255, 255, 255];
    }
    let host = u32::from_be_bytes(ip);
    ((host & mask) | host_mask).to_be_bytes()
}

/// Pure parser: extracts the longest-prefix netmask for `iface` covering `ip` from a
/// `/proc/net/route` dump (hex fields are little-endian network-order words).
pub fn parse_proc_net_route_netmask(route_text: &str, iface: &str, ip: [u8; 4]) -> Option<[u8; 4]> {
    let ip_word = u32::from_be_bytes(ip);
    let mut best: Option<(u32, [u8; 4])> = None;
    for line in route_text.lines().skip(1) {
        let mut cols = line.split_whitespace();
        let Some(row_iface) = cols.next() else {
            continue;
        };
        if row_iface != iface {
            continue;
        }
        let Some(dest_hex) = cols.next() else {
            continue;
        };
        // Skip gateway, flags, refcnt, use, metric to reach mask.
        let Some(_gateway) = cols.next() else {
            continue;
        };
        let Some(_flags) = cols.next() else { continue };
        let Some(_refcnt) = cols.next() else { continue };
        let Some(_use) = cols.next() else { continue };
        let Some(_metric) = cols.next() else { continue };
        let Some(mask_hex) = cols.next() else {
            continue;
        };
        let Ok(dest_raw) = u32::from_str_radix(dest_hex, 16) else {
            continue;
        };
        let Ok(mask_raw) = u32::from_str_radix(mask_hex, 16) else {
            continue;
        };
        let dest = u32::from_be_bytes(dest_raw.to_le_bytes());
        let mask = u32::from_be_bytes(mask_raw.to_le_bytes());
        if mask == 0 || (ip_word & mask) != (dest & mask) {
            continue;
        }
        let prefix = mask.count_ones();
        if best.map_or(true, |(best_prefix, _)| prefix > best_prefix) {
            best = Some((prefix, mask.to_be_bytes()));
        }
    }
    best.map(|(_, mask)| mask)
}

/// Discovers `eth0`'s IPv4 netmask for `ip` via `/proc/net/route`, falling back to the
/// canonical link-local `/16` mask or a zero mask (which maps to `255.255.255.255`).
pub fn discover_eth0_netmask(ip: [u8; 4]) -> [u8; 4] {
    if let Ok(route) = fs::read_to_string("/proc/net/route") {
        if let Some(mask) = parse_proc_net_route_netmask(&route, "eth0", ip) {
            return mask;
        }
    }
    if ip[0] == 169 && ip[1] == 254 {
        return [255, 255, 0, 0];
    }
    [0, 0, 0, 0]
}

/// Discovers the live IPv4 address of `eth0` for Pro DJ Link KeepAlive packets:
///
/// 1. `UDP connect` probe (no packets transmitted — `connect(2)` only consults the kernel
///    routing table) against the Pro DJ Link link-local segment, which selects `eth0`'s
///    source address on the SP-16.
/// 2. `/proc/net/fib_trie` local-host fallback (see [`parse_fib_trie_local_ipv4`]).
/// 3. Canonical `sp16_core` link-local constant `169.254.16.16` (NEVER a hardcoded
///    RFC 1918 private address, per `INV-FW-03`).
pub fn discover_eth0_ipv4() -> [u8; 4] {
    // Only discover when `eth0` actually exists and is administratively up.
    let eth0_dir = Path::new("/sys/class/net/eth0");
    if !eth0_dir.exists() {
        return PRODJLINK_LINKLOCAL_IPV4;
    }
    let flags_raw = fs::read_to_string(eth0_dir.join("flags"))
        .ok()
        .and_then(|text| u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok());
    const IFF_UP: u32 = 0x1;
    if let Some(flags) = flags_raw {
        if flags & IFF_UP == 0 {
            return PRODJLINK_LINKLOCAL_IPV4;
        }
    }

    // UDP connect trick: connecting a datagram socket never transmits a packet but binds
    // the route's preferred source address (eth0 on the link-local Pro DJ Link segment).
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock
            .connect((
                std::net::Ipv4Addr::new(169, 254, 255, 255),
                PRO_DJ_LINK_KEEPALIVE_PORT,
            ))
            .is_ok()
        {
            if let Ok(addr) = sock.local_addr() {
                if let std::net::IpAddr::V4(v4) = addr.ip() {
                    let octets = v4.octets();
                    if !(octets[0] == 127 || octets == [0, 0, 0, 0]) {
                        return octets;
                    }
                }
            }
        }
    }

    // `/proc/net/fib_trie` fallback: first local host address (link-local preferred).
    if let Ok(fib) = fs::read_to_string("/proc/net/fib_trie") {
        if let Some(found) = parse_fib_trie_local_ipv4(&fib) {
            return found;
        }
    }

    PRODJLINK_LINKLOCAL_IPV4
}

/// Reads the current process resident set size from `/proc/self/status` (`VmRSS`, KiB -> MiB).
/// Returns `None` on non-Linux or read/parse errors so callers can fall back cleanly.
pub fn read_self_rss_mib() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        let Some(rest) = line.strip_prefix("VmRSS:") else {
            continue;
        };
        let mut fields = rest.split_whitespace();
        let kib = fields.next()?.parse::<u64>().ok()?;
        return Some(kib / 1024);
    }
    None
}

/// Reads `/sys/class/net/eth0/carrier`; returns `true` only when trimmed content is `"1"`.
pub fn read_eth0_carrier() -> bool {
    fs::read_to_string("/sys/class/net/eth0/carrier")
        .map(|raw| raw.trim() == "1")
        .unwrap_or(false)
}

/// Shared Pro DJ Link config + live BeatGrid telemetry exchanged atomically between Core 0
/// and the dedicated `prodjlink-net` thread.
struct SharedProDjLink {
    /// bit0=enabled, bit1=sync_guard, bit2=stage_lock
    config_flags: AtomicU8,
    /// Packed telemetry: bits 0..16 = master_bpm_x100, bits 16..24 = peer_count, bits 24..28 = beat_phase, bit 31 = dirty
    telemetry_word: AtomicU32,
    /// Steered BPM x100 applied to AudioEngine (0 = unchanged).
    steered_bpm_x100: AtomicU32,
}

impl SharedProDjLink {
    fn new(enabled: bool, sync_guard: bool, stage_lock: bool) -> Self {
        let flags = u8::from(enabled) | (u8::from(sync_guard) << 1) | (u8::from(stage_lock) << 2);
        Self {
            config_flags: AtomicU8::new(flags),
            telemetry_word: AtomicU32::new(0),
            steered_bpm_x100: AtomicU32::new(0),
        }
    }

    fn set_config(&self, enabled: bool, sync_guard: bool, stage_lock: bool) {
        let flags = u8::from(enabled) | (u8::from(sync_guard) << 1) | (u8::from(stage_lock) << 2);
        self.config_flags.store(flags, Ordering::Relaxed);
    }

    fn publish_telemetry(&self, peer_count: u8, master_bpm_x100: u16, beat_phase: u8) {
        let word = 0x8000_0000u32
            | (u32::from(beat_phase & 0x0F) << 24)
            | (u32::from(peer_count) << 16)
            | u32::from(master_bpm_x100);
        self.telemetry_word.store(word, Ordering::Release);
    }

    fn take_telemetry(&self) -> Option<(u8, u32, u8)> {
        let word = self.telemetry_word.swap(0, Ordering::AcqRel);
        if (word & 0x8000_0000) == 0 {
            return None;
        }
        let bpm = word & 0xFFFF;
        let peers = ((word >> 16) & 0xFF) as u8;
        let phase = ((word >> 24) & 0x0F) as u8;
        Some((peers, bpm, phase))
    }
}

/// Computes smooth Beat-Grid phase-steered BPM (`x100`) from master BPM and measured
/// phase error in milliseconds (clamped to `+-2.00 BPM` gentle proportional pull).
pub fn compute_beatgrid_steered_bpm_x100(master_bpm_x100: u16, phase_error_ms: f32) -> u16 {
    if !phase_error_ms.is_finite() {
        return master_bpm_x100;
    }
    // Gentle P-controller: 0.8 BPM per 100 ms phase offset, clamped to +/- 2.00 BPM (+/- 200 x100).
    let nudge = (phase_error_ms * 0.8).clamp(-200.0, 200.0).round() as i32;
    (i32::from(master_bpm_x100) + nudge).clamp(2_000, 30_000) as u16
}

/// Expires Pro DJ Link peers silent for `>= PRODJLINK_PEER_EXPIRY_US` (`5 s`).
pub fn prune_expired_peers(peers: &mut BTreeMap<u8, u64>, now_us: u64) -> usize {
    let before = peers.len();
    peers.retain(|_, &mut last_seen| now_us.saturating_sub(last_seen) < PRODJLINK_PEER_EXPIRY_US);
    before.saturating_sub(peers.len())
}

/// Outcome of one Pro DJ Link UDP datagram after mandatory pre-parse flood accounting.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum ProDjLinkDatagramOutcome {
    FloodLimited,
    Malformed,
    Parsed(ProDjLinkPacket),
}

/// Consumes one flood-rate budget slot for EVERY received UDP datagram BEFORE `parse_packet`,
/// ensuring malformed/garbage traffic cannot bypass the `200 pkt / 5 ms` `TM-V3-12` cap.
fn process_prodjlink_datagram(
    guard: &mut SyncGuard,
    port: u16,
    datagram: &[u8],
    now_us: u64,
) -> ProDjLinkDatagramOutcome {
    if guard.check_packet_rate(now_us).is_err() {
        return ProDjLinkDatagramOutcome::FloodLimited;
    }
    match parse_packet(port, datagram) {
        Ok(pkt) => ProDjLinkDatagramOutcome::Parsed(pkt),
        Err(_) => ProDjLinkDatagramOutcome::Malformed,
    }
}

fn spawn_prodjlink_thread(
    initial_bpm_x100: u16,
    shared: Arc<SharedProDjLink>,
    cmd_ring: Arc<RtRing<RtCommand, 256>>,
    shutdown: Arc<AtomicBool>,
    headless: bool,
) -> Option<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("prodjlink-net".to_owned())
        .spawn(move || {
            // Pin to Core 0 (`SCHED_OTHER`) per `ADR-V3 §3.1` (UI/Store/Net core), mirroring
            // the `sp16_hal_sys` affinity helper used by `spawn_rt_thread` (graceful on host).
            let _ = rt_set_cpu_affinity(0);
            let _ = sys_sched_set_other();
            let mut sockets: Vec<(u16, UdpSocket)> = Vec::with_capacity(3);
            if !headless {
                for port in [
                    PRO_DJ_LINK_KEEPALIVE_PORT,
                    PRO_DJ_LINK_BEAT_PORT,
                    PRO_DJ_LINK_STATUS_PORT,
                ] {
                    if let Ok(sock) = UdpSocket::bind(("0.0.0.0", port)) {
                        let _ = sock.set_nonblocking(true);
                        if port == PRO_DJ_LINK_KEEPALIVE_PORT {
                            let _ = sock.set_broadcast(true);
                        }
                        sockets.push((port, sock));
                    }
                }
            }
            // Stamp KeepAlive packets with the LIVE `eth0` IPv4 (never a hardcoded RFC 1918
            // address; falls back to the canonical link-local constant when offline).
            let mut local_ipv4 = discover_eth0_ipv4();
            let mut eth0_netmask = discover_eth0_netmask(local_ipv4);
            let mut directed_broadcast = directed_broadcast_ipv4(local_ipv4, eth0_netmask);
            eprintln!(
                "sp16live: pro dj link thread active on Core 0 ({}/3 UDP sockets, ip={}.{}.{}.{}, bcast={}.{}.{}.{})",
                sockets.len(),
                local_ipv4[0],
                local_ipv4[1],
                local_ipv4[2],
                local_ipv4[3],
                directed_broadcast[0],
                directed_broadcast[1],
                directed_broadcast[2],
                directed_broadcast[3]
            );
            // Note: `sp16-hal-sys` exposes no safe `SO_RCVBUF` helper; keep
            // `#![forbid(unsafe_code)]` intact and use safe std UDP configuration.

            let mut guard = SyncGuard::new(initial_bpm_x100);
            let mut peers: BTreeMap<u8, u64> = BTreeMap::new();
            let mut last_beat_phase = 0u8;
            let mut last_beat_rx_us = 0u64;
            let mut last_keepalive_tx_us = 0u64;
            let mut last_ipv4_refresh_us: u64 = 0;
            let mut rx_buf = [0u8; PRO_DJ_LINK_MAX_PACKET_LEN];
            let mut tx_ka_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
            let start = Instant::now();

            while !shutdown.load(Ordering::Acquire) {
                let flags = shared.config_flags.load(Ordering::Relaxed);
                let enabled = (flags & 0x01) != 0;
                let sync_guard = (flags & 0x02) != 0;
                let stage_lock = (flags & 0x04) != 0;
                guard.set_sync_guard_enabled(sync_guard);
                guard.set_stage_lock(stage_lock);

                let now_us = start.elapsed().as_micros().min(u128::from(u64::MAX)) as u64;

                if enabled && !sockets.is_empty() {
                    let mut changed = prune_expired_peers(&mut peers, now_us) > 0;

                    // Periodic DHCP/link-local `eth0` IPv4 refresh every 10 s so late DHCP
                    // leases or link changes update KeepAlive source IP and directed broadcast.
                    if now_us.saturating_sub(last_ipv4_refresh_us)
                        >= PRODJLINK_IPV4_REFRESH_INTERVAL_US
                    {
                        last_ipv4_refresh_us = now_us;
                        let prev_ipv4 = local_ipv4;
                        local_ipv4 = discover_eth0_ipv4();
                        eth0_netmask = discover_eth0_netmask(local_ipv4);
                        directed_broadcast = directed_broadcast_ipv4(local_ipv4, eth0_netmask);
                        if local_ipv4 != prev_ipv4 {
                            eprintln!(
                                "sp16live: pro dj link eth0 ipv4 updated (ip={}.{}.{}.{}, bcast={}.{}.{}.{})",
                                local_ipv4[0],
                                local_ipv4[1],
                                local_ipv4[2],
                                local_ipv4[3],
                                directed_broadcast[0],
                                directed_broadcast[1],
                                directed_broadcast[2],
                                directed_broadcast[3]
                            );
                        }
                    }

                    // Periodic SP-16 KeepAlive TX on UDP 50000 every 1.5 s.
                    if now_us.saturating_sub(last_keepalive_tx_us)
                        >= PRODJLINK_KEEPALIVE_INTERVAL_US
                    {
                        last_keepalive_tx_us = now_us;
                        if let Ok(len) =
                            encode_keepalive_packet(&mut tx_ka_buf, 6, local_ipv4, b"TORAIZ SP-16")
                        {
                            if let Some((_, ka_sock)) = sockets.first() {
                                // Directed subnet broadcast first (works on isolated switches
                                // and avoids unnecessary limited-broadcast flooding), then
                                // the limited broadcast `255.255.255.255` alongside it.
                                let _ = ka_sock.send_to(
                                    &tx_ka_buf[..len],
                                    (
                                        std::net::Ipv4Addr::from(directed_broadcast),
                                        PRO_DJ_LINK_KEEPALIVE_PORT,
                                    ),
                                );
                                if directed_broadcast != [255, 255, 255, 255] {
                                    let _ = ka_sock.send_to(
                                        &tx_ka_buf[..len],
                                        (
                                            std::net::Ipv4Addr::new(255, 255, 255, 255),
                                            PRO_DJ_LINK_KEEPALIVE_PORT,
                                        ),
                                    );
                                }
                            }
                        }
                    }

                    for (port, sock) in &sockets {
                        for _ in 0..8 {
                            match sock.recv(&mut rx_buf) {
                                Ok(n) if n > 0 => {
                                    let ProDjLinkDatagramOutcome::Parsed(pkt) =
                                        process_prodjlink_datagram(
                                            &mut guard,
                                            *port,
                                            &rx_buf[..n],
                                            now_us,
                                        )
                                    else {
                                        continue;
                                    };
                                    let mut beat_next_ms: Option<u32> = None;
                                    match pkt {
                                        ProDjLinkPacket::KeepAlive { device_num, .. } => {
                                            peers.insert(device_num, now_us);
                                            changed = true;
                                        }
                                        ProDjLinkPacket::Beat {
                                            device_num,
                                            beat_in_bar,
                                            next_beat_ms,
                                            ..
                                        } => {
                                            peers.insert(device_num, now_us);
                                            last_beat_phase = beat_in_bar.saturating_sub(1).min(3);
                                            beat_next_ms = Some(next_beat_ms);
                                            changed = true;
                                        }
                                        ProDjLinkPacket::Status { device_num, .. } => {
                                            peers.insert(device_num, now_us);
                                            changed = true;
                                        }
                                    }

                                    if let Ok(Some(master_bpm)) =
                                        guard.evaluate_packet_after_rate(&pkt)
                                    {
                                        // Beat-grid phase error calculation: compare elapsed interval
                                        // since previous master beat against expected beat duration.
                                        let steered_bpm = if let Some(next_ms) = beat_next_ms {
                                            let expected_ms = (6_000_000.0f32
                                                / f32::from(master_bpm.max(2_000)))
                                            .max(200.0);
                                            let err_ms = if last_beat_rx_us > 0 {
                                                let actual_ms =
                                                    (now_us.saturating_sub(last_beat_rx_us) as f32)
                                                        * 0.001;
                                                let beat_delta = expected_ms - actual_ms;
                                                let next_delta = (next_ms as f32) - expected_ms;
                                                0.5 * (beat_delta + next_delta)
                                            } else {
                                                0.0
                                            };
                                            last_beat_rx_us = now_us;
                                            compute_beatgrid_steered_bpm_x100(master_bpm, err_ms)
                                        } else {
                                            master_bpm
                                        };
                                        shared
                                            .steered_bpm_x100
                                            .store(u32::from(steered_bpm), Ordering::Release);
                                        let _ = cmd_ring.try_push(RtCommand::SetBpmX100(
                                            u32::from(steered_bpm),
                                        ));
                                    }
                                }
                                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                                _ => break,
                            }
                        }
                    }

                    if changed {
                        let peer_count = peers.len().min(usize::from(u8::MAX)) as u8;
                        shared.publish_telemetry(
                            peer_count,
                            guard.current_bpm_x100(),
                            last_beat_phase,
                        );
                    }
                }

                thread::sleep(Duration::from_millis(10));
            }
        })
        .ok()
}

// ============================================================================
// Offline Render, Project Manager, Sample Browser Load & StorageLease Helpers
// ============================================================================

fn save_capture_png(capture_dir: &Path, filename: &str, rgba: &[u8]) -> Result<PathBuf, String> {
    if filename.is_empty()
        || filename == "."
        || filename == ".."
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains('\0')
    {
        return Err(format!("invalid capture filename: {filename:?}"));
    }
    if let Ok(meta) = fs::symlink_metadata(capture_dir) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to write capture into symlink dir {}",
                capture_dir.display()
            ));
        }
    }
    fs::create_dir_all(capture_dir).map_err(|e| {
        format!(
            "failed to create capture dir {}: {e}",
            capture_dir.display()
        )
    })?;
    let dir_meta = fs::symlink_metadata(capture_dir)
        .map_err(|e| format!("failed to stat capture dir {}: {e}", capture_dir.display()))?;
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        return Err(format!(
            "capture dir {} is not a real directory",
            capture_dir.display()
        ));
    }
    let png_bytes = encode_png_rgba8(u32::from(SCREEN_W), u32::from(SCREEN_H), rgba)
        .map_err(|e| format!("PNG encode failed for {filename}: {e:?}"))?;
    let dest = capture_dir.join(filename);
    if let Ok(meta) = fs::symlink_metadata(&dest) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to overwrite symlink capture {}",
                dest.display()
            ));
        }
    }
    let tmp = capture_dir.join(format!("{filename}.tmp"));
    if let Ok(meta) = fs::symlink_metadata(&tmp) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to use symlink capture temp file {}",
                tmp.display()
            ));
        }
        if meta.file_type().is_file() {
            fs::remove_file(&tmp).map_err(|e| {
                format!("failed to remove stale capture temp {}: {e}", tmp.display())
            })?;
        }
    }
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    opts.custom_flags(O_NOFOLLOW_FLAG);
    let mut file = opts
        .open(&tmp)
        .map_err(|e| format!("failed to open capture temp {}: {e}", tmp.display()))?;
    if let Err(e) = file.write_all(&png_bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(format!("failed to write capture {}: {e}", tmp.display()));
    }
    drop(file);
    if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("failed to commit capture {}: {e}", dest.display()));
    }
    Ok(dest)
}

// ============================================================================
// Opt-in `SP16_DEV_CTL=1` Remote Control Channel (Pure Parse + Jailed Screenshot)
// ============================================================================

const DEV_CTL_CMD_PATH: &str = "/run/sp16-ctl.cmd";
const DEV_CTL_ACK_PATH: &str = "/run/sp16-ctl.ack";
const DEV_CTL_DEFAULT_PAD_VELOCITY: u8 = 100;
/// Hard ceiling for the optional `SP16_DEV_CTL` command file (`64 KiB`).
const DEV_CTL_MAX_CMD_BYTES: u64 = 64 * 1024;

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
enum DevCtlButton {
    Play,
    Stop,
    Rec,
    Undo,
    Redo,
    Back,
    Context,
    FxPicker,
    PowerSheet,
    RackLayer,
    HomeDual,
}

#[derive(Clone, Eq, PartialEq, Debug)]
enum DevCtlCommand {
    Nav(ScreenId),
    Touch { x: u16, y: u16 },
    Knob { col: u8, delta: i16 },
    Sel(i8),
    Pad { index: u8, velocity: u8 },
    Backlight(u8),
    Btn(DevCtlButton),
    Screenshot(String),
}

fn parse_dev_ctl_screen(token: &str) -> Option<ScreenId> {
    let upper = token.to_ascii_uppercase();
    match upper.as_str() {
        "HOME" => Some(ScreenId::Home),
        "TRACKVIEW" | "TRACK_VIEW" => Some(ScreenId::TrackView),
        "MIXER" => Some(ScreenId::Mixer),
        "FXBUSES" | "FX_BUSES" => Some(ScreenId::FxBuses),
        "SEQUENCER" | "SEQ" => Some(ScreenId::Sequencer),
        "ARRANGER" => Some(ScreenId::Arranger),
        "SAMPLING" => Some(ScreenId::Sampling),
        "UTILITY" => Some(ScreenId::Utility),
        "SAMPLEBROWSER" | "SAMPLE_BROWSER" => Some(ScreenId::SampleBrowser),
        "TOUCHCAL" | "TOUCH_CAL" => Some(ScreenId::TouchCal),
        _ => None,
    }
}

fn parse_dev_ctl_button(token: &str) -> Option<DevCtlButton> {
    if token.eq_ignore_ascii_case("PLAY") {
        Some(DevCtlButton::Play)
    } else if token.eq_ignore_ascii_case("STOP") {
        Some(DevCtlButton::Stop)
    } else if token.eq_ignore_ascii_case("REC") {
        Some(DevCtlButton::Rec)
    } else if token.eq_ignore_ascii_case("UNDO") {
        Some(DevCtlButton::Undo)
    } else if token.eq_ignore_ascii_case("REDO") {
        Some(DevCtlButton::Redo)
    } else if token.eq_ignore_ascii_case("BACK") {
        Some(DevCtlButton::Back)
    } else if token.eq_ignore_ascii_case("CONTEXT") {
        Some(DevCtlButton::Context)
    } else if token.eq_ignore_ascii_case("FX_PICKER") {
        Some(DevCtlButton::FxPicker)
    } else if token.eq_ignore_ascii_case("POWER_SHEET") {
        Some(DevCtlButton::PowerSheet)
    } else if token.eq_ignore_ascii_case("RACK_LAYER") {
        Some(DevCtlButton::RackLayer)
    } else if token.eq_ignore_ascii_case("HOME_DUAL") {
        Some(DevCtlButton::HomeDual)
    } else {
        None
    }
}

/// Strict `/tmp/*.png` jail: reject `..`, NUL, backslash, non-`/tmp/` prefixes,
/// non-`.png` suffixes, empty stems, and nested subdirectories.
fn is_dev_ctl_screenshot_path(path: &str) -> bool {
    if path.is_empty()
        || path.contains("..")
        || path.contains('\0')
        || path.contains('\\')
        || !path.starts_with("/tmp/")
        || !path.ends_with(".png")
    {
        return false;
    }
    let stem_start = "/tmp/".len();
    let stem_end = path.len().saturating_sub(".png".len());
    if stem_end <= stem_start {
        return false;
    }
    let stem = &path[stem_start..stem_end];
    !stem.is_empty() && !stem.contains('/') && stem != "."
}

/// Pure parser for one `/run/sp16-ctl.cmd` line. Returns `None` for blank, malformed,
/// unknown, out-of-range, or path-jail-rejected commands.
fn parse_dev_ctl_line(line: &str) -> Option<DevCtlCommand> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let mut parts = line.split_whitespace();
    let verb = parts.next()?;
    if verb.eq_ignore_ascii_case("NAV") {
        let screen = parse_dev_ctl_screen(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(DevCtlCommand::Nav(screen))
    } else if verb.eq_ignore_ascii_case("TOUCH") {
        let x = parts.next()?.parse::<u16>().ok()?;
        let y = parts.next()?.parse::<u16>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(DevCtlCommand::Touch { x, y })
    } else if verb.eq_ignore_ascii_case("KNOB") {
        let col_1_based = parts.next()?.parse::<u8>().ok()?;
        if !(1..=6).contains(&col_1_based) {
            return None;
        }
        let delta = parts.next()?.parse::<i16>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(DevCtlCommand::Knob {
            col: col_1_based - 1,
            delta,
        })
    } else if verb.eq_ignore_ascii_case("SEL") {
        let delta = parts.next()?.parse::<i8>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(DevCtlCommand::Sel(delta))
    } else if verb.eq_ignore_ascii_case("PAD") {
        let index = parts.next()?.parse::<u8>().ok()?;
        if index > 15 {
            return None;
        }
        let velocity = match parts.next() {
            Some(tok) => {
                let v = tok.parse::<u8>().ok()?;
                if v == 0 || v > 127 {
                    return None;
                }
                v
            }
            None => DEV_CTL_DEFAULT_PAD_VELOCITY,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(DevCtlCommand::Pad { index, velocity })
    } else if verb.eq_ignore_ascii_case("BACKLIGHT") {
        let level = parts.next()?.parse::<u8>().ok()?;
        if !(1..=5).contains(&level) {
            return None;
        }
        if parts.next().is_some() {
            return None;
        }
        Some(DevCtlCommand::Backlight(level))
    } else if verb.eq_ignore_ascii_case("BTN") {
        let button = parse_dev_ctl_button(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(DevCtlCommand::Btn(button))
    } else if verb.eq_ignore_ascii_case("SCREENSHOT") {
        let path = parts.next()?;
        if parts.next().is_some() || !is_dev_ctl_screenshot_path(path) {
            return None;
        }
        Some(DevCtlCommand::Screenshot(path.to_owned()))
    } else {
        None
    }
}

fn dispatch_dev_ctl_command(
    command: DevCtlCommand,
    model: &mut AppModel,
    ui_state: &mut UiState,
) -> Vec<UiEffects> {
    let mut effects = Vec::new();
    match command {
        DevCtlCommand::Screenshot(_) => {}
        DevCtlCommand::Nav(screen) => {
            effects.push(update_ui(model, ui_state, UiMsg::NavScreen(screen)));
        }
        DevCtlCommand::Touch { x, y } => {
            let pt = TouchPoint::new_clamped(x, y);
            effects.push(update_ui(model, ui_state, UiMsg::TouchDown(pt)));
            effects.push(update_ui(model, ui_state, UiMsg::TouchUp(pt)));
        }
        DevCtlCommand::Knob { col, delta } => {
            effects.push(update_ui(model, ui_state, UiMsg::TurnKnob { col, delta }));
        }
        DevCtlCommand::Sel(delta) => {
            effects.push(update_ui(model, ui_state, UiMsg::SelectorStep(delta)));
        }
        DevCtlCommand::Pad { index, velocity } => {
            effects.push(update_ui(
                model,
                ui_state,
                UiMsg::Surface(SurfaceAction::TriggerPad { index, velocity }),
            ));
        }
        DevCtlCommand::Backlight(level) => {
            effects.push(update_ui(model, ui_state, UiMsg::SetBacklight(level)));
        }
        DevCtlCommand::Btn(button) => match button {
            DevCtlButton::Play => {
                effects.push(update_ui(model, ui_state, UiMsg::TogglePlay));
            }
            DevCtlButton::Stop => {
                effects.push(update_ui(
                    model,
                    ui_state,
                    UiMsg::Surface(SurfaceAction::TransportStop),
                ));
            }
            DevCtlButton::Rec => {
                effects.push(update_ui(
                    model,
                    ui_state,
                    UiMsg::Surface(SurfaceAction::RecordArmToggle),
                ));
            }
            DevCtlButton::Undo => {
                effects.push(update_ui(model, ui_state, UiMsg::GlobalUndo));
            }
            DevCtlButton::Redo => {
                effects.push(update_ui(model, ui_state, UiMsg::GlobalRedo));
            }
            DevCtlButton::Back => {
                effects.push(update_ui(model, ui_state, UiMsg::NavigateBack));
            }
            DevCtlButton::Context => {
                effects.push(update_ui(model, ui_state, UiMsg::OpenContextSheet));
            }
            DevCtlButton::FxPicker => {
                let target = focused_track_fx_target(model);
                effects.push(update_ui(model, ui_state, UiMsg::OpenFxPicker(target)));
            }
            DevCtlButton::PowerSheet => {
                effects.push(update_ui(model, ui_state, UiMsg::OpenPowerSheet));
            }
            DevCtlButton::RackLayer => {
                effects.push(update_ui(model, ui_state, UiMsg::ToggleRackLayerView));
            }
            DevCtlButton::HomeDual => {
                effects.push(update_ui(
                    model,
                    ui_state,
                    UiMsg::SetHomeViewMode(HomeViewMode::DualSplit),
                ));
                effects.push(update_ui(model, ui_state, UiMsg::NavScreen(ScreenId::Home)));
            }
        },
    }
    effects
}

/// Reads the opt-in `SP16_DEV_CTL` command file safely:
/// - on Unix opens with `O_NOFOLLOW | O_NONBLOCK` (symlinks fail, FIFOs never block);
/// - rejects anything that is not a regular file (`S_ISREG`);
/// - rejects oversized files and reads at most `DEV_CTL_MAX_CMD_BYTES` via `Read::take`.
fn read_dev_ctl_cmd_bounded(path: &Path) -> Result<String, String> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    opts.custom_flags(O_NOFOLLOW_FLAG | O_NONBLOCK_LINUX);
    let file = opts
        .open(path)
        .map_err(|e| format!("failed to open dev ctl command {}: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("failed to stat dev ctl command {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "dev ctl command {} is not a regular file",
            path.display()
        ));
    }
    if meta.len() > DEV_CTL_MAX_CMD_BYTES {
        return Err(format!(
            "dev ctl command {} exceeds {} byte limit",
            path.display(),
            DEV_CTL_MAX_CMD_BYTES
        ));
    }
    let mut content = String::new();
    file.take(DEV_CTL_MAX_CMD_BYTES)
        .read_to_string(&mut content)
        .map_err(|e| format!("failed to read dev ctl command {}: {e}", path.display()))?;
    Ok(content)
}

fn write_dev_ctl_png_atomic(path_str: &str, png_bytes: &[u8]) -> Result<(), String> {
    if !is_dev_ctl_screenshot_path(path_str) {
        return Err(format!("screenshot path rejected: {path_str:?}"));
    }
    let dest = PathBuf::from(path_str);
    let tmp = PathBuf::from(format!("{path_str}.tmp"));
    if let Ok(meta) = fs::symlink_metadata(&dest) {
        if meta.file_type().is_symlink() {
            return Err(format!("refusing to overwrite symlink {}", dest.display()));
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&tmp) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to use symlink temp file {}",
                tmp.display()
            ));
        }
        if meta.file_type().is_file() {
            fs::remove_file(&tmp)
                .map_err(|e| format!("failed to remove stale temp {}: {e}", tmp.display()))?;
        }
    }
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    opts.custom_flags(O_NOFOLLOW_FLAG);
    let mut file = opts
        .open(&tmp)
        .map_err(|e| format!("failed to open screenshot temp {}: {e}", tmp.display()))?;
    if let Err(e) = file.write_all(png_bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(format!("failed to write screenshot {}: {e}", tmp.display()));
    }
    drop(file);
    if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "failed to commit screenshot {}: {e}",
            dest.display()
        ));
    }
    Ok(())
}

fn write_dev_ctl_ack(
    ack_path: &str,
    ok_count: usize,
    rejected_count: usize,
    error_count: usize,
    screen: ScreenId,
    frames: u32,
) -> Result<(), String> {
    let status = if error_count == 0 && rejected_count == 0 {
        "OK"
    } else if error_count == 0 {
        "PARTIAL"
    } else {
        "ERR"
    };
    let line = format!(
        "{status} ok={ok_count} bad={rejected_count} err={error_count} screen={screen:?} frames={frames}\n"
    );
    let tmp = format!("{ack_path}.tmp");
    fs::write(&tmp, line.as_bytes())
        .map_err(|e| format!("failed to write dev-ctl ack temp {tmp}: {e}"))?;
    fs::rename(&tmp, ack_path)
        .map_err(|e| format!("failed to commit dev-ctl ack {ack_path}: {e}"))?;
    Ok(())
}

fn execute_offline_render(
    data_dir: &Path,
    model: &mut AppModel,
    budget: &Arc<MemoryBudget>,
) -> Result<PathBuf, String> {
    let result = execute_offline_render_inner(data_dir, model, budget);
    model.dispatch(Command::SetOfflineRenderProgress {
        active: false,
        progress_pct: if result.is_ok() { 100 } else { 0 },
    });
    result
}

fn execute_offline_render_inner(
    data_dir: &Path,
    model: &mut AppModel,
    budget: &Arc<MemoryBudget>,
) -> Result<PathBuf, String> {
    let cfg = model.offline_render().clone();
    let renders_dir = data_dir.join("renders");
    fs::create_dir_all(&renders_dir).map_err(|e| format!("create renders dir failed: {e}"))?;

    model.dispatch(Command::SetOfflineRenderProgress {
        active: true,
        progress_pct: 10,
    });

    let mut offline_engine = AudioEngine::new();
    let _ = load_starter_kit_and_samples(data_dir, model, &mut offline_engine, budget, false);
    sync_full_model_to_engine(model, &mut offline_engine);
    offline_engine.apply_command(RtCommand::Play);

    let bpm = (f64::from(model.bpm_x100()) / 100.0).clamp(20.0, 300.0);
    let bars = u64::from(
        cfg.end_bar
            .saturating_sub(cfg.start_bar)
            .saturating_add(1)
            .clamp(1, 32),
    );
    let secs = (bars as f64) * 4.0 * 60.0 / bpm;
    let _total_frames = ((secs * f64::from(AUDIO_SAMPLE_RATE_HZ)).round() as usize)
        .clamp(AUDIO_BLOCK_FRAMES, (AUDIO_SAMPLE_RATE_HZ as usize) * 120);

    let new_mode = match cfg.mode {
        RenderMode::MasterMix => offline_render::OfflineRenderMode::MasterMix,
        RenderMode::RackStems => {
            let mut m = 0u16;
            for (r, rack) in model.racks().iter().enumerate() {
                if !rack.mute {
                    m |= 1u16 << r;
                }
            }
            offline_render::OfflineRenderMode::PerRackStems(m)
        }
        RenderMode::TrackStems => offline_render::OfflineRenderMode::PerTrackStems {
            rack: model.focus().focused_rack.get(),
            track_mask: 0xFFFF,
        },
    };
    let new_bit_depth = match cfg.bit_depth {
        RenderBitDepth::Pcm16 => offline_render::WavBitDepth::Pcm16Tpdf,
        RenderBitDepth::Pcm24 => offline_render::WavBitDepth::Pcm24,
        RenderBitDepth::Float32 => offline_render::WavBitDepth::Float32,
    };
    let new_tail = match cfg.tail_mode {
        RenderTailMode::CutAtEnd => offline_render::RenderTailMode::Cut,
        RenderTailMode::WrapAround => offline_render::RenderTailMode::Wrap,
        RenderTailMode::LeaveTail { max_tail_secs } => offline_render::RenderTailMode::Leave {
            max_tail_seconds: max_tail_secs as f32,
            silence_threshold_db: -60.0,
        },
    };
    let new_cfg = offline_render::OfflineRenderConfig {
        mode: new_mode,
        bit_depth: new_bit_depth,
        tail_mode: new_tail,
        normalize: cfg.normalize,
        bars: bars as u32,
        sample_rate: 44100,
        output_dir: renders_dir.clone(),
        base_name: cfg.output_name.clone(),
    };

    let report = offline_render::render_offline(&mut offline_engine, &new_cfg, |pct| {
        model.dispatch(Command::SetOfflineRenderProgress {
            active: true,
            progress_pct: (pct * 100.0).clamp(0.0, 100.0) as u8,
        });
    })
    .map_err(|e| format!("offline render failed: {e}"))?;

    let out = match report.files.into_iter().next() {
        Some(p) => p,
        None => renders_dir.join("render.wav"),
    };
    Ok(out)
}

#[allow(dead_code)]
fn fx_presets_dir(data_dir: &Path, fx_id: &str) -> PathBuf {
    data_dir.join("presets").join("fx").join(fx_id)
}

#[allow(dead_code)]
fn clap_presets_dir(data_dir: &Path, plugin_id: &str) -> PathBuf {
    data_dir.join("presets").join("clap").join(plugin_id)
}

fn focused_track_fx_target(model: &AppModel) -> FxSlotTarget {
    let rack = model.focus().focused_rack;
    let track = model.focus().selected_track;
    let slot = model
        .track(rack, track)
        .selected_fx_slot
        .min(TRACK_FX_SLOT_COUNT as u8 - 1);
    FxSlotTarget::Track { rack, track, slot }
}

#[allow(dead_code)]
fn refresh_fx_presets(model: &mut AppModel, data_dir: &Path, fx_id: &str) {
    let dir = fx_presets_dir(data_dir, fx_id);
    if let Ok(entries) = PresetStore::list_presets(&dir) {
        model.dispatch(Command::SetFxPresetsList(entries));
    }
}

#[allow(dead_code)]
fn load_and_apply_fx_preset(
    data_dir: &Path,
    model: &mut AppModel,
    fx_id: &str,
    filename: &str,
    target: FxSlotTarget,
) -> Result<(), String> {
    let dir = fx_presets_dir(data_dir, fx_id);
    let preset = PresetStore::load_preset(&dir.join(filename)).map_err(|e| format!("{e:?}"))?;
    model.dispatch(Command::ApplyLoadedFxPreset { target, preset });
    Ok(())
}

#[allow(dead_code)]
fn save_fx_preset_to_disk(data_dir: &Path, preset: &FxPreset) -> Result<PathBuf, String> {
    let fx_id = preset.descriptor.raw().to_string();
    let dir = fx_presets_dir(data_dir, &fx_id);
    PresetStore::save_preset(&dir, preset).map_err(|e| format!("{e:?}"))
}

fn finish_live_preset_load(
    data_dir: &Path,
    model: &mut AppModel,
    ui_state: &mut UiState,
    target: FxSlotTarget,
    entry: Option<sp16_model::PresetEntry>,
) {
    let Some(entry) = entry else {
        return;
    };
    let fx_id = entry.descriptor.raw().to_string();
    match load_and_apply_fx_preset(data_dir, model, &fx_id, &entry.filename, target) {
        Ok(()) => {
            ui_state.toast_message = Some(format!("PRESET LOADED: {}", entry.name));
            ui_state.toast_kind = 1;
        }
        Err(_) => {
            ui_state.toast_message = Some(format!("PRESET LOAD FAILED: {}", entry.name));
            ui_state.toast_kind = 2;
        }
    }
}

fn finish_live_preset_delete(
    data_dir: &Path,
    model: &mut AppModel,
    ui_state: &mut UiState,
    entry: Option<sp16_model::PresetEntry>,
) {
    let Some(entry) = entry else {
        return;
    };
    let fx_id = entry.descriptor.raw().to_string();
    match delete_fx_preset_from_disk(data_dir, &fx_id, &entry.filename) {
        Ok(()) => {
            refresh_fx_presets(model, data_dir, &fx_id);
            let selected = ui_state.preset_selected_idx;
            if selected > 0 && selected > model.fx_presets().len() {
                ui_state.preset_selected_idx = model.fx_presets().len();
            }
            ui_state.toast_message = Some(format!("PRESET DELETED: {}", entry.name));
            ui_state.toast_kind = 1;
        }
        Err(_) => {
            ui_state.toast_message = Some(format!("PRESET DELETE FAILED: {}", entry.name));
            ui_state.toast_kind = 3;
        }
    }
}

fn finish_live_preset_rename(
    data_dir: &Path,
    model: &mut AppModel,
    ui_state: &mut UiState,
    entry: Option<sp16_model::PresetEntry>,
    new_name: &str,
) {
    let Some(entry) = entry else {
        return;
    };
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return;
    }
    let fx_id = entry.descriptor.raw().to_string();
    match rename_fx_preset_on_disk(data_dir, &fx_id, &entry.filename, trimmed) {
        Ok(_) => {
            refresh_fx_presets(model, data_dir, &fx_id);
            ui_state.toast_message = Some(format!("PRESET RENAMED: {trimmed}"));
            ui_state.toast_kind = 1;
        }
        Err(_) => {
            ui_state.toast_message = Some(format!("PRESET RENAME FAILED: {}", entry.name));
            ui_state.toast_kind = 3;
        }
    }
}

fn finish_live_preset_save(
    data_dir: &Path,
    model: &mut AppModel,
    ui_state: &mut UiState,
    target: FxSlotTarget,
) {
    let Some(slot) = model.fx_slot(target).copied() else {
        return;
    };
    let Some(descriptor) = slot.descriptor else {
        ui_state.toast_message = Some("NO FX IN SLOT".to_owned());
        ui_state.toast_kind = 2;
        return;
    };
    let selected = ui_state.preset_selected_idx;
    let (name, category) = if selected == 0 {
        ("INIT".to_owned(), "FACTORY".to_owned())
    } else if let Some(entry) = model.fx_presets().get(selected - 1) {
        (entry.name.clone(), entry.category.clone())
    } else {
        ("USER PRESET".to_owned(), "USER".to_owned())
    };
    let mut preset = FxPreset::new(name.clone(), category, descriptor, slot.params);
    if let Some(clap) = model.clap_slot(target).cloned() {
        preset = preset.with_clap_state(clap.plugin_id, clap.opaque_state);
    }
    match save_fx_preset_to_disk(data_dir, &preset) {
        Ok(_) => {
            let fx_id = descriptor.raw().to_string();
            refresh_fx_presets(model, data_dir, &fx_id);
            ui_state.toast_message = Some(format!("PRESET SAVED: {name}"));
            ui_state.toast_kind = 1;
        }
        Err(_) => {
            ui_state.toast_message = Some("PRESET SAVE FAILED".to_owned());
            ui_state.toast_kind = 3;
        }
    }
}

fn finish_live_preset_save_as(
    data_dir: &Path,
    model: &mut AppModel,
    ui_state: &mut UiState,
    target: FxSlotTarget,
    name: &str,
) {
    let Some(slot) = model.fx_slot(target).copied() else {
        return;
    };
    let Some(descriptor) = slot.descriptor else {
        ui_state.toast_message = Some("NO FX IN SLOT".to_owned());
        ui_state.toast_kind = 2;
        return;
    };
    let mut preset = FxPreset::new(name, "USER", descriptor, slot.params);
    if let Some(clap) = model.clap_slot(target).cloned() {
        preset = preset.with_clap_state(clap.plugin_id, clap.opaque_state);
    }
    match save_fx_preset_to_disk(data_dir, &preset) {
        Ok(_) => {
            let fx_id = descriptor.raw().to_string();
            refresh_fx_presets(model, data_dir, &fx_id);
            ui_state.toast_message = Some(format!("PRESET SAVED: {name}"));
            ui_state.toast_kind = 1;
        }
        Err(_) => {
            ui_state.toast_message = Some("PRESET SAVE FAILED".to_owned());
            ui_state.toast_kind = 3;
        }
    }
}

const TAP_TEMPO_MIN_INTERVAL_MS: u64 = 200;
const TAP_TEMPO_MAX_INTERVAL_MS: u64 = 2_000;

fn tap_tempo_bpm_x100(interval_ms: u64) -> Option<u16> {
    if !(TAP_TEMPO_MIN_INTERVAL_MS..=TAP_TEMPO_MAX_INTERVAL_MS).contains(&interval_ms) {
        return None;
    }
    let bpm_x100 = (6_000_000u64 + interval_ms / 2) / interval_ms;
    if (2_000..=30_000).contains(&bpm_x100) {
        Some(bpm_x100 as u16)
    } else {
        None
    }
}

fn apply_live_tempo_feedback(
    ui_msg: Option<&UiMsg>,
    model: &mut AppModel,
    ui_state: &mut UiState,
    now_ms: u64,
    last_tap_ms: &mut Option<u64>,
) {
    match ui_msg {
        Some(UiMsg::TapTempo) => {
            if let Some(prev) = *last_tap_ms {
                let delta_ms = now_ms.saturating_sub(prev);
                if let Some(bpm_x100) = tap_tempo_bpm_x100(delta_ms) {
                    model.dispatch(Command::SetBpmX100(bpm_x100));
                    ui_state.toast_message = Some(format!(
                        "TAP TEMPO · {:.1} BPM",
                        f32::from(bpm_x100) / 100.0
                    ));
                    ui_state.toast_kind = 1;
                } else {
                    ui_state.toast_message = Some("TAP TEMPO · TAP AGAIN".to_owned());
                    ui_state.toast_kind = 0;
                }
            } else {
                ui_state.toast_message = Some("TAP TEMPO · TAP AGAIN".to_owned());
                ui_state.toast_kind = 0;
            }
            *last_tap_ms = Some(now_ms);
        }
        Some(UiMsg::AdjustBpm(_)) | Some(UiMsg::SetBpmX100(_)) => {
            *last_tap_ms = None;
        }
        _ => {}
    }
}

#[allow(dead_code)]
fn delete_fx_preset_from_disk(data_dir: &Path, fx_id: &str, filename: &str) -> Result<(), String> {
    let dir = fx_presets_dir(data_dir, fx_id);
    PresetStore::delete_preset(&dir, filename).map_err(|e| format!("{e:?}"))
}

#[allow(dead_code)]
fn rename_fx_preset_on_disk(
    data_dir: &Path,
    fx_id: &str,
    old_filename: &str,
    new_name: &str,
) -> Result<PathBuf, String> {
    let dir = fx_presets_dir(data_dir, fx_id);
    PresetStore::rename_preset(&dir, old_filename, new_name).map_err(|e| format!("{e:?}"))
}

/// Sanitizes a project rename target to one safe filename component (no separators,
/// traversal, absolute paths, or control bytes).
fn sanitize_project_stem(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('/') || trimmed.contains('\\') {
        return None;
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return None;
    }
    let mut components = path.components();
    let Some(Component::Normal(only)) = components.next() else {
        return None;
    };
    if components.next().is_some() {
        return None;
    }
    let only_str = only.to_str()?;
    if only_str == "." || only_str == ".." || only_str.contains('\0') {
        return None;
    }
    let clean: String = only_str
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(48)
        .collect();
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Returns `true` when `path`'s canonicalized parent resolves inside `root`.
fn project_parent_within_root(path: &Path, root: &Path) -> bool {
    let Ok(root_canon) = fs::canonicalize(root) else {
        return false;
    };
    let Some(parent) = path.parent() else {
        return false;
    };
    let Ok(parent_canon) = fs::canonicalize(parent) else {
        return false;
    };
    parent_canon.starts_with(&root_canon)
}

fn handle_project_browser_action(
    action: ProjectBrowserAction,
    projects_dir: &Path,
    model: &mut AppModel,
    atomic_fs: &AtomicFs,
) {
    match action {
        ProjectBrowserAction::New(name) => {
            if model.try_dispatch(Command::ResetProject).is_ok() {
                model.dispatch(Command::SetProjectName(name));
            }
        }
        ProjectBrowserAction::Open(path_str) => {
            let p = PathBuf::from(&path_str);
            let lower = path_str.to_ascii_lowercase();
            if lower.ends_with(".sixteen") {
                if let Ok(bundle) = AtomicFs::load_bundle(&p) {
                    let _ = model.try_replace_project(bundle.model);
                }
            } else if lower.ends_with(".sp16") {
                if let Ok(loaded) = import_pioneer_sp16_zip(&p, PRJ_MAX_INFLATE_BYTES) {
                    let _ = model.try_replace_project(loaded);
                }
            } else if lower.ends_with(".prj") {
                let _ = import_pioneer_prj_into(model, &p);
            }
        }
        ProjectBrowserAction::SaveAs(name) => {
            let clean: String = name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .take(48)
                .collect();
            let stem = if clean.is_empty() {
                "project".to_owned()
            } else {
                clean
            };
            model.dispatch(Command::SetProjectName(stem.clone()));
            let dest = projects_dir.join(format!("{stem}.sixteen"));
            if atomic_fs.save_bundle_and_mark(model, &dest).is_ok() {
                model.mark_saved();
            }
        }
        ProjectBrowserAction::Rename { from, to } => {
            if !model.pro_dj_link().stage_lock {
                let src = PathBuf::from(&from);
                let has_parent_dir = src
                    .components()
                    .any(|component| matches!(component, Component::ParentDir));
                if let Some(stem) = sanitize_project_stem(&to) {
                    if !has_parent_dir {
                        let dst = projects_dir.join(format!("{stem}.sixteen"));
                        if src.starts_with(projects_dir)
                            && dst.starts_with(projects_dir)
                            && project_parent_within_root(&src, projects_dir)
                            && project_parent_within_root(&dst, projects_dir)
                            && fs::symlink_metadata(&src).is_ok_and(|m| !m.file_type().is_symlink())
                            && fs::symlink_metadata(&dst).is_err()
                        {
                            let _ = fs::rename(&src, &dst);
                        }
                    }
                }
            }
        }
        ProjectBrowserAction::Delete(path_str) => {
            if !model.pro_dj_link().stage_lock {
                let p = PathBuf::from(&path_str);
                let has_parent_dir = p
                    .components()
                    .any(|component| matches!(component, Component::ParentDir));
                if !has_parent_dir
                    && p.starts_with(projects_dir)
                    && p != projects_dir
                    && project_parent_within_root(&p, projects_dir)
                {
                    if let Ok(meta) = fs::symlink_metadata(&p) {
                        if !meta.file_type().is_symlink() {
                            let target_inside_root = fs::canonicalize(&p)
                                .ok()
                                .zip(fs::canonicalize(projects_dir).ok())
                                .is_some_and(|(target, root)| {
                                    target.starts_with(&root) && target != root
                                });
                            if target_inside_root {
                                if meta.file_type().is_dir() {
                                    let _ = fs::remove_dir_all(&p);
                                } else if meta.file_type().is_file() {
                                    let _ = fs::remove_file(&p);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    model.dispatch(Command::ClearProjectAction);
    let entries = scan_projects_dir(projects_dir);
    model.dispatch(Command::SetProjectBrowserEntries {
        root_dir: projects_dir.to_string_lossy().into_owned(),
        entries,
    });
}

fn load_browser_selection_into_audio(
    data_dir: &Path,
    model: &mut AppModel,
    budget: &Arc<MemoryBudget>,
    ctrl_chan: &AudioControlChannel,
    streamers: &mut BTreeMap<u16, Arc<DiskStreamer>>,
    preview_only: bool,
) {
    let browser = model.sample_browser().clone();
    let Some(entry) = browser.selected_entry() else {
        return;
    };
    if entry.is_dir {
        return;
    }

    let target = browser.target;
    let slot = if preview_only {
        PREVIEW_SAMPLE_SLOT
    } else {
        (target.rack.index() * TRACK_COUNT + target.track.index()) as u16
    };

    // Check embedded starter kit sample IDs first.
    if let Some(spec_idx) = STARTER_KIT_SPECS
        .iter()
        .position(|s| s.sample_id == entry.id)
    {
        let wav = synthesize_starter_pad(spec_idx);
        let peaks = wav.waveform_peaks_i8();
        let frames = wav.frame_count;
        if let Ok(buf) = wav.into_sample_buffer_budgeted(Arc::clone(budget)) {
            streamers.remove(&slot);
            if !preview_only {
                model.dispatch(Command::SetTrackWaveformPeaks {
                    rack: target.rack,
                    track: target.track,
                    peaks: peaks.clone(),
                });
                model.dispatch(Command::WaveEditLoadBuffer {
                    rack: target.rack,
                    track: target.track,
                    total_frames: frames,
                });
                model.dispatch(Command::WaveEditSetWaveformPeaks(peaks));
            }
            ctrl_chan.push(AudioControlMsg::InsertSample {
                slot,
                buffer: buf,
                assign_to: if preview_only {
                    None
                } else {
                    Some((target.rack, target.track))
                },
                trigger_preview: preview_only,
            });
        }
        return;
    }

    let root_dir = resolve_browser_root(data_dir, browser.root);
    let Some(abs_path) = safe_join_browser_path(&root_dir, &entry.id) else {
        return;
    };
    if let Ok(asset) = load_audio_file_budgeted(&abs_path, Arc::clone(budget)) {
        eprintln!(
            "sp16live: loaded sample '{}' ({} Hz, {} ch, {} ms, resampled={})",
            entry.id, asset.sample_rate_hz, asset.channels, asset.duration_ms, asset.resampled
        );
        if let Some(streamer) = asset.disk_streamer {
            streamers.insert(slot, streamer);
        } else {
            streamers.remove(&slot);
        }
        if !preview_only {
            model.dispatch(Command::SetTrackWaveformPeaks {
                rack: target.rack,
                track: target.track,
                peaks: asset.waveform_peaks.clone(),
            });
            model.dispatch(Command::WaveEditLoadBuffer {
                rack: target.rack,
                track: target.track,
                total_frames: asset.frame_count,
            });
            model.dispatch(Command::WaveEditSetWaveformPeaks(asset.waveform_peaks));
        }
        ctrl_chan.push(AudioControlMsg::InsertSample {
            slot,
            buffer: asset.buffer,
            assign_to: if preview_only {
                None
            } else {
                Some((target.rack, target.track))
            },
            trigger_preview: preview_only,
        });
    }
}

// ============================================================================
// Main Live 4-Core Hardware Entry Point (`run_live`)
// ============================================================================

/// Pins the Core 0 `ui-main` thread (`SCHED_OTHER`) so UI/autosave/FAT32 I/O
/// never migrates onto Core 3 (`nohz_full` audio-rt) or Core 2 (panel FIFO 90).
/// Best-effort: affinity errors on constrained containers are ignored.
/// Returns `true` when the Core 0 pin was attempted (`!headless`).
fn pin_ui_main_to_core0<FPin>(headless: bool, pin: FPin) -> bool
where
    FPin: FnOnce(u32) -> Result<(), HalStatus>,
{
    if headless {
        return false;
    }
    let _ = pin(0);
    true
}

/// Boots and runs the live 4-Core SP16:LIVE v3 hardware runtime (or bounded
/// `--headless-live-frames N` live-boot verification on host / QEMU `armhf`).
pub fn run_live(opts: &LiveOptions) -> Result<LiveRunSummary, String> {
    let headless = opts.headless_frames.is_some();
    // Opt-in remote control channel (`SP16_DEV_CTL=1`), checked once at startup.
    let dev_ctl_enabled = std::env::var("SP16_DEV_CTL").is_ok_and(|v| v == "1");
    let (dev_ctl_cmd_path, dev_ctl_ack_path) = if dev_ctl_enabled {
        let cmd = std::env::var("SP16_DEV_CTL_CMD")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEV_CTL_CMD_PATH.to_owned());
        let ack = std::env::var("SP16_DEV_CTL_ACK")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEV_CTL_ACK_PATH.to_owned());
        (cmd, ack)
    } else {
        (String::new(), String::new())
    };

    // D-01: Pin Core 0 `ui-main` before any UI/autosave/FAT32 work begins.
    let _ = pin_ui_main_to_core0(headless, rt_set_cpu_affinity);

    // Validate `--next-path` upfront against ZERO-FLASH forbidden device paths.
    if validate_device_path(&opts.next_path).is_err() {
        return Err(format!(
            "forbidden or invalid --next-path '{}'",
            opts.next_path
        ));
    }

    // 0. Register zero-fork `sp16_hal_sys::sys_statvfs` hook into `sp16-model`!
    let _ = register_statvfs_hook(hal_statvfs_hook);
    shutdown_clear();

    // 1. Install async-signal-safe CrashGuard (64 KiB static sigaltstack) + clean SIGTERM/SIGINT.
    match crash_guard_install() {
        Ok(()) => eprintln!("sp16live: crash_guard installed"),
        Err(status) => eprintln!("sp16live: crash_guard install skipped ({status:?})"),
    }

    // 2. Prepare data directories and load or create PlatformConfig (`config/sp16live.cbor`).
    let config_dir = opts.data_dir.join("config");
    let projects_dir = opts.data_dir.join("projects");
    let samples_dir = opts.data_dir.join("samples");
    let plugins_dir = opts.data_dir.join("plugins");
    let _ = fs::create_dir_all(&config_dir);
    let _ = fs::create_dir_all(&projects_dir);
    let _ = fs::create_dir_all(&samples_dir);
    let _ = fs::create_dir_all(&plugins_dir);

    let config_path = config_dir.join("sp16live.cbor");
    let autosave_path = projects_dir.join("autosave.sixteen");
    let crash_log_path = opts.data_dir.join("crash.log");

    let cfg = match PlatformConfig::load_from_file(&config_path) {
        Ok(loaded) => {
            eprintln!(
                "sp16live: config loaded (backlight={}, dimmer={}, buffer={})",
                loaded.backlight_level,
                loaded.led_dimmer,
                loaded.buffer_frames.frames()
            );
            loaded
        }
        Err(_) => {
            let defaults = PlatformConfig::default();
            let _ = defaults.save_atomic(&config_path);
            eprintln!("sp16live: config initialized with defaults");
            defaults
        }
    };

    // 3. Apply backlight step & GPIO_V2 output lines cleanly (graceful no-op on host/QEMU).
    if !headless {
        apply_backlight_gracefully(cfg.backlight_level);
        let _ = hw_gpio_set_limiter(cfg.analog_limiter);
        let _ = hw_gpio_set_midi_pass(cfg.midi_pass);
    }

    // 4. Crash-Loop `ResumeGuard` check at boot (`resuming/` + `crashed/` quarantine)!
    let resume_quarantined = match ResumeGuard::begin_session(
        &opts.data_dir,
        &autosave_path,
        current_unix_ms(),
    ) {
        Ok(ResumeDecision::Quarantined {
            quarantined_to,
            crash_count,
            ..
        }) => {
            eprintln!(
                "sp16live: ResumeGuard quarantined crash-looping autosave (crashes={crash_count}) -> {}",
                quarantined_to.display()
            );
            true
        }
        Ok(ResumeDecision::ResumeProject { crash_count, .. }) => {
            eprintln!("sp16live: ResumeGuard resuming project (prior early exits={crash_count})");
            false
        }
        Ok(ResumeDecision::CleanStart) | Err(_) => false,
    };

    // 5. Load autosave.sixteen via AtomicFs (pre-read recover()!) unless quarantined, else Starter Kit.
    let mut model = AppModel::with_config(cfg);
    let atomic_fs = AtomicFs::new();
    let loaded_autosave = if resume_quarantined {
        false
    } else {
        match AtomicFs::load_bundle(&autosave_path) {
            Ok(bundle) => {
                eprintln!(
                    "sp16live: loaded autosave '{}' (recovery={:?})",
                    bundle.manifest.project_name, bundle.recovery.outcome
                );
                model.dispatch(Command::SetStageLock(false));
                let _ = model.try_replace_project(bundle.model);
                true
            }
            Err(_) => {
                eprintln!("sp16live: no autosave found; initializing 16-pad Starter Kit");
                false
            }
        }
    };

    // 6. Initialize MemoryBudget, AudioEngine, Starter Kit (with retained BudgetGuards &
    //    256-bin waveform peaks), multi-format samples scan, and ProjectBrowser entries.
    let budget = Arc::new(MemoryBudget::new());
    // Retain OwnedBudgetGuard reservations for active non-sample pools so RAM telemetry
    // reflects all pools within the 832 MiB App budget.
    let mut _pool_guards: Vec<OwnedBudgetGuard> = Vec::new();
    for (pool, bytes) in INITIAL_POOL_FOOTPRINTS {
        if let Ok(g) = OwnedBudgetGuard::try_reserve(Arc::clone(&budget), pool, bytes) {
            _pool_guards.push(g);
        }
    }
    let mut clap_quarantine_ledger = ClapQuarantineLedger::new();
    let mut engine = AudioEngine::new();
    let (kit_report, mut disk_streamers) = load_starter_kit_and_samples(
        &opts.data_dir,
        &mut model,
        &mut engine,
        &budget,
        !loaded_autosave,
    );
    sync_full_model_to_engine(&model, &mut engine);

    let proj_entries = scan_projects_dir(&projects_dir);
    model.dispatch(Command::SetProjectBrowserEntries {
        root_dir: projects_dir.to_string_lossy().into_owned(),
        entries: proj_entries,
    });

    eprintln!(
        "sp16live: kit ready (starter_pads={}, disk_wavs={}, preloaded={}, sample_pool={} B, streamers={})",
        kit_report.starter_pads_loaded,
        kit_report.disk_wavs_discovered,
        kit_report.disk_wavs_preloaded,
        kit_report.sample_pool_bytes,
        kit_report.disk_streamers_spawned
    );

    // 7. Open Mainline Linux 6.12 hardware handles cleanly (skipped in headless-live mode).
    let mut hw_display: Option<HwDisplay> = None;
    let mut hw_panel: Option<HwPanel> = None;
    let mut hw_strip: Option<HwStrip> = None;
    let mut hw_dac: Option<HwDac> = None;
    let mut hw_alsa: Option<HwAlsa> = None;
    let mut ak4452_streams_open = false;

    if !headless {
        hw_display = match HwDisplay::open(Some(DRM_CARD_PATH), Some(FB0_PATH)) {
            Ok(d) => {
                eprintln!("sp16live: hw display opened (fd={})", d.fd());
                Some(d)
            }
            Err(e) => {
                eprintln!("sp16live: hw display unavailable ({e:?}); running software rasterizer");
                None
            }
        };
        hw_panel = match HwPanel::open(
            Some(PANEL_SPIDEV_PATH),
            Some(PANEL_GPIOCHIP_PATH),
            PANEL_XREADY2_LINE,
        ) {
            Ok(p) => {
                eprintln!("sp16live: hw panel opened (fd={})", p.fd());
                Some(p)
            }
            Err(e) => {
                eprintln!("sp16live: hw panel unavailable ({e:?})");
                None
            }
        };
        hw_strip = match HwStrip::open(Some(STRIP_SPIDEV_PATH)) {
            Ok(s) => {
                eprintln!("sp16live: hw strip opened (fd={})", s.fd());
                Some(s)
            }
            Err(e) => {
                eprintln!("sp16live: hw strip unavailable ({e:?})");
                None
            }
        };
        hw_dac = match HwDac::open(
            Some(DAC_SPIDEV_PATH),
            Some(DAC_GPIOCHIP_PATH),
            DAC_SEL_DSF_THRU_LINE,
        ) {
            Ok(d) => {
                eprintln!(
                    "sp16live: hw dac7811 opened (fd={}, SEL_xDSF_THRU=0)",
                    d.fd()
                );
                Some(d)
            }
            Err(e) => {
                eprintln!("sp16live: hw dac7811 unavailable ({e:?})");
                None
            }
        };
        hw_alsa = match HwAlsa::open_tdm16(
            AUDIO_SAMPLE_RATE_HZ,
            u32::from(cfg.buffer_frames.frames()),
            4,
        ) {
            Ok(mut a) => {
                match a.open_ak4452_streams(true, true, true, true) {
                    Ok(()) => {
                        ak4452_streams_open = true;
                        eprintln!(
                            "sp16live: hw alsa 5-stream Triple-SSI opened (ak4458 TDM16 + ak4452 0p/0c/1p/1c, period={})",
                            cfg.buffer_frames.frames()
                        );
                    }
                    Err(e) => {
                        eprintln!(
                            "sp16live: hw alsa ak4458 TDM16 opened (ak4452 optional streams unavailable: {e:?})"
                        );
                    }
                }
                Some(a)
            }
            Err(e) => {
                eprintln!(
                    "sp16live: hw alsa unavailable ({e:?}); using paced headless audio clock"
                );
                None
            }
        };

        let panel_fd = hw_panel.as_ref().map_or(-1, HwPanel::fd);
        let drm_fd = hw_display.as_ref().map_or(-1, HwDisplay::fd);
        let _ = crash_guard_register_fds(panel_fd, drm_fd, crash_log_path.to_str());
    } else {
        eprintln!(
            "sp16live: headless-live mode ({} frames, software rasterizer + live Core 3 audio)",
            opts.headless_frames.unwrap_or(0)
        );
    }

    // 8. Create shared lock-free queues & state across Cores 0, 2, 3, and prodjlink-net.
    let shutdown = Arc::new(AtomicBool::new(false));
    let panel_shutdown = Arc::new(AtomicBool::new(false));
    let shutdown_standby_ack = Arc::new(AtomicBool::new(false));
    let ui_audio_ring = Arc::new(RtRing::<RtCommand, 256>::new());
    let panel_audio_ring = Arc::new(RtRing::<RtCommand, 128>::new());
    let midi_audio_ring = Arc::new(RtRing::<RtCommand, 128>::new());
    let pdjl_audio_ring = Arc::new(RtRing::<RtCommand, 256>::new());
    let telemetry_ring = Arc::new(RtRing::<RtTelemetry, 64>::new());
    let (live_tel_tx, live_tel_rx) = TelemetryChannel::new().split();
    let telemetry_enabled = opts.telemetry_stdout || opts.telemetry_dir.is_some();
    let resolved_tel_dir = if let Some(ref dir) = opts.telemetry_dir {
        Some(dir.clone())
    } else if telemetry_enabled {
        std::env::var_os("BOOTMENU_STICK")
            .filter(|v| !v.is_empty())
            .map(|stick| PathBuf::from(stick).join("sp16live").join("logs"))
    } else {
        None
    };
    let mut live_telemetry_writer = if telemetry_enabled {
        Some(
            TelemetryWriter::new(
                live_tel_rx,
                resolved_tel_dir,
                DEFAULT_MAX_FILE_BYTES,
                DEFAULT_MAX_FILES,
                opts.telemetry_stdout,
            )
            .map_err(|e| format!("invalid telemetry configuration: {e}"))?,
        )
    } else {
        None
    };
    if telemetry_enabled {
        let _ = live_tel_tx.try_push(TelemetryRecord::now(TelemetryKind::Boot).with_detail(
            if headless {
                "headless-live"
            } else {
                "hardware-live"
            },
        ));
    }
    let shared_midi_out_ring = Arc::new(RtRing::<MidiOutEvent, 256>::new());
    let ping_report_ring = Arc::new(RtRing::<Prophet6PingReport, 4>::new());
    let audio_ctrl = Arc::new(AudioControlChannel::new());
    let audio_blocks_counter = Arc::new(AtomicU64::new(0));
    let alsa_xruns_counter = Arc::new(AtomicU64::new(0));
    let afs_overload_flag = Arc::new(AtomicBool::new(false));
    // Frame-0 panel `HardMute` release flag: set by Core 3 after its first clean ALSA block
    // (or on pending exit) so Core 2 can lift the boot-time output mute pop-free.
    let audio_ready_flag = Arc::new(AtomicBool::new(false));
    let rt_focus = Arc::new(RtFocusWord::new(model.focus().to_rt_snapshot()));
    let shared_lamp = Arc::new(Mutex::new(LampFrame::new()));
    let shared_touch_cal = Arc::new(Mutex::new(model.config().touch_calibration));
    let shared_slice_markers = Arc::new(Mutex::new(Vec::<usize>::new()));
    let shared_dac_target = Arc::new(AtomicU32::new(
        (model.prophet6().cutoff.clamp(0.0, 1.0) * 1023.0).round() as u32,
    ));
    let is_touch_cal_active = Arc::new(AtomicBool::new(false));
    let shared_panel_cfg = Arc::new(SharedPanelConfig::from_model(&model));
    let shared_panel_cues = Arc::new(SharedPanelCues::new());
    let shared_pdjl = Arc::new(SharedProDjLink::new(
        model.pro_dj_link().enabled,
        model.pro_dj_link().sync_guard,
        model.pro_dj_link().stage_lock,
    ));
    let (ui_tx, ui_rx) = mpsc::sync_channel::<Core2Event>(UI_CHANNEL_CAPACITY);

    // 9. Launch Dedicated Non-RT Pro DJ Link `BeatGrid` Thread.
    let pdjl_handle = spawn_prodjlink_thread(
        model.bpm_x100(),
        Arc::clone(&shared_pdjl),
        Arc::clone(&pdjl_audio_ring),
        Arc::clone(&shutdown),
        headless,
    );

    // 10. Launch Thread 1 — Core 3 (`audio-rt` via `sp16_audio::spawn_rt_thread`).
    let audio_shutdown = Arc::clone(&shutdown);
    let audio_ui_ring = Arc::clone(&ui_audio_ring);
    let audio_panel_ring = Arc::clone(&panel_audio_ring);
    let audio_midi_ring = Arc::clone(&midi_audio_ring);
    let audio_pdjl_ring = Arc::clone(&pdjl_audio_ring);
    let audio_tel_ring = Arc::clone(&telemetry_ring);
    let audio_midi_out = Arc::clone(&shared_midi_out_ring);
    let audio_ping_ring = Arc::clone(&ping_report_ring);
    let audio_ctrl_rx = Arc::clone(&audio_ctrl);
    let audio_clap_pool = engine.clap_pool.clone();
    let audio_retired_ring = Arc::new(RtRing::<RetiredObject, 128>::new());
    let audio_bpm_ring = Arc::new(RtRing::<
        [f32; BPM_BLOCK_DOWNSAMPLED_SAMPLES],
        BPM_ANALYSIS_RING_CHUNKS,
    >::new());
    let audio_rt_latency_ring = Arc::new(RtRing::<u32, 1024>::new());
    let audio_rt_max_us = Arc::new(AtomicU64::new(0));
    let core0_clap_pool = Arc::clone(&audio_clap_pool);
    let core0_retired_ring = Arc::clone(&audio_retired_ring);
    let core0_bpm_ring = Arc::clone(&audio_bpm_ring);
    let core0_rt_latency_ring = Arc::clone(&audio_rt_latency_ring);
    let core0_rt_max_us = Arc::clone(&audio_rt_max_us);
    let audio_blocks = Arc::clone(&audio_blocks_counter);
    let audio_xruns = Arc::clone(&alsa_xruns_counter);
    let audio_afs_over = Arc::clone(&afs_overload_flag);
    let audio_ready = Arc::clone(&audio_ready_flag);

    let audio_handle = spawn_rt_thread(
        RtThreadConfig::for_role(RtThreadRole::AudioRt),
        move |rep| {
            let _ = hw_rt_set_fifo(95);
            let mut tdm_pcm = [0i16; AUDIO_BLOCK_FRAMES * TDM_CHANNELS];
            let mut phones_s24 = [0i32; AUDIO_BLOCK_FRAMES * 2];
            let mut line_in_s24 = [0i32; AUDIO_BLOCK_FRAMES * 2];
            let mut p6_send_s24 = [0i32; AUDIO_BLOCK_FRAMES * 2];
            let mut p6_ret_s24 = [0i32; AUDIO_BLOCK_FRAMES * 2];
            let mut line_in_l = [0.0f32; AUDIO_BLOCK_FRAMES];
            let mut line_in_r = [0.0f32; AUDIO_BLOCK_FRAMES];
            let mut p6_ret_l = [0.0f32; AUDIO_BLOCK_FRAMES];
            let mut p6_ret_r = [0.0f32; AUDIO_BLOCK_FRAMES];
            // Deterministic per-stream TPDF dither states (decorrelated across streams).
            let mut tdm_dither = TpdfDither::seeded(TPDF_SEED_TDM);
            let mut phones_dither = TpdfDither::seeded(TPDF_SEED_PHONES);
            let mut p6_send_dither = TpdfDither::seeded(TPDF_SEED_P6_SEND);
            let mut audio_first_clean_block = false;
            let mut last_ping_reported: Option<Prophet6PingReport> = engine.prophet6.last_ping();

            while !audio_shutdown.load(Ordering::Acquire) {
                let block_t0 = Instant::now();
                audio_ctrl_rx.drain_into(&mut engine);

                while let Some(cmd) = audio_ui_ring.try_pop() {
                    engine.apply_command(cmd);
                }
                while let Some(cmd) = audio_panel_ring.try_pop() {
                    engine.apply_command(cmd);
                }
                while let Some(cmd) = audio_midi_ring.try_pop() {
                    engine.apply_command(cmd);
                }
                while let Some(cmd) = audio_pdjl_ring.try_pop() {
                    engine.apply_command(cmd);
                }

                // Read 2x ak4452 capture streams (Line In `0c` & Prophet-6 Return `1c`) when open.
                let mut p6_peak = 0.0f32;
                if ak4452_streams_open {
                    if let Some(alsa) = hw_alsa.as_mut() {
                        if let Ok(x) =
                            alsa.read_ak4452_linein(&mut line_in_s24, AUDIO_BLOCK_FRAMES as u32)
                        {
                            if x > 0 {
                                audio_xruns.fetch_add(u64::from(x), Ordering::Relaxed);
                            }
                            let _ =
                                unpack_stereo_s24_le(&line_in_s24, &mut line_in_l, &mut line_in_r);
                        } else {
                            line_in_l.fill(0.0);
                            line_in_r.fill(0.0);
                        }
                        if let Ok(x) =
                            alsa.read_ak4452_p6_return(&mut p6_ret_s24, AUDIO_BLOCK_FRAMES as u32)
                        {
                            if x > 0 {
                                audio_xruns.fetch_add(u64::from(x), Ordering::Relaxed);
                            }
                            p6_peak =
                                unpack_stereo_s24_le(&p6_ret_s24, &mut p6_ret_l, &mut p6_ret_r);
                        } else {
                            p6_ret_l.fill(0.0);
                            p6_ret_r.fill(0.0);
                        }
                    }
                } else {
                    line_in_l.fill(0.0);
                    line_in_r.fill(0.0);
                    p6_ret_l.fill(0.0);
                    p6_ret_r.fill(0.0);
                }
                audio_afs_over.store(p6_peak >= 0.95, Ordering::Relaxed);

                // Full 5-stream Triple-SSI DSP processing block!
                // Forward retired resources + BPM chunks to shared off-RT rings (Core 0) without dropping on Core 3.
                while let Some(obj) = engine.pop_retired() {
                    let _ = audio_retired_ring.try_push(obj);
                }
                while let Some(chunk) = engine.pop_bpm_analysis_chunk() {
                    let _ = audio_bpm_ring.try_push(chunk);
                }

                let out = engine.process_block_io(&line_in_l, &line_in_r, &p6_ret_l, &p6_ret_r);
                pack_tdm16_s16le(out, &mut tdm_pcm, &mut tdm_dither);
                if ak4452_streams_open {
                    pack_stereo_s24_le(&out.cue_l, &out.cue_r, &mut phones_s24, &mut phones_dither);
                    pack_stereo_s24_le(
                        &out.p6_send_l,
                        &out.p6_send_r,
                        &mut p6_send_s24,
                        &mut p6_send_dither,
                    );
                }
                let block_us = block_t0.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
                audio_rt_max_us.fetch_max(u64::from(block_us), Ordering::Relaxed);
                let _ = audio_rt_latency_ring.try_push(block_us);

                // Write 3x playback streams (`ak4458` TDM16 + `ak4452` Phones `0p` + `ak4452` P6 Send `1p`).
                let mut block_written_clean = false;
                if let Some(alsa) = hw_alsa.as_mut() {
                    if ak4452_streams_open {
                        if let Ok(x) =
                            alsa.write_ak4452_p6_send(&p6_send_s24, AUDIO_BLOCK_FRAMES as u32)
                        {
                            if x > 0 {
                                audio_xruns.fetch_add(u64::from(x), Ordering::Relaxed);
                            }
                        }
                        if let Ok(x) =
                            alsa.write_ak4452_phones(&phones_s24, AUDIO_BLOCK_FRAMES as u32)
                        {
                            if x > 0 {
                                audio_xruns.fetch_add(u64::from(x), Ordering::Relaxed);
                            }
                        }
                    }
                    match alsa.write_tdm16(&tdm_pcm, AUDIO_BLOCK_FRAMES as u32) {
                        Ok(xruns) if xruns > 0 => {
                            audio_xruns.fetch_add(u64::from(xruns), Ordering::Relaxed);
                            block_written_clean = true;
                        }
                        Ok(_) => {
                            block_written_clean = true;
                        }
                        Err(_) => {
                            let _ = hw_sleep_us(AUDIO_HEADLESS_SLEEP_US);
                        }
                    }
                } else {
                    // Paced headless audio clock: every completed block is clean.
                    block_written_clean = true;
                    let _ = hw_sleep_us(AUDIO_HEADLESS_SLEEP_US);
                }

                // Flag `audio_ready` after the first cleanly written block so Core 2 can
                // release the frame-0 panel `HardMute` pop-free (Task H-02 boot contract).
                if !audio_first_clean_block && block_written_clean {
                    audio_first_clean_block = true;
                    audio_ready.store(true, Ordering::Release);
                }

                // Drain RT MIDI Out events into shared ring for Core 2 DIN/USB MIDI TX.
                while let Some(midi_ev) = engine.pop_midi_out() {
                    if audio_midi_out.try_push(midi_ev).is_err() {
                        let _ = audio_midi_out.try_pop();
                        let _ = audio_midi_out.try_push(midi_ev);
                    }
                }

                // Publish newly completed hardware Prophet-6 ping calibration report back to Core 0!
                let cur_ping = engine.prophet6.last_ping();
                if cur_ping != last_ping_reported {
                    last_ping_reported = cur_ping;
                    if let Some(report) = cur_ping {
                        let _ = audio_ping_ring.try_push(report);
                    }
                }

                audio_blocks.fetch_add(1, Ordering::Relaxed);
                let tel = *engine.last_telemetry();
                if audio_tel_ring.try_push(tel).is_err() {
                    let _ = audio_tel_ring.try_pop();
                    let _ = audio_tel_ring.try_push(tel);
                }
            }

            // Release the frame-0 panel `HardMute` on pending exit too (never stuck muted),
            // then close ALSA in strict RED-09 slave-first order on Drop
            // (`ak4452,1c -> 1p -> 0c -> 0p -> ak4458,0p`)!
            audio_ready.store(true, Ordering::Release);
            drop(hw_alsa);
            rep
        },
    )
    .map_err(|e| format!("failed to spawn Core 3 audio-rt thread: {e:?}"))?;

    // 10b. Launch Core 2 `sp16-midi` (`SCHED_FIFO 75` + bounded `2.5 ms` sleep).
    //      ALL RawMIDI hotplug rescan, DIN/USB classification, MIDI IN parsing/routing, and
    //      MIDI OUT ring draining live here so the Panel `FIFO 90` thread performs ZERO
    //      `/dev/snd/` scanning or MIDI I/O (`ADR-V3 §3.1` Core 2 `MidiIo` role).
    let midi_shutdown = Arc::clone(&shutdown);
    let midi_cmd_tx = Arc::clone(&midi_audio_ring);
    let midi_out_rx = Arc::clone(&shared_midi_out_ring);
    let midi_focus = Arc::clone(&rt_focus);
    let midi_cfg_shared = Arc::clone(&shared_panel_cfg);

    let midi_handle = spawn_rt_thread(RtThreadConfig::for_role(RtThreadRole::MidiIo), move |rep| {
        let _ = hw_rt_set_fifo(75);

        let mut midi_parser = RawMidiParser::new();
        let mut midi_filter = StaleMidiFilter::new();
        let mut midi_ports: Vec<MidiPortHandle> = Vec::new();
        if !headless {
            rescan_rawmidi_ports(&mut midi_ports);
            eprintln!(
                "sp16live: sp16-midi thread active ({} RawMIDI ports, {} DIN)",
                midi_ports.len(),
                midi_ports.iter().filter(|p| !p.is_usb).count()
            );
        }
        let mut midi_buf = [0u8; 64];
        let mut midi_msg_start_us: Option<u64> = None;
        let mut midi_clock_prev_us: u64 = 0;
        let mut midi_clock_ema_us: f64 = 0.0;
        let mut midi_rack_sends: [(f32, f32); RACK_COUNT] = [(0.0, 0.0); RACK_COUNT];
        let mut midi_out_batch: Vec<MidiOutEvent> = Vec::with_capacity(256);
        let mut tick_count: u32 = 0;
        let start_instant = Instant::now();

        while !midi_shutdown.load(Ordering::Acquire) {
            let focus_snap = midi_focus.load();

            // Hotplug rescan every ~2 s (`/dev/snd/` never touched from the panel thread!).
            tick_count = tick_count.wrapping_add(1);
            if !headless && (tick_count % MIDI_RESCAN_INTERVAL_TICKS) == 0 {
                rescan_rawmidi_ports(&mut midi_ports);
            }
            let midi_cfg = midi_cfg_shared.midi_config();

            // MIDI IN: read, timestamp, parse, stale-filter, and route to Core 3.
            for port in &mut midi_ports {
                if port.dead {
                    continue;
                }
                let rx_enabled = if port.domain == sp16_core::midi::MidiPortDomain::DinSerial {
                    midi_cfg.din_in
                } else {
                    midi_cfg.usb_b_in
                };
                if !rx_enabled {
                    continue;
                }
                match port.file.read(&mut midi_buf) {
                    Ok(n) => {
                        let read_ts_us = start_instant
                            .elapsed()
                            .as_micros()
                            .min(u128::from(u64::MAX))
                            as u64;
                        for (byte_idx, &byte) in midi_buf[..n].iter().enumerate() {
                            if (0x80..0xF8).contains(&byte) {
                                // Record real arrival timestamp of the message's status byte.
                                let byte_offset_us = (byte_idx as u64).saturating_mul(320);
                                midi_msg_start_us = Some(read_ts_us.saturating_sub(byte_offset_us));
                            }
                            let Some(msg) = midi_parser.feed(byte) else {
                                continue;
                            };
                            let event_ts_us = midi_msg_start_us.take().unwrap_or(read_ts_us);
                            let dispatch_now_us = start_instant
                                .elapsed()
                                .as_micros()
                                .min(u128::from(u64::MAX))
                                as u64;
                            let Some(fresh) = midi_filter.filter(msg, event_ts_us, dispatch_now_us)
                            else {
                                continue;
                            };
                            route_incoming_midi_with_transport(
                                fresh,
                                focus_snap.selected_track,
                                midi_cfg.clock_rx,
                                midi_cfg.transport_rx,
                                dispatch_now_us,
                                &mut midi_clock_prev_us,
                                &mut midi_clock_ema_us,
                                &mut midi_rack_sends,
                                &midi_cmd_tx,
                            );
                        }
                    }
                    Err(e)
                        if e.kind() == ErrorKind::WouldBlock
                            || e.kind() == ErrorKind::Interrupted => {}
                    Err(_) => {
                        // MIDI-01: any other read error means the port is
                        // dead/disconnected — drop it (closing the FD) and
                        // let the hotplug rescan reopen it, instead of
                        // silently keeping a stale FD on Core 2.
                        port.dead = true;
                    }
                }
            }
            let had_dead = midi_ports.iter().any(|p| p.dead);
            midi_ports.retain(|p| !p.dead);
            if had_dead {
                rescan_rawmidi_ports(&mut midi_ports);
            }

            // MIDI OUT: drain Core 3 `midi_out_ring`, order by intra-block `sample_offset`,
            // and pace distinct offsets (`<= 1,451 us` total per 64-frame block) so MIDI
            // Clock/NoteOn/NoteOff/CC/SPP preserve sample-accurate timing spacing.
            midi_out_batch.clear();
            while let Some(ev) = midi_out_rx.try_pop() {
                if midi_out_event_allowed(&ev, &midi_cfg) {
                    midi_out_batch.push(ev);
                }
            }
            if !midi_out_batch.is_empty() {
                order_midi_out_events_by_offset(&mut midi_out_batch);
                let mut prev_offset = midi_out_event_sample_offset(&midi_out_batch[0]);
                let mut elapsed_us = 0u32;
                for &ev in &midi_out_batch {
                    let offset = midi_out_event_sample_offset(&ev);
                    let wait_us = midi_out_pacing_wait_us(prev_offset, offset, elapsed_us);
                    if wait_us > 0 {
                        let _ = hw_sleep_us(wait_us);
                        elapsed_us = elapsed_us.saturating_add(wait_us);
                    }
                    prev_offset = offset;
                    let (bytes, len) = encode_midi_out_event(ev);
                    for port in &mut midi_ports {
                        if port.dead || !port.writable {
                            continue;
                        }
                        let tx_enabled =
                            if port.domain == sp16_core::midi::MidiPortDomain::DinSerial {
                                midi_cfg.din_out
                            } else {
                                midi_cfg.usb_b_out
                            };
                        if tx_enabled {
                            if let Err(e) = port.file.write(&bytes[..len]) {
                                // MIDI-01: any non-transient write error
                                // marks the port dead so it is dropped
                                // (FD closed) and rescanned on hot-plug.
                                if e.kind() != ErrorKind::WouldBlock
                                    && e.kind() != ErrorKind::Interrupted
                                {
                                    port.dead = true;
                                }
                            }
                        }
                    }
                    let had_dead = midi_ports.iter().any(|p| p.dead);
                    midi_ports.retain(|p| !p.dead);
                    if had_dead {
                        rescan_rawmidi_ports(&mut midi_ports);
                    }
                }
            }

            // Mandatory bounded sleep (`2.5 ms`, inside `[500, 10_000] us`).
            let _ = hw_sleep_us(MIDI_TICK_SLEEP_US);
        }

        rep
    })
    .map_err(|e| format!("failed to spawn Core 2 sp16-midi thread: {e:?}"))?;

    // 11. Launch Thread 2 — Core 2 (`panel-io`, `SCHED_FIFO 90` + bounded `3 ms` sleep).
    //     ZERO `/dev/snd/` scanning or MIDI I/O on this thread (all RawMIDI lives in `sp16-midi`)!
    let panel_thread_shutdown = Arc::clone(&panel_shutdown);
    let panel_standby = Arc::clone(&shutdown_standby_ack);
    let panel_cmd_tx = Arc::clone(&panel_audio_ring);
    let panel_focus = Arc::clone(&rt_focus);
    let panel_lamp = Arc::clone(&shared_lamp);
    let panel_tcal = Arc::clone(&shared_touch_cal);
    let panel_slices = Arc::clone(&shared_slice_markers);
    let panel_dac_target = Arc::clone(&shared_dac_target);
    let panel_tcal_active = Arc::clone(&is_touch_cal_active);
    let panel_cfg = Arc::clone(&shared_panel_cfg);
    let panel_cues = Arc::clone(&shared_panel_cues);
    let panel_audio_ready = Arc::clone(&audio_ready_flag);
    let panel_ui_tx: SyncSender<Core2Event> = ui_tx;

    let panel_handle = spawn_rt_thread(
        RtThreadConfig::for_role(RtThreadRole::PanelSpi),
        move |rep| {
            let _ = hw_rt_set_fifo(90);

            let router = InputRouter::new();
            let mut power_debouncer = PowerKeyDebouncer::new();
            let mut button_edges = ButtonEdgeTracker::new();
            let mut gesture_fsm = PanelGestureState::new();
            let mut encoder_tracker = EncoderDeltaTracker::new();
            let mut encoder_accel = [EncoderAccel::new(); 7];
            let mut lamp_schedule = LampSchedule::new();
            let mut last_lamp_tx = LampFrame::new();
            let mut step_debounce = StepDebounce::new();
            let mut power_hold_guard = TimedHoldGuard::usb_stop_eject();
            let mut eject_hold_guard = TimedHoldGuard::shift_usb_stop_rescan();
            let mut pad_mode_hold = PadModeHoldState::new(PadMode::TrackTrigger);
            let mut _track_length_anchor = TrackLengthAnchor::new(0, 15);
            let mut pad_tracker = PadVelocityTracker::new();
            let mut pot_hysteresis = PanelPotHysteresis::new();

            let initial_cal = panel_tcal
                .try_lock()
                .map(|g| *g)
                .unwrap_or_else(|_| TouchCalibration::factory_default());
            let mut touch_debouncer = Dsx1128Debouncer::new(initial_cal);

            let mut shift_held = false;
            let mut erase_held_active = false;
            let mut strip_was_touching = false;
            let mut last_strip_pos = 64u8;
            let mut repeat_last_trig_ms = 0u64;
            let mut dac_current = 3276.0f32;
            let mut last_dac_sent: Option<u16> = None;
            // Frame-0 `HardMute`: every transmitted panel frame starts fully muted
            // (`TX[102]=1`, all-dark LEDs) until Core 3 `audio-rt` flags `audio_ready`
            // after its first clean ALSA block (or on pending exit), then releases
            // smoothly via a short LED fade-in ramp (pop-free boot).
            let mut startup_hard_mute = true;
            let mut startup_release_ramp: u32 = 0;
            let start_instant = Instant::now();

            let mut last_touch_pt = TouchPoint::new_clamped(0, 0);
            let mut edge_scratch: [Option<ButtonEdge>; 36] = [None; 36];
            let mut lp_scratch: [Option<PanelGestureEvent>; 4] = [None; 4];
            let mut pad_scratch: [Option<PadEvent>; 16] = [None; 16];
            let mut cached_xy_fx: sp16_model::XyFxParams =
                panel_cfg.xy_fx.try_lock().map(|g| *g).unwrap_or_default();
            let mut cached_touch_strip: sp16_model::TouchStripConfig = panel_cfg
                .touch_strip
                .try_lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let mut cached_track_sends: [(f32, f32); RACK_COUNT * TRACK_COUNT] = panel_cfg
                .track_sends
                .try_lock()
                .map(|g| *g)
                .unwrap_or([(0.0, 0.0); RACK_COUNT * TRACK_COUNT]);

            while !panel_thread_shutdown.load(Ordering::Acquire) {
                let focus_snap = panel_focus.load();
                let now_us = start_instant
                    .elapsed()
                    .as_micros()
                    .min(u128::from(u64::MAX)) as u64;
                let now_ms = now_us / 1_000;
                let seq_page = panel_cfg.seq_page.load(Ordering::Relaxed).min(3);
                let rack_layer_view = panel_cfg.rack_layer_view.load(Ordering::Relaxed);
                let live_rec_armed = panel_cfg.live_rec_armed.load(Ordering::Relaxed);
                let rename_or_color_ctx = panel_cfg.rename_or_color_ctx.load(Ordering::Relaxed);

                // A. Front Panel SPI (ECSPI1 CS1, 128 B @ 3 ms, XREADY2 gated inside HwPanel::xfer).
                if let Some(panel) = hw_panel.as_mut() {
                    let mut lamp = panel_lamp
                        .try_lock()
                        .map(|g| *g)
                        .unwrap_or_else(|_| LampFrame::new());

                    // Frame-0 `HardMute` overlay (mute amps while Core 3 warms up).
                    if startup_hard_mute {
                        if panel_audio_ready.load(Ordering::Acquire)
                            || panel_thread_shutdown.load(Ordering::Acquire)
                        {
                            // Smooth release: fade LED brightness in from 25% over
                            // `STARTUP_MUTE_RELEASE_TICKS` (~24 ms) while clearing `TX[102]`.
                            startup_release_ramp = startup_release_ramp.saturating_add(1);
                            if startup_release_ramp >= STARTUP_MUTE_RELEASE_TICKS {
                                startup_hard_mute = false;
                            } else {
                                let t = f32::from(startup_release_ramp.min(u8::MAX as u32) as u8)
                                    / f32::from(
                                        STARTUP_MUTE_RELEASE_TICKS.min(u8::MAX as u32) as u8
                                    );
                                let scale = 0.25 + 0.75 * t;
                                for rgb in lamp.pads_rgb.iter_mut().chain(lamp.step_rgb.iter_mut())
                                {
                                    for ch in rgb.iter_mut() {
                                        *ch = ((f32::from(*ch) * scale).round()) as u8;
                                    }
                                }
                            }
                        } else {
                            // Hold the boot mute: all-dark fail-safe frame with `TX[102]=1`.
                            lamp.pads_rgb = [[0; 3]; 16];
                            lamp.step_rgb = [[0; 3]; 16];
                            lamp.mono_leds = [0; 5];
                            lamp.button_leds = 0;
                            lamp.dim_flags = [0; 3];
                            lamp.hard_mute = true;
                        }
                    }

                    let dirty = lamp != last_lamp_tx;
                    if dirty {
                        lamp_schedule.mark_dirty();
                    }
                    if lamp.hard_mute || lamp.standby_req {
                        lamp_schedule.force_resend();
                    }
                    let send_now = lamp_schedule.should_send(now_ms);
                    let tx_lamp = if send_now {
                        last_lamp_tx = lamp;
                        lamp_schedule.record_sent(now_ms);
                        lamp
                    } else {
                        last_lamp_tx
                    };
                    let tx_bytes = PanelTxFrame::from_lamp_frame(&tx_lamp).seal();
                    let mut rx_bytes = [0u8; PANEL_FRAME_LEN];

                    if panel.xfer(&tx_bytes, &mut rx_bytes).is_ok() {
                        let parsed_rx = match PanelRxFrame::parse(&rx_bytes) {
                            Ok(rx) => Some(rx),
                            Err(sp16_core::PanelRxError::CrcMismatch { .. }) => {
                                panel_cues.record_panel_crc_error();
                                None
                            }
                            Err(_) => None,
                        };
                        if let Some(rx) = parsed_rx {
                            // 1. Active-LOW POWER key (`RX[5] bit 4`, >= 50 ms debounce, >= 1500 ms -> PowerSheet).
                            if power_debouncer.update_3ms(&rx) == PowerKeyEvent::PowerSheetRequested
                            {
                                let _ = panel_ui_tx.try_send(Core2Event::Ui(UiMsg::OpenPowerSheet));
                            }

                            // 2. All 37 active-LOW tactile buttons via `ButtonEdgeTracker` + `PanelGestureState`.
                            let (edge_count, shift_change) =
                                button_edges.update(&rx, &mut edge_scratch);
                            if let Some(next_shift) = shift_change {
                                shift_held = next_shift;
                                let _ = panel_ui_tx
                                    .try_send(Core2Event::Ui(UiMsg::SetShift(shift_held)));
                            }
                            let active_mods = if shift_held {
                                modifier::SHIFT
                            } else {
                                modifier::NONE
                            };
                            let pad_mode = focus_snap.pad_mode;

                            for edge in edge_scratch[..edge_count].iter().flatten().copied() {
                                // Instant combo: HOLD PATTERN + Step(0..15) -> Queue Pattern!
                                if edge.pressed {
                                    if let ControlId::StepBtn(step_local) = edge.control {
                                        if gesture_fsm.is_held_modifier(ControlId::PatternBtn) {
                                            gesture_fsm.consume_modifier(ControlId::PatternBtn);
                                            gesture_fsm.consume_modifier(edge.control);
                                            let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                                UiMsg::QueuePattern(step_local),
                                            ));
                                            continue;
                                        }
                                    }
                                    if let ControlId::BarBtn(bar_idx) = edge.control {
                                        dispatch_bar_button(bar_idx, shift_held, &panel_ui_tx);
                                        continue;
                                    }
                                }

                                if let Some(gest) = gesture_fsm.on_edge(edge, now_ms) {
                                    dispatch_panel_gesture(
                                        gest,
                                        &router,
                                        active_mods,
                                        pad_mode,
                                        shift_held,
                                        seq_page,
                                        focus_snap.focused_rack,
                                        &panel_ui_tx,
                                    );
                                }
                            }

                            // Poll LongPresses (`>= 600 ms`, never on `HomeBtn`).
                            let lp_count = gesture_fsm.poll_long_presses(now_ms, &mut lp_scratch);
                            for gest in lp_scratch[..lp_count].iter().flatten().copied() {
                                dispatch_panel_gesture(
                                    gest,
                                    &router,
                                    active_mods,
                                    pad_mode,
                                    shift_held,
                                    seq_page,
                                    focus_snap.focused_rack,
                                    &panel_ui_tx,
                                );
                            }

                            // HOLD BACK (Erase) while LiveRec armed -> LiveRec erase mode.
                            let next_erase = live_rec_armed
                                && gesture_fsm.held_duration_ms(ControlId::BackBtn, now_ms)
                                    >= GESTURE_HOLD_MS;
                            if next_erase != erase_held_active {
                                erase_held_active = next_erase;
                                let _ = panel_cmd_tx
                                    .try_push(RtCommand::SetLiveRecEraseHeld(next_erase));
                            }

                            // 3. 7 Cumulative Rotary Encoders via `EncoderDeltaTracker` + `EncoderAccel`.
                            let raw_deltas = encoder_tracker.update_from_rx(&rx);
                            let held_step = gesture_fsm.held_step();
                            // StepDebounce on step key edges.
                            let mut raw_step_mask = 0u16;
                            for s in 0..16u8 {
                                if gesture_fsm.is_down(ControlId::StepBtn(s)) {
                                    raw_step_mask |= 1u16 << s;
                                }
                            }
                            let _ = step_debounce.feed(raw_step_mask, now_ms as u32);
                            // TimedHoldGuard tracking for power/eject holds.
                            let power_pressed = gesture_fsm.is_down(ControlId::PowerKey);
                            let _ = power_hold_guard.update(power_pressed, 3);
                            let eject_pressed = gesture_fsm.is_down(ControlId::UsbStopBtn);
                            let _ = eject_hold_guard.update(eject_pressed, 3);
                            pad_mode_hold.tick(0);
                            for (col, &raw_delta) in raw_deltas[..6].iter().enumerate() {
                                if raw_delta != 0 {
                                    let accel_delta = if shift_held {
                                        raw_delta as i32
                                    } else {
                                        encoder_accel[col].accelerate(raw_delta as i8, now_ms, 256)
                                    };
                                    if let Some(step_local) = held_step {
                                        // HOLD STEP + Turn Knob -> Relative Step Parameter Lock accumulation!
                                        gesture_fsm
                                            .consume_modifier(ControlId::StepBtn(step_local));
                                        let abs_step = seq_page * 16 + step_local;
                                        let _ = panel_ui_tx.try_send(Core2Event::AdjustStepPLock {
                                            step: abs_step,
                                            param_idx: col as u8,
                                            delta: accel_delta as i16,
                                            fine: shift_held,
                                        });
                                    } else {
                                        let _ =
                                            panel_ui_tx.try_send(Core2Event::Ui(UiMsg::TurnKnob {
                                                col: col as u8,
                                                delta: accel_delta as i16,
                                            }));
                                    }
                                }
                            }
                            if raw_deltas[6] != 0 {
                                let accel_sel = if shift_held {
                                    raw_deltas[6] as i32
                                } else {
                                    encoder_accel[6].accelerate(raw_deltas[6] as i8, now_ms, 64)
                                };
                                let step = accel_sel.clamp(-127, 127) as i8;
                                let _ =
                                    panel_ui_tx.try_send(Core2Event::Ui(UiMsg::SelectorStep(step)));
                            }

                            // 4. 16 FSR Pads via `PadVelocityTracker` (Mode-Aware + Aftertouch + NoteOff).
                            let _ = pad_tracker.update_from_rx(&rx, &mut pad_scratch);
                            let rack = focus_snap.focused_rack;
                            for ev in pad_scratch.iter().flatten().copied() {
                                match ev {
                                    PadEvent::NoteOn { pad, velocity } => {
                                        // SUR-02: `SHIFT + Pad 1..16` is a no-op outside
                                        // Rename/Color context (prevents accidental triggers).
                                        if !pad_noteon_allowed(shift_held, rename_or_color_ctx) {
                                            continue;
                                        }
                                        panel_cues.record_pad_hit(pad, velocity);

                                        // Check 1-hand physical hold modifiers first!
                                        if gesture_fsm.is_held_modifier(ControlId::SceneBtn) {
                                            gesture_fsm.consume_modifier(ControlId::SceneBtn);
                                            let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                                UiMsg::SelectMiniRack(RackId::clamped(pad)),
                                            ));
                                            continue;
                                        }
                                        if gesture_fsm.is_held_modifier(ControlId::TrackBtn) {
                                            gesture_fsm.consume_modifier(ControlId::TrackBtn);
                                            let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                                UiMsg::SelectTrack(TrackId::clamped(pad)),
                                            ));
                                            continue;
                                        }
                                        if gesture_fsm.is_held_modifier(ControlId::MuteBtn) {
                                            gesture_fsm.consume_modifier(ControlId::MuteBtn);
                                            dispatch_hold_mute_pad(
                                                rack_layer_view,
                                                pad,
                                                &panel_ui_tx,
                                            );
                                            continue;
                                        }

                                        if focus_snap.pads_captured {
                                            continue;
                                        }

                                        // Respect `rack_layer_view` / `RackSelect` / `Scene` mode.
                                        if rack_layer_view
                                            || matches!(
                                                pad_mode,
                                                PadMode::RackSelect | PadMode::Scene
                                            )
                                        {
                                            let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                                UiMsg::SelectMiniRack(RackId::clamped(pad)),
                                            ));
                                            continue;
                                        }

                                        // Silent track-select mode (`pads_silent`).
                                        if focus_snap.pads_silent {
                                            let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                                UiMsg::SelectTrack(TrackId::clamped(pad)),
                                            ));
                                            continue;
                                        }

                                        match pad_mode {
                                            PadMode::Mute => {
                                                let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                                    UiMsg::ToggleTrackMute(TrackId::clamped(pad)),
                                                ));
                                            }
                                            PadMode::Pattern => {
                                                let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                                    UiMsg::QueuePattern(pad),
                                                ));
                                            }
                                            PadMode::Slice => {
                                                let sel_t = focus_snap.selected_track;
                                                if let Ok(markers) = panel_slices.try_lock() {
                                                    // 64-slice access across 4 banks via BAR 1..4 (`seq_page`).
                                                    let idx = usize::from(seq_page) * TRACK_COUNT
                                                        + usize::from(pad);
                                                    if let Some(&start_f) = markers.get(idx) {
                                                        let end_f = markers
                                                            .get(idx + 1)
                                                            .copied()
                                                            .unwrap_or(0);
                                                        let _ = panel_cmd_tx.try_push(
                                                            RtCommand::SetTrackRegion {
                                                                rack,
                                                                track: sel_t,
                                                                region: SliceRegion {
                                                                    start_frame: start_f,
                                                                    end_frame: end_f,
                                                                    loop_start: start_f,
                                                                },
                                                            },
                                                        );
                                                    }
                                                }
                                                let _ = panel_cmd_tx.try_push(
                                                    RtCommand::TriggerTrack {
                                                        rack,
                                                        track: sel_t,
                                                        velocity,
                                                        pitch_semitones: 0,
                                                        sample_offset: 0,
                                                    },
                                                );
                                            }
                                            PadMode::Chromatic => {
                                                let _ = panel_cmd_tx.try_push(
                                                    RtCommand::TriggerScalePad {
                                                        rack,
                                                        track: focus_snap.selected_track,
                                                        pad_index: pad,
                                                        velocity,
                                                    },
                                                );
                                            }
                                            PadMode::StepSelect => {
                                                let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                                    UiMsg::ToggleSeqStep(seq_page * 16 + pad),
                                                ));
                                            }
                                            PadMode::TrackTrigger
                                            | PadMode::Scene
                                            | PadMode::RackSelect => {
                                                let track = TrackId::clamped(pad);
                                                if live_rec_armed {
                                                    let _ = panel_cmd_tx.try_push(
                                                        RtCommand::RecordPadHit {
                                                            rack,
                                                            track,
                                                            velocity,
                                                            pitch_semitones: 0,
                                                        },
                                                    );
                                                } else {
                                                    let _ = panel_cmd_tx.try_push(
                                                        RtCommand::TriggerTrack {
                                                            rack,
                                                            track,
                                                            velocity,
                                                            pitch_semitones: 0,
                                                            sample_offset: 0,
                                                        },
                                                    );
                                                }
                                                let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                                    UiMsg::TapMatrixCell(pad),
                                                ));
                                            }
                                        }
                                    }
                                    PadEvent::Aftertouch { .. } | PadEvent::NoteOff { .. } => {
                                        dispatch_pad_aftertouch_or_noteoff(
                                            ev,
                                            rack,
                                            focus_snap.selected_track,
                                            pad_mode,
                                            rack_layer_view,
                                            focus_snap.pads_captured,
                                            focus_snap.pads_silent,
                                            &panel_cmd_tx,
                                        );
                                    }
                                }
                            }

                            // 5. All 3 Analog Potentiometers via `parse_panel_rx_pots` + deadband hysteresis
                            //    (`RX[0x26..0x2B]`: `DSF_DRIVE`, `MAIN_VOLUME`, `DSF_HP_CUTOFF`).
                            dispatch_panel_pots(
                                &mut pot_hysteresis,
                                rx.raw_bytes(),
                                &panel_ui_tx,
                                &panel_cmd_tx,
                                &panel_dac_target,
                            );

                            // 6. DSX1128 4-wire resistive touch (`Down`, `Move`, `Up` -> fluid dragging!).
                            if let Ok(cal_guard) = panel_tcal.try_lock() {
                                touch_debouncer.set_calibration(*cal_guard);
                            }
                            let raw_touch = rx.raw_touch();
                            let tcal_mode = panel_tcal_active.load(Ordering::Acquire);
                            match touch_debouncer.process(raw_touch) {
                                TouchEvent::Down(pt) => {
                                    last_touch_pt = pt;
                                    if tcal_mode {
                                        let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                            UiMsg::TouchCalRawSample(raw_touch),
                                        ));
                                    } else {
                                        let _ = panel_ui_tx
                                            .try_send(Core2Event::Ui(UiMsg::TouchDown(pt)));
                                    }
                                }
                                TouchEvent::Move(pt) => {
                                    last_touch_pt = pt;
                                    if !tcal_mode {
                                        let _ = panel_ui_tx
                                            .try_send(Core2Event::Ui(UiMsg::TouchMove(pt)));
                                    }
                                }
                                TouchEvent::Up => {
                                    if !tcal_mode {
                                        let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                            UiMsg::TouchUp(last_touch_pt),
                                        ));
                                    }
                                }
                                TouchEvent::None => {}
                            }
                        }
                    }
                }

                // B. AD7147 Capacitive Touch Strip across ALL 5 modes (`Pitch`, `Repeat`, `Scratch`, `User1`, `User2`, `Hold`).
                if let Some(strip) = hw_strip.as_mut() {
                    if let Ok((pos, contact)) = strip.read_pos() {
                        let mode =
                            TouchStripMode::from_u8(panel_cfg.strip_mode.load(Ordering::Relaxed));
                        let hold = panel_cfg.strip_hold.load(Ordering::Relaxed);
                        let norm = f32::from(pos.min(127)) / 127.0;

                        if contact {
                            let just_touched = !strip_was_touching;
                            let pos_changed = pos != last_strip_pos;
                            strip_was_touching = true;
                            last_strip_pos = pos;
                            panel_cues.strip_pos.store(pos.min(127), Ordering::Relaxed);

                            if panel_cfg.xy_strip_enabled.load(Ordering::Relaxed) {
                                if let Ok(g) = panel_cfg.xy_fx.try_lock() {
                                    cached_xy_fx = *g;
                                }
                                let mut xy = cached_xy_fx;
                                xy.x = norm;
                                xy.touch = true;
                                let _ = panel_cmd_tx.try_push(RtCommand::SetXyFx(xy));
                            }

                            match mode {
                                TouchStripMode::Pitch => {
                                    if just_touched || pos_changed {
                                        let bend_semi = (norm * 2.0 - 1.0) * 12.0;
                                        let _ = panel_cmd_tx.try_push(RtCommand::SetTrackPitch {
                                            rack: focus_snap.focused_rack,
                                            track: focus_snap.selected_track,
                                            semitones: bend_semi,
                                            fine_cents: 0.0,
                                        });
                                        let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                            UiMsg::SetTouchStripPosition(norm),
                                        ));
                                    }
                                }
                                TouchStripMode::Repeat => {
                                    // Map strip 0..1 to repeat periods: 250, 125, 83, 62, 42 ms.
                                    let div_idx = ((norm * 4.99) as usize).min(4);
                                    const REPEAT_PERIODS_MS: [u64; 5] = [250, 125, 83, 62, 42];
                                    let period = REPEAT_PERIODS_MS[div_idx];
                                    if just_touched
                                        || now_ms.saturating_sub(repeat_last_trig_ms) >= period
                                    {
                                        repeat_last_trig_ms = now_ms;
                                        let _ = panel_cmd_tx.try_push(RtCommand::TriggerTrack {
                                            rack: focus_snap.focused_rack,
                                            track: focus_snap.selected_track,
                                            velocity: 112,
                                            pitch_semitones: 0,
                                            sample_offset: 0,
                                        });
                                    }
                                    if just_touched || pos_changed {
                                        let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                            UiMsg::SetTouchStripPosition(norm),
                                        ));
                                    }
                                }
                                TouchStripMode::Scratch => {
                                    if just_touched {
                                        let _ =
                                            panel_cmd_tx.try_push(RtCommand::ScratchTouchDown {
                                                rack: focus_snap.focused_rack,
                                                track: focus_snap.selected_track,
                                                norm_pos: norm,
                                            });
                                    } else if pos_changed {
                                        let _ =
                                            panel_cmd_tx.try_push(RtCommand::ScratchTouchMove {
                                                rack: focus_snap.focused_rack,
                                                track: focus_snap.selected_track,
                                                norm_pos: norm,
                                            });
                                    }
                                    if just_touched || pos_changed {
                                        let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                            UiMsg::SetTouchStripPosition(norm),
                                        ));
                                    }
                                }
                                TouchStripMode::User1 | TouchStripMode::User2 => {
                                    if just_touched || pos_changed {
                                        if let Ok(ts_guard) = panel_cfg.touch_strip.try_lock() {
                                            cached_touch_strip = ts_guard.clone();
                                        }
                                        if let Ok(sends_guard) = panel_cfg.track_sends.try_lock() {
                                            cached_track_sends = *sends_guard;
                                        }
                                        for target in &cached_touch_strip.user_targets {
                                            let paired = paired_track_sends(
                                                &cached_track_sends,
                                                target.rack,
                                                target.track,
                                            );
                                            if let Some(cmd) =
                                                touch_strip_target_command(target, norm, paired)
                                            {
                                                let _ = panel_cmd_tx.try_push(cmd);
                                            }
                                        }
                                        let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                            UiMsg::SetTouchStripPosition(norm),
                                        ));
                                    }
                                }
                            }
                        } else if strip_was_touching {
                            strip_was_touching = false;
                            if panel_cfg.xy_strip_enabled.load(Ordering::Relaxed) {
                                if let Ok(g) = panel_cfg.xy_fx.try_lock() {
                                    cached_xy_fx = *g;
                                }
                                let mut xy = cached_xy_fx;
                                xy.touch = false;
                                let _ = panel_cmd_tx.try_push(RtCommand::SetXyFx(xy));
                            }
                            if !hold {
                                match mode {
                                    TouchStripMode::Pitch => {
                                        let _ = panel_cmd_tx.try_push(RtCommand::SetTrackPitch {
                                            rack: focus_snap.focused_rack,
                                            track: focus_snap.selected_track,
                                            semitones: 0.0,
                                            fine_cents: 0.0,
                                        });
                                        let _ = panel_ui_tx.try_send(Core2Event::Ui(
                                            UiMsg::SetTouchStripPosition(0.5),
                                        ));
                                    }
                                    TouchStripMode::Scratch => {
                                        let _ =
                                            panel_cmd_tx.try_push(RtCommand::ScratchTouchRelease {
                                                rack: focus_snap.focused_rack,
                                                track: focus_snap.selected_track,
                                            });
                                    }
                                    TouchStripMode::Repeat
                                    | TouchStripMode::User1
                                    | TouchStripMode::User2 => {}
                                }
                            }
                        }
                    }
                }

                // Publish held modifier & strip contact cues to Core 0 `LampRules`.
                let cue_flags = u8::from(gesture_fsm.is_down(ControlId::SceneBtn))
                    | (u8::from(gesture_fsm.is_down(ControlId::TrackBtn)) << 1)
                    | (u8::from(gesture_fsm.is_down(ControlId::PatternBtn)) << 2)
                    | (u8::from(gesture_fsm.is_down(ControlId::MuteBtn)) << 3)
                    | (u8::from(strip_was_touching) << 4);
                panel_cues.flags.store(cue_flags, Ordering::Relaxed);
                panel_cues
                    .held_step
                    .store(gesture_fsm.held_step().unwrap_or(0xFF), Ordering::Relaxed);

                // C. Prophet-6 DAC7811 cutoff slew (`>= 50 ms`, `SEL_xDSF_THRU=0` held by HwDac).
                if let Some(dac) = hw_dac.as_mut() {
                    let target_raw = panel_dac_target.load(Ordering::Relaxed).min(1023) as u16;
                    let target_code = f32::from(dac7811_lut_code(target_raw));
                    dac_current = dac7811_slew_step(dac_current, target_code, 3.0, 50.0);
                    let next_code = dac_current.round().clamp(4.0, 3276.0) as u16;
                    if dac7811_should_transmit(last_dac_sent, next_code)
                        && dac.write_code(i32::from(next_code)).is_ok()
                    {
                        last_dac_sent = Some(next_code);
                    }
                }

                // D. (All bidirectional RawMIDI lives on the dedicated Core 2 `sp16-midi`
                //    `FIFO 75` thread — the Panel `FIFO 90` thread NEVER touches `/dev/snd/`.)

                // Mandatory bounded sleep (`3 ms`, inside `[500, 10_000] us` per `SP16_WDOG_CPU_SILENT`).
                let _ = hw_sleep_us(PANEL_TICK_SLEEP_US);
            }

            // Clean panel exit: `close_with_standby(is_poweroff)` guarantees `TX[102]=1` +
            // preserves `TX[103]=1` on `poweroff` (NEVER clobbering `TX[103]` with `0`!).
            if let Some(panel) = hw_panel {
                let is_poweroff = panel_standby.load(Ordering::Acquire);
                panel.close_with_standby(is_poweroff);
            }
            drop(hw_strip);
            drop(hw_dac);
            rep
        },
    )
    .map_err(|e| format!("failed to spawn Core 2 panel-io thread: {e:?}"))?;

    // 12. Thread 0 — Core 0 (`ui-main`, `SCHED_OTHER`).
    let mut bridge = ModelAudioBridge::from_model(&model);
    let mut ui_state = UiState::new();
    let mut lamp_rules = LampRules::new();
    let mut tel_agg = TelemetryAggregator::default();
    let mut storage_os_backend = LinuxStorageOsBackend::new();
    let mut live_storage_lease = StorageLease::new();
    let mut clap_registry: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();

    // Use `Gles2Runtime` with `FrameDiff` + partial dirty-rect rendering (ZERO `mark_full_screen()`!)
    // keeping `SoftwareAa` rasterizer synchronized for DRM dumb-buffer presentation & PNG captures.
    let mut gles_caps = Gles2Capabilities::probe();
    gles_caps.preferred_backend = resolve_preferred_render_backend(opts.render_backend, false);
    let mut gles_runtime = Gles2Runtime::with_capabilities(gles_caps);

    let mut latest_rt_tel = RtTelemetry::default();
    let mut last_pattern_launches_seen: u32 = 0;
    let mut seen_rt_tel = false;
    let mut pending_exit_target: Option<&'static str> = None;
    let mut captures_written = 0usize;
    let mut captured_screens = [false; 4]; // Home, Mixer, TrackView, Arranger
    let mut frames_rendered = 0u32;
    let mut boot_display_hold_released = false;
    let mut last_app_status_write = Instant::now();
    let mut rt_lat_window: Vec<u32> = Vec::with_capacity(1024);
    let mut rt_lat_cursor: usize = 0;
    let mut resume_marked_healthy = false;
    let mut last_autosave_ms = 0u64;
    let mut last_health_poll_ms = 0u64;
    let mut thermal_monitor = ThermalMonitor::new();
    let mut last_thermal_state = ThermalState::Normal;
    let mut offrt_bpm = OffRtBpmAnalyzer::new();
    let mut audio_beat_sync = AudioBeatSync::new();
    let mut beat_sync_was_enabled = model.pro_dj_link().audio_beat_sync_enabled;
    let mut clap_gui_bridge = sp16_audio::ClapGuiBridge::new(320, 240);
    let mut last_tap_tempo_ms: Option<u64> = None;
    let mut pending_event: Option<Core2Event> = None;
    let mut visual_dirty = true;
    let mut model_dirty = true;
    let mut last_rendered_telemetry_key: Option<QuantizedTelemetryKey> = None;
    let mut idle_frames_skipped: u64 = 0;
    let mut pending_dev_ctl_screenshots: Vec<String> = Vec::new();
    let mut dev_ctl_pending_ack: Option<(usize, usize, usize)> = None;
    let loop_start = Instant::now();

    // In headless-live mode, engage playback on frame 0 so Core 3 renders live Starter Kit audio
    // and real VU meter telemetry for verification!
    if headless && !model.is_playing() {
        let _ = update_ui(&mut model, &mut ui_state, UiMsg::TogglePlay);
        bridge.sync_diff(
            &model,
            &ui_audio_ring,
            &audio_ctrl,
            &clap_registry,
            &shared_dac_target,
            headless,
        );
        let _ = ui_audio_ring.try_push(RtCommand::TriggerTrack {
            rack: RackId::ZERO,
            track: TrackId::from_const(0),
            velocity: 120,
            pitch_semitones: 0,
            sample_offset: 0,
        });
        let _ = ui_audio_ring.try_push(RtCommand::TriggerTrack {
            rack: RackId::ZERO,
            track: TrackId::from_const(10),
            velocity: 105,
            pitch_semitones: 0,
            sample_offset: 0,
        });
    }

    let gles2_requested = matches!(
        opts.render_backend,
        RenderBackend::Auto | RenderBackend::Gles2
    );
    let mut force_software_backend = !gles2_requested;
    let mut run_main_loop = |presenter: &mut dyn LiveFramePresenter,
                             runtime: &mut Gles2Runtime|
     -> LiveSessionOutcome {
        'main: loop {
            let now_ms = loop_start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

            // A. Poll clean `SIGTERM` / `SIGINT` termination flag (`sp16_hal_sys::shutdown_requested`).
            if shutdown_requested() {
                eprintln!(
                    "sp16live: clean termination signal received; initiating graceful shutdown"
                );
                pending_exit_target = pending_exit_target.or(Some("menu"));
                break 'main;
            }

            // B. Mark session healthy after stable live runtime (`>= 10 s`) so `ResumeGuard` clears.
            if !resume_marked_healthy && now_ms >= RESUME_GOOD_RUNTIME_MS {
                let _ = ResumeGuard::mark_healthy(&opts.data_dir);
                resume_marked_healthy = true;
            }

            // C. Sync Pro DJ Link config & drain telemetry from dedicated `prodjlink-net` thread.
            let pdjl_cfg = *model.pro_dj_link();
            shared_pdjl.set_config(pdjl_cfg.enabled, pdjl_cfg.sync_guard, pdjl_cfg.stage_lock);
            if let Some((peer_count, master_bpm_x100, beat_phase)) = shared_pdjl.take_telemetry() {
                model.dispatch(Command::UpdateProDjLinkTelemetry {
                    peer_count,
                    master_bpm_x100,
                    beat_phase,
                });
                visual_dirty = true;
                model_dirty = true;
            }
            let steered = shared_pdjl.steered_bpm_x100.swap(0, Ordering::AcqRel);
            if (2_000..=30_000).contains(&steered) {
                model.dispatch(Command::SetBpmX100(steered as u16));
                visual_dirty = true;
                model_dirty = true;
            }

            // D. Drain completed hardware Prophet-6 ping calibration report from Core 3!
            while let Some(report) = ping_report_ring.try_pop() {
                let _ = update_ui(
                    &mut model,
                    &mut ui_state,
                    UiMsg::RunProphet6Calibration {
                        lag_samples: report.measured_lag_samples.min(usize::from(u16::MAX)) as u16,
                        signed_corr: report.signed_correlation,
                        polarity_ok: report.inverted_return_valid,
                    },
                );
                visual_dirty = true;
                model_dirty = true;
            }

            // E. In headless-live capture mode, tour key live screens so all 4 canonical screenshots
            //    are genuinely rendered by Core 0 with live Core 3 telemetry!
            if headless && opts.capture_dir.is_some() {
                match frames_rendered {
                    4 => {
                        let _ =
                            update_ui(&mut model, &mut ui_state, UiMsg::NavScreen(ScreenId::Mixer));
                    }
                    8 => {
                        let _ = update_ui(
                            &mut model,
                            &mut ui_state,
                            UiMsg::NavScreen(ScreenId::TrackView),
                        );
                    }
                    12 => {
                        let _ = update_ui(
                            &mut model,
                            &mut ui_state,
                            UiMsg::NavScreen(ScreenId::Arranger),
                        );
                    }
                    16 => {
                        let _ =
                            update_ui(&mut model, &mut ui_state, UiMsg::NavScreen(ScreenId::Home));
                    }
                    _ => {}
                }
            }

            // F0. Opt-in remote control channel (`SP16_DEV_CTL=1`; zero overhead when unset).
            if dev_ctl_enabled {
                let cmd_path = Path::new(&dev_ctl_cmd_path);
                if cmd_path.exists() {
                    match read_dev_ctl_cmd_bounded(cmd_path) {
                        Ok(content) => {
                            let _ = fs::remove_file(cmd_path);
                            let mut ok_count = 0usize;
                            let mut rejected_count = 0usize;
                            for line in content.lines() {
                                let trimmed = line.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                let Some(command) = parse_dev_ctl_line(trimmed) else {
                                    rejected_count = rejected_count.saturating_add(1);
                                    continue;
                                };
                                match command {
                                    DevCtlCommand::Screenshot(path) => {
                                        pending_dev_ctl_screenshots.push(path);
                                    }
                                    other => {
                                        model_dirty = true;
                                        visual_dirty = true;
                                        let browser_target_before = model.sample_browser().target;
                                        let selected_entry_before = model
                                            .sample_browser()
                                            .selected_entry()
                                            .map(|entry| entry.id.clone());
                                        let track_sample_before = model
                                            .track(
                                                browser_target_before.rack,
                                                browser_target_before.track,
                                            )
                                            .sample_id
                                            .clone();
                                        for fx in dispatch_dev_ctl_command(
                                            other,
                                            &mut model,
                                            &mut ui_state,
                                        ) {
                                            handle_ui_effects(
                                                fx,
                                                &opts.data_dir,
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
                                                &mut clap_quarantine_ledger,
                                                &mut pending_exit_target,
                                                headless,
                                            );
                                        }
                                        let browser_load_happened = {
                                            let browser = model.sample_browser();
                                            let target = browser.target;
                                            target == browser_target_before
                                                && browser
                                                    .selected_entry()
                                                    .filter(|entry| !entry.is_dir)
                                                    .is_some_and(|entry| {
                                                        selected_entry_before.as_deref()
                                                            == Some(entry.id.as_str())
                                                            && track_sample_before.as_deref()
                                                                != Some(entry.id.as_str())
                                                            && model
                                                                .track(target.rack, target.track)
                                                                .sample_id
                                                                .as_deref()
                                                                == Some(entry.id.as_str())
                                                    })
                                        };
                                        if browser_load_happened {
                                            load_browser_selection_into_audio(
                                                &opts.data_dir,
                                                &mut model,
                                                &budget,
                                                &audio_ctrl,
                                                &mut disk_streamers,
                                                false,
                                            );
                                        }
                                        ok_count = ok_count.saturating_add(1);
                                    }
                                }
                            }
                            dev_ctl_pending_ack = Some((ok_count, rejected_count, 0));
                        }
                        Err(_) => {
                            let _ = fs::remove_file(cmd_path);
                            let _ = write_dev_ctl_ack(
                                &dev_ctl_ack_path,
                                0,
                                0,
                                1,
                                model.active_screen(),
                                frames_rendered,
                            );
                        }
                    }
                }
            }

            // F. Drain incoming Core 2 (`panel-io`) events and execute all `UiEffects`!
            let mount_point_str = opts.data_dir.to_string_lossy().into_owned();
            while let Some(ev) = pending_event.take().or_else(|| ui_rx.try_recv().ok()) {
                visual_dirty = true;
                model_dirty = true;
                let (is_browser_load, is_browser_preview, ui_msg) = match &ev {
                    Core2Event::Ui(msg) => (
                        matches!(msg, UiMsg::BrowserLoadSelected),
                        matches!(msg, UiMsg::ToggleBrowserPreview),
                        Some(msg.clone()),
                    ),
                    _ => (false, false, None),
                };

                // Refresh real on-disk `.preset` entries when opening the Preset Browser.
                if matches!(ui_msg.as_ref(), Some(UiMsg::OpenPresetPopup)) {
                    let target = focused_track_fx_target(&model);
                    if let Some(desc) = model.fx_slot(target).and_then(|s| s.descriptor) {
                        refresh_fx_presets(&mut model, &opts.data_dir, &desc.raw().to_string());
                    }
                }

                let preset_load_intent = matches!(ui_msg.as_ref(), Some(UiMsg::LoadSelectedPreset))
                    .then(|| {
                        let target = focused_track_fx_target(&model);
                        let selected = ui_state.preset_selected_idx;
                        let entry = if selected > 0 {
                            model.fx_presets().get(selected - 1).cloned()
                        } else {
                            None
                        };
                        (target, entry)
                    });
                let preset_save_target = matches!(ui_msg.as_ref(), Some(UiMsg::SaveSelectedPreset))
                    .then(|| focused_track_fx_target(&model));
                let preset_save_as_intent =
                    if matches!(ui_msg.as_ref(), Some(UiMsg::KeyboardSubmit))
                        && ui_state.keyboard.open
                        && ui_state.keyboard.target == Some(KeyboardTarget::PresetSaveAs)
                    {
                        Some((
                            focused_track_fx_target(&model),
                            ui_state.keyboard.buffer.trim().to_owned(),
                        ))
                    } else {
                        None
                    };
                let preset_delete_entry =
                    matches!(ui_msg.as_ref(), Some(UiMsg::DeleteSelectedPreset))
                        .then(|| {
                            let selected = ui_state.preset_selected_idx;
                            if selected > 0 {
                                model.fx_presets().get(selected - 1).cloned()
                            } else {
                                None
                            }
                        })
                        .flatten();
                let preset_rename_intent = if matches!(ui_msg.as_ref(), Some(UiMsg::KeyboardSubmit))
                    && ui_state.keyboard.open
                    && ui_state.keyboard.target == Some(KeyboardTarget::PresetRename)
                {
                    let selected = ui_state.preset_selected_idx;
                    let entry = if selected > 0 {
                        model.fx_presets().get(selected - 1).cloned()
                    } else {
                        None
                    };
                    Some((entry, ui_state.keyboard.buffer.trim().to_owned()))
                } else {
                    None
                };

                let fx = apply_core2_event(ev, &mut model, &mut ui_state);

                if let Some((target, entry)) = preset_load_intent {
                    finish_live_preset_load(
                        &opts.data_dir,
                        &mut model,
                        &mut ui_state,
                        target,
                        entry,
                    );
                }
                if let Some(target) = preset_save_target {
                    finish_live_preset_save(&opts.data_dir, &mut model, &mut ui_state, target);
                }
                if let Some((target, name)) = preset_save_as_intent {
                    if !name.is_empty() {
                        finish_live_preset_save_as(
                            &opts.data_dir,
                            &mut model,
                            &mut ui_state,
                            target,
                            &name,
                        );
                    }
                }
                if fx.request_preset_delete {
                    finish_live_preset_delete(
                        &opts.data_dir,
                        &mut model,
                        &mut ui_state,
                        preset_delete_entry,
                    );
                }
                if let Some((entry, new_name)) = preset_rename_intent {
                    if fx.request_preset_rename {
                        finish_live_preset_rename(
                            &opts.data_dir,
                            &mut model,
                            &mut ui_state,
                            entry,
                            &new_name,
                        );
                    }
                }
                apply_live_tempo_feedback(
                    ui_msg.as_ref(),
                    &mut model,
                    &mut ui_state,
                    now_ms,
                    &mut last_tap_tempo_ms,
                );

                // Immediate Core 3 sync for sidechain route, preset & tempo edits.
                let needs_immediate_rt_sync = matches!(
                    ui_msg.as_ref(),
                    Some(UiMsg::SelectSidechainSource(_))
                        | Some(UiMsg::LoadSelectedPreset)
                        | Some(UiMsg::SaveSelectedPreset)
                        | Some(UiMsg::TapTempo)
                        | Some(UiMsg::AdjustBpm(_))
                        | Some(UiMsg::SetBpmX100(_))
                );
                if needs_immediate_rt_sync {
                    bridge.sync_diff(
                        &model,
                        &ui_audio_ring,
                        &audio_ctrl,
                        &clap_registry,
                        &shared_dac_target,
                        headless,
                    );
                }

                if is_browser_load {
                    load_browser_selection_into_audio(
                        &opts.data_dir,
                        &mut model,
                        &budget,
                        &audio_ctrl,
                        &mut disk_streamers,
                        false,
                    );
                }
                if is_browser_preview && model.sample_browser().preview_active {
                    load_browser_selection_into_audio(
                        &opts.data_dir,
                        &mut model,
                        &budget,
                        &audio_ctrl,
                        &mut disk_streamers,
                        true,
                    );
                }

                // Keep persistent `live_storage_lease` & `LinuxStorageOsBackend` synced across every
                // phase transition (Utility StorageLease buttons AND physical `UsbStopBtn` eject!).
                sync_storage_lease_phase(
                    &model,
                    &mount_point_str,
                    &mut live_storage_lease,
                    &mut storage_os_backend,
                );

                handle_ui_effects(
                    fx,
                    &opts.data_dir,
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
                    &mut clap_quarantine_ledger,
                    &mut pending_exit_target,
                    headless,
                );
            }

            // Also sync persistent `live_storage_lease` even if phase changed outside `ui_rx`.
            sync_storage_lease_phase(
                &model,
                &mount_point_str,
                &mut live_storage_lease,
                &mut storage_os_backend,
            );

            // Handle pending `ProjectBrowserAction` (New/Open/SaveAs/Rename/Delete).
            if let Some(proj_action) = model.project_browser().pending_action.clone() {
                handle_project_browser_action(proj_action, &projects_dir, &mut model, &atomic_fs);
                visual_dirty = true;
                model_dirty = true;
            }

            // Also check pending_exit set by PowerSheet state.
            if pending_exit_target.is_none() {
                pending_exit_target = match model.power_sheet().pending_exit {
                    Some(ExitRequest::ReturnToBootmenu) => Some("menu"),
                    Some(ExitRequest::SafePowerOff) => Some("poweroff"),
                    None => None,
                };
            }

            // G. Poll thermal sensor (`>= 80 °C` caution) & USB over-current every 2 s (`!headless`),
            //    and update live `MemoryBudget` usage readout.
            if now_ms.saturating_sub(last_health_poll_ms) >= HEALTH_POLL_INTERVAL_MS {
                last_health_poll_ms = now_ms;
                tel_agg.ram_used_mib =
                    (budget.total_used() / MIB).min(usize::from(u16::MAX)) as u16;
                if !headless {
                    if let Ok(millic) = hw_read_thermal_millic(None) {
                        tel_agg.thermal_c = (millic as f32) / 1_000.0;
                        let new_state = thermal_monitor.update(millic);
                        if new_state != last_thermal_state {
                            last_thermal_state = new_state;
                            match new_state {
                                ThermalState::Caution => eprintln!(
                                    "sp16live: THERMAL CAUTION {:.1} C (>= 80.0 C)",
                                    tel_agg.thermal_c
                                ),
                                ThermalState::Critical => eprintln!(
                                    "sp16live: THERMAL CRITICAL {:.1} C (>= 90.0 C)",
                                    tel_agg.thermal_c
                                ),
                                ThermalState::Normal => eprintln!(
                                    "sp16live: THERMAL NORMAL {:.1} C (<= 75.0 C)",
                                    tel_agg.thermal_c
                                ),
                            }
                        }
                    }
                    if let Ok(true) = hw_read_usb_overcurrent(None, USB_OVERCURRENT_GPIO_LINE) {
                        eprintln!("sp16live: USB-A OVER-CURRENT FAULT DETECTED (USBPWR_OC)");
                    }
                }
                if live_telemetry_writer.is_some() {
                    let mut rec = TelemetryRecord::now(TelemetryKind::ThermalRam);
                    rec.dsp_load_pct = if latest_rt_tel.dsp_load_pct.is_finite() {
                        latest_rt_tel.dsp_load_pct.clamp(0.0, 100.0) as u8
                    } else {
                        0
                    };
                    rec.xrun_count = alsa_xruns_counter
                        .load(Ordering::Relaxed)
                        .min(u64::from(u32::MAX)) as u32;
                    rec.temp_mc = thermal_c_to_millicelsius(tel_agg.thermal_c);
                    rec.ram_used_mib = tel_agg.ram_used_mib;
                    let _ = live_tel_tx.try_push(rec);
                }
            }
            if let Some(ref mut writer) = live_telemetry_writer {
                let _ = writer.drain();
            }

            // H. Periodic background `Autosave` (60 s idle / 5 min playing) when dirty & unlocked!
            let autosave_interval = if model.is_playing() {
                AUTOSAVE_PLAYING_INTERVAL_MS
            } else {
                AUTOSAVE_IDLE_INTERVAL_MS
            };
            if !headless
                && model.is_dirty()
                && !model.pro_dj_link().stage_lock
                && now_ms.saturating_sub(last_autosave_ms) >= autosave_interval
            {
                last_autosave_ms = now_ms;
                if atomic_fs
                    .save_bundle_and_mark(&mut model, &autosave_path)
                    .is_ok()
                {
                    model.mark_saved();
                    visual_dirty = true;
                    eprintln!("sp16live: periodic autosave committed");
                }
            }

            // Off-RT drains: retired objects, control payloads, RT latency samples, CLAP callbacks, BPM.
            while let Some(obj) = core0_retired_ring.try_pop() {
                drop(obj);
            }
            let _ = audio_ctrl.drain_retired();
            while let Some(us) = core0_rt_latency_ring.try_pop() {
                if rt_lat_window.len() < 1024 {
                    rt_lat_window.push(us);
                } else {
                    rt_lat_window[rt_lat_cursor] = us;
                    rt_lat_cursor = (rt_lat_cursor + 1) & 1023;
                }
            }
            let _ = core0_clap_pool.pump_all_main_thread_callbacks();
            if clap_gui_bridge.poll_frame().is_some() {
                visual_dirty = true;
            }
            let _ = core0_clap_pool.sweep_quarantined(
                &mut clap_quarantine_ledger,
                budget.as_ref(),
                16 * MIB,
            );
            let beat_sync_enabled = model.pro_dj_link().audio_beat_sync_enabled;
            if beat_sync_was_enabled && !beat_sync_enabled {
                let _ = ui_audio_ring.try_push(RtCommand::SetDetectedInputBpm(None));
            }
            beat_sync_was_enabled = beat_sync_enabled;
            while let Some(chunk) = core0_bpm_ring.try_pop() {
                offrt_bpm.push_samples(&chunk);
                if beat_sync_should_feed(beat_sync_enabled) {
                    audio_beat_sync.feed(&chunk);
                }
            }
            if beat_sync_should_emit_detected_bpm(model.pro_dj_link().audio_beat_sync_enabled) {
                if let Some(est) = offrt_bpm.analyze() {
                    let _ = ui_audio_ring.try_push(RtCommand::SetDetectedInputBpm(Some(est.bpm)));
                }
            }
            if model.pro_dj_link().audio_beat_sync_enabled {
                if let Some(est) = audio_beat_sync.analyze() {
                    if est.locked {
                        let _ =
                            ui_audio_ring.try_push(RtCommand::SetDetectedInputBpm(Some(est.bpm)));
                    }
                }
            }

            // I. Forward model deltas to Core 3 AudioEngine & publish focus/slice/config to Core 2.
            if headless {
                model_dirty = true;
            }
            if model_dirty {
                bridge.sync_diff(
                    &model,
                    &ui_audio_ring,
                    &audio_ctrl,
                    &clap_registry,
                    &shared_dac_target,
                    headless,
                );
                model_dirty = false;
            }
            rt_focus.store(model.focus());
            is_touch_cal_active.store(
                model.active_screen() == ScreenId::TouchCal,
                Ordering::Release,
            );
            let seq_page = (ui_state.seq_selected_step / 16).min(3);
            shared_panel_cfg.update(&model, seq_page, latest_rt_tel.live_rec_active);
            shared_panel_cfg.set_rename_or_color_context(is_rename_or_color_context(&ui_state));
            if let Ok(mut slice_guard) = shared_slice_markers.try_lock() {
                let cur_track =
                    model.track(model.focus().focused_rack, model.focus().selected_track);
                if *slice_guard != cur_track.slice_markers {
                    *slice_guard = cur_track.slice_markers.clone();
                }
            }

            // J. Drain latest RT telemetry from Core 3 and build stereo peak-hold `TelemetrySnapshot`.
            while let Some(tel) = telemetry_ring.try_pop() {
                if commit_rt_pattern_launches_into_model(
                    &mut model,
                    latest_rt_tel.global_tick,
                    &tel,
                    &mut last_pattern_launches_seen,
                ) {
                    visual_dirty = true;
                    model_dirty = true;
                }
                latest_rt_tel = tel;
                seen_rt_tel = true;
            }
            tel_agg.ram_used_mib = (budget.total_used() / MIB).min(usize::from(u16::MAX)) as u16;
            let playhead_abs_step = rt_playhead_abs_step(&latest_rt_tel, model.is_playing());
            let playhead_step = (playhead_abs_step % 64) as u8;

            // K. Render expressive `LampRules` LED choreography and publish to Core 2!
            for pad_idx in 0..16 {
                if let Some(vel) = shared_panel_cues.take_pad_hit(pad_idx) {
                    lamp_rules.trigger_pad_flash(pad_idx, vel, now_ms);
                }
            }
            let cue_flags = shared_panel_cues.flags.load(Ordering::Relaxed);
            let held_step_raw = shared_panel_cues.held_step.load(Ordering::Relaxed);
            let lamp_ctx = LampDynamicContext {
                now_ms,
                playhead_step,
                playhead_abs_step,
                seq_page,
                held_step: if held_step_raw < 16 {
                    Some(held_step_raw)
                } else {
                    None
                },
                scene_held: (cue_flags & 0x01) != 0,
                track_held: (cue_flags & 0x02) != 0,
                pattern_held: (cue_flags & 0x04) != 0,
                mute_held: (cue_flags & 0x08) != 0,
                live_rec_active: latest_rt_tel.live_rec_active,
                afs_overload: afs_overload_flag.load(Ordering::Relaxed),
                strip_contact: (cue_flags & 0x10) != 0,
                strip_pos_01: f32::from(shared_panel_cues.strip_pos.load(Ordering::Relaxed))
                    / 127.0,
                hard_mute: pending_exit_target.is_some(),
                // W1-D-01: NEVER assert TX[103]=1 (`standby_req`) during the UI loop before
                // shutdown persistence finishes. `panel.close_with_standby(true)` transmits the
                // XREADY2-gated TX[103]=1 Standby ACK frames in Phase 3 after all disk writes sync.
                standby_req: false,
            };
            let choreographed_lamp = lamp_rules.render(&model, &lamp_ctx);
            if let Ok(mut lamp_guard) = shared_lamp.try_lock() {
                *lamp_guard = choreographed_lamp;
            }

            // L. Project RenderPlan via pure `sp16_ui::view_ui` and submit via `FrameDiff` + `Gles2Runtime`!
            //    In live mode, skip `model.snapshot()` + `view_ui()` + `submit_plan()` completely
            //    when neither UI state nor quantized telemetry changed and all peak holds are zero.
            let telemetry_key = QuantizedTelemetryKey::from_state(
                seen_rt_tel,
                &latest_rt_tel,
                model.is_playing(),
                tel_agg.thermal_c,
                tel_agg.ram_used_mib,
                model.pro_dj_link().audio_beat_sync_enabled,
            );
            let can_skip_ui_render = !headless
                && opts.capture_dir.is_none()
                && !visual_dirty
                && last_rendered_telemetry_key == Some(telemetry_key)
                && tel_agg.peak_holds_all_zero();

            if can_skip_ui_render {
                idle_frames_skipped = idle_frames_skipped.saturating_add(1);
            } else {
                let snap = model.snapshot();
                let ui_tel = if seen_rt_tel {
                    tel_agg.build(&latest_rt_tel, &model)
                } else {
                    let mut t = TelemetrySnapshot::from_snapshot(&snap);
                    t.ram_used_mib = tel_agg.ram_used_mib;
                    t.thermal_c = tel_agg.thermal_c;
                    t
                };
                let plan = view_ui(&snap, &ui_tel, &ui_state);
                if let Ok(frame_out) = runtime.submit_plan(&plan) {
                    if !frame_out.skipped_idle
                        && presenter.present_frame(runtime, &frame_out).is_err()
                    {
                        return LiveSessionOutcome::GlesFallback;
                    }
                }
                last_rendered_telemetry_key = Some(telemetry_key);
                visual_dirty = false;
                frames_rendered = frames_rendered.saturating_add(1);
            }

            // M. Optional real 800×480 PNG screenshot capture (`--capture-dir`).
            if let Some(cap_dir) = opts.capture_dir.as_deref() {
                let maybe_cap = match (model.active_screen(), frames_rendered.saturating_sub(1)) {
                    (ScreenId::Home, f) if !captured_screens[0] && (!headless || f >= 2) => {
                        Some((0usize, "live-boot-home.png"))
                    }
                    (ScreenId::Mixer, _) if !captured_screens[1] => {
                        Some((1usize, "live-mixer.png"))
                    }
                    (ScreenId::TrackView, _) if !captured_screens[2] => {
                        Some((2usize, "live-track-fx.png"))
                    }
                    (ScreenId::Arranger, _) if !captured_screens[3] => {
                        Some((3usize, "live-arranger.png"))
                    }
                    _ => None,
                };
                if let Some((slot, fname)) = maybe_cap {
                    let mut capture_buf = vec![0u8; HW_DISPLAY_RGBA_BYTES];
                    if presenter.capture_rgba(runtime, &mut capture_buf).is_ok()
                        && save_capture_png(cap_dir, fname, &capture_buf).is_ok()
                    {
                        captured_screens[slot] = true;
                        captures_written += 1;
                    }
                }
            }

            // M2. Complete deferred dev-ctl `SCREENSHOT <path>` writes after rendering + ack.
            if let Some((mut ok_count, rejected_count, mut error_count)) =
                dev_ctl_pending_ack.take()
            {
                if !pending_dev_ctl_screenshots.is_empty() {
                    match presenter.screenshot_png(runtime) {
                        Ok(png) => {
                            for path in pending_dev_ctl_screenshots.drain(..) {
                                if write_dev_ctl_png_atomic(&path, &png).is_ok() {
                                    ok_count = ok_count.saturating_add(1);
                                } else {
                                    error_count = error_count.saturating_add(1);
                                }
                            }
                        }
                        Err(_) => {
                            error_count =
                                error_count.saturating_add(pending_dev_ctl_screenshots.len());
                            pending_dev_ctl_screenshots.clear();
                        }
                    }
                }
                let _ = write_dev_ctl_ack(
                    &dev_ctl_ack_path,
                    ok_count,
                    rejected_count,
                    error_count,
                    model.active_screen(),
                    frames_rendered,
                );
            }

            if !boot_display_hold_released {
                let _ = release_boot_display_hold();
                boot_display_hold_released = true;
            }

            if last_app_status_write.elapsed() >= Duration::from_secs(1) {
                last_app_status_write = Instant::now();
                let rt_p99_us = compute_rt_p99_us(&rt_lat_window);
                let rt_max_us = core0_rt_max_us.load(Ordering::Relaxed);
                let audio_probe = crate::hil_probe::probe_kernel_audio_telemetry();
                let ssi_faults = audio_probe
                    .fifo_errors
                    .map(|(tue0, roe0)| tue0.saturating_add(roe0))
                    .unwrap_or(0);
                let panel_crc_errors = shared_panel_cues.panel_crc_errors.load(Ordering::Relaxed);
                let status_snap = AppStatusSnapshot {
                    app: "sp16live".to_owned(),
                    version: env!("CARGO_PKG_VERSION").to_owned(),
                    unit: std::env::var("BOOTMENU_UNIT").unwrap_or_default(),
                    screen: format!("{:?}", model.active_screen()),
                    render_backend: render_backend_status_name(runtime.active_backend()).to_owned(),
                    audio_rate: AUDIO_SAMPLE_RATE_HZ,
                    audio_period: u32::from(cfg.buffer_frames.frames()),
                    xruns: alsa_xruns_counter
                        .load(Ordering::Relaxed)
                        .max(u64::from(latest_rt_tel.xrun_count)),
                    ssi_faults,
                    rt_p99_us,
                    rt_max_us,
                    rss_mib: read_self_rss_mib().unwrap_or(u64::from(tel_agg.ram_used_mib)),
                    budget_mib: 832,
                    soc_temp_c: f64::from(tel_agg.thermal_c),
                    uptime_s: now_ms / 1000,
                    panel_crc_errors,
                    thermal_status: crate::surface_hw_612::ThermalZoneStatus::from_celsius(
                        tel_agg.thermal_c,
                    )
                    .as_str()
                    .to_owned(),
                    eth0_carrier: read_eth0_carrier(),
                };
                let _ = write_app_status_json(Path::new("/run/sp16-app-status.json"), &status_snap);
            }

            if pending_exit_target.is_some() {
                break 'main;
            }
            if let Some(max_frames) = opts.headless_frames {
                if frames_rendered >= max_frames {
                    break 'main;
                }
            }

            // Pace Core 0 UI loop:
            // - Headless: ~60 Hz (`16 ms`) so bounded headless capture/verification finishes swiftly.
            // - Live playing or `Gles2Etnaviv` active: `8 ms` (`~125 Hz` cap) so GLES2 is not capped
            //   to ~20 fps, with `< 1 ms` wake on Core 2 input.
            // - Live active/animating (software): ~30 Hz (`33 ms`) with `< 1 ms` wake on Core 2 input.
            // - Live idle (stopped, zero active racks/voices, zero VU/peak holds, no overlay,
            //   `!visual_dirty`): `100 ms` (`10 Hz`) with `< 1 ms` wake on Core 2 input via
            //   `ui_rx.recv_timeout(...)`.
            if headless {
                thread::sleep(Duration::from_millis(16));
            } else {
                let is_idle = !model.is_playing()
                    && latest_rt_tel.active_racks_mask == 0
                    && latest_rt_tel.active_voices == 0
                    && tel_agg.peak_holds_all_zero()
                    && telemetry_key.vu_all_zero()
                    && !ui_has_active_overlay(&ui_state)
                    && !visual_dirty;
                let gles2_active = runtime.active_backend() == ActiveRenderBackend::Gles2Etnaviv;
                let sleep_ms = if model.is_playing() || gles2_active {
                    8
                } else if is_idle {
                    100
                } else {
                    33
                };
                match ui_rx.recv_timeout(Duration::from_millis(sleep_ms)) {
                    Ok(ev) => {
                        pending_event = Some(ev);
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        thread::sleep(Duration::from_millis(sleep_ms));
                    }
                }
            }
        }
        LiveSessionOutcome::Finished
    };

    'backend: loop {
        if !force_software_backend {
            if let Some(display) = hw_display.as_ref() {
                let atlas = GlyphAtlas::global();
                match HwGles2Presenter::open(
                    display,
                    u32::from(SCREEN_W),
                    u32::from(SCREEN_H),
                    atlas.alpha_pixels(),
                    u32::from(atlas.width()),
                    u32::from(atlas.height()),
                ) {
                    Ok(hw_gles2) => {
                        eprintln!(
                            "sp16live: hw gles2 etnaviv presenter active (Vivante GC2000, 3-slot VBO ring)"
                        );
                        let mut gles_caps = Gles2Capabilities::probe();
                        gles_caps.preferred_backend =
                            resolve_preferred_render_backend(opts.render_backend, true);
                        gles_runtime = Gles2Runtime::with_capabilities(gles_caps);
                        let mut presenter = GlesFramePresenter::new(hw_gles2);
                        match run_main_loop(&mut presenter, &mut gles_runtime) {
                            LiveSessionOutcome::Finished => break 'backend,
                            LiveSessionOutcome::GlesFallback => {
                                eprintln!(
                                    "sp16live: hw gles2 present failed; falling back to SoftwareAa DRM dumb-buffer"
                                );
                                let mut gles_caps = Gles2Capabilities::probe();
                                gles_caps.preferred_backend = ActiveRenderBackend::SoftwareAa;
                                gles_runtime = Gles2Runtime::with_capabilities(gles_caps);
                                force_software_backend = true;
                                continue 'backend;
                            }
                        }
                    }
                    Err(_) => {
                        eprintln!(
                            "sp16live: hw gles2 unavailable, using SoftwareAa DRM dumb-buffer"
                        );
                        force_software_backend = true;
                        continue 'backend;
                    }
                }
            } else {
                eprintln!("sp16live: hw gles2 unavailable, using SoftwareAa DRM dumb-buffer");
                force_software_backend = true;
                continue 'backend;
            }
        }

        match hw_display.as_mut() {
            Some(display) => {
                let mut presenter = SoftwareFramePresenter { display };
                let _ = run_main_loop(&mut presenter, &mut gles_runtime);
            }
            None => {
                let mut presenter = NullFramePresenter;
                let _ = run_main_loop(&mut presenter, &mut gles_runtime);
            }
        }
        break 'backend;
    }
    drop(run_main_loop);

    // 13. Clean Shutdown Sequence (`W1-D-01` — 3-phase bare-metal durability invariant):
    //     Phase 1: Stop non-panel workers (`RED-09` slave-first ALSA close, Core 2 `sp16-midi`,
    //              Pro DJ Link, disk streamers) and drain retired objects while keeping Core 2
    //              `panel_handle` alive with `hard_mute = true` and `standby_req = false`.
    //     Phase 2: Persist `PlatformConfig` (`save_atomic`), `autosave.sixteen` (6-phase FAT32
    //              WAL + `fsync`), `ResumeGuard::mark_healthy`, optional `/run/sp16-next`
    //              (`menu` only; LIF-01 never writes `poweroff`), `sys_sync_all()`, and release
    //              DRM master (`DRM_IOCTL_DROP_MASTER`) + `GPIO_V2` output lines.
    //     Phase 3: ONLY AFTER all persistence is durable, arm `shutdown_standby_ack` (for
    //              `poweroff`), signal `panel_shutdown`, and join `panel_handle` so
    //              `panel.close_with_standby(true)` transmits the `XREADY2`-gated `TX[103]=1`
    //              Standby ACK frames as the VERY LAST hardware action before M2 uCOM cuts power.
    let mut autosaved = false;
    let mut next_target_result: Result<(), String> = Ok(());
    execute_ordered_shutdown(
        pending_exit_target,
        &shutdown,
        &panel_shutdown,
        &shutdown_standby_ack,
        shared_lamp.as_ref(),
        || {
            let _ = audio_handle.join();
            while let Some(obj) = core0_retired_ring.try_pop() {
                drop(obj);
            }
            let _ = audio_ctrl.drain_retired();
            let _ = midi_handle.join();
            if let Some(h) = pdjl_handle {
                let _ = h.join();
            }
            drop(disk_streamers);
        },
        || {
            let mut persist_ok = true;
            if let Err(e) = model.config().save_atomic(&config_path) {
                eprintln!("sp16live: PlatformConfig::save_atomic failed: {e:?}");
                persist_ok = false;
            }
            match atomic_fs.save_bundle_and_mark(&mut model, &autosave_path) {
                Ok(_) => {
                    model.mark_saved();
                    autosaved = true;
                }
                Err(e) => {
                    autosaved = false;
                    persist_ok = false;
                    eprintln!(
                        "sp16live: autosave skipped or blocked (stage_lock={}, err={e:?})",
                        model.pro_dj_link().stage_lock
                    );
                }
            }
            if let Err(e) = ResumeGuard::mark_healthy(&opts.data_dir) {
                eprintln!("sp16live: ResumeGuard::mark_healthy failed: {e:?}");
                persist_ok = false;
            }

            if let Some(target) = pending_exit_target {
                // LIF-01: never write "poweroff" to /run/sp16-next — init's
                // sp16_valid_next would treat it as an app id. The TX[103]=1
                // standby frames in Phase 3 below signal clean poweroff.
                if target != "poweroff" && is_valid_next_target(target) {
                    if let Err(e) = write_next_target(&opts.next_path, target) {
                        eprintln!("sp16live: failed to write next target '{target}': {e:?}");
                        next_target_result =
                            Err(format!("failed to write next target '{target}': {e:?}"));
                        persist_ok = false;
                    }
                }
            }

            // Flush all dirty filesystem buffers before telling M2 uCOM to cut main rail power.
            let _ = sys_sync_all();

            // Release DRM master and GPIO_V2 output lines (`MIDI_PASS=0`) before final standby ACK.
            drop(hw_display);
            if !headless {
                hw_gpio_release_all();
            }
            persist_ok
        },
        || {
            let _ = panel_handle.join();
        },
    );
    next_target_result?;

    let summary = LiveRunSummary {
        frames_rendered,
        audio_blocks_processed: audio_blocks_counter.load(Ordering::Acquire),
        alsa_xruns: alsa_xruns_counter.load(Ordering::Acquire),
        captures_written,
        autosaved,
        exit_target: pending_exit_target.map(str::to_owned),
    };

    eprintln!(
        "sp16live: live runtime stopped cleanly (frames={}, audio_blocks={}, xruns={}, captures={}, autosaved={}, idle_skipped={})",
        summary.frames_rendered,
        summary.audio_blocks_processed,
        summary.alsa_xruns,
        summary.captures_written,
        summary.autosaved,
        gles_runtime
            .idle_frames_skipped()
            .saturating_add(idle_frames_skipped)
    );

    Ok(summary)
}

/// Asserts `TX[102]=1` (`hard_mute = true`) on the shared `LampFrame` at the start of
/// shutdown Phase 1 so the Core 2 panel thread forces a muted frame while Phase 2
/// persists FAT32 autosave + `sync_all`.
fn assert_shutdown_hard_mute(shared_lamp: &Mutex<LampFrame>) {
    let mut lamp = match shared_lamp.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    lamp.hard_mute = true;
}

/// Executes the strict three-phase bare-metal shutdown sequence (`W1-D-01`):
/// 1. Stop non-panel worker threads (`shutdown = true`) while keeping `panel_shutdown = false`
///    and `shutdown_standby_ack = false`.
/// 2. Persist all durable state (`PlatformConfig`, `autosave.sixteen`, `ResumeGuard`,
///    `/run/sp16-next`), flush filesystems (`sync`), and release non-panel hardware handles.
/// 3. ONLY AFTER Phase 2 completes, arm `shutdown_standby_ack` (when exiting to `"poweroff"`),
///    signal `panel_shutdown = true`, and join `panel_handle` so M2 uCOM `TX[103]=1` Standby ACK
///    is transmitted as the very last hardware action.
#[allow(clippy::too_many_arguments)]
fn execute_ordered_shutdown<FWorkers, FPersist, FJoinPanel>(
    pending_exit_target: Option<&'static str>,
    shutdown: &AtomicBool,
    panel_shutdown: &AtomicBool,
    shutdown_standby_ack: &AtomicBool,
    shared_lamp: &Mutex<LampFrame>,
    stop_workers: FWorkers,
    persist_and_release: FPersist,
    join_panel: FJoinPanel,
) where
    FWorkers: FnOnce(),
    FPersist: FnOnce() -> bool,
    FJoinPanel: FnOnce(),
{
    // D-02: Assert `TX[102]=1` HardMute at the very start of Phase 1 so audio
    // outputs stay protected while Phase 2 persists FAT32 autosave + `sync_all`.
    assert_shutdown_hard_mute(shared_lamp);
    shutdown.store(true, Ordering::Release);
    stop_workers();

    let persist_ok = persist_and_release();

    if pending_exit_target == Some("poweroff") && persist_ok {
        shutdown_standby_ack.store(true, Ordering::Release);
    }
    panel_shutdown.store(true, Ordering::Release);
    join_panel();
}

#[allow(clippy::too_many_arguments)]
fn handle_ui_effects(
    fx: UiEffects,
    data_dir: &Path,
    config_path: &Path,
    projects_dir: &Path,
    plugins_dir: &Path,
    model: &mut AppModel,
    ui_state: &mut UiState,
    atomic_fs: &AtomicFs,
    budget: &Arc<MemoryBudget>,
    ui_audio_ring: &RtRing<RtCommand, 256>,
    shared_touch_cal: &Mutex<TouchCalibration>,
    clap_registry: &mut BTreeMap<FxDescriptorId, DiscoveredClapPlugin>,
    clap_quarantine_ledger: &mut ClapQuarantineLedger,
    pending_exit_target: &mut Option<&'static str>,
    headless: bool,
) {
    if fx.request_panic {
        let _ = ui_audio_ring.try_push(RtCommand::GlobalPanic);
    }
    if fx.save_config {
        let cur_cfg = *model.config();
        if !headless {
            apply_backlight_gracefully(cur_cfg.backlight_level);
            let _ = hw_gpio_set_limiter(cur_cfg.analog_limiter);
            let _ = hw_gpio_set_midi_pass(cur_cfg.midi_pass);
        }
        if let Ok(mut guard) = shared_touch_cal.lock() {
            *guard = cur_cfg.touch_calibration;
        }
        let _ = cur_cfg.save_atomic(config_path);
    }
    if fx.request_prophet6_ping_cal {
        let _ = ui_audio_ring.try_push(RtCommand::StartProphet6PingCal);
    }
    if fx.request_clap_rescan {
        let mut dirs = vec![plugins_dir.to_path_buf()];
        // Bootmenu USB stick plugin directory (`$BOOTMENU_STICK/Plugins`) when exported by
        // Tristan's bootmenu (`BOOT-CONTRACT v0.2`): scanned alongside the data `plugins/`.
        if let Some(stick) = std::env::var_os("BOOTMENU_STICK") {
            let stick_plugins = PathBuf::from(stick).join("Plugins");
            if !stick_plugins.as_os_str().is_empty() && stick_plugins.is_dir() {
                dirs.push(stick_plugins);
            }
        }
        dirs.push(PathBuf::from("/usr/lib/clap"));
        let (found, quarantined) =
            rescan_clap_plugins_with_quarantine(&dirs, budget, clap_quarantine_ledger);
        clap_registry.clear();
        for item in found {
            let id = item.descriptor.descriptor_id();
            model.dispatch(Command::RegisterClapPlugin(item.descriptor.clone()));
            clap_registry.insert(id, item);
        }
        eprintln!(
            "sp16live: CLAP rescan complete (verified={}, quarantined={})",
            clap_registry.len(),
            quarantined
        );
    }
    if fx.request_browser_refresh || fx.request_usb_rescan {
        let b = model.sample_browser();
        let entries = scan_browser_directory(
            data_dir,
            b.root,
            &b.current_path,
            b.sort_order,
            &b.search_query,
            true,
        );
        model.dispatch(Command::SetBrowserEntries(entries));
    }
    if fx.request_project_save {
        let dest = projects_dir.join("autosave.sixteen");
        if atomic_fs.save_bundle_and_mark(model, &dest).is_ok() {
            model.mark_saved();
            let entries = scan_projects_dir(projects_dir);
            model.dispatch(Command::SetProjectBrowserEntries {
                root_dir: projects_dir.to_string_lossy().into_owned(),
                entries,
            });
        }
    }
    if fx.request_prj_import {
        let prj_dir = projects_dir.join("import.prj");
        let zip_file = projects_dir.join("import.sp16");
        if prj_dir.exists() {
            let path_used = prj_dir.display().to_string();
            let ok = import_pioneer_prj_into(model, &prj_dir).is_ok();
            ui_state.toast_message = Some(if ok {
                format!("IMPORTED .PRJ: {path_used}")
            } else {
                format!("IMPORT FAILED: {path_used}")
            });
            ui_state.toast_kind = if ok { 1 } else { 3 };
        } else if zip_file.is_file() {
            let path_used = zip_file.display().to_string();
            let ok = match import_pioneer_sp16_zip(&zip_file, PRJ_MAX_INFLATE_BYTES) {
                Ok(loaded) => model.try_replace_project(loaded).is_ok(),
                Err(_) => false,
            };
            ui_state.toast_message = Some(if ok {
                format!("IMPORTED .SP16: {path_used}")
            } else {
                format!("IMPORT FAILED: {path_used}")
            });
            ui_state.toast_kind = if ok { 1 } else { 3 };
        } else {
            ui_state.toast_message = Some(format!(
                "NO IMPORT FOUND: {} OR {}",
                prj_dir.display(),
                zip_file.display()
            ));
            ui_state.toast_kind = 2;
        }
    }
    if fx.request_prj_export {
        let out_dir = projects_dir.join("export.prj");
        let prj_path = out_dir.display().to_string();
        let prj_ok = export_pioneer_prj(model, &out_dir).is_ok_and(|report| {
            model.dispatch(Command::RecordPrjReport(report));
            true
        });
        let zip_out = projects_dir.join("export.sp16");
        let zip_path = zip_out.display().to_string();
        let samples_dir = data_dir.join("samples");
        let zip_ok = export_pioneer_sp16_zip(model, &zip_out, Some(&samples_dir)).is_ok();
        ui_state.toast_message = Some(if prj_ok || zip_ok {
            format!("EXPORTED: {prj_path} · {zip_path}")
        } else {
            format!("EXPORT FAILED: {prj_path}")
        });
        ui_state.toast_kind = if prj_ok || zip_ok { 1 } else { 3 };
    }
    if fx.request_offline_render {
        match execute_offline_render(data_dir, model, budget) {
            Ok(path) => {
                ui_state.toast_message = Some(format!("RENDERED: {}", path.display()));
                ui_state.toast_kind = 1;
            }
            Err(err) => {
                ui_state.toast_message = Some(format!("RENDER FAILED: {err}"));
                ui_state.toast_kind = 3;
            }
        }
    }
    if let Some(target) = fx.write_next_target {
        *pending_exit_target = Some(target);
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_panel_gesture(
    gest: PanelGestureEvent,
    router: &InputRouter,
    active_mods: u16,
    pad_mode: PadMode,
    shift_held: bool,
    seq_page: u8,
    focused_rack: RackId,
    ui_tx: &SyncSender<Core2Event>,
) {
    match gest {
        PanelGestureEvent::Tap(ControlId::StepBtn(step_local)) => {
            let abs_step = seq_page * 16 + step_local;
            let msg = if shift_held {
                UiMsg::ClearStepPLocks(abs_step)
            } else {
                UiMsg::ToggleSeqStep(abs_step)
            };
            let _ = ui_tx.try_send(Core2Event::Ui(msg));
        }
        PanelGestureEvent::DoubleTap(ControlId::TrackBtn) => {
            let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::NavScreen(ScreenId::TrackView)));
        }
        PanelGestureEvent::DoubleTap(ControlId::SceneBtn) => {
            let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::NavScreen(ScreenId::Mixer)));
        }
        PanelGestureEvent::DoubleTap(ControlId::PatternBtn) => {
            let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::NavScreen(ScreenId::Sequencer)));
        }
        PanelGestureEvent::LongPress(ControlId::StepBtn(step_local)) => {
            let abs_step = seq_page * 16 + step_local;
            let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::SelectSeqStep(abs_step)));
        }
        PanelGestureEvent::LongPress(ControlId::StripModeBtn) => {
            let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::OpenTouchStripScreen));
        }
        PanelGestureEvent::Tap(ControlId::RackPrev)
        | PanelGestureEvent::DoubleTap(ControlId::RackPrev)
        | PanelGestureEvent::LongPress(ControlId::RackPrev) => {
            let prev = (focused_rack.get() + (RACK_COUNT as u8) - 1) % (RACK_COUNT as u8);
            let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::SelectMiniRack(RackId::clamped(prev))));
        }
        PanelGestureEvent::Tap(ControlId::RackNext)
        | PanelGestureEvent::DoubleTap(ControlId::RackNext)
        | PanelGestureEvent::LongPress(ControlId::RackNext) => {
            let next = (focused_rack.get() + 1) % (RACK_COUNT as u8);
            let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::SelectMiniRack(RackId::clamped(next))));
        }
        PanelGestureEvent::Tap(ControlId::ModeBtn(target_mode))
        | PanelGestureEvent::DoubleTap(ControlId::ModeBtn(target_mode))
        | PanelGestureEvent::LongPress(ControlId::ModeBtn(target_mode)) => {
            let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::Surface(
                sp16_core::SurfaceAction::SetPadMode(target_mode),
            )));
        }
        PanelGestureEvent::Tap(control) | PanelGestureEvent::DoubleTap(control) => {
            if let Some(action) =
                router.resolve(control, GestureTrigger::Tap, active_mods, pad_mode)
            {
                let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::Surface(action)));
            } else if control == ControlId::SelectorPush && !shift_held {
                let _ = ui_tx.try_send(Core2Event::Ui(UiMsg::SelectorPush));
            }
        }
        PanelGestureEvent::LongPress(_) => {}
    }
}

/// Resting ADC jitter deadband for `RX[0x26..0x2B]` pots (`subucom-spi-protocol.md` §3).
pub const PANEL_POT_DEADBAND_LSB: u16 = 4;
const PANEL_POT_ADC_MAX: u16 = 1023;
const PANEL_RX_POT_MIN_LEN: usize = 0x2C;

/// Decoded analog potentiometer values from `M2 uCOM` SPI `RX[0x26..0x2B]`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PanelPotReadings {
    /// `RX[0x26..0x27]` (`AD7`, inverted `1023 - raw`) raw 10-bit code (`0..=1023`).
    pub dsf_drive_raw: u16,
    /// Normalized Prophet-6 Drive (`0.0..=1.0`).
    pub dsf_drive: f32,
    /// `RX[0x28..0x29]` (`AD3`, direct `raw`) raw 10-bit code (`0..=1023`).
    pub main_volume_raw: u16,
    /// Normalized Master Volume (`0.0..=1.0`).
    pub main_volume: f32,
    /// `RX[0x2A..0x2B]` (`AD5`, inverted `1023 - raw`) raw 10-bit code (`0..=1023`).
    pub dsf_hp_cutoff_raw: u16,
    /// Normalized Prophet-6 HPF Cutoff (`0.0..=1.0`).
    pub dsf_hp_cutoff: f32,
}

/// Parses the 3 analog potentiometers from `RX[0x26..0x2B]` (`subucom-spi-protocol.md` §3):
/// - `0x26..0x27`: `DSF_DRIVE` (`1023 - raw`)
/// - `0x28..0x29`: `MAIN_VOLUME` (`raw`)
/// - `0x2A..0x2B`: `DSF_HP_CUTOFF` (`1023 - raw`)
///
/// Returns `None` if `rx.len() < 0x2C`.
pub fn parse_panel_rx_pots(rx: &[u8]) -> Option<PanelPotReadings> {
    if rx.len() < PANEL_RX_POT_MIN_LEN {
        return None;
    }
    let raw_drive = u16::from_be_bytes([rx[0x26], rx[0x27]]).min(PANEL_POT_ADC_MAX);
    let raw_vol = u16::from_be_bytes([rx[0x28], rx[0x29]]).min(PANEL_POT_ADC_MAX);
    let raw_hpf = u16::from_be_bytes([rx[0x2A], rx[0x2B]]).min(PANEL_POT_ADC_MAX);

    let dsf_drive_raw = PANEL_POT_ADC_MAX - raw_drive;
    let main_volume_raw = raw_vol;
    let dsf_hp_cutoff_raw = PANEL_POT_ADC_MAX - raw_hpf;

    let inv_max = 1.0 / f32::from(PANEL_POT_ADC_MAX);
    Some(PanelPotReadings {
        dsf_drive_raw,
        dsf_drive: f32::from(dsf_drive_raw) * inv_max,
        main_volume_raw,
        main_volume: f32::from(main_volume_raw) * inv_max,
        dsf_hp_cutoff_raw,
        dsf_hp_cutoff: f32::from(dsf_hp_cutoff_raw) * inv_max,
    })
}

/// Stateful `>= 4 LSB` deadband hysteresis filter for the 3 SP-16 analog pots.
#[derive(Copy, Clone, Debug, Default)]
struct PanelPotHysteresis {
    last_drive: Option<u16>,
    last_vol: Option<u16>,
    last_hpf: Option<u16>,
}

impl PanelPotHysteresis {
    const fn new() -> Self {
        Self {
            last_drive: None,
            last_vol: None,
            last_hpf: None,
        }
    }

    fn update_slot(slot: &mut Option<u16>, next_raw: u16) -> bool {
        match *slot {
            None => {
                *slot = Some(next_raw);
                true
            }
            Some(prev) if prev.abs_diff(next_raw) >= PANEL_POT_DEADBAND_LSB => {
                *slot = Some(next_raw);
                true
            }
            Some(_) => false,
        }
    }
}

/// Decodes `RX[0x26..0x2B]` with deadband hysteresis and dispatches Prophet-6 Drive,
/// Prophet-6 HPF Cutoff (`DAC7811` target), and Master Volume.
fn dispatch_panel_pots(
    hyst: &mut PanelPotHysteresis,
    rx: &[u8],
    ui_tx: &SyncSender<Core2Event>,
    cmd_tx: &RtRing<RtCommand, 128>,
    dac_target: &AtomicU32,
) {
    let Some(pots) = parse_panel_rx_pots(rx) else {
        return;
    };
    if PanelPotHysteresis::update_slot(&mut hyst.last_drive, pots.dsf_drive_raw) {
        let _ = ui_tx.try_send(Core2Event::SetDsfDrive(pots.dsf_drive));
    }
    if PanelPotHysteresis::update_slot(&mut hyst.last_vol, pots.main_volume_raw) {
        let _ = cmd_tx.try_push(RtCommand::SetMasterGain {
            gain: pots.main_volume * 1.5,
        });
    }
    if PanelPotHysteresis::update_slot(&mut hyst.last_hpf, pots.dsf_hp_cutoff_raw) {
        dac_target.store(u32::from(pots.dsf_hp_cutoff_raw), Ordering::Relaxed);
    }
}

/// Dispatches FSR pad `Aftertouch` (poly/channel pressure -> mod source + track aftertouch)
/// and `NoteOff` (releasing gated voices in playing pad modes only).
#[allow(clippy::too_many_arguments)]
fn dispatch_pad_aftertouch_or_noteoff(
    ev: PadEvent,
    rack: RackId,
    selected_track: TrackId,
    pad_mode: PadMode,
    rack_layer_view: bool,
    pads_captured: bool,
    pads_silent: bool,
    cmd_tx: &RtRing<RtCommand, 128>,
) {
    match ev {
        PadEvent::Aftertouch { pad, pressure } => {
            if pads_captured || rack_layer_view {
                return;
            }
            let norm_at = f32::from(pressure.min(127)) / 127.0;
            let target_track = if pad_mode == PadMode::TrackTrigger {
                TrackId::clamped(pad)
            } else {
                selected_track
            };
            let inputs = ModSourcesInput {
                macro1: norm_at,
                ..ModSourcesInput::default()
            };
            let _ = cmd_tx.try_push(RtCommand::SetTrackModSources {
                rack,
                track: target_track,
                inputs,
            });
            let _ = cmd_tx.try_push(RtCommand::SetTrackAftertouch {
                rack,
                track: target_track,
                pressure: norm_at,
            });
        }
        PadEvent::NoteOff { pad } => {
            // Only release gated voices when pads are in a playing mode
            // (never cut audio on Mute/Pattern/Scene/RackSelect/StepSelect!).
            let is_playing_pad_mode = !rack_layer_view
                && matches!(
                    pad_mode,
                    PadMode::TrackTrigger | PadMode::Chromatic | PadMode::Slice
                );
            if !pads_captured && !pads_silent && is_playing_pad_mode {
                let target_track = match pad_mode {
                    PadMode::Chromatic | PadMode::Slice => selected_track,
                    _ => TrackId::clamped(pad),
                };
                let _ = cmd_tx.try_push(RtCommand::ReleaseTrack {
                    rack,
                    track: target_track,
                });
            }
        }
        PadEvent::NoteOn { .. } => {}
    }
}

#[allow(dead_code, clippy::too_many_arguments)]
fn route_incoming_midi(
    fresh: MidiMessage,
    selected_track: TrackId,
    clock_rx: bool,
    now_us: u64,
    clock_prev_us: &mut u64,
    clock_ema_us: &mut f64,
    rack_sends: &mut [(f32, f32); RACK_COUNT],
    cmd_tx: &RtRing<RtCommand, 128>,
) {
    route_incoming_midi_with_transport(
        fresh,
        selected_track,
        clock_rx,
        true,
        now_us,
        clock_prev_us,
        clock_ema_us,
        rack_sends,
        cmd_tx,
    );
}

#[allow(clippy::too_many_arguments)]
fn route_incoming_midi_with_transport(
    fresh: MidiMessage,
    selected_track: TrackId,
    clock_rx: bool,
    transport_rx: bool,
    now_us: u64,
    clock_prev_us: &mut u64,
    clock_ema_us: &mut f64,
    rack_sends: &mut [(f32, f32); RACK_COUNT],
    cmd_tx: &RtRing<RtCommand, 128>,
) {
    route_incoming_midi_with_profile_and_transport(
        fresh,
        selected_track,
        clock_rx,
        transport_rx,
        now_us,
        clock_prev_us,
        clock_ema_us,
        rack_sends,
        cmd_tx,
        &ExternalControllerProfile::default(),
    );
}

#[allow(dead_code, clippy::too_many_arguments)]
fn route_incoming_midi_with_profile(
    fresh: MidiMessage,
    selected_track: TrackId,
    clock_rx: bool,
    now_us: u64,
    clock_prev_us: &mut u64,
    clock_ema_us: &mut f64,
    rack_sends: &mut [(f32, f32); RACK_COUNT],
    cmd_tx: &RtRing<RtCommand, 128>,
    profile: &ExternalControllerProfile,
) {
    route_incoming_midi_with_profile_and_transport(
        fresh,
        selected_track,
        clock_rx,
        true,
        now_us,
        clock_prev_us,
        clock_ema_us,
        rack_sends,
        cmd_tx,
        profile,
    );
}

#[allow(clippy::too_many_arguments)]
fn route_incoming_midi_with_profile_and_transport(
    fresh: MidiMessage,
    selected_track: TrackId,
    clock_rx: bool,
    transport_rx: bool,
    now_us: u64,
    clock_prev_us: &mut u64,
    clock_ema_us: &mut f64,
    rack_sends: &mut [(f32, f32); RACK_COUNT],
    cmd_tx: &RtRing<RtCommand, 128>,
    profile: &ExternalControllerProfile,
) {
    match fresh {
        MidiMessage::NoteOn {
            ch,
            note,
            vel: vel @ 1..=u8::MAX,
        } => {
            let rack = RackId::clamped(ch);
            let track = if (36..=51).contains(&note) {
                TrackId::clamped(note - 36)
            } else {
                selected_track
            };
            let pitch = if (36..=51).contains(&note) {
                0i8
            } else {
                (i16::from(note) - 60).clamp(-48, 48) as i8
            };
            let _ = cmd_tx.try_push(RtCommand::TriggerTrack {
                rack,
                track,
                velocity: vel.min(127),
                pitch_semitones: pitch,
                sample_offset: 0,
            });
        }
        MidiMessage::NoteOff { ch, note, .. } | MidiMessage::NoteOn { ch, note, vel: 0 } => {
            let track = if (36..=51).contains(&note) {
                TrackId::clamped(note - 36)
            } else {
                selected_track
            };
            let _ = cmd_tx.try_push(RtCommand::ReleaseTrack {
                rack: RackId::clamped(ch),
                track,
            });
        }
        MidiMessage::PolyAftertouch {
            channel,
            note,
            pressure,
        } => {
            let _ = (channel, note, pressure);
        }
        MidiMessage::PitchBend { channel, value } => {
            let _ = (channel, value);
        }
        MidiMessage::ControlChange { ch, cc, val } => {
            let rack = RackId::clamped(ch);
            let r_idx = rack.index();
            let norm = f32::from(val.min(127)) / 127.0;
            match cc {
                7 => {
                    let _ = cmd_tx.try_push(RtCommand::SetTrackGain {
                        rack,
                        track: selected_track,
                        gain: norm * 1.5,
                    });
                }
                10 => {
                    let _ = cmd_tx.try_push(RtCommand::SetTrackPan {
                        rack,
                        track: selected_track,
                        pan: norm * 2.0 - 1.0,
                    });
                }
                74 => {
                    let cutoff_hz = 60.0 * (20_000.0f32 / 60.0).powf(norm);
                    let _ = cmd_tx.try_push(RtCommand::SetTrackFilter {
                        rack,
                        track: selected_track,
                        mode: SvfMode::LowPass,
                        cutoff_hz,
                        resonance: 0.2,
                    });
                }
                91 => {
                    rack_sends[r_idx].0 = norm;
                    let _ = cmd_tx.try_push(RtCommand::SetTrackSends {
                        rack,
                        track: selected_track,
                        send_a: rack_sends[r_idx].0,
                        send_b: rack_sends[r_idx].1,
                    });
                }
                93 => {
                    rack_sends[r_idx].1 = norm;
                    let _ = cmd_tx.try_push(RtCommand::SetTrackSends {
                        rack,
                        track: selected_track,
                        send_a: rack_sends[r_idx].0,
                        send_b: rack_sends[r_idx].1,
                    });
                }
                120 | 123 => {
                    let _ = cmd_tx.try_push(RtCommand::GlobalPanic);
                }
                _ => {
                    for (cc_map, target) in profile.cc_to_macro_table() {
                        if cc_map == cc {
                            let r_idx = rack.index();
                            match target.as_str() {
                                "track_level" | "level" => {
                                    let _ = cmd_tx.try_push(RtCommand::SetTrackGain {
                                        rack,
                                        track: selected_track,
                                        gain: norm * 1.5,
                                    });
                                }
                                "track_pan" | "pan" => {
                                    let _ = cmd_tx.try_push(RtCommand::SetTrackPan {
                                        rack,
                                        track: selected_track,
                                        pan: norm * 2.0 - 1.0,
                                    });
                                }
                                "track_filter" | "filter" | "cutoff" => {
                                    let cutoff_hz = 60.0 * (20_000.0f32 / 60.0).powf(norm);
                                    let _ = cmd_tx.try_push(RtCommand::SetTrackFilter {
                                        rack,
                                        track: selected_track,
                                        mode: SvfMode::LowPass,
                                        cutoff_hz,
                                        resonance: 0.2,
                                    });
                                }
                                "send_a" => {
                                    rack_sends[r_idx].0 = norm;
                                    let _ = cmd_tx.try_push(RtCommand::SetTrackSends {
                                        rack,
                                        track: selected_track,
                                        send_a: rack_sends[r_idx].0,
                                        send_b: rack_sends[r_idx].1,
                                    });
                                }
                                "send_b" => {
                                    rack_sends[r_idx].1 = norm;
                                    let _ = cmd_tx.try_push(RtCommand::SetTrackSends {
                                        rack,
                                        track: selected_track,
                                        send_a: rack_sends[r_idx].0,
                                        send_b: rack_sends[r_idx].1,
                                    });
                                }
                                "macro1" => {
                                    let _ = cmd_tx.try_push(RtCommand::SetTrackModSources {
                                        rack,
                                        track: selected_track,
                                        inputs: ModSourcesInput {
                                            macro1: norm,
                                            ..ModSourcesInput::default()
                                        },
                                    });
                                }
                                "macro2" => {
                                    let _ = cmd_tx.try_push(RtCommand::SetTrackModSources {
                                        rack,
                                        track: selected_track,
                                        inputs: ModSourcesInput {
                                            macro2: norm,
                                            ..ModSourcesInput::default()
                                        },
                                    });
                                }
                                "macro3" => {
                                    let _ = cmd_tx.try_push(RtCommand::SetTrackModSources {
                                        rack,
                                        track: selected_track,
                                        inputs: ModSourcesInput {
                                            macro3: norm,
                                            pitch_bend: 0.0,
                                            motion: 0.0,
                                            ribbon: 0.0,
                                            ..ModSourcesInput::default()
                                        },
                                    });
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        MidiMessage::ProgramChange { ch, program } => {
            let _ = cmd_tx.try_push(RtCommand::QueuePatternLaunch {
                scope: SeqLaunchScope::Rack(RackId::clamped(ch)),
                pattern: PatternId::clamped(program & 0x0F),
                quantize: LaunchQuantize::Bar,
            });
        }
        MidiMessage::Clock => {
            if clock_rx {
                if *clock_prev_us > 0 {
                    let dt = now_us.saturating_sub(*clock_prev_us) as f64;
                    if (5_000.0..=150_000.0).contains(&dt) {
                        *clock_ema_us = if *clock_ema_us <= 0.0 {
                            dt
                        } else {
                            *clock_ema_us * 0.85 + dt * 0.15
                        };
                        // 24 PPQN -> 1 quarter note = 24 * dt_us -> BPM = 60_000_000 / (24 * dt_us).
                        let bpm_x100 = (250_000_000.0 / *clock_ema_us).round() as u32;
                        if (2_000..=30_000).contains(&bpm_x100) {
                            let _ = cmd_tx.try_push(RtCommand::SetBpmX100(bpm_x100));
                        }
                    }
                }
                *clock_prev_us = now_us;
            }
        }
        MidiMessage::Start => {
            if transport_rx {
                let _ = cmd_tx.try_push(RtCommand::Play);
            }
        }
        MidiMessage::Continue => {
            if transport_rx {
                let _ = cmd_tx.try_push(RtCommand::Continue);
            }
        }
        MidiMessage::Stop => {
            if transport_rx {
                let _ = cmd_tx.try_push(RtCommand::Stop);
            }
        }
        MidiMessage::SongPositionPointer { beats_16th } => {
            if transport_rx {
                let _ = cmd_tx.try_push(RtCommand::SetSongPosition { beats_16th });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp16_render::PNG_SIGNATURE;
    use std::sync::atomic::{AtomicU64, Ordering};

    static LIVE_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    #[test]
    fn tdm16_and_s24_packers_apply_dac_stage_polarity_gain_and_tpdf_dither() {
        let mut out = BlockOutput::silent();
        out.tdm[0][0] = 1.0;
        out.tdm[1][0] = -1.0;
        out.tdm[2][0] = f32::NAN;
        out.tdm[3][0] = f32::INFINITY;
        out.tdm[4][0] = 2.5;
        out.tdm[5][0] = -2.5;

        let mut pcm = [0i16; AUDIO_BLOCK_FRAMES * TDM_CHANNELS];
        let mut dither = TpdfDither::seeded(TPDF_SEED_TDM);
        pack_tdm16_s16le(&out, &mut pcm, &mut dither);

        // `-0.5f` DAC stage: +1.0 -> -16383.5, -1.0 -> +16383.5 (180° polarity inversion),
        // NaN/Inf -> silence, out-of-range -> clamped then inverted. Bounded TPDF dither
        // tolerance: every sample within `<= 2 LSB` of the exact `-0.5x` target.
        let target_full_neg = (1.0f32 * OUTPUT_STAGE_GAIN * 32_767.0).round() as i32;
        let target_full_pos = (-OUTPUT_STAGE_GAIN * 32_767.0).round() as i32;
        assert!((i32::from(pcm[0]) - target_full_neg).abs() <= 2);
        assert!((i32::from(pcm[1]) - target_full_pos).abs() <= 2);
        assert!(
            pcm[0] < 0,
            "positive input must invert polarity (pcm[0]={})",
            pcm[0]
        );
        assert!(
            pcm[1] > 0,
            "negative input must invert polarity (pcm[1]={})",
            pcm[1]
        );
        assert!(
            pcm[2].abs() <= 1,
            "NaN scrub + 1 LSB TPDF stays within +-1 LSB"
        );
        assert!(
            pcm[3].abs() <= 1,
            "Inf scrub + 1 LSB TPDF stays within +-1 LSB"
        );
        assert!((i32::from(pcm[4]) - target_full_neg).abs() <= 2);
        assert!((i32::from(pcm[5]) - target_full_pos).abs() <= 2);

        let mut l_in = [0.0f32; AUDIO_BLOCK_FRAMES];
        let mut r_in = [0.0f32; AUDIO_BLOCK_FRAMES];
        l_in[0] = 0.5;
        r_in[0] = -0.5;
        l_in[1] = f32::NAN;
        r_in[1] = 2.0;
        let mut s24 = [0i32; AUDIO_BLOCK_FRAMES * 2];
        let mut dither24 = TpdfDither::seeded(TPDF_SEED_PHONES);
        pack_stereo_s24_le(&l_in, &r_in, &mut s24, &mut dither24);

        // S24 quantization targets under the same `-0.5f` stage (0.5 -> -0.25, -0.5 -> +0.25,
        // NaN -> silence, 2.0 -> clamp 1.0 -> -0.5), each within `<= 2 LSB` after TPDF dither.
        let lsb24 = 1.0f32 / 8_388_608.0;
        assert!(((s24[0] as f32) * lsb24 + 0.25).abs() <= 2.0 * lsb24 + 1e-9);
        assert!(((s24[1] as f32) * lsb24 - 0.25).abs() <= 2.0 * lsb24 + 1e-9);
        assert!(s24[2].abs() <= 1);
        assert!(((s24[3] as f32) * lsb24 + 0.5).abs() <= 2.0 * lsb24 + 1e-9);

        // Full unpack round-trip keeps the polarity-inverted signal within `<= 2 LSB`.
        let mut l_out = [0.0f32; AUDIO_BLOCK_FRAMES];
        let mut r_out = [0.0f32; AUDIO_BLOCK_FRAMES];
        let peak = unpack_stereo_s24_le(&s24, &mut l_out, &mut r_out);
        assert!((l_out[0] + 0.25).abs() <= 2.0 * lsb24 + 1e-9);
        assert!((r_out[0] - 0.25).abs() <= 2.0 * lsb24 + 1e-9);
        assert!(
            l_out[1].abs() <= lsb24 + 1e-9,
            "scrubbed NaN stays within 1 LSB of silence"
        );
        assert!((r_out[1] + 0.5).abs() <= 2.0 * lsb24 + 1e-9);
        assert!(
            peak > 0.4,
            "peak after -6.02 dB stage must stay audible (peak={peak})"
        );

        // Determinism: identical input + identical xorshift32 state -> bit-identical output.
        let mut pcm2 = [0i16; AUDIO_BLOCK_FRAMES * TDM_CHANNELS];
        let mut dither2 = TpdfDither::seeded(TPDF_SEED_TDM);
        pack_tdm16_s16le(&out, &mut pcm2, &mut dither2);
        assert_eq!(pcm, pcm2);
    }

    #[test]
    fn tpdf_dither_is_bounded_triangular_and_deterministic() {
        let mut d = TpdfDither::seeded(TPDF_SEED_TDM);
        assert_eq!(TpdfDither::seeded(0).state_snapshot(), 0x9E37_79B9);
        let mut min = f32::MAX;
        let mut max = f32::MIN;
        let mut non_uniform = false;
        for _ in 0..4_096 {
            let v = d.next_lsb();
            assert!(v.is_finite());
            assert!(
                (-1.0..1.0).contains(&v),
                "TPDF must stay within [-1, 1) LSB (v={v})"
            );
            min = min.min(v);
            max = max.max(v);
            // A 1 LSB triangular distribution must produce near-boundary samples.
            if v > 0.8 || v < -0.8 {
                non_uniform = true;
            }
        }
        assert!(
            min < -0.5 && max > 0.5,
            "triangular amplitude must span the LSB (min={min}, max={max})"
        );
        assert!(non_uniform, "triangular tails must be reachable");

        // Advancing state decorrelates consecutive streams with the same seed.
        let mut a = TpdfDither::seeded(TPDF_SEED_PHONES);
        let mut b = TpdfDither::seeded(TPDF_SEED_PHONES);
        let first = a.next_lsb();
        let second = b.next_lsb();
        assert_eq!(first, second);
        assert!(a.next_lsb() != second);
    }

    #[test]
    fn rawmidi_classification_uses_proc_asound_card_ids() {
        // Card index parsing from `/dev/snd/midiC{card}D{device}` node names.
        assert_eq!(midi_card_index_from_dev_name("midiC0D0"), Some(0));
        assert_eq!(midi_card_index_from_dev_name("midiC3D1"), Some(3));
        assert_eq!(midi_card_index_from_dev_name("midiC12D0"), Some(12));
        assert_eq!(midi_card_index_from_dev_name("controlC0"), None);
        assert_eq!(midi_card_index_from_dev_name("midiXD0"), None);
        assert_eq!(midi_card_index_from_dev_name("midiCxD0"), None);

        // DIN = SP-16 UART-MIDI card ids (`imxaudiomidi` / `imx*` / `sp16*`), case-insensitive.
        assert!(midi_card_id_is_din("imxaudiomidi"));
        assert!(midi_card_id_is_din("IMXAudioMIDI"));
        assert!(midi_card_id_is_din("imx"));
        assert!(midi_card_id_is_din("sp16uart"));
        assert!(midi_card_id_is_din("  imxaudiomidi\n"));

        // USB = every other vendor card id (never a hardcoded `midiC0D0` device index!).
        assert!(!midi_card_id_is_din("UA33"));
        assert!(!midi_card_id_is_din("UMOne"));
        assert!(!midi_card_id_is_din("ak4458audio"));
        assert!(!midi_card_id_is_din("ak4452audio"));
        assert!(!midi_card_id_is_din(""));
        assert!(!midi_card_id_is_din("PioneerDJ"));
    }

    #[test]
    fn prodjlink_eth0_discovery_parses_fib_trie_and_falls_back_to_link_local() {
        // Link-local segment preferred over any other local host address.
        let fib = " |-- 127.0.0.1\n|     /32 host LOCAL\n|-- 169.254.16.16\n|     /32 host LOCAL\n|-- 198.51.100.3\n|     /32 host LOCAL\n";
        assert_eq!(parse_fib_trie_local_ipv4(fib), Some([169, 254, 16, 16]));

        // No link-local present: first non-loopback host address wins (RFC 5737 TEST-NET
        // vector keeps the clean-room audit free of any RFC 1918 literal).
        let fib2 = "|-- 127.0.0.1\n|  /32 host LOCAL\n|-- 192.0.2.3\n|  /32 host LOCAL\n";
        assert_eq!(parse_fib_trie_local_ipv4(fib2), Some([192, 0, 2, 3]));

        // Loopback / unspecified / garbage are never selected.
        assert_eq!(
            parse_fib_trie_local_ipv4("  |-- 127.0.0.1\n  /32 host LOCAL"),
            None
        );
        assert_eq!(
            parse_fib_trie_local_ipv4("  |-- 0.0.0.0\n  /32 host LOCAL"),
            None
        );
        assert_eq!(parse_fib_trie_local_ipv4("not a trie at all"), None);
        assert_eq!(parse_fib_trie_local_ipv4("|-- 300.1.2.3"), None);
        assert_eq!(parse_fib_trie_local_ipv4("|-- 1.2.3.4.5"), None);

        let ip = discover_eth0_ipv4();
        assert_ne!(ip, [0, 0, 0, 0]);
        assert_ne!(ip, [127, 0, 0, 1]);
    }

    #[test]
    fn directed_broadcast_and_route_netmask_parsing_are_bounded_and_truthful() {
        // Canonical Pro DJ Link /16 example and RFC 5737 TEST-NET /24 vector.
        assert_eq!(
            directed_broadcast_ipv4([169, 254, 16, 16], [255, 255, 0, 0]),
            [169, 254, 255, 255]
        );
        assert_eq!(
            directed_broadcast_ipv4([192, 0, 2, 3], [255, 255, 255, 0]),
            [192, 0, 2, 255]
        );
        // Zero and non-contiguous netmasks fall back to limited broadcast.
        assert_eq!(
            directed_broadcast_ipv4([169, 254, 16, 16], [0, 0, 0, 0]),
            [255, 255, 255, 255]
        );
        assert_eq!(
            directed_broadcast_ipv4([192, 0, 2, 3], [255, 0, 255, 0]),
            [255, 255, 255, 255]
        );

        // `/proc/net/route` little-endian hex vectors: 192.0.2.0/24 on eth0.
        let route = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n                     eth0\t000200C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n                     eth0\t00000000\t010200C0\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
        assert_eq!(
            parse_proc_net_route_netmask(route, "eth0", [192, 0, 2, 42]),
            Some([255, 255, 255, 0])
        );
        assert_eq!(
            parse_proc_net_route_netmask(route, "eth0", [198, 51, 100, 7]),
            None
        );
        assert_eq!(
            parse_proc_net_route_netmask(route, "usb0", [192, 0, 2, 42]),
            None
        );
        // Link-local /16 route vector yields the canonical 169.254.255.255 broadcast.
        let ll_route =
            "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
                        eth0\t0000FEA9\t00000000\t0001\t0\t0\t0\t0000FFFF\t0\t0\t0\n";
        assert_eq!(
            parse_proc_net_route_netmask(ll_route, "eth0", PRODJLINK_LINKLOCAL_IPV4),
            Some([255, 255, 0, 0])
        );
        assert_eq!(
            directed_broadcast_ipv4(PRODJLINK_LINKLOCAL_IPV4, [255, 255, 0, 0]),
            [169, 254, 255, 255]
        );
    }

    #[test]
    fn midi_out_pacing_orders_by_sample_offset_and_bounds_delays() {
        assert_eq!(
            midi_out_event_sample_offset(&MidiOutEvent::Clock { sample_offset: 32 }),
            32
        );
        assert_eq!(
            midi_out_event_sample_offset(&MidiOutEvent::NoteOn {
                channel: 0,
                note: 60,
                velocity: 100,
                sample_offset: 999, // clamped to one 64-frame block
            }),
            MIDI_OUT_BLOCK_FRAMES - 1
        );
        assert_eq!(midi_out_event_sample_offset(&MidiOutEvent::Start), 0);

        let mut events = [
            MidiOutEvent::NoteOn {
                channel: 1,
                note: 36,
                velocity: 120,
                sample_offset: 48,
            },
            MidiOutEvent::Clock { sample_offset: 0 },
            MidiOutEvent::ControlChange {
                channel: 1,
                cc: 74,
                value: 64,
                sample_offset: 16,
            },
            MidiOutEvent::Start,
        ];
        order_midi_out_events_by_offset(&mut events);
        let offsets: Vec<u16> = events.iter().map(midi_out_event_sample_offset).collect();
        assert_eq!(offsets, vec![0, 0, 16, 48]);

        // Per-sample pacing: ~22.67 us/sample, rounded to nearest.
        assert_eq!(midi_out_sample_delta_us(0), 0);
        assert_eq!(midi_out_sample_delta_us(1), 23);
        assert_eq!(midi_out_sample_delta_us(15), 340);
        assert_eq!(midi_out_sample_delta_us(64), MIDI_OUT_MAX_BATCH_DELAY_US);
        assert_eq!(midi_out_sample_delta_us(200), MIDI_OUT_MAX_BATCH_DELAY_US);

        // Bounded within the 1,451 us 64-frame block budget.
        assert_eq!(midi_out_pacing_wait_us(0, 16, 0), 363);
        assert_eq!(midi_out_pacing_wait_us(16, 48, 363), 726);
        assert_eq!(midi_out_pacing_wait_us(0, 64, 1_400), 51);
        assert_eq!(midi_out_pacing_wait_us(0, 64, 1_451), 0);
        assert_eq!(midi_out_pacing_wait_us(32, 0, 0), 0);
    }

    #[test]
    fn initial_pool_footprints_match_realistic_budget_pools() {
        let mut total = 0usize;
        for (pool, bytes) in INITIAL_POOL_FOOTPRINTS {
            assert!(
                bytes >= MIB && bytes <= pool.ceiling_bytes(),
                "pool {pool:?} footprint {bytes} out of range"
            );
            assert_ne!(bytes, 1, "placeholder 1-byte reservation still present");
            total = total.saturating_add(bytes);
        }
        assert!(
            total <= sp16_core::APP_MAX_BYTES,
            "initial pool footprints {total} exceed 832 MiB App ceiling"
        );
        // Leaves ample headroom for the 448 MiB SamplePool + dynamic CLAP loads.
        assert!(total <= 64 * MIB);
    }

    #[test]
    fn encoder_accel_run_based_smoke() {
        let mut accel = EncoderAccel::new();
        // warmup first two detents are 1x
        assert_eq!(accel.accelerate(1, 100, 512), 1);
        assert_eq!(accel.accelerate(1, 108, 512), 1);
        // shift bypass handled by caller (accelerate has no shift param)
        let _ = accel.accelerate(1, 116, 512);
    }

    #[test]
    fn gesture_fsm_supports_tap_hold_combo_double_tap_and_home_zero_timer() {
        let mut fsm = PanelGestureState::new();
        // HomeBtn fires immediately on press (INV-V3-04), zero long-press.
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::HomeBtn,
                    pressed: true,
                },
                100,
            ),
            Some(PanelGestureEvent::Tap(ControlId::HomeBtn))
        );
        let mut lp = [None; 4];
        assert_eq!(fsm.poll_long_presses(2_000, &mut lp), 0);

        // Modifier hold consumed by combo emits no tap on release.
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::SceneBtn,
                    pressed: true,
                },
                200,
            ),
            None
        );
        assert!(fsm.is_held_modifier(ControlId::SceneBtn));
        fsm.consume_modifier(ControlId::SceneBtn);
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::SceneBtn,
                    pressed: false,
                },
                550,
            ),
            None
        );

        // Unconsumed double-tap on TrackBtn emits Tap then DoubleTap.
        let _ = fsm.on_edge(
            ButtonEdge {
                control: ControlId::TrackBtn,
                pressed: true,
            },
            1_000,
        );
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::TrackBtn,
                    pressed: false,
                },
                1_050,
            ),
            Some(PanelGestureEvent::Tap(ControlId::TrackBtn))
        );
        let _ = fsm.on_edge(
            ButtonEdge {
                control: ControlId::TrackBtn,
                pressed: true,
            },
            1_150,
        );
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::TrackBtn,
                    pressed: false,
                },
                1_200,
            ),
            Some(PanelGestureEvent::DoubleTap(ControlId::TrackBtn))
        );
    }

    #[test]
    fn prodjlink_beatgrid_steering_and_5s_peer_expiry_work() {
        assert_eq!(compute_beatgrid_steered_bpm_x100(12_800, 0.0), 12_800);
        assert!(compute_beatgrid_steered_bpm_x100(12_800, 50.0) > 12_800);
        assert!(compute_beatgrid_steered_bpm_x100(12_800, -50.0) < 12_800);
        // Bounded to +/- 2.00 BPM even on huge error spikes.
        assert_eq!(compute_beatgrid_steered_bpm_x100(12_800, 10_000.0), 13_000);

        let mut peers = BTreeMap::new();
        peers.insert(1u8, 1_000_000u64);
        peers.insert(2u8, 4_500_000u64);
        let expired = prune_expired_peers(&mut peers, 6_500_000u64);
        assert_eq!(expired, 1);
        assert!(!peers.contains_key(&1));
        assert!(peers.contains_key(&2));
    }

    #[test]
    fn midi_out_encoding_matches_wire_spec() {
        assert_eq!(
            encode_midi_out_event(MidiOutEvent::NoteOn {
                channel: 2,
                note: 60,
                velocity: 110,
                sample_offset: 0,
            }),
            ([0x92, 60, 110, 0, 0, 0, 0, 0, 0, 0, 0, 0], 3)
        );
        assert_eq!(
            encode_midi_out_event(MidiOutEvent::Clock { sample_offset: 0 }),
            ([0xF8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 1)
        );
        assert_eq!(
            encode_midi_out_event(MidiOutEvent::SongPositionPointer { beats_16th: 130 }),
            ([0xF2, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0], 3)
        );
        assert_eq!(
            encode_midi_out_event(MidiOutEvent::SongPosition { beats16: 130 }),
            ([0xF2, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0], 3)
        );
    }

    #[test]
    fn headless_live_runtime_renders_frames_audio_blocks_pngs_and_autosave() {
        let pid = std::process::id();
        let seq = LIVE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("sp16_live_test_{pid}_{seq}"));
        let data_dir = base.join("data");
        let cap_dir = base.join("caps");
        let next_path = base.join("sp16-next");

        let opts = LiveOptions {
            data_dir: data_dir.clone(),
            next_path: next_path.to_string_lossy().into_owned(),
            headless_frames: Some(18),
            capture_dir: Some(cap_dir.clone()),
            telemetry_stdout: false,
            telemetry_dir: None,
            render_backend: RenderBackend::Auto,
        };

        let res = run_live(&opts);
        assert!(res.is_ok(), "headless live run failed: {res:?}");
        if let Ok(summary) = res {
            assert_eq!(summary.frames_rendered, 18);
            assert!(
                summary.audio_blocks_processed >= 10,
                "expected Core 3 audio blocks >= 10, got {}",
                summary.audio_blocks_processed
            );
            assert_eq!(summary.captures_written, 4);
            assert!(summary.autosaved);
        }

        // Verify all 4 PNG captures are valid 800x480 PNGs.
        for name in [
            "live-boot-home.png",
            "live-mixer.png",
            "live-track-fx.png",
            "live-arranger.png",
        ] {
            let p = cap_dir.join(name);
            let bytes = fs::read(&p);
            assert!(bytes.is_ok(), "missing capture {name}");
            if let Ok(b) = bytes {
                assert!(b.len() > 100);
                assert_eq!(&b[0..8], &PNG_SIGNATURE);
            }
        }

        // Verify PlatformConfig & autosave.sixteen were atomically saved and reload cleanly!
        let cfg_path = data_dir.join("config").join("sp16live.cbor");
        assert!(PlatformConfig::load_from_file(&cfg_path).is_ok());

        let bundle_path = data_dir.join("projects").join("autosave.sixteen");
        let reloaded = AtomicFs::load_bundle(&bundle_path);
        assert!(reloaded.is_ok(), "autosave reload failed: {reloaded:?}");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn core2_event_dsf_drive_is_absolute_and_plock_accumulates_relatively() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();

        // 1. Absolute DsfDrive pot: turning DOWN from 0.85 -> 0.75 decreases drive monotonically!
        let _ = apply_core2_event(Core2Event::SetDsfDrive(0.85), &mut model, &mut ui);
        assert!((model.prophet6().drive - 0.85).abs() < 1e-4);
        let _ = apply_core2_event(Core2Event::SetDsfDrive(0.75), &mut model, &mut ui);
        assert!((model.prophet6().drive - 0.75).abs() < 1e-4);
        let _ = apply_core2_event(Core2Event::SetDsfDrive(0.20), &mut model, &mut ui);
        assert!((model.prophet6().drive - 0.20).abs() < 1e-4);

        // 2. Relative HOLD STEP + Turn Knob p-lock accumulation (coarse 0.025 + SHIFT fine 0.005).
        let _ = apply_core2_event(
            Core2Event::AdjustStepPLock {
                step: 3,
                param_idx: 2,
                delta: 1,
                fine: false,
            },
            &mut model,
            &mut ui,
        );
        let v1 = model
            .track(RackId::ZERO, TrackId::ZERO)
            .pattern_or_default(0)
            .steps[3]
            .p_locks[2];
        assert!(v1.is_some_and(|v| (v - 0.525).abs() < 1e-4));

        let _ = apply_core2_event(
            Core2Event::AdjustStepPLock {
                step: 3,
                param_idx: 2,
                delta: 1,
                fine: false,
            },
            &mut model,
            &mut ui,
        );
        let v2 = model
            .track(RackId::ZERO, TrackId::ZERO)
            .pattern_or_default(0)
            .steps[3]
            .p_locks[2];
        assert!(v2.is_some_and(|v| (v - 0.550).abs() < 1e-4));

        let _ = apply_core2_event(
            Core2Event::AdjustStepPLock {
                step: 3,
                param_idx: 2,
                delta: -1,
                fine: true,
            },
            &mut model,
            &mut ui,
        );
        let v3 = model
            .track(RackId::ZERO, TrackId::ZERO)
            .pattern_or_default(0)
            .steps[3]
            .p_locks[2];
        assert!(v3.is_some_and(|v| (v - 0.545).abs() < 1e-4));
    }

    #[test]
    fn model_audio_bridge_bulk_pattern_sync_never_overflows_ring() {
        let mut model = AppModel::new();
        let mut bridge = ModelAudioBridge::from_model(&model);
        let cmd_ring = RtRing::<RtCommand, 256>::new();
        let ctrl_chan = AudioControlChannel::new();
        let clap_reg = BTreeMap::new();
        let dac_target = AtomicU32::new(512);

        // Edit steps across ALL 16 tracks of Rack 0 (16 * 65 = 1,040 commands if pushed to RtRing!).
        for t in 0..TRACK_COUNT {
            let track = TrackId::clamped(t as u8);
            model.dispatch(Command::ToggleStep {
                rack: RackId::ZERO,
                track,
                pattern: 0,
                step: (t * 3) as u8,
            });
        }

        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);

        // Drain into real AudioEngine and verify EVERY single track 0..16 received its step!
        let mut engine = AudioEngine::new();
        ctrl_chan.drain_into(&mut engine);
        while let Some(cmd) = cmd_ring.try_pop() {
            engine.apply_command(cmd);
        }

        for t in 0..TRACK_COUNT {
            let track = TrackId::clamped(t as u8);
            let target_step = StepIdx::clamped((t * 3) as u8);
            let ev = engine.pattern_data(RackId::ZERO, track).step(target_step);
            assert!(
                ev.active,
                "track {t} step {} was dropped during bulk pattern sync!",
                t * 3
            );
        }
    }

    #[test]
    fn model_audio_bridge_syncs_arm_mute_latch_staging_to_core3_rt() {
        let mut model = AppModel::new();
        let mut bridge = ModelAudioBridge::from_model(&model);
        let cmd_ring = RtRing::<RtCommand, 256>::new();
        let ctrl_chan = AudioControlChannel::new();
        let clap_reg = BTreeMap::new();
        let dac_target = AtomicU32::new(512);

        let r0 = RackId::ZERO;
        let r1 = RackId::from_const(1);
        let t3 = TrackId::from_const(3);

        model.dispatch(Command::ArmMuteEnter);
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);

        let mut engine = AudioEngine::new();
        ctrl_chan.drain_into(&mut engine);
        while let Some(cmd) = cmd_ring.try_pop() {
            engine.apply_command(cmd);
        }
        assert!(
            engine.seq.arm_mute.armed,
            "ArmMuteLatch(armed=true) must reach Core 3 RT"
        );

        model.dispatch(Command::ArmMuteToggleRack(r0));
        model.dispatch(Command::ArmMuteToggleTrack(r1, t3));
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);

        ctrl_chan.drain_into(&mut engine);
        while let Some(cmd) = cmd_ring.try_pop() {
            engine.apply_command(cmd);
        }
        assert_eq!(engine.seq.arm_mute.staged_rack_mute_mask, 1);
        assert_eq!(engine.seq.arm_mute.staged_track_mute_mask[1], 1 << 3);
    }

    #[test]
    fn model_audio_bridge_home_knobs_and_lfo_slot4_and_region_reset() {
        let mut model = AppModel::new();
        let mut bridge = ModelAudioBridge::from_model(&model);
        let cmd_ring = RtRing::<RtCommand, 256>::new();
        let ctrl_chan = AudioControlChannel::new();
        let clap_reg = BTreeMap::new();
        let dac_target = AtomicU32::new(512);

        // 1. Turn Home K1..K5 (`RACK VOL`, `PAN`, `SEND A`, `SEND B`, `CUTOFF`).
        model.dispatch(Command::AdjustKnob {
            col: 0,
            delta: 20,
            fine: false,
        }); // RACK VOL 100 -> 120
        model.dispatch(Command::AdjustKnob {
            col: 1,
            delta: 32,
            fine: false,
        }); // PAN 0 -> +32 (+0.5)
        model.dispatch(Command::AdjustKnob {
            col: 2,
            delta: 64,
            fine: false,
        }); // SEND A 0 -> 64
        model.dispatch(Command::AdjustKnob {
            col: 3,
            delta: 32,
            fine: false,
        }); // SEND B 0 -> 32
        model.dispatch(Command::AdjustKnob {
            col: 4,
            delta: -20,
            fine: false,
        }); // CUTOFF

        // 2. Enable user mod_matrix slot 3 AND track LFO dest -> MUST use slot 4 (no collision!).
        model.dispatch(Command::SetTrackModSlot {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            slot: 3,
            mod_slot: ModMatrixSlot {
                source: ModelModSource::Velocity,
                dest: LfoDest::Volume,
                amount: 0.6,
                enabled: true,
            },
        });
        model.dispatch(Command::SetTrackLfo {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            lfo: LfoConfig {
                dest: LfoDest::Cutoff,
                depth: 0.5,
                ..LfoConfig::new()
            },
        });

        // 3. Set a loop region, then clear it back to 0..0 -> MUST send `SliceRegion::FULL`.
        model.dispatch(Command::SetTrackLoop {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            loop_start: 100,
            loop_end: 500,
        });
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);

        let mut saw_rack_gain = false;
        let mut saw_pan = false;
        let mut saw_sends = false;
        let mut saw_pitch = false;
        let mut saw_filter = false;
        let mut saw_slot3_user = false;
        let mut saw_slot4_lfo = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            match cmd {
                RtCommand::SetRackGain { .. } => saw_rack_gain = true,
                RtCommand::SetTrackPan { pan, .. } if (pan - 0.5).abs() < 0.05 => saw_pan = true,
                RtCommand::SetTrackSends { send_a, send_b, .. }
                    if send_a > 0.45 && send_b > 0.20 =>
                {
                    saw_sends = true;
                }
                RtCommand::SetTrackPitch { .. } => saw_pitch = true,
                RtCommand::SetTrackFilter { .. } => saw_filter = true,
                RtCommand::SetModSlot {
                    slot_idx: 3,
                    source: DspModSource::Velocity,
                    ..
                } => saw_slot3_user = true,
                RtCommand::SetModSlot {
                    slot_idx: LFO_DEDICATED_MOD_SLOT,
                    source: DspModSource::Lfo1,
                    dest: ModDest::Cutoff,
                    ..
                } => saw_slot4_lfo = true,
                _ => {}
            }
        }
        assert!(saw_rack_gain, "K1 must emit SetRackGain");
        assert!(saw_pan, "K2 must emit SetTrackPan");
        assert!(saw_sends, "K3/K4 must emit SetTrackSends");
        assert!(!saw_pitch, "K3 (SEND A) must NOT emit SetTrackPitch!");
        assert!(saw_filter, "K5 must emit SetTrackFilter");
        assert!(saw_slot3_user, "user mod_matrix[3] must emit slot 3");
        assert!(saw_slot4_lfo, "track LFO must emit dedicated slot 4");

        // Now clear LFO dest to `None` and reset loop region -> verify ClearModSlot(4) & SliceRegion::FULL!
        model.dispatch(Command::SetTrackLfo {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            lfo: LfoConfig {
                dest: LfoDest::None,
                depth: 0.0,
                ..LfoConfig::new()
            },
        });
        model.dispatch(Command::SetTrackLoop {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            loop_start: 0,
            loop_end: 0,
        });
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);

        let mut saw_clear_lfo_slot4 = false;
        let mut saw_full_region = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            match cmd {
                RtCommand::ClearModSlot {
                    slot_idx: LFO_DEDICATED_MOD_SLOT,
                    ..
                } => saw_clear_lfo_slot4 = true,
                RtCommand::SetTrackRegion { region, .. } if region == SliceRegion::FULL => {
                    saw_full_region = true;
                }
                _ => {}
            }
        }
        assert!(saw_clear_lfo_slot4, "LfoDest::None must clear slot 4");
        assert!(
            saw_full_region,
            "clearing loop must restore SliceRegion::FULL"
        );
    }

    #[test]
    fn persistent_storage_lease_sync_advances_across_ticks() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let mut live_lease = StorageLease::new();
        let mut backend = LinuxStorageOsBackend::new();

        // Tick 1: Begin quiesce (`LiveMounted -> Quiescing`) — MUST NOT reclaim in the same tick!
        let _ = update_ui(&mut model, &mut ui, UiMsg::StorageLeaseBegin);
        sync_storage_lease_phase(&model, "/tmp", &mut live_lease, &mut backend);
        assert_eq!(live_lease.phase(), StorageLeasePhase::Quiescing);

        // Tick 2: Advance (`Quiescing -> Synced`)
        let _ = update_ui(&mut model, &mut ui, UiMsg::StorageLeaseAdvance);
        sync_storage_lease_phase(&model, "/tmp", &mut live_lease, &mut backend);
        assert_eq!(live_lease.phase(), StorageLeasePhase::Synced);

        // Tick 3: Advance (`Synced -> Unmounted`)
        let _ = update_ui(&mut model, &mut ui, UiMsg::StorageLeaseAdvance);
        sync_storage_lease_phase(&model, "/tmp", &mut live_lease, &mut backend);
        assert_eq!(live_lease.phase(), StorageLeasePhase::Unmounted);

        // Tick 4: Return to live (`Unmounted -> Reclaiming -> LiveMounted`)
        let _ = update_ui(&mut model, &mut ui, UiMsg::StorageLeaseReturnLive);
        sync_storage_lease_phase(&model, "/tmp", &mut live_lease, &mut backend);
        assert_eq!(live_lease.phase(), model.storage_lease().phase());
    }

    #[test]
    fn midi_cc_91_and_93_preserve_paired_send_levels() {
        let cmd_ring = RtRing::<RtCommand, 128>::new();
        let mut clk_prev = 0u64;
        let mut clk_ema = 0.0f64;
        let mut rack_sends = [(0.0f32, 0.0f32); RACK_COUNT];

        route_incoming_midi(
            MidiMessage::ControlChange {
                ch: 0,
                cc: 91,
                val: 100,
            },
            TrackId::ZERO,
            false,
            1_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        let first = cmd_ring.try_pop();
        assert!(matches!(
            first,
            Some(RtCommand::SetTrackSends { send_a, send_b, .. })
                if (send_a - (100.0 / 127.0)).abs() < 1e-4 && send_b == 0.0
        ));

        route_incoming_midi(
            MidiMessage::ControlChange {
                ch: 0,
                cc: 93,
                val: 64,
            },
            TrackId::ZERO,
            false,
            2_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        let second = cmd_ring.try_pop();
        assert!(matches!(
            second,
            Some(RtCommand::SetTrackSends { send_a, send_b, .. })
                if (send_a - (100.0 / 127.0)).abs() < 1e-4
                    && (send_b - (64.0 / 127.0)).abs() < 1e-4
        ));
    }

    #[test]
    fn convert_adsr_keeps_zero_ms_instant_and_wires_curve() {
        let mut adsr = AdsrConfig::new();
        adsr.attack_ms = 0.0;
        adsr.hold_ms = 0.0;
        adsr.decay_ms = 0.0;
        adsr.sustain = 0.25;
        adsr.release_ms = 0.0;
        adsr.curve = 0.65;
        let params = convert_adsr(adsr);
        assert_eq!(params.attack_samples, 0);
        assert_eq!(params.hold_samples, 0);
        assert_eq!(params.decay_samples, 0);
        assert_eq!(params.release_samples, 0);
        assert!((params.curve - 0.65).abs() < 1e-6);
    }

    #[test]
    fn model_micro_offset_scales_to_sequencer_ticks_and_tie_maps_to_tie() {
        let mut step = sp16_model::StepData::trigger(100);
        step.micro_offset = 24;
        assert_eq!(convert_step_data(&step).micro_offset_ticks, 119);
        step.micro_offset = -24;
        assert_eq!(convert_step_data(&step).micro_offset_ticks, -120);
        step.micro_offset = 5;
        assert_eq!(convert_step_data(&step).micro_offset_ticks, 25);

        step.kind = ModelStepKind::Tie;
        let tie_ev = convert_step_data(&step);
        assert_eq!(tie_ev.kind, SeqStepKind::Tie);
        assert!(tie_ev.kind.is_tie());
        assert!(!tie_ev.kind.retriggers_voice());
    }

    #[test]
    fn shared_panel_cues_drains_four_simultaneous_pad_hits() {
        let cues = SharedPanelCues::new();
        for (pad, vel) in [(1u8, 80u8), (4, 120), (9, 64), (15, 127)] {
            cues.record_pad_hit(pad, vel);
        }
        let mut hits = [None; 16];
        for (pad, slot) in hits.iter_mut().enumerate() {
            *slot = cues.take_pad_hit(pad);
        }
        assert_eq!(hits[1], Some(80));
        assert_eq!(hits[4], Some(120));
        assert_eq!(hits[9], Some(64));
        assert_eq!(hits[15], Some(127));
        assert_eq!(hits[0], None);
        for pad in 0..16 {
            assert_eq!(cues.take_pad_hit(pad), None);
        }
    }

    #[test]
    fn hash_track_pattern_includes_kind_gate_condition_swing_and_motion_enabled() {
        let mut base = sp16_model::TrackPatternData::new();
        base.steps[0].active = true;
        base.steps[0].kind = ModelStepKind::Trigger;
        let h0 = hash_track_pattern(&base);

        let mut p = base.clone();
        p.steps[0].kind = ModelStepKind::Accent;
        assert_ne!(h0, hash_track_pattern(&p), "step.kind not hashed");

        let mut p = base.clone();
        p.steps[0].gate_ticks = 480;
        assert_ne!(h0, hash_track_pattern(&p), "step.gate_ticks not hashed");

        let mut p = base.clone();
        p.steps[0].condition = ModelTrigCondition::Fill;
        assert_ne!(h0, hash_track_pattern(&p), "step.condition not hashed");

        let mut p = base.clone();
        p.swing_pct = Some(64);
        assert_ne!(h0, hash_track_pattern(&p), "pattern swing_pct not hashed");

        let mut p = base.clone();
        p.motion_enabled[2] = true;
        assert_ne!(
            h0,
            hash_track_pattern(&p),
            "pattern motion_enabled not hashed"
        );
    }

    #[test]
    fn model_audio_bridge_syncs_global_and_pattern_swing_to_rt_engine() {
        let mut model = AppModel::new();
        let mut bridge = ModelAudioBridge::from_model(&model);
        let cmd_ring = RtRing::<RtCommand, 256>::new();
        let ctrl_chan = AudioControlChannel::new();
        let clap_reg = BTreeMap::new();
        let dac_target = AtomicU32::new(512);
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;

        // Global K6 swing change propagates to all tracks via RtCommand::SetPatternSwing.
        model.dispatch(Command::AdjustKnob {
            col: 5,
            delta: 15,
            fine: false,
        });
        assert_eq!(model.swing_pct(), 65);
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);
        ctrl_chan.drain_into(&mut engine);
        let mut got_global = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            if let RtCommand::SetPatternSwing {
                rack,
                track,
                swing_pct,
            } = cmd
            {
                if rack == r0 && track == t0 && swing_pct == 65 {
                    got_global = true;
                }
            }
            engine.apply_command(cmd);
        }
        assert!(got_global, "global K6 swing did not emit SetPatternSwing");
        assert_eq!(engine.seq.track(r0, t0).swing_pct, 65);

        // Pattern-specific swing override propagates to both RT seq and active PatternData.
        model.dispatch(Command::SetPatternSwing {
            rack: r0,
            track: t0,
            pattern: 0,
            swing_pct: Some(70),
        });
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);
        ctrl_chan.drain_into(&mut engine);
        let mut got_pattern = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            if let RtCommand::SetPatternSwing {
                rack,
                track,
                swing_pct,
            } = cmd
            {
                if rack == r0 && track == t0 && swing_pct == 70 {
                    got_pattern = true;
                }
            }
            engine.apply_command(cmd);
        }
        assert!(got_pattern, "pattern swing did not emit SetPatternSwing");
        assert_eq!(engine.seq.track(r0, t0).swing_pct, 70);
        assert_eq!(engine.pattern_data(r0, t0).swing_pct, 70);
    }

    #[test]
    fn model_audio_bridge_syncs_global_bus_volumes() {
        let mut model = AppModel::new();
        let mut bridge = ModelAudioBridge::from_model(&model);
        let cmd_ring = RtRing::<RtCommand, 256>::new();
        let ctrl_chan = AudioControlChannel::new();
        let clap_reg = BTreeMap::new();
        let dac_target = AtomicU32::new(512);

        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 50,
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 1,
            volume: 75,
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 2,
            volume: 120,
        });

        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);

        let mut got_send_a = false;
        let mut got_send_b = false;
        let mut got_master = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            match cmd {
                RtCommand::SetSendReturnGain { bus, gain } if bus.get() == 0 => {
                    assert!((gain - 0.50).abs() < 1e-4);
                    got_send_a = true;
                }
                RtCommand::SetSendReturnGain { bus, gain } if bus.get() == 1 => {
                    assert!((gain - 0.75).abs() < 1e-4);
                    got_send_b = true;
                }
                RtCommand::SetMasterGain { gain } => {
                    assert!((gain - 1.20).abs() < 1e-4);
                    got_master = true;
                }
                _ => {}
            }
        }
        assert!(got_send_a && got_send_b && got_master);
    }

    #[test]
    fn hw01_parse_panel_rx_pots_polarity_deadband_and_dispatch() {
        assert!(parse_panel_rx_pots(&[0u8; 0x2B]).is_none());

        let mut rx = [0u8; PANEL_FRAME_LEN];
        // DSF_DRIVE raw = 0 -> inverted 1023 (1.0)
        rx[0x26..=0x27].copy_from_slice(&0u16.to_be_bytes());
        // MAIN_VOLUME raw = 512 -> direct 512 (~0.5)
        rx[0x28..=0x29].copy_from_slice(&512u16.to_be_bytes());
        // DSF_HP_CUTOFF raw = 223 -> inverted 800
        rx[0x2A..=0x2B].copy_from_slice(&223u16.to_be_bytes());

        let parsed_opt = parse_panel_rx_pots(&rx);
        assert!(parsed_opt.is_some());
        if let Some(parsed) = parsed_opt {
            assert_eq!(parsed.dsf_drive_raw, 1023);
            assert!((parsed.dsf_drive - 1.0).abs() < 1e-4);
            assert_eq!(parsed.main_volume_raw, 512);
            assert!((parsed.main_volume - (512.0 / 1023.0)).abs() < 1e-4);
            assert_eq!(parsed.dsf_hp_cutoff_raw, 800);
        }

        let mut hyst = PanelPotHysteresis::new();
        let (ui_tx, ui_rx) = mpsc::sync_channel::<Core2Event>(16);
        let cmd_ring = RtRing::<RtCommand, 128>::new();
        let dac_target = AtomicU32::new(0);

        // First sample seeds hysteresis and dispatches all 3 pots.
        dispatch_panel_pots(&mut hyst, &rx, &ui_tx, &cmd_ring, &dac_target);
        assert!(matches!(
            ui_rx.try_recv(),
            Ok(Core2Event::SetDsfDrive(v)) if (v - 1.0).abs() < 1e-4
        ));
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::SetMasterGain { gain }) if (gain - (512.0 / 1023.0) * 1.5).abs() < 1e-3
        ));
        assert_eq!(dac_target.load(Ordering::Relaxed), 800);

        // Small jitter (<= 3 LSB) MUST be suppressed by deadband hysteresis.
        rx[0x26..=0x27].copy_from_slice(&3u16.to_be_bytes());
        rx[0x28..=0x29].copy_from_slice(&515u16.to_be_bytes());
        rx[0x2A..=0x2B].copy_from_slice(&226u16.to_be_bytes());
        dispatch_panel_pots(&mut hyst, &rx, &ui_tx, &cmd_ring, &dac_target);
        assert!(ui_rx.try_recv().is_err());
        assert!(cmd_ring.try_pop().is_none());
        assert_eq!(dac_target.load(Ordering::Relaxed), 800);

        // Movement >= 4 LSB MUST pass through and update all targets.
        rx[0x26..=0x27].copy_from_slice(&200u16.to_be_bytes());
        rx[0x28..=0x29].copy_from_slice(&1023u16.to_be_bytes());
        rx[0x2A..=0x2B].copy_from_slice(&500u16.to_be_bytes());
        dispatch_panel_pots(&mut hyst, &rx, &ui_tx, &cmd_ring, &dac_target);
        assert!(matches!(
            ui_rx.try_recv(),
            Ok(Core2Event::SetDsfDrive(v)) if (v - (823.0 / 1023.0)).abs() < 1e-4
        ));
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::SetMasterGain { gain }) if (gain - 1.5).abs() < 1e-3
        ));
        assert_eq!(dac_target.load(Ordering::Relaxed), 523);
    }

    #[test]
    fn hw02_pad_aftertouch_and_noteoff_dispatch() {
        let cmd_ring = RtRing::<RtCommand, 128>::new();
        let rack = RackId::clamped(2);
        let sel_track = TrackId::clamped(5);

        // 1. TrackTrigger poly aftertouch targets pad's track and pushes ModSources + Aftertouch.
        dispatch_pad_aftertouch_or_noteoff(
            PadEvent::Aftertouch {
                pad: 3,
                pressure: 100,
            },
            rack,
            sel_track,
            PadMode::TrackTrigger,
            false,
            false,
            false,
            &cmd_ring,
        );
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::SetTrackModSources { rack: r, track: t, inputs })
                if r == rack && t == TrackId::clamped(3) && (inputs.macro1 - (100.0 / 127.0)).abs() < 1e-4
        ));
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::SetTrackAftertouch { rack: r, track: t, pressure })
                if r == rack && t == TrackId::clamped(3) && (pressure - (100.0 / 127.0)).abs() < 1e-4
        ));

        // 2. Chromatic NoteOff releases selected_track.
        dispatch_pad_aftertouch_or_noteoff(
            PadEvent::NoteOff { pad: 7 },
            rack,
            sel_track,
            PadMode::Chromatic,
            false,
            false,
            false,
            &cmd_ring,
        );
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::ReleaseTrack { rack: r, track: t }) if r == rack && t == sel_track
        ));

        // 3. Mute mode NoteOff MUST NOT release audio voices.
        dispatch_pad_aftertouch_or_noteoff(
            PadEvent::NoteOff { pad: 3 },
            rack,
            sel_track,
            PadMode::Mute,
            false,
            false,
            false,
            &cmd_ring,
        );
        assert!(cmd_ring.try_pop().is_none());

        // 4. Captured pads suppress Aftertouch & NoteOff.
        dispatch_pad_aftertouch_or_noteoff(
            PadEvent::Aftertouch {
                pad: 3,
                pressure: 127,
            },
            rack,
            sel_track,
            PadMode::TrackTrigger,
            false,
            true,
            false,
            &cmd_ring,
        );
        assert!(cmd_ring.try_pop().is_none());
    }

    #[test]
    fn hw04_control_id_rack_mode_undo_redo_save_dispatch() {
        let router = InputRouter::new();
        let (ui_tx, ui_rx) = mpsc::sync_channel::<Core2Event>(16);

        // RackPrev wraps 0 -> 15; RackNext wraps 15 -> 0.
        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::RackPrev),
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
            Ok(Core2Event::Ui(UiMsg::SelectMiniRack(r))) if r == RackId::clamped(15)
        ));

        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::RackNext),
            &router,
            modifier::NONE,
            PadMode::TrackTrigger,
            false,
            0,
            RackId::clamped(15),
            &ui_tx,
        );
        assert!(matches!(
            ui_rx.try_recv(),
            Ok(Core2Event::Ui(UiMsg::SelectMiniRack(r))) if r == RackId::ZERO
        ));

        // ModeBtn(PadMode::Chromatic) -> SurfaceAction::SetPadMode(PadMode::Chromatic).
        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::ModeBtn(PadMode::Chromatic)),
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
                sp16_core::SurfaceAction::SetPadMode(PadMode::Chromatic)
            )))
        ));

        // UndoBtn (plain -> Undo, SHIFT -> Redo), RedoBtn -> Redo, SaveBtn -> SaveProject.
        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::UndoBtn),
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
                sp16_core::SurfaceAction::Undo
            )))
        ));

        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::UndoBtn),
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
                sp16_core::SurfaceAction::Redo
            )))
        ));

        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::RedoBtn),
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
                sp16_core::SurfaceAction::Redo
            )))
        ));

        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::SaveBtn),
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
                sp16_core::SurfaceAction::SaveProject
            )))
        ));
    }

    #[test]
    fn sur01_hold_mute_pad_dispatches_solo_per_active_layer() {
        let (tx, rx) = mpsc::sync_channel::<Core2Event>(8);
        dispatch_hold_mute_pad(true, 3, &tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(Core2Event::Ui(UiMsg::ToggleRackSolo(r))) if r == RackId::clamped(3)
        ));
        dispatch_hold_mute_pad(false, 5, &tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(Core2Event::Ui(UiMsg::ToggleTrackSolo(t))) if t == TrackId::clamped(5)
        ));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn sur02_shift_pad_is_suppressed_outside_rename_or_color_context() {
        assert!(!pad_noteon_allowed(true, false));
        assert!(pad_noteon_allowed(false, false));
        assert!(pad_noteon_allowed(true, true));
        assert!(pad_noteon_allowed(false, true));

        let mut ui = UiState::new();
        assert!(!is_rename_or_color_context(&ui));
        ui.keyboard.open = true;
        ui.keyboard.target = Some(KeyboardTarget::RenameTrack);
        assert!(is_rename_or_color_context(&ui));
        ui.keyboard.target = Some(KeyboardTarget::RenameRack);
        assert!(is_rename_or_color_context(&ui));
        ui.keyboard.target = Some(KeyboardTarget::BrowserSearch);
        assert!(!is_rename_or_color_context(&ui));
    }

    #[test]
    fn sur03_shift_bar_sets_pattern_length_and_plain_bar_selects_page() {
        let (tx, rx) = mpsc::sync_channel::<Core2Event>(16);
        for bar in 0..4u8 {
            dispatch_bar_button(bar, false, &tx);
            assert!(matches!(
                rx.try_recv(),
                Ok(Core2Event::Ui(UiMsg::SetSequencerPage(p))) if p == bar
            ));
            dispatch_bar_button(bar, true, &tx);
            assert!(matches!(
                rx.try_recv(),
                Ok(Core2Event::Ui(UiMsg::SetTrackPatternLength(len)))
                    if len == (bar + 1) * 16
            ));
        }
        // Verify Shift+BAR 3 actually updates the focused track length through update_ui.
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetTrackPatternLength(48));
        assert_eq!(model.track(RackId::ZERO, TrackId::ZERO).pattern_length, 48);
    }

    #[test]
    fn sur04_shift_step_clears_plocks_and_plain_step_toggles() {
        let router = InputRouter::new();
        let (tx, rx) = mpsc::sync_channel::<Core2Event>(8);
        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::StepBtn(3)),
            &router,
            modifier::NONE,
            PadMode::TrackTrigger,
            false,
            1,
            RackId::ZERO,
            &tx,
        );
        assert!(matches!(
            rx.try_recv(),
            Ok(Core2Event::Ui(UiMsg::ToggleSeqStep(19)))
        ));
        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::StepBtn(3)),
            &router,
            modifier::SHIFT,
            PadMode::TrackTrigger,
            true,
            1,
            RackId::ZERO,
            &tx,
        );
        assert!(matches!(
            rx.try_recv(),
            Ok(Core2Event::Ui(UiMsg::ClearStepPLocks(19)))
        ));

        // Real model effect: clear removes p-locks on step 19 while preserving trigger.
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleSeqStep(3));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetStepPLock {
                step: 3,
                param_idx: 0,
                value: Some(0.75),
            },
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::ClearStepPLocks(3));
        let step = model
            .track(RackId::ZERO, TrackId::ZERO)
            .pattern_or_default(0)
            .steps[3];
        assert!(step.active);
        assert!(step.p_locks.iter().all(Option::is_none));
    }

    #[test]
    fn sur06_playhead_uses_rt_global_tick_and_engine_resets_on_stop_start() {
        let mut model = AppModel::new();
        model.dispatch(Command::TogglePlay);
        let mut rt = RtTelemetry {
            global_tick: 5 * SEQ_STEP_TICKS,
            blocks_processed: 1_234_567,
            ..RtTelemetry::default()
        };
        let mut agg = TelemetryAggregator::default();
        let ui_tel = agg.build(&rt, &model);
        assert_eq!(ui_tel.playhead_step, 5);
        assert_eq!(ui_tel.bar, 1);
        assert_eq!(ui_tel.beat, 2);
        assert_eq!(ui_tel.step, 2);

        // Advancing `blocks_processed` while stopped must never move the playhead.
        rt.blocks_processed = 9_999_999;
        model.dispatch(Command::Stop);
        let stopped = agg.build(&rt, &model);
        assert_eq!(stopped.playhead_step, 0);
        assert_eq!(stopped.bar, 1);
        assert_eq!(stopped.beat, 1);
        assert_eq!(stopped.step, 1);
        assert_eq!(rt_playhead_abs_step(&rt, false), 0);
        assert_eq!(rt_playhead_abs_step(&rt, true), 5);

        // Real engine: Stop and Start reset both `seq.global_tick` and telemetry `global_tick`.
        let mut engine = AudioEngine::new();
        engine.apply_command(RtCommand::Play);
        for _ in 0..64 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        assert!(engine.seq.global_tick > 0);
        assert_eq!(engine.last_telemetry().global_tick, engine.seq.global_tick);
        engine.apply_command(RtCommand::Stop);
        assert_eq!(engine.seq.global_tick, 0);
        let _ = engine.process_block_with_elapsed_us(300.0);
        assert_eq!(engine.last_telemetry().global_tick, 0);
        engine.apply_command(RtCommand::Play);
        assert_eq!(engine.seq.global_tick, 0);
        assert!(engine.seq.playing);
    }

    #[test]
    fn telemetry_default_reports_unavailable_zero_thermal() {
        let agg = TelemetryAggregator::default();
        assert_eq!(agg.thermal_c, 0.0);
        let mut agg = TelemetryAggregator::default();
        let model = AppModel::new();
        let rt = RtTelemetry::default();
        let ui = agg.build(&rt, &model);
        assert_eq!(ui.thermal_c, 0.0);
    }

    #[test]
    fn mid02_transport_rx_gating_distinguishes_continue_and_spp_and_tx_gates() {
        let cmd_ring = RtRing::<RtCommand, 128>::new();
        let mut clk_prev = 0u64;
        let mut clk_ema = 0.0f64;
        let mut rack_sends = [(0.0f32, 0.0f32); RACK_COUNT];

        // transport_rx = false blocks Start, Continue, Stop, and SPP.
        for msg in [
            MidiMessage::Start,
            MidiMessage::Continue,
            MidiMessage::Stop,
            MidiMessage::SongPositionPointer { beats_16th: 130 },
        ] {
            route_incoming_midi_with_transport(
                msg,
                TrackId::ZERO,
                false,
                false,
                1_000,
                &mut clk_prev,
                &mut clk_ema,
                &mut rack_sends,
                &cmd_ring,
            );
            assert!(cmd_ring.try_pop().is_none());
        }

        // transport_rx = true: Start -> Play (resets), Continue -> Continue (resumes), etc.
        route_incoming_midi_with_transport(
            MidiMessage::Start,
            TrackId::ZERO,
            false,
            true,
            1_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(cmd_ring.try_pop(), Some(RtCommand::Play)));
        route_incoming_midi_with_transport(
            MidiMessage::Continue,
            TrackId::ZERO,
            false,
            true,
            1_100,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(cmd_ring.try_pop(), Some(RtCommand::Continue)));
        route_incoming_midi_with_transport(
            MidiMessage::Stop,
            TrackId::ZERO,
            false,
            true,
            1_200,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(cmd_ring.try_pop(), Some(RtCommand::Stop)));
        route_incoming_midi_with_transport(
            MidiMessage::SongPositionPointer { beats_16th: 130 },
            TrackId::ZERO,
            false,
            true,
            1_300,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::SetSongPosition { beats_16th: 130 })
        ));

        // Defaults and SharedPanelConfig pack/unpack preserve transport flags.
        let defaults = MidiConfig::new();
        assert!(defaults.transport_rx && defaults.transport_tx);
        let model = AppModel::new();
        let shared = SharedPanelConfig::from_model(&model);
        let cfg = shared.midi_config();
        assert!(cfg.transport_rx && cfg.transport_tx);
        assert!(midi_out_event_allowed(&MidiOutEvent::Start, &cfg));
        assert!(
            midi_out_event_allowed(&MidiOutEvent::Clock { sample_offset: 0 }, &cfg) == cfg.clock_tx
        );

        // Distinct Start vs Continue engine behavior.
        let mut engine = AudioEngine::new();
        engine.apply_command(RtCommand::Play);
        for _ in 0..8 {
            let _ = engine.process_block_with_elapsed_us(300.0);
        }
        let tick_before_continue = engine.seq.global_tick;
        assert!(tick_before_continue > 0);
        engine.apply_command(RtCommand::Continue);
        assert_eq!(engine.seq.global_tick, tick_before_continue);
        engine.apply_command(RtCommand::SetSongPosition { beats_16th: 16 });
        assert_eq!(engine.seq.global_tick, 16 * SEQ_STEP_TICKS);
        engine.apply_command(RtCommand::Play);
        assert_eq!(engine.seq.global_tick, 0);
    }

    #[test]
    fn mid05_macro3_mapping_sets_macro3_not_macro2() {
        let cmd_ring = RtRing::<RtCommand, 128>::new();
        let mut clk_prev = 0u64;
        let mut clk_ema = 0.0f64;
        let mut rack_sends = [(0.0f32, 0.0f32); RACK_COUNT];
        let profile = ExternalControllerProfile::Custom {
            cc_to_macro: vec![(20, "macro3".to_owned())],
        };
        route_incoming_midi_with_profile(
            MidiMessage::ControlChange {
                ch: 0,
                cc: 20,
                val: 127,
            },
            TrackId::ZERO,
            false,
            1_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
            &profile,
        );
        let popped = cmd_ring.try_pop();
        assert!(matches!(popped, Some(RtCommand::SetTrackModSources { .. })));
        if let Some(RtCommand::SetTrackModSources { inputs, .. }) = popped {
            assert!((inputs.macro3 - 1.0).abs() < 1e-4);
            assert_eq!(inputs.macro2, 0.0);
        }
    }

    #[test]
    fn sync_full_model_and_diff_cover_racks_tracks_fx_mod_sidechain_arranger_xyfx_prophet6() {
        let mut model = AppModel::new();
        let r0 = RackId::ZERO;
        let r1 = RackId::clamped(1);
        let t0 = TrackId::ZERO;
        let t2 = TrackId::clamped(2);

        // Initial rich model state (exercises `sync_full_model_to_engine`).
        model.dispatch(Command::TogglePlay);
        model.dispatch(Command::SetBpmX100(13_400));
        model.dispatch(Command::SelectRack(r1));
        model.dispatch(Command::SelectTrack(t2));
        model.dispatch(Command::SelectTrackFxSlot {
            rack: r1,
            track: t2,
            slot: 1,
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 64,
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 1,
            volume: 72,
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 2,
            volume: 110,
        });
        model.dispatch(Command::SetScaleChordConfig(ScaleChordConfig {
            enabled: true,
            root_note: 7,
            scale: ScaleType::Dorian,
            chord_mode: ChordMode::Triad,
            octave: 4,
        }));
        model.dispatch(Command::RackMute {
            rack: r0,
            muted: true,
        });
        model.dispatch(Command::RackSolo {
            rack: r0,
            solo: true,
        });
        model.dispatch(Command::RackVolume {
            rack: r0,
            volume: 0.77,
        });
        model.dispatch(Command::SetRackActivePattern {
            rack: r0,
            pattern: 4,
        });
        model.dispatch(Command::QueuePattern {
            rack: r0,
            pattern: 5,
        });
        model.dispatch(Command::SetRackName {
            rack: r0,
            name: "RackMain".to_owned(),
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Rack { rack: r0, slot: 0 },
            descriptor: FxDescriptorId::STOCK_DELAY,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Rack { rack: r0, slot: 1 },
            descriptor: FxDescriptorId::STUDIO_EQ,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::SendA { slot: 0 },
            descriptor: FxDescriptorId::STOCK_REVERB,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::SendB { slot: 0 },
            descriptor: FxDescriptorId::STUDIO_REVERB,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Master { slot: 0 },
            descriptor: FxDescriptorId::STOCK_LIMITER,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Master { slot: 1 },
            descriptor: FxDescriptorId::STUDIO_COMP,
        });

        let descriptors = [
            FxDescriptorId::STOCK_FILTER,
            FxDescriptorId::STUDIO_SATURATOR,
            sp16_model::clap_descriptor_id("org.sp16.test.fx"),
        ];
        for (slot, &desc) in descriptors.iter().enumerate() {
            model.dispatch(Command::AssignFxSlot {
                target: FxSlotTarget::Track {
                    rack: r0,
                    track: t0,
                    slot: slot as u8,
                },
                descriptor: desc,
            });
        }
        model.dispatch(Command::TrackMute {
            rack: r0,
            track: t0,
            muted: true,
        });
        model.dispatch(Command::TrackSolo {
            rack: r0,
            track: t0,
            solo: true,
        });
        model.dispatch(Command::TrackVolume {
            rack: r0,
            track: t0,
            volume: 0.81,
        });
        model.dispatch(Command::TrackPan {
            rack: r0,
            track: t0,
            pan: -0.3,
        });
        model.dispatch(Command::TrackSendA {
            rack: r0,
            track: t0,
            send_a: 0.4,
        });
        model.dispatch(Command::TrackSendB {
            rack: r0,
            track: t0,
            send_b: 0.2,
        });
        model.dispatch(Command::SetTrackChokeGroup {
            rack: r0,
            track: t0,
            choke_group: 2,
        });
        model.dispatch(Command::TrackOutputRoute {
            rack: r0,
            track: t0,
            route: ModelOutputRoute::Out34,
        });
        model.dispatch(Command::SetTrackPatternLength {
            rack: r0,
            track: t0,
            len: 32,
        });
        model.dispatch(Command::SetTrackLoop {
            rack: r0,
            track: t0,
            loop_start: 100,
            loop_end: 500,
        });
        model.dispatch(Command::SetTrackReverse {
            rack: r0,
            track: t0,
            reverse: true,
        });
        model.dispatch(Command::SetTrackStretchMode {
            rack: r0,
            track: t0,
            mode: ModelStretchMode::Wsola,
        });
        model.dispatch(Command::SetTrackStretchRatio {
            rack: r0,
            track: t0,
            ratio: 1.5,
            source_bpm_x100: Some(12_500),
        });
        model.dispatch(Command::SetTrackSidechainSource {
            rack: r0,
            track: t0,
            source: Some((1, 2)),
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
                attack_ms: 100.0,
                hold_ms: 20.0,
                decay_ms: 300.0,
                sustain: 0.6,
                release_ms: 200.0,
                curve: 0.5,
                ..AdsrConfig::default()
            },
        });
        model.dispatch(Command::SetTrackLfo {
            rack: r0,
            track: t0,
            lfo: LfoConfig {
                shape: ModelLfoShape::Square,
                mode: ModelLfoMode::Sync,
                sync: true,
                rate_hz: 5.0,
                sync_div: 3,
                depth: 0.5,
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
                source: ModelModSource::Velocity,
                dest: LfoDest::Volume,
                amount: 0.4,
                enabled: true,
            },
        });
        model.dispatch(Command::SetTrackModSlot {
            rack: r0,
            track: t0,
            slot: 1,
            mod_slot: ModMatrixSlot {
                source: ModelModSource::Lfo1,
                dest: LfoDest::Pan,
                amount: -0.2,
                enabled: true,
            },
        });
        model.dispatch(Command::SetTrackSlices {
            rack: r0,
            track: t0,
            markers: vec![0, 100, 200],
        });
        model.dispatch(Command::ToggleStep {
            rack: r0,
            track: t0,
            pattern: 4,
            step: 0,
        });
        model.dispatch(Command::SetStepPLock {
            rack: r0,
            track: t0,
            pattern: 4,
            step: 0,
            param_idx: 1,
            value: Some(0.5),
        });
        model.dispatch(Command::SetPatternSwing {
            rack: r0,
            track: t0,
            pattern: 4,
            swing_pct: Some(66),
        });
        model.dispatch(Command::SetFxSlotParam {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            param_idx: 1,
            value: 0.4,
        });
        model.dispatch(Command::SetFxSlotBypass {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            bypassed: true,
        });
        model.dispatch(Command::SetFxTempoSync {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            enabled: true,
        });
        model.dispatch(Command::SetFxDelayMode {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            tape_mode: true,
        });
        model.dispatch(Command::Prophet6Claim(ModelProphet6Owner::Master));
        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerSetSectionBars {
            section: 0,
            bars: 8,
        });
        model.dispatch(Command::ArrangerToggleRackMask {
            section: 0,
            rack: r0,
        });
        model.dispatch(Command::ArrangerSetRackPattern {
            section: 0,
            rack: r0,
            pattern: 3,
        });
        model.dispatch(Command::ArrangerSetTempoOverride {
            section: 0,
            tempo_override_x100: Some(13_500),
        });

        let mut engine = AudioEngine::new();
        sync_full_model_to_engine(&model, &mut engine);
        assert_eq!(engine.seq.track(r0, t0).swing_pct, 66);
        assert_eq!(engine.prophet6.owner(), sp16_audio::Prophet6Owner::Master);

        let mut bridge = ModelAudioBridge::from_model(&model);
        let cmd_ring = RtRing::<RtCommand, 256>::new();
        let ctrl_chan = AudioControlChannel::new();
        let clap_reg = BTreeMap::new();
        let dac_target = AtomicU32::new(0);

        // Diff pass 1: transport/BPM/focus/global buses/scale + launch scope Rack.
        model.dispatch(Command::Stop);
        model.dispatch(Command::SetBpmX100(13_000));
        model.dispatch(Command::SelectRack(r0));
        model.dispatch(Command::SelectTrack(t0));
        model.dispatch(Command::SelectTrackFxSlot {
            rack: r0,
            track: t0,
            slot: 2,
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 40,
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 1,
            volume: 90,
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 2,
            volume: 100,
        });
        model.dispatch(Command::SetScaleChordConfig(ScaleChordConfig {
            enabled: true,
            root_note: 2,
            scale: ScaleType::Major,
            chord_mode: ChordMode::Seventh,
            octave: 3,
        }));
        model.dispatch(Command::SetPatternLaunchScope(ModelLaunchScope::Rack));
        model.dispatch(Command::QueuePattern {
            rack: r1,
            pattern: 2,
        });

        // Rack diff states.
        model.dispatch(Command::RackMute {
            rack: r0,
            muted: false,
        });
        model.dispatch(Command::RackSolo {
            rack: r0,
            solo: false,
        });
        model.dispatch(Command::RackVolume {
            rack: r0,
            volume: 0.5,
        });
        model.dispatch(Command::SetRackActivePattern {
            rack: r0,
            pattern: 0,
        });

        // Track diff states: flips every tracked field.
        model.dispatch(Command::TrackMute {
            rack: r0,
            track: t0,
            muted: false,
        });
        model.dispatch(Command::TrackSolo {
            rack: r0,
            track: t0,
            solo: false,
        });
        model.dispatch(Command::TrackVolume {
            rack: r0,
            track: t0,
            volume: 0.33,
        });
        model.dispatch(Command::TrackPan {
            rack: r0,
            track: t0,
            pan: 0.44,
        });
        model.dispatch(Command::TrackSendA {
            rack: r0,
            track: t0,
            send_a: 0.55,
        });
        model.dispatch(Command::TrackSendB {
            rack: r0,
            track: t0,
            send_b: 0.66,
        });
        model.dispatch(Command::SetTrackChokeGroup {
            rack: r0,
            track: t0,
            choke_group: 3,
        });
        model.dispatch(Command::TrackOutputRoute {
            rack: r0,
            track: t0,
            route: ModelOutputRoute::Out56,
        });
        model.dispatch(Command::SetTrackPatternLength {
            rack: r0,
            track: t0,
            len: 24,
        });
        model.dispatch(Command::SetTrackLoop {
            rack: r0,
            track: t0,
            loop_start: 0,
            loop_end: 0,
        });
        model.dispatch(Command::SetTrackReverse {
            rack: r0,
            track: t0,
            reverse: false,
        });
        model.dispatch(Command::SetTrackStretchMode {
            rack: r0,
            track: t0,
            mode: ModelStretchMode::Pvoc,
        });
        model.dispatch(Command::SetTrackStretchRatio {
            rack: r0,
            track: t0,
            ratio: 0.8,
            source_bpm_x100: None,
        });
        model.dispatch(Command::SetTrackSidechainSource {
            rack: r0,
            track: t0,
            source: None,
        });
        model.dispatch(Command::SetTrackSamplerQuality {
            rack: r0,
            track: t0,
            sinc16: false,
        });
        model.dispatch(Command::SetTrackAdsr {
            rack: r0,
            track: t0,
            adsr: AdsrConfig {
                attack_ms: 5.0,
                hold_ms: 0.0,
                decay_ms: 120.0,
                sustain: 0.9,
                release_ms: 40.0,
                curve: -0.3,
                ..AdsrConfig::default()
            },
        });
        model.dispatch(Command::SetTrackLfo {
            rack: r0,
            track: t0,
            lfo: LfoConfig {
                dest: LfoDest::None,
                depth: 0.0,
                ..LfoConfig::new()
            },
        });
        model.dispatch(Command::SetTrackModSlot {
            rack: r0,
            track: t0,
            slot: 0,
            mod_slot: ModMatrixSlot::empty(),
        });
        model.dispatch(Command::SetTrackModSlot {
            rack: r0,
            track: t0,
            slot: 1,
            mod_slot: ModMatrixSlot {
                source: ModelModSource::Velocity,
                dest: LfoDest::Pitch,
                amount: 0.3,
                enabled: true,
            },
        });
        model.dispatch(Command::SetTrackModSlot {
            rack: r0,
            track: t0,
            slot: 2,
            mod_slot: ModMatrixSlot {
                source: ModelModSource::ModWheel,
                dest: LfoDest::Cutoff,
                amount: 0.2,
                enabled: true,
            },
        });
        model.dispatch(Command::SetStepData {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 1,
            data: sp16_model::StepData::trigger(96),
        });
        model.dispatch(Command::SetStepCondition {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 1,
            condition: ModelTrigCondition::Fill,
        });
        model.dispatch(Command::SetMotionLaneStep {
            rack: r0,
            track: t0,
            pattern: 0,
            lane: 0,
            step: 1,
            value: 77,
        });
        model.dispatch(Command::SetMotionLaneEnabled {
            rack: r0,
            track: t0,
            pattern: 0,
            lane: 0,
            enabled: true,
        });
        model.dispatch(Command::SetPatternSwing {
            rack: r0,
            track: t0,
            pattern: 0,
            swing_pct: Some(50),
        });

        // FX diffs: param/bypass/tempo/delay, replace Studio->Stock, remove CLAP & Rack FX.
        model.dispatch(Command::SetFxSlotParam {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            param_idx: 2,
            value: 0.7,
        });
        model.dispatch(Command::SetFxSlotBypass {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            bypassed: false,
        });
        model.dispatch(Command::SetFxTempoSync {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            enabled: false,
        });
        model.dispatch(Command::SetFxDelayMode {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            tape_mode: false,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 1,
            },
            descriptor: FxDescriptorId::STOCK_FILTER,
        });
        model.dispatch(Command::RemoveFxSlot(FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 2,
        }));
        model.dispatch(Command::RemoveFxSlot(FxSlotTarget::Rack {
            rack: r0,
            slot: 0,
        }));
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Rack { rack: r0, slot: 1 },
            descriptor: sp16_model::clap_descriptor_id("org.sp16.test.missing"),
        });
        model.dispatch(Command::SetFxSlotParam {
            target: FxSlotTarget::Master { slot: 0 },
            param_idx: 0,
            value: 0.25,
        });
        model.dispatch(Command::SetFxSlotParam {
            target: FxSlotTarget::SendA { slot: 0 },
            param_idx: 0,
            value: 0.35,
        });

        // Arranger, wave sampling, Prophet-6, XY FX, config.
        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerToggleRackMask {
            section: 0,
            rack: r1,
        });
        model.dispatch(Command::ArrangerSetPlayingSong(true));
        model.dispatch(Command::WaveEditSetResampleArmed(true));
        model.dispatch(Command::WaveEditStartRecord);
        model.dispatch(Command::Prophet6SetBypass(true));
        model.dispatch(Command::Prophet6SetParam {
            index: sp16_model::PROPHET6_PARAM_CUTOFF,
            value: 0.75,
        });
        model.dispatch(Command::Prophet6SetParam {
            index: sp16_model::PROPHET6_PARAM_DRIVE,
            value: 0.6,
        });
        model.dispatch(Command::SetXyFxMode(sp16_model::XyFxMode::Distortion));
        model.dispatch(Command::SetXyFxPosition {
            x: 0.4,
            y: 0.8,
            touch: true,
        });
        model.dispatch(Command::SetXyFxMix(0.5));
        model.dispatch(Command::SetXyFxTarget(sp16_model::XyFxTarget::Rack(1)));
        model.dispatch(Command::SetXyFxReleaseMs(120.0));
        model.dispatch(Command::SetXyFxTrackMask(0x00FF));
        model.dispatch(Command::SetXyFxToggle {
            hold: Some(true),
            latch: Some(false),
            strip_enabled: Some(true),
            bypass: Some(false),
            reverse: Some(true),
            limiter: Some(true),
        });
        model.dispatch(Command::SetAnalogLimiter(true));
        model.dispatch(Command::SetMidiPass(true));

        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);

        let mut saw_stop = false;
        let mut saw_bpm = false;
        let mut saw_rack_gain = false;
        let mut saw_rack_mute = false;
        let mut saw_queue_rack = false;
        let mut saw_sidechain_disconnect = false;
        let mut saw_stretch = false;
        let mut saw_sampler_quality = false;
        let mut saw_remove_fx = false;
        let mut saw_fx_tempo = false;
        let mut saw_fx_delay = false;
        let mut saw_start_song = false;
        let mut saw_live_resample = false;
        let mut saw_live_rec = false;
        let mut saw_p6_bypass = false;
        let mut saw_p6_drive = false;
        let mut saw_xy_fx = false;
        let mut saw_scale = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            match cmd {
                RtCommand::Stop => saw_stop = true,
                RtCommand::SetBpmX100(13_000) => saw_bpm = true,
                RtCommand::SetRackGain { rack, .. } if rack == r0 => saw_rack_gain = true,
                RtCommand::SetRackMute { rack, muted } if rack == r0 && !muted => {
                    saw_rack_mute = true
                }
                RtCommand::QueuePatternLaunch { .. } => saw_queue_rack = true,
                RtCommand::DisconnectSidechain { .. } => saw_sidechain_disconnect = true,
                RtCommand::SetTrackStretch { .. } => saw_stretch = true,
                RtCommand::SetTrackSamplerQuality {
                    quality: SamplerQuality::Hermite4,
                    ..
                } => saw_sampler_quality = true,
                RtCommand::RemoveFx { .. } => saw_remove_fx = true,
                RtCommand::SetFxTempoSync { enabled: false, .. } => saw_fx_tempo = true,
                RtCommand::SetFxDelayMode {
                    mode: DelayMode::Digital,
                    ..
                } => saw_fx_delay = true,
                RtCommand::StartSongFromSection(_) => saw_start_song = true,
                RtCommand::SetLiveSamplerSource(LiveSamplerSource::MasterResample) => {
                    saw_live_resample = true
                }
                RtCommand::SetLiveRecArmed(true) | RtCommand::StartLiveSamplerNow { .. } => {
                    saw_live_rec = true
                }
                RtCommand::SetProphet6Bypass(true) => saw_p6_bypass = true,
                RtCommand::SetProphet6Drive(_) => saw_p6_drive = true,
                RtCommand::SetXyFx(_) => saw_xy_fx = true,
                RtCommand::SetScale { .. } => saw_scale = true,
                _ => {}
            }
        }
        assert!(saw_stop, "Stop diff missing");
        assert!(saw_bpm, "BPM diff missing");
        assert!(saw_rack_gain && saw_rack_mute, "rack diffs missing");
        assert!(saw_queue_rack, "QueuePatternLaunch missing");
        assert!(saw_sidechain_disconnect, "sidechain disconnect missing");
        assert!(saw_stretch, "stretch diff missing");
        assert!(saw_sampler_quality, "sampler quality diff missing");
        assert!(saw_remove_fx, "RemoveFx diff missing");
        assert!(saw_fx_tempo && saw_fx_delay, "FX tempo/delay diff missing");
        assert!(saw_start_song, "arranger StartSongFromSection missing");
        assert!(
            saw_live_resample && saw_live_rec,
            "live sampler diffs missing"
        );
        assert!(saw_p6_bypass && saw_p6_drive, "Prophet-6 diffs missing");
        assert!(saw_xy_fx, "XY FX diff missing");
        assert!(saw_scale, "scale/chord diff missing");
        assert_eq!(dac_target.load(Ordering::Relaxed), 767);
        // Drains RemoveClapFx + SyncTrackPattern + SyncArrangerSections control messages.
        ctrl_chan.drain_into(&mut engine);

        // Diff pass 2: opposite branches (scope Track/All, sidechain connect, arranger stop,
        // live recording stop, Prophet-6 release, XY FX, headless=false GPIO path).
        model.dispatch(Command::SetPatternLaunchScope(ModelLaunchScope::Track));
        model.dispatch(Command::QueuePattern {
            rack: r1,
            pattern: 3,
        });
        model.dispatch(Command::SetTrackSidechainSource {
            rack: r0,
            track: t0,
            source: Some((2, 4)),
        });
        model.dispatch(Command::SetTrackLoop {
            rack: r0,
            track: t0,
            loop_start: 10,
            loop_end: 90,
        });
        model.dispatch(Command::ArrangerSetPlayingSong(false));
        model.dispatch(Command::ArrangerSetTempoOverride {
            section: 0,
            tempo_override_x100: None,
        });
        model.dispatch(Command::ArrangerRemoveSection(1));
        model.dispatch(Command::WaveEditStopRecord);
        model.dispatch(Command::WaveEditSetResampleArmed(false));
        model.dispatch(Command::Prophet6Release);
        model.dispatch(Command::Prophet6SetBypass(false));
        model.dispatch(Command::Prophet6SetParam {
            index: sp16_model::PROPHET6_PARAM_CUTOFF,
            value: 0.25,
        });
        model.dispatch(Command::SetXyFxMode(sp16_model::XyFxMode::Filter));
        model.dispatch(Command::SetAnalogLimiter(false));
        model.dispatch(Command::SetMidiPass(false));

        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, false);

        let mut saw_connect_sidechain = false;
        let mut saw_stop_song = false;
        let mut saw_release_p6 = false;
        let mut saw_stop_rec = false;
        let mut saw_line_in = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            match cmd {
                RtCommand::ConnectSidechain { .. } => saw_connect_sidechain = true,
                RtCommand::StopSong => saw_stop_song = true,
                RtCommand::ReleaseProphet6 => saw_release_p6 = true,
                RtCommand::StopLiveSampler => saw_stop_rec = true,
                RtCommand::SetLiveSamplerSource(LiveSamplerSource::LineIn) => saw_line_in = true,
                _ => {}
            }
        }
        assert!(saw_connect_sidechain, "sidechain connect missing");
        assert!(saw_stop_song, "StopSong missing");
        assert!(saw_release_p6, "ReleaseProphet6 missing");
        assert!(saw_stop_rec && saw_line_in, "live sampler stop missing");

        // Diff pass 3: launch scope All.
        model.dispatch(Command::SetPatternLaunchScope(ModelLaunchScope::All));
        model.dispatch(Command::QueuePattern {
            rack: r0,
            pattern: 6,
        });
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);
        let mut saw_queue_all = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            if matches!(
                cmd,
                RtCommand::QueuePatternLaunch {
                    scope: SeqLaunchScope::All,
                    ..
                }
            ) {
                saw_queue_all = true;
            }
        }
        assert!(saw_queue_all, "QueuePatternLaunch(All) missing");
    }

    #[test]
    fn gesture_dispatch_and_panel_fsm_cover_all_modes_encoders_strip_and_pot_hysteresis() {
        let router = InputRouter::new();
        let (ui_tx, ui_rx) = mpsc::sync_channel::<Core2Event>(32);

        // DoubleTap / LongPress navigation and secondary screens.
        dispatch_panel_gesture(
            PanelGestureEvent::DoubleTap(ControlId::TrackBtn),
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
            Ok(Core2Event::Ui(UiMsg::NavScreen(ScreenId::TrackView)))
        ));
        dispatch_panel_gesture(
            PanelGestureEvent::DoubleTap(ControlId::SceneBtn),
            &router,
            modifier::NONE,
            PadMode::Mute,
            false,
            0,
            RackId::ZERO,
            &ui_tx,
        );
        assert!(matches!(
            ui_rx.try_recv(),
            Ok(Core2Event::Ui(UiMsg::NavScreen(ScreenId::Mixer)))
        ));
        dispatch_panel_gesture(
            PanelGestureEvent::DoubleTap(ControlId::PatternBtn),
            &router,
            modifier::NONE,
            PadMode::Scene,
            false,
            0,
            RackId::ZERO,
            &ui_tx,
        );
        assert!(matches!(
            ui_rx.try_recv(),
            Ok(Core2Event::Ui(UiMsg::NavScreen(ScreenId::Sequencer)))
        ));
        dispatch_panel_gesture(
            PanelGestureEvent::LongPress(ControlId::StepBtn(5)),
            &router,
            modifier::NONE,
            PadMode::StepSelect,
            false,
            2,
            RackId::ZERO,
            &ui_tx,
        );
        assert!(matches!(
            ui_rx.try_recv(),
            Ok(Core2Event::Ui(UiMsg::SelectSeqStep(37)))
        ));
        dispatch_panel_gesture(
            PanelGestureEvent::LongPress(ControlId::StripModeBtn),
            &router,
            modifier::NONE,
            PadMode::Pattern,
            false,
            0,
            RackId::ZERO,
            &ui_tx,
        );
        assert!(matches!(
            ui_rx.try_recv(),
            Ok(Core2Event::Ui(UiMsg::OpenTouchStripScreen))
        ));

        // RackPrev / RackNext on DoubleTap + LongPress.
        let rack = RackId::clamped(3);
        for ev in [
            PanelGestureEvent::DoubleTap(ControlId::RackPrev),
            PanelGestureEvent::LongPress(ControlId::RackPrev),
        ] {
            dispatch_panel_gesture(
                ev,
                &router,
                modifier::NONE,
                PadMode::TrackTrigger,
                false,
                0,
                rack,
                &ui_tx,
            );
            assert!(matches!(
                ui_rx.try_recv(),
                Ok(Core2Event::Ui(UiMsg::SelectMiniRack(r))) if r == RackId::clamped(2)
            ));
        }
        for ev in [
            PanelGestureEvent::DoubleTap(ControlId::RackNext),
            PanelGestureEvent::LongPress(ControlId::RackNext),
        ] {
            dispatch_panel_gesture(
                ev,
                &router,
                modifier::NONE,
                PadMode::TrackTrigger,
                false,
                0,
                rack,
                &ui_tx,
            );
            assert!(matches!(
                ui_rx.try_recv(),
                Ok(Core2Event::Ui(UiMsg::SelectMiniRack(r))) if r == RackId::clamped(4)
            ));
        }

        // ModeBtn Tap/DoubleTap/LongPress across every pad mode.
        let all_modes = [
            PadMode::TrackTrigger,
            PadMode::Mute,
            PadMode::Chromatic,
            PadMode::Slice,
            PadMode::StepSelect,
            PadMode::Scene,
            PadMode::Pattern,
            PadMode::RackSelect,
        ];
        for &mode in &all_modes {
            for ev in [
                PanelGestureEvent::Tap(ControlId::ModeBtn(mode)),
                PanelGestureEvent::DoubleTap(ControlId::ModeBtn(mode)),
                PanelGestureEvent::LongPress(ControlId::ModeBtn(mode)),
            ] {
                dispatch_panel_gesture(
                    ev,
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
                        sp16_core::SurfaceAction::SetPadMode(m)
                    ))) if m == mode
                ));
            }
            // Generic router resolution path across all pad modes.
            dispatch_panel_gesture(
                PanelGestureEvent::Tap(ControlId::HomeBtn),
                &router,
                modifier::NONE,
                mode,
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
        }
        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::HomeBtn),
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
                sp16_core::SurfaceAction::OpenScreen(ScreenId::Utility)
            )))
        ));
        // Multi-modifier chord is rejected by `InputRouter` (`INV-V3-03`).
        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::HomeBtn),
            &router,
            modifier::SHIFT | modifier::FUNC,
            PadMode::TrackTrigger,
            true,
            0,
            RackId::ZERO,
            &ui_tx,
        );
        assert!(ui_rx.try_recv().is_err());
        // SelectorPush fallback: plain emits UiMsg::SelectorPush; SHIFT resolves ContextSheet.
        dispatch_panel_gesture(
            PanelGestureEvent::Tap(ControlId::SelectorPush),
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
            Ok(Core2Event::Ui(UiMsg::SelectorPush))
        ));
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

        // PanelGestureState FSM: Home zero-delay tap, combo modifier, double tap, long press.
        let mut fsm = PanelGestureState::new();
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::HomeBtn,
                    pressed: true
                },
                10
            ),
            Some(PanelGestureEvent::Tap(ControlId::HomeBtn))
        );
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::HomeBtn,
                    pressed: false
                },
                20
            ),
            None
        );
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::SceneBtn,
                    pressed: true
                },
                100
            ),
            None
        );
        assert!(fsm.is_down(ControlId::SceneBtn));
        assert!(fsm.is_held_modifier(ControlId::SceneBtn));
        assert_eq!(fsm.held_duration_ms(ControlId::SceneBtn, 250), 150);
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::SceneBtn,
                    pressed: false
                },
                200
            ),
            Some(PanelGestureEvent::Tap(ControlId::SceneBtn))
        );
        // Second tap within double-tap window -> DoubleTap.
        let _ = fsm.on_edge(
            ButtonEdge {
                control: ControlId::SceneBtn,
                pressed: true,
            },
            300,
        );
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::SceneBtn,
                    pressed: false
                },
                350
            ),
            Some(PanelGestureEvent::DoubleTap(ControlId::SceneBtn))
        );
        // Step as held modifier: consume suppresses release tap; held_step returns first.
        let _ = fsm.on_edge(
            ButtonEdge {
                control: ControlId::StepBtn(3),
                pressed: true,
            },
            400,
        );
        assert_eq!(fsm.held_step(), Some(3));
        fsm.consume_modifier(ControlId::StepBtn(3));
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::StepBtn(3),
                    pressed: false
                },
                420
            ),
            None
        );
        assert!(fsm.held_step().is_none());
        assert_eq!(fsm.held_duration_ms(ControlId::StepBtn(3), 500), 0);
        // Long press polling (explicit StepBtn binding; combo-modifier keys are excluded).
        let _ = fsm.on_edge(
            ButtonEdge {
                control: ControlId::StepBtn(2),
                pressed: true,
            },
            1_000,
        );
        let mut out = [None; 4];
        assert_eq!(fsm.poll_long_presses(1_599, &mut out), 0);
        let n = fsm.poll_long_presses(1_600, &mut out);
        assert!(n >= 1);
        assert!(out
            .iter()
            .take(n)
            .any(|e| *e == Some(PanelGestureEvent::LongPress(ControlId::StepBtn(2)))));
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::StepBtn(2),
                    pressed: false
                },
                1_650
            ),
            None
        );
        // Unknown control id not present in PANEL_BUTTON_MAP.
        assert_eq!(
            fsm.on_edge(
                ButtonEdge {
                    control: ControlId::PowerKey,
                    pressed: true
                },
                2_000
            ),
            None
        );

        // Encoder acceleration smoke + clamp via max_multiplier.
        let mut accel = EncoderAccel::new();
        assert_eq!(accel.accelerate(0, 100, 512), 0);
        assert_eq!(accel.accelerate(2, 0, 512), 2);
        let _ = accel.accelerate(3, 100, 512);
        let _ = accel.accelerate(3, 111, 512);

        // PanelPotHysteresis direct boundary checks + invalid frame no-op.
        let mut hyst = PanelPotHysteresis::new();
        let mut drive = None;
        assert!(PanelPotHysteresis::update_slot(&mut drive, 500));
        assert!(!PanelPotHysteresis::update_slot(&mut drive, 503));
        assert!(PanelPotHysteresis::update_slot(&mut drive, 504));
        assert!(PanelPotHysteresis::update_slot(&mut drive, 500));
        assert!(!PanelPotHysteresis::update_slot(&mut drive, 502));
        let mut vol = None;
        assert!(PanelPotHysteresis::update_slot(&mut vol, 100));
        assert!(!PanelPotHysteresis::update_slot(&mut vol, 103));
        assert!(PanelPotHysteresis::update_slot(&mut vol, 104));
        let mut hpf = None;
        assert!(PanelPotHysteresis::update_slot(&mut hpf, 100));
        assert_eq!(hpf, Some(100));
        let (short_tx, short_rx) = mpsc::sync_channel::<Core2Event>(4);
        let ring = RtRing::<RtCommand, 128>::new();
        let dac = AtomicU32::new(7);
        dispatch_panel_pots(&mut hyst, &[0u8; 0x2B], &short_tx, &ring, &dac);
        assert!(short_rx.try_recv().is_err());
        assert!(ring.try_pop().is_none());
        assert_eq!(dac.load(Ordering::Relaxed), 7);
    }

    #[test]
    fn midi_routing_covers_notes_ccs_program_clock_profile_targets_and_tx_gates() {
        let cmd_ring = RtRing::<RtCommand, 128>::new();
        let mut clk_prev = 0u64;
        let mut clk_ema = 0.0f64;
        let mut rack_sends = [(0.0f32, 0.0f32); RACK_COUNT];
        let sel = TrackId::clamped(4);

        // NoteOn drum pad range (36..=51) -> track = note - 36, pitch 0, vel clamped.
        route_incoming_midi_with_transport(
            MidiMessage::NoteOn {
                ch: 1,
                note: 39,
                vel: 200,
            },
            sel,
            false,
            true,
            1_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::TriggerTrack {
                rack,
                track,
                velocity: 127,
                pitch_semitones: 0,
                sample_offset: 0,
            }) if rack == RackId::clamped(1) && track == TrackId::clamped(3)
        ));

        // NoteOn outside pad range -> selected track + pitch offset (-48..=48).
        route_incoming_midi_with_transport(
            MidiMessage::NoteOn {
                ch: 0,
                note: 120,
                vel: 64,
            },
            sel,
            false,
            true,
            1_100,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::TriggerTrack {
                track,
                velocity: 64,
                pitch_semitones: 48,
                ..
            }) if track == sel
        ));

        // NoteOff and NoteOn vel=0 both release the matching track.
        route_incoming_midi_with_transport(
            MidiMessage::NoteOff {
                ch: 0,
                note: 36,
                vel: 0,
            },
            sel,
            false,
            true,
            1_200,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::ReleaseTrack { track, .. }) if track == TrackId::ZERO
        ));
        route_incoming_midi_with_transport(
            MidiMessage::NoteOn {
                ch: 0,
                note: 60,
                vel: 0,
            },
            sel,
            false,
            true,
            1_300,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::ReleaseTrack { track, .. }) if track == sel
        ));

        // CC 7 / 10 / 74 / 120 / 123 / unhandled.
        let cc_cases: [(u8, u8, u8); 6] = [
            (7, 127, 0),
            (10, 0, 1),
            (74, 64, 2),
            (120, 0, 3),
            (123, 0, 4),
            (55, 127, 5),
        ];
        for (cc, val, idx) in cc_cases {
            route_incoming_midi_with_transport(
                MidiMessage::ControlChange { ch: 0, cc, val },
                sel,
                false,
                true,
                2_000 + u64::from(idx),
                &mut clk_prev,
                &mut clk_ema,
                &mut rack_sends,
                &cmd_ring,
            );
            match cc {
                7 => assert!(matches!(
                    cmd_ring.try_pop(),
                    Some(RtCommand::SetTrackGain { gain, .. })
                        if (gain - 1.5).abs() < 1e-4
                )),
                10 => assert!(matches!(
                    cmd_ring.try_pop(),
                    Some(RtCommand::SetTrackPan { pan, .. }) if (pan + 1.0).abs() < 1e-4
                )),
                74 => assert!(matches!(
                    cmd_ring.try_pop(),
                    Some(RtCommand::SetTrackFilter {
                        mode: SvfMode::LowPass,
                        ..
                    })
                )),
                120 | 123 => {
                    assert!(matches!(cmd_ring.try_pop(), Some(RtCommand::GlobalPanic)))
                }
                _ => assert!(cmd_ring.try_pop().is_none()),
            }
        }

        // ProgramChange -> quantized pattern launch.
        route_incoming_midi_with_transport(
            MidiMessage::ProgramChange {
                ch: 2,
                program: 0x25,
            },
            sel,
            false,
            true,
            2_100,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::QueuePatternLaunch {
                scope: SeqLaunchScope::Rack(rack),
                pattern,
                quantize: LaunchQuantize::Bar,
            }) if rack == RackId::clamped(2) && pattern == PatternId::clamped(5)
        ));

        // Clock gating, EMA filtering, and BPM clamping.
        route_incoming_midi_with_transport(
            MidiMessage::Clock,
            sel,
            false,
            true,
            1_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(cmd_ring.try_pop().is_none());
        assert_eq!(clk_prev, 0);
        route_incoming_midi_with_transport(
            MidiMessage::Clock,
            sel,
            true,
            true,
            5_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(cmd_ring.try_pop().is_none());
        assert_eq!(clk_prev, 5_000);
        // dt too small (< 5 ms) ignored but prev updates.
        route_incoming_midi_with_transport(
            MidiMessage::Clock,
            sel,
            true,
            true,
            6_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(cmd_ring.try_pop().is_none());
        assert_eq!(clk_prev, 6_000);
        // Valid 20 ms interval -> 125 BPM.
        route_incoming_midi_with_transport(
            MidiMessage::Clock,
            sel,
            true,
            true,
            26_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(
            cmd_ring.try_pop(),
            Some(RtCommand::SetBpmX100(bpm)) if (12_000..=13_000).contains(&bpm)
        ));
        assert!((clk_ema - 20_000.0).abs() < 1e-3);
        // EMA blends subsequent valid intervals.
        route_incoming_midi_with_transport(
            MidiMessage::Clock,
            sel,
            true,
            true,
            36_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(matches!(cmd_ring.try_pop(), Some(RtCommand::SetBpmX100(_))));
        assert!((clk_ema - 18_500.0).abs() < 1e-3);
        // Interval > 150 ms ignored.
        route_incoming_midi_with_transport(
            MidiMessage::Clock,
            sel,
            true,
            true,
            200_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(cmd_ring.try_pop().is_none());
        // Saturating clock timestamp (now < prev) is ignored.
        route_incoming_midi_with_transport(
            MidiMessage::Clock,
            sel,
            true,
            true,
            100_000,
            &mut clk_prev,
            &mut clk_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(cmd_ring.try_pop().is_none());
        // Extreme fast clock -> BPM out of range suppressed.
        let mut fast_prev = 10_000u64;
        let mut fast_ema = 0.0f64;
        route_incoming_midi_with_transport(
            MidiMessage::Clock,
            sel,
            true,
            true,
            15_000,
            &mut fast_prev,
            &mut fast_ema,
            &mut rack_sends,
            &cmd_ring,
        );
        assert!(cmd_ring.try_pop().is_none());
        assert!((fast_ema - 5_000.0).abs() < 1e-3);

        // Profile-driven CC mappings for every target token.
        let profile = ExternalControllerProfile::Custom {
            cc_to_macro: vec![
                (20, "level".to_owned()),
                (21, "track_pan".to_owned()),
                (22, "filter".to_owned()),
                (23, "send_a".to_owned()),
                (24, "send_b".to_owned()),
                (25, "macro1".to_owned()),
                (26, "macro2".to_owned()),
                (27, "macro3".to_owned()),
                (28, "no_such_target".to_owned()),
            ],
        };
        for cc in 20u8..=28 {
            route_incoming_midi_with_profile(
                MidiMessage::ControlChange {
                    ch: 0,
                    cc,
                    val: 127,
                },
                sel,
                false,
                3_000 + u64::from(cc),
                &mut clk_prev,
                &mut clk_ema,
                &mut rack_sends,
                &cmd_ring,
                &profile,
            );
            let popped = cmd_ring.try_pop();
            match cc {
                20 => assert!(matches!(popped, Some(RtCommand::SetTrackGain { .. }))),
                21 => assert!(matches!(popped, Some(RtCommand::SetTrackPan { .. }))),
                22 => assert!(matches!(popped, Some(RtCommand::SetTrackFilter { .. }))),
                23 | 24 => assert!(matches!(popped, Some(RtCommand::SetTrackSends { .. }))),
                25..=27 => {
                    assert!(matches!(popped, Some(RtCommand::SetTrackModSources { .. })))
                }
                _ => assert!(popped.is_none()),
            }
        }

        // Transport gating for default wrapper (`route_incoming_midi` uses transport_rx=true).
        for msg in [
            MidiMessage::Start,
            MidiMessage::Continue,
            MidiMessage::Stop,
            MidiMessage::SongPositionPointer { beats_16th: 8 },
        ] {
            route_incoming_midi(
                msg,
                sel,
                false,
                9_000,
                &mut clk_prev,
                &mut clk_ema,
                &mut rack_sends,
                &cmd_ring,
            );
            assert!(cmd_ring.try_pop().is_some());
        }

        // Outgoing MIDI event gating.
        let mut cfg = MidiConfig::new();
        cfg.clock_tx = false;
        cfg.transport_tx = false;
        assert!(midi_out_event_allowed(
            &MidiOutEvent::NoteOn {
                channel: 0,
                note: 60,
                velocity: 100,
                sample_offset: 0,
            },
            &cfg
        ));
        assert!(!midi_out_event_allowed(
            &MidiOutEvent::Clock { sample_offset: 0 },
            &cfg
        ));
        for ev in [
            MidiOutEvent::Start,
            MidiOutEvent::Continue,
            MidiOutEvent::Stop,
            MidiOutEvent::SongPositionPointer { beats_16th: 1 },
            MidiOutEvent::SongPosition { beats16: 1 },
        ] {
            assert!(!midi_out_event_allowed(&ev, &cfg));
        }
        cfg.clock_tx = true;
        cfg.transport_tx = true;
        assert!(midi_out_event_allowed(
            &MidiOutEvent::Clock { sample_offset: 0 },
            &cfg
        ));
        for ev in [
            MidiOutEvent::Start,
            MidiOutEvent::Continue,
            MidiOutEvent::Stop,
            MidiOutEvent::SongPositionPointer { beats_16th: 1 },
        ] {
            assert!(midi_out_event_allowed(&ev, &cfg));
        }
    }

    #[test]
    fn telemetry_log_rotation_disabled_and_error_paths() {
        let pid = std::process::id();
        let seq = LIVE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("sp16_live_tel_{pid}_{seq}"));
        let _ = fs::remove_dir_all(&base);
        assert!(fs::create_dir_all(&base).is_ok());

        // Disabled writer (no dir, no stdout) drains records without writing.
        let (tx, rx) = TelemetryChannel::with_capacity(4).split();
        let disabled = TelemetryWriter::new(rx, None, 128, 2, false);
        assert!(disabled.is_ok());
        if let Ok(mut writer) = disabled {
            assert!(tx.try_push(TelemetryRecord::now(TelemetryKind::Boot).with_detail("noop")));
            assert_eq!(writer.drain(), 0);
            let st = writer.status();
            assert!(!st.enabled);
            assert_eq!(st.written_records, 0);
        }

        // Forbidden Zero-Flash path rejected at construction.
        let (_, rx_bad) = TelemetryChannel::with_capacity(2).split();
        assert!(TelemetryWriter::new(
            rx_bad,
            Some(PathBuf::from(concat!("/dev/", "mtd0"))),
            1024,
            2,
            false,
        )
        .is_err());

        // Directory path colliding with an existing regular file fails closed.
        let blocked = base.join("not_a_dir");
        assert!(fs::write(&blocked, b"x").is_ok());
        let (tx2, rx2) = TelemetryChannel::with_capacity(4).split();
        let blocked_writer = TelemetryWriter::new(rx2, Some(blocked.clone()), 512, 2, false);
        assert!(blocked_writer.is_ok());
        if let Ok(mut writer) = blocked_writer {
            assert!(!writer.status().usb_ready);
            assert!(writer.status().io_errors >= 1);
            assert!(tx2.try_push(TelemetryRecord::now(TelemetryKind::Xrun)));
            assert_eq!(writer.drain(), 0);
            assert!(writer.status().io_errors >= 2);
        }

        // Rotation with tiny max file bytes and max_files=2 clamps and caps files.
        let rot_dir = base.join("logs");
        let (tx3, rx3) = TelemetryChannel::with_capacity(32).split();
        let rot_writer = TelemetryWriter::new(rx3, Some(rot_dir.clone()), 0, 0, false);
        assert!(rot_writer.is_ok());
        if let Ok(mut writer) = rot_writer {
            for i in 0..6u64 {
                let rec = TelemetryRecord {
                    ts_us: 1_000 + i,
                    kind: TelemetryKind::AudioTick,
                    dsp_load_pct: 10,
                    ..TelemetryRecord::default()
                }
                .with_detail("rotation-tick");
                assert!(tx3.try_push(rec));
            }
            let written = writer.drain();
            assert_eq!(written, 6);
            let st = writer.status();
            assert!(st.enabled && st.usb_ready);
            assert_eq!(st.written_records, 6);
            assert_eq!(st.io_errors, 0);
            assert!(st.rotated_files >= 1);
            assert!(rot_dir.join("sp16live-0.jsonl").exists());
            assert!(!rot_dir.join("sp16live-1.jsonl").exists());
            let line_res = fs::read_to_string(rot_dir.join("sp16live-0.jsonl"));
            assert!(line_res.is_ok(), "rotated jsonl file unreadable");
            if let Ok(line) = line_res {
                assert!(line.contains("rotation-tick") || line.contains("AudioTick"));
            }
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn pdj02_flood_limiter_counts_malformed_datagrams_before_parse() {
        let mut guard = SyncGuard::new(12_000);
        guard.set_stage_lock(false);
        for i in 0..200u64 {
            assert_eq!(
                process_prodjlink_datagram(&mut guard, 50_000, b"garbage", 10_000 + i),
                ProDjLinkDatagramOutcome::Malformed
            );
        }
        let mut ka = [0u8; PRO_DJ_LINK_BEAT_LEN];
        let len = encode_keepalive_packet(&mut ka, 6, [169, 254, 16, 16], b"SP16")
            .unwrap_or(PRO_DJ_LINK_BEAT_LEN);
        assert_eq!(
            process_prodjlink_datagram(&mut guard, 50_000, &ka[..len], 10_200),
            ProDjLinkDatagramOutcome::FloodLimited
        );
        // After the 5 ms window resets, the same valid datagram parses normally.
        assert!(matches!(
            process_prodjlink_datagram(&mut guard, 50_000, &ka[..len], 15_000),
            ProDjLinkDatagramOutcome::Parsed(ProDjLinkPacket::KeepAlive { .. })
        ));
    }

    #[test]
    fn pr25_arranger_section_jump_and_touch_strip_rt_commands() {
        let mut model = AppModel::new();
        let mut bridge = ModelAudioBridge::from_model(&model);
        let cmd_ring = RtRing::<RtCommand, 256>::new();
        let ctrl_chan = AudioControlChannel::new();
        let clap_reg = BTreeMap::new();
        let dac_target = AtomicU32::new(512);

        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerSelectSection(0));
        model.dispatch(Command::ArrangerSetPlayingSong(true));
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);
        let mut saw_start0 = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            if matches!(cmd, RtCommand::StartSongFromSection(0)) {
                saw_start0 = true;
            }
        }
        assert!(saw_start0, "initial arranger start missing");

        // G-10: selecting another section while Song is playing must jump RT section.
        model.dispatch(Command::ArrangerSelectSection(2));
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);
        let mut saw_jump = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            if matches!(cmd, RtCommand::StartSongFromSection(2)) {
                saw_jump = true;
            }
        }
        assert!(saw_jump, "arranger active section jump missing");

        // G-02: UI Touch Strip drag in Pitch mode emits SetTrackPitch to Core 3.
        model.dispatch(Command::SetTouchStripMode(TouchStripMode::Pitch));
        model.dispatch(Command::SetTouchStripPosition(1.0));
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);
        let mut saw_pitch = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            if let RtCommand::SetTrackPitch { semitones, .. } = cmd {
                if (semitones - 12.0).abs() < 1e-3 {
                    saw_pitch = true;
                }
            }
        }
        assert!(saw_pitch, "Touch Strip Pitch RT command missing");

        // G-03: User1 iterates enabled user targets and scales min..max per target.
        model.dispatch(Command::SetTouchStripMode(TouchStripMode::User1));
        model.dispatch(Command::SetTouchStripUserTarget {
            slot: 0,
            target: sp16_model::TouchStripTarget {
                enabled: true,
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                dest: LfoDest::Pan,
                min: 0.2,
                max: 0.8,
                label: "PAN".to_owned(),
            },
        });
        model.dispatch(Command::SetTouchStripUserTarget {
            slot: 1,
            target: sp16_model::TouchStripTarget {
                enabled: true,
                rack: RackId::from_const(1),
                track: TrackId::from_const(2),
                dest: LfoDest::Cutoff,
                min: 0.0,
                max: 1.0,
                label: "CUTOFF".to_owned(),
            },
        });
        model.dispatch(Command::SetTouchStripPosition(0.75));
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);
        let mut saw_pan = false;
        let mut saw_cutoff = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            match cmd {
                RtCommand::SetTrackPan { rack, track, pan }
                    if rack == RackId::ZERO && track == TrackId::ZERO =>
                {
                    // value = 0.2 + 0.75 * 0.6 = 0.65 -> pan = +0.3
                    if (pan - 0.3).abs() < 1e-3 {
                        saw_pan = true;
                    }
                }
                RtCommand::SetTrackFilter {
                    rack,
                    track,
                    cutoff_hz,
                    ..
                } if rack == RackId::from_const(1)
                    && track == TrackId::from_const(2)
                    && cutoff_hz > 60.0
                    && cutoff_hz <= 20_000.0 =>
                {
                    saw_cutoff = true;
                }
                _ => {}
            }
        }
        assert!(saw_pan, "User target Pan RT command missing");
        assert!(saw_cutoff, "User target Cutoff RT command missing");
    }

    #[test]
    fn pr25_preset_delete_and_rename_disk_helpers_work() {
        let mut model = AppModel::new();
        let mut ui_state = UiState::new();
        let dir = std::env::temp_dir().join(format!(
            "sp16_preset_pr25_{}",
            LIVE_TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::create_dir_all(&dir);
        let desc = FxDescriptorId::STOCK_FILTER;
        let fx_id = desc.raw().to_string();
        let preset = FxPreset::new("Warm Bass", "BASS", desc, [0.5; 6]);
        let saved = save_fx_preset_to_disk(&dir, &preset);
        assert!(saved.is_ok());
        let dir_fx = fx_presets_dir(&dir, &fx_id);
        let entries = PresetStore::list_presets(&dir_fx).unwrap_or_default();
        assert_eq!(entries.len(), 1);
        let entry = entries.first().cloned();

        finish_live_preset_rename(&dir, &mut model, &mut ui_state, entry.clone(), "Cool Lead");
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.contains("PRESET RENAMED")));
        let renamed = PresetStore::list_presets(&dir_fx).unwrap_or_default();
        assert_eq!(renamed.len(), 1);
        assert_eq!(renamed.first().map(|e| e.name.as_str()), Some("Cool Lead"));
        let renamed_entry = renamed.first().cloned();

        finish_live_preset_delete(&dir, &mut model, &mut ui_state, renamed_entry);
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.contains("PRESET DELETED")));
        let after_delete = PresetStore::list_presets(&dir_fx).unwrap_or_default();
        assert!(after_delete.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    fn fresh_temp_dir(prefix: &str) -> PathBuf {
        let pid = std::process::id();
        let seq = LIVE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}_{pid}_{seq}"));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn advance_model_storage_lease(model: &mut AppModel, steps: usize) {
        for _ in 0..steps {
            model.dispatch(Command::StorageLeaseAdvance);
        }
    }

    #[test]
    fn handle_ui_effects_executes_all_major_flags_and_config_changes() {
        let base = fresh_temp_dir("sp16_ui_effects");
        let data_dir = base.join("data");
        let config_dir = data_dir.join("config");
        let projects_dir = data_dir.join("projects");
        let plugins_dir = data_dir.join("plugins");
        let samples_dir = data_dir.join("samples");
        let _ = fs::create_dir_all(&config_dir);
        let _ = fs::create_dir_all(&projects_dir);
        let _ = fs::create_dir_all(&plugins_dir);
        let _ = fs::create_dir_all(&samples_dir);
        let config_path = config_dir.join("sp16live.cbor");

        let mut model = AppModel::new();
        let mut ui_state = UiState::new();
        let atomic_fs = AtomicFs::new();
        let budget = Arc::new(MemoryBudget::new());
        let ui_audio_ring = RtRing::<RtCommand, 256>::new();
        let shared_touch_cal = Mutex::new(TouchCalibration::factory_default());
        let mut clap_registry: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();
        let mut clap_ledger = ClapQuarantineLedger::new();
        let mut pending_exit: Option<&'static str> = None;

        let fx = UiEffects {
            write_next_target: Some("menu"),
            save_config: true,
            request_panic: true,
            request_prj_import: true,
            request_prj_export: true,
            request_prophet6_ping_cal: true,
            request_clap_rescan: true,
            request_offline_render: false,
            request_project_save: true,
            request_browser_refresh: true,
            request_usb_rescan: true,
            request_preset_delete: true,
            request_preset_rename: true,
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
        assert!(matches!(
            ui_audio_ring.try_pop(),
            Some(RtCommand::GlobalPanic)
        ));
        assert!(matches!(
            ui_audio_ring.try_pop(),
            Some(RtCommand::StartProphet6PingCal)
        ));
        assert_eq!(pending_exit, Some("menu"));
        assert!(config_path.is_file());
        assert!(projects_dir.join("autosave.sixteen").is_dir());
        assert!(PlatformConfig::load_from_file(&config_path).is_ok());
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("EXPORTED:") || t.starts_with("IMPORT")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn handle_ui_effects_import_failure_variants_and_stage_lock_save_rejection() {
        let base = fresh_temp_dir("sp16_ui_effects_fail");
        let data_dir = base.join("data");
        let config_dir = data_dir.join("config");
        let projects_dir = data_dir.join("projects");
        let plugins_dir = data_dir.join("plugins");
        let _ = fs::create_dir_all(&config_dir);
        let _ = fs::create_dir_all(&projects_dir);
        let _ = fs::create_dir_all(&plugins_dir);
        let config_path = config_dir.join("sp16live.cbor");

        let mut model = AppModel::new();
        let mut ui_state = UiState::new();
        let atomic_fs = AtomicFs::new();
        let budget = Arc::new(MemoryBudget::new());
        let ui_audio_ring = RtRing::<RtCommand, 256>::new();
        let shared_touch_cal = Mutex::new(TouchCalibration::factory_default());
        let mut clap_registry: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();
        let mut clap_ledger = ClapQuarantineLedger::new();
        let mut pending_exit: Option<&'static str> = None;

        let fx = UiEffects {
            request_prj_import: true,
            ..UiEffects::default()
        };
        let run_import = |model: &mut AppModel,
                          ui_state: &mut UiState,
                          clap_registry: &mut BTreeMap<FxDescriptorId, DiscoveredClapPlugin>,
                          clap_ledger: &mut ClapQuarantineLedger,
                          pending_exit: &mut Option<&'static str>| {
            handle_ui_effects(
                fx,
                &data_dir,
                &config_path,
                &projects_dir,
                &plugins_dir,
                model,
                ui_state,
                &atomic_fs,
                &budget,
                &ui_audio_ring,
                &shared_touch_cal,
                clap_registry,
                clap_ledger,
                pending_exit,
                true,
            );
        };
        run_import(
            &mut model,
            &mut ui_state,
            &mut clap_registry,
            &mut clap_ledger,
            &mut pending_exit,
        );
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("NO IMPORT FOUND:")));

        let zip_file = projects_dir.join("import.sp16");
        let _ = fs::write(&zip_file, b"not-a-sp16-zip");
        run_import(
            &mut model,
            &mut ui_state,
            &mut clap_registry,
            &mut clap_ledger,
            &mut pending_exit,
        );
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("IMPORT FAILED:")));

        let prj_dir = projects_dir.join("import.prj");
        let _ = fs::create_dir_all(&prj_dir);
        run_import(
            &mut model,
            &mut ui_state,
            &mut clap_registry,
            &mut clap_ledger,
            &mut pending_exit,
        );
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("IMPORT")));

        model.dispatch(Command::SetStageLock(true));
        let save_fx = UiEffects {
            request_project_save: true,
            ..UiEffects::default()
        };
        handle_ui_effects(
            save_fx,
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
        assert!(!projects_dir.join("autosave.sixteen").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ui_messages_drive_config_fields_touchcal_and_exit_target() {
        let base = fresh_temp_dir("sp16_ui_cfg_msgs");
        let data_dir = base.join("data");
        let config_dir = data_dir.join("config");
        let projects_dir = data_dir.join("projects");
        let plugins_dir = data_dir.join("plugins");
        let _ = fs::create_dir_all(&config_dir);
        let _ = fs::create_dir_all(&projects_dir);
        let _ = fs::create_dir_all(&plugins_dir);
        let config_path = config_dir.join("sp16live.cbor");

        let mut model = AppModel::new();
        let mut ui_state = UiState::new();
        let atomic_fs = AtomicFs::new();
        let budget = Arc::new(MemoryBudget::new());
        let ui_audio_ring = RtRing::<RtCommand, 256>::new();
        let shared_touch_cal = Mutex::new(TouchCalibration::factory_default());
        let mut clap_registry: BTreeMap<FxDescriptorId, DiscoveredClapPlugin> = BTreeMap::new();
        let mut clap_ledger = ClapQuarantineLedger::new();
        let mut pending_exit: Option<&'static str> = None;

        let apply_cfg = |fx: UiEffects,
                         model: &mut AppModel,
                         ui_state: &mut UiState,
                         clap_registry: &mut BTreeMap<FxDescriptorId, DiscoveredClapPlugin>,
                         clap_ledger: &mut ClapQuarantineLedger,
                         pending_exit: &mut Option<&'static str>| {
            handle_ui_effects(
                fx,
                &data_dir,
                &config_path,
                &projects_dir,
                &plugins_dir,
                model,
                ui_state,
                &atomic_fs,
                &budget,
                &ui_audio_ring,
                &shared_touch_cal,
                clap_registry,
                clap_ledger,
                pending_exit,
                true,
            );
        };

        for msg in [
            UiMsg::SetBacklight(3),
            UiMsg::SetDimmer(2),
            UiMsg::SetAnalogLimiter(true),
            UiMsg::SetMidiPass(true),
            UiMsg::SetBufferFrames(sp16_model::AlsaBufferFrames::F128),
            UiMsg::ResetTouchCalDefault,
        ] {
            let label = format!("{msg:?}");
            let fx = update_ui(&mut model, &mut ui_state, msg);
            assert!(fx.save_config, "{label} must request save_config");
            apply_cfg(
                fx,
                &mut model,
                &mut ui_state,
                &mut clap_registry,
                &mut clap_ledger,
                &mut pending_exit,
            );
        }
        assert_eq!(model.config().backlight_level, 3);
        assert_eq!(model.config().led_dimmer, 2);
        assert!(model.config().analog_limiter);
        assert!(model.config().midi_pass);
        assert_eq!(
            model.config().buffer_frames,
            sp16_model::AlsaBufferFrames::F128
        );
        let saved = PlatformConfig::load_from_file(&config_path);
        assert!(saved.is_ok());
        if let Ok(cfg) = saved {
            assert_eq!(cfg.backlight_level, 3);
            assert_eq!(cfg.led_dimmer, 2);
            assert!(cfg.analog_limiter && cfg.midi_pass);
            assert_eq!(cfg.buffer_frames, sp16_model::AlsaBufferFrames::F128);
        }

        let _ = update_ui(&mut model, &mut ui_state, UiMsg::StartTouchCal);
        for sample in [
            sp16_core::RawTouchSample::new(920, 90),
            sp16_core::RawTouchSample::new(80, 90),
            sp16_core::RawTouchSample::new(80, 870),
            sp16_core::RawTouchSample::new(920, 870),
            sp16_core::RawTouchSample::new(500, 480),
        ] {
            let _ = update_ui(&mut model, &mut ui_state, UiMsg::TouchCalRawSample(sample));
        }
        let touch_fx = update_ui(&mut model, &mut ui_state, UiMsg::SaveTouchCal);
        assert!(touch_fx.save_config);
        apply_cfg(
            touch_fx,
            &mut model,
            &mut ui_state,
            &mut clap_registry,
            &mut clap_ledger,
            &mut pending_exit,
        );
        assert!(shared_touch_cal
            .lock()
            .is_ok_and(|guard| *guard == model.config().touch_calibration));

        for (msg, expected) in [
            (UiMsg::PowerReturnToBootmenu, "menu"),
            (UiMsg::PowerSafeOff, "poweroff"),
        ] {
            let fx = update_ui(&mut model, &mut ui_state, msg);
            assert_eq!(fx.write_next_target, Some(expected));
            apply_cfg(
                fx,
                &mut model,
                &mut ui_state,
                &mut clap_registry,
                &mut clap_ledger,
                &mut pending_exit,
            );
            assert_eq!(pending_exit, Some(expected));
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn live_preset_save_load_rename_delete_helpers_cover_success_and_error_branches() {
        let base = fresh_temp_dir("sp16_live_presets");
        let mut model = AppModel::new();
        let mut ui_state = UiState::new();
        let target = focused_track_fx_target(&model);
        model.dispatch(Command::AssignFxSlot {
            target,
            descriptor: FxDescriptorId::STOCK_FILTER,
        });
        model.dispatch(Command::SetFxSlotParam {
            target,
            param_idx: 0,
            value: 0.65,
        });

        finish_live_preset_save(&base, &mut model, &mut ui_state, target);
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("PRESET SAVED:")));
        let entry = model.fx_presets().first().cloned();
        assert!(entry.is_some());

        finish_live_preset_load(&base, &mut model, &mut ui_state, target, entry.clone());
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("PRESET LOADED:")));
        finish_live_preset_load(&base, &mut model, &mut ui_state, target, None);

        finish_live_preset_rename(&base, &mut model, &mut ui_state, entry.clone(), "Warm Lead");
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.contains("Warm Lead")));
        finish_live_preset_rename(&base, &mut model, &mut ui_state, entry.clone(), "   ");
        let renamed_entry = model.fx_presets().first().cloned();
        finish_live_preset_delete(&base, &mut model, &mut ui_state, renamed_entry);
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("PRESET DELETED:")));

        let missing_entry = sp16_model::PresetEntry {
            filename: "missing.preset".to_owned(),
            name: "Missing".to_owned(),
            category: "USER".to_owned(),
            descriptor: FxDescriptorId::STOCK_FILTER,
            plugin_id: None,
        };
        finish_live_preset_delete(
            &base,
            &mut model,
            &mut ui_state,
            Some(missing_entry.clone()),
        );
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("PRESET DELETE FAILED:")));
        finish_live_preset_rename(
            &base,
            &mut model,
            &mut ui_state,
            Some(missing_entry.clone()),
            "New Name",
        );
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("PRESET RENAME FAILED:")));
        finish_live_preset_load(
            &base,
            &mut model,
            &mut ui_state,
            target,
            Some(missing_entry),
        );
        assert!(ui_state
            .toast_message
            .as_deref()
            .is_some_and(|t| t.starts_with("PRESET LOAD FAILED:")));

        let empty_target = FxSlotTarget::Track {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            slot: 2,
        };
        finish_live_preset_save(&base, &mut model, &mut ui_state, empty_target);
        assert_eq!(ui_state.toast_message.as_deref(), Some("NO FX IN SLOT"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn handle_project_browser_action_covers_new_open_saveas_rename_delete_and_stage_lock() {
        let base = fresh_temp_dir("sp16_proj_browser");
        let projects_dir = base.join("projects");
        let _ = fs::create_dir_all(&projects_dir);
        let mut model = AppModel::new();
        let atomic_fs = AtomicFs::new();

        handle_project_browser_action(
            ProjectBrowserAction::New("Tracked Set".to_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert_eq!(model.project_name(), "Tracked Set");
        assert!(model.project_browser().pending_action.is_none());

        handle_project_browser_action(
            ProjectBrowserAction::SaveAs("My Song!!".to_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert_eq!(model.project_name(), "MySong");
        let saved = projects_dir.join("MySong.sixteen");
        assert!(saved.is_dir());
        assert!(!model.is_dirty());

        handle_project_browser_action(
            ProjectBrowserAction::SaveAs(String::new()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert_eq!(model.project_name(), "project");
        assert!(projects_dir.join("project.sixteen").is_dir());

        handle_project_browser_action(
            ProjectBrowserAction::Open(saved.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert_eq!(model.project_name(), "MySong");
        for missing in ["missing.sixteen", "bogus.prj", "bogus.sp16", "notes.txt"] {
            handle_project_browser_action(
                ProjectBrowserAction::Open(
                    projects_dir.join(missing).to_string_lossy().into_owned(),
                ),
                &projects_dir,
                &mut model,
                &atomic_fs,
            );
        }

        handle_project_browser_action(
            ProjectBrowserAction::Rename {
                from: saved.to_string_lossy().into_owned(),
                to: "Renamed".to_owned(),
            },
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        let renamed = projects_dir.join("Renamed.sixteen");
        assert!(renamed.is_dir());
        assert!(!saved.exists());

        let outside = base.join("outside.sixteen");
        let _ = fs::create_dir_all(&outside);
        handle_project_browser_action(
            ProjectBrowserAction::Rename {
                from: outside.to_string_lossy().into_owned(),
                to: "Escaped".to_owned(),
            },
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(outside.is_dir());
        assert!(!projects_dir.join("Escaped.sixteen").exists());

        let stray = projects_dir.join("note.txt");
        let _ = fs::write(&stray, b"hello");
        handle_project_browser_action(
            ProjectBrowserAction::Delete(stray.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(!stray.exists());

        handle_project_browser_action(
            ProjectBrowserAction::Delete(renamed.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(!renamed.exists());
        handle_project_browser_action(
            ProjectBrowserAction::Delete(
                projects_dir
                    .join("does-not-exist.sixteen")
                    .to_string_lossy()
                    .into_owned(),
            ),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        handle_project_browser_action(
            ProjectBrowserAction::Delete(outside.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(outside.is_dir());

        let victim = projects_dir.join("victim.sixteen");
        let _ = fs::create_dir_all(&victim);
        model.dispatch(Command::SetStageLock(true));
        handle_project_browser_action(
            ProjectBrowserAction::Delete(victim.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(victim.is_dir());
        handle_project_browser_action(
            ProjectBrowserAction::SaveAs("BlockedSave".to_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(!projects_dir.join("BlockedSave.sixteen").exists());
        handle_project_browser_action(
            ProjectBrowserAction::New("BlockedNew".to_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert_eq!(model.project_name(), "BlockedSave");
        model.dispatch(Command::SetStageLock(false));
        handle_project_browser_action(
            ProjectBrowserAction::Delete(victim.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(!victim.exists());
        assert!(model
            .project_browser()
            .entries
            .iter()
            .any(|entry| entry.name == "project"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn sync_storage_lease_phase_covers_export_reclaim_cancel_fault_and_error_paths() {
        let base = fresh_temp_dir("sp16_lease");
        let mount = base.to_string_lossy().into_owned();
        let mut backend = LinuxStorageOsBackend::new();

        let mut model = AppModel::new();
        let mut live = StorageLease::new();
        for expected in [
            StorageLeasePhase::Quiescing,
            StorageLeasePhase::Synced,
            StorageLeasePhase::Unmounted,
            StorageLeasePhase::UsbExported,
            StorageLeasePhase::Reclaiming,
            StorageLeasePhase::LiveMounted,
        ] {
            advance_model_storage_lease(&mut model, 1);
            sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
            assert_eq!(live.phase(), expected);
        }

        let mut model = AppModel::new();
        let mut live = StorageLease::new();
        advance_model_storage_lease(&mut model, 3);
        sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::Unmounted);

        let mut model = AppModel::new();
        let mut live = StorageLease::new();
        advance_model_storage_lease(&mut model, 4);
        sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::UsbExported);
        assert_eq!(
            live.exported_target().map(|t| t.device_path()),
            Some("/dev/mmcblk0p1")
        );

        let mut model = AppModel::new();
        let mut live = StorageLease::new();
        advance_model_storage_lease(&mut model, 1);
        sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::Quiescing);
        model.dispatch(Command::StorageLeaseReturnLive);
        sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::LiveMounted);

        let mut model = AppModel::new();
        let mut live = StorageLease::new();
        advance_model_storage_lease(&mut model, 3);
        sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        model.dispatch(Command::StorageLeaseReturnLive);
        sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::LiveMounted);

        live.fail_closed("simulated fault");
        assert_eq!(live.phase(), StorageLeasePhase::Faulted);
        model.dispatch(Command::SetStageLock(true));
        sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::LiveMounted);
        assert!(live.fault_reason().is_none());
        assert!(live.stage_lock());
        assert_eq!(live.host_configured(), backend.is_usb_host_configured());
        model.dispatch(Command::SetStageLock(false));

        let bad_mount = format!("{mount}/../forbidden");
        let mut model = AppModel::new();
        let mut live = StorageLease::new();
        advance_model_storage_lease(&mut model, 1);
        sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::Quiescing);
        advance_model_storage_lease(&mut model, 1);
        sync_storage_lease_phase(&model, &bad_mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::Faulted);
        assert!(live
            .fault_reason()
            .is_some_and(|reason| reason.contains("remount_readonly failed")));

        let mut model = AppModel::new();
        let mut live = StorageLease::new();
        for _ in 0..2 {
            advance_model_storage_lease(&mut model, 1);
            sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        }
        assert_eq!(live.phase(), StorageLeasePhase::Synced);
        advance_model_storage_lease(&mut model, 1);
        sync_storage_lease_phase(&model, &bad_mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::Faulted);
        assert!(live
            .fault_reason()
            .is_some_and(|reason| reason.contains("unmount failed")));

        let mut model = AppModel::new();
        let mut live = StorageLease::new();
        for _ in 0..5 {
            advance_model_storage_lease(&mut model, 1);
            sync_storage_lease_phase(&model, &mount, &mut live, &mut backend);
        }
        assert_eq!(live.phase(), StorageLeasePhase::Reclaiming);
        advance_model_storage_lease(&mut model, 1);
        sync_storage_lease_phase(&model, &bad_mount, &mut live, &mut backend);
        assert_eq!(live.phase(), StorageLeasePhase::Faulted);
        assert!(live
            .fault_reason()
            .is_some_and(|reason| reason.contains("remount_readwrite failed")));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn prodjlink_packet_dispatch_shared_telemetry_and_syncguard_integration() {
        let mut ka = [0u8; PRO_DJ_LINK_BEAT_LEN];
        let ka_len = encode_keepalive_packet(&mut ka, 6, [169, 254, 16, 16], b"SP16")
            .unwrap_or(sp16_core::PRO_DJ_LINK_KEEPALIVE_LEN);
        let mut guard = SyncGuard::new(12_000);
        guard.set_stage_lock(false);
        let ka_outcome = process_prodjlink_datagram(
            &mut guard,
            PRO_DJ_LINK_KEEPALIVE_PORT,
            &ka[..ka_len],
            10_000,
        );
        assert!(matches!(
            ka_outcome,
            ProDjLinkDatagramOutcome::Parsed(ProDjLinkPacket::KeepAlive { device_num: 6, .. })
        ));
        let mut ka_eval = None;
        if let ProDjLinkDatagramOutcome::Parsed(pkt) = ka_outcome {
            ka_eval = guard.evaluate_packet_after_rate(&pkt).ok();
        }
        assert_eq!(ka_eval, Some(None));

        let mut beat_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
        let beat_len = sp16_core::encode_beat_packet(&mut beat_buf, 2, b"CDJ", 12_800, 2, 400)
            .unwrap_or(PRO_DJ_LINK_BEAT_LEN);
        let beat_outcome = process_prodjlink_datagram(
            &mut guard,
            PRO_DJ_LINK_BEAT_PORT,
            &beat_buf[..beat_len],
            20_000,
        );
        assert!(matches!(
            beat_outcome,
            ProDjLinkDatagramOutcome::Parsed(ProDjLinkPacket::Beat { device_num: 2, .. })
        ));
        let mut beat_eval = None;
        if let ProDjLinkDatagramOutcome::Parsed(pkt) = beat_outcome {
            beat_eval = guard.evaluate_packet_after_rate(&pkt).ok();
        }
        assert_eq!(beat_eval, Some(Some(12_800)));
        assert_eq!(guard.current_bpm_x100(), 12_800);

        let mut status_buf = [0u8; sp16_core::PRO_DJ_LINK_STATUS_MIN_LEN];
        let status_len = sp16_core::encode_status_packet(
            &mut status_buf,
            3,
            b"CDJ",
            true,
            true,
            13_000,
            sp16_core::PRO_DJ_LINK_NEUTRAL_PITCH,
        )
        .unwrap_or(sp16_core::PRO_DJ_LINK_STATUS_MIN_LEN);
        let mut locked_guard = SyncGuard::new(12_800);
        let status_outcome = process_prodjlink_datagram(
            &mut locked_guard,
            PRO_DJ_LINK_STATUS_PORT,
            &status_buf[..status_len],
            30_000,
        );
        assert!(matches!(
            status_outcome,
            ProDjLinkDatagramOutcome::Parsed(ProDjLinkPacket::Status { device_num: 3, .. })
        ));
        if let ProDjLinkDatagramOutcome::Parsed(pkt) = status_outcome {
            assert!(locked_guard.evaluate_packet_after_rate(&pkt).is_err());
            locked_guard.set_stage_lock(false);
            assert_eq!(
                locked_guard.evaluate_packet_after_rate(&pkt).ok(),
                Some(Some(13_000))
            );
        }

        let mut slave_buf = [0u8; sp16_core::PRO_DJ_LINK_STATUS_MIN_LEN];
        let slave_len = sp16_core::encode_status_packet(
            &mut slave_buf,
            4,
            b"CDJ",
            true,
            false,
            13_100,
            sp16_core::PRO_DJ_LINK_NEUTRAL_PITCH,
        )
        .unwrap_or(sp16_core::PRO_DJ_LINK_STATUS_MIN_LEN);
        let slave_outcome = process_prodjlink_datagram(
            &mut locked_guard,
            PRO_DJ_LINK_STATUS_PORT,
            &slave_buf[..slave_len],
            40_000,
        );
        if let ProDjLinkDatagramOutcome::Parsed(pkt) = slave_outcome {
            assert_eq!(
                locked_guard.evaluate_packet_after_rate(&pkt).ok(),
                Some(None)
            );
        } else {
            assert!(matches!(slave_outcome, ProDjLinkDatagramOutcome::Malformed));
        }

        let shared = SharedProDjLink::new(true, true, false);
        shared.set_config(false, false, true);
        shared.publish_telemetry(3, 12_800, 2);
        assert_eq!(shared.take_telemetry(), Some((3, 12_800, 2)));
        assert_eq!(shared.take_telemetry(), None);

        let shared_arc = Arc::new(SharedProDjLink::new(true, false, false));
        let ring = Arc::new(RtRing::<RtCommand, 256>::new());
        let shutdown = Arc::new(AtomicBool::new(false));
        let handle = spawn_prodjlink_thread(
            12_000,
            Arc::clone(&shared_arc),
            Arc::clone(&ring),
            Arc::clone(&shutdown),
            true,
        );
        thread::sleep(Duration::from_millis(20));
        shutdown.store(true, Ordering::Release);
        assert!(handle.is_some());
        if let Some(joined) = handle {
            assert!(joined.join().is_ok());
        }
        assert_eq!(THERMAL_CAUTION_MILLIC, 80_000);
        assert_eq!(USB_OVERCURRENT_GPIO_LINE, 14);
    }

    #[test]
    fn thermal_ram_telemetry_record_construction_clamps_and_serializes() {
        let mut rec = TelemetryRecord::now(TelemetryKind::ThermalRam);
        rec.dsp_load_pct = 42;
        rec.xrun_count = 7;
        let thermal_c = 86.5f32;
        rec.temp_mc = thermal_c_to_millicelsius(thermal_c);
        rec.ram_used_mib = 512;
        assert_eq!(rec.temp_mc, 86_500);
        assert!(rec.temp_mc >= THERMAL_CAUTION_MILLIC as u32);
        assert!(thermal_c >= (THERMAL_CAUTION_MILLIC as f32) / 1000.0);
        let line = rec.to_json_line();
        assert!(line.contains("\"kind\":\"ThermalRam\""));
        assert!(line.contains("\"temp_mc\":86500"));
        assert!(line.contains("\"ram_used_mib\":512"));
        assert!(line.ends_with('\n'));
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
#[allow(dead_code)]
pub enum DestructiveWaveEdit {
    Trim,
    Normalize,
    FadeIn,
    FadeOut,
    Reverse,
    Silence,
}

fn validate_safe_wave_bundle_root(bundle_root: &Path) -> Result<(), String> {
    use std::path::Component;

    if bundle_root.as_os_str().is_empty() || bundle_root.as_os_str().as_encoded_bytes().contains(&0)
    {
        return Err("invalid empty or NUL bundle_root path".to_owned());
    }

    let mut is_root = false;
    let mut first_normal_checked = false;
    let mut prefix = PathBuf::new();
    let mut deepest_existing: Option<PathBuf> = None;

    for comp in bundle_root.components() {
        match comp {
            Component::ParentDir => {
                return Err(format!(
                    "refusing bundle_root containing '..': {}",
                    bundle_root.display()
                ));
            }
            Component::RootDir => {
                is_root = true;
                prefix.push(comp.as_os_str());
            }
            Component::Normal(seg) => {
                if is_root && !first_normal_checked {
                    first_normal_checked = true;
                    if seg == "dev" || seg == "sys" || seg == "proc" {
                        return Err(format!(
                            "refusing forbidden system bundle_root: {}",
                            bundle_root.display()
                        ));
                    }
                }
                prefix.push(seg);
                if let Ok(meta) = fs::symlink_metadata(&prefix) {
                    if meta.file_type().is_symlink() {
                        return Err(format!(
                            "refusing symlink in bundle_root path: {}",
                            prefix.display()
                        ));
                    }
                    deepest_existing = Some(prefix.clone());
                }
            }
            Component::CurDir | Component::Prefix(_) => {
                prefix.push(comp.as_os_str());
            }
        }
    }

    if let Some(ancestor) = deepest_existing {
        if let Ok(canon) = fs::canonicalize(&ancestor) {
            if canon.starts_with("/dev") || canon.starts_with("/sys") || canon.starts_with("/proc")
            {
                return Err(format!(
                    "refusing forbidden canonical bundle_root: {}",
                    canon.display()
                ));
            }
        }
    }

    if let Ok(meta) = fs::symlink_metadata(bundle_root) {
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(format!(
                "bundle_root is not a real directory: {}",
                bundle_root.display()
            ));
        }
    }

    Ok(())
}

#[allow(dead_code)]
pub fn apply_destructive_wave_edit_to_track(
    model: &mut AppModel,
    rack: RackId,
    track: TrackId,
    edit: DestructiveWaveEdit,
    input: &[f32],
    bundle_root: &Path,
) -> Result<String, String> {
    use sp16_dsp::wave_edit;

    validate_safe_wave_bundle_root(bundle_root)?;

    let samples_dir = bundle_root.join("samples");
    if let Ok(meta) = fs::symlink_metadata(&samples_dir) {
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(format!(
                "refusing non-directory or symlink samples dir: {}",
                samples_dir.display()
            ));
        }
    } else {
        fs::create_dir_all(&samples_dir).map_err(|e| {
            format!(
                "failed to create samples dir {}: {e}",
                samples_dir.display()
            )
        })?;
    }
    let dir_meta = fs::symlink_metadata(&samples_dir)
        .map_err(|e| format!("failed to stat samples dir {}: {e}", samples_dir.display()))?;
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        return Err(format!(
            "samples dir {} is not a real directory",
            samples_dir.display()
        ));
    }

    let file_name = format!("track-{}-{}.wav", rack.index(), track.index());
    let wav_path = samples_dir.join(&file_name);
    if let Ok(meta) = fs::symlink_metadata(&wav_path) {
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(format!(
                "refusing to overwrite symlink or non-regular wav target: {}",
                wav_path.display()
            ));
        }
    }

    let tmp_path = samples_dir.join(format!("{file_name}.tmp"));
    if let Ok(meta) = fs::symlink_metadata(&tmp_path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing symlink wav temp file: {}",
                tmp_path.display()
            ));
        }
        if meta.file_type().is_file() {
            fs::remove_file(&tmp_path).map_err(|e| {
                format!(
                    "failed to remove stale wav temp {}: {e}",
                    tmp_path.display()
                )
            })?;
        } else {
            return Err(format!(
                "refusing non-regular wav temp path: {}",
                tmp_path.display()
            ));
        }
    }

    let n = input.len().max(1);
    let mut buf = vec![0.0f32; n];
    let m = input.len().min(n);
    buf[..m].copy_from_slice(&input[..m]);
    match edit {
        DestructiveWaveEdit::Trim => {
            let start = model.wave_edit().trim_start;
            let end = model.wave_edit().trim_end;
            if end > start {
                let new_len = wave_edit::wave_trim_in_place(&mut buf, start, end);
                buf.truncate(new_len);
            }
        }
        DestructiveWaveEdit::Normalize => {
            let _ = wave_edit::wave_normalize_peak(&mut buf);
        }
        DestructiveWaveEdit::FadeIn => {
            let frames = (buf.len() / 10).max(1);
            wave_edit::wave_fade_in_out(&mut buf, frames, 0, wave_edit::FadeCurve::Linear);
        }
        DestructiveWaveEdit::FadeOut => {
            let frames = (buf.len() / 10).max(1);
            wave_edit::wave_fade_in_out(&mut buf, 0, frames, wave_edit::FadeCurve::Linear);
        }
        DestructiveWaveEdit::Reverse => {
            wave_edit::wave_reverse_in_place(&mut buf);
        }
        DestructiveWaveEdit::Silence => {
            buf.fill(0.0);
        }
    }

    let wav_bytes =
        sp16_audio::encode_wav_stereo_bytes(&buf, &buf, 44_100, sp16_audio::WavBitDepth::Float32);

    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    opts.custom_flags(O_NOFOLLOW_FLAG);
    let mut file = opts
        .open(&tmp_path)
        .map_err(|e| format!("failed to open wav temp {}: {e}", tmp_path.display()))?;
    if let Err(e) = file.write_all(&wav_bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "failed to write wav temp {}: {e}",
            tmp_path.display()
        ));
    }
    drop(file);
    if let Err(e) = fs::rename(&tmp_path, &wav_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("failed to commit wav {}: {e}", wav_path.display()));
    }
    let dir_handle = fs::File::open(&samples_dir)
        .map_err(|e| format!("failed to open samples dir {}: {e}", samples_dir.display()))?;
    dir_handle
        .sync_all()
        .map_err(|e| format!("failed to sync samples dir {}: {e}", samples_dir.display()))?;

    let rel = format!("samples/{}", file_name);
    model.set_track_sample_id(rack, track, Some(rel.clone()));
    model.mark_scene_dirty(rack);
    Ok(rel)
}

#[cfg(test)]
mod p1_tests {
    use super::*;

    #[test]
    fn audio_beat_sync_toggle_gates_detected_bpm_emission() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        assert!(model.pro_dj_link().audio_beat_sync_enabled);
        assert!(beat_sync_should_feed(true));
        assert!(beat_sync_should_emit_detected_bpm(true));
        let fx = update_ui(&mut model, &mut ui, UiMsg::ToggleAudioBeatSync);
        assert!(fx.save_config);
        assert!(!model.pro_dj_link().audio_beat_sync_enabled);
        assert!(!beat_sync_should_feed(
            model.pro_dj_link().audio_beat_sync_enabled
        ));
        assert!(!beat_sync_should_emit_detected_bpm(
            model.pro_dj_link().audio_beat_sync_enabled
        ));
        let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleAudioBeatSync);
        assert!(model.pro_dj_link().audio_beat_sync_enabled);
        assert!(beat_sync_should_feed(
            model.pro_dj_link().audio_beat_sync_enabled
        ));
        assert!(beat_sync_should_emit_detected_bpm(
            model.pro_dj_link().audio_beat_sync_enabled
        ));
    }

    #[test]
    fn destructive_wave_edit_writes_wav() {
        let mut model = AppModel::new();
        let rack = RackId::ZERO;
        let track = TrackId::ZERO;
        let dir = std::env::temp_dir().join("sp16live_p1_test");
        let _ = std::fs::create_dir_all(&dir);
        let input = vec![0.25f32; 64];
        let res = apply_destructive_wave_edit_to_track(
            &mut model,
            rack,
            track,
            DestructiveWaveEdit::Normalize,
            &input,
            &dir,
        );
        assert!(res.is_ok());
        let rel = res.unwrap_or_default();
        assert!(!rel.is_empty());
        assert!(dir.join(&rel).exists());
        assert!(model.track(rack, track).sample_id.as_deref() == Some(rel.as_str()));
        assert!(model.is_dirty());
    }
}

#[cfg(test)]
mod pr33_regression_tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    static PR33_SEQ: AtomicU64 = AtomicU64::new(1);

    fn pr33_tmp(prefix: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "sp16live_pr33_{prefix}_{}_{}",
            std::process::id(),
            PR33_SEQ.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn s01_01_home_knobs_are_authoritative_and_not_reverted_by_step6() {
        let mut model = AppModel::new();
        let mut bridge = ModelAudioBridge::from_model(&model);
        let cmd_ring = RtRing::<RtCommand, 256>::new();
        let ctrl_chan = AudioControlChannel::new();
        let clap_reg = BTreeMap::new();
        let dac_target = AtomicU32::new(512);

        for (col, delta) in [(0, 20), (1, 32), (2, 64), (3, 32), (4, -20)] {
            model.dispatch(Command::AdjustKnob {
                col,
                delta,
                fine: false,
            });
        }
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);

        let mut last_rack_gain = 0.0f32;
        let mut last_pan = 0.0f32;
        let mut last_sends = (0.0f32, 0.0f32);
        let mut saw_filter = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            match cmd {
                RtCommand::SetRackGain { gain, .. } => last_rack_gain = gain,
                RtCommand::SetTrackPan { pan, .. } => last_pan = pan,
                RtCommand::SetTrackSends { send_a, send_b, .. } => {
                    last_sends = (send_a, send_b);
                }
                RtCommand::SetTrackFilter { .. } => saw_filter = true,
                _ => {}
            }
        }
        assert!((last_rack_gain - 1.2).abs() < 1e-3, "K1 rack gain lost");
        assert!((last_pan - 0.5).abs() < 1e-3, "K2 pan lost");
        assert!(
            last_sends.0 > 0.49 && last_sends.1 > 0.24,
            "K3/K4 sends lost: {:?}",
            last_sends
        );
        assert!(saw_filter, "K5 cutoff filter missing");

        // Second pass with unchanged model must NOT revert any knob-authored field.
        bridge.sync_diff(&model, &cmd_ring, &ctrl_chan, &clap_reg, &dac_target, true);
        let mut saw_revert = false;
        while let Some(cmd) = cmd_ring.try_pop() {
            match cmd {
                RtCommand::SetRackGain { .. }
                | RtCommand::SetTrackPan { .. }
                | RtCommand::SetTrackSends { .. } => saw_revert = true,
                _ => {}
            }
        }
        assert!(!saw_revert, "step 6 reverted Home K1-K5 knob state");
    }

    #[test]
    fn s01_04_sync_full_emits_transport_arranger_sidechain_quality_stretch_and_prophet_drive() {
        let mut model = AppModel::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let target = FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        };
        model.dispatch(Command::TogglePlay);
        model.dispatch(Command::SetTrackStretchRatio {
            rack: r0,
            track: t0,
            ratio: 1.5,
            source_bpm_x100: None,
        });
        model.dispatch(Command::SetTrackSidechainSource {
            rack: r0,
            track: t0,
            source: Some((1, 2)),
        });
        model.dispatch(Command::SetTrackSamplerQuality {
            rack: r0,
            track: t0,
            sinc16: true,
        });
        model.dispatch(Command::Prophet6SetParam {
            index: PROPHET6_PARAM_DRIVE,
            value: 0.6,
        });
        model.dispatch(Command::AssignFxSlot {
            target,
            descriptor: FxDescriptorId::STOCK_DELAY,
        });
        model.dispatch(Command::SetFxTempoSync {
            target,
            enabled: true,
        });
        model.dispatch(Command::SetFxDelayMode {
            target,
            tape_mode: true,
        });
        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerSetPlayingSong(true));

        let mut engine = AudioEngine::new();
        sync_full_model_to_engine(&model, &mut engine);

        assert!(engine.seq.playing, "transport Play missing from full sync");
        assert!(
            engine.seq.arranger.playing && engine.seq.arranger.section_count >= 1,
            "arranger sections/song playback missing from full sync"
        );
        let cfg = engine.track_config(r0, t0);
        assert!(
            (cfg.time_stretch_ratio - 1.5).abs() < 1e-5,
            "stretch ratio not synced"
        );
        assert_eq!(cfg.sampler_quality, SamplerQuality::Sinc16);
        assert!(
            engine.sidechain_graph().edge_count() > 0,
            "sidechain edge missing from full sync"
        );
        assert!(
            (engine.prophet6.drive_norm() - 0.6).abs() < 1e-4,
            "Prophet-6 drive missing from full sync"
        );
    }

    #[test]
    fn s01_06_browser_preview_restores_rack0_track15_sample_slot() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::ZERO;
        let t15 = TrackId::from_const(15);
        engine.apply_command(RtCommand::SetTrackSampleSlot {
            rack: r0,
            track: t15,
            sample_slot: Some(42),
        });
        let ctrl = AudioControlChannel::new();
        let buf = SampleBuffer::from_mono(&[0.1f32; 256]);
        ctrl.push(AudioControlMsg::InsertSample {
            slot: PREVIEW_SAMPLE_SLOT,
            buffer: buf,
            assign_to: None,
            trigger_preview: true,
        });
        ctrl.drain_into(&mut engine);
        assert_eq!(engine.track_config(r0, t15).sample_slot, Some(42));
    }

    #[test]
    fn s01_17_offline_render_clears_active_on_error_and_surfaces_toast() {
        let base = pr33_tmp("offline_render_err");
        let renders = base.join("renders");
        let _ = fs::create_dir_all(renders.join("Mixdown-master.wav.tmp"));
        let mut model = AppModel::new();
        let budget = Arc::new(MemoryBudget::new());

        let res = execute_offline_render(&base, &mut model, &budget);
        assert!(
            res.is_err(),
            "offline render should fail on blocked tmp path"
        );
        assert!(
            !model.offline_render().active,
            "offline render active flag stayed true after Err"
        );

        let mut ui_state = UiState::new();
        let atomic_fs = AtomicFs::new();
        let ring = RtRing::<RtCommand, 256>::new();
        let touch = Mutex::new(TouchCalibration::factory_default());
        let mut clap_registry = BTreeMap::new();
        let mut clap_ledger = ClapQuarantineLedger::new();
        let mut pending_exit: Option<&'static str> = None;
        handle_ui_effects(
            UiEffects {
                request_offline_render: true,
                ..UiEffects::default()
            },
            &base,
            &base.join("sp16live.cbor"),
            &base.join("projects"),
            &base.join("plugins"),
            &mut model,
            &mut ui_state,
            &atomic_fs,
            &budget,
            &ring,
            &touch,
            &mut clap_registry,
            &mut clap_ledger,
            &mut pending_exit,
            true,
        );
        assert!(
            ui_state
                .toast_message
                .as_deref()
                .is_some_and(|t| t.starts_with("RENDER FAILED")),
            "offline render error toast missing: {:?}",
            ui_state.toast_message
        );
        assert!(!model.offline_render().active);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn s01_07_touch_strip_send_targets_preserve_paired_send_and_snapshot_mirror() {
        let target_a = sp16_model::TouchStripTarget {
            enabled: true,
            rack: RackId::ZERO,
            track: TrackId::from_const(1),
            dest: LfoDest::SendA,
            min: 0.0,
            max: 1.0,
            label: "SEND A".to_owned(),
        };
        let cmd_a = touch_strip_target_command(&target_a, 0.75, (0.2, 0.6));
        assert!(matches!(cmd_a, Some(RtCommand::SetTrackSends { .. })));
        if let Some(RtCommand::SetTrackSends {
            rack,
            track,
            send_a,
            send_b,
        }) = cmd_a
        {
            assert_eq!(rack, RackId::ZERO);
            assert_eq!(track, TrackId::from_const(1));
            assert!((send_a - 0.75).abs() < 1e-5);
            assert!((send_b - 0.6).abs() < 1e-5);
        }
        let target_b = sp16_model::TouchStripTarget {
            dest: LfoDest::SendB,
            ..target_a
        };
        let cmd_b = touch_strip_target_command(&target_b, 0.25, (0.2, 0.6));
        assert!(matches!(cmd_b, Some(RtCommand::SetTrackSends { .. })));
        if let Some(RtCommand::SetTrackSends { send_a, send_b, .. }) = cmd_b {
            assert!((send_a - 0.2).abs() < 1e-5);
            assert!((send_b - 0.25).abs() < 1e-5);
        }

        let mut model = AppModel::new();
        model.dispatch(Command::TrackSendA {
            rack: RackId::ZERO,
            track: TrackId::from_const(1),
            send_a: 0.35,
        });
        model.dispatch(Command::TrackSendB {
            rack: RackId::ZERO,
            track: TrackId::from_const(1),
            send_b: 0.65,
        });
        let cfg = SharedPanelConfig::from_model(&model);
        let guard = match cfg.track_sends.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let paired = paired_track_sends(&guard, RackId::ZERO, TrackId::from_const(1));
        assert!((paired.0 - 0.35).abs() < 1e-5);
        assert!((paired.1 - 0.65).abs() < 1e-5);
    }

    #[test]
    fn s01_08_combo_modifier_keys_never_emit_generic_tap_fallback_long_press() {
        let mut fsm = PanelGestureState::new();
        let combo_keys = [
            ControlId::SceneBtn,
            ControlId::TrackBtn,
            ControlId::PatternBtn,
            ControlId::MuteBtn,
        ];
        for control in combo_keys {
            let _ = fsm.on_edge(
                ButtonEdge {
                    control,
                    pressed: true,
                },
                100,
            );
            let mut out = [None; 4];
            assert_eq!(fsm.poll_long_presses(1_000, &mut out), 0);
            assert!(out.iter().all(Option::is_none));
        }
        let router = InputRouter::new();
        let (ui_tx, ui_rx) = mpsc::sync_channel::<Core2Event>(8);
        for control in combo_keys {
            dispatch_panel_gesture(
                PanelGestureEvent::LongPress(control),
                &router,
                modifier::NONE,
                PadMode::TrackTrigger,
                false,
                0,
                RackId::ZERO,
                &ui_tx,
            );
            assert!(ui_rx.try_recv().is_err());
        }
    }

    #[test]
    fn s01_09_thermal_millicelsius_keeps_over_temperature_readings() {
        assert_eq!(thermal_c_to_millicelsius(86.5), 86_500);
        assert_eq!(thermal_c_to_millicelsius(80.0), 80_000);
        assert_eq!(thermal_c_to_millicelsius(f32::NAN), 0);
        let mut rec = TelemetryRecord::now(TelemetryKind::ThermalRam);
        rec.temp_mc = thermal_c_to_millicelsius(86.5);
        assert!(rec.to_json_line().contains("\"temp_mc\":86500"));
    }

    #[test]
    fn s01_10_dac_gate_transmits_on_first_tick_even_when_code_matches_nominal() {
        assert!(dac7811_should_transmit(None, 3276));
        assert!(!dac7811_should_transmit(Some(3276), 3276));
        assert!(dac7811_should_transmit(Some(3276), 3275));
    }

    #[test]
    fn s01_11_project_rename_and_delete_reject_traversal_and_escape() {
        let base = pr33_tmp("s01_11_projects");
        let projects_dir = base.join("projects");
        let outside = base.join("outside.sixteen");
        assert!(fs::create_dir_all(&projects_dir).is_ok());
        assert!(fs::create_dir_all(&outside).is_ok());
        let src = projects_dir.join("Source.sixteen");
        assert!(fs::create_dir_all(&src).is_ok());
        let mut model = AppModel::new();
        let atomic_fs = AtomicFs::new();

        for bad_to in [
            "..",
            "../Escape",
            "/abs/Escape",
            "nested/Escape",
            ".",
            "..\\Escape",
            "",
        ] {
            assert!(
                sanitize_project_stem(bad_to).is_none(),
                "rename target '{bad_to}' must be rejected"
            );
            handle_project_browser_action(
                ProjectBrowserAction::Rename {
                    from: src.to_string_lossy().into_owned(),
                    to: bad_to.to_owned(),
                },
                &projects_dir,
                &mut model,
                &atomic_fs,
            );
        }
        assert!(src.is_dir());
        assert!(!base.join("Escape.sixteen").exists());
        assert!(!projects_dir.join("nested").exists());

        handle_project_browser_action(
            ProjectBrowserAction::Rename {
                from: src.to_string_lossy().into_owned(),
                to: "..".to_owned(),
            },
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        let escape_via_parent = projects_dir.join("..").join("outside.sixteen");
        handle_project_browser_action(
            ProjectBrowserAction::Delete(escape_via_parent.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(outside.is_dir());
        handle_project_browser_action(
            ProjectBrowserAction::Delete(outside.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(outside.is_dir());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn s01_12_rt_pattern_launch_counter_and_bar_crossing_commit_into_model() {
        let mut model = AppModel::new();
        model.dispatch(Command::QueuePattern {
            rack: RackId::ZERO,
            pattern: 5,
        });
        assert_eq!(model.rack(RackId::ZERO).queued_pattern, Some(5));
        let mut last_seen = 0u32;
        let launch_tel = RtTelemetry {
            pattern_launches_committed: 1,
            ..RtTelemetry::default()
        };
        commit_rt_pattern_launches_into_model(&mut model, 0, &launch_tel, &mut last_seen);
        assert_eq!(last_seen, 1);
        assert_eq!(model.rack(RackId::ZERO).active_pattern, 5);
        assert_eq!(model.rack(RackId::ZERO).queued_pattern, None);

        model.dispatch(Command::QueuePattern {
            rack: RackId::ZERO,
            pattern: 7,
        });
        let bar_ticks = (PPQ_PER_QUARTER as u64) * 4;
        let bar_tel = RtTelemetry {
            global_tick: bar_ticks,
            pattern_launches_committed: 1,
            ..RtTelemetry::default()
        };
        commit_rt_pattern_launches_into_model(&mut model, 0, &bar_tel, &mut last_seen);
        assert_eq!(model.rack(RackId::ZERO).active_pattern, 7);
        assert_eq!(model.rack(RackId::ZERO).queued_pattern, None);
    }

    #[test]
    fn s01_16_fib_trie_requires_32_host_local_route_line() {
        let fib = "|-- 169.254.0.0\n|     /16 link UNICAST\n|-- 169.254.16.16\n|     /32 host LOCAL\n|-- 192.0.2.0\n|     /24 link UNICAST\n";
        assert_eq!(parse_fib_trie_local_ipv4(fib), Some([169, 254, 16, 16]));
        let subnet_only =
            "|-- 169.254.16.0\n|     /24 link UNICAST\n|-- 192.0.2.0\n|     /24 link UNICAST\n";
        assert_eq!(parse_fib_trie_local_ipv4(subnet_only), None);
    }

    #[test]
    fn rt5_02_save_capture_png_rejects_traversal_and_symlinks_and_writes_atomically() {
        let base = pr33_tmp("rt5_02_capture");
        assert!(fs::create_dir_all(&base).is_ok());

        let capture_dir = base.join("captures");
        let rgba = vec![0x42u8; usize::from(SCREEN_W) * usize::from(SCREEN_H) * 4];

        for bad_name in ["", ".", "..", "a/b.png", "a\\b.png", "a\0b.png"] {
            assert!(
                save_capture_png(&capture_dir, bad_name, &rgba).is_err(),
                "invalid capture filename {bad_name:?} must be rejected"
            );
        }

        let real_dir = base.join("real_dir");
        assert!(fs::create_dir_all(&real_dir).is_ok());
        let sym_dir = base.join("sym_capture_dir");
        assert!(std::os::unix::fs::symlink(&real_dir, &sym_dir).is_ok());
        assert!(save_capture_png(&sym_dir, "frame.png", &rgba).is_err());

        let victim = base.join("victim.png");
        assert!(fs::write(&victim, b"keep-victim").is_ok());
        assert!(fs::create_dir_all(&capture_dir).is_ok());

        let sym_dest = capture_dir.join("sym_dest.png");
        assert!(std::os::unix::fs::symlink(&victim, &sym_dest).is_ok());
        assert!(save_capture_png(&capture_dir, "sym_dest.png", &rgba).is_err());
        assert_eq!(
            fs::read(&victim).ok().as_deref(),
            Some(b"keep-victim".as_slice())
        );

        let sym_tmp = capture_dir.join("sym_tmp.png.tmp");
        assert!(std::os::unix::fs::symlink(&victim, &sym_tmp).is_ok());
        assert!(save_capture_png(&capture_dir, "sym_tmp.png", &rgba).is_err());
        assert_eq!(
            fs::read(&victim).ok().as_deref(),
            Some(b"keep-victim".as_slice())
        );

        let stale_tmp = capture_dir.join("frame.png.tmp");
        assert!(fs::write(&stale_tmp, b"stale-png-tmp").is_ok());
        let saved = save_capture_png(&capture_dir, "frame.png", &rgba);
        assert!(saved.is_ok());
        assert!(!stale_tmp.exists());
        if let Ok(path) = saved {
            assert_eq!(path, capture_dir.join("frame.png"));
            let bytes = fs::read(&path).unwrap_or_default();
            assert!(bytes.len() > 8);
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rt5_03_and_rt5_04_project_browser_rename_and_delete_hardening() {
        let base = pr33_tmp("rt5_03_04_browser");
        let projects_dir = base.join("projects");
        let outside_dir = base.join("outside.sixteen");
        assert!(fs::create_dir_all(&projects_dir).is_ok());
        assert!(fs::create_dir_all(&outside_dir).is_ok());
        let outside_marker = outside_dir.join("marker.txt");
        assert!(fs::write(&outside_marker, b"outside-safe").is_ok());

        let src = projects_dir.join("Alpha.sixteen");
        let existing_dst = projects_dir.join("Beta.sixteen");
        assert!(fs::create_dir_all(&src).is_ok());
        assert!(fs::create_dir_all(&existing_dst).is_ok());
        let dst_marker = existing_dst.join("keep.txt");
        assert!(fs::write(&dst_marker, b"existing-dst").is_ok());

        let mut model = AppModel::new();
        let atomic_fs = AtomicFs::new();

        // Rename blocked when stage_lock == true
        model.dispatch(Command::SetStageLock(true));
        handle_project_browser_action(
            ProjectBrowserAction::Rename {
                from: src.to_string_lossy().into_owned(),
                to: "LockedRename".to_owned(),
            },
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(src.is_dir());
        assert!(!projects_dir.join("LockedRename.sixteen").exists());
        model.dispatch(Command::SetStageLock(false));

        // Rename blocked when src is a symlink
        let sym_src = projects_dir.join("SymSrc.sixteen");
        assert!(std::os::unix::fs::symlink(&outside_dir, &sym_src).is_ok());
        handle_project_browser_action(
            ProjectBrowserAction::Rename {
                from: sym_src.to_string_lossy().into_owned(),
                to: "SymMoved".to_owned(),
            },
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(fs::symlink_metadata(&sym_src).is_ok_and(|m| m.file_type().is_symlink()));
        assert!(!projects_dir.join("SymMoved.sixteen").exists());
        assert_eq!(
            fs::read(&outside_marker).ok().as_deref(),
            Some(b"outside-safe".as_slice())
        );

        // Rename blocked when dst already exists (existing dst untouched)
        handle_project_browser_action(
            ProjectBrowserAction::Rename {
                from: src.to_string_lossy().into_owned(),
                to: "Beta".to_owned(),
            },
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(src.is_dir());
        assert!(existing_dst.is_dir());
        assert_eq!(
            fs::read(&dst_marker).ok().as_deref(),
            Some(b"existing-dst".as_slice())
        );

        // Delete rejects deleting a symlink pointing outside projects_dir
        handle_project_browser_action(
            ProjectBrowserAction::Delete(sym_src.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(fs::symlink_metadata(&sym_src).is_ok_and(|m| m.file_type().is_symlink()));
        assert!(outside_dir.is_dir());
        assert_eq!(
            fs::read(&outside_marker).ok().as_deref(),
            Some(b"outside-safe".as_slice())
        );

        // Delete rejects deleting a symlink pointing inside projects_dir
        let sym_inside = projects_dir.join("SymInside.sixteen");
        assert!(std::os::unix::fs::symlink(&src, &sym_inside).is_ok());
        handle_project_browser_action(
            ProjectBrowserAction::Delete(sym_inside.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(fs::symlink_metadata(&sym_inside).is_ok_and(|m| m.file_type().is_symlink()));
        assert!(src.is_dir());

        // Delete rejects deleting projects_dir itself
        handle_project_browser_action(
            ProjectBrowserAction::Delete(projects_dir.to_string_lossy().into_owned()),
            &projects_dir,
            &mut model,
            &atomic_fs,
        );
        assert!(projects_dir.is_dir());
        assert!(src.is_dir());
        assert!(existing_dst.is_dir());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn cw1_d01_audio_control_drain_retires_all_heap_payloads_off_rt() {
        let ctrl = AudioControlChannel::new();
        let mut engine = AudioEngine::new();

        // 1. Initial sample insert (no displacement yet) + replacement (displaces first -> retired).
        ctrl.push(AudioControlMsg::InsertSample {
            slot: 0,
            buffer: SampleBuffer::from_stereo(&[0.25f32; 64], &[0.25f32; 64]),
            assign_to: Some((RackId::ZERO, TrackId::ZERO)),
            trigger_preview: false,
        });
        ctrl.push(AudioControlMsg::InsertSample {
            slot: 0,
            buffer: SampleBuffer::from_stereo(&[0.5f32; 64], &[0.5f32; 64]),
            assign_to: None,
            trigger_preview: false,
        });

        // 2. SyncTrackPattern retires its boxed 64-step slice instead of dropping on Core 3.
        ctrl.push(AudioControlMsg::SyncTrackPattern {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            length_steps: 16,
            swing_pct: 50,
            steps: Box::new([StepEvent::default(); 64]),
        });

        // 3. SyncArrangerSections retires its Vec<ArrangerRtSection> instead of dropping on Core 3.
        ctrl.push(AudioControlMsg::SyncArrangerSections {
            sections: vec![ArrangerRtSection::with_config(4, 1, 0xFFFF, [0; 16], None)],
        });

        ctrl.drain_into(&mut engine);

        // All 3 heap-backed payloads must be sitting in the Core 0 retirement ring.
        assert_eq!(ctrl.drain_retired(), 3);
        assert_eq!(ctrl.drain_retired(), 0);
    }

    #[test]
    fn cw1_d02_compute_rt_p99_us_nearest_rank() {
        assert_eq!(compute_rt_p99_us(&[]), 0);
        let samples: Vec<u32> = (1..=100).collect();
        assert_eq!(compute_rt_p99_us(&samples), 99);
        assert_eq!(compute_rt_p99_us(&[42]), 42);
    }

    #[test]
    fn w1_d01_poweroff_persists_strictly_before_standby_ack() {
        // 1. Poweroff path: persistence must complete strictly before standby ACK & panel stop.
        let shutdown = Arc::new(AtomicBool::new(false));
        let panel_shutdown = Arc::new(AtomicBool::new(false));
        let standby_ack = Arc::new(AtomicBool::new(false));
        let persist_done = Arc::new(AtomicBool::new(false));
        let phases = Arc::new(Mutex::new(Vec::<&'static str>::new()));

        let p_shut = Arc::clone(&panel_shutdown);
        let p_ack = Arc::clone(&standby_ack);
        let p_persist = Arc::clone(&persist_done);
        let p_phases = Arc::clone(&phases);
        let panel_thread = thread::spawn(move || {
            while !p_shut.load(Ordering::Acquire) {
                if p_ack.load(Ordering::Acquire) {
                    assert!(
                        p_persist.load(Ordering::Acquire),
                        "standby_ack must never be asserted before persistence finishes"
                    );
                }
                thread::yield_now();
            }
            assert!(
                p_persist.load(Ordering::Acquire),
                "persistence must be complete before panel closes"
            );
            assert!(
                p_ack.load(Ordering::Acquire),
                "standby_ack must be true when panel closes on poweroff"
            );
            if let Ok(mut log) = p_phases.lock() {
                log.push("panel_standby_ack");
            }
        });

        execute_ordered_shutdown(
            Some("poweroff"),
            &shutdown,
            &panel_shutdown,
            &standby_ack,
            &Mutex::new(LampFrame::new()),
            || {
                assert!(shutdown.load(Ordering::Acquire));
                assert!(!panel_shutdown.load(Ordering::Acquire));
                assert!(!standby_ack.load(Ordering::Acquire));
                if let Ok(mut log) = phases.lock() {
                    log.push("workers_stopped");
                }
            },
            || {
                assert!(!panel_shutdown.load(Ordering::Acquire));
                assert!(!standby_ack.load(Ordering::Acquire));
                if let Ok(mut log) = phases.lock() {
                    log.push("persist_done");
                }
                persist_done.store(true, Ordering::Release);
                true
            },
            || {
                let _ = panel_thread.join();
            },
        );

        let recorded = phases.lock().map(|g| g.clone()).unwrap_or_default();
        assert_eq!(
            recorded,
            vec!["workers_stopped", "persist_done", "panel_standby_ack"]
        );

        // 2. Menu exit path: standby_ack must remain false even after panel shutdown.
        let shutdown_menu = AtomicBool::new(false);
        let panel_shutdown_menu = AtomicBool::new(false);
        let standby_ack_menu = AtomicBool::new(false);
        let mut observed_standby = true;
        execute_ordered_shutdown(
            Some("menu"),
            &shutdown_menu,
            &panel_shutdown_menu,
            &standby_ack_menu,
            &Mutex::new(LampFrame::new()),
            || {},
            || true,
            || {
                assert!(panel_shutdown_menu.load(Ordering::Acquire));
                observed_standby = standby_ack_menu.load(Ordering::Acquire);
            },
        );
        assert!(!observed_standby);
    }

    #[test]
    fn w1_d01_render_backend_resolution_and_status_name() {
        assert_eq!(
            resolve_preferred_render_backend(RenderBackend::Software, false),
            ActiveRenderBackend::SoftwareAa
        );
        assert_eq!(
            resolve_preferred_render_backend(RenderBackend::Software, true),
            ActiveRenderBackend::SoftwareAa
        );
        assert_eq!(
            resolve_preferred_render_backend(RenderBackend::Gles2, false),
            ActiveRenderBackend::SoftwareAa
        );
        assert_eq!(
            resolve_preferred_render_backend(RenderBackend::Gles2, true),
            ActiveRenderBackend::Gles2Etnaviv
        );
        assert_eq!(
            resolve_preferred_render_backend(RenderBackend::Gc320, false),
            ActiveRenderBackend::SoftwareAa
        );
        assert_eq!(
            resolve_preferred_render_backend(RenderBackend::Gc320, true),
            ActiveRenderBackend::SoftwareAa
        );
        assert_eq!(
            resolve_preferred_render_backend(RenderBackend::Auto, false),
            ActiveRenderBackend::SoftwareAa
        );
        assert_eq!(
            resolve_preferred_render_backend(RenderBackend::Auto, true),
            ActiveRenderBackend::Gles2Etnaviv
        );

        assert_eq!(
            render_backend_status_name(ActiveRenderBackend::SoftwareAa),
            "software"
        );
        assert_eq!(
            render_backend_status_name(ActiveRenderBackend::Gles2Etnaviv),
            "gles2"
        );
    }

    #[test]
    fn w1_d01_destructive_wave_edit_rejects_symlinks_and_dev_and_writes_atomically() {
        let mut model = AppModel::new();
        let rack = RackId::clamped(0);
        let track = TrackId::clamped(0);
        let input = [0.25f32, -0.5, 0.75, -0.25];

        // 1. Reject /dev/null and traversal / empty paths.
        assert!(apply_destructive_wave_edit_to_track(
            &mut model,
            rack,
            track,
            DestructiveWaveEdit::Normalize,
            &input,
            Path::new("/dev/null"),
        )
        .is_err());
        assert!(apply_destructive_wave_edit_to_track(
            &mut model,
            rack,
            track,
            DestructiveWaveEdit::Normalize,
            &input,
            Path::new(""),
        )
        .is_err());
        assert!(apply_destructive_wave_edit_to_track(
            &mut model,
            rack,
            track,
            DestructiveWaveEdit::Normalize,
            &input,
            Path::new("/tmp/../tmp/sp16_invalid"),
        )
        .is_err());

        let base =
            std::env::temp_dir().join(format!("sp16_live_w1_d01_wave_edit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let samples_dir = base.join("samples");
        assert!(fs::create_dir_all(&samples_dir).is_ok());

        // 2. Reject symlinked samples/track-0-0.wav without modifying its target.
        #[cfg(unix)]
        {
            let target = base.join("sentinel_target.bin");
            let sentinel = b"DO_NOT_MODIFY_SENTINEL";
            assert!(fs::write(&target, sentinel).is_ok());
            let symlink_wav = samples_dir.join("track-0-0.wav");
            assert!(std::os::unix::fs::symlink(&target, &symlink_wav).is_ok());

            let res = apply_destructive_wave_edit_to_track(
                &mut model,
                rack,
                track,
                DestructiveWaveEdit::Normalize,
                &input,
                &base,
            );
            assert!(res.is_err());
            let after = fs::read(&target).unwrap_or_default();
            assert_eq!(after.as_slice(), sentinel);
            let _ = fs::remove_file(&symlink_wav);
        }

        // 3. Succeed atomically on a valid bundle root, leaving no .tmp file behind.
        let ok_res = apply_destructive_wave_edit_to_track(
            &mut model,
            rack,
            track,
            DestructiveWaveEdit::Normalize,
            &input,
            &base,
        );
        assert_eq!(ok_res.as_deref(), Ok("samples/track-0-0.wav"));
        let wav_path = samples_dir.join("track-0-0.wav");
        let tmp_path = samples_dir.join("track-0-0.wav.tmp");
        assert!(wav_path.is_file());
        assert!(!tmp_path.exists());
        let written = fs::read(&wav_path).unwrap_or_default();
        assert!(written.len() > 44);
        assert_eq!(&written[0..4], b"RIFF");
        assert_eq!(&written[8..12], b"WAVE");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn d01_pin_ui_main_to_core0_skips_headless_and_pins_otherwise() {
        let mut pinned = None;
        let attempted = pin_ui_main_to_core0(false, |cpu| {
            pinned = Some(cpu);
            Ok(())
        });
        assert!(attempted);
        assert_eq!(pinned, Some(0));

        let mut headless_pinned = false;
        let attempted = pin_ui_main_to_core0(true, |_cpu| {
            headless_pinned = true;
            Ok(())
        });
        assert!(!attempted);
        assert!(!headless_pinned);

        let attempted_err = pin_ui_main_to_core0(false, |cpu| {
            assert_eq!(cpu, 0);
            Err(HalStatus::SysError)
        });
        assert!(attempted_err);
    }

    #[test]
    fn d02_phase1_sets_hard_mute_before_stopping_workers_and_persisting() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let panel_shutdown = Arc::new(AtomicBool::new(false));
        let standby_ack = Arc::new(AtomicBool::new(false));
        let lamp = Mutex::new(LampFrame::new());
        let observed_in_workers = Arc::new(AtomicBool::new(false));
        let observed_in_persist = Arc::new(AtomicBool::new(false));
        let workers_flag = Arc::clone(&observed_in_workers);
        let persist_flag = Arc::clone(&observed_in_persist);

        execute_ordered_shutdown(
            Some("menu"),
            &shutdown,
            &panel_shutdown,
            &standby_ack,
            &lamp,
            || {
                if let Ok(guard) = lamp.try_lock() {
                    workers_flag.store(guard.hard_mute, Ordering::Release);
                }
                assert!(
                    workers_flag.load(Ordering::Acquire),
                    "hard_mute must be asserted at the start of Phase 1"
                );
            },
            || {
                if let Ok(guard) = lamp.try_lock() {
                    persist_flag.store(guard.hard_mute, Ordering::Release);
                }
                assert!(
                    persist_flag.load(Ordering::Acquire),
                    "hard_mute must stay asserted during Phase 2 persistence"
                );
                true
            },
            || {},
        );

        assert!(observed_in_workers.load(Ordering::Acquire));
        assert!(observed_in_persist.load(Ordering::Acquire));
        if let Ok(guard) = lamp.lock() {
            assert!(guard.hard_mute);
        };
    }

    #[test]
    fn execute_ordered_shutdown_poweroff_persist_ok_arms_standby_ack() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let panel_shutdown = Arc::new(AtomicBool::new(false));
        let standby_ack = Arc::new(AtomicBool::new(false));
        let persist_done = Arc::new(AtomicBool::new(false));
        let p_panel = Arc::clone(&panel_shutdown);
        let p_ack = Arc::clone(&standby_ack);
        let p_persist = Arc::clone(&persist_done);
        let panel_thread = std::thread::spawn(move || {
            while !p_panel.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            // standby ack must have been armed before panel shutdown signaled
            assert!(p_ack.load(Ordering::Acquire));
            assert!(p_persist.load(Ordering::Acquire));
        });

        execute_ordered_shutdown(
            Some("poweroff"),
            &shutdown,
            &panel_shutdown,
            &standby_ack,
            &Mutex::new(LampFrame::new()),
            || {},
            || {
                persist_done.store(true, Ordering::Release);
                true
            },
            || {
                let _ = panel_thread.join();
            },
        );

        assert!(shutdown.load(Ordering::Acquire));
        assert!(panel_shutdown.load(Ordering::Acquire));
        assert!(standby_ack.load(Ordering::Acquire));
    }

    #[test]
    fn execute_ordered_shutdown_poweroff_persist_fail_no_standby_ack() {
        let shutdown2 = Arc::new(AtomicBool::new(false));
        let panel_shutdown2 = Arc::new(AtomicBool::new(false));
        let standby_ack2 = Arc::new(AtomicBool::new(false));
        let joined2 = Arc::new(AtomicBool::new(false));
        let pj = Arc::clone(&joined2);
        let ps = Arc::clone(&panel_shutdown2);
        let handle = std::thread::spawn(move || {
            while !ps.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            pj.store(true, Ordering::Release);
        });

        execute_ordered_shutdown(
            Some("poweroff"),
            &shutdown2,
            &panel_shutdown2,
            &standby_ack2,
            &Mutex::new(LampFrame::new()),
            || {},
            || false,
            || {
                let _ = handle.join();
            },
        );

        assert!(shutdown2.load(Ordering::Acquire));
        assert!(panel_shutdown2.load(Ordering::Acquire));
        assert!(!standby_ack2.load(Ordering::Acquire));
        assert!(joined2.load(Ordering::Acquire));
    }

    #[test]
    fn execute_ordered_shutdown_non_poweroff_persist_ok_no_standby_ack() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let panel_shutdown = Arc::new(AtomicBool::new(false));
        let standby_ack = Arc::new(AtomicBool::new(false));

        let _ = &shutdown;
        let _ = &panel_shutdown;
        let _ = &standby_ack;

        execute_ordered_shutdown(
            Some("menu"),
            &shutdown,
            &panel_shutdown,
            &standby_ack,
            &Mutex::new(LampFrame::new()),
            || {},
            || true,
            || {},
        );

        assert!(shutdown.load(Ordering::Acquire));
        assert!(panel_shutdown.load(Ordering::Acquire));
        assert!(!standby_ack.load(Ordering::Acquire));
    }

    #[test]
    fn bm03_quantized_telemetry_and_overlay_guards() {
        let mut rt = RtTelemetry::default();
        let mut model = AppModel::new();
        let mut aggregator = TelemetryAggregator::default();
        assert!(aggregator.peak_holds_all_zero());
        rt.master_vu.peak_l = 0.5;
        let _ = aggregator.build(&rt, &model);
        assert!(!aggregator.peak_holds_all_zero());

        rt.master_vu.peak_l = 0.0;
        rt.dsp_load_pct = 42.5;
        rt.detected_input_bpm = Some(124.5);
        rt.focused_fx_visual.lfo_phase = 0.25;
        rt.focused_fx_visual.comp_gr_db = 6.0;
        rt.global_tick = 3 * SEQ_STEP_TICKS;
        let finite = QuantizedTelemetryKey::from_state(true, &rt, true, 51.25, 384, true);
        assert!(finite.seen_rt_tel);
        assert_eq!(finite.playhead_abs_step, 3);
        assert_eq!(finite.dsp_load_pct, 42);
        assert_eq!(finite.temp_tenths_c, 510);
        assert_eq!(finite.ram_used_mib, 384);
        assert_eq!(finite.detected_input_bpm_x10, 1_245);
        assert_eq!(finite.lfo_phase_pct, 25);
        assert_eq!(finite.comp_gr_pct, 24);

        let key =
            |rt: &RtTelemetry| QuantizedTelemetryKey::from_state(true, rt, false, 0.0, 0, true);
        assert!(key(&RtTelemetry::default()).vu_all_zero());
        rt.master_vu.peak_r = 0.5;
        assert!(!key(&rt).vu_all_zero());
        rt.master_vu.peak_r = 0.0;
        rt.rack_vu[0].peak_l = 0.25;
        assert!(!key(&rt).vu_all_zero());
        rt.rack_vu[0].peak_l = 0.0;
        rt.active_rack_track_vu[0].peak_r = 0.75;
        assert!(!key(&rt).vu_all_zero());
        rt.active_rack_track_vu[0].peak_r = 0.0;

        rt.dsp_load_pct = f32::NAN;
        rt.detected_input_bpm = Some(f32::INFINITY);
        rt.focused_fx_visual.lfo_phase = f32::NAN;
        rt.focused_fx_visual.comp_gr_db = f32::INFINITY;
        let non_finite =
            QuantizedTelemetryKey::from_state(false, &rt, false, f32::INFINITY, 0, false);
        assert!(!non_finite.seen_rt_tel);
        assert_eq!(non_finite.playhead_abs_step, 0);
        assert_eq!(non_finite.dsp_load_pct, 0);
        assert_eq!(non_finite.temp_tenths_c, 0);
        assert_eq!(non_finite.detected_input_bpm_x10, 0);
        assert_eq!(non_finite.lfo_phase_pct, 0);
        assert_eq!(non_finite.comp_gr_pct, 0);
        assert!(non_finite.vu_all_zero());

        let mut ui = UiState::new();
        assert!(!ui_has_active_overlay(&ui));
        assert!(!ui.any_modal_open(&model.snapshot()));
        ui.toast_message = Some("BM03".to_owned());
        assert!(ui_has_active_overlay(&ui));
        ui.toast_message = None;

        // Model-owned sheets use the snapshot-aware modal guard rather than UiState-only state.
        model.dispatch(Command::OpenContextSheet);
        assert!(model.context_sheet().open);
        assert!(ui.any_modal_open(&model.snapshot()));
        model.dispatch(Command::CloseContextSheet);
        model.dispatch(Command::OpenFxPicker(FxSlotTarget::default()));
        assert!(model.fx_picker().open);
        assert!(ui.any_modal_open(&model.snapshot()));
        model.dispatch(Command::CloseFxPicker);
        model.dispatch(Command::OpenPowerSheet);
        assert!(model.power_sheet().visible);
        assert!(ui.any_modal_open(&model.snapshot()));
    }

    #[test]
    fn bm08_idle_jitter_suppression_buckets_thermal_dsp_and_visualizers() {
        let mut rt = RtTelemetry {
            active_voices: 0,
            active_racks_mask: 0,
            dsp_load_pct: 42.9,
            focused_fx_visual: sp16_dsp::FxVisualSnapshot {
                lfo_phase: 0.37,
                comp_gr_db: 7.5,
                ..RtTelemetry::default().focused_fx_visual
            },
            ..RtTelemetry::default()
        };

        let a = QuantizedTelemetryKey::from_state(true, &rt, false, 51.2, 200, false);
        let b = QuantizedTelemetryKey::from_state(true, &rt, false, 51.4, 200, false);
        assert_eq!(a, b);
        assert_eq!(a.temp_tenths_c, 510);
        assert_eq!(a.dsp_load_pct, 40);
        assert_eq!(a.lfo_phase_pct, 0);
        assert_eq!(a.comp_gr_pct, 0);

        rt.dsp_load_pct = 47.9;
        let c = QuantizedTelemetryKey::from_state(true, &rt, false, 50.6, 200, false);
        assert_eq!(c.dsp_load_pct, 45);
        assert_eq!(c.temp_tenths_c, 510);

        // An active voice keeps fine-grained DSP load and FX visualizer telemetry.
        rt.active_voices = 1;
        let active = QuantizedTelemetryKey::from_state(true, &rt, false, 51.2, 200, false);
        assert_eq!(active.dsp_load_pct, 47);
        assert!(active.lfo_phase_pct > 0);
        assert!(active.comp_gr_pct > 0);
    }

    #[test]
    fn dev_ctl_parse_valid_commands_and_screenshot_jail() {
        assert_eq!(
            parse_dev_ctl_line("NAV MIXER"),
            Some(DevCtlCommand::Nav(ScreenId::Mixer))
        );
        assert_eq!(
            parse_dev_ctl_line("nav trackview"),
            Some(DevCtlCommand::Nav(ScreenId::TrackView))
        );
        assert_eq!(
            parse_dev_ctl_line("TOUCH 100 200"),
            Some(DevCtlCommand::Touch { x: 100, y: 200 })
        );
        assert_eq!(
            parse_dev_ctl_line("KNOB 1 5"),
            Some(DevCtlCommand::Knob { col: 0, delta: 5 })
        );
        assert_eq!(
            parse_dev_ctl_line("KNOB 6 -3"),
            Some(DevCtlCommand::Knob { col: 5, delta: -3 })
        );
        assert_eq!(parse_dev_ctl_line("SEL -2"), Some(DevCtlCommand::Sel(-2)));
        assert_eq!(
            parse_dev_ctl_line("PAD 15"),
            Some(DevCtlCommand::Pad {
                index: 15,
                velocity: 100,
            })
        );
        assert_eq!(
            parse_dev_ctl_line("PAD 0 127"),
            Some(DevCtlCommand::Pad {
                index: 0,
                velocity: 127,
            })
        );
        assert_eq!(
            parse_dev_ctl_line("BACKLIGHT 3"),
            Some(DevCtlCommand::Backlight(3))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN PLAY"),
            Some(DevCtlCommand::Btn(DevCtlButton::Play))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN STOP"),
            Some(DevCtlCommand::Btn(DevCtlButton::Stop))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN REC"),
            Some(DevCtlCommand::Btn(DevCtlButton::Rec))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN UNDO"),
            Some(DevCtlCommand::Btn(DevCtlButton::Undo))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN REDO"),
            Some(DevCtlCommand::Btn(DevCtlButton::Redo))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN BACK"),
            Some(DevCtlCommand::Btn(DevCtlButton::Back))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN CONTEXT"),
            Some(DevCtlCommand::Btn(DevCtlButton::Context))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN FX_PICKER"),
            Some(DevCtlCommand::Btn(DevCtlButton::FxPicker))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN POWER_SHEET"),
            Some(DevCtlCommand::Btn(DevCtlButton::PowerSheet))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN RACK_LAYER"),
            Some(DevCtlCommand::Btn(DevCtlButton::RackLayer))
        );
        assert_eq!(
            parse_dev_ctl_line("BTN HOME_DUAL"),
            Some(DevCtlCommand::Btn(DevCtlButton::HomeDual))
        );
        assert_eq!(
            parse_dev_ctl_line("SCREENSHOT /tmp/sp16-capture.png"),
            Some(DevCtlCommand::Screenshot(
                "/tmp/sp16-capture.png".to_owned(),
            ))
        );

        assert_eq!(parse_dev_ctl_line(""), None);
        assert_eq!(parse_dev_ctl_line("   "), None);
        assert_eq!(parse_dev_ctl_line("KNOB 0 1"), None);
        assert_eq!(parse_dev_ctl_line("KNOB 7 1"), None);
        assert_eq!(parse_dev_ctl_line("PAD 16"), None);
        assert_eq!(parse_dev_ctl_line("BACKLIGHT 0"), None);
        assert_eq!(parse_dev_ctl_line("BACKLIGHT 6"), None);
        assert_eq!(parse_dev_ctl_line("BTN UNKNOWN"), None);

        // Strict `/tmp/*.png` screenshot jail.
        assert_eq!(parse_dev_ctl_line("SCREENSHOT /etc/passwd"), None);
        assert_eq!(parse_dev_ctl_line("SCREENSHOT /tmp/../etc/x.png"), None);
        assert_eq!(parse_dev_ctl_line("SCREENSHOT /mnt/sp16/a.png"), None);
        assert_eq!(parse_dev_ctl_line("SCREENSHOT /tmp/nested/x.png"), None);
        assert_eq!(parse_dev_ctl_line("SCREENSHOT /tmp/x.jpg"), None);
    }

    #[test]
    fn wave2_dev_ctl_dispatch_and_io_coverage() {
        let screens = [
            ScreenId::Home,
            ScreenId::TrackView,
            ScreenId::Mixer,
            ScreenId::FxBuses,
            ScreenId::Sequencer,
            ScreenId::Arranger,
            ScreenId::Sampling,
            ScreenId::Utility,
            ScreenId::SampleBrowser,
            ScreenId::TouchCal,
        ];
        for screen in screens {
            let mut model = AppModel::new();
            let mut ui = UiState::new();
            let fx = dispatch_dev_ctl_command(DevCtlCommand::Nav(screen), &mut model, &mut ui);
            assert_eq!(fx.len(), 1);
            assert_eq!(model.active_screen(), screen);
        }

        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let touch_fx =
            dispatch_dev_ctl_command(DevCtlCommand::Touch { x: 400, y: 240 }, &mut model, &mut ui);
        assert_eq!(touch_fx.len(), 2);
        assert!(ui.last_screen.is_some());

        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let knob_before = model.knobs()[0].value;
        let effects = dispatch_dev_ctl_command(
            DevCtlCommand::Knob { col: 0, delta: 1 },
            &mut model,
            &mut ui,
        );
        assert_eq!(effects.len(), 1);
        assert_ne!(model.knobs()[0].value, knob_before);

        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let effects = dispatch_dev_ctl_command(DevCtlCommand::Sel(2), &mut model, &mut ui);
        assert_eq!(effects.len(), 1);
        assert_eq!(model.focus().selected_track, TrackId::from_const(2));

        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let effects = dispatch_dev_ctl_command(
            DevCtlCommand::Pad {
                index: 3,
                velocity: 100,
            },
            &mut model,
            &mut ui,
        );
        assert_eq!(effects.len(), 1);
        assert_eq!(model.focus().selected_track, TrackId::from_const(3));

        let mut model = AppModel::new();
        let mut ui = UiState::new();
        for level in 1..=5u8 {
            let fx = dispatch_dev_ctl_command(DevCtlCommand::Backlight(level), &mut model, &mut ui);
            assert_eq!(fx.len(), 1);
            assert!(fx[0].save_config);
            assert_eq!(model.config().backlight_level, level);
        }

        let screenshot_effects = dispatch_dev_ctl_command(
            DevCtlCommand::Screenshot("/tmp/sp16_noop.png".to_owned()),
            &mut model,
            &mut ui,
        );
        assert!(screenshot_effects.is_empty());

        let buttons = [
            DevCtlButton::Play,
            DevCtlButton::Stop,
            DevCtlButton::Rec,
            DevCtlButton::Undo,
            DevCtlButton::Redo,
            DevCtlButton::Back,
            DevCtlButton::Context,
            DevCtlButton::FxPicker,
            DevCtlButton::PowerSheet,
            DevCtlButton::RackLayer,
            DevCtlButton::HomeDual,
        ];
        for button in buttons {
            let mut model = AppModel::new();
            let mut ui = UiState::new();
            match button {
                DevCtlButton::Play => {
                    assert!(!model.is_playing());
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert!(model.is_playing());
                }
                DevCtlButton::Stop => {
                    model.dispatch(Command::TogglePlay);
                    assert!(model.is_playing());
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert!(!model.is_playing());
                }
                DevCtlButton::Rec => {
                    assert!(!model.wave_edit().recording);
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert!(model.wave_edit().recording);
                }
                DevCtlButton::Undo => {
                    model.dispatch(Command::SetScreen(ScreenId::Mixer));
                    assert_eq!(model.active_screen(), ScreenId::Mixer);
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert_eq!(model.active_screen(), ScreenId::Home);
                }
                DevCtlButton::Redo => {
                    model.dispatch(Command::SetScreen(ScreenId::Mixer));
                    model.dispatch(Command::Undo);
                    assert_eq!(model.active_screen(), ScreenId::Home);
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert_eq!(model.active_screen(), ScreenId::Mixer);
                }
                DevCtlButton::Back => {
                    let nav = dispatch_dev_ctl_command(
                        DevCtlCommand::Nav(ScreenId::Mixer),
                        &mut model,
                        &mut ui,
                    );
                    assert_eq!(nav.len(), 1);
                    assert_eq!(model.active_screen(), ScreenId::Mixer);
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert_eq!(model.active_screen(), ScreenId::Home);
                }
                DevCtlButton::Context => {
                    assert!(!model.context_sheet().open);
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert!(model.context_sheet().open);
                }
                DevCtlButton::FxPicker => {
                    assert!(!model.fx_picker().open);
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert!(model.fx_picker().open);
                }
                DevCtlButton::PowerSheet => {
                    assert!(!model.power_sheet().visible);
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert!(model.power_sheet().visible);
                }
                DevCtlButton::RackLayer => {
                    let before = model.rack_layer_view();
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 1);
                    assert_eq!(model.rack_layer_view(), !before);
                }
                DevCtlButton::HomeDual => {
                    model.dispatch(Command::SetScreen(ScreenId::Mixer));
                    ui.home_mode = HomeViewMode::Tracks4x4;
                    let effects =
                        dispatch_dev_ctl_command(DevCtlCommand::Btn(button), &mut model, &mut ui);
                    assert_eq!(effects.len(), 2);
                    assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
                    assert_eq!(model.active_screen(), ScreenId::Home);
                }
            }
        }

        let unique = format!("/tmp/sp16_test_devctl_{}.png", std::process::id());
        let tmp = format!("{unique}.tmp");
        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(&unique);
        let rasterizer = sp16_render::SoftwareRasterizer::new();
        let Ok(png) = rasterizer.to_png() else {
            unreachable!();
        };
        const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
        assert!(png.starts_with(&PNG_SIGNATURE));
        assert!(is_dev_ctl_screenshot_path(&unique));
        let wrote = write_dev_ctl_png_atomic(&unique, &png);
        assert!(wrote.is_ok());
        assert!(Path::new(&unique).exists());
        let Ok(written) = fs::read(&unique) else {
            unreachable!();
        };
        assert!(written.starts_with(&PNG_SIGNATURE));
        let removed = fs::remove_file(&unique);
        assert!(removed.is_ok());
        assert!(!Path::new(&unique).exists());

        let bad_paths = [
            "",
            "/etc/x.png",
            "/tmp/../x.png",
            "/tmp/./x.png",
            "/tmp/nested/x.png",
            "/tmp//x.png",
            "/mnt/sp16/x.png",
            "/tmp/x.jpg",
            "/tmp/.png",
            "/tmp/a\\b.png",
            "tmp/x.png",
            "/tmp/x.png.tmp",
            "/tmp/x\0.png",
        ];
        for bad in bad_paths {
            assert!(!is_dev_ctl_screenshot_path(bad));
            let rejected = write_dev_ctl_png_atomic(bad, &png);
            assert!(rejected.is_err());
        }

        let screen_aliases = [
            ("HOME", ScreenId::Home),
            ("TRACKVIEW", ScreenId::TrackView),
            ("TRACK_VIEW", ScreenId::TrackView),
            ("MIXER", ScreenId::Mixer),
            ("FXBUSES", ScreenId::FxBuses),
            ("FX_BUSES", ScreenId::FxBuses),
            ("SEQUENCER", ScreenId::Sequencer),
            ("SEQ", ScreenId::Sequencer),
            ("ARRANGER", ScreenId::Arranger),
            ("SAMPLING", ScreenId::Sampling),
            ("UTILITY", ScreenId::Utility),
            ("SAMPLEBROWSER", ScreenId::SampleBrowser),
            ("SAMPLE_BROWSER", ScreenId::SampleBrowser),
            ("TOUCHCAL", ScreenId::TouchCal),
            ("TOUCH_CAL", ScreenId::TouchCal),
        ];
        for (token, screen) in screen_aliases {
            let s = format!("NAV {token}");
            assert_eq!(parse_dev_ctl_line(&s), Some(DevCtlCommand::Nav(screen)));
            let s = format!("nav {}", token.to_ascii_lowercase());
            assert_eq!(parse_dev_ctl_line(&s), Some(DevCtlCommand::Nav(screen)));
        }

        let button_aliases = [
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
        for (token, button) in button_aliases {
            let s = format!("BTN {token}");
            assert_eq!(parse_dev_ctl_line(&s), Some(DevCtlCommand::Btn(button)));
            let s = format!("btn {}", token.to_ascii_lowercase());
            assert_eq!(parse_dev_ctl_line(&s), Some(DevCtlCommand::Btn(button)));
        }

        let bad_lines = [
            "",
            "   ",
            "# comment",
            "// comment",
            "; comment",
            "BOGUS",
            "NAV",
            "NAV UNKNOWN",
            "NAV MIXER EXTRA",
            "TOUCH",
            "TOUCH 1",
            "TOUCH 1 2 3",
            "TOUCH abc 1",
            "TOUCH 1 abc",
            "TOUCH 65536 0",
            "KNOB",
            "KNOB 1",
            "KNOB 0 1",
            "KNOB 7 1",
            "KNOB 1 2 3",
            "KNOB x 1",
            "KNOB 1 x",
            "KNOB 255 1",
            "SEL",
            "SEL 1 2",
            "SEL abc",
            "SEL 128",
            "SEL -129",
            "PAD",
            "PAD 16",
            "PAD 255",
            "PAD 0 0",
            "PAD 0 128",
            "PAD 0 127 1",
            "PAD x",
            "PAD -1",
            "BACKLIGHT",
            "BACKLIGHT 0",
            "BACKLIGHT 6",
            "BACKLIGHT 1 2",
            "BACKLIGHT x",
            "BTN",
            "BTN UNKNOWN",
            "BTN PLAY EXTRA",
            "BTN PLAY STOP",
            "SCREENSHOT",
            "SCREENSHOT /etc/passwd",
            "SCREENSHOT /tmp/../x.png",
            "SCREENSHOT /tmp/nested/x.png",
            "SCREENSHOT /tmp/x.jpg",
            "SCREENSHOT /tmp/x.png extra",
            "SCREENSHOT /mnt/x.png",
        ];
        for bad in bad_lines {
            assert_eq!(parse_dev_ctl_line(bad), None);
        }

        assert_eq!(
            parse_dev_ctl_line("TOUCH 0 479"),
            Some(DevCtlCommand::Touch { x: 0, y: 479 })
        );
        assert_eq!(
            parse_dev_ctl_line("KNOB 1 -32768"),
            Some(DevCtlCommand::Knob {
                col: 0,
                delta: -32768,
            })
        );
        assert_eq!(
            parse_dev_ctl_line("SEL -128"),
            Some(DevCtlCommand::Sel(-128))
        );
        assert_eq!(
            parse_dev_ctl_line("PAD 15 127"),
            Some(DevCtlCommand::Pad {
                index: 15,
                velocity: 127,
            })
        );
        assert_eq!(
            parse_dev_ctl_line("BACKLIGHT 5"),
            Some(DevCtlCommand::Backlight(5))
        );
        assert_eq!(
            parse_dev_ctl_line("SCREENSHOT /tmp/ok.png"),
            Some(DevCtlCommand::Screenshot("/tmp/ok.png".to_owned()))
        );
    }
}

#[cfg(test)]
#[path = "ola_d_live_coverage.rs"]
mod ola_d_live_coverage;
