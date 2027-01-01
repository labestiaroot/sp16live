//! Clean-room CLAP 1.2 C-ABI definitions, `SysDynLib`-backed dynamic plugin host
//! (`DynClapPlugin`), recursive `.clap` scanner (`scan_clap_directory`), and
//! out-of-process crash-isolated probe (`probe_clap_out_of_process` + `run_clap_probe_cli`).
//!
//! Safety invariants:
//! - Strictly isolated `unsafe` boundary for C-ABI function pointer calls with documented
//!   preconditions (`// SAFETY:`).
//! - Zero heap allocations inside `DynClapPlugin::process`, `note_on`, `note_off`, `reset`.
//! - Every plugin entry/call is wrapped in [`KeepDenormalMode`] (`FPSCR.FZ | FPSCR.DN`) and
//!   output buffers are scrubbed through `sp16_dsp::scrub_stereo_block`.
//! - When quarantined inside `ClapQuarantineLedger`, `ManuallyDrop<Box<dyn ClapProcessor>>`
//!   prevents `DynClapPlugin::drop` (and therefore `dlclose`) from ever running (`TM-V3-09`).

#![allow(unsafe_code)]

use core::cell::Cell;
use core::ffi::{c_char, c_void, CStr};
use core::mem::ManuallyDrop;
use core::ptr;
use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, OpenOptions};
use std::io::Read;
#[cfg(target_os = "linux")]
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(target_os = "linux")]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use sp16_dsp::{peak_abs, scrub_f32, BLOCK_FRAMES, SAMPLE_RATE_F64};
use sp16_hal_sys::{HalStatus, SysDynLib};

use crate::clap::{
    validate_armhf_clap_elf, ClapPluginKind, ClapPreflightError, ClapProcessor,
    ClapQuarantineReason, KeepDenormalMode, CLAP_MAX_BINARY_BYTES,
};

// ============================================================================
// CLAP 1.2.x C-ABI Constants
// ============================================================================

pub const CLAP_VERSION_MAJOR: u32 = 1;
pub const CLAP_VERSION_MINOR: u32 = 2;
pub const CLAP_VERSION_REVISION: u32 = 2;

pub const CLAP_VERSION_INIT: ClapVersion = ClapVersion {
    major: CLAP_VERSION_MAJOR,
    minor: CLAP_VERSION_MINOR,
    revision: CLAP_VERSION_REVISION,
};

pub const CLAP_PLUGIN_FACTORY_ID: &[u8] = b"clap.plugin-factory\0";
pub const CLAP_EXT_PARAMS: &[u8] = b"clap.params\0";
pub const CLAP_EXT_STATE: &[u8] = b"clap.state\0";
pub const CLAP_EXT_REMOTE_CONTROLS: &[u8] = b"clap.remote-controls/2\0";
pub const CLAP_EXT_REMOTE_CONTROLS_DRAFT: &[u8] = b"clap.remote-controls.draft/2\0";
pub const CLAP_EXT_TAIL: &[u8] = b"clap.tail\0";
pub const CLAP_EXT_LATENCY: &[u8] = b"clap.latency\0";
pub const CLAP_EXT_GUI: &[u8] = b"clap.gui\0";
pub const CLAP_EXT_LOG: &[u8] = b"clap.log\0";
pub const CLAP_EXT_THREAD_CHECK: &[u8] = b"clap.thread-check\0";

pub const CLAP_CORE_EVENT_SPACE_ID: u16 = 0;
pub const CLAP_EVENT_NOTE_ON: u16 = 0;
pub const CLAP_EVENT_NOTE_OFF: u16 = 1;
pub const CLAP_EVENT_NOTE_CHOKE: u16 = 2;
pub const CLAP_EVENT_PARAM_VALUE: u16 = 5;
pub const CLAP_EVENT_PARAM_MOD: u16 = 6;
pub const CLAP_EVENT_TRANSPORT: u16 = 9;
pub const CLAP_EVENT_MIDI: u16 = 10;

pub const CLAP_PROCESS_ERROR: i32 = 0;
pub const CLAP_PROCESS_CONTINUE: i32 = 1;
pub const CLAP_PROCESS_CONTINUE_IF_NOT_QUIET: i32 = 2;
pub const CLAP_PROCESS_TAIL: i32 = 3;
pub const CLAP_PROCESS_SLEEP: i32 = 4;

pub const CLAP_INVALID_ID: u32 = u32::MAX;
pub const CLAP_NAME_SIZE: usize = 256;
pub const CLAP_PATH_SIZE: usize = 1024;
pub const CLAP_REMOTE_CONTROLS_COUNT: usize = 8;

pub const CLAP_TRANSPORT_HAS_TEMPO: u32 = 1 << 0;
pub const CLAP_TRANSPORT_HAS_BEATS_TIMELINE: u32 = 1 << 1;
pub const CLAP_TRANSPORT_HAS_TIME_SIGNATURE: u32 = 1 << 4;
pub const CLAP_TRANSPORT_IS_PLAYING: u32 = 1 << 5;

/// CLAP fixed-point beat time factor (`1 << 31`).
pub const CLAP_BEATTIME_FACTOR: f64 = (1i64 << 31) as f64;

const MAX_RT_NOTE_EVENTS: usize = 32;
const MAX_RT_PARAM_EVENTS: usize = 16;
const MAX_RT_TOTAL_EVENTS: usize = MAX_RT_NOTE_EVENTS + MAX_RT_PARAM_EVENTS;
const MAX_STATE_CHUNK_BYTES: usize = 16 * 1024 * 1024;
const MAX_PROBE_PIPE_BYTES: usize = 256 * 1024;

#[cfg(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))]
const O_NOFOLLOW_FLAG: i32 = 0o100000;
#[cfg(all(
    target_os = "linux",
    not(any(target_arch = "arm", target_arch = "aarch64"))
))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(all(unix, not(target_os = "linux")))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(target_os = "linux")]
const O_NONBLOCK_FLAG: i32 = 0x800;
#[cfg(all(unix, not(target_os = "linux")))]
const O_NONBLOCK_FLAG: i32 = 0x0004;

// ============================================================================
// CLAP 1.2.x `#[repr(C)]` ABI Structs
// ============================================================================

#[repr(C)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ClapVersion {
    pub major: u32,
    pub minor: u32,
    pub revision: u32,
}

impl ClapVersion {
    #[inline]
    pub const fn is_compatible(self) -> bool {
        self.major >= 1
    }
}

#[repr(C)]
pub struct ClapPluginEntry {
    pub clap_version: ClapVersion,
    pub init: Option<unsafe extern "C" fn(plugin_path: *const c_char) -> bool>,
    pub deinit: Option<unsafe extern "C" fn()>,
    pub get_factory: Option<unsafe extern "C" fn(factory_id: *const c_char) -> *const c_void>,
}

#[repr(C)]
pub struct ClapPluginDescriptor {
    pub clap_version: ClapVersion,
    pub id: *const c_char,
    pub name: *const c_char,
    pub vendor: *const c_char,
    pub url: *const c_char,
    pub manual_url: *const c_char,
    pub support_url: *const c_char,
    pub version: *const c_char,
    pub description: *const c_char,
    pub features: *const *const c_char,
}

#[repr(C)]
pub struct ClapPluginFactory {
    pub get_plugin_count: Option<unsafe extern "C" fn(factory: *const ClapPluginFactory) -> u32>,
    pub get_plugin_descriptor: Option<
        unsafe extern "C" fn(
            factory: *const ClapPluginFactory,
            index: u32,
        ) -> *const ClapPluginDescriptor,
    >,
    pub create_plugin: Option<
        unsafe extern "C" fn(
            factory: *const ClapPluginFactory,
            host: *const ClapHost,
            plugin_id: *const c_char,
        ) -> *const ClapPlugin,
    >,
}

#[repr(C)]
pub struct ClapHost {
    pub clap_version: ClapVersion,
    pub host_data: *mut c_void,
    pub name: *const c_char,
    pub vendor: *const c_char,
    pub url: *const c_char,
    pub version: *const c_char,
    pub get_extension: Option<
        unsafe extern "C" fn(host: *const ClapHost, extension_id: *const c_char) -> *const c_void,
    >,
    pub request_restart: Option<unsafe extern "C" fn(host: *const ClapHost)>,
    pub request_process: Option<unsafe extern "C" fn(host: *const ClapHost)>,
    pub request_callback: Option<unsafe extern "C" fn(host: *const ClapHost)>,
}

#[repr(C)]
pub struct ClapHostLog {
    pub log: Option<unsafe extern "C" fn(host: *const ClapHost, severity: i32, msg: *const c_char)>,
}

#[repr(C)]
pub struct ClapHostThreadCheck {
    pub is_main_thread: Option<unsafe extern "C" fn(host: *const ClapHost) -> bool>,
    pub is_audio_thread: Option<unsafe extern "C" fn(host: *const ClapHost) -> bool>,
}

#[repr(C)]
pub struct ClapHostParams {
    pub rescan: Option<unsafe extern "C" fn(host: *const ClapHost, flags: u32)>,
    pub clear: Option<unsafe extern "C" fn(host: *const ClapHost, param_id: u32, flags: u32)>,
    pub request_flush: Option<unsafe extern "C" fn(host: *const ClapHost)>,
}

#[repr(C)]
pub struct ClapHostState {
    pub mark_dirty: Option<unsafe extern "C" fn(host: *const ClapHost)>,
}

#[repr(C)]
pub struct ClapHostLatency {
    pub changed: Option<unsafe extern "C" fn(host: *const ClapHost)>,
}

#[repr(C)]
pub struct ClapHostTail {
    pub changed: Option<unsafe extern "C" fn(host: *const ClapHost)>,
}

#[repr(C)]
pub struct ClapHostRemoteControls {
    pub changed: Option<unsafe extern "C" fn(host: *const ClapHost)>,
    pub suggest_page: Option<unsafe extern "C" fn(host: *const ClapHost, page_id: u32)>,
}

#[repr(C)]
pub struct ClapPlugin {
    pub desc: *const ClapPluginDescriptor,
    pub plugin_data: *mut c_void,
    pub init: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
    pub destroy: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub activate: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            sample_rate: f64,
            min_frames_count: u32,
            max_frames_count: u32,
        ) -> bool,
    >,
    pub deactivate: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub start_processing: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
    pub stop_processing: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub reset: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub process:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, process: *const ClapProcess) -> i32>,
    pub get_extension:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, id: *const c_char) -> *const c_void>,
    pub on_main_thread: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct ClapAudioBuffer {
    pub data32: *mut *mut f32,
    pub data64: *mut *mut f64,
    pub channel_count: u32,
    pub latency: u32,
    pub constant_mask: u64,
}

#[repr(C)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ClapEventHeader {
    pub size: u32,
    pub time: u32,
    pub space_id: u16,
    pub event_type: u16,
    pub flags: u32,
}

#[repr(C)]
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct ClapEventNote {
    pub header: ClapEventHeader,
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    pub velocity: f64,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct ClapEventParamValue {
    pub header: ClapEventHeader,
    pub param_id: u32,
    pub cookie: *mut c_void,
    pub note_id: i32,
    pub port_index: i16,
    pub channel: i16,
    pub key: i16,
    pub value: f64,
}

#[repr(C)]
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct ClapEventTransport {
    pub header: ClapEventHeader,
    pub flags: u32,
    pub song_pos_beats: i64,
    pub song_pos_seconds: i64,
    pub tempo: f64,
    pub tempo_inc: f64,
    pub loop_start_beats: i64,
    pub loop_end_beats: i64,
    pub loop_start_seconds: i64,
    pub loop_end_seconds: i64,
    pub bar_start: i64,
    pub bar_number: i32,
    pub tsig_num: u16,
    pub tsig_denom: u16,
}

impl ClapEventTransport {
    pub const fn default_120bpm() -> Self {
        Self {
            header: ClapEventHeader {
                size: core::mem::size_of::<Self>() as u32,
                time: 0,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                event_type: CLAP_EVENT_TRANSPORT,
                flags: 0,
            },
            flags: CLAP_TRANSPORT_HAS_TEMPO
                | CLAP_TRANSPORT_HAS_BEATS_TIMELINE
                | CLAP_TRANSPORT_HAS_TIME_SIGNATURE,
            song_pos_beats: 0,
            song_pos_seconds: 0,
            tempo: 120.0,
            tempo_inc: 0.0,
            loop_start_beats: 0,
            loop_end_beats: 0,
            loop_start_seconds: 0,
            loop_end_seconds: 0,
            bar_start: 0,
            bar_number: 0,
            tsig_num: 4,
            tsig_denom: 4,
        }
    }
}

#[repr(C)]
pub struct ClapInputEvents {
    pub ctx: *mut c_void,
    pub size: Option<unsafe extern "C" fn(list: *const ClapInputEvents) -> u32>,
    pub get: Option<
        unsafe extern "C" fn(list: *const ClapInputEvents, index: u32) -> *const ClapEventHeader,
    >,
}

#[repr(C)]
pub struct ClapOutputEvents {
    pub ctx: *mut c_void,
    pub try_push: Option<
        unsafe extern "C" fn(list: *const ClapOutputEvents, event: *const ClapEventHeader) -> bool,
    >,
}

#[repr(C)]
pub struct ClapProcess {
    pub steady_time: i64,
    pub frames_count: u32,
    pub transport: *const ClapEventTransport,
    pub audio_inputs: *const ClapAudioBuffer,
    pub audio_outputs: *mut ClapAudioBuffer,
    pub audio_inputs_count: u32,
    pub audio_outputs_count: u32,
    pub in_events: *const ClapInputEvents,
    pub out_events: *const ClapOutputEvents,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ClapParamInfo {
    pub id: u32,
    pub flags: u32,
    pub cookie: *mut c_void,
    pub name: [c_char; CLAP_NAME_SIZE],
    pub module: [c_char; CLAP_PATH_SIZE],
    pub min_value: f64,
    pub max_value: f64,
    pub default_value: f64,
}

impl ClapParamInfo {
    pub const fn zeroed() -> Self {
        Self {
            id: CLAP_INVALID_ID,
            flags: 0,
            cookie: ptr::null_mut(),
            name: [0; CLAP_NAME_SIZE],
            module: [0; CLAP_PATH_SIZE],
            min_value: 0.0,
            max_value: 1.0,
            default_value: 0.0,
        }
    }
}

#[repr(C)]
pub struct ClapPluginParams {
    pub count: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> u32>,
    pub get_info: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            param_index: u32,
            param_info: *mut ClapParamInfo,
        ) -> bool,
    >,
    pub get_value: Option<
        unsafe extern "C" fn(plugin: *const ClapPlugin, param_id: u32, out_value: *mut f64) -> bool,
    >,
    pub value_to_text: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            param_id: u32,
            value: f64,
            out_buffer: *mut c_char,
            out_buffer_capacity: u32,
        ) -> bool,
    >,
    pub text_to_value: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            param_id: u32,
            param_value_text: *const c_char,
            out_value: *mut f64,
        ) -> bool,
    >,
    pub flush: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            in_events: *const ClapInputEvents,
            out_events: *const ClapOutputEvents,
        ),
    >,
}

#[repr(C)]
pub struct ClapIStream {
    pub ctx: *mut c_void,
    pub read: Option<
        unsafe extern "C" fn(stream: *const ClapIStream, buffer: *mut c_void, size: u64) -> i64,
    >,
}

#[repr(C)]
pub struct ClapOStream {
    pub ctx: *mut c_void,
    pub write: Option<
        unsafe extern "C" fn(stream: *const ClapOStream, buffer: *const c_void, size: u64) -> i64,
    >,
}

#[repr(C)]
pub struct ClapPluginState {
    pub save:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, stream: *const ClapOStream) -> bool>,
    pub load:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, stream: *const ClapIStream) -> bool>,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ClapRemoteControlsPage {
    pub section_name: [c_char; CLAP_NAME_SIZE],
    pub page_id: u32,
    pub page_name: [c_char; CLAP_NAME_SIZE],
    pub param_ids: [u32; CLAP_REMOTE_CONTROLS_COUNT],
    pub is_for_preset: bool,
}

impl ClapRemoteControlsPage {
    pub const fn zeroed() -> Self {
        Self {
            section_name: [0; CLAP_NAME_SIZE],
            page_id: 0,
            page_name: [0; CLAP_NAME_SIZE],
            param_ids: [CLAP_INVALID_ID; CLAP_REMOTE_CONTROLS_COUNT],
            is_for_preset: false,
        }
    }
}

#[repr(C)]
pub struct ClapPluginRemoteControls {
    pub count: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> u32>,
    pub get: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            page_index: u32,
            page: *mut ClapRemoteControlsPage,
        ) -> bool,
    >,
}

#[repr(C)]
pub struct ClapPluginTail {
    pub get: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> u32>,
}

#[repr(C)]
pub struct ClapPluginLatency {
    pub get: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> u32>,
}

#[repr(C)]
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct ClapGuiResizeHints {
    pub can_resize_horizontally: bool,
    pub can_resize_vertically: bool,
    pub preserve_aspect_ratio: bool,
    pub aspect_ratio_width: u32,
    pub aspect_ratio_height: u32,
}

#[repr(C)]
pub struct ClapPluginGui {
    pub is_api_supported: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            api: *const c_char,
            is_floating: bool,
        ) -> bool,
    >,
    pub get_preferred_api: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            api: *mut *const c_char,
            is_floating: *mut bool,
        ) -> bool,
    >,
    pub create: Option<
        unsafe extern "C" fn(
            plugin: *const ClapPlugin,
            api: *const c_char,
            is_floating: bool,
        ) -> bool,
    >,
    pub destroy: Option<unsafe extern "C" fn(plugin: *const ClapPlugin)>,
    pub set_scale: Option<unsafe extern "C" fn(plugin: *const ClapPlugin, scale: f64) -> bool>,
    pub get_size: Option<
        unsafe extern "C" fn(plugin: *const ClapPlugin, width: *mut u32, height: *mut u32) -> bool,
    >,
    pub can_resize: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
    pub get_resize_hints: Option<
        unsafe extern "C" fn(plugin: *const ClapPlugin, hints: *mut ClapGuiResizeHints) -> bool,
    >,
    pub adjust_size: Option<
        unsafe extern "C" fn(plugin: *const ClapPlugin, width: *mut u32, height: *mut u32) -> bool,
    >,
    pub set_size:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, width: u32, height: u32) -> bool>,
    pub set_parent:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, window: *const c_void) -> bool>,
    pub set_transient:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, window: *const c_void) -> bool>,
    pub suggest_title:
        Option<unsafe extern "C" fn(plugin: *const ClapPlugin, title: *const c_char)>,
    pub show: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
    pub hide: Option<unsafe extern "C" fn(plugin: *const ClapPlugin) -> bool>,
}

// ============================================================================
// Safe Metadata & Error Types
// ============================================================================

/// Safe Rust representation of a discovered CLAP plugin descriptor.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ClapDescriptorInfo {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub description: String,
    pub kind: ClapPluginKind,
    pub param_count: u32,
    pub has_gui: bool,
    pub remote_pages: Vec<ClapRemotePageInfo>,
}

/// Extracted `K1..K6` remote-controls page metadata.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ClapRemotePageInfo {
    pub page_id: u32,
    pub section_name: String,
    pub page_name: String,
    pub param_ids: [u32; 6],
    pub param_names: [String; 6],
}

/// Metadata for a single mapped `K1..K6` parameter inside [`DynClapPlugin`].
#[derive(Copy, Clone, Debug)]
struct MappedKnobParam {
    param_id: u32,
    cookie: *mut c_void,
    min_value: f64,
    max_value: f64,
    last_norm: f32,
    valid: bool,
}

impl MappedKnobParam {
    const EMPTY: Self = Self {
        param_id: CLAP_INVALID_ID,
        cookie: ptr::null_mut(),
        min_value: 0.0,
        max_value: 1.0,
        last_norm: -1.0,
        valid: false,
    };
}

/// Failure modes when loading a dynamic `.clap` shared library.
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum ClapLoadError {
    IoError(String),
    Preflight(ClapPreflightError),
    DlOpenFailed(HalStatus),
    MissingEntrySymbol,
    IncompatibleVersion(ClapVersion),
    EntryInitFailed,
    MissingPluginFactory,
    PluginIndexOutOfRange { index: u32, count: u32 },
    NullDescriptor,
    CreatePluginFailed,
    PluginInitFailed,
    PluginActivateFailed,
    StartProcessingFailed,
}

// ============================================================================
// Global Refcounted CLAP DSO Registry (`entry.init()` ONCE / `deinit()` on 0)
// ============================================================================

struct RegisteredDsoInner {
    canonical_path: PathBuf,
    footprint_bytes: usize,
    entry: *const ClapPluginEntry,
    quarantined: AtomicBool,
    lib: ManuallyDrop<SysDynLib>,
}

// SAFETY: `RegisteredDsoInner` holds an initialized `clap_plugin_entry_t` and `SysDynLib`
// whose lifecycle is synchronized exclusively under `DSO_REGISTRY` mutex off-RT.
unsafe impl Send for RegisteredDsoInner {}
unsafe impl Sync for RegisteredDsoInner {}

struct RegisteredDsoSlot {
    inner: Arc<RegisteredDsoInner>,
    refcount: usize,
    armhf_verified: bool,
}

static DSO_REGISTRY: OnceLock<Mutex<HashMap<PathBuf, RegisteredDsoSlot>>> = OnceLock::new();

fn dso_registry() -> &'static Mutex<HashMap<PathBuf, RegisteredDsoSlot>> {
    DSO_REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn canonical_dso_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(target_os = "linux")]
static CLAP_STAGE_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "linux")]
fn stage_clap_binary(
    source_path: &Path,
    bytes: &[u8],
) -> Result<(PathBuf, PathBuf), ClapLoadError> {
    use std::os::unix::fs::DirBuilderExt;
    let seq = CLAP_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir_name = format!(".sp16live-clap-stage-{pid}-{seq}");
    let file_name = format!("plugin-{pid}-{seq}.so");
    let mut candidates: Vec<PathBuf> = Vec::with_capacity(2);
    if let Some(parent) = source_path.parent() {
        if !parent.as_os_str().is_empty() {
            candidates.push(parent.to_path_buf());
        }
    }
    candidates.push(std::env::temp_dir());

    let mut last_err: Option<String> = None;
    for candidate_parent in candidates {
        let stage_dir = candidate_parent.join(&dir_name);
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        if let Err(e) = builder.create(&stage_dir) {
            last_err = Some(e.to_string());
            continue;
        }
        let staged_path = stage_dir.join(&file_name);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true).mode(0o700);
        opts.custom_flags(O_NOFOLLOW_FLAG | O_NONBLOCK_FLAG);
        let mut staged_file = match opts.open(&staged_path) {
            Ok(file) => file,
            Err(e) => {
                let _ = fs::remove_dir(&stage_dir);
                last_err = Some(e.to_string());
                continue;
            }
        };
        let write_res = staged_file
            .write_all(bytes)
            .and_then(|_| staged_file.sync_all());
        if let Err(e) = write_res {
            drop(staged_file);
            let _ = fs::remove_file(&staged_path);
            let _ = fs::remove_dir(&stage_dir);
            return Err(ClapLoadError::IoError(e.to_string()));
        }
        return Ok((stage_dir, staged_path));
    }
    Err(ClapLoadError::IoError(last_err.unwrap_or_else(|| {
        "unable to stage CLAP binary in plugin directory or temp dir".to_string()
    })))
}

/// Refcounted handle into the global CLAP DSO registry.
///
/// Guarantees:
/// - `clap_entry.init()` executes strictly ONCE per canonical `.clap` binary regardless of
///   how many live plugin instances are created concurrently.
/// - `clap_entry.deinit()` + `dlclose()` execute ONLY when the last live handle drops AND
///   zero instances from this DSO were ever quarantined (`TM-V3-09`).
struct DsoHandle {
    inner: Arc<RegisteredDsoInner>,
    armhf_verified: bool,
}

fn open_clap_binary_checked(path: &Path) -> Result<(fs::File, u64), ClapLoadError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        opts.custom_flags(O_NOFOLLOW_FLAG | O_NONBLOCK_FLAG);
    }
    let file = opts
        .open(path)
        .map_err(|e| ClapLoadError::IoError(e.to_string()))?;
    let meta = file
        .metadata()
        .map_err(|e| ClapLoadError::IoError(e.to_string()))?;
    if !meta.is_file() {
        return Err(ClapLoadError::IoError("not a regular file".to_string()));
    }
    if meta.len() > CLAP_MAX_BINARY_BYTES as u64 {
        return Err(ClapLoadError::IoError(format!(
            "CLAP binary exceeds CLAP_MAX_BINARY_BYTES ({} > {})",
            meta.len(),
            CLAP_MAX_BINARY_BYTES
        )));
    }
    Ok((file, meta.len()))
}

impl DsoHandle {
    fn acquire(path: &Path, require_armhf_preflight: bool) -> Result<Self, ClapLoadError> {
        let (mut file, _file_len) = open_clap_binary_checked(path)?;
        let key = canonical_dso_key(path);
        let mut map = dso_registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(slot) = map.get_mut(&key) {
            if slot.inner.quarantined.load(Ordering::Acquire) {
                return Err(ClapLoadError::DlOpenFailed(HalStatus::ForbiddenPath));
            }
            if require_armhf_preflight && !slot.armhf_verified {
                return Err(ClapLoadError::Preflight(
                    ClapPreflightError::CachedUnverifiedDso,
                ));
            }
            let armhf_verified = slot.armhf_verified;
            slot.refcount = slot.refcount.saturating_add(1);
            return Ok(Self {
                inner: Arc::clone(&slot.inner),
                armhf_verified,
            });
        }

        let mut file_bytes = Vec::new();
        let read_limit = (CLAP_MAX_BINARY_BYTES as u64).saturating_add(1);
        {
            let mut limited = (&mut file).take(read_limit);
            limited
                .read_to_end(&mut file_bytes)
                .map_err(|e| ClapLoadError::IoError(e.to_string()))?;
        }
        if file_bytes.len() > CLAP_MAX_BINARY_BYTES {
            return Err(ClapLoadError::IoError(format!(
                "CLAP binary exceeds CLAP_MAX_BINARY_BYTES ({} > {})",
                file_bytes.len(),
                CLAP_MAX_BINARY_BYTES
            )));
        }
        let footprint_bytes = file_bytes.len().max(4096);

        let mut armhf_verified = false;
        if require_armhf_preflight {
            validate_armhf_clap_elf(&file_bytes).map_err(ClapLoadError::Preflight)?;
            armhf_verified = true;
        }

        let path_str = path.to_string_lossy();
        #[cfg(target_os = "linux")]
        let lib = {
            let (stage_dir, staged_path) = stage_clap_binary(path, &file_bytes)?;
            let open_result = SysDynLib::open(&staged_path.to_string_lossy(), false);
            let _ = fs::remove_file(&staged_path);
            let _ = fs::remove_dir(&stage_dir);
            open_result.map_err(ClapLoadError::DlOpenFailed)?
        };
        #[cfg(not(target_os = "linux"))]
        let lib = SysDynLib::open(&path_str, false).map_err(ClapLoadError::DlOpenFailed)?;
        let entry_nn = lib
            .symbol("clap_entry")
            .ok_or(ClapLoadError::MissingEntrySymbol)?;
        let entry = entry_nn.as_ptr() as *const ClapPluginEntry;

        // SAFETY: `clap_entry` is an exported `clap_plugin_entry_t` symbol.
        let version = unsafe { (*entry).clap_version };
        if !version.is_compatible() {
            return Err(ClapLoadError::IncompatibleVersion(version));
        }

        let path_cstr =
            CString::new(path_str.as_bytes()).map_err(|e| ClapLoadError::IoError(e.to_string()))?;

        let init_ok = {
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*entry).init } {
                Some(init_fn) => unsafe { init_fn(path_cstr.as_ptr()) },
                None => false,
            }
        };
        if !init_ok {
            return Err(ClapLoadError::EntryInitFailed);
        }

        let inner = Arc::new(RegisteredDsoInner {
            canonical_path: key.clone(),
            footprint_bytes,
            entry,
            quarantined: AtomicBool::new(false),
            lib: ManuallyDrop::new(lib),
        });
        map.insert(
            key,
            RegisteredDsoSlot {
                inner: Arc::clone(&inner),
                refcount: 1,
                armhf_verified,
            },
        );
        Ok(Self {
            inner,
            armhf_verified,
        })
    }

    #[inline]
    fn entry(&self) -> *const ClapPluginEntry {
        self.inner.entry
    }

    #[inline]
    fn footprint_bytes(&self) -> usize {
        self.inner.footprint_bytes
    }

    fn clone_ref(&self) -> Self {
        let mut map = dso_registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = map.get_mut(&self.inner.canonical_path) {
            slot.refcount = slot.refcount.saturating_add(1);
        }
        Self {
            inner: Arc::clone(&self.inner),
            armhf_verified: self.armhf_verified,
        }
    }
}

impl Drop for RegisteredDsoInner {
    fn drop(&mut self) {
        if !self.quarantined.load(Ordering::Acquire) {
            let _keep = KeepDenormalMode::enter();
            // SAFETY: `self.entry` was initialized once in `DsoHandle::acquire`, and this is
            // the unique drop of the last remaining `Arc<RegisteredDsoInner>`.
            if let Some(deinit_fn) = unsafe { (*self.entry).deinit } {
                unsafe { deinit_fn() };
            }
            // SAFETY: Unique `&mut self` teardown runs `dlclose()` strictly once after `deinit()`.
            unsafe { ManuallyDrop::drop(&mut self.lib) };
        }
        // If `quarantined == true`, `self.lib` remains inside `ManuallyDrop` and NEVER calls
        // `entry.deinit()` or `dlclose()` (`TM-V3-09`).
    }
}

impl Drop for DsoHandle {
    fn drop(&mut self) {
        let mut removed_slot = None;
        {
            let mut map = dso_registry()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(slot) = map.get_mut(&self.inner.canonical_path) {
                slot.refcount = slot.refcount.saturating_sub(1);
                if slot.refcount == 0 && !slot.inner.quarantined.load(Ordering::Acquire) {
                    removed_slot = map.remove(&self.inner.canonical_path);
                }
            }
        }
        // Drop the map's clone outside the registry lock; `self.inner` then drops with
        // `strong_count == 1`, invoking `RegisteredDsoInner::drop(&mut self)` cleanly!
        drop(removed_slot);
    }
}

/// Inspect active reference count for a `.clap` DSO in the global registry (diagnostic/test helper).
pub fn clap_dso_registry_refcount(path: &Path) -> usize {
    let key = canonical_dso_key(path);
    let map = dso_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.get(&key).map_or(0, |s| s.refcount)
}

/// Inspect whether a `.clap` DSO is permanently quarantined in the global registry.
pub fn clap_dso_is_quarantined(path: &Path) -> bool {
    let key = canonical_dso_key(path);
    let map = dso_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.get(&key)
        .is_some_and(|s| s.inner.quarantined.load(Ordering::Acquire))
}

// ============================================================================
// Internal C-ABI Host Callbacks, Real Host Extensions & Pre-Allocated RT Queues
// ============================================================================

thread_local! {
    static IN_CLAP_AUDIO_THREAD: Cell<bool> = const { Cell::new(false) };
}

struct AudioThreadScopeGuard {
    prev: bool,
}

impl AudioThreadScopeGuard {
    #[inline]
    fn enter() -> Self {
        let prev = IN_CLAP_AUDIO_THREAD.with(|c| c.replace(true));
        Self { prev }
    }
}

impl Drop for AudioThreadScopeGuard {
    #[inline]
    fn drop(&mut self) {
        IN_CLAP_AUDIO_THREAD.with(|c| c.set(self.prev));
    }
}

struct HostCallbackFlags {
    restart_requested: AtomicBool,
    process_requested: AtomicBool,
    callback_requested: AtomicBool,
    params_rescan_flags: AtomicU32,
    params_flush_requested: AtomicBool,
    state_dirty: AtomicBool,
    latency_changed: AtomicBool,
    tail_changed: AtomicBool,
    remote_controls_changed: AtomicBool,
    suggested_remote_page: AtomicU32,
    log_count: AtomicU32,
    last_log_severity: AtomicU32,
}

impl HostCallbackFlags {
    const fn new() -> Self {
        Self {
            restart_requested: AtomicBool::new(false),
            process_requested: AtomicBool::new(false),
            callback_requested: AtomicBool::new(false),
            params_rescan_flags: AtomicU32::new(0),
            params_flush_requested: AtomicBool::new(false),
            state_dirty: AtomicBool::new(false),
            latency_changed: AtomicBool::new(false),
            tail_changed: AtomicBool::new(false),
            remote_controls_changed: AtomicBool::new(false),
            suggested_remote_page: AtomicU32::new(CLAP_INVALID_ID),
            log_count: AtomicU32::new(0),
            last_log_severity: AtomicU32::new(0),
        }
    }
}

static HOST_NAME_CSTR: &[u8] = b"SP16:LIVE\0";
static HOST_VENDOR_CSTR: &[u8] = b"labestiaroot\0";
static HOST_URL_CSTR: &[u8] = b"https://github.com/labestiaroot/sp16live\0";
static HOST_VERSION_CSTR: &[u8] = b"3.0.0\0";

static HOST_EXT_LOG: ClapHostLog = ClapHostLog {
    log: Some(host_log_fn),
};
static HOST_EXT_THREAD_CHECK: ClapHostThreadCheck = ClapHostThreadCheck {
    is_main_thread: Some(host_is_main_thread),
    is_audio_thread: Some(host_is_audio_thread),
};
static HOST_EXT_PARAMS: ClapHostParams = ClapHostParams {
    rescan: Some(host_params_rescan),
    clear: Some(host_params_clear),
    request_flush: Some(host_params_request_flush),
};
static HOST_EXT_STATE: ClapHostState = ClapHostState {
    mark_dirty: Some(host_state_mark_dirty),
};
static HOST_EXT_LATENCY: ClapHostLatency = ClapHostLatency {
    changed: Some(host_latency_changed),
};
static HOST_EXT_TAIL: ClapHostTail = ClapHostTail {
    changed: Some(host_tail_changed),
};
static HOST_EXT_REMOTE_CONTROLS: ClapHostRemoteControls = ClapHostRemoteControls {
    changed: Some(host_remote_controls_changed),
    suggest_page: Some(host_remote_controls_suggest_page),
};

#[inline]
unsafe fn host_flags_ptr(host: *const ClapHost) -> *const HostCallbackFlags {
    if host.is_null() {
        ptr::null()
    } else {
        unsafe { (*host).host_data as *const HostCallbackFlags }
    }
}

unsafe extern "C" fn host_log_fn(host: *const ClapHost, severity: i32, _msg: *const c_char) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe {
            (*flags).log_count.fetch_add(1, Ordering::Relaxed);
            (*flags)
                .last_log_severity
                .store(severity as u32, Ordering::Release);
        }
    }
}

unsafe extern "C" fn host_is_main_thread(_host: *const ClapHost) -> bool {
    !IN_CLAP_AUDIO_THREAD.with(Cell::get)
}

unsafe extern "C" fn host_is_audio_thread(_host: *const ClapHost) -> bool {
    IN_CLAP_AUDIO_THREAD.with(Cell::get)
}

unsafe extern "C" fn host_params_rescan(host: *const ClapHost, flags_bits: u32) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe {
            (*flags)
                .params_rescan_flags
                .fetch_or(flags_bits, Ordering::Release);
        }
    }
}

unsafe extern "C" fn host_params_clear(_host: *const ClapHost, _param_id: u32, _flags_bits: u32) {}

unsafe extern "C" fn host_params_request_flush(host: *const ClapHost) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe {
            (*flags)
                .params_flush_requested
                .store(true, Ordering::Release);
        }
    }
}

unsafe extern "C" fn host_state_mark_dirty(host: *const ClapHost) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe {
            (*flags).state_dirty.store(true, Ordering::Release);
        }
    }
}

unsafe extern "C" fn host_latency_changed(host: *const ClapHost) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe {
            (*flags).latency_changed.store(true, Ordering::Release);
        }
    }
}

unsafe extern "C" fn host_tail_changed(host: *const ClapHost) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe {
            (*flags).tail_changed.store(true, Ordering::Release);
        }
    }
}

unsafe extern "C" fn host_remote_controls_changed(host: *const ClapHost) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe {
            (*flags)
                .remote_controls_changed
                .store(true, Ordering::Release);
        }
    }
}

unsafe extern "C" fn host_remote_controls_suggest_page(host: *const ClapHost, page_id: u32) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe {
            (*flags)
                .suggested_remote_page
                .store(page_id, Ordering::Release);
        }
    }
}

unsafe extern "C" fn host_get_extension(
    _host: *const ClapHost,
    extension_id: *const c_char,
) -> *const c_void {
    if extension_id.is_null() {
        return ptr::null();
    }
    // SAFETY: CLAP `extension_id` is a NUL-terminated C string.
    let id_bytes = unsafe { CStr::from_ptr(extension_id) }.to_bytes_with_nul();
    if id_bytes == CLAP_EXT_LOG {
        (&HOST_EXT_LOG) as *const ClapHostLog as *const c_void
    } else if id_bytes == CLAP_EXT_THREAD_CHECK {
        (&HOST_EXT_THREAD_CHECK) as *const ClapHostThreadCheck as *const c_void
    } else if id_bytes == CLAP_EXT_PARAMS {
        (&HOST_EXT_PARAMS) as *const ClapHostParams as *const c_void
    } else if id_bytes == CLAP_EXT_STATE {
        (&HOST_EXT_STATE) as *const ClapHostState as *const c_void
    } else if id_bytes == CLAP_EXT_LATENCY {
        (&HOST_EXT_LATENCY) as *const ClapHostLatency as *const c_void
    } else if id_bytes == CLAP_EXT_TAIL {
        (&HOST_EXT_TAIL) as *const ClapHostTail as *const c_void
    } else if id_bytes == CLAP_EXT_REMOTE_CONTROLS || id_bytes == CLAP_EXT_REMOTE_CONTROLS_DRAFT {
        (&HOST_EXT_REMOTE_CONTROLS) as *const ClapHostRemoteControls as *const c_void
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn host_request_restart(host: *const ClapHost) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe { (*flags).restart_requested.store(true, Ordering::Release) };
    }
}

unsafe extern "C" fn host_request_process(host: *const ClapHost) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe { (*flags).process_requested.store(true, Ordering::Release) };
    }
}

unsafe extern "C" fn host_request_callback(host: *const ClapHost) {
    let flags = unsafe { host_flags_ptr(host) };
    if !flags.is_null() {
        unsafe { (*flags).callback_requested.store(true, Ordering::Release) };
    }
}

/// Pre-allocated RT input event list backing `ClapInputEvents` (zero RT heap allocations).
struct RtClapEventQueue {
    notes: [ClapEventNote; MAX_RT_NOTE_EVENTS],
    note_count: usize,
    params: [ClapEventParamValue; MAX_RT_PARAM_EVENTS],
    param_count: usize,
    order: [*const ClapEventHeader; MAX_RT_TOTAL_EVENTS],
    total_count: usize,
}

impl RtClapEventQueue {
    fn new() -> Self {
        let empty_note = ClapEventNote {
            header: ClapEventHeader {
                size: core::mem::size_of::<ClapEventNote>() as u32,
                time: 0,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                event_type: CLAP_EVENT_NOTE_ON,
                flags: 0,
            },
            note_id: -1,
            port_index: 0,
            channel: 0,
            key: 60,
            velocity: 0.0,
        };
        let empty_param = ClapEventParamValue {
            header: ClapEventHeader {
                size: core::mem::size_of::<ClapEventParamValue>() as u32,
                time: 0,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                event_type: CLAP_EVENT_PARAM_VALUE,
                flags: 0,
            },
            param_id: 0,
            cookie: ptr::null_mut(),
            note_id: -1,
            port_index: -1,
            channel: -1,
            key: -1,
            value: 0.0,
        };
        Self {
            notes: [empty_note; MAX_RT_NOTE_EVENTS],
            note_count: 0,
            params: [empty_param; MAX_RT_PARAM_EVENTS],
            param_count: 0,
            order: [ptr::null(); MAX_RT_TOTAL_EVENTS],
            total_count: 0,
        }
    }

    fn clear(&mut self) {
        self.note_count = 0;
        self.param_count = 0;
        self.total_count = 0;
    }

    fn push_note(&mut self, event_type: u16, key: u8, velocity: f64, time: u32) {
        if self.note_count >= MAX_RT_NOTE_EVENTS {
            return;
        }
        self.notes[self.note_count] = ClapEventNote {
            header: ClapEventHeader {
                size: core::mem::size_of::<ClapEventNote>() as u32,
                time,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                event_type,
                flags: 0,
            },
            note_id: -1,
            port_index: 0,
            channel: 0,
            key: i16::from(key),
            velocity: velocity.clamp(0.0, 1.0),
        };
        self.note_count += 1;
    }

    fn push_param(&mut self, param_id: u32, cookie: *mut c_void, value: f64) {
        if self.param_count >= MAX_RT_PARAM_EVENTS {
            return;
        }
        self.params[self.param_count] = ClapEventParamValue {
            header: ClapEventHeader {
                size: core::mem::size_of::<ClapEventParamValue>() as u32,
                time: 0,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                event_type: CLAP_EVENT_PARAM_VALUE,
                flags: 0,
            },
            param_id,
            cookie,
            note_id: -1,
            port_index: -1,
            channel: -1,
            key: -1,
            value,
        };
        self.param_count += 1;
    }

    /// Build contiguous pointer index table right before `plugin.process()`.
    fn finalize_pointers(&mut self) {
        let mut idx = 0usize;
        for i in 0..self.param_count {
            if idx < MAX_RT_TOTAL_EVENTS {
                self.order[idx] = (&self.params[i].header) as *const ClapEventHeader;
                idx += 1;
            }
        }
        for i in 0..self.note_count {
            if idx < MAX_RT_TOTAL_EVENTS {
                self.order[idx] = (&self.notes[i].header) as *const ClapEventHeader;
                idx += 1;
            }
        }
        self.total_count = idx;
    }
}

unsafe extern "C" fn in_events_size(list: *const ClapInputEvents) -> u32 {
    if list.is_null() {
        return 0;
    }
    // SAFETY: `ctx` points to `RtClapEventQueue` alive for the entire `process()` call.
    let q = unsafe { (*list).ctx as *const RtClapEventQueue };
    if q.is_null() {
        0
    } else {
        unsafe { (*q).total_count as u32 }
    }
}

unsafe extern "C" fn in_events_get(
    list: *const ClapInputEvents,
    index: u32,
) -> *const ClapEventHeader {
    if list.is_null() {
        return ptr::null();
    }
    // SAFETY: `ctx` points to `RtClapEventQueue` alive for the entire `process()` call.
    let q = unsafe { (*list).ctx as *const RtClapEventQueue };
    if q.is_null() {
        return ptr::null();
    }
    let idx = index as usize;
    unsafe {
        if idx < (*q).total_count {
            (*q).order[idx]
        } else {
            ptr::null()
        }
    }
}

unsafe extern "C" fn out_events_try_push(
    _list: *const ClapOutputEvents,
    _event: *const ClapEventHeader,
) -> bool {
    true
}

struct VecOStreamCtx<'a> {
    out: &'a mut Vec<u8>,
}

unsafe extern "C" fn ostream_write(
    stream: *const ClapOStream,
    buffer: *const c_void,
    size: u64,
) -> i64 {
    if stream.is_null() || buffer.is_null() {
        return -1;
    }
    let ctx = unsafe { (*stream).ctx as *mut VecOStreamCtx<'_> };
    if ctx.is_null() {
        return -1;
    }
    let n = usize::try_from(size)
        .unwrap_or(usize::MAX)
        .min(MAX_STATE_CHUNK_BYTES);
    let out = unsafe { &mut *(*ctx).out };
    if out.len().saturating_add(n) > MAX_STATE_CHUNK_BYTES {
        return -1;
    }
    // SAFETY: Caller passes valid readable buffer of `size` bytes.
    let bytes = unsafe { core::slice::from_raw_parts(buffer as *const u8, n) };
    out.extend_from_slice(bytes);
    n as i64
}

struct SliceIStreamCtx<'a> {
    data: &'a [u8],
    offset: usize,
}

unsafe extern "C" fn istream_read(
    stream: *const ClapIStream,
    buffer: *mut c_void,
    size: u64,
) -> i64 {
    if stream.is_null() || buffer.is_null() {
        return -1;
    }
    let ctx = unsafe { (*stream).ctx as *mut SliceIStreamCtx<'_> };
    if ctx.is_null() {
        return -1;
    }
    let st = unsafe { &mut *ctx };
    let remaining = st.data.len().saturating_sub(st.offset);
    let to_read = usize::try_from(size).unwrap_or(usize::MAX).min(remaining);
    if to_read == 0 {
        return 0;
    }
    // SAFETY: Caller provides writable `buffer` of at least `size >= to_read` bytes.
    unsafe {
        ptr::copy_nonoverlapping(st.data.as_ptr().add(st.offset), buffer as *mut u8, to_read);
    }
    st.offset += to_read;
    to_read as i64
}

fn cstr_ptr_to_string(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: CLAP descriptor strings are NUL-terminated C strings.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn cchar_array_to_string(buf: &[c_char]) -> String {
    let mut bytes = Vec::new();
    for &c in buf {
        if c == 0 {
            break;
        }
        bytes.push(c as u8);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn classify_descriptor_kind(desc: *const ClapPluginDescriptor) -> ClapPluginKind {
    if desc.is_null() {
        return ClapPluginKind::Effect;
    }
    // SAFETY: `desc` is non-null from `get_plugin_descriptor`.
    let features = unsafe { (*desc).features };
    if features.is_null() {
        return ClapPluginKind::Effect;
    }
    let mut idx = 0usize;
    while idx < 64 {
        // SAFETY: `features` is a NULL-terminated array of `const char*`.
        let feat_ptr = unsafe { *features.add(idx) };
        if feat_ptr.is_null() {
            break;
        }
        let s = cstr_ptr_to_string(feat_ptr);
        if s == "instrument" || s == "synthesizer" || s == "sampler" || s == "drum-machine" {
            return ClapPluginKind::Instrument;
        }
        idx += 1;
    }
    ClapPluginKind::Effect
}

// ============================================================================
// DynClapPlugin — Real `SysDynLib` CLAP 1.2 Plugin Host Instance
// ============================================================================

/// Live dynamic CLAP 1.2 plugin hosted via `sp16_hal_sys::SysDynLib` (`dlopen`/`dlsym("clap_entry")`).
///
/// Implements [`ClapProcessor`] so it drops seamlessly into [`crate::clap::ClapSlotRuntime`]
/// with `KeepDenormalMode`, NaN scrubbing, overrun/timeout/5-NaN quarantine, and
/// `ManuallyDrop` immortality in `ClapQuarantineLedger`.
pub struct DynClapPlugin {
    descriptor: ClapDescriptorInfo,
    path: PathBuf,
    footprint_bytes: usize,
    // Pinned heap allocations so C pointers handed to the plugin never move.
    // Boxed inside `Option` so `Drop` can intentionally leak them via `take()` +
    // `core::mem::forget` when the DSO is quarantined.
    host_flags: Option<Box<HostCallbackFlags>>,
    _host: Option<Box<ClapHost>>,
    plugin: *const ClapPlugin,
    ext_params: *const ClapPluginParams,
    ext_state: *const ClapPluginState,
    ext_remote: *const ClapPluginRemoteControls,
    ext_tail: *const ClapPluginTail,
    ext_latency: *const ClapPluginLatency,
    ext_gui: *const ClapPluginGui,
    mapped_knobs: [MappedKnobParam; 6],
    in_queue: Box<RtClapEventQueue>,
    transport: ClapEventTransport,
    steady_time: i64,
    in_buf_l: [f32; BLOCK_FRAMES],
    in_buf_r: [f32; BLOCK_FRAMES],
    processing_started: bool,
    activated: bool,
    last_process_status: i32,
    cached_tail_samples: u32,
    tail_remaining_samples: u32,
    // Kept last so Rust destroys `plugin` BEFORE `_dso` decrements refcount / calls `entry.deinit()` + `dlclose()`.
    dso: DsoHandle,
}

// SAFETY: `DynClapPlugin` has unique ownership of the plugin instance and is exclusively
// moved to the audio thread before RT processing begins (per CLAP threading contract).
unsafe impl Send for DynClapPlugin {}

impl DynClapPlugin {
    /// Load and activate a `.clap` binary with strict `armhf` ELF32 preflight (`TM-V3-09`).
    pub fn open_armhf_verified(path: &Path, plugin_index: u32) -> Result<Self, ClapLoadError> {
        Self::open_internal(path, plugin_index, true)
    }

    /// Load and activate a `.clap` binary using host-appropriate preflight:
    /// enforces strict `armhf` ELF32 preflight on ARM targets and permits native host
    /// `.clap` shared objects on x86_64/aarch64 dev/CI hosts.
    pub fn open(path: &Path, plugin_index: u32) -> Result<Self, ClapLoadError> {
        let require_armhf = cfg!(target_arch = "arm");
        Self::open_internal(path, plugin_index, require_armhf)
    }

    fn open_internal(
        path: &Path,
        plugin_index: u32,
        require_armhf_preflight: bool,
    ) -> Result<Self, ClapLoadError> {
        let dso = DsoHandle::acquire(path, require_armhf_preflight)?;
        Self::open_with_dso(dso, path, plugin_index)
    }

    fn open_with_dso(
        dso: DsoHandle,
        path: &Path,
        plugin_index: u32,
    ) -> Result<Self, ClapLoadError> {
        let entry = dso.entry();
        let footprint_bytes = dso.footprint_bytes();

        // Query `clap.plugin-factory`.
        let factory_ptr = {
            let _keep = KeepDenormalMode::enter();
            // SAFETY: `entry` is initialized by `DsoHandle::acquire` and ID is NUL-terminated.
            match unsafe { (*entry).get_factory } {
                Some(get_factory_fn) => unsafe {
                    get_factory_fn(CLAP_PLUGIN_FACTORY_ID.as_ptr() as *const c_char)
                        as *const ClapPluginFactory
                },
                None => ptr::null(),
            }
        };
        if factory_ptr.is_null() {
            return Err(ClapLoadError::MissingPluginFactory);
        }

        // Enumerate plugins and fetch target descriptor.
        let count = {
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*factory_ptr).get_plugin_count } {
                Some(count_fn) => unsafe { count_fn(factory_ptr) },
                None => 0,
            }
        };
        if plugin_index >= count {
            return Err(ClapLoadError::PluginIndexOutOfRange {
                index: plugin_index,
                count,
            });
        }

        let desc_ptr = {
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*factory_ptr).get_plugin_descriptor } {
                Some(desc_fn) => unsafe { desc_fn(factory_ptr, plugin_index) },
                None => ptr::null(),
            }
        };
        if desc_ptr.is_null() || unsafe { (*desc_ptr).id.is_null() } {
            return Err(ClapLoadError::NullDescriptor);
        }

        let desc_id_ptr = unsafe { (*desc_ptr).id };
        let desc_id = cstr_ptr_to_string(desc_id_ptr);
        let desc_name = cstr_ptr_to_string(unsafe { (*desc_ptr).name });
        let desc_vendor = cstr_ptr_to_string(unsafe { (*desc_ptr).vendor });
        let desc_version = cstr_ptr_to_string(unsafe { (*desc_ptr).version });
        let desc_description = cstr_ptr_to_string(unsafe { (*desc_ptr).description });
        let kind = classify_descriptor_kind(desc_ptr);

        // Build pinned ClapHost struct.
        let mut host_flags = Box::new(HostCallbackFlags::new());
        let host = Box::new(ClapHost {
            clap_version: CLAP_VERSION_INIT,
            host_data: (&mut *host_flags) as *mut HostCallbackFlags as *mut c_void,
            name: HOST_NAME_CSTR.as_ptr() as *const c_char,
            vendor: HOST_VENDOR_CSTR.as_ptr() as *const c_char,
            url: HOST_URL_CSTR.as_ptr() as *const c_char,
            version: HOST_VERSION_CSTR.as_ptr() as *const c_char,
            get_extension: Some(host_get_extension),
            request_restart: Some(host_request_restart),
            request_process: Some(host_request_process),
            request_callback: Some(host_request_callback),
        });

        let plugin_ptr = {
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*factory_ptr).create_plugin } {
                Some(create_fn) => unsafe { create_fn(factory_ptr, &*host, desc_id_ptr) },
                None => ptr::null(),
            }
        };
        if plugin_ptr.is_null() {
            return Err(ClapLoadError::CreatePluginFailed);
        }

        let destroy_plugin_on_err = |plugin_p: *const ClapPlugin, activated: bool| {
            let _keep = KeepDenormalMode::enter();
            if activated {
                if let Some(deact_fn) = unsafe { (*plugin_p).deactivate } {
                    unsafe { deact_fn(plugin_p) };
                }
            }
            if let Some(destroy_fn) = unsafe { (*plugin_p).destroy } {
                unsafe { destroy_fn(plugin_p) };
            }
        };

        // `plugin.init()`
        let p_init_ok = {
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*plugin_ptr).init } {
                Some(f) => unsafe { f(plugin_ptr) },
                None => false,
            }
        };
        if !p_init_ok {
            destroy_plugin_on_err(plugin_ptr, false);
            return Err(ClapLoadError::PluginInitFailed);
        }

        // Query extensions (`params`, `state`, `remote-controls`, `tail`, `latency`, `gui`).
        let query_ext = |ext_id: &[u8]| -> *const c_void {
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*plugin_ptr).get_extension } {
                Some(f) => unsafe { f(plugin_ptr, ext_id.as_ptr() as *const c_char) },
                None => ptr::null(),
            }
        };
        let ext_params = query_ext(CLAP_EXT_PARAMS) as *const ClapPluginParams;
        let ext_state = query_ext(CLAP_EXT_STATE) as *const ClapPluginState;
        let mut ext_remote = query_ext(CLAP_EXT_REMOTE_CONTROLS) as *const ClapPluginRemoteControls;
        if ext_remote.is_null() {
            ext_remote =
                query_ext(CLAP_EXT_REMOTE_CONTROLS_DRAFT) as *const ClapPluginRemoteControls;
        }
        let ext_tail = query_ext(CLAP_EXT_TAIL) as *const ClapPluginTail;
        let ext_latency = query_ext(CLAP_EXT_LATENCY) as *const ClapPluginLatency;
        let ext_gui = query_ext(CLAP_EXT_GUI) as *const ClapPluginGui;

        // Collect all parameter infos off-RT and extract K1..K6 remote-control pages.
        let mut all_params: Vec<ClapParamInfo> = Vec::new();
        if !ext_params.is_null() {
            let pcount = match unsafe { (*ext_params).count } {
                Some(f) => unsafe { f(plugin_ptr) },
                None => 0,
            };
            if let Some(get_info) = unsafe { (*ext_params).get_info } {
                for i in 0..pcount.min(4096) {
                    let mut info = ClapParamInfo::zeroed();
                    if unsafe { get_info(plugin_ptr, i, &mut info) } {
                        all_params.push(info);
                    }
                }
            }
        }

        let mut remote_pages: Vec<ClapRemotePageInfo> = Vec::new();
        if !ext_remote.is_null() {
            let page_count = match unsafe { (*ext_remote).count } {
                Some(f) => unsafe { f(plugin_ptr) },
                None => 0,
            };
            if let Some(get_page) = unsafe { (*ext_remote).get } {
                for p in 0..page_count.min(32) {
                    let mut raw_page = ClapRemoteControlsPage::zeroed();
                    if unsafe { get_page(plugin_ptr, p, &mut raw_page) } {
                        let mut param_ids = [CLAP_INVALID_ID; 6];
                        let mut param_names = core::array::from_fn(|_| String::new());
                        for k in 0..6 {
                            let pid = raw_page.param_ids[k];
                            param_ids[k] = pid;
                            if pid != CLAP_INVALID_ID {
                                if let Some(found) = all_params.iter().find(|pi| pi.id == pid) {
                                    param_names[k] = cchar_array_to_string(&found.name);
                                }
                            }
                        }
                        remote_pages.push(ClapRemotePageInfo {
                            page_id: raw_page.page_id,
                            section_name: cchar_array_to_string(&raw_page.section_name),
                            page_name: cchar_array_to_string(&raw_page.page_name),
                            param_ids,
                            param_names,
                        });
                    }
                }
            }
        }

        // Bind K1..K6 from remote-controls page 0, falling back to first 6 params.
        let mut mapped_knobs = [MappedKnobParam::EMPTY; 6];
        if let Some(page0) = remote_pages.first() {
            for k in 0..6 {
                let pid = page0.param_ids[k];
                if pid != CLAP_INVALID_ID {
                    if let Some(pi) = all_params.iter().find(|p| p.id == pid) {
                        mapped_knobs[k] = MappedKnobParam {
                            param_id: pi.id,
                            cookie: pi.cookie,
                            min_value: pi.min_value,
                            max_value: pi.max_value,
                            last_norm: -1.0,
                            valid: true,
                        };
                    }
                }
            }
        } else {
            for (k, pi) in all_params.iter().take(6).enumerate() {
                mapped_knobs[k] = MappedKnobParam {
                    param_id: pi.id,
                    cookie: pi.cookie,
                    min_value: pi.min_value,
                    max_value: pi.max_value,
                    last_norm: -1.0,
                    valid: true,
                };
            }
        }

        // `plugin.activate(44100.0, 64, 64)`
        let act_ok = {
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*plugin_ptr).activate } {
                Some(f) => unsafe {
                    f(
                        plugin_ptr,
                        SAMPLE_RATE_F64,
                        BLOCK_FRAMES as u32,
                        BLOCK_FRAMES as u32,
                    )
                },
                None => false,
            }
        };
        if !act_ok {
            destroy_plugin_on_err(plugin_ptr, false);
            return Err(ClapLoadError::PluginActivateFailed);
        }

        // `plugin.start_processing()`
        let start_ok = {
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*plugin_ptr).start_processing } {
                Some(f) => unsafe { f(plugin_ptr) },
                None => true,
            }
        };
        if !start_ok {
            destroy_plugin_on_err(plugin_ptr, true);
            return Err(ClapLoadError::StartProcessingFailed);
        }

        let cached_tail_samples = if ext_tail.is_null() {
            0
        } else {
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*ext_tail).get } {
                Some(f) => unsafe { f(plugin_ptr) },
                None => 0,
            }
        };

        let descriptor = ClapDescriptorInfo {
            id: desc_id,
            name: desc_name,
            vendor: desc_vendor,
            version: desc_version,
            description: desc_description,
            kind,
            param_count: all_params.len() as u32,
            has_gui: !ext_gui.is_null(),
            remote_pages,
        };

        Ok(Self {
            descriptor,
            path: path.to_path_buf(),
            footprint_bytes,
            host_flags: Some(host_flags),
            _host: Some(host),
            plugin: plugin_ptr,
            ext_params,
            ext_state,
            ext_remote,
            ext_tail,
            ext_latency,
            ext_gui,
            mapped_knobs,
            in_queue: Box::new(RtClapEventQueue::new()),
            transport: ClapEventTransport::default_120bpm(),
            steady_time: 0,
            in_buf_l: [0.0; BLOCK_FRAMES],
            in_buf_r: [0.0; BLOCK_FRAMES],
            processing_started: true,
            activated: true,
            last_process_status: CLAP_PROCESS_CONTINUE,
            cached_tail_samples,
            tail_remaining_samples: 0,
            dso,
        })
    }

    #[inline]
    pub fn descriptor(&self) -> &ClapDescriptorInfo {
        &self.descriptor
    }

    #[inline]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[inline]
    pub const fn footprint_bytes(&self) -> usize {
        self.footprint_bytes
    }

    #[inline]
    pub fn remote_controls_pages(&self) -> &[ClapRemotePageInfo] {
        &self.descriptor.remote_pages
    }

    #[inline]
    pub fn has_gui(&self) -> bool {
        !self.ext_gui.is_null()
    }

    #[inline]
    pub const fn last_process_status(&self) -> i32 {
        self.last_process_status
    }

    #[inline]
    pub fn has_remote_controls_ext(&self) -> bool {
        !self.ext_remote.is_null()
    }

    #[inline]
    pub fn host_log_count(&self) -> u32 {
        self.host_flags
            .as_ref()
            .map_or(0, |flags| flags.log_count.load(Ordering::Acquire))
    }

    #[inline]
    pub fn host_state_dirty(&self) -> bool {
        self.host_flags
            .as_ref()
            .is_some_and(|flags| flags.state_dirty.load(Ordering::Acquire))
    }

    /// Update transport tempo and playing state for subsequent `process()` calls (zero RT alloc).
    #[inline]
    pub fn set_transport(&mut self, tempo_bpm: f64, is_playing: bool) {
        let beats = (self.transport.song_pos_beats as f64) / CLAP_BEATTIME_FACTOR;
        self.set_transport_full(tempo_bpm, is_playing, beats);
    }

    /// Update live host transport (`tempo_bpm`, `is_playing`, `song_pos_beats` in quarter-note beats,
    /// bar number, and bar start) with zero RT allocations.
    #[inline]
    pub fn set_transport_full(&mut self, tempo_bpm: f64, is_playing: bool, song_pos_beats: f64) {
        let bpm = if tempo_bpm.is_finite() {
            tempo_bpm.clamp(20.0, 300.0)
        } else {
            120.0
        };
        let beats = if song_pos_beats.is_finite() && song_pos_beats >= 0.0 {
            song_pos_beats
        } else {
            0.0
        };
        let beats_fp = (beats * CLAP_BEATTIME_FACTOR).clamp(0.0, (i64::MAX / 2) as f64) as i64;
        let bar_num = (beats / 4.0).floor() as i32;
        let bar_start_fp = ((f64::from(bar_num) * 4.0) * CLAP_BEATTIME_FACTOR)
            .clamp(0.0, (i64::MAX / 2) as f64) as i64;
        let secs = (beats * 60.0) / bpm;
        let secs_fp = (secs * CLAP_BEATTIME_FACTOR).clamp(0.0, (i64::MAX / 2) as f64) as i64;

        self.transport.tempo = bpm;
        self.transport.song_pos_beats = beats_fp;
        self.transport.song_pos_seconds = secs_fp;
        self.transport.bar_number = bar_num;
        self.transport.bar_start = bar_start_fp;
        self.transport.flags = CLAP_TRANSPORT_HAS_TEMPO
            | CLAP_TRANSPORT_HAS_BEATS_TIMELINE
            | CLAP_TRANSPORT_HAS_TIME_SIGNATURE;
        if is_playing {
            self.transport.flags |= CLAP_TRANSPORT_IS_PLAYING;
        }
    }

    /// Pump pending main-thread callbacks requested by the plugin (`host->request_callback()` ->
    /// `plugin->on_main_thread()`, plus refreshing cached tail/latency if changed).
    ///
    /// Strictly invoke from the main/UI thread (off-RT)! Returns `true` if `on_main_thread` ran.
    pub fn pump_main_thread_callbacks(&mut self) -> bool {
        let mut ran = false;
        if self
            .host_flags
            .as_ref()
            .is_some_and(|flags| flags.callback_requested.swap(false, Ordering::AcqRel))
            && !self.plugin.is_null()
        {
            let _keep = KeepDenormalMode::enter();
            if let Some(on_main) = unsafe { (*self.plugin).on_main_thread } {
                unsafe { on_main(self.plugin) };
                ran = true;
            }
        }
        if self
            .host_flags
            .as_ref()
            .is_some_and(|flags| flags.tail_changed.swap(false, Ordering::AcqRel))
        {
            self.cached_tail_samples = self.tail_samples();
        }
        if self
            .host_flags
            .as_ref()
            .is_some_and(|flags| flags.params_flush_requested.swap(false, Ordering::AcqRel))
            && !self.processing_started
            && !self.ext_params.is_null()
        {
            if let Some(flush_fn) = unsafe { (*self.ext_params).flush } {
                self.in_queue.finalize_pointers();
                let in_events = ClapInputEvents {
                    ctx: (&mut *self.in_queue) as *mut RtClapEventQueue as *mut c_void,
                    size: Some(in_events_size),
                    get: Some(in_events_get),
                };
                let out_events = ClapOutputEvents {
                    ctx: ptr::null_mut(),
                    try_push: Some(out_events_try_push),
                };
                let _keep = KeepDenormalMode::enter();
                unsafe { flush_fn(self.plugin, &in_events, &out_events) };
                self.in_queue.clear();
            }
        }
        ran
    }

    /// Query reported plugin latency in samples via `clap.latency`.
    pub fn latency_samples(&self) -> u32 {
        if self.ext_latency.is_null() {
            return 0;
        }
        let _keep = KeepDenormalMode::enter();
        match unsafe { (*self.ext_latency).get } {
            Some(f) => unsafe { f(self.plugin) },
            None => 0,
        }
    }

    /// Query reported plugin tail length in samples via `clap.tail`.
    pub fn tail_samples(&self) -> u32 {
        if self.ext_tail.is_null() {
            return 0;
        }
        let _keep = KeepDenormalMode::enter();
        match unsafe { (*self.ext_tail).get } {
            Some(f) => unsafe { f(self.plugin) },
            None => 0,
        }
    }

    /// Read a parameter value directly from `clap.params::get_value`.
    pub fn read_param_value(&self, param_id: u32) -> Option<f64> {
        if self.ext_params.is_null() {
            return None;
        }
        let get_val = unsafe { (*self.ext_params).get_value }?;
        let mut out = 0.0f64;
        let _keep = KeepDenormalMode::enter();
        if unsafe { get_val(self.plugin, param_id, &mut out) } && out.is_finite() {
            Some(out)
        } else {
            None
        }
    }

    /// Queue a direct parameter value write for the next `process()` block (zero RT alloc).
    pub fn write_param_value(&mut self, param_id: u32, value: f64) {
        if !value.is_finite() {
            return;
        }
        let cookie = self
            .mapped_knobs
            .iter()
            .find(|k| k.valid && k.param_id == param_id)
            .map_or(ptr::null_mut(), |k| k.cookie);
        self.in_queue.push_param(param_id, cookie, value);
    }

    /// Return the parameter ID mapped to `K1..K6` (`knob_idx` in `0..6`).
    #[inline]
    pub fn mapped_knob_param_id(&self, knob_idx: usize) -> Option<u32> {
        let m = self.mapped_knobs.get(knob_idx)?;
        if m.valid {
            Some(m.param_id)
        } else {
            None
        }
    }
}

impl ClapProcessor for DynClapPlugin {
    fn plugin_id(&self) -> &str {
        &self.descriptor.id
    }

    fn kind(&self) -> ClapPluginKind {
        self.descriptor.kind
    }

    fn set_transport(&mut self, tempo_bpm: f64, is_playing: bool, song_pos_beats: f64) {
        self.set_transport_full(tempo_bpm, is_playing, song_pos_beats);
    }

    fn pump_main_thread_callbacks(&mut self) -> bool {
        DynClapPlugin::pump_main_thread_callbacks(self)
    }

    fn has_active_tail(&self) -> bool {
        if self.last_process_status == CLAP_PROCESS_SLEEP {
            return false;
        }
        self.last_process_status == CLAP_PROCESS_TAIL || self.tail_remaining_samples > 0
    }

    fn on_quarantined(&mut self) {
        self.dso.inner.quarantined.store(true, Ordering::Release);
    }

    fn footprint_bytes(&self) -> usize {
        DynClapPlugin::footprint_bytes(self)
    }

    fn process(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        remote_controls: &[f32; 6],
    ) {
        // Track active tail countdown from `clap.tail` / input energy (zero alloc).
        let in_pk = peak_abs(left).max(peak_abs(right));
        if in_pk >= 1.0e-5 {
            self.tail_remaining_samples = self.cached_tail_samples;
        } else {
            self.tail_remaining_samples = self
                .tail_remaining_samples
                .saturating_sub(BLOCK_FRAMES as u32);
        }

        // Queue parameter change events for any modified K1..K6 remote-control knob (0 RT allocs).
        for (k, &norm_raw) in remote_controls.iter().enumerate() {
            let mapped = &mut self.mapped_knobs[k];
            if !mapped.valid {
                continue;
            }
            let norm = scrub_f32(norm_raw).clamp(0.0, 1.0);
            if (norm - mapped.last_norm).abs() > 1e-6 {
                mapped.last_norm = norm;
                let span = mapped.max_value - mapped.min_value;
                let val = if span.is_finite() {
                    mapped.min_value + f64::from(norm) * span
                } else {
                    f64::from(norm)
                };
                self.in_queue
                    .push_param(mapped.param_id, mapped.cookie, val);
            }
        }

        self.in_queue.finalize_pointers();

        // Copy input block into separate input stereo buffer so non-in-place CLAP plugins work cleanly.
        self.in_buf_l = *left;
        self.in_buf_r = *right;

        let mut in_ptrs: [*mut f32; 2] = [self.in_buf_l.as_mut_ptr(), self.in_buf_r.as_mut_ptr()];
        let mut out_ptrs: [*mut f32; 2] = [left.as_mut_ptr(), right.as_mut_ptr()];

        let audio_in = ClapAudioBuffer {
            data32: in_ptrs.as_mut_ptr(),
            data64: ptr::null_mut(),
            channel_count: 2,
            latency: 0,
            constant_mask: 0,
        };
        let mut audio_out = ClapAudioBuffer {
            data32: out_ptrs.as_mut_ptr(),
            data64: ptr::null_mut(),
            channel_count: 2,
            latency: 0,
            constant_mask: 0,
        };

        let in_events = ClapInputEvents {
            ctx: (&mut *self.in_queue) as *mut RtClapEventQueue as *mut c_void,
            size: Some(in_events_size),
            get: Some(in_events_get),
        };
        let out_events = ClapOutputEvents {
            ctx: ptr::null_mut(),
            try_push: Some(out_events_try_push),
        };

        let proc_arg = ClapProcess {
            steady_time: self.steady_time,
            frames_count: BLOCK_FRAMES as u32,
            transport: &self.transport,
            audio_inputs: &audio_in,
            audio_outputs: &mut audio_out,
            audio_inputs_count: 1,
            audio_outputs_count: 1,
            in_events: &in_events,
            out_events: &out_events,
        };

        let status = {
            let _audio_thread = AudioThreadScopeGuard::enter();
            let _keep = KeepDenormalMode::enter();
            match unsafe { (*self.plugin).process } {
                Some(process_fn) => unsafe { process_fn(self.plugin, &proc_arg) },
                None => CLAP_PROCESS_ERROR,
            }
        };

        self.last_process_status = status;
        self.steady_time = self.steady_time.saturating_add(BLOCK_FRAMES as i64);
        self.in_queue.clear();

        if status == CLAP_PROCESS_ERROR {
            *left = self.in_buf_l;
            *right = self.in_buf_r;
        }
        // NOTE: Do NOT call `scrub_stereo_block` here! `ClapSlotRuntime::process_block_internal()`
        // inspects the raw output immediately after return to count NaN/Inf fault events (`5` ->
        // quarantine) and scrubs the buffer cleanly before audio exits the slot!
    }

    fn note_on(&mut self, note: u8, velocity: f32) {
        self.in_queue.push_note(
            CLAP_EVENT_NOTE_ON,
            note,
            f64::from(scrub_f32(velocity).clamp(0.0, 1.0)),
            0,
        );
    }

    fn note_off(&mut self, note: u8) {
        self.in_queue.push_note(CLAP_EVENT_NOTE_OFF, note, 0.0, 0);
    }

    fn reset(&mut self) {
        self.in_queue.clear();
        self.tail_remaining_samples = 0;
        let _keep = KeepDenormalMode::enter();
        if let Some(reset_fn) = unsafe { (*self.plugin).reset } {
            unsafe { reset_fn(self.plugin) };
        }
    }

    fn save_state(&self, out: &mut Vec<u8>) {
        if self.ext_state.is_null() {
            return;
        }
        let Some(save_fn) = (unsafe { (*self.ext_state).save }) else {
            return;
        };
        let mut ctx = VecOStreamCtx { out };
        let stream = ClapOStream {
            ctx: (&mut ctx) as *mut VecOStreamCtx<'_> as *mut c_void,
            write: Some(ostream_write),
        };
        let _keep = KeepDenormalMode::enter();
        let _ = unsafe { save_fn(self.plugin, &stream) };
    }

    fn load_state(&mut self, bytes: &[u8]) -> bool {
        if self.ext_state.is_null() {
            return true;
        }
        let Some(load_fn) = (unsafe { (*self.ext_state).load }) else {
            return true;
        };
        let mut ctx = SliceIStreamCtx {
            data: bytes,
            offset: 0,
        };
        let stream = ClapIStream {
            ctx: (&mut ctx) as *mut SliceIStreamCtx<'_> as *mut c_void,
            read: Some(istream_read),
        };
        let _keep = KeepDenormalMode::enter();
        unsafe { load_fn(self.plugin, &stream) }
    }
}

#[inline]
fn forget_boxed_slot<T>(slot: &mut Option<Box<T>>) {
    if let Some(boxed) = slot.take() {
        core::mem::forget(boxed);
    }
}

impl Drop for DynClapPlugin {
    fn drop(&mut self) {
        let _keep = KeepDenormalMode::enter();
        if self.dso.inner.quarantined.load(Ordering::Acquire) {
            // Never call any C teardown pointers (`stop_processing`, `deactivate`,
            // `destroy`) on a faulted/quarantined plugin instance: it may hang or
            // crash Core 0, and the DSO is permanently pinned (`TM-V3-09`).
            // Intentionally leak the pinned `ClapHost` + `HostCallbackFlags` heap
            // allocations so the still-pinned C plugin never holds a dangling
            // `ClapHost*` pointer (eliminates UAF).
            self.processing_started = false;
            self.activated = false;
            self.plugin = ptr::null();
            forget_boxed_slot(&mut self._host);
            forget_boxed_slot(&mut self.host_flags);
        } else if !self.plugin.is_null() {
            if self.processing_started {
                if let Some(f) = unsafe { (*self.plugin).stop_processing } {
                    unsafe { f(self.plugin) };
                }
                self.processing_started = false;
            }
            if self.activated {
                if let Some(f) = unsafe { (*self.plugin).deactivate } {
                    unsafe { f(self.plugin) };
                }
                self.activated = false;
            }
            if let Some(f) = unsafe { (*self.plugin).destroy } {
                unsafe { f(self.plugin) };
            }
            self.plugin = ptr::null();
        }
        // `dso` drops last, calling `entry.deinit()` + `dlclose()` strictly if refcount == 0
        // and no instance from this DSO was ever quarantined!
    }
}

// ============================================================================
// Recursive `.clap` Directory Scanner & Out-of-Process Crash-Isolated Probe
// ============================================================================

/// Discovered `.clap` file entry from [`scan_clap_directory`].
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ScannedClapBinary {
    pub path: PathBuf,
    pub file_size: u64,
}

/// Maximum number of `.clap` binaries returned by [`scan_clap_directory`].
pub const MAX_SCANNED_CLAP_BINARIES: usize = 512;

/// Recursively scan `root` for `.clap` shared library binaries (bounded depth `<= 8`,
/// symlink-safe, capped at [`MAX_SCANNED_CLAP_BINARIES`]).
pub fn scan_clap_directory(root: &Path) -> Vec<ScannedClapBinary> {
    let mut found = Vec::new();
    scan_clap_dir_recursive(root, 0, &mut found);
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

fn scan_clap_dir_recursive(dir: &Path, depth: u8, out: &mut Vec<ScannedClapBinary>) {
    if depth > 8 || out.len() >= MAX_SCANNED_CLAP_BINARIES {
        return;
    }
    let Ok(dir_meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SCANNED_CLAP_BINARIES {
            break;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            scan_clap_dir_recursive(&path, depth + 1, out);
        } else if ft.is_file() {
            let is_clap = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("clap"));
            if is_clap {
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                    continue;
                }
                out.push(ScannedClapBinary {
                    path,
                    file_size: meta.len(),
                });
            }
        }
    }
}

/// Outcome of out-of-process crash-isolated CLAP probing ([`probe_clap_out_of_process`]).
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum ClapProbeOutcome {
    Ok(Vec<ClapDescriptorInfo>),
    TimedOut { timeout_ms: u64 },
    CrashedSignal { signal: i32 },
    FailedExit { code: i32, stderr: String },
    SpawnError(String),
}

impl ClapProbeOutcome {
    #[inline]
    pub fn quarantine_reason(&self) -> Option<ClapQuarantineReason> {
        match self {
            Self::Ok(_) => None,
            Self::TimedOut { timeout_ms } => Some(ClapQuarantineReason::SingleBlockTimeout {
                elapsed_us: timeout_ms.saturating_mul(1_000),
            }),
            Self::CrashedSignal { .. } | Self::FailedExit { .. } | Self::SpawnError(_) => {
                Some(ClapQuarantineReason::ProbeCrash)
            }
        }
    }
}

fn drain_pipe_capped<R: Read>(mut reader: R, cap: usize) -> Vec<u8> {
    let mut captured = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                let rem = cap.saturating_sub(captured.len());
                if rem > 0 {
                    captured.extend_from_slice(&chunk[..n.min(rem)]);
                }
            }
            Err(_) => break,
        }
    }
    captured
}

/// Probe a `.clap` binary in a dedicated child process (`current_exe --clap-probe <path>`)
/// so any `SIGSEGV`/`SIGABRT`/`SIGILL`/hang inside foreign plugin code is isolated from
/// the live audio workstation (`TM-V3-09`).
pub fn probe_clap_out_of_process(path: &Path, timeout_ms: u64) -> ClapProbeOutcome {
    let Ok(exe) = std::env::current_exe() else {
        return ClapProbeOutcome::SpawnError("unable to resolve current_exe".to_owned());
    };
    probe_clap_with_binary(&exe, path, timeout_ms)
}

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

fn spawn_capped_drain<R: Read + Send + 'static>(
    reader: R,
    cap: usize,
) -> (
    std::sync::mpsc::Receiver<Vec<u8>>,
    std::thread::JoinHandle<()>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        let bytes = drain_pipe_capped(reader, cap);
        let _ = tx.send(bytes);
    });
    (rx, handle)
}

fn collect_bounded_pipe(
    receiver: Option<std::sync::mpsc::Receiver<Vec<u8>>>,
    handle: Option<std::thread::JoinHandle<()>>,
    wait: Duration,
) -> Vec<u8> {
    let Some(rx) = receiver else {
        return Vec::new();
    };
    match rx.recv_timeout(wait) {
        Ok(bytes) => {
            if let Some(h) = handle {
                let _ = h.join();
            }
            bytes
        }
        Err(_) => {
            // Never block joining a reader thread if a detached grandchild still holds the pipe.
            drop(handle);
            Vec::new()
        }
    }
}

fn kill_probe_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pgid = child.id() as i32;
        if pgid > 0 {
            // SAFETY: `child` was spawned with `process_group(0)`, so `-pgid` targets only
            // the probe child and any grandchildren it spawned.
            unsafe {
                let _ = kill(-pgid, 9);
            }
        }
    }
    let _ = child.kill();
    let deadline = Instant::now() + Duration::from_millis(250);
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

/// Probe a `.clap` binary using an explicit probe helper executable (`exe --clap-probe <path>`).
///
/// Continuously drains both `stdout` and `stderr` pipes on dedicated bounded reader threads
/// BEFORE waiting on child exit so noisy plugins emitting `> 64 KiB` never deadlock on a full
/// kernel pipe buffer! On Unix the probe runs in its own process group; timeout kills the whole
/// group and pipe joins are bounded so a lingering grandchild can never hang the caller.
pub fn probe_clap_with_binary(exe: &Path, path: &Path, timeout_ms: u64) -> ClapProbeOutcome {
    let mut cmd = Command::new(exe);
    cmd.arg("--clap-probe")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return ClapProbeOutcome::SpawnError(e.to_string()),
    };
    let pgid = child.id();

    let (stdout_rx, stdout_handle) = match child.stdout.take() {
        Some(out) => {
            let (rx, h) = spawn_capped_drain(out, MAX_PROBE_PIPE_BYTES);
            (Some(rx), Some(h))
        }
        None => (None, None),
    };
    let (stderr_rx, stderr_handle) = match child.stderr.take() {
        Some(err) => {
            let (rx, h) = spawn_capped_drain(err, MAX_PROBE_PIPE_BYTES);
            (Some(rx), Some(h))
        }
        None => (None, None),
    };

    let timeout_ms = timeout_ms.clamp(50, 60_000);
    let now = Instant::now();
    let deadline = now
        .checked_add(Duration::from_millis(timeout_ms))
        .unwrap_or(now);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_probe_process_tree(&mut child);
                    drop(stdout_rx);
                    drop(stderr_rx);
                    drop(stdout_handle);
                    drop(stderr_handle);
                    return ClapProbeOutcome::TimedOut { timeout_ms };
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                kill_probe_process_tree(&mut child);
                drop(stdout_rx);
                drop(stderr_rx);
                drop(stdout_handle);
                drop(stderr_handle);
                return ClapProbeOutcome::SpawnError(e.to_string());
            }
        }
    };

    // Reap any detached grandchildren still holding the pipe write ends after normal child exit.
    #[cfg(unix)]
    {
        let group = pgid as i32;
        if group > 0 {
            // SAFETY: targets only the dedicated probe process group created above.
            unsafe {
                let _ = kill(-group, 9);
            }
        }
    }
    let _ = (pgid,);

    let collect_wait = Duration::from_millis(300);
    let stdout_bytes = collect_bounded_pipe(stdout_rx, stdout_handle, collect_wait);
    let stderr_bytes = collect_bounded_pipe(stderr_rx, stderr_handle, collect_wait);

    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return ClapProbeOutcome::CrashedSignal { signal: sig };
        }
    }

    if !status.success() {
        return ClapProbeOutcome::FailedExit {
            code: status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
        };
    }

    let stdout = String::from_utf8_lossy(&stdout_bytes);
    ClapProbeOutcome::Ok(parse_probe_stdout(&stdout))
}

/// Probe a `.clap` binary in-process and return all discovered plugin descriptors.
///
/// Acquires the DSO strictly ONCE via the global refcounted `DsoRegistry` so multi-plugin
/// bundles execute `entry.init()` strictly once across all enumerated plugins.
pub fn probe_clap_in_process(path: &Path) -> Result<Vec<ClapDescriptorInfo>, ClapLoadError> {
    let require_armhf = cfg!(target_arch = "arm");
    let dso = DsoHandle::acquire(path, require_armhf)?;
    let entry = dso.entry();

    let factory_ptr = {
        let _keep = KeepDenormalMode::enter();
        match unsafe { (*entry).get_factory } {
            Some(get_factory_fn) => unsafe {
                get_factory_fn(CLAP_PLUGIN_FACTORY_ID.as_ptr() as *const c_char)
                    as *const ClapPluginFactory
            },
            None => ptr::null(),
        }
    };
    if factory_ptr.is_null() {
        return Err(ClapLoadError::MissingPluginFactory);
    }

    let count = {
        let _keep = KeepDenormalMode::enter();
        match unsafe { (*factory_ptr).get_plugin_count } {
            Some(count_fn) => unsafe { count_fn(factory_ptr) },
            None => 0,
        }
    };
    if count == 0 {
        return Err(ClapLoadError::PluginIndexOutOfRange { index: 0, count: 0 });
    }

    let mut results = Vec::with_capacity((count as usize).min(32));
    for idx in 0..count.min(32) {
        let plugin = DynClapPlugin::open_with_dso(dso.clone_ref(), path, idx)?;
        results.push(plugin.descriptor().clone());
    }
    Ok(results)
}

/// CLI entrypoint helper for `sp16-app` (`sp16live --clap-probe <path>`).
///
/// Loads `path` inside the isolated probe child process, prints machine-parseable
/// `CLAP_PLUGIN|id|name|vendor|version|kind|params|gui|desc` lines to stdout, and
/// returns exit code `0` on success or non-zero on error.
pub fn run_clap_probe_cli(path: &Path) -> i32 {
    match probe_clap_in_process(path) {
        Ok(descs) => {
            for d in &descs {
                let kind_str = match d.kind {
                    ClapPluginKind::Instrument => "instrument",
                    ClapPluginKind::Effect => "effect",
                };
                println!(
                    "CLAP_PLUGIN|{}|{}|{}|{}|{}|{}|{}|{}",
                    sanitize_pipe(&d.id),
                    sanitize_pipe(&d.name),
                    sanitize_pipe(&d.vendor),
                    sanitize_pipe(&d.version),
                    kind_str,
                    d.param_count,
                    u8::from(d.has_gui),
                    sanitize_pipe(&d.description),
                );
            }
            0
        }
        Err(err) => {
            eprintln!("CLAP_PROBE_ERR|{err:?}");
            2
        }
    }
}

fn sanitize_pipe(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '|' | '\n' | '\r' => ' ',
            other => other,
        })
        .collect()
}

fn parse_probe_stdout(stdout: &str) -> Vec<ClapDescriptorInfo> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let Some(rest) = line.strip_prefix("CLAP_PLUGIN|") else {
            continue;
        };
        let parts: Vec<&str> = rest.split('|').collect();
        if parts.len() < 8 {
            continue;
        }
        let kind = if parts[4] == "instrument" {
            ClapPluginKind::Instrument
        } else {
            ClapPluginKind::Effect
        };
        let param_count = parts[5].parse::<u32>().unwrap_or(0);
        let has_gui = parts[6] == "1";
        out.push(ClapDescriptorInfo {
            id: parts[0].to_owned(),
            name: parts[1].to_owned(),
            vendor: parts[2].to_owned(),
            version: parts[3].to_owned(),
            description: parts[7].to_owned(),
            kind,
            param_count,
            has_gui,
            remote_pages: Vec::new(),
        });
    }
    out
}

/// Off-RT RGBA framebuffer frame produced by a CLAP plugin GUI.
#[derive(Clone, Debug)]
pub struct ClapGuiFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub dirty: bool,
}

impl ClapGuiFrame {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgba: vec![0u8; (width as usize) * (height as usize) * 4],
            dirty: false,
        }
    }

    pub fn clear(&mut self) {
        self.rgba.fill(0);
        self.dirty = false;
    }
}

/// Off-RT helper for `clap.gui` extension query and RGBA framebuffer handoff.
pub struct ClapGuiBridge {
    pub frame: ClapGuiFrame,
    pub gui_supported: bool,
}

impl ClapGuiBridge {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            frame: ClapGuiFrame::new(width, height),
            gui_supported: false,
        }
    }

    pub fn query_gui_extension(&mut self, has_gui: bool) -> bool {
        self.gui_supported = has_gui;
        has_gui
    }

    pub fn poll_frame(&mut self) -> Option<ClapGuiFrame> {
        if self.frame.dirty {
            let f = self.frame.clone();
            self.frame.dirty = false;
            Some(f)
        } else {
            None
        }
    }

    pub fn mark_dirty(&mut self) {
        self.frame.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small_cstr(s: &str) -> CString {
        CString::new(s).unwrap_or_default()
    }

    fn descriptor_with_features(features: *const *const c_char) -> ClapPluginDescriptor {
        ClapPluginDescriptor {
            clap_version: CLAP_VERSION_INIT,
            id: ptr::null(),
            name: ptr::null(),
            vendor: ptr::null(),
            url: ptr::null(),
            manual_url: ptr::null(),
            support_url: ptr::null(),
            version: ptr::null(),
            description: ptr::null(),
            features,
        }
    }

    #[test]
    fn abi_constants_versions_and_struct_layouts() {
        assert_eq!(CLAP_VERSION_MAJOR, 1);
        assert_eq!(CLAP_VERSION_MINOR, 2);
        assert_eq!(CLAP_VERSION_REVISION, 2);
        assert_eq!(CLAP_VERSION_INIT.major, 1);
        assert!(ClapVersion {
            major: 1,
            minor: 0,
            revision: 0,
        }
        .is_compatible());
        assert!(!ClapVersion {
            major: 0,
            minor: 9,
            revision: 0,
        }
        .is_compatible());
        assert_eq!(CLAP_CORE_EVENT_SPACE_ID, 0);
        assert_eq!(CLAP_EVENT_NOTE_ON, 0);
        assert_eq!(CLAP_EVENT_NOTE_OFF, 1);
        assert_eq!(CLAP_EVENT_NOTE_CHOKE, 2);
        assert_eq!(CLAP_EVENT_PARAM_VALUE, 5);
        assert_eq!(CLAP_EVENT_PARAM_MOD, 6);
        assert_eq!(CLAP_EVENT_TRANSPORT, 9);
        assert_eq!(CLAP_EVENT_MIDI, 10);
        assert_eq!(CLAP_PROCESS_ERROR, 0);
        assert_eq!(CLAP_PROCESS_CONTINUE, 1);
        assert_eq!(CLAP_PROCESS_CONTINUE_IF_NOT_QUIET, 2);
        assert_eq!(CLAP_PROCESS_TAIL, 3);
        assert_eq!(CLAP_PROCESS_SLEEP, 4);
        assert_eq!(CLAP_INVALID_ID, u32::MAX);
        assert!(core::mem::size_of::<ClapVersion>() == 12);
        assert!(core::mem::align_of::<ClapVersion>() == 4);
        assert!(core::mem::size_of::<ClapEventHeader>() >= 12);
        assert!(core::mem::size_of::<ClapEventNote>() > core::mem::size_of::<ClapEventHeader>());
        assert!(core::mem::size_of::<ClapEventParamValue>() > 16);
        assert!(core::mem::size_of::<ClapEventTransport>() > 32);
        assert!(core::mem::size_of::<ClapParamInfo>() >= CLAP_NAME_SIZE + CLAP_PATH_SIZE);
        assert!(core::mem::size_of::<ClapAudioBuffer>() > 0);
        assert!(core::mem::size_of::<ClapProcess>() > 0);
        assert!(core::mem::size_of::<ClapHost>() > 0);
        assert!(core::mem::size_of::<ClapPlugin>() > 0);
        assert!(core::mem::size_of::<ClapPluginEntry>() > 0);
        assert!(core::mem::size_of::<ClapPluginFactory>() > 0);

        let entry = ClapPluginEntry {
            clap_version: CLAP_VERSION_INIT,
            init: None,
            deinit: None,
            get_factory: None,
        };
        assert_eq!(entry.clap_version, CLAP_VERSION_INIT);
        let factory = ClapPluginFactory {
            get_plugin_count: None,
            get_plugin_descriptor: None,
            create_plugin: None,
        };
        assert!(factory.get_plugin_count.is_none());
        let desc = descriptor_with_features(ptr::null());
        assert_eq!(desc.clap_version, CLAP_VERSION_INIT);
        let host_log = ClapHostLog {
            log: Some(host_log_fn),
        };
        assert!(host_log.log.is_some());
        let host_tc = ClapHostThreadCheck {
            is_main_thread: Some(host_is_main_thread),
            is_audio_thread: Some(host_is_audio_thread),
        };
        assert!(host_tc.is_main_thread.is_some());
        let host_params = ClapHostParams {
            rescan: Some(host_params_rescan),
            clear: Some(host_params_clear),
            request_flush: Some(host_params_request_flush),
        };
        assert!(host_params.clear.is_some());
        let host_state = ClapHostState {
            mark_dirty: Some(host_state_mark_dirty),
        };
        assert!(host_state.mark_dirty.is_some());
        let host_lat = ClapHostLatency {
            changed: Some(host_latency_changed),
        };
        assert!(host_lat.changed.is_some());
        let host_tail = ClapHostTail {
            changed: Some(host_tail_changed),
        };
        assert!(host_tail.changed.is_some());
        let host_rc = ClapHostRemoteControls {
            changed: Some(host_remote_controls_changed),
            suggest_page: Some(host_remote_controls_suggest_page),
        };
        assert!(host_rc.suggest_page.is_some());
        let plugin = ClapPlugin {
            desc: &desc,
            plugin_data: ptr::null_mut(),
            init: None,
            destroy: None,
            activate: None,
            deactivate: None,
            start_processing: None,
            stop_processing: None,
            reset: None,
            process: None,
            get_extension: None,
            on_main_thread: None,
        };
        assert!(std::ptr::eq(plugin.desc, &desc));
        let in_ev = ClapInputEvents {
            ctx: ptr::null_mut(),
            size: Some(in_events_size),
            get: Some(in_events_get),
        };
        assert!(in_ev.size.is_some());
        let out_ev = ClapOutputEvents {
            ctx: ptr::null_mut(),
            try_push: Some(out_events_try_push),
        };
        assert!(out_ev.try_push.is_some());
        let strev = ClapPluginState {
            save: None,
            load: None,
        };
        assert!(strev.save.is_none());
        let stream_io = ClapIStream {
            ctx: ptr::null_mut(),
            read: Some(istream_read),
        };
        let stream_oo = ClapOStream {
            ctx: ptr::null_mut(),
            write: Some(ostream_write),
        };
        assert!(stream_io.read.is_some());
        assert!(stream_oo.write.is_some());
        let params_ext = ClapPluginParams {
            count: None,
            get_info: None,
            get_value: None,
            value_to_text: None,
            text_to_value: None,
            flush: None,
        };
        assert!(params_ext.count.is_none());
        let remote_ext = ClapPluginRemoteControls {
            count: None,
            get: None,
        };
        assert!(remote_ext.get.is_none());
        let tail_ext = ClapPluginTail { get: None };
        let lat_ext = ClapPluginLatency { get: None };
        assert!(tail_ext.get.is_none());
        assert!(lat_ext.get.is_none());
        let gui_ext = ClapPluginGui {
            is_api_supported: None,
            get_preferred_api: None,
            create: None,
            destroy: None,
            set_scale: None,
            get_size: None,
            can_resize: None,
            get_resize_hints: None,
            adjust_size: None,
            set_size: None,
            set_parent: None,
            set_transient: None,
            suggest_title: None,
            show: None,
            hide: None,
        };
        assert!(gui_ext.show.is_none());
        let hints = ClapGuiResizeHints::default();
        assert!(!hints.can_resize_horizontally);
        assert!(!hints.preserve_aspect_ratio);
        assert_eq!(hints.aspect_ratio_width, 0);
        assert_eq!(hints.aspect_ratio_height, 0);
    }

    #[test]
    fn event_structs_and_transport_defaults() {
        let tr = ClapEventTransport::default_120bpm();
        assert_eq!(
            tr.header.size as usize,
            core::mem::size_of::<ClapEventTransport>()
        );
        assert_eq!(tr.header.space_id, CLAP_CORE_EVENT_SPACE_ID);
        assert_eq!(tr.header.event_type, CLAP_EVENT_TRANSPORT);
        assert_eq!(tr.tempo, 120.0);
        assert_eq!(tr.tsig_num, 4);
        assert_eq!(tr.tsig_denom, 4);
        assert_ne!(tr.flags & CLAP_TRANSPORT_HAS_TEMPO, 0);
        assert_ne!(tr.flags & CLAP_TRANSPORT_HAS_BEATS_TIMELINE, 0);
        assert_ne!(tr.flags & CLAP_TRANSPORT_HAS_TIME_SIGNATURE, 0);
        assert_eq!(tr.flags & CLAP_TRANSPORT_IS_PLAYING, 0);
        assert_eq!(CLAP_BEATTIME_FACTOR, (1i64 << 31) as f64);

        let hdr = ClapEventHeader {
            size: 40,
            time: 7,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            event_type: CLAP_EVENT_NOTE_ON,
            flags: 1,
        };
        let note = ClapEventNote {
            header: hdr,
            note_id: 12,
            port_index: 0,
            channel: 1,
            key: 64,
            velocity: 0.75,
        };
        assert_eq!(note.header.time, 7);
        assert_eq!(note.key, 64);
        assert_eq!(note.velocity, 0.75);
        let pv = ClapEventParamValue {
            header: ClapEventHeader {
                event_type: CLAP_EVENT_PARAM_VALUE,
                ..hdr
            },
            param_id: 99,
            cookie: ptr::null_mut(),
            note_id: -1,
            port_index: -1,
            channel: -1,
            key: -1,
            value: 0.5,
        };
        assert_eq!(pv.param_id, 99);
        assert_eq!(pv.value, 0.5);

        let info = ClapParamInfo::zeroed();
        assert_eq!(info.id, CLAP_INVALID_ID);
        assert_eq!(info.min_value, 0.0);
        assert_eq!(info.max_value, 1.0);
        assert_eq!(info.default_value, 0.0);
        assert_eq!(info.name.len(), CLAP_NAME_SIZE);
        assert_eq!(info.module.len(), CLAP_PATH_SIZE);
        let mut info2 = info;
        info2.id = 5;
        info2.min_value = -2.0;
        info2.max_value = 2.0;
        info2.default_value = 0.25;
        assert_eq!(info2.id, 5);

        let page = ClapRemoteControlsPage::zeroed();
        assert_eq!(page.page_id, 0);
        assert_eq!(page.param_ids.len(), CLAP_REMOTE_CONTROLS_COUNT);
        assert_eq!(page.param_ids[0], CLAP_INVALID_ID);
        assert!(!page.is_for_preset);

        let mut audio = ClapAudioBuffer {
            data32: ptr::null_mut(),
            data64: ptr::null_mut(),
            channel_count: 2,
            latency: 0,
            constant_mask: 0,
        };
        audio.latency = 64;
        assert_eq!(audio.channel_count, 2);
        assert_eq!(audio.latency, 64);

        let mut proc = ClapProcess {
            steady_time: 0,
            frames_count: BLOCK_FRAMES as u32,
            transport: ptr::null(),
            audio_inputs: ptr::null(),
            audio_outputs: ptr::null_mut(),
            audio_inputs_count: 0,
            audio_outputs_count: 0,
            in_events: ptr::null(),
            out_events: ptr::null(),
        };
        proc.steady_time = 128;
        assert_eq!(proc.frames_count as usize, BLOCK_FRAMES);
        assert_eq!(proc.steady_time, 128);

        let remote_page = ClapRemotePageInfo {
            page_id: 1,
            section_name: "Main".to_owned(),
            page_name: "Page 1".to_owned(),
            param_ids: [1, 2, 3, 4, 5, 6],
            param_names: core::array::from_fn(|i| format!("P{i}")),
        };
        assert_eq!(remote_page.param_ids[5], 6);
        assert_eq!(remote_page.param_names[0], "P0");
        let desc = ClapDescriptorInfo {
            id: "id".to_owned(),
            name: "name".to_owned(),
            vendor: "vendor".to_owned(),
            version: "1.0".to_owned(),
            description: "desc".to_owned(),
            kind: ClapPluginKind::Effect,
            param_count: 6,
            has_gui: true,
            remote_pages: vec![remote_page],
        };
        assert_eq!(desc.remote_pages.len(), 1);
        assert_eq!(desc, desc.clone());
        let scanned = ScannedClapBinary {
            path: PathBuf::from("/tmp/x.clap"),
            file_size: 12,
        };
        assert_eq!(scanned.file_size, 12);
        assert_eq!(scanned, scanned.clone());
    }

    #[test]
    fn rt_queue_pushes_orders_saturates_and_handles_null_lists() {
        let mut q = RtClapEventQueue::new();
        assert_eq!(q.note_count, 0);
        assert_eq!(q.param_count, 0);
        assert_eq!(q.total_count, 0);
        assert!(q.order[0].is_null());

        assert_eq!(unsafe { in_events_size(ptr::null()) }, 0);
        let null_ctx = ClapInputEvents {
            ctx: ptr::null_mut(),
            size: Some(in_events_size),
            get: Some(in_events_get),
        };
        assert_eq!(unsafe { in_events_size(&null_ctx) }, 0);
        assert!(unsafe { in_events_get(ptr::null(), 0) }.is_null());
        assert!(unsafe { in_events_get(&null_ctx, 0) }.is_null());

        q.push_note(CLAP_EVENT_NOTE_ON, 60, 1.5, 3);
        q.push_note(CLAP_EVENT_NOTE_OFF, 61, -0.5, 4);
        assert_eq!(q.note_count, 2);
        assert_eq!(q.notes[0].key, 60);
        assert_eq!(q.notes[0].velocity, 1.0);
        assert_eq!(q.notes[0].header.time, 3);
        assert_eq!(q.notes[0].header.event_type, CLAP_EVENT_NOTE_ON);
        assert_eq!(q.notes[0].note_id, -1);
        assert_eq!(q.notes[1].velocity, 0.0);
        assert_eq!(q.notes[1].header.event_type, CLAP_EVENT_NOTE_OFF);
        for i in 0..MAX_RT_NOTE_EVENTS + 5 {
            q.push_note(CLAP_EVENT_NOTE_ON, (i % 128) as u8, 0.5, i as u32);
        }
        assert_eq!(q.note_count, MAX_RT_NOTE_EVENTS);

        let cookie = &q as *const RtClapEventQueue as *mut c_void;
        q.push_param(11, cookie, 0.25);
        assert_eq!(q.param_count, 1);
        assert_eq!(q.params[0].param_id, 11);
        assert_eq!(q.params[0].cookie, cookie);
        assert_eq!(q.params[0].value, 0.25);
        assert_eq!(q.params[0].header.event_type, CLAP_EVENT_PARAM_VALUE);
        for i in 0..MAX_RT_PARAM_EVENTS + 5 {
            q.push_param(20 + i as u32, ptr::null_mut(), 0.1);
        }
        assert_eq!(q.param_count, MAX_RT_PARAM_EVENTS);

        q.finalize_pointers();
        assert_eq!(q.total_count, MAX_RT_TOTAL_EVENTS);
        let list = ClapInputEvents {
            ctx: (&mut q as *mut RtClapEventQueue) as *mut c_void,
            size: Some(in_events_size),
            get: Some(in_events_get),
        };
        assert_eq!(unsafe { in_events_size(&list) }, MAX_RT_TOTAL_EVENTS as u32);
        let first = unsafe { in_events_get(&list, 0) };
        assert!(!first.is_null());
        if !first.is_null() {
            let pv = unsafe { &*(first as *const ClapEventParamValue) };
            assert_eq!(pv.param_id, 11);
            assert_eq!(pv.value, 0.25);
        }
        let first_note = unsafe { in_events_get(&list, q.param_count as u32) };
        assert!(!first_note.is_null());
        if !first_note.is_null() {
            let note = unsafe { &*(first_note as *const ClapEventNote) };
            assert_eq!(note.key, 60);
        }
        assert!(unsafe { in_events_get(&list, MAX_RT_TOTAL_EVENTS as u32) }.is_null());
        assert!(unsafe { in_events_get(&list, u32::MAX) }.is_null());

        let out = ClapOutputEvents {
            ctx: ptr::null_mut(),
            try_push: Some(out_events_try_push),
        };
        assert!(unsafe { out_events_try_push(&out, first) });
        q.clear();
        assert_eq!(q.note_count, 0);
        assert_eq!(q.param_count, 0);
        assert_eq!(q.total_count, 0);
        assert_eq!(unsafe { in_events_size(&list) }, 0);
    }

    #[test]
    fn host_callbacks_extensions_and_thread_scope() {
        assert!(unsafe { host_flags_ptr(ptr::null()) }.is_null());
        unsafe {
            host_log_fn(ptr::null(), 1, ptr::null());
            host_params_rescan(ptr::null(), 1);
            host_params_clear(ptr::null(), 1, 1);
            host_params_request_flush(ptr::null());
            host_state_mark_dirty(ptr::null());
            host_latency_changed(ptr::null());
            host_tail_changed(ptr::null());
            host_remote_controls_changed(ptr::null());
            host_remote_controls_suggest_page(ptr::null(), 3);
            host_request_restart(ptr::null());
            host_request_process(ptr::null());
            host_request_callback(ptr::null());
        }

        let mut flags = Box::new(HostCallbackFlags::new());
        assert_eq!(
            flags.suggested_remote_page.load(Ordering::Acquire),
            CLAP_INVALID_ID
        );
        assert_eq!(flags.log_count.load(Ordering::Acquire), 0);
        let host = ClapHost {
            clap_version: CLAP_VERSION_INIT,
            host_data: (&mut *flags) as *mut HostCallbackFlags as *mut c_void,
            name: HOST_NAME_CSTR.as_ptr() as *const c_char,
            vendor: HOST_VENDOR_CSTR.as_ptr() as *const c_char,
            url: HOST_URL_CSTR.as_ptr() as *const c_char,
            version: HOST_VERSION_CSTR.as_ptr() as *const c_char,
            get_extension: Some(host_get_extension),
            request_restart: Some(host_request_restart),
            request_process: Some(host_request_process),
            request_callback: Some(host_request_callback),
        };
        assert!(!unsafe { host_flags_ptr(&host) }.is_null());
        let msg = small_cstr("hello");
        unsafe { host_log_fn(&host, 3, msg.as_ptr()) };
        assert_eq!(flags.log_count.load(Ordering::Acquire), 1);
        assert_eq!(flags.last_log_severity.load(Ordering::Acquire), 3);
        unsafe {
            host_params_rescan(&host, 0x5);
            host_params_rescan(&host, 0x2);
            host_params_clear(&host, 1, 2);
            host_params_request_flush(&host);
            host_state_mark_dirty(&host);
            host_latency_changed(&host);
            host_tail_changed(&host);
            host_remote_controls_changed(&host);
            host_remote_controls_suggest_page(&host, 7);
            host_request_restart(&host);
            host_request_process(&host);
            host_request_callback(&host);
        }
        assert_eq!(flags.params_rescan_flags.load(Ordering::Acquire), 0x7);
        assert!(flags.params_flush_requested.load(Ordering::Acquire));
        assert!(flags.state_dirty.load(Ordering::Acquire));
        assert!(flags.latency_changed.load(Ordering::Acquire));
        assert!(flags.tail_changed.load(Ordering::Acquire));
        assert!(flags.remote_controls_changed.load(Ordering::Acquire));
        assert_eq!(flags.suggested_remote_page.load(Ordering::Acquire), 7);
        assert!(flags.restart_requested.load(Ordering::Acquire));
        assert!(flags.process_requested.load(Ordering::Acquire));
        assert!(flags.callback_requested.load(Ordering::Acquire));

        assert!(unsafe { host_is_main_thread(&host) });
        assert!(!unsafe { host_is_audio_thread(&host) });
        {
            let _audio = AudioThreadScopeGuard::enter();
            assert!(!unsafe { host_is_main_thread(&host) });
            assert!(unsafe { host_is_audio_thread(&host) });
            let _nested = AudioThreadScopeGuard::enter();
            assert!(unsafe { host_is_audio_thread(&host) });
        }
        assert!(unsafe { host_is_main_thread(&host) });
        assert!(!unsafe { host_is_audio_thread(&host) });

        assert!(unsafe { host_get_extension(&host, ptr::null()) }.is_null());
        assert_eq!(
            unsafe { host_get_extension(&host, CLAP_EXT_LOG.as_ptr() as *const c_char) },
            (&HOST_EXT_LOG) as *const ClapHostLog as *const c_void
        );
        assert_eq!(
            unsafe { host_get_extension(&host, CLAP_EXT_THREAD_CHECK.as_ptr() as *const c_char) },
            (&HOST_EXT_THREAD_CHECK) as *const ClapHostThreadCheck as *const c_void
        );
        assert_eq!(
            unsafe { host_get_extension(&host, CLAP_EXT_PARAMS.as_ptr() as *const c_char) },
            (&HOST_EXT_PARAMS) as *const ClapHostParams as *const c_void
        );
        assert_eq!(
            unsafe { host_get_extension(&host, CLAP_EXT_STATE.as_ptr() as *const c_char) },
            (&HOST_EXT_STATE) as *const ClapHostState as *const c_void
        );
        assert_eq!(
            unsafe { host_get_extension(&host, CLAP_EXT_LATENCY.as_ptr() as *const c_char) },
            (&HOST_EXT_LATENCY) as *const ClapHostLatency as *const c_void
        );
        assert_eq!(
            unsafe { host_get_extension(&host, CLAP_EXT_TAIL.as_ptr() as *const c_char) },
            (&HOST_EXT_TAIL) as *const ClapHostTail as *const c_void
        );
        let rc = (&HOST_EXT_REMOTE_CONTROLS) as *const ClapHostRemoteControls as *const c_void;
        assert_eq!(
            unsafe {
                host_get_extension(&host, CLAP_EXT_REMOTE_CONTROLS.as_ptr() as *const c_char)
            },
            rc
        );
        assert_eq!(
            unsafe {
                host_get_extension(
                    &host,
                    CLAP_EXT_REMOTE_CONTROLS_DRAFT.as_ptr() as *const c_char,
                )
            },
            rc
        );
        let unknown = small_cstr("clap.unknown");
        assert!(unsafe { host_get_extension(&host, unknown.as_ptr()) }.is_null());
    }

    #[test]
    fn streams_guard_null_cap_and_roundtrip() {
        let data = [1u8, 2, 3, 4, 5];
        let mut out = Vec::new();
        let mut ctx = VecOStreamCtx { out: &mut out };
        let stream = ClapOStream {
            ctx: (&mut ctx) as *mut VecOStreamCtx<'_> as *mut c_void,
            write: Some(ostream_write),
        };
        assert_eq!(
            unsafe { ostream_write(&stream, data.as_ptr() as *const c_void, 3) },
            3
        );
        assert_eq!(out, vec![1, 2, 3]);
        assert_eq!(
            unsafe { ostream_write(ptr::null(), data.as_ptr() as *const c_void, 3) },
            -1
        );
        assert_eq!(unsafe { ostream_write(&stream, ptr::null(), 3) }, -1);
        let null_ctx = ClapOStream {
            ctx: ptr::null_mut(),
            write: Some(ostream_write),
        };
        assert_eq!(
            unsafe { ostream_write(&null_ctx, data.as_ptr() as *const c_void, 3) },
            -1
        );

        let mut full = vec![0u8; MAX_STATE_CHUNK_BYTES];
        let mut full_ctx = VecOStreamCtx { out: &mut full };
        let full_stream = ClapOStream {
            ctx: (&mut full_ctx) as *mut VecOStreamCtx<'_> as *mut c_void,
            write: Some(ostream_write),
        };
        assert_eq!(
            unsafe { ostream_write(&full_stream, data.as_ptr() as *const c_void, 1) },
            -1
        );

        let mut ictx = SliceIStreamCtx {
            data: &data,
            offset: 0,
        };
        let istream = ClapIStream {
            ctx: (&mut ictx) as *mut SliceIStreamCtx<'_> as *mut c_void,
            read: Some(istream_read),
        };
        let mut buf = [0u8; 2];
        assert_eq!(
            unsafe { istream_read(&istream, buf.as_mut_ptr() as *mut c_void, 2) },
            2
        );
        assert_eq!(buf, [1, 2]);
        let mut one = [0u8; 4];
        assert_eq!(
            unsafe { istream_read(&istream, one.as_mut_ptr() as *mut c_void, 10) },
            3
        );
        assert_eq!(&one[..3], &[3, 4, 5]);
        assert_eq!(
            unsafe { istream_read(&istream, one.as_mut_ptr() as *mut c_void, 1) },
            0
        );
        assert_eq!(
            unsafe { istream_read(ptr::null(), one.as_mut_ptr() as *mut c_void, 1) },
            -1
        );
        assert_eq!(unsafe { istream_read(&istream, ptr::null_mut(), 1) }, -1);
        let null_ictx = ClapIStream {
            ctx: ptr::null_mut(),
            read: Some(istream_read),
        };
        assert_eq!(
            unsafe { istream_read(&null_ictx, one.as_mut_ptr() as *mut c_void, 1) },
            -1
        );
    }

    #[test]
    fn cstr_helpers_and_descriptor_kind_classification() {
        assert_eq!(cstr_ptr_to_string(ptr::null()), "");
        let hello = small_cstr("hello");
        assert_eq!(cstr_ptr_to_string(hello.as_ptr()), "hello");
        let empty = small_cstr("");
        assert_eq!(cstr_ptr_to_string(empty.as_ptr()), "");

        let arr = [
            b'a' as c_char,
            b'b' as c_char,
            b'c' as c_char,
            0,
            b'x' as c_char,
        ];
        assert_eq!(cchar_array_to_string(&arr), "abc");
        let zero_arr = [0 as c_char; 4];
        assert_eq!(cchar_array_to_string(&zero_arr), "");
        let bad_utf8 = [0xFFu8 as c_char, 0 as c_char];
        assert!(!cchar_array_to_string(&bad_utf8).is_empty());

        assert_eq!(
            classify_descriptor_kind(ptr::null()),
            ClapPluginKind::Effect
        );
        let no_features = descriptor_with_features(ptr::null());
        assert_eq!(
            classify_descriptor_kind(&no_features),
            ClapPluginKind::Effect
        );
        for feature in ["instrument", "synthesizer", "sampler", "drum-machine"] {
            let feat = small_cstr(feature);
            let ptrs = [feat.as_ptr(), ptr::null()];
            let desc = descriptor_with_features(ptrs.as_ptr());
            assert_eq!(classify_descriptor_kind(&desc), ClapPluginKind::Instrument);
        }
        let fx_feat = small_cstr("effect");
        let fx_ptrs = [fx_feat.as_ptr(), ptr::null()];
        let fx_desc = descriptor_with_features(fx_ptrs.as_ptr());
        assert_eq!(classify_descriptor_kind(&fx_desc), ClapPluginKind::Effect);

        let mut many = vec![fx_feat.as_ptr(); 64];
        let late_inst = small_cstr("instrument");
        many.push(late_inst.as_ptr());
        many.push(ptr::null());
        let late_desc = descriptor_with_features(many.as_ptr());
        assert_eq!(classify_descriptor_kind(&late_desc), ClapPluginKind::Effect);
    }

    #[test]
    fn probe_stdout_parsing_sanitize_and_drain_pipe() {
        let line = "CLAP_PLUGIN|sp16.synth|SP16 Synth|labestiaroot|1.2.3|instrument|6|1|warm poly";
        let fx = "CLAP_PLUGIN|sp16.fx|SP16 FX|labestiaroot|1.0.0|effect|bad|0|clean";
        let short = "CLAP_PLUGIN|short|only";
        let total = format!("noise line\n{line}\n{fx}\n{short}\n");
        let parsed = parse_probe_stdout(&total);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "sp16.synth");
        assert_eq!(parsed[0].name, "SP16 Synth");
        assert_eq!(parsed[0].vendor, "labestiaroot");
        assert_eq!(parsed[0].version, "1.2.3");
        assert_eq!(parsed[0].kind, ClapPluginKind::Instrument);
        assert_eq!(parsed[0].param_count, 6);
        assert!(parsed[0].has_gui);
        assert_eq!(parsed[0].description, "warm poly");
        assert!(parsed[0].remote_pages.is_empty());
        assert_eq!(parsed[1].kind, ClapPluginKind::Effect);
        assert_eq!(parsed[1].param_count, 0);
        assert!(!parsed[1].has_gui);
        assert!(parse_probe_stdout("").is_empty());

        assert_eq!(sanitize_pipe("a|b\nc\rd"), "a b c d");
        assert_eq!(sanitize_pipe("clean"), "clean");

        let cursor = std::io::Cursor::new(vec![1u8, 2, 3, 4, 5, 6]);
        let capped = drain_pipe_capped(cursor, 4);
        assert_eq!(capped, vec![1, 2, 3, 4]);
        let empty: std::io::Cursor<Vec<u8>> = std::io::Cursor::new(Vec::new());
        assert!(drain_pipe_capped(empty, 16).is_empty());
        struct FailingReader;
        impl Read for FailingReader {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("fail"))
            }
        }
        assert!(drain_pipe_capped(FailingReader, 16).is_empty());
    }

    #[test]
    fn outcomes_errors_and_gui_bridge() {
        let ok = ClapProbeOutcome::Ok(Vec::new());
        assert_eq!(ok.quarantine_reason(), None);
        let timed = ClapProbeOutcome::TimedOut { timeout_ms: 12 };
        assert_eq!(
            timed.quarantine_reason(),
            Some(ClapQuarantineReason::SingleBlockTimeout { elapsed_us: 12_000 })
        );
        assert_eq!(
            ClapProbeOutcome::CrashedSignal { signal: 11 }.quarantine_reason(),
            Some(ClapQuarantineReason::ProbeCrash)
        );
        assert_eq!(
            ClapProbeOutcome::FailedExit {
                code: 2,
                stderr: "boom".to_owned(),
            }
            .quarantine_reason(),
            Some(ClapQuarantineReason::ProbeCrash)
        );
        assert_eq!(
            ClapProbeOutcome::SpawnError("nope".to_owned()).quarantine_reason(),
            Some(ClapQuarantineReason::ProbeCrash)
        );
        assert_eq!(ok, ok.clone());
        assert_eq!(
            ClapLoadError::MissingEntrySymbol,
            ClapLoadError::MissingEntrySymbol
        );
        let variants = [
            ClapLoadError::IoError("io".to_owned()),
            ClapLoadError::Preflight(ClapPreflightError::TruncatedHeader),
            ClapLoadError::DlOpenFailed(HalStatus::SysError),
            ClapLoadError::MissingEntrySymbol,
            ClapLoadError::IncompatibleVersion(ClapVersion {
                major: 0,
                minor: 1,
                revision: 0,
            }),
            ClapLoadError::EntryInitFailed,
            ClapLoadError::MissingPluginFactory,
            ClapLoadError::PluginIndexOutOfRange { index: 3, count: 1 },
            ClapLoadError::NullDescriptor,
            ClapLoadError::CreatePluginFailed,
            ClapLoadError::PluginInitFailed,
            ClapLoadError::PluginActivateFailed,
            ClapLoadError::StartProcessingFailed,
        ];
        for v in &variants {
            assert_eq!(v, v);
            assert!(!format!("{v:?}").is_empty());
        }
        let mut empty_knob = MappedKnobParam::EMPTY;
        empty_knob.valid = false;
        assert!(!empty_knob.valid);
        assert_eq!(MappedKnobParam::EMPTY.param_id, CLAP_INVALID_ID);
        assert_eq!(MappedKnobParam::EMPTY.last_norm, -1.0);

        let frame = ClapGuiFrame::new(32, 16);
        assert_eq!(frame.rgba.len(), 32 * 16 * 4);
        assert!(!frame.dirty);
        let mut bridge = ClapGuiBridge::new(32, 16);
        assert!(!bridge.gui_supported);
        assert!(bridge.poll_frame().is_none());
        assert!(bridge.query_gui_extension(true));
        assert!(bridge.gui_supported);
        assert!(!bridge.query_gui_extension(false));
        bridge.mark_dirty();
        let polled = bridge.poll_frame();
        assert!(polled.is_some());
        if let Some(f) = polled {
            assert!(f.dirty);
            assert_eq!(f.width, 32);
            assert_eq!(f.height, 16);
        }
        assert!(bridge.poll_frame().is_none());
        bridge.mark_dirty();
        bridge.frame.clear();
        assert!(!bridge.frame.dirty);
        assert_eq!(bridge.frame.rgba.len(), 32 * 16 * 4);
    }

    #[test]
    fn directory_scanner_and_registry_and_probe_processes() {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("sp16_clap_abi_test_{}_{}", std::process::id(), id));
        if fs::create_dir_all(&root).is_err() {
            return;
        }
        let nested = root.join("nested");
        let _ = fs::create_dir_all(&nested);
        let a = root.join("alpha.clap");
        let b = nested.join("Beta.CLAP");
        let c = root.join("ignore.txt");
        let _ = fs::write(&a, b"abc");
        let _ = fs::write(&b, b"12345");
        let _ = fs::write(&c, b"zzz");
        let found = scan_clap_directory(&root);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].path, a);
        assert_eq!(found[0].file_size, 3);
        assert_eq!(found[1].path, b);
        assert_eq!(found[1].file_size, 5);
        assert!(scan_clap_directory(&a).is_empty());
        let _ = fs::remove_dir_all(&root);
        assert!(scan_clap_directory(&root).is_empty());

        let missing = std::env::temp_dir().join("sp16_clap_abi_missing_never_exists.clap");
        assert_eq!(clap_dso_registry_refcount(&missing), 0);
        assert!(!clap_dso_is_quarantined(&missing));
        assert_eq!(canonical_dso_key(&missing), missing);
        assert!(matches!(
            probe_clap_in_process(&missing),
            Err(ClapLoadError::IoError(_))
        ));
        assert_eq!(run_clap_probe_cli(&missing), 2);

        let true_bin = Path::new("/bin/true");
        if true_bin.exists() {
            let outcome = probe_clap_with_binary(true_bin, &missing, 1000);
            assert!(matches!(outcome, ClapProbeOutcome::Ok(ref v) if v.is_empty()));
        }
        let false_bin = Path::new("/bin/false");
        if false_bin.exists() {
            let outcome = probe_clap_with_binary(false_bin, &missing, 1000);
            assert!(matches!(
                outcome,
                ClapProbeOutcome::FailedExit { code: 1, .. }
            ));
        }
        let absent_bin = Path::new("/definitely/not/a/sp16_probe_binary");
        let spawn_outcome = probe_clap_with_binary(absent_bin, &missing, 1000);
        assert!(matches!(
            spawn_outcome,
            ClapProbeOutcome::SpawnError(ref msg) if !msg.is_empty()
        ));

        // u64::MAX timeout must clamp to 60s and never panic in Instant::checked_add.
        if true_bin.exists() {
            let outcome = probe_clap_with_binary(true_bin, &missing, u64::MAX);
            assert!(matches!(outcome, ClapProbeOutcome::Ok(ref v) if v.is_empty()));
        }
    }

    #[test]
    fn acquire_rejects_symlink_and_oversized_binary_with_bounded_io() -> Result<(), String> {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "sp16_clap_abi_bounds_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| format!("create temp dir: {e}"))?;

        let outcome = (|| -> Result<(), String> {
            let oversized = root.join("oversized.clap");
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&oversized)
                .map_err(|e| format!("create oversized fixture: {e}"))?;
            file.set_len((CLAP_MAX_BINARY_BYTES as u64).saturating_add(1))
                .map_err(|e| format!("set_len oversized fixture: {e}"))?;
            drop(file);

            if !matches!(
                DsoHandle::acquire(&oversized, false),
                Err(ClapLoadError::IoError(_))
            ) {
                return Err("oversized binary must be rejected by DsoHandle::acquire".to_string());
            }
            if !matches!(
                probe_clap_in_process(&oversized),
                Err(ClapLoadError::IoError(_))
            ) {
                return Err(
                    "oversized binary must be rejected by probe_clap_in_process".to_string()
                );
            }

            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                let target = root.join("target.clap");
                let link = root.join("link.clap");
                fs::write(&target, b"not-an-elf").map_err(|e| format!("write target: {e}"))?;
                symlink(&target, &link).map_err(|e| format!("create symlink: {e}"))?;
                if !matches!(
                    DsoHandle::acquire(&link, false),
                    Err(ClapLoadError::IoError(_))
                ) {
                    return Err(
                        "symlink must be rejected by DsoHandle::acquire (O_NOFOLLOW)".to_string(),
                    );
                }
                if !matches!(probe_clap_in_process(&link), Err(ClapLoadError::IoError(_))) {
                    return Err(
                        "symlink must be rejected by probe_clap_in_process (O_NOFOLLOW)"
                            .to_string(),
                    );
                }
            }
            Ok(())
        })();
        let _ = fs::remove_dir_all(&root);
        outcome
    }

    #[cfg(unix)]
    fn compile_teardown_probe_clap(path: &Path, marker: &Path) -> Result<(), String> {
        let marker_escaped = marker
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let source_path = path.with_extension("c");
        let c_template = r#"
#include <stdint.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>

typedef struct { uint32_t major, minor, revision; } clap_version_t;
typedef struct clap_host clap_host_t;
typedef struct clap_plugin clap_plugin_t;
typedef struct {
    clap_version_t clap_version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
    const char *const *features;
} clap_plugin_descriptor_t;
struct clap_plugin {
    const clap_plugin_descriptor_t *desc;
    void *plugin_data;
    bool (*init)(const clap_plugin_t *);
    void (*destroy)(const clap_plugin_t *);
    bool (*activate)(const clap_plugin_t *, double, uint32_t, uint32_t);
    void (*deactivate)(const clap_plugin_t *);
    bool (*start_processing)(const clap_plugin_t *);
    void (*stop_processing)(const clap_plugin_t *);
    void (*reset)(const clap_plugin_t *);
    int32_t (*process)(const clap_plugin_t *, const void *);
    const void *(*get_extension)(const clap_plugin_t *, const char *);
    void (*on_main_thread)(const clap_plugin_t *);
};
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

static void mark_char(char c) {
    FILE *f = fopen("__SP16_MARKER_PATH__", "a");
    if (f) {
        fputc(c, f);
        fclose(f);
    }
}

static const char *s_features[] = { "effect", NULL };
static const clap_plugin_descriptor_t s_desc = {
    { 1, 2, 2 },
    "org.sp16live.test.teardown_probe",
    "SP16 Teardown Probe",
    "labestiaroot",
    "https://example.invalid", "", "", "1.0.0",
    "Teardown marker CLAP test plugin",
    s_features
};

static bool p_init(const clap_plugin_t *p) { (void)p; return true; }
static void p_destroy(const clap_plugin_t *p) { (void)p; mark_char('X'); }
static bool p_activate(const clap_plugin_t *p, double sr, uint32_t mn, uint32_t mx) {
    (void)p; (void)sr; (void)mn; (void)mx; return true;
}
static void p_deactivate(const clap_plugin_t *p) { (void)p; mark_char('D'); }
static bool p_start(const clap_plugin_t *p) { (void)p; return true; }
static void p_stop(const clap_plugin_t *p) { (void)p; mark_char('S'); }
static void p_reset(const clap_plugin_t *p) { (void)p; }
static int32_t p_process(const clap_plugin_t *p, const void *pr) { (void)p; (void)pr; return 1; }
static const void *p_get_ext(const clap_plugin_t *p, const char *id) {
    (void)p; (void)id; return NULL;
}
static void p_main(const clap_plugin_t *p) { (void)p; }

static uint32_t f_count(const void *f) { (void)f; return 1; }
static const clap_plugin_descriptor_t *f_desc(const void *f, uint32_t idx) {
    (void)f; return idx == 0 ? &s_desc : NULL;
}
static const clap_plugin_t *f_create(const void *f, const clap_host_t *h, const char *id) {
    (void)f; (void)h;
    if (strcmp(id, s_desc.id) != 0) return NULL;
    clap_plugin_t *pl = (clap_plugin_t *)calloc(1, sizeof(clap_plugin_t));
    if (!pl) return NULL;
    pl->desc = &s_desc;
    pl->plugin_data = NULL;
    pl->init = p_init;
    pl->destroy = p_destroy;
    pl->activate = p_activate;
    pl->deactivate = p_deactivate;
    pl->start_processing = p_start;
    pl->stop_processing = p_stop;
    pl->reset = p_reset;
    pl->process = p_process;
    pl->get_extension = p_get_ext;
    pl->on_main_thread = p_main;
    return pl;
}
static const clap_plugin_factory_t s_factory = { f_count, f_desc, f_create };
static bool e_init(const char *path) { (void)path; return true; }
static void e_deinit(void) {}
static const void *e_get_factory(const char *id) {
    return strcmp(id, "clap.plugin-factory") == 0 ? &s_factory : NULL;
}

__attribute__((visibility("default")))
const clap_plugin_entry_t clap_entry = { { 1, 2, 2 }, e_init, e_deinit, e_get_factory };
"#;
        let c_code = c_template.replace("__SP16_MARKER_PATH__", &marker_escaped);
        fs::write(&source_path, c_code).map_err(|e| format!("write C source: {e}"))?;
        let status = Command::new("cc")
            .args(["-shared", "-fPIC", "-O2", "-o"])
            .arg(path)
            .arg(&source_path)
            .status()
            .map_err(|e| format!("spawn cc: {e}"))?;
        if !status.success() {
            return Err(format!("cc failed to compile fixture: {status:?}"));
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn dyn_clap_plugin_drop_skips_teardown_when_quarantined_and_calls_when_healthy(
    ) -> Result<(), String> {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "sp16_clap_abi_teardown_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| format!("create temp dir: {e}"))?;

        let outcome = (|| -> Result<(), String> {
            let quarantined_clap = root.join("quarantined.clap");
            let quarantined_marker = root.join("quarantined.marker");
            compile_teardown_probe_clap(&quarantined_clap, &quarantined_marker)?;

            let healthy_clap = root.join("healthy.clap");
            let healthy_marker = root.join("healthy.marker");
            compile_teardown_probe_clap(&healthy_clap, &healthy_marker)?;

            let quarantined_plugin = DynClapPlugin::open_internal(&quarantined_clap, 0, false)
                .map_err(|e| format!("open quarantined fixture: {e:?}"))?;
            let mut slot = crate::clap::ClapSlotRuntime::new(Box::new(quarantined_plugin));
            let mut left = [0.0f32; BLOCK_FRAMES];
            let mut right = [0.0f32; BLOCK_FRAMES];
            let block = slot.process_block_with_elapsed_us(
                &mut left,
                &mut right,
                crate::clap::CLAP_SINGLE_BLOCK_TIMEOUT_US,
            );
            if !block.newly_quarantined || !slot.is_quarantined() {
                return Err("timed-out CLAP slot must auto-quarantine".to_string());
            }
            drop(slot);
            if quarantined_marker.exists() {
                return Err(
                    "quarantined DynClapPlugin::drop called C teardown pointers (marker written)"
                        .to_string(),
                );
            }

            let healthy_plugin = DynClapPlugin::open_internal(&healthy_clap, 0, false)
                .map_err(|e| format!("open healthy fixture: {e:?}"))?;
            drop(healthy_plugin);
            let marker_bytes = fs::read(&healthy_marker)
                .map_err(|e| format!("healthy teardown marker missing: {e}"))?;
            if marker_bytes != b"SDX" {
                return Err(format!(
                    "healthy DynClapPlugin::drop teardown marker mismatch: {:?}",
                    marker_bytes
                ));
            }
            Ok(())
        })();
        let _ = fs::remove_dir_all(&root);
        outcome
    }

    #[cfg(unix)]
    #[test]
    fn cached_dso_rechecks_armhf_preflight_when_required() -> Result<(), String> {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "sp16_clap_abi_armhf_cache_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| format!("create temp dir: {e}"))?;

        let outcome = (|| -> Result<(), String> {
            use crate::clap::{
                build_test_clap_elf, EF_ARM_ABI_FLOAT_HARD, EF_ARM_EABI_VER5, ELF_CLASS_32, EM_ARM,
                ET_DYN,
            };

            let clap_path = root.join("cached_native.clap");
            let marker = root.join("cached_native.marker");
            compile_teardown_probe_clap(&clap_path, &marker)?;

            let first = DsoHandle::acquire(&clap_path, false)
                .map_err(|e| format!("first acquire(false) failed: {e:?}"))?;

            let valid_armhf = build_test_clap_elf(
                ELF_CLASS_32,
                ET_DYN,
                EM_ARM,
                EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
                &["clap_entry"],
            );
            let replacement = root.join("swapped.clap");
            fs::write(&replacement, &valid_armhf)
                .map_err(|e| format!("write swapped armhf fixture: {e}"))?;
            fs::rename(&replacement, &clap_path)
                .map_err(|e| format!("atomically swap fixture on disk: {e}"))?;

            let second = DsoHandle::acquire(&clap_path, true);
            let check = match second {
                Err(ClapLoadError::Preflight(_)) => Ok(()),
                Err(other) => Err(format!(
                    "expected Preflight error on cached unverified DSO, got {other:?}"
                )),
                Ok(_) => Err(
                    "cached unverified DSO was upgraded by re-reading swapped disk bytes"
                        .to_string(),
                ),
            };
            drop(first);
            check
        })();
        let _ = fs::remove_dir_all(&root);
        outcome
    }

    #[cfg(target_os = "linux")]
    fn verify_staged_and_cleanup(
        stage_dir: &Path,
        staged_path: &Path,
        expected: &[u8],
        label: &str,
    ) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = fs::metadata(stage_dir)
            .map(|meta| meta.permissions().mode() & 0o777)
            .map_err(|e| format!("{label} stage dir metadata: {e}"));
        let read_back = fs::read(staged_path).map_err(|e| format!("{label} read staged: {e}"));
        let _ = fs::remove_file(staged_path);
        let _ = fs::remove_dir(stage_dir);
        let dir_mode = dir_mode?;
        if dir_mode != 0o700 {
            return Err(format!(
                "{label} stage dir mode expected 0o700, got 0o{dir_mode:o}"
            ));
        }
        let read_back = read_back?;
        if read_back != expected {
            return Err(format!("{label} staged bytes mismatch"));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn assert_no_stage_leftovers(dir: &Path, label: &str) -> Result<(), String> {
        let entries = fs::read_dir(dir).map_err(|e| format!("{label} read dir: {e}"))?;
        let mut leftovers = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".sp16live-clap-stage-") {
                leftovers.push(name.into_owned());
            }
        }
        if !leftovers.is_empty() {
            leftovers.sort();
            return Err(format!(
                "{label} has leftover staged CLAP binaries: {leftovers:?}"
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stage_clap_binary_prefers_source_dir_and_falls_back_to_temp() -> Result<(), String> {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "sp16_clap_stage_parent_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| format!("create temp dir: {e}"))?;

        let result = (|| -> Result<(), String> {
            let source = root.join("plugin.clap");
            let (stage_dir, staged_path) = stage_clap_binary(&source, b"clap-bytes")
                .map_err(|e| format!("stage in writable parent failed: {e:?}"))?;
            if stage_dir.parent() != Some(root.as_path()) {
                return Err(format!(
                    "writable parent stage dir not under source parent: {}",
                    stage_dir.display()
                ));
            }
            verify_staged_and_cleanup(&stage_dir, &staged_path, b"clap-bytes", "writable parent")?;
            if staged_path.exists() || stage_dir.exists() {
                return Err(format!(
                    "writable parent cleanup left staged artifacts: path_exists={} dir_exists={}",
                    staged_path.exists(),
                    stage_dir.exists()
                ));
            }

            let missing_parent = root.join("missing").join("plugin.clap");
            let (fallback_dir, fallback_path) =
                stage_clap_binary(&missing_parent, b"fallback-bytes")
                    .map_err(|e| format!("stage fallback failed: {e:?}"))?;
            if fallback_dir.parent() != Some(std::env::temp_dir().as_path()) {
                return Err(format!(
                    "temp fallback stage dir not in temp dir: {}",
                    fallback_dir.display()
                ));
            }
            verify_staged_and_cleanup(
                &fallback_dir,
                &fallback_path,
                b"fallback-bytes",
                "temp fallback",
            )?;
            if fallback_path.exists() || fallback_dir.exists() {
                return Err(format!(
                    "temp fallback cleanup left staged artifacts: path_exists={} dir_exists={}",
                    fallback_path.exists(),
                    fallback_dir.exists()
                ));
            }

            assert_no_stage_leftovers(&root, "plugin dir")?;
            Ok(())
        })();
        let _ = fs::remove_dir_all(&root);
        result
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stage_clap_binary_read_only_and_relative_parent_paths() -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "sp16_clap_stage_readonly_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).map_err(|e| format!("create temp dir: {e}"))?;

        let result = (|| -> Result<(), String> {
            let relative = Path::new("sp16-relative-stage.clap");
            let (rel_dir, rel_path) = stage_clap_binary(relative, b"relative-bytes")
                .map_err(|e| format!("relative stage failed: {e:?}"))?;
            if rel_dir.parent() != Some(std::env::temp_dir().as_path()) {
                return Err(format!(
                    "relative stage dir not in temp dir: {}",
                    rel_dir.display()
                ));
            }
            verify_staged_and_cleanup(&rel_dir, &rel_path, b"relative-bytes", "relative")?;
            if rel_path.exists() || rel_dir.exists() {
                return Err(format!(
                    "relative cleanup left staged artifacts: path_exists={} dir_exists={}",
                    rel_path.exists(),
                    rel_dir.exists()
                ));
            }

            let readonly = root.join("readonly");
            fs::create_dir_all(&readonly).map_err(|e| format!("create readonly dir: {e}"))?;
            let source = readonly.join("plugin.clap");
            fs::set_permissions(&readonly, fs::Permissions::from_mode(0o500))
                .map_err(|e| format!("chmod readonly: {e}"))?;
            let staged_result = stage_clap_binary(&source, b"readonly-bytes");
            let restore = fs::set_permissions(&readonly, fs::Permissions::from_mode(0o700));
            if let Err(e) = restore {
                return Err(format!("restore readonly permissions: {e}"));
            }
            let (ro_dir, ro_path) =
                staged_result.map_err(|e| format!("stage read-only parent failed: {e:?}"))?;
            if ro_dir.parent() != Some(std::env::temp_dir().as_path()) {
                return Err(format!(
                    "read-only fallback stage dir not in temp dir: {}",
                    ro_dir.display()
                ));
            }
            verify_staged_and_cleanup(&ro_dir, &ro_path, b"readonly-bytes", "read-only")?;
            if ro_path.exists() || ro_dir.exists() {
                return Err(format!(
                    "read-only cleanup left staged artifacts: path_exists={} dir_exists={}",
                    ro_path.exists(),
                    ro_dir.exists()
                ));
            }

            assert_no_stage_leftovers(&root, "plugin dir")?;
            assert_no_stage_leftovers(&readonly, "read-only plugin dir")?;
            Ok(())
        })();
        let _ = fs::set_permissions(&root, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&root);
        result
    }

    struct LeakDropGuard(Arc<AtomicBool>);

    impl Drop for LeakDropGuard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn forget_boxed_slot_takes_and_leaks_without_dropping() {
        let mut slot = Some(Box::new(HostCallbackFlags::new()));
        forget_boxed_slot(&mut slot);
        assert!(slot.is_none());
        let mut host_slot: Option<Box<u32>> = Some(Box::new(42));
        forget_boxed_slot(&mut host_slot);
        assert!(host_slot.is_none());
    }

    #[test]
    fn forget_boxed_slot_handles_none_and_leaks_drop_guard() {
        let mut none_slot: Option<Box<LeakDropGuard>> = None;
        forget_boxed_slot(&mut none_slot);
        assert!(none_slot.is_none());

        let dropped = Arc::new(AtomicBool::new(false));
        let mut some_slot: Option<Box<LeakDropGuard>> =
            Some(Box::new(LeakDropGuard(Arc::clone(&dropped))));
        forget_boxed_slot(&mut some_slot);
        assert!(some_slot.is_none());
        assert!(!dropped.load(Ordering::SeqCst));
    }
}
