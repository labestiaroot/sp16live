#![forbid(unsafe_code)]

/// Linux `O_NOFOLLOW` flag value (architecture-specific: `0o100000` on ARM/AArch64,
/// `0o400000` on x86/x86_64).
#[cfg(all(unix, any(target_arch = "arm", target_arch = "aarch64")))]
pub(crate) const O_NOFOLLOW_FLAG: i32 = 0o100000;
#[cfg(all(unix, any(target_arch = "x86", target_arch = "x86_64")))]
pub(crate) const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(all(
    unix,
    not(any(
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "x86",
        target_arch = "x86_64"
    ))
))]
pub(crate) const O_NOFOLLOW_FLAG: i32 = 0o400000;

/// Linux `O_NONBLOCK` flag value (`0x800` on Linux, `0x0004` on macOS/BSD).
#[cfg(all(
    unix,
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )
))]
pub(crate) const O_NONBLOCK_FLAG: i32 = 0x0004;
#[cfg(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))
))]
pub(crate) const O_NONBLOCK_FLAG: i32 = 0x800;

/// Linux `ELOOP` error code returned by `O_NOFOLLOW` when the final path component is a symlink.
#[cfg(unix)]
pub(crate) const ELOOP_CODE: i32 = 40;

#[cfg(unix)]
pub(crate) fn is_symlink_loop_error(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(ELOOP_CODE)
}

#[cfg(not(unix))]
pub(crate) fn is_symlink_loop_error(_err: &std::io::Error) -> bool {
    false
}

pub mod arranger;
pub mod bundle;
pub mod cbor;
pub mod change_set;
pub mod clap;
pub mod config;
pub mod context_sheet;
pub mod hash;
pub mod pioneer_prj;
pub mod prefs;
pub mod presets;
pub mod project;
pub mod prophet6;
pub mod storage_lease;
pub mod sync;
pub mod wave_edit;
pub mod zlib_zip;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sp16_core::{
    FocusContext, PadMode, RackId, RackLayer, RawTouchSample, ScreenId, TouchCalError,
    TouchCalibration, TouchPoint, TrackId, RACK_COUNT,
};

pub use arranger::{
    ArrangerSection, ArrangerState, DEFAULT_SECTION_BARS, MAX_ARRANGER_SECTIONS, MAX_SECTION_BARS,
    MIN_SECTION_BARS,
};
pub use bundle::{
    check_no_legacy_rack_files, check_not_readonly_mount, delete_project_bundle,
    duplicate_project_bundle, import_v1_bundle_readonly, is_safe_rel_asset_path,
    list_project_bundles, register_statvfs_hook, rename_project_bundle, scene_filename,
    validate_bundle_path, AtomicFs, BundleError, BundleManifest, ChunkDigest, FaultHook,
    FixedFreeSpaceChecker, FreeSpaceChecker, FreeSpaceGuard, HookFreeSpaceChecker, LoadedBundle,
    ProjectBundleSummary, RecoveryOutcome, RecoveryReport, ResumeDecision, ResumeGuard,
    ResumeState, StatvfsHook, SystemFreeSpaceChecker, BUNDLE_FORMAT_VERSION, BUNDLE_MAGIC,
    EMMC_MIN_FREE_BYTES, MAX_CHUNK_BYTES, MAX_COMMIT_MARKER_BYTES, MAX_CRASH_LOOP_COUNT,
    MAX_MANIFEST_BYTES,
};
pub use cbor::{
    decode_cbor, decode_cbor_rfc8949, decode_cbor_with_limits, decode_f16_bits, encode_cbor,
    CborError, CborLimits, CborValue, DEFAULT_MAX_ARRAY_ENTRIES, DEFAULT_MAX_DEPTH,
    DEFAULT_MAX_INPUT_BYTES, DEFAULT_MAX_MAP_ENTRIES, DEFAULT_MAX_TOTAL_VALUES,
};
pub use change_set::{ChangeKind, DirtyChunks};
pub use clap::{
    clap_descriptor_id, remote_control_slot_for, ClapPluginDescriptor, ClapPluginKind,
    ClapSlotRecord, FxPickerCatalogEntry, CLAP_REMOTE_CONTROLS_PER_PAGE, CLAP_REMOTE_CONTROL_COUNT,
    MAX_CLAP_CATALOG_ENTRIES, MAX_CLAP_INLINE_CBOR_STATE_BYTES, MAX_CLAP_OPAQUE_STATE_BYTES,
};
pub use config::{
    validate_config_path, AlsaBufferFrames, ConfigError, HeaderTelemetryMode, PlatformConfig,
    UtilityTab, BACKLIGHT_PWM_STEPS, CONFIG_SCHEMA_VERSION, DEFAULT_BACKLIGHT_LEVEL,
    DEFAULT_LED_DIMMER, MAX_BACKLIGHT_LEVEL, MAX_CONFIG_FILE_BYTES, MAX_LED_DIMMER,
    MIN_BACKLIGHT_LEVEL, MIN_LED_DIMMER,
};
pub use context_sheet::{ContextAction, ContextSheetState};
pub use hash::{crc32c, format_hex_32, sha256, sha256_hex, Crc32cHasher};
pub use pioneer_prj::{
    decode_pioneer_binary_prj, decode_pioneer_package_bytes, decode_pioneer_sp16_zip_bytes,
    decode_value_tree, encode_pioneer_binary_prj, encode_value_tree, export_pioneer_binary_prj,
    export_pioneer_prj, export_pioneer_sp16_zip, export_pioneer_tpkg_zip, import_pioneer_package,
    import_pioneer_prj, import_pioneer_prj_into, import_pioneer_prj_with_limit,
    import_pioneer_sp16_zip, LaunchMode, PioneerImportReport, PrjCompatReport, PrjError,
    ValueTreeLimits, ValueTreeNode, VtVar, PAT_HEADER_MAGIC, PRJ_HEADER_MAGIC,
    PRJ_MAX_INFLATE_BYTES, SCN_HEADER_MAGIC, VT_MAX_BINARY_BYTES, VT_MAX_CHILDREN, VT_MAX_DEPTH,
    VT_MAX_PROPS_PER_NODE, VT_MAX_STRING_BYTES, VT_MAX_TOTAL_NODES, VT_MAX_TOTAL_VARS,
};
pub use prefs::*;
pub use presets::{
    apply_fx_preset, factory_fx_presets, factory_fx_presets_for_family, format_preset_ref,
    parse_preset_ref, BundledPresetEntry, BundledPresets, FxFactoryPreset, FxPreset, PresetEntry,
    PresetError, PresetLocationKind, PresetStore, MAX_PRESET_FILE_BYTES, MAX_PRESET_LIST_ENTRIES,
    MAX_PRESET_NAME_LEN, MAX_PRESET_OPAQUE_STATE_BYTES, MAX_PRESET_PLUGIN_ID_LEN, PRESET_MAGIC,
    PRESET_SCHEMA_VERSION,
};
pub use project::{
    builtin_fx_name, bus_vol_u8_to_linear, filter_builtin_fx_catalog, finite_clamp,
    linear_to_bus_vol_u8, AdsrConfig, AfsRouteMode, AfsSettings, AfsTargetKind, ArmMuteLatchState,
    BrowserEntry, BrowserSortOrder, BrowserStorageRoot, FxCatalogEntry, FxCategoryChip,
    FxDescriptorId, FxPickerSheetState, FxPickerTab, FxSlotState, FxSlotTarget, FxSlotUndoBits,
    GlobalBusesModel, LfoConfig, LfoDest, LfoMode, LfoShape, MixerLevel, ModMatrixSlot, ModSource,
    ModelStepLock, MuteMode, OfflineRenderConfig, OutputRoute, PatternLaunchScope,
    PluginInstrumentConfig, ProjectBrowserAction, ProjectBrowserEntry, ProjectBrowserState,
    ProjectFormat, RackModel, RenderBitDepth, RenderMode, RenderTailMode, SampleBrowserState,
    SampleRef, ScaleAssignConfig, SliceSettings, SoundTarget, StepData, StepKind, TouchStripConfig,
    TouchStripMode, TouchStripTarget, TrackModel, TrackPatternData, TrackSeqSettings,
    TrigCondition, BUILTIN_FX_CATALOG, DEFAULT_BUS_VOL, DEFAULT_FX_PARAM, DEFAULT_PAN,
    DEFAULT_PATTERN_LENGTH, DEFAULT_PROJECT_NAME, DEFAULT_SEND, DEFAULT_SOURCE_BPM_X100,
    DEFAULT_STRETCH_RATIO, DEFAULT_VOLUME, EMPTY_TRACK_PATTERN, FX_PARAM_COUNT,
    MASTER_FX_SLOT_COUNT, MAX_BUS_VOL, MAX_CHOKE_GROUP, MAX_PAN, MAX_PATTERN_INDEX,
    MAX_PATTERN_LENGTH, MAX_SEND, MAX_STRETCH_RATIO, MAX_VOLUME, MIN_PAN, MIN_PATTERN_LENGTH,
    MIN_SEND, MIN_STRETCH_RATIO, MIN_VOLUME, MOD_MATRIX_SLOT_COUNT, MOTION_LANE_COUNT, PLOCK_COUNT,
    RACK_FX_SLOT_COUNT, SEND_FX_SLOT_COUNT, STEPS_PER_PATTERN, TOUCH_STRIP_USER_TARGET_COUNT,
    TRACK_FX_SLOT_COUNT,
};
pub use prophet6::{
    Prophet6CalState, Prophet6Owner, Prophet6State, DEFAULT_PROPHET6_CUTOFF,
    DEFAULT_PROPHET6_DRIVE, DEFAULT_PROPHET6_HPF, DEFAULT_PROPHET6_LAG_SAMPLES,
    DEFAULT_PROPHET6_RESONANCE, MAX_PROPHET6_LAG_SAMPLES, PROPHET6_PARAM_COUNT,
    PROPHET6_PARAM_CUTOFF, PROPHET6_PARAM_DRIVE, PROPHET6_PARAM_HPF, PROPHET6_PARAM_RESONANCE,
};
pub use sp16_core::{XyFxMode, XyFxParams, XyFxTarget};
pub use storage_lease::{
    is_safe_partition_device_path, NoopStorageOsBackend, StorageExportTarget, StorageLease,
    StorageLeaseError, StorageLeasePhase, StorageOsBackend, StorageUnmountFlags,
};
pub use sync::{
    As1Nrpn, As1NrpnParam, As1Param, ChordMode, ExternalControllerProfile,
    ExternalControllerProfileKind, MidiConfig, MidiControllerProfile, MidiTrackConfig, ModelError,
    NrpnParam, ProDjLinkConfig, ScaleChordConfig, ScaleType, TrackKind,
    DEFAULT_PRO_DJ_LINK_BPM_X100, MAX_BEAT_PHASE, MAX_MIDI_CC_ASSIGNMENTS, MIDI_TRACK_CC_SLOTS,
};
pub use wave_edit::{
    StretchMode, WaveEditState, DEFAULT_WAVE_SCALE_PCT, MAX_SLICE_MARKERS, MAX_WAVEFORM_PEAKS,
    MAX_WAVE_SCALE_PCT, MIN_WAVE_SCALE_PCT,
};
pub use zlib_zip::{
    adler32, crc32_ieee, deflate_raw, inflate_raw, inflate_raw_with_consumed,
    is_safe_zip_entry_name, looks_like_raw_zlib, looks_like_vltrgzip, looks_like_zip,
    looks_like_zlib, read_zip, write_zip, zlib_compress, zlib_compress_level,
    zlib_compress_vltrgzip, zlib_decompress, zlib_decompress_vltrgzip, ZipEntry, ZipLimits,
    ZlibZipError, DEFAULT_MAX_ZIP_ENTRIES, MAX_INFLATE_BYTES, VLTRGZIP_MAGIC,
};

pub const MAX_UNDO_GROUPS: usize = 256;
pub const MAX_UNDO_BYTES: usize = 64 * 1024 * 1024;
pub const UNDO_COALESCE_WINDOW_MS: u64 = 1_000;
pub const MIN_BPM_X100: u16 = 2_000;
pub const MAX_BPM_X100: u16 = 30_000;
pub const DEFAULT_BPM_X100: u16 = 12_000;
pub const DEFAULT_TRACK_GAIN_MILLI: u16 = 1_000;
pub const MAX_TRACK_GAIN_MILLI: u16 = 2_000;
pub const DEFAULT_SWING_PCT: u8 = 50;
pub const MAX_SWING_PCT: u8 = 75;
pub const KNOB_COUNT: usize = 6;
pub const SWING_KNOB_COL: usize = 5;

const TX_LABEL_ARM_MUTE_COMMIT: u16 = 11;

fn xy_fx_target_in_bounds(target: XyFxTarget) -> bool {
    match target {
        XyFxTarget::Master | XyFxTarget::SendA | XyFxTarget::SendB => true,
        XyFxTarget::Rack(rack) => usize::from(rack) < RACK_COUNT,
        XyFxTarget::Track { rack, track } => {
            usize::from(rack) < RACK_COUNT && usize::from(track) < sp16_core::TRACK_COUNT
        }
    }
}

/// Canonical 5-point `DSX1128` calibration crosshair targets on the native `800 x 480` LCD.
pub const TOUCH_CAL_TARGETS: [(u16, u16); 5] =
    [(40, 40), (760, 40), (760, 440), (40, 440), (400, 240)];

/// Default `K1..K6` parameter bindings for `Home/Perform` (`PRD §7.1`).
pub const DEFAULT_HOME_KNOBS: [KnobParam; KNOB_COUNT] = [
    KnobParam::new("RACK VOL", 100, 0, 127, ""),
    KnobParam::new("PAN", 0, -64, 64, ""),
    KnobParam::new("SEND A", 0, 0, 127, ""),
    KnobParam::new("SEND B", 0, 0, 127, ""),
    KnobParam::new("CUTOFF", 127, 0, 127, ""),
    KnobParam::new(
        "SWING",
        DEFAULT_SWING_PCT as i32,
        0,
        MAX_SWING_PCT as i32,
        "%",
    ),
];

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct KnobParam {
    pub name: &'static str,
    pub value: i32,
    pub default_value: i32,
    pub min: i32,
    pub max: i32,
    pub unit: &'static str,
}

impl KnobParam {
    #[inline]
    pub const fn new(
        name: &'static str,
        default_value: i32,
        min: i32,
        max: i32,
        unit: &'static str,
    ) -> Self {
        Self {
            name,
            value: default_value,
            default_value,
            min,
            max,
            unit,
        }
    }

    #[inline]
    pub const fn clamped_value(&self, raw: i32) -> i32 {
        if raw < self.min {
            self.min
        } else if raw > self.max {
            self.max
        } else {
            raw
        }
    }

    /// Computes effective integer step for coarse vs `SHIFT` fine (`10x`) encoder turns.
    #[inline]
    pub const fn effective_delta(delta: i16, fine: bool) -> i32 {
        if delta == 0 {
            return 0;
        }
        if !fine {
            return delta as i32;
        }
        let scaled = (delta as i32) / 10;
        if scaled != 0 {
            scaled
        } else if delta > 0 {
            1
        } else {
            -1
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ExitRequest {
    ReturnToBootmenu,
    SafePowerOff,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct PowerSheetState {
    pub visible: bool,
    pub pending_exit: Option<ExitRequest>,
}

/// 5-point `DSX1128` resistive touch calibration capture FSM (`WF-02`).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct TouchCalState {
    pub targets: [(u16, u16); 5],
    pub step: u8,
    pub samples: [Option<RawTouchSample>; 5],
    pub candidate: Option<TouchCalibration>,
    pub last_error: Option<TouchCalError>,
    pub test_point: Option<TouchPoint>,
}

impl TouchCalState {
    pub const fn new() -> Self {
        Self {
            targets: TOUCH_CAL_TARGETS,
            step: 0,
            samples: [None; 5],
            candidate: None,
            last_error: None,
            test_point: None,
        }
    }

    #[inline]
    pub const fn is_capturing(&self) -> bool {
        self.step < 5
    }

    #[inline]
    pub const fn is_ready_to_save(&self) -> bool {
        self.step == 5 && self.candidate.is_some()
    }

    #[inline]
    pub const fn current_target(&self) -> Option<(u16, u16)> {
        if self.step < 5 {
            Some(self.targets[self.step as usize])
        } else {
            None
        }
    }

    /// Records one raw sample in the 5-point sequence. On the 5th sample, solves
    /// the affine transform via `TouchCalibration::solve_5_point`; on error,
    /// stores `last_error` and resets capture cleanly to step `0`.
    pub fn record_sample(
        &mut self,
        sample: RawTouchSample,
    ) -> Result<Option<TouchCalibration>, TouchCalError> {
        if self.step >= 5 {
            return Ok(self.candidate);
        }

        if self.step == 0 {
            self.last_error = None;
            self.test_point = None;
        }

        self.samples[self.step as usize] = Some(sample);
        self.step += 1;

        if self.step < 5 {
            return Ok(None);
        }

        let mut targets_f32 = [(0.0f32, 0.0f32); 5];
        let mut raw = [RawTouchSample::IDLE; 5];
        let mut i = 0usize;
        while i < 5 {
            targets_f32[i] = (self.targets[i].0 as f32, self.targets[i].1 as f32);
            raw[i] = self.samples[i].unwrap_or(RawTouchSample::IDLE);
            i += 1;
        }

        match TouchCalibration::solve_5_point(targets_f32, raw) {
            Ok(cal) => {
                self.candidate = Some(cal);
                self.last_error = None;
                self.test_point = None;
                Ok(Some(cal))
            }
            Err(err) => {
                self.step = 0;
                self.samples = [None; 5];
                self.candidate = None;
                self.test_point = None;
                self.last_error = Some(err);
                Err(err)
            }
        }
    }

    /// Maps a live raw test touch through the solved `candidate` calibration.
    pub fn test_sample(&mut self, sample: RawTouchSample) -> Option<TouchPoint> {
        let cal = self.candidate?;
        let pt = cal.map(sample);
        self.test_point = Some(pt);
        Some(pt)
    }
}

impl Default for TouchCalState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub enum ModalSnapshot {
    PowerSheet,
    FxPicker,
    ContextSheet,
    Toast(String),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Command {
    // --- M0 Core & Platform Commands ---
    SetFocus(FocusContext),
    SelectRack(RackId),
    SelectTrack(TrackId),
    SetPadMode(PadMode),
    SetRackLayer(RackLayer),
    SetScreen(ScreenId),
    SetTrackGainMilli {
        rack: RackId,
        track: TrackId,
        gain_milli: u16,
    },
    SetTrackMute {
        rack: RackId,
        track: TrackId,
        muted: bool,
    },
    SetBpmX100(u16),
    TogglePlay,
    Stop,
    Undo,
    Redo,
    StartTouchCal,
    RecordTouchCalSample(RawTouchSample),
    TestTouchCalSample(RawTouchSample),
    SaveTouchCal,
    ResetTouchCalDefault,
    AbortTouchCal,
    OpenPowerSheet,
    ClosePowerSheet,
    RequestReturnToBootmenu,
    RequestSafePowerOff,
    AdjustKnob {
        col: u8,
        delta: i16,
        fine: bool,
    },
    ResetKnobToDefault(u8),
    SetUtilityTab(UtilityTab),
    SetBacklightLevel(u8),
    SetLedDimmer(u8),
    ToggleRackLayerView,
    SetHeaderTelemetry(HeaderTelemetryMode),
    SetBufferFrames(AlsaBufferFrames),
    SetAnalogLimiter(bool),
    SetMidiPass(bool),
    SetShiftHeld(bool),
    ClearToast,
    NavigateBack,

    // --- M1 Unified FxPickerSheet & 3-Slot FX Commands (INV-V3-08, INV-V3-09, WF-06/WF-07) ---
    OpenFxPicker(FxSlotTarget),
    CloseFxPicker,
    SetFxPickerTab(FxPickerTab),
    SetFxPickerCategory(FxCategoryChip),
    SetFxPickerSelectedIndex(usize),
    AssignFxFromPicker(FxDescriptorId),
    AssignFxSlot {
        target: FxSlotTarget,
        descriptor: FxDescriptorId,
    },
    BypassFxSlot(FxSlotTarget),
    SetFxSlotBypass {
        target: FxSlotTarget,
        bypassed: bool,
    },
    SetFxSlotParam {
        target: FxSlotTarget,
        param_idx: u8,
        value: f32,
    },
    RemoveFxSlot(FxSlotTarget),
    SwapTrackFxSlots {
        rack: RackId,
        track: TrackId,
        slot_a: u8,
        slot_b: u8,
    },
    SelectTrackFxSlot {
        rack: RackId,
        track: TrackId,
        slot: u8,
    },

    // --- M1 Live Kit-Build SampleBrowser Commands (INV-V3-10, WF-04/WF-06) ---
    OpenSampleBrowser {
        rack: RackId,
        track: TrackId,
    },
    SelectBrowserSoundTarget {
        rack: RackId,
        track: TrackId,
    },
    SetBrowserEntries(Vec<BrowserEntry>),
    SetBrowserCursor(usize),
    SetBrowserPreviewActive(bool),
    BrowserLoadSelected,
    SetTrackSample {
        rack: RackId,
        track: TrackId,
        sample_id: Option<String>,
    },

    // --- M1 2-Level Mixer & 16x16 Rack/Track Edits (WF-05/WF-12) ---
    SetMixerLevel(MixerLevel),
    SetSendAPost(bool),
    SetSendBPost(bool),
    ToggleMotionRecord,
    RackMute {
        rack: RackId,
        muted: bool,
    },
    RackSolo {
        rack: RackId,
        solo: bool,
    },
    RackVolume {
        rack: RackId,
        volume: f32,
    },
    /// Sets dedicated global bus volume (`bus_idx`: `0 = Send A`, `1 = Send B`, `2 = Master`, `volume`: `0..=127`, default `100`).
    SetGlobalBusVolume {
        bus_idx: u8,
        volume: u8,
    },
    TrackMute {
        rack: RackId,
        track: TrackId,
        muted: bool,
    },
    TrackSolo {
        rack: RackId,
        track: TrackId,
        solo: bool,
    },
    TrackVolume {
        rack: RackId,
        track: TrackId,
        volume: f32,
    },
    TrackPan {
        rack: RackId,
        track: TrackId,
        pan: f32,
    },
    TrackSendA {
        rack: RackId,
        track: TrackId,
        send_a: f32,
    },
    TrackSendB {
        rack: RackId,
        track: TrackId,
        send_b: f32,
    },
    TrackOutputRoute {
        rack: RackId,
        track: TrackId,
        route: OutputRoute,
    },
    SetTrackChokeGroup {
        rack: RackId,
        track: TrackId,
        choke_group: u8,
    },
    SetTrackName {
        rack: RackId,
        track: TrackId,
        name: String,
    },
    SetRackName {
        rack: RackId,
        name: String,
    },
    SetProjectName(String),

    // --- M1 Polymeter, Pattern Launch Scope & Arm Mute Latch (WF-08/WF-10/WF-11, INV-V3-14) ---
    SetPatternLaunchScope(PatternLaunchScope),
    QueuePattern {
        rack: RackId,
        pattern: u8,
    },
    SetRackActivePattern {
        rack: RackId,
        pattern: u8,
    },
    CommitQueuedPatterns,
    SetTrackPatternLength {
        rack: RackId,
        track: TrackId,
        len: u8,
    },
    ArmMuteEnter,
    ArmMuteToggleRack(RackId),
    ArmMuteToggleTrack(RackId, TrackId),
    ArmMuteCommit,
    ArmMuteCancel,

    // --- M2 Arranger 4x4 Visual Rack Mask (INV-V3-11, WF-14) ---
    ArrangerAddSection,
    ArrangerRemoveSection(usize),
    ArrangerToggleRackMask {
        section: usize,
        rack: RackId,
    },
    ArrangerSetSectionBars {
        section: usize,
        bars: u8,
    },
    ArrangerSetRackPattern {
        section: usize,
        rack: RackId,
        pattern: u8,
    },
    ArrangerSetTempoOverride {
        section: usize,
        tempo_override_x100: Option<u32>,
    },
    ArrangerSelectSection(usize),
    ArrangerSetPlayingSong(bool),

    // --- M2 Live Sampling & Wave Edit (WF-15) ---
    WaveEditLoadBuffer {
        rack: RackId,
        track: TrackId,
        total_frames: usize,
    },
    WaveEditStartRecord,
    WaveEditStopRecord,
    WaveEditSetResampleArmed(bool),
    WaveEditTrim {
        start: usize,
        end: usize,
    },
    WaveEditNormalize,
    WaveEditFade {
        fade_in_frames: usize,
        fade_out_frames: usize,
    },
    WaveEditReverse,
    WaveEditAutoSlice(Vec<usize>),
    WaveEditScale(u16),

    // --- M2 Prophet-6 AFS Exclusive Arbitration (WF-16, ERR-11) ---
    Prophet6Claim(Prophet6Owner),
    Prophet6Release,
    Prophet6SetParam {
        index: u8,
        value: f32,
    },
    Prophet6SetBypass(bool),

    // --- M2 CLAP Plugin Catalog, Opaque State & Quarantine (WF-13, INV-V3-17) ---
    RegisterClapPlugin(ClapPluginDescriptor),
    SetClapSlotOpaqueState {
        target: FxSlotTarget,
        plugin_id: String,
        state: Vec<u8>,
        missing: bool,
    },
    SetClapSlotQuarantined {
        target: FxSlotTarget,
        reason: String,
    },

    // --- M2 1-Hand Context Action Sheet (SHIFT + SelectorPush, WF-15/WF-17) ---
    OpenContextSheet,
    CloseContextSheet,
    SelectContextAction(usize),
    ExecuteContextAction(ContextAction),
    CopyTrackTo {
        source_rack: RackId,
        source_track: TrackId,
        destination_rack: RackId,
        destination_track: TrackId,
    },
    CopyRackTo {
        source_rack: RackId,
        destination_rack: RackId,
    },

    // --- M2 Global Panic (SHIFT + STOP) ---
    GlobalPanic,

    // --- M2 Pro DJ Link, MIDI & Stage-Lock (WF-17) ---
    SetProDjLinkConfig(ProDjLinkConfig),
    SetProDjLinkEnabled(bool),
    SetSyncGuard(bool),
    SetStageLock(bool),
    SetAudioBeatSyncEnabled(bool),
    UpdateProDjLinkTelemetry {
        peer_count: u8,
        master_bpm_x100: u32,
        beat_phase: u8,
    },
    SetMidiConfig(MidiConfig),
    SetMidiDinIn(bool),
    SetMidiDinOut(bool),
    SetMidiUsbBIn(bool),
    SetMidiUsbBOut(bool),
    SetMidiClockTx(bool),
    SetMidiClockRx(bool),
    SetMidiTransportTx(bool),
    SetMidiTransportRx(bool),
    /// Destructive project reset — blocked with `ModelError::StageLockActive` when `stage_lock == true`.
    ResetProject,
    /// Destructive project load/overwrite by name — blocked when `stage_lock == true`.
    LoadProject {
        project_name: String,
    },

    // --- M3 Pioneer .prj Interop, StorageLease & Prophet-6 Calibration (WF-18, TM-V3-03/07) ---
    SetLaunchMode(LaunchMode),
    StorageLeaseBegin,
    StorageLeaseAdvance,
    StorageLeaseReturnLive,
    RecordPrjReport(PrjCompatReport),
    RecordProphet6Calibration {
        lag_samples: u16,
        signed_corr: f32,
        polarity_ok: bool,
    },

    // --- Wave 1 Complete Musician Domain Commands (Zero NoOps for sp16-ui & sp16-app) ---
    ToggleStep {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        step: u8,
    },
    SetStepData {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        step: u8,
        data: StepData,
    },
    SetStepPLock {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        step: u8,
        param_idx: u8,
        value: Option<f32>,
    },
    ClearStepPLocks {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        step: u8,
    },
    SetStepCondition {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        step: u8,
        condition: TrigCondition,
    },
    SetMotionLaneStep {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        lane: u8,
        step: u8,
        value: u8,
    },
    SetMotionLaneEnabled {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        lane: u8,
        enabled: bool,
    },
    ApplyEuclideanPattern {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        pulses: u8,
        steps: u8,
        rotation: u8,
        velocity: u8,
    },
    SetPatternSwing {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        swing_pct: Option<u8>,
    },
    ClearTrackPattern {
        rack: RackId,
        track: TrackId,
        pattern: u8,
    },
    SetTrackSlices {
        rack: RackId,
        track: TrackId,
        markers: Vec<usize>,
    },
    SetTrackWaveformPeaks {
        rack: RackId,
        track: TrackId,
        peaks: Vec<(i8, i8)>,
    },
    SetTrackLoop {
        rack: RackId,
        track: TrackId,
        loop_start: usize,
        loop_end: usize,
    },
    SetTrackReverse {
        rack: RackId,
        track: TrackId,
        reverse: bool,
    },
    SetTrackStretchMode {
        rack: RackId,
        track: TrackId,
        mode: StretchMode,
    },
    WaveEditSetLoop {
        start: usize,
        end: usize,
    },
    WaveEditSetStretchMode(StretchMode),
    WaveEditSetWaveformPeaks(Vec<(i8, i8)>),
    SetTrackAdsr {
        rack: RackId,
        track: TrackId,
        adsr: AdsrConfig,
    },
    SetTrackLfo {
        rack: RackId,
        track: TrackId,
        lfo: LfoConfig,
    },
    SetTrackModSlot {
        rack: RackId,
        track: TrackId,
        slot: u8,
        mod_slot: ModMatrixSlot,
    },
    SetTrackMidiConfig {
        rack: RackId,
        track: TrackId,
        midi: MidiTrackConfig,
    },
    SetTouchStripMode(TouchStripMode),
    SetTouchStripHold(bool),
    SetTouchStripPosition(f32),
    SetTouchStripUserTarget {
        slot: u8,
        target: TouchStripTarget,
    },
    SetScaleChordConfig(ScaleChordConfig),
    SetMidiControllerProfile(MidiControllerProfile),
    SetBrowserStorageRoot(BrowserStorageRoot),
    BrowserEnterDir(String),
    BrowserNavigateUp,
    SetBrowserSearchQuery(String),
    SetBrowserSortOrder(BrowserSortOrder),
    SetBrowserPreviewVolume(f32),
    SetProjectBrowserEntries {
        root_dir: String,
        entries: Vec<ProjectBrowserEntry>,
    },
    SetProjectBrowserCursor(usize),
    RequestProjectAction(ProjectBrowserAction),
    ClearProjectAction,
    SetOfflineRenderConfig(OfflineRenderConfig),
    SetOfflineRenderProgress {
        active: bool,
        progress_pct: u8,
    },
    SetFxPresetsList(Vec<PresetEntry>),
    ApplyFxPreset {
        target: FxSlotTarget,
        preset: FxPreset,
    },

    // --- Wave R1A Real Time-Stretch, Sidechain, Sampler Quality, FX Modes & Presets ---
    SetTrackStretchRatio {
        rack: RackId,
        track: TrackId,
        ratio: f32,
        source_bpm_x100: Option<u16>,
    },
    SetTrackSidechainSource {
        rack: RackId,
        track: TrackId,
        source: Option<(u8, u8)>,
    },
    SetTrackSamplerQuality {
        rack: RackId,
        track: TrackId,
        sinc16: bool,
    },
    SetFxTempoSync {
        target: FxSlotTarget,
        enabled: bool,
    },
    SetFxDelayMode {
        target: FxSlotTarget,
        tape_mode: bool,
    },
    ApplyLoadedFxPreset {
        target: FxSlotTarget,
        preset: FxPreset,
    },

    // --- XY FX 22-mode performance pad ---
    SetXyFxMode(XyFxMode),
    SetXyFxPosition {
        x: f32,
        y: f32,
        touch: bool,
    },
    SetXyFxToggle {
        hold: Option<bool>,
        latch: Option<bool>,
        strip_enabled: Option<bool>,
        bypass: Option<bool>,
        reverse: Option<bool>,
        limiter: Option<bool>,
    },
    SetXyFxMix(f32),
    SetXyFxTarget(XyFxTarget),
    SetXyFxReleaseMs(f32),
    SetXyFxTrackMask(u16),
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum ReversibleOp {
    Focus {
        before: FocusContext,
        after: FocusContext,
    },
    Screen {
        before: ScreenId,
        after: ScreenId,
    },
    TrackGainMilli {
        rack: RackId,
        track: TrackId,
        before: u16,
        after: u16,
    },
    TrackMute {
        rack: RackId,
        track: TrackId,
        before: bool,
        after: bool,
    },
    TrackSolo {
        rack: RackId,
        track: TrackId,
        before: bool,
        after: bool,
    },
    TrackVolumeBits {
        rack: RackId,
        track: TrackId,
        before: u32,
        after: u32,
    },
    TrackPanBits {
        rack: RackId,
        track: TrackId,
        before: u32,
        after: u32,
    },
    TrackSendABits {
        rack: RackId,
        track: TrackId,
        before: u32,
        after: u32,
    },
    TrackSendBBits {
        rack: RackId,
        track: TrackId,
        before: u32,
        after: u32,
    },
    TrackOutputRoute {
        rack: RackId,
        track: TrackId,
        before: OutputRoute,
        after: OutputRoute,
    },
    TrackChokeGroup {
        rack: RackId,
        track: TrackId,
        before: u8,
        after: u8,
    },
    TrackPatternLength {
        rack: RackId,
        track: TrackId,
        before: u8,
        after: u8,
    },
    TrackStretchRatio {
        rack: RackId,
        track: TrackId,
        before_ratio_bits: u32,
        after_ratio_bits: u32,
        before_bpm_x100: u16,
        after_bpm_x100: u16,
    },
    TrackSidechainSource {
        rack: RackId,
        track: TrackId,
        before: Option<(u8, u8)>,
        after: Option<(u8, u8)>,
    },
    TrackSamplerQuality {
        rack: RackId,
        track: TrackId,
        before: bool,
        after: bool,
    },
    RackMute {
        rack: RackId,
        before: bool,
        after: bool,
    },
    RackSolo {
        rack: RackId,
        before: bool,
        after: bool,
    },
    RackVolumeBits {
        rack: RackId,
        before: u32,
        after: u32,
    },
    RackActivePattern {
        rack: RackId,
        before: u8,
        after: u8,
        prev_queued_pattern: Option<u8>,
    },
    FxSlot {
        target: FxSlotTarget,
        before: FxSlotUndoBits,
        after: FxSlotUndoBits,
    },
    SwapTrackFxSlots {
        rack: RackId,
        track: TrackId,
        slot_a: u8,
        slot_b: u8,
    },
    BpmX100 {
        before: u16,
        after: u16,
    },
    KnobValue {
        col: u8,
        before: i32,
        after: i32,
    },
    ArrangerSectionRackMask {
        section: usize,
        before: u16,
        after: u16,
    },
    ArrangerSectionBars {
        section: usize,
        before: u8,
        after: u8,
    },
    ArrangerSectionRackPattern {
        section: usize,
        rack: RackId,
        before: u8,
        after: u8,
    },
    ArrangerSectionTempoOverride {
        section: usize,
        before: Option<u32>,
        after: Option<u32>,
    },
    ArrangerActiveSection {
        before: usize,
        after: usize,
    },
    WaveEditTrim {
        before_total: usize,
        after_total: usize,
        before_start: usize,
        after_start: usize,
        before_end: usize,
        after_end: usize,
    },
    WaveEditNormalized {
        before: bool,
        after: bool,
    },
    WaveEditFade {
        before_in: usize,
        after_in: usize,
        before_out: usize,
        after_out: usize,
    },
    WaveEditReversed {
        before: bool,
        after: bool,
    },
    WaveEditScale {
        before: u16,
        after: u16,
    },
    Prophet6Owner {
        before: Prophet6Owner,
        after: Prophet6Owner,
    },
    Prophet6ParamBits {
        index: u8,
        before: u32,
        after: u32,
    },
    Prophet6Bypass {
        before: bool,
        after: bool,
    },
    LaunchMode {
        before: LaunchMode,
        after: LaunchMode,
    },
    GlobalBusVolume {
        bus_idx: u8,
        before: u8,
        after: u8,
    },
    XyFx {
        before: XyFxParams,
        after: XyFxParams,
    },
}

impl ReversibleOp {
    /// Attempts to coalesce a continuous edit `next` into `self` (preserving original `before`
    /// while advancing `after`) when both mutate the exact same continuous parameter target.
    pub fn try_coalesce(&mut self, next: &Self) -> bool {
        match (self, next) {
            (
                Self::GlobalBusVolume {
                    bus_idx: b1,
                    after: a1,
                    ..
                },
                Self::GlobalBusVolume {
                    bus_idx: b2,
                    after: a2,
                    ..
                },
            ) if b1 == b2 => {
                *a1 = *a2;
                true
            }
            (
                Self::TrackGainMilli {
                    rack: r1,
                    track: t1,
                    after: a1,
                    ..
                },
                Self::TrackGainMilli {
                    rack: r2,
                    track: t2,
                    after: a2,
                    ..
                },
            ) if r1 == r2 && t1 == t2 => {
                *a1 = *a2;
                true
            }
            (
                Self::TrackVolumeBits {
                    rack: r1,
                    track: t1,
                    after: a1,
                    ..
                },
                Self::TrackVolumeBits {
                    rack: r2,
                    track: t2,
                    after: a2,
                    ..
                },
            ) if r1 == r2 && t1 == t2 => {
                *a1 = *a2;
                true
            }
            (
                Self::TrackPanBits {
                    rack: r1,
                    track: t1,
                    after: a1,
                    ..
                },
                Self::TrackPanBits {
                    rack: r2,
                    track: t2,
                    after: a2,
                    ..
                },
            ) if r1 == r2 && t1 == t2 => {
                *a1 = *a2;
                true
            }
            (
                Self::TrackSendABits {
                    rack: r1,
                    track: t1,
                    after: a1,
                    ..
                },
                Self::TrackSendABits {
                    rack: r2,
                    track: t2,
                    after: a2,
                    ..
                },
            ) if r1 == r2 && t1 == t2 => {
                *a1 = *a2;
                true
            }
            (
                Self::TrackSendBBits {
                    rack: r1,
                    track: t1,
                    after: a1,
                    ..
                },
                Self::TrackSendBBits {
                    rack: r2,
                    track: t2,
                    after: a2,
                    ..
                },
            ) if r1 == r2 && t1 == t2 => {
                *a1 = *a2;
                true
            }
            (
                Self::TrackStretchRatio {
                    rack: r1,
                    track: t1,
                    after_ratio_bits: ar1,
                    after_bpm_x100: ab1,
                    ..
                },
                Self::TrackStretchRatio {
                    rack: r2,
                    track: t2,
                    after_ratio_bits: ar2,
                    after_bpm_x100: ab2,
                    ..
                },
            ) if r1 == r2 && t1 == t2 => {
                *ar1 = *ar2;
                *ab1 = *ab2;
                true
            }
            (
                Self::RackVolumeBits {
                    rack: r1,
                    after: a1,
                    ..
                },
                Self::RackVolumeBits {
                    rack: r2,
                    after: a2,
                    ..
                },
            ) if r1 == r2 => {
                *a1 = *a2;
                true
            }
            (
                Self::FxSlot {
                    target: t1,
                    after: a1,
                    ..
                },
                Self::FxSlot {
                    target: t2,
                    after: a2,
                    ..
                },
            ) if t1 == t2
                && a1.descriptor == a2.descriptor
                && a1.bypassed == a2.bypassed
                && a1.tempo_sync == a2.tempo_sync
                && a1.tape_mode == a2.tape_mode =>
            {
                *a1 = *a2;
                true
            }
            (Self::BpmX100 { after: a1, .. }, Self::BpmX100 { after: a2, .. }) => {
                *a1 = *a2;
                true
            }
            (
                Self::KnobValue {
                    col: c1, after: a1, ..
                },
                Self::KnobValue {
                    col: c2, after: a2, ..
                },
            ) if c1 == c2 => {
                *a1 = *a2;
                true
            }
            (
                Self::Prophet6ParamBits {
                    index: i1,
                    after: a1,
                    ..
                },
                Self::Prophet6ParamBits {
                    index: i2,
                    after: a2,
                    ..
                },
            ) if i1 == i2 => {
                *a1 = *a2;
                true
            }
            _ => false,
        }
    }

    /// Estimated heap footprint attributed to one scalar `ReversibleOp`.
    #[inline]
    pub const fn estimated_bytes(&self) -> usize {
        core::mem::size_of::<Self>()
    }
}

fn estimate_track_bytes(trk: &TrackModel) -> usize {
    let mut total = core::mem::size_of::<TrackModel>()
        .saturating_add(trk.name.capacity())
        .saturating_add(trk.sample_id.as_ref().map_or(0, String::capacity))
        .saturating_add(trk.slice_markers.capacity() * core::mem::size_of::<usize>())
        .saturating_add(trk.waveform_peaks.capacity() * core::mem::size_of::<(i8, i8)>());
    for pat in trk.patterns.iter().flatten() {
        total = total.saturating_add(estimate_pattern_bytes(pat));
    }
    total
}

fn estimate_pattern_bytes(pat: &TrackPatternData) -> usize {
    core::mem::size_of::<TrackPatternData>().saturating_add(
        pat.step_locks
            .capacity()
            .saturating_mul(core::mem::size_of::<ModelStepLock>()),
    )
}

fn estimate_rack_bytes(rack: &RackModel) -> usize {
    let mut total = core::mem::size_of::<RackModel>().saturating_add(rack.name.capacity());
    for trk in &rack.tracks {
        total = total.saturating_add(estimate_track_bytes(trk));
    }
    total
}

fn estimate_clap_record_bytes(rec: &ClapSlotRecord) -> usize {
    core::mem::size_of::<ClapSlotRecord>()
        .saturating_add(rec.plugin_id.capacity())
        .saturating_add(rec.opaque_state.capacity())
}

/// Self-owning reversible undo entry stored directly inside [`UndoGroup`].
///
/// Council #48 P1-1: Owns all heap-backed reversible payloads (`String`, `Vec`, `Box<TrackModel>`,
/// `Box<RackModel>`, `Box<ArrangerSection>`, `Arc<TrackPatternData>`, `Box<ClapSlotRecord>`) so
/// evicting an old [`UndoGroup`] immediately frees its RAM and `MAX_UNDO_BYTES = 64 MiB` genuinely
/// bounds memory usage on the 1 GiB / 0-swap SP-16.
#[derive(Clone, PartialEq, Debug)]
pub enum UndoEntry {
    Op(ReversibleOp),
    TrackSample {
        rack: RackId,
        track: TrackId,
        before: Option<String>,
        after: Option<String>,
    },
    TrackName {
        rack: RackId,
        track: TrackId,
        before: String,
        after: String,
    },
    RackName {
        rack: RackId,
        before: String,
        after: String,
    },
    ProjectName {
        before: String,
        after: String,
    },
    ArrangerAddSection {
        index: usize,
        section: Box<ArrangerSection>,
        before_active: usize,
        after_active: usize,
    },
    ArrangerRemoveSection {
        index: usize,
        section: Box<ArrangerSection>,
        before_active: usize,
        after_active: usize,
    },
    WaveEditSlices {
        before: Vec<usize>,
        after: Vec<usize>,
    },
    TrackReplace {
        rack: RackId,
        track: TrackId,
        before: Box<TrackModel>,
        after: Box<TrackModel>,
    },
    RackReplace {
        rack: RackId,
        before: Box<RackModel>,
        after: Box<RackModel>,
    },
    PatternReplace {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        before: Option<Arc<TrackPatternData>>,
        after: Option<Arc<TrackPatternData>>,
    },
    ClearPattern {
        rack: RackId,
        track: TrackId,
        pattern: u8,
        before_pattern: Option<Arc<TrackPatternData>>,
        after_pattern: Option<Arc<TrackPatternData>>,
        before_len: u8,
        after_len: u8,
        before_queued: Option<u8>,
        after_queued: Option<u8>,
        before_epoch: u64,
        after_epoch: u64,
    },
    FxPresetApplied {
        target: FxSlotTarget,
        before_slot: FxSlotUndoBits,
        after_slot: FxSlotUndoBits,
        before_clap: Option<Box<ClapSlotRecord>>,
        after_clap: Option<Box<ClapSlotRecord>>,
    },
}

impl UndoEntry {
    pub fn try_coalesce(&mut self, next: &Self) -> bool {
        match (self, next) {
            (Self::Op(a), Self::Op(b)) => a.try_coalesce(b),
            _ => false,
        }
    }

    pub fn estimated_bytes(&self) -> usize {
        let base = core::mem::size_of::<Self>();
        match self {
            Self::Op(_) => base,
            Self::TrackSample { before, after, .. } => base
                .saturating_add(before.as_ref().map_or(0, String::capacity))
                .saturating_add(after.as_ref().map_or(0, String::capacity)),
            Self::TrackName { before, after, .. }
            | Self::RackName { before, after, .. }
            | Self::ProjectName { before, after } => base
                .saturating_add(before.capacity())
                .saturating_add(after.capacity()),
            Self::ArrangerAddSection { section, .. }
            | Self::ArrangerRemoveSection { section, .. } => base
                .saturating_add(core::mem::size_of::<ArrangerSection>())
                .saturating_add(section.name.capacity()),
            Self::WaveEditSlices { before, after } => base
                .saturating_add(before.capacity() * core::mem::size_of::<usize>())
                .saturating_add(after.capacity() * core::mem::size_of::<usize>()),
            Self::TrackReplace { before, after, .. } => base
                .saturating_add(estimate_track_bytes(before))
                .saturating_add(estimate_track_bytes(after)),
            Self::RackReplace { before, after, .. } => base
                .saturating_add(estimate_rack_bytes(before))
                .saturating_add(estimate_rack_bytes(after)),
            Self::PatternReplace { before, after, .. } => {
                let b_sz = before.as_deref().map_or(0, estimate_pattern_bytes);
                let a_sz = after.as_deref().map_or(0, estimate_pattern_bytes);
                base.saturating_add(b_sz).saturating_add(a_sz)
            }
            Self::ClearPattern {
                before_pattern,
                after_pattern,
                ..
            } => {
                let b_sz = before_pattern.as_deref().map_or(0, estimate_pattern_bytes);
                let a_sz = after_pattern.as_deref().map_or(0, estimate_pattern_bytes);
                base.saturating_add(b_sz).saturating_add(a_sz)
            }
            Self::FxPresetApplied {
                before_clap,
                after_clap,
                ..
            } => base
                .saturating_add(before_clap.as_deref().map_or(0, estimate_clap_record_bytes))
                .saturating_add(after_clap.as_deref().map_or(0, estimate_clap_record_bytes)),
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum UndoError {
    TransactionAlreadyOpen,
    NoActiveTransaction,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum SaveCheckpoint {
    Initial,
    AtTx(u64),
    Lost,
}

#[derive(Clone, PartialEq, Debug)]
pub struct UndoGroup {
    pub tx_id: u64,
    pub label_id: u16,
    pub entries: Vec<UndoEntry>,
    pub timestamp_ms: u64,
    pub estimated_bytes: usize,
}

impl UndoGroup {
    fn compute_bytes(entries: &[UndoEntry]) -> usize {
        let mut total = core::mem::size_of::<Self>();
        for entry in entries {
            total = total.saturating_add(entry.estimated_bytes());
        }
        total
    }
}

#[derive(Clone, Debug)]
pub struct UndoLog {
    past: VecDeque<UndoGroup>,
    future: Vec<UndoGroup>,
    active_tx: Option<UndoGroup>,
    max_groups: usize,
    max_bytes: usize,
    estimated_bytes: usize,
    next_tx_id: u64,
    save_checkpoint: SaveCheckpoint,
    evicted_count: u64,
    state_id: u64,
    sealed: bool,
}

impl UndoLog {
    pub fn new() -> Self {
        Self::with_limits(MAX_UNDO_GROUPS, MAX_UNDO_BYTES)
    }

    pub fn with_capacity(max_groups: usize) -> Self {
        Self::with_limits(max_groups, MAX_UNDO_BYTES)
    }

    pub fn with_limits(max_groups: usize, max_bytes: usize) -> Self {
        let cap = max_groups.max(1);
        let byte_cap = max_bytes.max(core::mem::size_of::<UndoGroup>() + 64);
        Self {
            past: VecDeque::with_capacity(cap.min(MAX_UNDO_GROUPS)),
            future: Vec::new(),
            active_tx: None,
            max_groups: cap,
            max_bytes: byte_cap,
            estimated_bytes: 0,
            next_tx_id: 1,
            save_checkpoint: SaveCheckpoint::Initial,
            evicted_count: 0,
            state_id: 0,
            sealed: false,
        }
    }

    pub fn begin_tx(&mut self, label_id: u16) -> Result<u64, UndoError> {
        self.begin_tx_at(label_id, 0)
    }

    pub fn begin_tx_at(&mut self, label_id: u16, now_ms: u64) -> Result<u64, UndoError> {
        if self.active_tx.is_some() {
            return Err(UndoError::TransactionAlreadyOpen);
        }
        let tx_id = self.next_tx_id;
        self.next_tx_id = self.next_tx_id.wrapping_add(1).max(1);
        self.active_tx = Some(UndoGroup {
            tx_id,
            label_id,
            entries: Vec::new(),
            timestamp_ms: now_ms,
            estimated_bytes: core::mem::size_of::<UndoGroup>(),
        });
        Ok(tx_id)
    }

    pub fn record(&mut self, op: ReversibleOp) -> Result<(), UndoError> {
        self.record_entry(UndoEntry::Op(op))
    }

    pub fn record_entry(&mut self, entry: UndoEntry) -> Result<(), UndoError> {
        match self.active_tx.as_mut() {
            Some(group) => {
                group.estimated_bytes = group
                    .estimated_bytes
                    .saturating_add(entry.estimated_bytes());
                group.entries.push(entry);
                self.state_id = self.state_id.wrapping_add(1);
                Ok(())
            }
            None => Err(UndoError::NoActiveTransaction),
        }
    }

    fn clear_future(&mut self) {
        if let SaveCheckpoint::AtTx(saved_id) = self.save_checkpoint {
            if self.future.iter().any(|g| g.tx_id == saved_id) {
                self.save_checkpoint = SaveCheckpoint::Lost;
            }
        }
        for dropped in self.future.drain(..) {
            self.estimated_bytes = self.estimated_bytes.saturating_sub(dropped.estimated_bytes);
        }
    }

    fn evict_past_for(&mut self, incoming_bytes: usize) {
        while !self.past.is_empty()
            && (self.past.len() >= self.max_groups
                || self.estimated_bytes.saturating_add(incoming_bytes) > self.max_bytes)
        {
            if let Some(evicted) = self.past.pop_front() {
                self.estimated_bytes = self.estimated_bytes.saturating_sub(evicted.estimated_bytes);
                self.evicted_count = self.evicted_count.saturating_add(1);
                if matches!(self.save_checkpoint, SaveCheckpoint::Initial)
                    || matches!(self.save_checkpoint, SaveCheckpoint::AtTx(id) if id == evicted.tx_id)
                {
                    self.save_checkpoint = SaveCheckpoint::Lost;
                }
            }
        }
    }

    pub fn commit_tx(&mut self) -> Result<Option<u64>, UndoError> {
        let Some(mut group) = self.active_tx.take() else {
            return Err(UndoError::NoActiveTransaction);
        };
        if group.entries.is_empty() {
            return Ok(None);
        }
        group.estimated_bytes = UndoGroup::compute_bytes(&group.entries);
        let tx_id = group.tx_id;
        self.clear_future();
        if group.estimated_bytes > self.max_bytes {
            return Ok(None);
        }
        self.evict_past_for(group.estimated_bytes);
        self.estimated_bytes = self.estimated_bytes.saturating_add(group.estimated_bytes);
        self.past.push_back(group);
        self.sealed = false;
        self.state_id = self.state_id.wrapping_add(1);
        Ok(Some(tx_id))
    }

    /// Records a single continuous edit with `UNDO_COALESCE_WINDOW_MS` (`1000 ms`) coalescing.
    pub fn record_coalesced(
        &mut self,
        label_id: u16,
        op: ReversibleOp,
        now_ms: u64,
    ) -> Result<bool, UndoError> {
        self.record_entry_coalesced(label_id, UndoEntry::Op(op), now_ms)
    }

    /// Records an [`UndoEntry`] with `UNDO_COALESCE_WINDOW_MS` (`1000 ms`) coalescing.
    pub fn record_entry_coalesced(
        &mut self,
        label_id: u16,
        entry: UndoEntry,
        now_ms: u64,
    ) -> Result<bool, UndoError> {
        if self.active_tx.is_some() {
            self.record_entry(entry)?;
            return Ok(false);
        }
        let can_coalesce = self.past.back().is_some_and(|last| {
            let at_saved_boundary =
                matches!(self.save_checkpoint, SaveCheckpoint::AtTx(id) if id == last.tx_id);
            !at_saved_boundary
                && !self.sealed
                && last.label_id == label_id
                && last.entries.len() == 1
                && now_ms >= last.timestamp_ms
                && now_ms.saturating_sub(last.timestamp_ms) <= UNDO_COALESCE_WINDOW_MS
        });
        if can_coalesce {
            if let Some(last) = self.past.back_mut() {
                if let Some(prev_entry) = last.entries.first_mut() {
                    if prev_entry.try_coalesce(&entry) {
                        last.timestamp_ms = now_ms;
                        self.clear_future();
                        self.state_id = self.state_id.wrapping_add(1);
                        return Ok(true);
                    }
                }
            }
        }
        self.begin_tx_at(label_id, now_ms)?;
        self.record_entry(entry)?;
        let _ = self.commit_tx()?;
        Ok(false)
    }

    pub fn rollback_tx_entries(&mut self) -> Result<Vec<UndoEntry>, UndoError> {
        let Some(mut group) = self.active_tx.take() else {
            return Err(UndoError::NoActiveTransaction);
        };
        group.entries.reverse();
        if !group.entries.is_empty() {
            self.state_id = self.state_id.wrapping_add(1);
        }
        Ok(group.entries)
    }

    pub fn rollback_tx(&mut self) -> Result<Vec<ReversibleOp>, UndoError> {
        let entries = self.rollback_tx_entries()?;
        Ok(entries
            .into_iter()
            .filter_map(|e| match e {
                UndoEntry::Op(op) => Some(op),
                _ => None,
            })
            .collect())
    }

    pub fn undo_entries(&mut self) -> Option<Vec<UndoEntry>> {
        if self.active_tx.is_some() {
            return None;
        }
        let group = self.past.pop_back()?;
        let mut inverse_order = group.entries.clone();
        inverse_order.reverse();
        self.future.push(group);
        self.sealed = true;
        self.state_id = self.state_id.wrapping_add(1);
        Some(inverse_order)
    }

    pub fn undo(&mut self) -> Option<Vec<ReversibleOp>> {
        let entries = self.undo_entries()?;
        Some(
            entries
                .into_iter()
                .filter_map(|e| match e {
                    UndoEntry::Op(op) => Some(op),
                    _ => None,
                })
                .collect(),
        )
    }

    pub fn redo_entries(&mut self) -> Option<Vec<UndoEntry>> {
        if self.active_tx.is_some() {
            return None;
        }
        let group = self.future.pop()?;
        let forward_order = group.entries.clone();
        if self.past.len() >= self.max_groups {
            if let Some(evicted) = self.past.pop_front() {
                self.estimated_bytes = self.estimated_bytes.saturating_sub(evicted.estimated_bytes);
                if matches!(self.save_checkpoint, SaveCheckpoint::Initial)
                    || matches!(self.save_checkpoint, SaveCheckpoint::AtTx(id) if id == evicted.tx_id)
                {
                    self.save_checkpoint = SaveCheckpoint::Lost;
                }
            }
        }
        self.past.push_back(group);
        self.state_id = self.state_id.wrapping_add(1);
        Some(forward_order)
    }

    pub fn redo(&mut self) -> Option<Vec<ReversibleOp>> {
        let entries = self.redo_entries()?;
        Some(
            entries
                .into_iter()
                .filter_map(|e| match e {
                    UndoEntry::Op(op) => Some(op),
                    _ => None,
                })
                .collect(),
        )
    }

    /// Marks the current undo position as cleanly persisted on disk (`is_dirty() == false`).
    pub fn mark_saved(&mut self) {
        self.save_checkpoint = match self.past.back() {
            Some(group) => SaveCheckpoint::AtTx(group.tx_id),
            None => SaveCheckpoint::Initial,
        };
    }

    /// Returns `true` when unsaved edits exist relative to the last [`Self::mark_saved`] point.
    #[inline]
    pub fn is_dirty(&self) -> bool {
        match self.save_checkpoint {
            SaveCheckpoint::Initial => !self.past.is_empty(),
            SaveCheckpoint::AtTx(saved_id) => self.past.back().map(|g| g.tx_id) != Some(saved_id),
            SaveCheckpoint::Lost => true,
        }
    }

    /// Returns the count of evicted undo groups.
    pub fn evicted_count(&self) -> u64 {
        self.evicted_count
    }

    /// Seals the undo log, preventing the next edit from coalescing into the top entry.
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// Touches the undo log, bumping the state ID and marking it dirty.
    /// This prevents coalescing of subsequent edits into the top group.
    pub fn touch(&mut self) {
        self.clear_redo();
        self.state_id = self.state_id.wrapping_add(1);
        self.sealed = true;
        self.save_checkpoint = SaveCheckpoint::Lost;
    }

    /// Clears the redo stack.
    pub fn clear_redo(&mut self) {
        for group in self.future.drain(..) {
            self.estimated_bytes = self.estimated_bytes.saturating_sub(group.estimated_bytes);
        }
    }

    /// Returns the current state ID, which increments on every mutating
    /// record/commit/undo/redo/rollback/`touch` operation.
    pub fn state_id(&self) -> u64 {
        self.state_id
    }

    /// Monotonically bumps the state ID for non-undoable persisted mutations so stale
    /// save completions (`mark_saved_at` / `mark_clean_at`) cannot clear dirty state.
    pub fn bump_state_id(&mut self) {
        self.state_id = self.state_id.wrapping_add(1);
        self.save_checkpoint = SaveCheckpoint::Lost;
    }

    /// Marks the log clean at a saved state ID, only clearing the dirty flag if
    /// `self.state_id == saved_state_id`, preventing background-save races.
    pub fn mark_clean_at(&mut self, saved_state_id: u64) {
        if self.state_id == saved_state_id {
            self.mark_saved();
        }
    }

    #[inline]
    pub fn estimated_bytes(&self) -> usize {
        self.estimated_bytes
    }

    #[inline]
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    #[inline]
    pub fn undo_len(&self) -> usize {
        self.past.len()
    }

    #[inline]
    pub fn redo_len(&self) -> usize {
        self.future.len()
    }

    #[inline]
    pub fn has_active_tx(&self) -> bool {
        self.active_tx.is_some()
    }
}

impl Default for UndoLog {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct AppSnapshot {
    pub revision: u64,
    pub project_name: String,
    pub dirty: bool,
    pub dirty_scenes_mask: u16,
    pub focus: FocusContext,
    pub active_screen: ScreenId,
    pub previous_screen: ScreenId,
    pub utility_tab: UtilityTab,
    pub playing: bool,
    pub bpm_x100: u16,
    pub swing_pct: u8,
    pub selected_track_gain_milli: u16,
    pub selected_track_muted: bool,
    pub rack_layer_view: bool,
    pub shift_held: bool,
    pub knobs: [KnobParam; KNOB_COUNT],
    pub config: PlatformConfig,
    pub touch_cal: Option<TouchCalState>,
    pub power_sheet_open: bool,
    pub pending_exit: Option<ExitRequest>,
    pub toast: Option<String>,
    pub undo_depth: usize,
    pub redo_depth: usize,
    pub racks: Arc<[RackModel; RACK_COUNT]>,
    pub global_buses: GlobalBusesModel,
    pub send_a_vol: u8,
    pub send_b_vol: u8,
    pub master_vol: u8,
    pub send_a_post: bool,
    pub send_b_post: bool,
    pub motion_rec_armed: bool,
    pub fx_picker: FxPickerSheetState,
    pub sample_browser: SampleBrowserState,
    pub project_browser: ProjectBrowserState,
    pub offline_render: OfflineRenderConfig,
    pub fx_presets: Vec<PresetEntry>,
    pub touch_strip: TouchStripConfig,
    pub scale_chord: ScaleChordConfig,
    pub midi_profile: MidiControllerProfile,
    pub mixer_level: MixerLevel,
    pub pattern_launch_scope: PatternLaunchScope,
    pub arm_mute_latch: ArmMuteLatchState,
    pub arranger: ArrangerState,
    pub wave_edit: WaveEditState,
    pub prophet6: Prophet6State,
    pub clap_catalog: Vec<ClapPluginDescriptor>,
    pub clap_slots: BTreeMap<FxSlotTarget, ClapSlotRecord>,
    pub context_sheet: ContextSheetState,
    pub panic_epoch: u64,
    pub pro_dj_link: ProDjLinkConfig,
    pub midi: MidiConfig,
    pub last_error: Option<ModelError>,
    pub launch_mode: LaunchMode,
    pub storage_lease: StorageLease,
    pub last_prj_report: Option<PrjCompatReport>,
}

/// Builds the combined `FxPickerSheet` catalog across `[ALL | STOCK | STUDIO | PLUGIN]`,
/// including all 26 built-in Stock/Studio FX and all registered CLAP Instruments & Effects.
pub fn filter_fx_picker_catalog(
    clap_catalog: &[ClapPluginDescriptor],
    tab: FxPickerTab,
    category: FxCategoryChip,
) -> Vec<FxPickerCatalogEntry> {
    let mut out: Vec<FxPickerCatalogEntry> = Vec::new();
    if tab != FxPickerTab::Plugin {
        for entry in filter_builtin_fx_catalog(tab, category) {
            out.push(FxPickerCatalogEntry::from(entry));
        }
    }
    if (tab == FxPickerTab::All || tab == FxPickerTab::Plugin)
        && (category == FxCategoryChip::All || category == FxCategoryChip::Utility)
    {
        for desc in clap_catalog {
            out.push(FxPickerCatalogEntry::from(desc));
        }
    }
    out
}

impl AppSnapshot {
    /// Returns the highest-priority active modal overlay, if any.
    pub fn active_modal(&self) -> Option<ModalSnapshot> {
        if self.power_sheet_open {
            Some(ModalSnapshot::PowerSheet)
        } else if self.fx_picker.open {
            Some(ModalSnapshot::FxPicker)
        } else if self.context_sheet.open {
            Some(ModalSnapshot::ContextSheet)
        } else {
            self.toast
                .as_ref()
                .map(|msg| ModalSnapshot::Toast(msg.clone()))
        }
    }

    /// Returns the filtered `FxPickerSheet` catalog including built-in Stock/Studio FX
    /// and registered CLAP Instruments & Effects.
    pub fn fx_picker_catalog(
        &self,
        tab: FxPickerTab,
        category: FxCategoryChip,
    ) -> Vec<FxPickerCatalogEntry> {
        filter_fx_picker_catalog(&self.clap_catalog, tab, category)
    }

    /// Returns entries for the currently active `fx_picker.(tab, category)` filter.
    pub fn active_fx_picker_entries(&self) -> Vec<FxPickerCatalogEntry> {
        filter_fx_picker_catalog(
            &self.clap_catalog,
            self.fx_picker.tab,
            self.fx_picker.category,
        )
    }
}

fn default_racks_arc() -> Arc<[RackModel; RACK_COUNT]> {
    let vec: Vec<RackModel> = (0..RACK_COUNT).map(RackModel::new).collect();
    let boxed: Result<Box<[RackModel; RACK_COUNT]>, _> = vec.into_boxed_slice().try_into();
    match boxed {
        Ok(b) => Arc::from(b),
        Err(_) => Arc::new(core::array::from_fn(RackModel::new)),
    }
}

fn track_fx_target_for_focus(rack: RackId, track: TrackId, slot: u8) -> sp16_core::FxSlotTarget {
    FxSlotTarget::Track {
        rack,
        track,
        slot: slot.min((TRACK_FX_SLOT_COUNT - 1) as u8),
    }
    .to_core_target()
}

fn sync_track_fx_target_for_focus(
    current: sp16_core::FxSlotTarget,
    rack: RackId,
    track: TrackId,
) -> sp16_core::FxSlotTarget {
    match current {
        sp16_core::FxSlotTarget::Track { slot, .. } => {
            track_fx_target_for_focus(rack, track, slot.get())
        }
        other => other,
    }
}

#[derive(Clone, Debug)]
pub struct AppModel {
    project_name: String,
    created_unix_ms: u64,
    saved_unix_ms: u64,
    dirty_scenes_mask: u16,
    project_dirty: bool,
    loaded_bundle_origin: Option<(PathBuf, [u8; 32])>,
    source_prj_bytes: Option<Vec<u8>>,
    unknown_project_fields: Vec<(String, CborValue)>,
    focus: FocusContext,
    active_screen: ScreenId,
    previous_screen: ScreenId,
    utility_tab: UtilityTab,
    playing: bool,
    bpm_x100: u16,
    swing_pct: u8,
    racks: Arc<[RackModel; RACK_COUNT]>,
    global_buses: GlobalBusesModel,
    send_a_vol: u8,
    send_b_vol: u8,
    master_vol: u8,
    send_a_post: bool,
    send_b_post: bool,
    motion_rec_armed: bool,
    fx_picker: FxPickerSheetState,
    sample_browser: SampleBrowserState,
    project_browser: ProjectBrowserState,
    offline_render: OfflineRenderConfig,
    fx_presets: Vec<PresetEntry>,
    touch_strip: TouchStripConfig,
    scale_chord: ScaleChordConfig,
    midi_profile: MidiControllerProfile,
    mixer_level: MixerLevel,
    pattern_launch_scope: PatternLaunchScope,
    arm_mute_latch: ArmMuteLatchState,
    arranger: ArrangerState,
    wave_edit: WaveEditState,
    prophet6: Prophet6State,
    xy_fx: XyFxParams,
    clap_catalog: Vec<ClapPluginDescriptor>,
    clap_slots: BTreeMap<FxSlotTarget, ClapSlotRecord>,
    clap_quarantine_reasons: BTreeMap<FxSlotTarget, String>,
    context_sheet: ContextSheetState,
    panic_epoch: u64,
    pattern_clear_epoch: u64,
    pro_dj_link: ProDjLinkConfig,
    afs: AfsSettings,
    soft_limiter: bool,
    play_arrangement: bool,
    pattern_quantize: u8,
    pad_quantize: u8,
    rec_quantize: u8,
    pad_starts_sequence: bool,
    headphone_volume: f32,
    monitor_volume: f32,
    sample_pool: Vec<SampleRef>,
    midi: MidiConfig,
    last_error: Option<ModelError>,
    launch_mode: LaunchMode,
    storage_lease: StorageLease,
    last_prj_report: Option<PrjCompatReport>,
    rack_layer_view: bool,
    shift_held: bool,
    knobs: [KnobParam; KNOB_COUNT],
    config: PlatformConfig,
    touch_cal: Option<TouchCalState>,
    power_sheet: PowerSheetState,
    toast: Option<String>,
    revision: u64,
    persisted_revision: u64,
    undo_log: UndoLog,
}

impl AppModel {
    pub fn new() -> Self {
        Self::with_config(PlatformConfig::default())
    }

    pub fn with_config(mut config: PlatformConfig) -> Self {
        config.backlight_level = config
            .backlight_level
            .clamp(MIN_BACKLIGHT_LEVEL, MAX_BACKLIGHT_LEVEL);
        config.led_dimmer = config.led_dimmer.clamp(MIN_LED_DIMMER, MAX_LED_DIMMER);
        Self {
            project_name: DEFAULT_PROJECT_NAME.to_owned(),
            created_unix_ms: 0,
            saved_unix_ms: 0,
            dirty_scenes_mask: u16::MAX,
            project_dirty: true,
            loaded_bundle_origin: None,
            source_prj_bytes: None,
            unknown_project_fields: Vec::new(),
            focus: FocusContext::default(),
            active_screen: ScreenId::Home,
            previous_screen: ScreenId::Home,
            utility_tab: UtilityTab::Audio,
            playing: false,
            bpm_x100: DEFAULT_BPM_X100,
            swing_pct: DEFAULT_SWING_PCT,
            racks: default_racks_arc(),
            global_buses: GlobalBusesModel::new(),
            send_a_vol: DEFAULT_BUS_VOL,
            send_b_vol: DEFAULT_BUS_VOL,
            master_vol: DEFAULT_BUS_VOL,
            send_a_post: true,
            send_b_post: true,
            motion_rec_armed: false,
            fx_picker: FxPickerSheetState::default(),
            sample_browser: SampleBrowserState::default(),
            project_browser: ProjectBrowserState::default(),
            offline_render: OfflineRenderConfig::new(),
            fx_presets: Vec::new(),
            touch_strip: TouchStripConfig::new(),
            scale_chord: ScaleChordConfig::new(),
            midi_profile: MidiControllerProfile::default(),
            mixer_level: MixerLevel::Racks1To16,
            pattern_launch_scope: PatternLaunchScope::All,
            arm_mute_latch: ArmMuteLatchState::default(),
            arranger: ArrangerState::new(),
            wave_edit: WaveEditState::default(),
            prophet6: Prophet6State::new(),
            xy_fx: XyFxParams::default(),
            clap_catalog: Vec::new(),
            clap_slots: BTreeMap::new(),
            clap_quarantine_reasons: BTreeMap::new(),
            context_sheet: ContextSheetState::new(),
            panic_epoch: 0,
            pattern_clear_epoch: 0,
            pro_dj_link: ProDjLinkConfig::new(),
            afs: AfsSettings::new(),
            soft_limiter: false,
            play_arrangement: false,
            pattern_quantize: 0,
            pad_quantize: 1,
            rec_quantize: 0,
            pad_starts_sequence: false,
            headphone_volume: 1.0,
            monitor_volume: 1.0,
            sample_pool: Vec::new(),
            midi: MidiConfig::new(),
            last_error: None,
            launch_mode: LaunchMode::Concurrent,
            storage_lease: StorageLease::new(),
            last_prj_report: None,
            rack_layer_view: false,
            shift_held: false,
            knobs: DEFAULT_HOME_KNOBS,
            config,
            touch_cal: None,
            power_sheet: PowerSheetState::default(),
            toast: None,
            revision: 0,
            persisted_revision: 0,
            undo_log: UndoLog::new(),
        }
    }

    pub(crate) fn from_loaded_bundle(
        project_name: String,
        created_unix_ms: u64,
        saved_unix_ms: u64,
        project: bundle::DecodedProjectData,
        racks_vec: Vec<RackModel>,
    ) -> Self {
        let boxed: Result<Box<[RackModel; RACK_COUNT]>, _> =
            racks_vec.into_boxed_slice().try_into();
        let racks_arc = match boxed {
            Ok(b) => Arc::from(b),
            Err(_) => default_racks_arc(),
        };
        let mut model = Self::new();
        model.project_name = project_name;
        model.created_unix_ms = created_unix_ms;
        model.saved_unix_ms = saved_unix_ms;
        model.bpm_x100 = project.bpm_x100.clamp(MIN_BPM_X100, MAX_BPM_X100);
        model.swing_pct = project.swing_pct.min(MAX_SWING_PCT);
        model.knobs[SWING_KNOB_COL].value = model.swing_pct as i32;
        model.focus.focused_rack = project.focused_rack;
        model.focus.selected_track = project.selected_track;
        model.sample_browser.target =
            SoundTarget::new(project.focused_rack, project.selected_track);
        model.pattern_launch_scope = project.pattern_launch_scope;
        model.mixer_level = project.mixer_level;
        model.global_buses = project.global_buses;
        model.send_a_vol = project.send_a_vol.min(MAX_BUS_VOL);
        model.send_b_vol = project.send_b_vol.min(MAX_BUS_VOL);
        model.master_vol = project.master_vol.min(MAX_BUS_VOL);
        model.send_a_post = project.send_a_post;
        model.send_b_post = project.send_b_post;
        model.arranger = project.arranger;
        model.prophet6 = project.prophet6;
        model.prophet6.pin133_locked_zero = true;
        model.xy_fx = project.xy_fx;
        model.clap_slots = project.clap_slots;
        model.launch_mode = project.launch_mode;
        model.touch_strip = project.touch_strip;
        model.scale_chord = project.scale_chord;
        model.midi_profile = project.midi_profile;
        model.pro_dj_link = project.pro_dj_link;
        model.afs = project.afs;
        model.soft_limiter = project.soft_limiter;
        model.play_arrangement = project.play_arrangement;
        model.pattern_quantize = project.pattern_quantize;
        model.pad_quantize = project.pad_quantize;
        model.rec_quantize = project.rec_quantize;
        model.pad_starts_sequence = project.pad_starts_sequence;
        model.headphone_volume = project.headphone_volume;
        model.monitor_volume = project.monitor_volume;
        model.sample_pool = project.sample_pool;
        model.offline_render = project.offline_render;
        model.unknown_project_fields = project.unknown_fields;
        model.source_prj_bytes = project.source_prj_bytes;
        model.racks = racks_arc;
        let loaded_slot = model.racks[model.focus.focused_rack.index()].tracks
            [model.focus.selected_track.index()]
        .selected_fx_slot;
        model.focus.selected_fx_slot = track_fx_target_for_focus(
            model.focus.focused_rack,
            model.focus.selected_track,
            loaded_slot,
        );
        model.dirty_scenes_mask = 0;
        model.project_dirty = false;
        model.undo_log.mark_saved();
        model
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_imported_prj_state(
        &mut self,
        project_name: String,
        bpm_x100: u16,
        swing_pct: u8,
        focused_rack: RackId,
        selected_track: TrackId,
        master_volume: f32,
        racks_vec: Vec<RackModel>,
        launch_mode: LaunchMode,
    ) {
        let boxed: Result<Box<[RackModel; RACK_COUNT]>, _> =
            racks_vec.into_boxed_slice().try_into();
        let racks_arc = match boxed {
            Ok(b) => Arc::from(b),
            Err(_) => default_racks_arc(),
        };
        self.project_name = project_name;
        self.bpm_x100 = bpm_x100.clamp(MIN_BPM_X100, MAX_BPM_X100);
        self.swing_pct = swing_pct.min(MAX_SWING_PCT);
        self.focus.focused_rack = focused_rack;
        self.focus.selected_track = selected_track;
        self.sample_browser.target = SoundTarget::new(focused_rack, selected_track);
        self.global_buses.master_volume =
            finite_clamp(master_volume, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
        self.master_vol = linear_to_bus_vol_u8(self.global_buses.master_volume);
        self.send_a_vol = linear_to_bus_vol_u8(self.global_buses.send_a_return);
        self.send_b_vol = linear_to_bus_vol_u8(self.global_buses.send_b_return);
        self.racks = racks_arc;
        let imported_slot =
            self.racks[focused_rack.index()].tracks[selected_track.index()].selected_fx_slot;
        self.focus.selected_fx_slot =
            track_fx_target_for_focus(focused_rack, selected_track, imported_slot);
        self.launch_mode = launch_mode;
        self.loaded_bundle_origin = None;
        self.dirty_scenes_mask = u16::MAX;
        self.persisted_revision = self.persisted_revision.wrapping_add(1);
        self.undo_log.bump_state_id();
        self.project_dirty = true;
        self.persisted_revision = self.persisted_revision.wrapping_add(1);
        self.undo_log.bump_state_id();
        self.prophet6.pin133_locked_zero = true;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_imported_prj_extras(
        &mut self,
        arranger: Option<ArrangerState>,
        afs_enabled: Option<bool>,
        afs_owner: Option<Prophet6Owner>,
        send_fx0: Option<FxSlotState>,
        master_fx0: Option<FxSlotState>,
        send_a_vol: Option<u8>,
        midi_clock_rx: Option<bool>,
        midi_clock_tx: Option<bool>,
    ) {
        if let Some(arr) = arranger {
            self.arranger = arr;
        }
        if let Some(enabled) = afs_enabled {
            self.prophet6.bypassed = !enabled;
        }
        if let Some(owner) = afs_owner {
            self.prophet6.owner = owner;
        }
        self.prophet6.pin133_locked_zero = true;
        if let Some(slot) = send_fx0 {
            self.global_buses.send_a_fx[0] = slot;
        }
        if let Some(slot) = master_fx0 {
            self.global_buses.master_fx[0] = slot;
        }
        if let Some(vol) = send_a_vol {
            self.apply_global_bus_volume(0, vol);
        }
        if let Some(rx) = midi_clock_rx {
            self.midi.clock_rx = rx;
        }
        if let Some(tx) = midi_clock_tx {
            self.midi.clock_tx = tx;
        }
    }

    #[inline]
    pub fn project_name(&self) -> &str {
        &self.project_name
    }

    #[inline]
    pub fn created_unix_ms(&self) -> u64 {
        self.created_unix_ms
    }

    #[inline]
    pub fn saved_unix_ms(&self) -> u64 {
        self.saved_unix_ms
    }

    #[inline]
    pub fn focus(&self) -> &FocusContext {
        &self.focus
    }

    #[inline]
    pub fn active_screen(&self) -> ScreenId {
        self.active_screen
    }

    #[inline]
    pub fn previous_screen(&self) -> ScreenId {
        self.previous_screen
    }

    #[inline]
    pub fn utility_tab(&self) -> UtilityTab {
        self.utility_tab
    }

    #[inline]
    pub fn bpm_x100(&self) -> u16 {
        self.bpm_x100
    }

    #[inline]
    pub fn swing_pct(&self) -> u8 {
        self.swing_pct
    }

    #[inline]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    #[inline]
    pub fn racks(&self) -> &[RackModel; RACK_COUNT] {
        &self.racks
    }

    #[inline]
    pub fn rack(&self, rack: RackId) -> &RackModel {
        &self.racks[rack.index()]
    }

    pub fn rack_mut(&mut self, rack: RackId) -> &mut RackModel {
        let racks = Arc::make_mut(&mut self.racks);
        self.dirty_scenes_mask |= 1u16 << rack.index();
        self.persisted_revision = self.persisted_revision.wrapping_add(1);
        self.undo_log.bump_state_id();
        self.revision = self.revision.wrapping_add(1);
        &mut racks[rack.index()]
    }

    #[inline]
    pub fn track(&self, rack: RackId, track: TrackId) -> &TrackModel {
        &self.racks[rack.index()].tracks[track.index()]
    }

    pub fn track_mut(&mut self, rack: RackId, track: TrackId) -> &mut TrackModel {
        let racks = Arc::make_mut(&mut self.racks);
        self.dirty_scenes_mask |= 1u16 << rack.index();
        self.persisted_revision = self.persisted_revision.wrapping_add(1);
        self.undo_log.bump_state_id();
        self.revision = self.revision.wrapping_add(1);
        &mut racks[rack.index()].tracks[track.index()]
    }

    pub fn set_track_sample_id(&mut self, rack: RackId, track: TrackId, sample_id: Option<String>) {
        if let Some(ref id) = sample_id {
            if !is_safe_rel_asset_path(id) {
                return;
            }
        }
        let racks = Arc::make_mut(&mut self.racks);
        racks[rack.index()].tracks[track.index()].sample_id = sample_id;
        self.dirty_scenes_mask |= 1u16 << rack.index();
        self.persisted_revision = self.persisted_revision.wrapping_add(1);
        self.undo_log.bump_state_id();
        self.revision = self.revision.wrapping_add(1);
    }

    #[inline]
    pub fn global_buses(&self) -> &GlobalBusesModel {
        &self.global_buses
    }

    #[inline]
    pub fn send_a_vol(&self) -> u8 {
        self.send_a_vol
    }

    #[inline]
    pub fn send_b_vol(&self) -> u8 {
        self.send_b_vol
    }

    #[inline]
    pub fn send_a_post(&self) -> bool {
        self.send_a_post
    }

    #[inline]
    pub fn send_b_post(&self) -> bool {
        self.send_b_post
    }

    #[inline]
    pub fn motion_rec_armed(&self) -> bool {
        self.motion_rec_armed
    }

    #[inline]
    pub fn master_vol(&self) -> u8 {
        self.master_vol
    }

    pub fn fx_slot(&self, target: FxSlotTarget) -> Option<&FxSlotState> {
        match target {
            FxSlotTarget::Track { rack, track, slot } => self.racks[rack.index()].tracks
                [track.index()]
            .fx_slots
            .get(slot as usize),
            FxSlotTarget::Rack { rack, slot } => {
                self.racks[rack.index()].fx_slots.get(slot as usize)
            }
            FxSlotTarget::SendA { slot } => self.global_buses.send_a_fx.get(slot as usize),
            FxSlotTarget::SendB { slot } => self.global_buses.send_b_fx.get(slot as usize),
            FxSlotTarget::Master { slot } => self.global_buses.master_fx.get(slot as usize),
        }
    }

    #[inline]
    pub fn fx_picker(&self) -> &FxPickerSheetState {
        &self.fx_picker
    }

    #[inline]
    pub fn sample_browser(&self) -> &SampleBrowserState {
        &self.sample_browser
    }

    #[inline]
    pub fn mixer_level(&self) -> MixerLevel {
        self.mixer_level
    }

    #[inline]
    pub fn pattern_launch_scope(&self) -> PatternLaunchScope {
        self.pattern_launch_scope
    }

    #[inline]
    pub fn arm_mute_latch(&self) -> &ArmMuteLatchState {
        &self.arm_mute_latch
    }

    #[inline]
    pub fn track_gain_milli(&self, rack: RackId, track: TrackId) -> u16 {
        self.racks[rack.index()].tracks[track.index()].gain_milli()
    }

    #[inline]
    pub fn track_muted(&self, rack: RackId, track: TrackId) -> bool {
        self.racks[rack.index()].tracks[track.index()].mute
    }

    #[inline]
    pub fn rack_layer_view(&self) -> bool {
        self.rack_layer_view
    }

    #[inline]
    pub fn shift_held(&self) -> bool {
        self.shift_held
    }

    #[inline]
    pub fn knobs(&self) -> &[KnobParam; KNOB_COUNT] {
        &self.knobs
    }

    #[inline]
    pub fn config(&self) -> &PlatformConfig {
        &self.config
    }

    #[inline]
    pub fn touch_cal(&self) -> Option<&TouchCalState> {
        self.touch_cal.as_ref()
    }

    #[inline]
    pub fn power_sheet(&self) -> PowerSheetState {
        self.power_sheet
    }

    #[inline]
    pub fn toast(&self) -> Option<&str> {
        self.toast.as_deref()
    }

    #[inline]
    pub fn undo_log(&self) -> &UndoLog {
        &self.undo_log
    }

    #[inline]
    pub fn arranger(&self) -> &ArrangerState {
        &self.arranger
    }

    #[inline]
    pub fn wave_edit(&self) -> &WaveEditState {
        &self.wave_edit
    }

    #[inline]
    pub fn prophet6(&self) -> &Prophet6State {
        &self.prophet6
    }

    #[inline]
    pub fn xy_fx(&self) -> &XyFxParams {
        &self.xy_fx
    }

    #[inline]
    pub fn clap_catalog(&self) -> &[ClapPluginDescriptor] {
        &self.clap_catalog
    }

    #[inline]
    pub fn clap_slots(&self) -> &BTreeMap<FxSlotTarget, ClapSlotRecord> {
        &self.clap_slots
    }

    #[inline]
    pub fn clap_slot(&self, target: FxSlotTarget) -> Option<&ClapSlotRecord> {
        self.clap_slots.get(&target)
    }

    #[inline]
    pub fn clap_quarantine_reason(&self, target: FxSlotTarget) -> Option<&str> {
        self.clap_quarantine_reasons
            .get(&target)
            .map(String::as_str)
    }

    #[inline]
    pub fn context_sheet(&self) -> &ContextSheetState {
        &self.context_sheet
    }

    #[inline]
    pub fn panic_epoch(&self) -> u64 {
        self.panic_epoch
    }

    #[inline]
    pub fn pattern_clear_epoch(&self) -> u64 {
        self.pattern_clear_epoch
    }

    #[inline]
    pub fn pro_dj_link(&self) -> &ProDjLinkConfig {
        &self.pro_dj_link
    }

    #[inline]
    pub fn afs(&self) -> &AfsSettings {
        &self.afs
    }

    #[inline]
    pub fn soft_limiter(&self) -> bool {
        self.soft_limiter
    }

    #[inline]
    pub fn play_arrangement(&self) -> bool {
        self.play_arrangement
    }

    #[inline]
    pub fn pattern_quantize(&self) -> u8 {
        self.pattern_quantize
    }

    #[inline]
    pub fn pad_quantize(&self) -> u8 {
        self.pad_quantize
    }

    #[inline]
    pub fn rec_quantize(&self) -> u8 {
        self.rec_quantize
    }

    #[inline]
    pub fn pad_starts_sequence(&self) -> bool {
        self.pad_starts_sequence
    }

    #[inline]
    pub fn headphone_volume(&self) -> f32 {
        self.headphone_volume
    }

    #[inline]
    pub fn monitor_volume(&self) -> f32 {
        self.monitor_volume
    }

    #[inline]
    pub fn sample_pool(&self) -> &[SampleRef] {
        &self.sample_pool
    }

    pub fn set_afs(&mut self, afs: AfsSettings) {
        self.afs = afs;
    }
    pub fn set_soft_limiter(&mut self, value: bool) {
        self.soft_limiter = value;
    }
    pub fn set_play_arrangement(&mut self, value: bool) {
        self.play_arrangement = value;
    }
    pub fn set_pattern_quantize(&mut self, value: u8) {
        self.pattern_quantize = value;
    }
    pub fn set_pad_quantize(&mut self, value: u8) {
        self.pad_quantize = value;
    }
    pub fn set_rec_quantize(&mut self, value: u8) {
        self.rec_quantize = value;
    }
    pub fn set_pad_starts_sequence(&mut self, value: bool) {
        self.pad_starts_sequence = value;
    }
    pub fn set_headphone_volume(&mut self, value: f32) {
        self.headphone_volume = value;
    }
    pub fn set_monitor_volume(&mut self, value: f32) {
        self.monitor_volume = value;
    }
    pub fn set_sample_pool(&mut self, value: Vec<SampleRef>) {
        self.sample_pool = value;
    }

    #[inline]
    pub fn midi(&self) -> &MidiConfig {
        &self.midi
    }

    #[inline]
    pub fn last_error(&self) -> Option<ModelError> {
        self.last_error
    }

    #[inline]
    pub fn launch_mode(&self) -> LaunchMode {
        self.launch_mode
    }

    #[inline]
    pub fn storage_lease(&self) -> &StorageLease {
        &self.storage_lease
    }

    #[inline]
    pub fn last_prj_report(&self) -> Option<&PrjCompatReport> {
        self.last_prj_report.as_ref()
    }

    #[inline]
    pub fn dirty_scenes_mask(&self) -> u16 {
        self.dirty_scenes_mask
    }

    #[inline]
    pub const fn persisted_revision(&self) -> u64 {
        self.persisted_revision
    }

    #[inline]
    pub fn mark_scene_dirty(&mut self, rack: RackId) {
        self.dirty_scenes_mask |= 1u16 << rack.index();
        self.persisted_revision = self.persisted_revision.wrapping_add(1);
        self.undo_log.bump_state_id();
    }

    #[inline]
    pub fn mark_all_scenes_dirty(&mut self) {
        self.dirty_scenes_mask = u16::MAX;
        self.persisted_revision = self.persisted_revision.wrapping_add(1);
        self.undo_log.bump_state_id();
    }

    /// Marks the active project as cleanly persisted on disk (`is_dirty() == false`,
    /// `dirty_scenes_mask() == 0`). Call immediately after `AtomicFs::save_bundle` succeeds.
    #[inline]
    pub fn mark_saved(&mut self) {
        self.mark_saved_at(self.undo_log.state_id());
    }

    /// Marks the active project as cleanly persisted at `saved_state_id`, clearing
    /// `dirty_scenes_mask` / `project_dirty` ONLY when no newer edit occurred while the
    /// save was in flight.
    pub fn mark_saved_at(&mut self, saved_state_id: u64) {
        self.undo_log.mark_clean_at(saved_state_id);
        if self.undo_log.state_id() == saved_state_id {
            self.dirty_scenes_mask = 0;
            self.project_dirty = false;
        }
    }

    /// Marks the active project clean ONLY when BOTH the undo state ID and the monotonic
    /// `persisted_revision` captured when the save began are still current.
    pub fn mark_saved_if_unchanged(&mut self, saved_state_id: u64, saved_persisted_rev: u64) {
        self.undo_log.mark_clean_at(saved_state_id);
        if self.undo_log.state_id() == saved_state_id
            && self.persisted_revision == saved_persisted_rev
        {
            self.dirty_scenes_mask = 0;
            self.project_dirty = false;
        }
    }

    /// Records the saved bundle origin at `bundle_path` with `manifest_sha256` and marks
    /// clean at `saved_state_id` (race-guarded like [`Self::mark_saved_at`]).
    pub fn mark_saved_bundle_at(
        &mut self,
        bundle_path: &Path,
        manifest_sha256: [u8; 32],
        saved_state_id: u64,
    ) {
        let canon =
            std::fs::canonicalize(bundle_path).unwrap_or_else(|_| bundle_path.to_path_buf());
        self.loaded_bundle_origin = Some((canon, manifest_sha256));
        self.mark_saved_at(saved_state_id);
    }

    /// Returns the canonical path and `manifest.cbor` SHA-256 of the bundle this model was loaded
    /// from (or most recently saved to via [`Self::mark_saved_at`]), if any.
    #[inline]
    pub fn loaded_bundle_origin(&self) -> Option<(&Path, [u8; 32])> {
        self.loaded_bundle_origin
            .as_ref()
            .map(|(p, sha)| (p.as_path(), *sha))
    }

    /// Sets or clears the bundle origin `(canonical_path, manifest_sha256)` used to gate
    /// incremental `scene-XX.cbor` reuse in [`AtomicFs::save_bundle`].
    pub fn set_loaded_bundle_origin(&mut self, origin: Option<(PathBuf, [u8; 32])>) {
        self.loaded_bundle_origin = origin;
    }

    /// Returns `true` when unsaved edits exist since creation or last [`Self::mark_saved`].
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.undo_log.is_dirty() || self.dirty_scenes_mask != 0 || self.project_dirty
    }

    #[inline]
    pub fn source_prj_bytes(&self) -> Option<&[u8]> {
        self.source_prj_bytes.as_deref()
    }

    pub fn set_source_prj_bytes(&mut self, bytes: Option<Vec<u8>>) {
        self.source_prj_bytes = bytes;
        self.persisted_revision = self.persisted_revision.wrapping_add(1);
        self.undo_log.bump_state_id();
    }

    #[inline]
    pub fn unknown_project_fields(&self) -> &[(String, CborValue)] {
        &self.unknown_project_fields
    }

    #[inline]
    pub fn touch_strip(&self) -> &TouchStripConfig {
        &self.touch_strip
    }

    #[inline]
    pub fn scale_chord(&self) -> &ScaleChordConfig {
        &self.scale_chord
    }

    #[inline]
    pub fn midi_profile(&self) -> &MidiControllerProfile {
        &self.midi_profile
    }

    #[inline]
    pub fn project_browser(&self) -> &ProjectBrowserState {
        &self.project_browser
    }

    #[inline]
    pub fn offline_render(&self) -> &OfflineRenderConfig {
        &self.offline_render
    }

    #[inline]
    pub fn fx_presets(&self) -> &[PresetEntry] {
        &self.fx_presets
    }

    /// Dispatches a reversible continuous command using `1000 ms` `UndoLog::record_entry_coalesced`
    /// grouping so rapid encoder/fader sweeps fold into a single Undo step.
    pub fn dispatch_coalesced(&mut self, cmd: Command, label_id: u16, now_ms: u64) {
        if self.pro_dj_link.stage_lock && Self::is_stage_locked_destructive(&cmd) {
            self.last_error = Some(ModelError::StageLockActive);
            self.toast = Some("STAGE LOCK ACTIVE — PROJECT LOAD BLOCKED".to_owned());
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        self.last_error = None;
        if let Some(entry) = self.build_reversible_entry(cmd.clone()) {
            self.apply_entry_after(&entry);
            let _ = self
                .undo_log
                .record_entry_coalesced(label_id, entry, now_ms);
            self.revision = self.revision.wrapping_add(1);
        } else {
            self.dispatch(cmd);
        }
    }

    /// Returns the combined `FxPickerSheet` catalog for `(tab, category)`,
    /// including all 21 built-in Stock/Studio FX and registered CLAP Instruments & Effects.
    pub fn fx_picker_catalog(
        &self,
        tab: FxPickerTab,
        category: FxCategoryChip,
    ) -> Vec<FxPickerCatalogEntry> {
        filter_fx_picker_catalog(&self.clap_catalog, tab, category)
    }

    /// Returns the entries for the currently active `fx_picker.(tab, category)` filter.
    pub fn active_fx_picker_entries(&self) -> Vec<FxPickerCatalogEntry> {
        filter_fx_picker_catalog(
            &self.clap_catalog,
            self.fx_picker.tab,
            self.fx_picker.category,
        )
    }

    pub fn begin_tx(&mut self, label_id: u16) -> Result<u64, UndoError> {
        self.undo_log.begin_tx(label_id)
    }

    pub fn commit_tx(&mut self) -> Result<Option<u64>, UndoError> {
        self.undo_log.commit_tx()
    }

    pub fn rollback_tx(&mut self) -> Result<(), UndoError> {
        let entries = self.undo_log.rollback_tx_entries()?;
        if !entries.is_empty() {
            for entry in entries {
                self.apply_entry_before(&entry);
            }
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    #[inline]
    fn is_stage_locked_destructive(cmd: &Command) -> bool {
        matches!(
            cmd,
            Command::ResetProject | Command::LoadProject { .. } | Command::StorageLeaseBegin
        )
    }

    /// Replaces the entire active project with `next`, refusing with `ModelError::StageLockActive`
    /// when `pro_dj_link.stage_lock == true`.
    pub fn try_replace_project(&mut self, next: AppModel) -> Result<(), ModelError> {
        if self.pro_dj_link.stage_lock {
            self.last_error = Some(ModelError::StageLockActive);
            self.toast = Some("STAGE LOCK ACTIVE — PROJECT LOAD BLOCKED".to_owned());
            self.revision = self.revision.wrapping_add(1);
            return Err(ModelError::StageLockActive);
        }
        let saved_config = self.config;
        let saved_pro_dj_link = self.pro_dj_link;
        let saved_midi = self.midi;
        let saved_catalog = self.clap_catalog.clone();
        let saved_storage_lease = self.storage_lease.clone();
        let next_rev = self.revision.wrapping_add(1);
        *self = next;
        self.config = saved_config;
        self.pro_dj_link = saved_pro_dj_link;
        self.midi = saved_midi;
        self.storage_lease = saved_storage_lease;
        self.storage_lease
            .set_stage_lock(self.pro_dj_link.stage_lock);
        if self.clap_catalog.is_empty() {
            self.clap_catalog = saved_catalog;
        }
        self.prophet6.pin133_locked_zero = true;
        self.last_error = None;
        self.revision = next_rev;
        Ok(())
    }

    /// Checked command dispatch returning `Err(ModelError::StageLockActive)` when
    /// `pro_dj_link.stage_lock == true` and `cmd` is a destructive project-load/overwrite command.
    pub fn try_dispatch(&mut self, cmd: Command) -> Result<(), ModelError> {
        if self.pro_dj_link.stage_lock
            && (Self::is_stage_locked_destructive(&cmd)
                || (matches!(cmd, Command::StorageLeaseAdvance)
                    && matches!(
                        self.storage_lease.phase(),
                        StorageLeasePhase::LiveMounted
                            | StorageLeasePhase::Quiescing
                            | StorageLeasePhase::Synced
                            | StorageLeasePhase::Unmounted
                    )))
        {
            self.last_error = Some(ModelError::StageLockActive);
            self.toast = Some("STAGE LOCK ACTIVE — PROJECT LOAD BLOCKED".to_owned());
            self.revision = self.revision.wrapping_add(1);
            return Err(ModelError::StageLockActive);
        }
        self.last_error = None;
        self.dispatch(cmd);
        Ok(())
    }

    pub fn dispatch(&mut self, cmd: Command) {
        if self.pro_dj_link.stage_lock && Self::is_stage_locked_destructive(&cmd) {
            self.last_error = Some(ModelError::StageLockActive);
            self.toast = Some("STAGE LOCK ACTIVE — PROJECT LOAD BLOCKED".to_owned());
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        self.last_error = None;
        match cmd {
            Command::Undo => {
                if let Some(entries) = self.undo_log.undo_entries() {
                    for entry in entries {
                        self.apply_entry_before(&entry);
                    }
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::Redo => {
                if let Some(entries) = self.undo_log.redo_entries() {
                    for entry in entries {
                        self.apply_entry_after(&entry);
                    }
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::TogglePlay => {
                self.playing = !self.playing;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::Stop => {
                self.playing = false;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::StartTouchCal => {
                if self.active_screen != ScreenId::TouchCal {
                    self.previous_screen = self.active_screen;
                }
                self.active_screen = ScreenId::TouchCal;
                self.touch_cal = Some(TouchCalState::new());
                self.revision = self.revision.wrapping_add(1);
            }
            Command::RecordTouchCalSample(sample) => {
                if let Some(cal_state) = self.touch_cal.as_mut() {
                    if cal_state.record_sample(sample).is_err() {
                        self.toast = Some("TOUCH CAL FAILED — RETRY".to_owned());
                    }
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::TestTouchCalSample(sample) => {
                if let Some(cal_state) = self.touch_cal.as_mut() {
                    if cal_state.test_sample(sample).is_some() {
                        self.revision = self.revision.wrapping_add(1);
                    }
                }
            }
            Command::SaveTouchCal => {
                if let Some(cal) = self.touch_cal.as_ref().and_then(|s| s.candidate) {
                    self.config.touch_calibration = cal;
                    self.touch_cal = None;
                    self.utility_tab = UtilityTab::TouchCal;
                    self.active_screen = ScreenId::Utility;
                    self.toast = Some("TOUCH CALIBRATION SAVED".to_owned());
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ResetTouchCalDefault => {
                self.config.touch_calibration = TouchCalibration::factory_default();
                if self.touch_cal.is_some() || self.active_screen == ScreenId::TouchCal {
                    self.touch_cal = None;
                    self.utility_tab = UtilityTab::TouchCal;
                    self.active_screen = ScreenId::Utility;
                }
                self.toast = Some("TOUCH CAL RESET TO DEFAULT".to_owned());
                self.revision = self.revision.wrapping_add(1);
            }
            Command::AbortTouchCal => {
                self.abort_touch_cal();
            }
            Command::OpenPowerSheet => {
                if !self.power_sheet.visible {
                    self.power_sheet.visible = true;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ClosePowerSheet => {
                if self.power_sheet.visible {
                    self.power_sheet.visible = false;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::RequestReturnToBootmenu => {
                self.power_sheet.visible = false;
                self.power_sheet.pending_exit = Some(ExitRequest::ReturnToBootmenu);
                self.revision = self.revision.wrapping_add(1);
            }
            Command::RequestSafePowerOff => {
                self.power_sheet.visible = false;
                self.power_sheet.pending_exit = Some(ExitRequest::SafePowerOff);
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetUtilityTab(tab) => {
                if self.utility_tab != tab {
                    self.utility_tab = tab;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBacklightLevel(level) => {
                let clamped = level.clamp(MIN_BACKLIGHT_LEVEL, MAX_BACKLIGHT_LEVEL);
                if self.config.backlight_level != clamped {
                    self.config.backlight_level = clamped;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetLedDimmer(dimmer) => {
                let clamped = dimmer.clamp(MIN_LED_DIMMER, MAX_LED_DIMMER);
                if self.config.led_dimmer != clamped {
                    self.config.led_dimmer = clamped;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ToggleRackLayerView => {
                self.rack_layer_view = !self.rack_layer_view;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetHeaderTelemetry(mode) => {
                if self.config.header_telemetry != mode {
                    self.config.header_telemetry = mode;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBufferFrames(frames) => {
                if self.config.buffer_frames != frames {
                    self.config.buffer_frames = frames;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetAnalogLimiter(enabled) => {
                if self.config.analog_limiter != enabled {
                    self.config.analog_limiter = enabled;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiPass(enabled) => {
                if self.config.midi_pass != enabled {
                    self.config.midi_pass = enabled;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetShiftHeld(held) => {
                if self.shift_held != held {
                    self.shift_held = held;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ClearToast => {
                if self.toast.is_some() {
                    self.toast = None;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::NavigateBack => {
                self.navigate_back();
            }

            // --- M1 Unified FxPickerSheet ---
            Command::OpenFxPicker(target) => {
                if !target.is_valid_slot() {
                    return;
                }
                self.fx_picker.open = true;
                self.fx_picker.target = target;
                self.fx_picker.selected_index = 0;
                if let FxSlotTarget::Track { rack, track, slot } = target {
                    let racks = Arc::make_mut(&mut self.racks);
                    racks[rack.index()].tracks[track.index()].selected_fx_slot = slot;
                    self.dirty_scenes_mask |= 1u16 << rack.index();
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                }
                let core_target = target.to_core_target();
                if self.focus.selected_fx_slot != core_target {
                    self.focus.selected_fx_slot = core_target;
                    self.focus.epoch = self.focus.epoch.wrapping_add(1);
                }
                self.revision = self.revision.wrapping_add(1);
            }
            Command::CloseFxPicker => {
                if self.fx_picker.open {
                    self.fx_picker.open = false;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetFxPickerTab(tab) => {
                if self.fx_picker.tab != tab || self.fx_picker.selected_index != 0 {
                    self.fx_picker.tab = tab;
                    self.fx_picker.selected_index = 0;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetFxPickerCategory(category) => {
                if self.fx_picker.category != category || self.fx_picker.selected_index != 0 {
                    self.fx_picker.category = category;
                    self.fx_picker.selected_index = 0;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetFxPickerSelectedIndex(idx) => {
                if self.fx_picker.selected_index != idx {
                    self.fx_picker.selected_index = idx;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::AssignFxFromPicker(descriptor) => {
                if !self.fx_picker.open {
                    return;
                }
                let target = self.fx_picker.target;
                if !target.is_valid_slot() {
                    return;
                }
                if let Some(op) = self.build_fx_assign_op(target, descriptor) {
                    let entry = UndoEntry::Op(op);
                    self.apply_entry_after(&entry);
                    self.record_entry(entry);
                }
                self.fx_picker.open = false;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::RemoveFxSlot(target) => {
                let mut changed = false;
                if let Some(op) = self.build_fx_remove_op(target) {
                    let entry = UndoEntry::Op(op);
                    self.apply_entry_after(&entry);
                    self.record_entry(entry);
                    changed = true;
                }
                if self.fx_picker.open && self.fx_picker.target == target {
                    self.fx_picker.open = false;
                    changed = true;
                }
                if changed {
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SelectTrackFxSlot { rack, track, slot } => {
                let clamped = (slot as usize).min(TRACK_FX_SLOT_COUNT - 1) as u8;
                let current = self.racks[rack.index()].tracks[track.index()].selected_fx_slot;
                let mut changed = false;
                if current != clamped {
                    let racks = Arc::make_mut(&mut self.racks);
                    racks[rack.index()].tracks[track.index()].selected_fx_slot = clamped;
                    self.dirty_scenes_mask |= 1u16 << rack.index();
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    changed = true;
                }
                let core_target = FxSlotTarget::Track {
                    rack,
                    track,
                    slot: clamped,
                }
                .to_core_target();
                if self.focus.selected_fx_slot != core_target {
                    self.focus.selected_fx_slot = core_target;
                    self.focus.epoch = self.focus.epoch.wrapping_add(1);
                    changed = true;
                }
                if changed {
                    self.revision = self.revision.wrapping_add(1);
                }
            }

            // --- M1 Live Kit-Build SampleBrowser ---
            Command::OpenSampleBrowser { rack, track } => {
                self.sample_browser.target = SoundTarget::new(rack, track);
                self.focus.selected_fx_slot =
                    sync_track_fx_target_for_focus(self.focus.selected_fx_slot, rack, track);
                self.focus.focused_rack = rack;
                self.focus.selected_track = track;
                self.focus.epoch = self.focus.epoch.wrapping_add(1);
                if self.active_screen != ScreenId::SampleBrowser {
                    if self.active_screen != ScreenId::TouchCal {
                        self.previous_screen = self.active_screen;
                    }
                    self.active_screen = ScreenId::SampleBrowser;
                }
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SelectBrowserSoundTarget { rack, track } => {
                // INV-V3-10: Update SoundTarget live WITHOUT closing ScreenId::SampleBrowser.
                let new_target = SoundTarget::new(rack, track);
                let mut changed = false;
                if self.sample_browser.target != new_target {
                    self.sample_browser.target = new_target;
                    changed = true;
                }
                if self.focus.focused_rack != rack || self.focus.selected_track != track {
                    self.focus.selected_fx_slot =
                        sync_track_fx_target_for_focus(self.focus.selected_fx_slot, rack, track);
                    self.focus.focused_rack = rack;
                    self.focus.selected_track = track;
                    self.focus.epoch = self.focus.epoch.wrapping_add(1);
                    changed = true;
                }
                if changed {
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBrowserEntries(entries) => {
                self.sample_browser.entries = entries;
                if self.sample_browser.entries.is_empty() {
                    self.sample_browser.cursor = 0;
                } else if self.sample_browser.cursor >= self.sample_browser.entries.len() {
                    self.sample_browser.cursor = self.sample_browser.entries.len() - 1;
                }
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetBrowserCursor(cursor) => {
                let clamped = if self.sample_browser.entries.is_empty() {
                    0
                } else {
                    cursor.min(self.sample_browser.entries.len() - 1)
                };
                if self.sample_browser.cursor != clamped {
                    self.sample_browser.cursor = clamped;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBrowserPreviewActive(active) => {
                if self.sample_browser.preview_active != active {
                    self.sample_browser.preview_active = active;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::BrowserLoadSelected => {
                // INV-V3-10 / WF-04: Assign selected sample to `sample_browser.target` AND keep
                // `ScreenId::SampleBrowser` open for uninterrupted 16-pad kit building.
                let selected_id = self
                    .sample_browser
                    .selected_entry()
                    .filter(|e| !e.is_dir)
                    .map(|e| e.id.clone());
                if let Some(sample_id) = selected_id {
                    let target = self.sample_browser.target;
                    if let Some(entry) =
                        self.build_track_sample_entry(target.rack, target.track, Some(sample_id))
                    {
                        self.apply_entry_after(&entry);
                        self.record_entry(entry);
                        self.revision = self.revision.wrapping_add(1);
                    }
                }
            }

            // --- M1 2-Level Mixer & Pattern Launch Scope ---
            Command::SetMixerLevel(level) => {
                if self.mixer_level != level {
                    self.mixer_level = level;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetSendAPost(post) => {
                if self.send_a_post != post {
                    self.send_a_post = post;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetSendBPost(post) => {
                if self.send_b_post != post {
                    self.send_b_post = post;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ToggleMotionRecord => {
                self.motion_rec_armed = !self.motion_rec_armed;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetPatternLaunchScope(scope) => {
                if self.pattern_launch_scope != scope {
                    self.pattern_launch_scope = scope;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::QueuePattern { rack, pattern } => {
                let pat = pattern.min(MAX_PATTERN_INDEX);
                let racks = Arc::make_mut(&mut self.racks);
                match self.pattern_launch_scope {
                    PatternLaunchScope::All => {
                        for r in racks.iter_mut() {
                            r.queued_pattern = Some(pat);
                        }
                        self.dirty_scenes_mask = u16::MAX;
                        self.persisted_revision = self.persisted_revision.wrapping_add(1);
                        self.undo_log.bump_state_id();
                    }
                    PatternLaunchScope::Rack | PatternLaunchScope::Track => {
                        racks[rack.index()].queued_pattern = Some(pat);
                        self.dirty_scenes_mask |= 1u16 << rack.index();
                        self.persisted_revision = self.persisted_revision.wrapping_add(1);
                        self.undo_log.bump_state_id();
                    }
                }
                self.revision = self.revision.wrapping_add(1);
            }
            Command::CommitQueuedPatterns => {
                let mut any_changed = false;
                let racks = Arc::make_mut(&mut self.racks);
                for (r_idx, r) in racks.iter_mut().enumerate() {
                    if let Some(queued) = r.queued_pattern.take() {
                        r.active_pattern = queued.min(MAX_PATTERN_INDEX);
                        self.dirty_scenes_mask |= 1u16 << r_idx;
                        self.persisted_revision = self.persisted_revision.wrapping_add(1);
                        self.undo_log.bump_state_id();
                        any_changed = true;
                    }
                }
                if any_changed {
                    self.revision = self.revision.wrapping_add(1);
                }
            }

            // --- M1 Arm Mute Latch (WF-11, INV-V3-14) ---
            Command::ArmMuteEnter => {
                if !self.arm_mute_latch.armed {
                    self.arm_mute_latch.armed = true;
                    self.arm_mute_latch.staged_rack_toggle_mask = 0;
                    self.arm_mute_latch.staged_track_toggle_masks = [0; RACK_COUNT];
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ArmMuteToggleRack(rack) => {
                if self.arm_mute_latch.armed {
                    self.arm_mute_latch.staged_rack_toggle_mask ^= 1u16 << rack.index();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ArmMuteToggleTrack(rack, track) => {
                if self.arm_mute_latch.armed {
                    self.arm_mute_latch.staged_track_toggle_masks[rack.index()] ^=
                        1u16 << track.index();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ArmMuteCommit => {
                self.commit_arm_mute_latch();
            }
            Command::ArmMuteCancel => {
                if self.arm_mute_latch.armed || self.arm_mute_latch.has_staged() {
                    self.arm_mute_latch.clear();
                    self.revision = self.revision.wrapping_add(1);
                }
            }

            // --- M2 Arranger non-reversible playback toggle ---
            Command::ArrangerSetPlayingSong(playing) => {
                if self.arranger.playing_song != playing {
                    self.arranger.playing_song = playing;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }

            // --- M2 Live Sampling & Wave Edit transport/target commands ---
            Command::WaveEditLoadBuffer {
                rack,
                track,
                total_frames,
            } => {
                self.wave_edit.source_rack = rack;
                self.wave_edit.source_track = track;
                self.wave_edit.total_frames = total_frames;
                self.wave_edit.trim_start = 0;
                self.wave_edit.trim_end = total_frames;
                self.wave_edit.loop_start = 0;
                self.wave_edit.loop_end = total_frames;
                self.wave_edit.fade_in_frames = 0;
                self.wave_edit.fade_out_frames = 0;
                self.wave_edit.slice_markers.clear();
                self.wave_edit.waveform_peaks.clear();
                self.wave_edit.normalized = false;
                self.wave_edit.reversed = false;
                self.wave_edit.stretch_mode = StretchMode::Off;
                self.wave_edit.scale_pct = DEFAULT_WAVE_SCALE_PCT;
                self.wave_edit.recording = false;
                self.wave_edit.resample_armed = false;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::WaveEditStartRecord => {
                self.wave_edit.source_rack = self.focus.focused_rack;
                self.wave_edit.source_track = self.focus.selected_track;
                self.wave_edit.recording = true;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::WaveEditStopRecord => {
                if self.wave_edit.recording || self.wave_edit.resample_armed {
                    self.wave_edit.recording = false;
                    self.wave_edit.resample_armed = false;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::WaveEditSetResampleArmed(armed) => {
                if self.wave_edit.resample_armed != armed {
                    self.wave_edit.resample_armed = armed;
                    self.revision = self.revision.wrapping_add(1);
                }
            }

            // --- M2 CLAP Plugin Catalog, Opaque State & Quarantine (WF-13, INV-V3-17) ---
            Command::RegisterClapPlugin(desc) => {
                if !desc.is_valid() {
                    return;
                }
                let plugin_id = desc.id.clone();
                let abi_ok = desc.abi_verified;
                if let Some(existing) = self.clap_catalog.iter_mut().find(|d| d.id == plugin_id) {
                    *existing = desc;
                } else if self.clap_catalog.len() < MAX_CLAP_CATALOG_ENTRIES {
                    self.clap_catalog.push(desc);
                } else {
                    return;
                }
                // If an existing missing placeholder matches this now-verified plugin, restore it.
                if abi_ok {
                    let mut restored_targets: Vec<FxSlotTarget> = Vec::new();
                    for (&target, rec) in self.clap_slots.iter_mut() {
                        if rec.plugin_id == plugin_id && rec.missing && !rec.quarantined {
                            rec.missing = false;
                            rec.auto_bypassed = false;
                            restored_targets.push(target);
                        }
                    }
                    for target in restored_targets {
                        if let Some(&cur) = self.fx_slot(target) {
                            let mut next = cur;
                            next.bypassed = false;
                            self.set_fx_slot_state(target, next);
                        }
                    }
                }
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetClapSlotOpaqueState {
                target,
                plugin_id,
                state,
                missing,
            } => {
                if !target.is_valid_slot()
                    || plugin_id.is_empty()
                    || plugin_id.len() > 128
                    || plugin_id.contains('\0')
                    || state.len() > MAX_CLAP_OPAQUE_STATE_BYTES
                {
                    return;
                }
                let prev = self.clap_slots.get(&target);
                let same_plugin = prev.is_some_and(|p| p.plugin_id == plugin_id);
                let quarantined = same_plugin && prev.is_some_and(|p| p.quarantined);
                let remote_values = if same_plugin {
                    prev.map(|p| p.remote_values)
                        .unwrap_or([DEFAULT_FX_PARAM; CLAP_REMOTE_CONTROL_COUNT])
                } else {
                    [DEFAULT_FX_PARAM; CLAP_REMOTE_CONTROL_COUNT]
                };
                let auto_bypassed = missing || quarantined;
                let desc_id = clap_descriptor_id(&plugin_id);
                self.clap_slots.insert(
                    target,
                    ClapSlotRecord {
                        plugin_id,
                        opaque_state: state,
                        missing,
                        quarantined,
                        auto_bypassed,
                        remote_values,
                    },
                );
                let mut slot_state = self
                    .fx_slot(target)
                    .copied()
                    .unwrap_or_else(FxSlotState::empty);
                slot_state.descriptor = Some(desc_id);
                if auto_bypassed {
                    slot_state.bypassed = true;
                }
                self.set_fx_slot_state(target, slot_state);
                self.project_dirty = true;
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetClapSlotQuarantined { target, reason } => {
                if !target.is_valid_slot() {
                    return;
                }
                let clean_reason: String =
                    reason.chars().filter(|&c| c != '\0').take(256).collect();
                let entry = self
                    .clap_slots
                    .entry(target)
                    .or_insert_with(|| ClapSlotRecord::new("quarantined.clap", Vec::new(), false));
                entry.quarantined = true;
                entry.auto_bypassed = true;
                if let Some(&cur) = self.fx_slot(target) {
                    let mut next = cur;
                    next.bypassed = true;
                    self.set_fx_slot_state(target, next);
                }
                self.clap_quarantine_reasons
                    .insert(target, clean_reason.clone());
                self.project_dirty = true;
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.toast = Some(if clean_reason.is_empty() {
                    "CLAP PLUGIN QUARANTINED".to_owned()
                } else {
                    format!("CLAP QUARANTINED: {clean_reason}")
                });
                self.revision = self.revision.wrapping_add(1);
            }

            // --- M2 1-Hand Context Action Sheet (SHIFT + SelectorPush) ---
            Command::OpenContextSheet => {
                self.context_sheet.open = true;
                self.context_sheet.selected = 0;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::CloseContextSheet => {
                if self.context_sheet.open {
                    self.context_sheet.open = false;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SelectContextAction(idx) => {
                let clamped = idx.min(ContextAction::ALL.len() - 1);
                if self.context_sheet.selected != clamped {
                    self.context_sheet.selected = clamped;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ExecuteContextAction(ContextAction::CopyTrack) => {
                let rack = self.focus.focused_rack;
                let track = self.focus.selected_track;
                self.context_sheet.clipboard_track = Some(self.track(rack, track).clone());
                self.context_sheet.open = false;
                self.toast = Some("TRACK COPIED".to_owned());
                self.revision = self.revision.wrapping_add(1);
            }

            // --- M2 Global Panic (SHIFT + STOP) ---
            Command::GlobalPanic => {
                self.panic_epoch = self.panic_epoch.wrapping_add(1);
                self.playing = false;
                self.arranger.playing_song = false;
                self.arm_mute_latch.clear();
                {
                    let racks = Arc::make_mut(&mut self.racks);
                    for (r_idx, r) in racks.iter_mut().enumerate() {
                        if r.queued_pattern.take().is_some() {
                            self.dirty_scenes_mask |= 1u16 << r_idx;
                            self.persisted_revision = self.persisted_revision.wrapping_add(1);
                            self.undo_log.bump_state_id();
                        }
                    }
                }
                self.wave_edit.recording = false;
                self.wave_edit.resample_armed = false;
                self.sample_browser.preview_active = false;
                self.toast = Some("PANIC — ALL SOUND OFF".to_owned());
                self.revision = self.revision.wrapping_add(1);
            }

            // --- M2 Pro DJ Link & MIDI State (WF-17) ---
            Command::SetProDjLinkConfig(cfg) => {
                let clean = cfg.sanitized();
                if self.pro_dj_link != clean {
                    self.pro_dj_link = clean;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.storage_lease.set_stage_lock(clean.stage_lock);
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetProDjLinkEnabled(enabled) => {
                if self.pro_dj_link.enabled != enabled {
                    self.pro_dj_link.enabled = enabled;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetSyncGuard(sync_guard) => {
                if self.pro_dj_link.sync_guard != sync_guard {
                    self.pro_dj_link.sync_guard = sync_guard;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetStageLock(stage_lock) => {
                if self.pro_dj_link.stage_lock != stage_lock {
                    self.pro_dj_link.stage_lock = stage_lock;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.storage_lease.set_stage_lock(stage_lock);
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetAudioBeatSyncEnabled(enabled) => {
                if self.pro_dj_link.audio_beat_sync_enabled != enabled {
                    self.pro_dj_link.audio_beat_sync_enabled = enabled;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::UpdateProDjLinkTelemetry {
                peer_count,
                master_bpm_x100,
                beat_phase,
            } => {
                let mut next = self.pro_dj_link;
                next.peer_count = peer_count;
                next.master_bpm_x100 = master_bpm_x100;
                next.beat_phase = beat_phase;
                let clean = next.sanitized();
                if self.pro_dj_link != clean {
                    self.pro_dj_link = clean;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiConfig(cfg) => {
                if self.midi != cfg {
                    self.midi = cfg;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiDinIn(v) => {
                if self.midi.din_in != v {
                    self.midi.din_in = v;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiDinOut(v) => {
                if self.midi.din_out != v {
                    self.midi.din_out = v;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiUsbBIn(v) => {
                if self.midi.usb_b_in != v {
                    self.midi.usb_b_in = v;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiUsbBOut(v) => {
                if self.midi.usb_b_out != v {
                    self.midi.usb_b_out = v;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiClockTx(v) => {
                if self.midi.clock_tx != v {
                    self.midi.clock_tx = v;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiClockRx(v) => {
                if self.midi.clock_rx != v {
                    self.midi.clock_rx = v;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiTransportTx(v) => {
                if self.midi.transport_tx != v {
                    self.midi.transport_tx = v;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiTransportRx(v) => {
                if self.midi.transport_rx != v {
                    self.midi.transport_rx = v;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ResetProject => {
                let fresh = Self::with_config(self.config);
                let _ = self.try_replace_project(fresh);
            }
            Command::LoadProject { project_name } => {
                if project_name.is_empty()
                    || project_name.len() > 128
                    || project_name.contains('\0')
                {
                    return;
                }
                let mut fresh = Self::with_config(self.config);
                fresh.project_name = project_name;
                let _ = self.try_replace_project(fresh);
            }

            // --- M3 StorageLease, Pioneer .prj Report & Prophet-6 Calibration ---
            Command::StorageLeaseBegin => {
                self.storage_lease
                    .set_stage_lock(self.pro_dj_link.stage_lock);
                match self.storage_lease.begin_quiesce() {
                    Ok(()) => {
                        self.toast = Some("STORAGE QUIESCING".to_owned());
                        self.revision = self.revision.wrapping_add(1);
                    }
                    Err(StorageLeaseError::StageLockActive) => {
                        self.last_error = Some(ModelError::StageLockActive);
                        self.toast = Some("STAGE LOCK ACTIVE — STORAGE LEASE BLOCKED".to_owned());
                        self.revision = self.revision.wrapping_add(1);
                    }
                    Err(_) => {}
                }
            }
            Command::StorageLeaseAdvance => {
                self.storage_lease
                    .set_stage_lock(self.pro_dj_link.stage_lock);
                let res = match self.storage_lease.phase() {
                    StorageLeasePhase::LiveMounted => self.storage_lease.begin_quiesce(),
                    StorageLeasePhase::Quiescing => self.storage_lease.mark_synced(),
                    StorageLeasePhase::Synced => {
                        self.storage_lease.unmount(StorageUnmountFlags::clean())
                    }
                    StorageLeasePhase::Unmounted => {
                        self.storage_lease.export_usb("/dev/mmcblk0p1").map(|_| ())
                    }
                    StorageLeasePhase::UsbExported => self.storage_lease.begin_reclaim(),
                    StorageLeasePhase::Reclaiming => self.storage_lease.complete_remount(),
                    StorageLeasePhase::Faulted => Err(StorageLeaseError::FaultedState),
                };
                match res {
                    Ok(()) => {
                        self.toast = Some(self.storage_lease.phase().label().to_owned());
                        self.revision = self.revision.wrapping_add(1);
                    }
                    Err(StorageLeaseError::StageLockActive) => {
                        self.last_error = Some(ModelError::StageLockActive);
                        self.toast = Some("STAGE LOCK ACTIVE — STORAGE LEASE BLOCKED".to_owned());
                        self.revision = self.revision.wrapping_add(1);
                    }
                    Err(_) => {}
                }
            }
            Command::StorageLeaseReturnLive => {
                self.storage_lease
                    .set_stage_lock(self.pro_dj_link.stage_lock);
                let res = match self.storage_lease.phase() {
                    StorageLeasePhase::LiveMounted => Ok(()),
                    StorageLeasePhase::Quiescing | StorageLeasePhase::Synced => {
                        self.storage_lease.cancel_quiesce()
                    }
                    StorageLeasePhase::Unmounted | StorageLeasePhase::UsbExported => self
                        .storage_lease
                        .begin_reclaim()
                        .and_then(|()| self.storage_lease.complete_remount()),
                    StorageLeasePhase::Reclaiming => self.storage_lease.complete_remount(),
                    StorageLeasePhase::Faulted => self.storage_lease.recover_from_fault(),
                };
                if res.is_ok() {
                    self.toast = Some(self.storage_lease.phase().label().to_owned());
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::RecordPrjReport(report) => {
                let warn_count = report.warnings.len();
                let scenes = report.exported_scenes;
                self.last_prj_report = Some(report);
                self.toast = Some(format!(
                    "PRJ EXPORT: {scenes} SCENES · {warn_count} WARNINGS"
                ));
                self.revision = self.revision.wrapping_add(1);
            }
            Command::RecordProphet6Calibration {
                lag_samples,
                signed_corr,
                polarity_ok,
            } => {
                self.prophet6
                    .calibration
                    .record(lag_samples, signed_corr, polarity_ok);
                self.prophet6.pin133_locked_zero = true;
                self.toast = Some(if self.prophet6.calibration.calibrated {
                    format!(
                        "PROPHET-6 CAL OK ({} SMP)",
                        self.prophet6.calibration.measured_lag_samples
                    )
                } else {
                    "PROPHET-6 CAL POLARITY FAULT".to_owned()
                });
                self.revision = self.revision.wrapping_add(1);
            }

            // --- Wave 1 Complete Musician Domain Commands ---
            Command::SetTrackSlices {
                rack,
                track,
                markers,
            } => {
                let cleaned = WaveEditState::sanitize_slice_markers(markers, 0);
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].slice_markers = cleaned;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetTrackWaveformPeaks { rack, track, peaks } => {
                let cleaned = WaveEditState::sanitize_waveform_peaks(peaks);
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].waveform_peaks = cleaned;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetTrackLoop {
                rack,
                track,
                loop_start,
                loop_end,
            } => {
                let (lo, hi) = if loop_start <= loop_end {
                    (loop_start, loop_end)
                } else {
                    (loop_end, loop_start)
                };
                let racks = Arc::make_mut(&mut self.racks);
                let trk = &mut racks[rack.index()].tracks[track.index()];
                trk.loop_start = lo;
                trk.loop_end = hi;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetTrackReverse {
                rack,
                track,
                reverse,
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].reverse = reverse;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetTrackStretchMode { rack, track, mode } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].stretch_mode = mode;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::WaveEditSetLoop { start, end } => {
                let max_f = self.wave_edit.total_frames;
                let s = if max_f > 0 { start.min(max_f) } else { start };
                let e = if max_f > 0 { end.min(max_f) } else { end };
                let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
                self.wave_edit.loop_start = lo;
                self.wave_edit.loop_end = hi;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::WaveEditSetStretchMode(mode) => {
                if self.wave_edit.stretch_mode != mode {
                    self.wave_edit.stretch_mode = mode;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::WaveEditSetWaveformPeaks(peaks) => {
                self.wave_edit.waveform_peaks = WaveEditState::sanitize_waveform_peaks(peaks);
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetTrackAdsr { rack, track, adsr } => {
                let clean = adsr.sanitized();
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].adsr = clean;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetTrackLfo { rack, track, lfo } => {
                let clean = lfo.sanitized();
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].lfo = clean;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetTrackModSlot {
                rack,
                track,
                slot,
                mod_slot,
            } => {
                let idx = usize::from(slot);
                if idx < MOD_MATRIX_SLOT_COUNT {
                    let clean = mod_slot.sanitized();
                    let racks = Arc::make_mut(&mut self.racks);
                    racks[rack.index()].tracks[track.index()].mod_matrix[idx] = clean;
                    self.dirty_scenes_mask |= 1u16 << rack.index();
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetTrackMidiConfig { rack, track, midi } => {
                let clean = midi.sanitized();
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].midi_track = clean;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetTouchStripMode(mode) => {
                if self.touch_strip.mode != mode {
                    self.touch_strip.mode = mode;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetTouchStripHold(hold) => {
                if self.touch_strip.hold != hold {
                    self.touch_strip.hold = hold;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetTouchStripPosition(pos) => {
                let clamped = finite_clamp(pos, 0.0, 1.0, 0.5);
                if (self.touch_strip.position - clamped).abs() > f32::EPSILON {
                    self.touch_strip.position = clamped;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetTouchStripUserTarget { slot, target } => {
                let idx = usize::from(slot);
                if idx < TOUCH_STRIP_USER_TARGET_COUNT {
                    self.touch_strip.user_targets[idx] = target.sanitized();
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetScaleChordConfig(cfg) => {
                let clean = cfg.sanitized();
                if self.scale_chord != clean {
                    self.scale_chord = clean;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiControllerProfile(profile) => {
                let clean = profile.sanitized();
                if self.midi_profile != clean {
                    self.midi_profile = clean;
                    self.project_dirty = true;
                    self.persisted_revision = self.persisted_revision.wrapping_add(1);
                    self.undo_log.bump_state_id();
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBrowserStorageRoot(root) => {
                self.sample_browser.set_root(root);
                self.revision = self.revision.wrapping_add(1);
            }
            Command::BrowserEnterDir(seg) => {
                if self.sample_browser.enter_directory(&seg) {
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::BrowserNavigateUp => {
                if self.sample_browser.navigate_up() {
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBrowserSearchQuery(q) => {
                let mut clean = q;
                project::truncate_utf8_bytes(&mut clean, 64);
                if self.sample_browser.search_query != clean {
                    self.sample_browser.search_query = clean;
                    self.sample_browser.cursor = 0;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBrowserSortOrder(order) => {
                if self.sample_browser.sort_order != order {
                    self.sample_browser.sort_order = order;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBrowserPreviewVolume(vol) => {
                let clamped = finite_clamp(vol, 0.0, 1.0, 0.8);
                self.sample_browser.preview_volume = clamped;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetProjectBrowserEntries { root_dir, entries } => {
                self.project_browser.root_dir = root_dir;
                self.project_browser.entries = entries;
                if self.project_browser.entries.is_empty() {
                    self.project_browser.cursor = 0;
                } else {
                    self.project_browser.cursor = self
                        .project_browser
                        .cursor
                        .min(self.project_browser.entries.len() - 1);
                }
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetProjectBrowserCursor(cursor) => {
                if !self.project_browser.entries.is_empty() {
                    let clamped = cursor.min(self.project_browser.entries.len() - 1);
                    if self.project_browser.cursor != clamped {
                        self.project_browser.cursor = clamped;
                        self.revision = self.revision.wrapping_add(1);
                    }
                }
            }
            Command::RequestProjectAction(action) => {
                self.project_browser.pending_action = Some(action);
                self.revision = self.revision.wrapping_add(1);
            }
            Command::ClearProjectAction => {
                if self.project_browser.pending_action.is_some() {
                    self.project_browser.pending_action = None;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetOfflineRenderConfig(cfg) => {
                self.offline_render = cfg.sanitized();
                self.project_dirty = true;
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetOfflineRenderProgress {
                active,
                progress_pct,
            } => {
                self.offline_render.active = active;
                self.offline_render.progress_pct = progress_pct.min(100);
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetFxPresetsList(list) => {
                self.fx_presets = list;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::ApplyFxPreset { target, preset }
            | Command::ApplyLoadedFxPreset { target, preset } => {
                let valid_plugin_id = match preset.plugin_id.as_deref() {
                    Some(pid) => {
                        !pid.is_empty()
                            && pid.len() <= MAX_PRESET_PLUGIN_ID_LEN
                            && !pid.contains('\0')
                    }
                    None => true,
                };
                if target.is_valid_slot()
                    && valid_plugin_id
                    && preset.opaque_state.len() <= MAX_PRESET_OPAQUE_STATE_BYTES
                {
                    let mut clean_params = [DEFAULT_FX_PARAM; FX_PARAM_COUNT];
                    for (dst, &v) in clean_params.iter_mut().zip(preset.params.iter()) {
                        *dst = finite_clamp(v, 0.0, 1.0, DEFAULT_FX_PARAM);
                    }
                    let next_slot = FxSlotState {
                        descriptor: Some(preset.descriptor),
                        bypassed: false,
                        params: clean_params,
                        tempo_sync: false,
                        tape_mode: preset.descriptor == FxDescriptorId::STOCK_TAPE_DELAY,
                    };
                    let before_slot = self
                        .fx_slot(target)
                        .copied()
                        .unwrap_or_default()
                        .to_undo_bits();
                    let after_slot = next_slot.to_undo_bits();
                    let before_clap = self.clap_slots.get(&target).cloned().map(Box::new);
                    let after_clap = preset.plugin_id.map(|pid| {
                        let mut rec = ClapSlotRecord::new(pid, preset.opaque_state, false);
                        rec.remote_values = clean_params;
                        Box::new(rec)
                    });
                    let entry = UndoEntry::FxPresetApplied {
                        target,
                        before_slot,
                        after_slot,
                        before_clap,
                        after_clap,
                    };
                    self.apply_entry_after(&entry);
                    self.record_entry(entry);
                    self.toast = Some(format!("PRESET LOADED: {}", preset.name));
                    self.revision = self.revision.wrapping_add(1);
                }
            }

            reversible => {
                let context_toast = match &reversible {
                    Command::ExecuteContextAction(action) => Some(*action),
                    _ => None,
                };
                if let Some(entry) = self.build_reversible_entry(reversible) {
                    self.apply_entry_after(&entry);
                    self.record_entry(entry);
                    if let Some(action) = context_toast {
                        self.context_sheet.open = false;
                        self.toast = Some(match action {
                            ContextAction::CopyTrack => "TRACK COPIED".to_owned(),
                            ContextAction::PasteTrack => "TRACK PASTED".to_owned(),
                            ContextAction::ClearTrack => "TRACK CLEARED".to_owned(),
                            ContextAction::DuplicateRack => "RACK DUPLICATED".to_owned(),
                            ContextAction::ClearPattern => "PATTERN CLEARED".to_owned(),
                            ContextAction::AssignProphet6 => "PROPHET-6 ASSIGNED".to_owned(),
                        });
                    }
                    self.revision = self.revision.wrapping_add(1);
                } else if context_toast.is_some() && self.context_sheet.open {
                    self.context_sheet.open = false;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
        }
    }

    pub fn snapshot(&self) -> AppSnapshot {
        let r = self.focus.focused_rack.index();
        let t = self.focus.selected_track.index();
        let selected_track = &self.racks[r].tracks[t];
        AppSnapshot {
            revision: self.revision,
            project_name: self.project_name.clone(),
            dirty: self.is_dirty(),
            dirty_scenes_mask: self.dirty_scenes_mask,
            focus: self.focus,
            active_screen: self.active_screen,
            previous_screen: self.previous_screen,
            utility_tab: self.utility_tab,
            playing: self.playing,
            bpm_x100: self.bpm_x100,
            swing_pct: self.swing_pct,
            selected_track_gain_milli: selected_track.gain_milli(),
            selected_track_muted: selected_track.mute,
            rack_layer_view: self.rack_layer_view,
            shift_held: self.shift_held,
            knobs: self.knobs,
            config: self.config,
            touch_cal: self.touch_cal,
            power_sheet_open: self.power_sheet.visible,
            pending_exit: self.power_sheet.pending_exit,
            toast: self.toast.clone(),
            undo_depth: self.undo_log.undo_len(),
            redo_depth: self.undo_log.redo_len(),
            racks: Arc::clone(&self.racks),
            global_buses: self.global_buses.clone(),
            send_a_vol: self.send_a_vol,
            send_b_vol: self.send_b_vol,
            master_vol: self.master_vol,
            send_a_post: self.send_a_post,
            send_b_post: self.send_b_post,
            motion_rec_armed: self.motion_rec_armed,
            fx_picker: self.fx_picker,
            sample_browser: self.sample_browser.clone(),
            project_browser: self.project_browser.clone(),
            offline_render: self.offline_render.clone(),
            fx_presets: self.fx_presets.clone(),
            touch_strip: self.touch_strip.clone(),
            scale_chord: self.scale_chord,
            midi_profile: self.midi_profile.clone(),
            mixer_level: self.mixer_level,
            pattern_launch_scope: self.pattern_launch_scope,
            arm_mute_latch: self.arm_mute_latch,
            arranger: self.arranger.clone(),
            wave_edit: self.wave_edit.clone(),
            prophet6: self.prophet6,
            clap_catalog: self.clap_catalog.clone(),
            clap_slots: self.clap_slots.clone(),
            context_sheet: self.context_sheet.clone(),
            panic_epoch: self.panic_epoch,
            pro_dj_link: self.pro_dj_link,
            midi: self.midi,
            last_error: self.last_error,
            launch_mode: self.launch_mode,
            storage_lease: self.storage_lease.clone(),
            last_prj_report: self.last_prj_report.clone(),
        }
    }

    fn commit_arm_mute_latch(&mut self) {
        if !self.arm_mute_latch.armed {
            return;
        }
        let staged_racks = self.arm_mute_latch.staged_rack_toggle_mask;
        let staged_tracks = self.arm_mute_latch.staged_track_toggle_masks;
        self.arm_mute_latch.clear();

        let mut ops: Vec<ReversibleOp> = Vec::new();
        for r_idx in 0..RACK_COUNT {
            if (staged_racks & (1u16 << r_idx)) != 0 {
                if let Some(rack) = RackId::new(r_idx as u8) {
                    let before = self.racks[r_idx].mute;
                    ops.push(ReversibleOp::RackMute {
                        rack,
                        before,
                        after: !before,
                    });
                }
            }
            let t_mask = staged_tracks[r_idx];
            if t_mask != 0 {
                if let Some(rack) = RackId::new(r_idx as u8) {
                    for (t_idx, trk) in self.racks[r_idx].tracks.iter().enumerate() {
                        if (t_mask & (1u16 << t_idx)) != 0 {
                            if let Some(track) = TrackId::new(t_idx as u8) {
                                let before = trk.mute;
                                ops.push(ReversibleOp::TrackMute {
                                    rack,
                                    track,
                                    before,
                                    after: !before,
                                });
                            }
                        }
                    }
                }
            }
        }

        if !ops.is_empty() {
            let opened_local_tx = if self.undo_log.has_active_tx() {
                false
            } else {
                self.undo_log.begin_tx(TX_LABEL_ARM_MUTE_COMMIT).is_ok()
            };
            for op in ops {
                self.apply_op_after(op);
                let _ = self.undo_log.record(op);
            }
            if opened_local_tx {
                let _ = self.undo_log.commit_tx();
            }
        }

        self.revision = self.revision.wrapping_add(1);
    }

    fn abort_touch_cal(&mut self) {
        if self.touch_cal.is_some() || self.active_screen == ScreenId::TouchCal {
            self.touch_cal = None;
            self.utility_tab = UtilityTab::TouchCal;
            self.active_screen = ScreenId::Utility;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn navigate_back(&mut self) {
        if self.power_sheet.visible {
            self.power_sheet.visible = false;
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        if self.fx_picker.open {
            self.fx_picker.open = false;
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        if self.context_sheet.open {
            self.context_sheet.open = false;
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        if self.active_screen == ScreenId::TouchCal || self.touch_cal.is_some() {
            self.abort_touch_cal();
            return;
        }
        if self.active_screen == ScreenId::Home && self.rack_layer_view {
            self.rack_layer_view = false;
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        if self.active_screen != ScreenId::Home {
            let target = if self.previous_screen != self.active_screen
                && self.previous_screen != ScreenId::TouchCal
            {
                self.previous_screen
            } else {
                ScreenId::Home
            };
            self.active_screen = target;
            self.previous_screen = ScreenId::Home;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn build_fx_assign_op(
        &self,
        target: FxSlotTarget,
        descriptor: FxDescriptorId,
    ) -> Option<ReversibleOp> {
        let current = *self.fx_slot(target)?;
        let before = current.to_undo_bits();
        let after = FxSlotState::with_descriptor(descriptor).to_undo_bits();
        if before == after {
            None
        } else {
            Some(ReversibleOp::FxSlot {
                target,
                before,
                after,
            })
        }
    }

    fn build_fx_remove_op(&self, target: FxSlotTarget) -> Option<ReversibleOp> {
        let current = *self.fx_slot(target)?;
        let before = current.to_undo_bits();
        let after = FxSlotState::empty().to_undo_bits();
        if before == after {
            None
        } else {
            Some(ReversibleOp::FxSlot {
                target,
                before,
                after,
            })
        }
    }

    fn build_track_sample_entry(
        &self,
        rack: RackId,
        track: TrackId,
        sample_id: Option<String>,
    ) -> Option<UndoEntry> {
        if let Some(ref id) = sample_id {
            if !is_safe_rel_asset_path(id) {
                return None;
            }
        }
        let before = self.racks[rack.index()].tracks[track.index()]
            .sample_id
            .clone();
        if before == sample_id {
            return None;
        }
        Some(UndoEntry::TrackSample {
            rack,
            track,
            before,
            after: sample_id,
        })
    }

    fn build_reversible_entry(&self, cmd: Command) -> Option<UndoEntry> {
        match cmd {
            Command::SetTrackSample {
                rack,
                track,
                sample_id,
            } => self.build_track_sample_entry(rack, track, sample_id),
            Command::SetTrackName { rack, track, name } => {
                let before = self.racks[rack.index()].tracks[track.index()].name.clone();
                if before == name || name.is_empty() || name.len() > 64 || name.contains('\0') {
                    return None;
                }
                Some(UndoEntry::TrackName {
                    rack,
                    track,
                    before,
                    after: name,
                })
            }
            Command::SetRackName { rack, name } => {
                let before = self.racks[rack.index()].name.clone();
                if before == name || name.is_empty() || name.len() > 64 || name.contains('\0') {
                    return None;
                }
                Some(UndoEntry::RackName {
                    rack,
                    before,
                    after: name,
                })
            }
            Command::SetProjectName(name) => {
                if self.project_name == name
                    || name.is_empty()
                    || name.len() > 128
                    || name.contains('\0')
                {
                    return None;
                }
                Some(UndoEntry::ProjectName {
                    before: self.project_name.clone(),
                    after: name,
                })
            }
            Command::ArrangerAddSection => {
                if self.arranger.sections.len() >= MAX_ARRANGER_SECTIONS {
                    return None;
                }
                let index = self.arranger.sections.len();
                let sec = ArrangerSection::new(format!("SEC {:02}", index + 1));
                Some(UndoEntry::ArrangerAddSection {
                    index,
                    section: Box::new(sec),
                    before_active: self.arranger.active_section,
                    after_active: index,
                })
            }
            Command::ArrangerRemoveSection(index) => {
                let existing = self.arranger.sections.get(index)?.clone();
                let remaining = self.arranger.sections.len().saturating_sub(1);
                let after_active = if remaining == 0 {
                    0
                } else {
                    self.arranger.active_section.min(remaining - 1)
                };
                Some(UndoEntry::ArrangerRemoveSection {
                    index,
                    section: Box::new(existing),
                    before_active: self.arranger.active_section,
                    after_active,
                })
            }
            Command::WaveEditAutoSlice(markers) => {
                let sanitized =
                    WaveEditState::sanitize_slice_markers(markers, self.wave_edit.total_frames);
                if sanitized == self.wave_edit.slice_markers {
                    None
                } else {
                    Some(UndoEntry::WaveEditSlices {
                        before: self.wave_edit.slice_markers.clone(),
                        after: sanitized,
                    })
                }
            }
            Command::CopyTrackTo {
                source_rack,
                source_track,
                destination_rack,
                destination_track,
            } => {
                if source_rack == destination_rack && source_track == destination_track {
                    return None;
                }
                let copied = self.track(source_rack, source_track).clone();
                let before_trk = self.track(destination_rack, destination_track).clone();
                if before_trk == copied {
                    return None;
                }
                Some(UndoEntry::TrackReplace {
                    rack: destination_rack,
                    track: destination_track,
                    before: Box::new(before_trk),
                    after: Box::new(copied),
                })
            }
            Command::CopyRackTo {
                source_rack,
                destination_rack,
            } => {
                if source_rack == destination_rack {
                    return None;
                }
                let copied = self.rack(source_rack).clone();
                let before_rack = self.rack(destination_rack).clone();
                if before_rack == copied {
                    return None;
                }
                Some(UndoEntry::RackReplace {
                    rack: destination_rack,
                    before: Box::new(before_rack),
                    after: Box::new(copied),
                })
            }
            Command::ExecuteContextAction(ContextAction::PasteTrack) => {
                let rack = self.focus.focused_rack;
                let track = self.focus.selected_track;
                let pasted = self.context_sheet.clipboard_track.clone()?;
                let before_trk = self.track(rack, track).clone();
                if before_trk == pasted {
                    return None;
                }
                Some(UndoEntry::TrackReplace {
                    rack,
                    track,
                    before: Box::new(before_trk),
                    after: Box::new(pasted),
                })
            }
            Command::ExecuteContextAction(ContextAction::ClearTrack) => {
                let rack = self.focus.focused_rack;
                let track = self.focus.selected_track;
                let before_trk = self.track(rack, track).clone();
                let cleared = TrackModel::new(track.index());
                if before_trk == cleared {
                    return None;
                }
                Some(UndoEntry::TrackReplace {
                    rack,
                    track,
                    before: Box::new(before_trk),
                    after: Box::new(cleared),
                })
            }
            Command::ExecuteContextAction(ContextAction::DuplicateRack) => {
                let rack = self.focus.focused_rack;
                let dst_idx = (rack.index() + 1) % RACK_COUNT;
                let dst_rack = RackId::clamped(dst_idx as u8);
                let before_rack = self.rack(dst_rack).clone();
                let duplicated = self.rack(rack).clone();
                Some(UndoEntry::RackReplace {
                    rack: dst_rack,
                    before: Box::new(before_rack),
                    after: Box::new(duplicated),
                })
            }
            Command::ToggleStep {
                rack,
                track,
                pattern,
                step,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let step_idx = usize::from(step);
                if step_idx >= STEPS_PER_PATTERN {
                    return None;
                }
                let before = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pat_idx)]
                .as_ref()
                .map(Arc::clone);
                let mut next_pat = before
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(TrackPatternData::new);
                let st = &mut next_pat.steps[step_idx];
                if st.active {
                    st.active = false;
                    st.kind = StepKind::Off;
                } else {
                    st.active = true;
                    st.kind = StepKind::Trigger;
                }
                Some(UndoEntry::PatternReplace {
                    rack,
                    track,
                    pattern: pat_idx,
                    before,
                    after: Some(Arc::new(next_pat)),
                })
            }
            Command::SetStepData {
                rack,
                track,
                pattern,
                step,
                data,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let step_idx = usize::from(step);
                if step_idx >= STEPS_PER_PATTERN {
                    return None;
                }
                let before = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pat_idx)]
                .as_ref()
                .map(Arc::clone);
                let mut next_pat = before
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(TrackPatternData::new);
                next_pat.steps[step_idx] = data.sanitized();
                Some(UndoEntry::PatternReplace {
                    rack,
                    track,
                    pattern: pat_idx,
                    before,
                    after: Some(Arc::new(next_pat)),
                })
            }
            Command::SetStepPLock {
                rack,
                track,
                pattern,
                step,
                param_idx,
                value,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let step_idx = usize::from(step);
                let p_idx = usize::from(param_idx);
                if step_idx >= STEPS_PER_PATTERN || p_idx >= PLOCK_COUNT {
                    return None;
                }
                let before = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pat_idx)]
                .as_ref()
                .map(Arc::clone);
                let mut next_pat = before
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(TrackPatternData::new);
                next_pat.steps[step_idx].p_locks[p_idx] =
                    value.map(|v| finite_clamp(v, 0.0, 1.0, DEFAULT_FX_PARAM));
                Some(UndoEntry::PatternReplace {
                    rack,
                    track,
                    pattern: pat_idx,
                    before,
                    after: Some(Arc::new(next_pat)),
                })
            }
            Command::ClearStepPLocks {
                rack,
                track,
                pattern,
                step,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let step_idx = usize::from(step);
                if step_idx >= STEPS_PER_PATTERN {
                    return None;
                }
                let before = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pat_idx)]
                .as_ref()
                .map(Arc::clone);
                let mut next_pat = before
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(TrackPatternData::new);
                next_pat.steps[step_idx].p_locks = [None; PLOCK_COUNT];
                Some(UndoEntry::PatternReplace {
                    rack,
                    track,
                    pattern: pat_idx,
                    before,
                    after: Some(Arc::new(next_pat)),
                })
            }
            Command::SetStepCondition {
                rack,
                track,
                pattern,
                step,
                condition,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let step_idx = usize::from(step);
                if step_idx >= STEPS_PER_PATTERN {
                    return None;
                }
                let before = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pat_idx)]
                .as_ref()
                .map(Arc::clone);
                let mut next_pat = before
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(TrackPatternData::new);
                next_pat.steps[step_idx].condition = condition.sanitized();
                Some(UndoEntry::PatternReplace {
                    rack,
                    track,
                    pattern: pat_idx,
                    before,
                    after: Some(Arc::new(next_pat)),
                })
            }
            Command::SetMotionLaneStep {
                rack,
                track,
                pattern,
                lane,
                step,
                value,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let lane_idx = usize::from(lane);
                let step_idx = usize::from(step);
                if lane_idx >= MOTION_LANE_COUNT || step_idx >= STEPS_PER_PATTERN {
                    return None;
                }
                let before = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pat_idx)]
                .as_ref()
                .map(Arc::clone);
                let mut next_pat = before
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(TrackPatternData::new);
                next_pat.motion_lanes[lane_idx][step_idx] = value;
                next_pat.motion_enabled[lane_idx] = true;
                Some(UndoEntry::PatternReplace {
                    rack,
                    track,
                    pattern: pat_idx,
                    before,
                    after: Some(Arc::new(next_pat)),
                })
            }
            Command::SetMotionLaneEnabled {
                rack,
                track,
                pattern,
                lane,
                enabled,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let lane_idx = usize::from(lane);
                if lane_idx >= MOTION_LANE_COUNT {
                    return None;
                }
                let before = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pat_idx)]
                .as_ref()
                .map(Arc::clone);
                let mut next_pat = before
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(TrackPatternData::new);
                next_pat.motion_enabled[lane_idx] = enabled;
                Some(UndoEntry::PatternReplace {
                    rack,
                    track,
                    pattern: pat_idx,
                    before,
                    after: Some(Arc::new(next_pat)),
                })
            }
            Command::ApplyEuclideanPattern {
                rack,
                track,
                pattern,
                pulses,
                steps,
                rotation,
                velocity,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let before_trk = self.racks[rack.index()].tracks[track.index()].clone();
                let mut after_trk = before_trk.clone();
                let mut next_pat = after_trk
                    .pattern(pat_idx)
                    .cloned()
                    .unwrap_or_else(TrackPatternData::new);
                next_pat.apply_euclidean(pulses, steps, rotation, velocity);
                let synced_len = next_pat.length;
                after_trk.patterns[usize::from(pat_idx)] = Some(Arc::new(next_pat));
                after_trk.pattern_length = synced_len;
                if after_trk == before_trk {
                    None
                } else {
                    Some(UndoEntry::TrackReplace {
                        rack,
                        track,
                        before: Box::new(before_trk),
                        after: Box::new(after_trk),
                    })
                }
            }
            Command::SetPatternSwing {
                rack,
                track,
                pattern,
                swing_pct,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let before = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pat_idx)]
                .as_ref()
                .map(Arc::clone);
                let mut next_pat = before
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(TrackPatternData::new);
                next_pat.swing_pct = swing_pct.map(|s| s.min(MAX_SWING_PCT));
                Some(UndoEntry::PatternReplace {
                    rack,
                    track,
                    pattern: pat_idx,
                    before,
                    after: Some(Arc::new(next_pat)),
                })
            }
            Command::ClearTrackPattern {
                rack,
                track,
                pattern,
            } => {
                let pat_idx = pattern.min(MAX_PATTERN_INDEX);
                let before = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pat_idx)]
                .as_ref()
                .map(Arc::clone);
                before.as_ref()?;
                Some(UndoEntry::PatternReplace {
                    rack,
                    track,
                    pattern: pat_idx,
                    before,
                    after: None,
                })
            }
            Command::ExecuteContextAction(ContextAction::ClearPattern) => {
                let rack = self.focus.focused_rack;
                let track = self.focus.selected_track;
                let pattern = self.racks[rack.index()]
                    .active_pattern
                    .min(MAX_PATTERN_INDEX);
                let before_pattern = self.racks[rack.index()].tracks[track.index()].patterns
                    [usize::from(pattern)]
                .as_ref()
                .map(Arc::clone);
                let before_len = self.track(rack, track).pattern_length;
                let before_queued = self.racks[rack.index()].queued_pattern;
                let before_epoch = self.pattern_clear_epoch;
                Some(UndoEntry::ClearPattern {
                    rack,
                    track,
                    pattern,
                    before_pattern,
                    after_pattern: None,
                    before_len,
                    after_len: DEFAULT_PATTERN_LENGTH,
                    before_queued,
                    after_queued: None,
                    before_epoch,
                    after_epoch: before_epoch.wrapping_add(1),
                })
            }
            other => self.build_scalar_op(other).map(UndoEntry::Op),
        }
    }

    fn build_scalar_op(&self, cmd: Command) -> Option<ReversibleOp> {
        match cmd {
            Command::SetFocus(after) => {
                if after == self.focus {
                    None
                } else {
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SelectRack(rack) => {
                if rack == self.focus.focused_rack {
                    None
                } else {
                    let mut after = self.focus;
                    after.selected_fx_slot = sync_track_fx_target_for_focus(
                        after.selected_fx_slot,
                        rack,
                        after.selected_track,
                    );
                    after.focused_rack = rack;
                    after.epoch = after.epoch.wrapping_add(1);
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SelectTrack(track) => {
                if track == self.focus.selected_track {
                    None
                } else {
                    let mut after = self.focus;
                    after.selected_fx_slot = sync_track_fx_target_for_focus(
                        after.selected_fx_slot,
                        after.focused_rack,
                        track,
                    );
                    after.selected_track = track;
                    after.epoch = after.epoch.wrapping_add(1);
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SetPadMode(mode) => {
                if mode == self.focus.pad_mode {
                    None
                } else {
                    let mut after = self.focus;
                    after.pad_mode = mode;
                    after.epoch = after.epoch.wrapping_add(1);
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SetRackLayer(layer) => {
                if layer == self.focus.rack_layer {
                    None
                } else {
                    let mut after = self.focus;
                    after.rack_layer = layer;
                    after.epoch = after.epoch.wrapping_add(1);
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SetScreen(after) => {
                if after == self.active_screen {
                    None
                } else {
                    Some(ReversibleOp::Screen {
                        before: self.active_screen,
                        after,
                    })
                }
            }
            Command::SetTrackGainMilli {
                rack,
                track,
                gain_milli,
            } => {
                let after = gain_milli.min(MAX_TRACK_GAIN_MILLI);
                let before = self.racks[rack.index()].tracks[track.index()].gain_milli();
                if after == before {
                    None
                } else {
                    Some(ReversibleOp::TrackGainMilli {
                        rack,
                        track,
                        before,
                        after,
                    })
                }
            }
            Command::SetTrackMute { rack, track, muted }
            | Command::TrackMute { rack, track, muted } => {
                let before = self.racks[rack.index()].tracks[track.index()].mute;
                if muted == before {
                    None
                } else {
                    Some(ReversibleOp::TrackMute {
                        rack,
                        track,
                        before,
                        after: muted,
                    })
                }
            }
            Command::TrackSolo { rack, track, solo } => {
                let before = self.racks[rack.index()].tracks[track.index()].solo;
                if solo == before {
                    None
                } else {
                    Some(ReversibleOp::TrackSolo {
                        rack,
                        track,
                        before,
                        after: solo,
                    })
                }
            }
            Command::TrackVolume {
                rack,
                track,
                volume,
            } => {
                let clamped = finite_clamp(volume, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
                let before = self.racks[rack.index()].tracks[track.index()]
                    .volume
                    .to_bits();
                let after = clamped.to_bits();
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::TrackVolumeBits {
                        rack,
                        track,
                        before,
                        after,
                    })
                }
            }
            Command::TrackPan { rack, track, pan } => {
                let clamped = finite_clamp(pan, MIN_PAN, MAX_PAN, DEFAULT_PAN);
                let before = self.racks[rack.index()].tracks[track.index()].pan.to_bits();
                let after = clamped.to_bits();
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::TrackPanBits {
                        rack,
                        track,
                        before,
                        after,
                    })
                }
            }
            Command::TrackSendA {
                rack,
                track,
                send_a,
            } => {
                let clamped = finite_clamp(send_a, MIN_SEND, MAX_SEND, DEFAULT_SEND);
                let before = self.racks[rack.index()].tracks[track.index()]
                    .send_a
                    .to_bits();
                let after = clamped.to_bits();
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::TrackSendABits {
                        rack,
                        track,
                        before,
                        after,
                    })
                }
            }
            Command::TrackSendB {
                rack,
                track,
                send_b,
            } => {
                let clamped = finite_clamp(send_b, MIN_SEND, MAX_SEND, DEFAULT_SEND);
                let before = self.racks[rack.index()].tracks[track.index()]
                    .send_b
                    .to_bits();
                let after = clamped.to_bits();
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::TrackSendBBits {
                        rack,
                        track,
                        before,
                        after,
                    })
                }
            }
            Command::TrackOutputRoute { rack, track, route } => {
                let before = self.racks[rack.index()].tracks[track.index()].output_route;
                if before == route {
                    None
                } else {
                    Some(ReversibleOp::TrackOutputRoute {
                        rack,
                        track,
                        before,
                        after: route,
                    })
                }
            }
            Command::SetTrackChokeGroup {
                rack,
                track,
                choke_group,
            } => {
                let after = choke_group.min(MAX_CHOKE_GROUP);
                let before = self.racks[rack.index()].tracks[track.index()].choke_group;
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::TrackChokeGroup {
                        rack,
                        track,
                        before,
                        after,
                    })
                }
            }
            Command::SetTrackPatternLength { rack, track, len } => {
                let after = len.clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH);
                let active = self.racks[rack.index()].active_pattern;
                let trk = &self.racks[rack.index()].tracks[track.index()];
                let before = trk.pattern_length;
                let pat_len = trk.pattern(active).map(|p| p.length);
                let needs_pattern_sync = pat_len.is_some_and(|l| l != after)
                    || (pat_len.is_none() && after != DEFAULT_PATTERN_LENGTH);
                if before == after && !needs_pattern_sync {
                    None
                } else {
                    Some(ReversibleOp::TrackPatternLength {
                        rack,
                        track,
                        before,
                        after,
                    })
                }
            }
            Command::SetTrackStretchRatio {
                rack,
                track,
                ratio,
                source_bpm_x100,
            } => {
                let trk = &self.racks[rack.index()].tracks[track.index()];
                let clamped_ratio = finite_clamp(
                    ratio,
                    MIN_STRETCH_RATIO,
                    MAX_STRETCH_RATIO,
                    DEFAULT_STRETCH_RATIO,
                );
                let before_ratio_bits = trk.stretch_ratio.to_bits();
                let after_ratio_bits = clamped_ratio.to_bits();
                let before_bpm_x100 = trk.source_bpm_x100;
                let after_bpm_x100 = source_bpm_x100
                    .map(|b| b.clamp(MIN_BPM_X100, MAX_BPM_X100))
                    .unwrap_or(before_bpm_x100);
                if before_ratio_bits == after_ratio_bits && before_bpm_x100 == after_bpm_x100 {
                    None
                } else {
                    Some(ReversibleOp::TrackStretchRatio {
                        rack,
                        track,
                        before_ratio_bits,
                        after_ratio_bits,
                        before_bpm_x100,
                        after_bpm_x100,
                    })
                }
            }
            Command::SetTrackSidechainSource {
                rack,
                track,
                source,
            } => {
                let before = self.racks[rack.index()].tracks[track.index()].sidechain_source;
                let after = source.map(|(r, t)| {
                    (
                        r.min((RACK_COUNT - 1) as u8),
                        t.min((sp16_core::TRACK_COUNT - 1) as u8),
                    )
                });
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::TrackSidechainSource {
                        rack,
                        track,
                        before,
                        after,
                    })
                }
            }
            Command::SetTrackSamplerQuality {
                rack,
                track,
                sinc16,
            } => {
                let before = self.racks[rack.index()].tracks[track.index()].sampler_sinc16;
                if before == sinc16 {
                    None
                } else {
                    Some(ReversibleOp::TrackSamplerQuality {
                        rack,
                        track,
                        before,
                        after: sinc16,
                    })
                }
            }
            Command::RackMute { rack, muted } => {
                let before = self.racks[rack.index()].mute;
                if before == muted {
                    None
                } else {
                    Some(ReversibleOp::RackMute {
                        rack,
                        before,
                        after: muted,
                    })
                }
            }
            Command::RackSolo { rack, solo } => {
                let before = self.racks[rack.index()].solo;
                if before == solo {
                    None
                } else {
                    Some(ReversibleOp::RackSolo {
                        rack,
                        before,
                        after: solo,
                    })
                }
            }
            Command::RackVolume { rack, volume } => {
                let clamped = finite_clamp(volume, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
                let before = self.racks[rack.index()].volume.to_bits();
                let after = clamped.to_bits();
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::RackVolumeBits {
                        rack,
                        before,
                        after,
                    })
                }
            }
            Command::SetGlobalBusVolume { bus_idx, volume } => {
                let after = volume.min(MAX_BUS_VOL);
                let before = match bus_idx {
                    0 => self.send_a_vol,
                    1 => self.send_b_vol,
                    2 => self.master_vol,
                    _ => return None,
                };
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::GlobalBusVolume {
                        bus_idx,
                        before,
                        after,
                    })
                }
            }
            Command::SetRackActivePattern { rack, pattern } => {
                let after = pattern.min(MAX_PATTERN_INDEX);
                let before = self.racks[rack.index()].active_pattern;
                let prev_queued_pattern = self.racks[rack.index()].queued_pattern;
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::RackActivePattern {
                        rack,
                        before,
                        after,
                        prev_queued_pattern,
                    })
                }
            }
            Command::AssignFxSlot { target, descriptor } => {
                self.build_fx_assign_op(target, descriptor)
            }
            Command::BypassFxSlot(target) => {
                let current = *self.fx_slot(target)?;
                let before = current.to_undo_bits();
                let mut next = current;
                next.bypassed = !next.bypassed;
                let after = next.to_undo_bits();
                Some(ReversibleOp::FxSlot {
                    target,
                    before,
                    after,
                })
            }
            Command::SetFxSlotBypass { target, bypassed } => {
                let current = *self.fx_slot(target)?;
                if current.bypassed == bypassed {
                    return None;
                }
                let before = current.to_undo_bits();
                let mut next = current;
                next.bypassed = bypassed;
                let after = next.to_undo_bits();
                Some(ReversibleOp::FxSlot {
                    target,
                    before,
                    after,
                })
            }
            Command::SetFxSlotParam {
                target,
                param_idx,
                value,
            } => {
                let idx = param_idx as usize;
                if idx >= FX_PARAM_COUNT {
                    return None;
                }
                let current = *self.fx_slot(target)?;
                let clamped = finite_clamp(value, 0.0, 1.0, DEFAULT_FX_PARAM);
                if current.params[idx].to_bits() == clamped.to_bits() {
                    return None;
                }
                let before = current.to_undo_bits();
                let mut next = current;
                next.params[idx] = clamped;
                let after = next.to_undo_bits();
                Some(ReversibleOp::FxSlot {
                    target,
                    before,
                    after,
                })
            }
            Command::SetFxTempoSync { target, enabled } => {
                let current = *self.fx_slot(target)?;
                if current.tempo_sync == enabled {
                    return None;
                }
                let before = current.to_undo_bits();
                let mut next = current;
                next.tempo_sync = enabled;
                let after = next.to_undo_bits();
                Some(ReversibleOp::FxSlot {
                    target,
                    before,
                    after,
                })
            }
            Command::SetFxDelayMode { target, tape_mode } => {
                let current = *self.fx_slot(target)?;
                if current.tape_mode == tape_mode {
                    return None;
                }
                let before = current.to_undo_bits();
                let mut next = current;
                next.tape_mode = tape_mode;
                let after = next.to_undo_bits();
                Some(ReversibleOp::FxSlot {
                    target,
                    before,
                    after,
                })
            }
            Command::SwapTrackFxSlots {
                rack,
                track,
                slot_a,
                slot_b,
            } => {
                if (slot_a as usize) >= TRACK_FX_SLOT_COUNT
                    || (slot_b as usize) >= TRACK_FX_SLOT_COUNT
                    || slot_a == slot_b
                {
                    return None;
                }
                Some(ReversibleOp::SwapTrackFxSlots {
                    rack,
                    track,
                    slot_a,
                    slot_b,
                })
            }
            Command::SetBpmX100(raw) => {
                let after = raw.clamp(MIN_BPM_X100, MAX_BPM_X100);
                if after == self.bpm_x100 {
                    None
                } else {
                    Some(ReversibleOp::BpmX100 {
                        before: self.bpm_x100,
                        after,
                    })
                }
            }
            Command::AdjustKnob { col, delta, fine } => {
                let idx = col as usize;
                let param = self.knobs.get(idx)?;
                let step = KnobParam::effective_delta(delta, fine);
                let after = param.clamped_value(param.value.saturating_add(step));
                if after == param.value {
                    None
                } else {
                    Some(ReversibleOp::KnobValue {
                        col,
                        before: param.value,
                        after,
                    })
                }
            }
            Command::ResetKnobToDefault(col) => {
                let idx = col as usize;
                let param = self.knobs.get(idx)?;
                if param.value == param.default_value {
                    None
                } else {
                    Some(ReversibleOp::KnobValue {
                        col,
                        before: param.value,
                        after: param.default_value,
                    })
                }
            }

            // --- M2 Arranger 4x4 Visual Rack Mask (scalar undoable!) ---
            Command::ArrangerToggleRackMask { section, rack } => {
                let before = self.arranger.sections.get(section)?.rack_mask;
                let after = before ^ (1u16 << rack.index());
                Some(ReversibleOp::ArrangerSectionRackMask {
                    section,
                    before,
                    after,
                })
            }
            Command::ArrangerSetSectionBars { section, bars } => {
                let before = self.arranger.sections.get(section)?.bars;
                let after = ArrangerSection::clamp_bars(bars);
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::ArrangerSectionBars {
                        section,
                        before,
                        after,
                    })
                }
            }
            Command::ArrangerSetRackPattern {
                section,
                rack,
                pattern,
            } => {
                let before = self.arranger.sections.get(section)?.rack_pattern(rack);
                let after = pattern.min(MAX_PATTERN_INDEX);
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::ArrangerSectionRackPattern {
                        section,
                        rack,
                        before,
                        after,
                    })
                }
            }
            Command::ArrangerSetTempoOverride {
                section,
                tempo_override_x100,
            } => {
                let before = self.arranger.sections.get(section)?.tempo_override_x100;
                let after = tempo_override_x100.map(ArrangerSection::clamp_tempo_override);
                if before == after {
                    None
                } else {
                    Some(ReversibleOp::ArrangerSectionTempoOverride {
                        section,
                        before,
                        after,
                    })
                }
            }
            Command::ArrangerSelectSection(idx) => {
                if idx >= self.arranger.sections.len() || idx == self.arranger.active_section {
                    None
                } else {
                    Some(ReversibleOp::ArrangerActiveSection {
                        before: self.arranger.active_section,
                        after: idx,
                    })
                }
            }

            // --- M2 Wave Edit reversible operations ---
            Command::WaveEditTrim { start, end } => {
                let before_total = self.wave_edit.total_frames;
                let before_start = self.wave_edit.trim_start;
                let before_end = self.wave_edit.trim_end;
                let (after_total, after_start, after_end) = if before_total > 0 {
                    let clamped_end = end.min(before_total);
                    let clamped_start = start.min(clamped_end);
                    (before_total, clamped_start, clamped_end)
                } else {
                    let clamped_start = start.min(end);
                    (end, clamped_start, end)
                };
                if before_total == after_total
                    && before_start == after_start
                    && before_end == after_end
                {
                    None
                } else {
                    Some(ReversibleOp::WaveEditTrim {
                        before_total,
                        after_total,
                        before_start,
                        after_start,
                        before_end,
                        after_end,
                    })
                }
            }
            Command::WaveEditNormalize => {
                if self.wave_edit.normalized {
                    None
                } else {
                    Some(ReversibleOp::WaveEditNormalized {
                        before: false,
                        after: true,
                    })
                }
            }
            Command::WaveEditFade {
                fade_in_frames,
                fade_out_frames,
            } => {
                let max_len = if self.wave_edit.active_frames() > 0 {
                    self.wave_edit.active_frames()
                } else {
                    self.wave_edit.total_frames
                };
                let (after_in, after_out) = if max_len > 0 {
                    (fade_in_frames.min(max_len), fade_out_frames.min(max_len))
                } else {
                    (fade_in_frames, fade_out_frames)
                };
                if after_in == self.wave_edit.fade_in_frames
                    && after_out == self.wave_edit.fade_out_frames
                {
                    None
                } else {
                    Some(ReversibleOp::WaveEditFade {
                        before_in: self.wave_edit.fade_in_frames,
                        after_in,
                        before_out: self.wave_edit.fade_out_frames,
                        after_out,
                    })
                }
            }
            Command::WaveEditReverse => Some(ReversibleOp::WaveEditReversed {
                before: self.wave_edit.reversed,
                after: !self.wave_edit.reversed,
            }),
            Command::WaveEditScale(pct) => {
                let after = WaveEditState::clamp_scale_pct(pct);
                if after == self.wave_edit.scale_pct {
                    None
                } else {
                    Some(ReversibleOp::WaveEditScale {
                        before: self.wave_edit.scale_pct,
                        after,
                    })
                }
            }

            // --- M2 Prophet-6 AFS Exclusive Arbitration ---
            Command::Prophet6Claim(owner) => {
                if owner == self.prophet6.owner {
                    None
                } else {
                    Some(ReversibleOp::Prophet6Owner {
                        before: self.prophet6.owner,
                        after: owner,
                    })
                }
            }
            Command::Prophet6Release => {
                if self.prophet6.owner == Prophet6Owner::None {
                    None
                } else {
                    Some(ReversibleOp::Prophet6Owner {
                        before: self.prophet6.owner,
                        after: Prophet6Owner::None,
                    })
                }
            }
            Command::Prophet6SetParam { index, value } => {
                let before_val = self.prophet6.param(index)?;
                let after_val = Prophet6State::sanitize_param(index, value)?;
                if before_val.to_bits() == after_val.to_bits() {
                    None
                } else {
                    Some(ReversibleOp::Prophet6ParamBits {
                        index,
                        before: before_val.to_bits(),
                        after: after_val.to_bits(),
                    })
                }
            }
            Command::Prophet6SetBypass(bypassed) => {
                if self.prophet6.bypassed == bypassed {
                    None
                } else {
                    Some(ReversibleOp::Prophet6Bypass {
                        before: self.prophet6.bypassed,
                        after: bypassed,
                    })
                }
            }

            // --- M2 Context Action Sheet scalar undoable actions ---
            Command::ExecuteContextAction(ContextAction::AssignProphet6) => {
                let rack = self.focus.focused_rack;
                let track = self.focus.selected_track;
                let target_owner = Prophet6Owner::Track(rack, track);
                if self.prophet6.owner == target_owner {
                    None
                } else {
                    Some(ReversibleOp::Prophet6Owner {
                        before: self.prophet6.owner,
                        after: target_owner,
                    })
                }
            }
            Command::SetLaunchMode(mode) => {
                if mode == self.launch_mode {
                    None
                } else {
                    Some(ReversibleOp::LaunchMode {
                        before: self.launch_mode,
                        after: mode,
                    })
                }
            }
            Command::SetXyFxMode(mode) => {
                if mode == self.xy_fx.mode {
                    None
                } else {
                    let mut after = self.xy_fx;
                    after.mode = mode;
                    Some(ReversibleOp::XyFx {
                        before: self.xy_fx,
                        after,
                    })
                }
            }
            Command::SetXyFxPosition { x, y, touch } => {
                let mut after = self.xy_fx;
                after.x = finite_clamp(x, 0.0, 1.0, 0.5);
                after.y = finite_clamp(y, 0.0, 1.0, 0.5);
                after.touch = touch;
                if after == self.xy_fx {
                    None
                } else {
                    Some(ReversibleOp::XyFx {
                        before: self.xy_fx,
                        after,
                    })
                }
            }
            Command::SetXyFxToggle {
                hold,
                latch,
                strip_enabled,
                bypass,
                reverse,
                limiter,
            } => {
                let mut after = self.xy_fx;
                if let Some(v) = hold {
                    after.hold = v;
                }
                if let Some(v) = latch {
                    after.latch = v;
                }
                if let Some(v) = strip_enabled {
                    after.strip_enabled = v;
                }
                if let Some(v) = bypass {
                    after.bypass = v;
                }
                if let Some(v) = reverse {
                    after.reverse = v;
                }
                if let Some(v) = limiter {
                    after.limiter = v;
                }
                if after == self.xy_fx {
                    None
                } else {
                    Some(ReversibleOp::XyFx {
                        before: self.xy_fx,
                        after,
                    })
                }
            }
            Command::SetXyFxMix(mix) => {
                let mut after = self.xy_fx;
                after.mix = finite_clamp(mix, 0.0, 1.0, 1.0);
                if after == self.xy_fx {
                    None
                } else {
                    Some(ReversibleOp::XyFx {
                        before: self.xy_fx,
                        after,
                    })
                }
            }
            Command::SetXyFxTarget(target) => {
                if !xy_fx_target_in_bounds(target) {
                    return None;
                }
                if target == self.xy_fx.target {
                    None
                } else {
                    let mut after = self.xy_fx;
                    after.target = target;
                    Some(ReversibleOp::XyFx {
                        before: self.xy_fx,
                        after,
                    })
                }
            }
            Command::SetXyFxReleaseMs(ms) => {
                let mut after = self.xy_fx;
                after.release_ms = finite_clamp(ms, 0.0, 2000.0, 120.0);
                if after == self.xy_fx {
                    None
                } else {
                    Some(ReversibleOp::XyFx {
                        before: self.xy_fx,
                        after,
                    })
                }
            }
            Command::SetXyFxTrackMask(mask) => {
                if mask == self.xy_fx.track_mask {
                    None
                } else {
                    let mut after = self.xy_fx;
                    after.track_mask = mask;
                    Some(ReversibleOp::XyFx {
                        before: self.xy_fx,
                        after,
                    })
                }
            }
            _ => None,
        }
    }

    fn record_entry(&mut self, entry: UndoEntry) {
        if self.undo_log.has_active_tx() {
            let _ = self.undo_log.record_entry(entry);
        } else if self.undo_log.begin_tx(0).is_ok() {
            let _ = self.undo_log.record_entry(entry);
            let _ = self.undo_log.commit_tx();
        }
    }

    fn set_knob_value(&mut self, col: u8, val: i32) {
        let idx = col as usize;
        if let Some(param) = self.knobs.get_mut(idx) {
            let clamped = param.clamped_value(val);
            param.value = clamped;
            if idx == SWING_KNOB_COL {
                self.swing_pct = clamped as u8;
            }
        }
    }

    fn set_fx_slot_state(&mut self, target: FxSlotTarget, state: FxSlotState) {
        match target {
            FxSlotTarget::Track { rack, track, slot } => {
                let racks = Arc::make_mut(&mut self.racks);
                if let Some(dst) = racks[rack.index()].tracks[track.index()]
                    .fx_slots
                    .get_mut(slot as usize)
                {
                    *dst = state;
                }
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            FxSlotTarget::Rack { rack, slot } => {
                let racks = Arc::make_mut(&mut self.racks);
                if let Some(dst) = racks[rack.index()].fx_slots.get_mut(slot as usize) {
                    *dst = state;
                }
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            FxSlotTarget::SendA { slot } => {
                if let Some(dst) = self.global_buses.send_a_fx.get_mut(slot as usize) {
                    *dst = state;
                }
            }
            FxSlotTarget::SendB { slot } => {
                if let Some(dst) = self.global_buses.send_b_fx.get_mut(slot as usize) {
                    *dst = state;
                }
            }
            FxSlotTarget::Master { slot } => {
                if let Some(dst) = self.global_buses.master_fx.get_mut(slot as usize) {
                    *dst = state;
                }
            }
        }
    }

    fn swap_track_fx_slots(&mut self, rack: RackId, track: TrackId, slot_a: u8, slot_b: u8) {
        let a = slot_a as usize;
        let b = slot_b as usize;
        if a < TRACK_FX_SLOT_COUNT && b < TRACK_FX_SLOT_COUNT && a != b {
            let racks = Arc::make_mut(&mut self.racks);
            racks[rack.index()].tracks[track.index()]
                .fx_slots
                .swap(a, b);
            self.dirty_scenes_mask |= 1u16 << rack.index();
            self.persisted_revision = self.persisted_revision.wrapping_add(1);
            self.undo_log.bump_state_id();
        }
    }

    fn mark_dirty_for_op(&mut self, op: ReversibleOp) {
        match op {
            ReversibleOp::TrackGainMilli { rack, .. }
            | ReversibleOp::TrackMute { rack, .. }
            | ReversibleOp::TrackSolo { rack, .. }
            | ReversibleOp::TrackVolumeBits { rack, .. }
            | ReversibleOp::TrackPanBits { rack, .. }
            | ReversibleOp::TrackSendABits { rack, .. }
            | ReversibleOp::TrackSendBBits { rack, .. }
            | ReversibleOp::TrackOutputRoute { rack, .. }
            | ReversibleOp::TrackChokeGroup { rack, .. }
            | ReversibleOp::TrackPatternLength { rack, .. }
            | ReversibleOp::TrackStretchRatio { rack, .. }
            | ReversibleOp::TrackSidechainSource { rack, .. }
            | ReversibleOp::TrackSamplerQuality { rack, .. }
            | ReversibleOp::RackMute { rack, .. }
            | ReversibleOp::RackSolo { rack, .. }
            | ReversibleOp::RackVolumeBits { rack, .. }
            | ReversibleOp::RackActivePattern { rack, .. }
            | ReversibleOp::SwapTrackFxSlots { rack, .. } => {
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            ReversibleOp::FxSlot {
                target: FxSlotTarget::Track { rack, .. } | FxSlotTarget::Rack { rack, .. },
                ..
            } => {
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            _ => {}
        }
    }

    fn apply_entry_after(&mut self, entry: &UndoEntry) {
        match entry {
            UndoEntry::Op(op) => self.apply_op_after(*op),
            UndoEntry::TrackSample {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].sample_id = after.clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::TrackName {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].name = after.clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::RackName { rack, after, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].name = after.clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::ProjectName { after, .. } => {
                self.project_name = after.clone();
            }
            UndoEntry::ArrangerAddSection {
                index,
                section,
                after_active,
                ..
            } => {
                let pos = (*index).min(self.arranger.sections.len());
                self.arranger.sections.insert(pos, (**section).clone());
                self.arranger.active_section =
                    (*after_active).min(self.arranger.sections.len().saturating_sub(1));
            }
            UndoEntry::ArrangerRemoveSection {
                index,
                after_active,
                ..
            } => {
                if *index < self.arranger.sections.len() {
                    let _ = self.arranger.sections.remove(*index);
                }
                if self.arranger.sections.is_empty() {
                    self.arranger.active_section = 0;
                } else {
                    self.arranger.active_section =
                        (*after_active).min(self.arranger.sections.len() - 1);
                }
            }
            UndoEntry::WaveEditSlices { after, .. } => {
                self.wave_edit.slice_markers = after.clone();
            }
            UndoEntry::TrackReplace {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()] = (**after).clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::RackReplace { rack, after, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()] = (**after).clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::PatternReplace {
                rack,
                track,
                pattern,
                after,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                let idx = usize::from((*pattern).min(MAX_PATTERN_INDEX));
                racks[rack.index()].tracks[track.index()].patterns[idx] =
                    after.as_ref().map(Arc::clone);
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::ClearPattern {
                rack,
                track,
                pattern,
                after_pattern,
                after_len,
                after_queued,
                after_epoch,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                let idx = usize::from((*pattern).min(MAX_PATTERN_INDEX));
                racks[rack.index()].queued_pattern = *after_queued;
                racks[rack.index()].tracks[track.index()].patterns[idx] =
                    after_pattern.as_ref().map(Arc::clone);
                racks[rack.index()].tracks[track.index()].pattern_length = *after_len;
                self.pattern_clear_epoch = *after_epoch;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::FxPresetApplied {
                target,
                after_slot,
                after_clap,
                ..
            } => {
                self.set_fx_slot_state(*target, FxSlotState::from_undo_bits(*after_slot));
                match after_clap {
                    Some(rec) => {
                        self.clap_slots.insert(*target, (**rec).clone());
                    }
                    None => {
                        self.clap_slots.remove(target);
                    }
                }
            }
        }
    }

    fn apply_entry_before(&mut self, entry: &UndoEntry) {
        match entry {
            UndoEntry::Op(op) => self.apply_op_before(*op),
            UndoEntry::TrackSample {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].sample_id = before.clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::TrackName {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].name = before.clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::RackName { rack, before, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].name = before.clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::ProjectName { before, .. } => {
                self.project_name = before.clone();
            }
            UndoEntry::ArrangerAddSection {
                index,
                before_active,
                ..
            } => {
                if *index < self.arranger.sections.len() {
                    let _ = self.arranger.sections.remove(*index);
                }
                if self.arranger.sections.is_empty() {
                    self.arranger.active_section = 0;
                } else {
                    self.arranger.active_section =
                        (*before_active).min(self.arranger.sections.len() - 1);
                }
            }
            UndoEntry::ArrangerRemoveSection {
                index,
                section,
                before_active,
                ..
            } => {
                let pos = (*index).min(self.arranger.sections.len());
                self.arranger.sections.insert(pos, (**section).clone());
                self.arranger.active_section =
                    (*before_active).min(self.arranger.sections.len().saturating_sub(1));
            }
            UndoEntry::WaveEditSlices { before, .. } => {
                self.wave_edit.slice_markers = before.clone();
            }
            UndoEntry::TrackReplace {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()] = (**before).clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::RackReplace { rack, before, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()] = (**before).clone();
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::PatternReplace {
                rack,
                track,
                pattern,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                let idx = usize::from((*pattern).min(MAX_PATTERN_INDEX));
                racks[rack.index()].tracks[track.index()].patterns[idx] =
                    before.as_ref().map(Arc::clone);
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::ClearPattern {
                rack,
                track,
                pattern,
                before_pattern,
                before_len,
                before_queued,
                before_epoch,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                let idx = usize::from((*pattern).min(MAX_PATTERN_INDEX));
                racks[rack.index()].queued_pattern = *before_queued;
                racks[rack.index()].tracks[track.index()].patterns[idx] =
                    before_pattern.as_ref().map(Arc::clone);
                racks[rack.index()].tracks[track.index()].pattern_length = *before_len;
                self.pattern_clear_epoch = *before_epoch;
                self.dirty_scenes_mask |= 1u16 << rack.index();
                self.persisted_revision = self.persisted_revision.wrapping_add(1);
                self.undo_log.bump_state_id();
            }
            UndoEntry::FxPresetApplied {
                target,
                before_slot,
                before_clap,
                ..
            } => {
                self.set_fx_slot_state(*target, FxSlotState::from_undo_bits(*before_slot));
                match before_clap {
                    Some(rec) => {
                        self.clap_slots.insert(*target, (**rec).clone());
                    }
                    None => {
                        self.clap_slots.remove(target);
                    }
                }
            }
        }
    }

    fn apply_op_after(&mut self, op: ReversibleOp) {
        self.mark_dirty_for_op(op);
        match op {
            ReversibleOp::Focus { after, .. } => self.focus = after,
            ReversibleOp::Screen { before, after } => {
                if before != ScreenId::TouchCal {
                    self.previous_screen = before;
                }
                self.active_screen = after;
            }
            ReversibleOp::TrackGainMilli {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].set_gain_milli(after);
            }
            ReversibleOp::TrackMute {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].mute = after;
            }
            ReversibleOp::TrackSolo {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].solo = after;
            }
            ReversibleOp::TrackVolumeBits {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].volume = f32::from_bits(after);
            }
            ReversibleOp::TrackPanBits {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].pan = f32::from_bits(after);
            }
            ReversibleOp::TrackSendABits {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].send_a = f32::from_bits(after);
            }
            ReversibleOp::TrackSendBBits {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].send_b = f32::from_bits(after);
            }
            ReversibleOp::TrackOutputRoute {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].output_route = after;
            }
            ReversibleOp::TrackChokeGroup {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].choke_group = after;
            }
            ReversibleOp::TrackPatternLength {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                let r_idx = rack.index();
                let t_idx = track.index();
                let active = racks[r_idx].active_pattern;
                let trk = &mut racks[r_idx].tracks[t_idx];
                trk.pattern_length = after;
                let active_idx = usize::from(active.min(MAX_PATTERN_INDEX));
                if trk.patterns[active_idx].is_some() || after != DEFAULT_PATTERN_LENGTH {
                    trk.pattern_mut(active).length = after;
                }
            }
            ReversibleOp::TrackStretchRatio {
                rack,
                track,
                after_ratio_bits,
                after_bpm_x100,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                let trk = &mut racks[rack.index()].tracks[track.index()];
                trk.stretch_ratio = f32::from_bits(after_ratio_bits);
                trk.source_bpm_x100 = after_bpm_x100;
            }
            ReversibleOp::TrackSidechainSource {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].sidechain_source = after;
            }
            ReversibleOp::TrackSamplerQuality {
                rack, track, after, ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].sampler_sinc16 = after;
            }
            ReversibleOp::RackMute { rack, after, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].mute = after;
            }
            ReversibleOp::RackSolo { rack, after, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].solo = after;
            }
            ReversibleOp::RackVolumeBits { rack, after, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].volume = f32::from_bits(after);
            }
            ReversibleOp::RackActivePattern { rack, after, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].active_pattern = after;
                racks[rack.index()].queued_pattern = None;
            }
            ReversibleOp::FxSlot { target, after, .. } => {
                self.set_fx_slot_state(target, FxSlotState::from_undo_bits(after));
            }
            ReversibleOp::SwapTrackFxSlots {
                rack,
                track,
                slot_a,
                slot_b,
            } => {
                self.swap_track_fx_slots(rack, track, slot_a, slot_b);
            }
            ReversibleOp::BpmX100 { after, .. } => self.bpm_x100 = after,
            ReversibleOp::KnobValue { col, after, .. } => self.set_knob_value(col, after),
            ReversibleOp::ArrangerSectionRackMask { section, after, .. } => {
                if let Some(sec) = self.arranger.sections.get_mut(section) {
                    sec.rack_mask = after;
                }
            }
            ReversibleOp::ArrangerSectionBars { section, after, .. } => {
                if let Some(sec) = self.arranger.sections.get_mut(section) {
                    sec.bars = after;
                }
            }
            ReversibleOp::ArrangerSectionRackPattern {
                section,
                rack,
                after,
                ..
            } => {
                if let Some(sec) = self.arranger.sections.get_mut(section) {
                    sec.set_rack_pattern(rack, after);
                }
            }
            ReversibleOp::ArrangerSectionTempoOverride { section, after, .. } => {
                if let Some(sec) = self.arranger.sections.get_mut(section) {
                    sec.tempo_override_x100 = after;
                }
            }
            ReversibleOp::ArrangerActiveSection { after, .. } => {
                if after < self.arranger.sections.len() {
                    self.arranger.active_section = after;
                }
            }
            ReversibleOp::WaveEditTrim {
                after_total,
                after_start,
                after_end,
                ..
            } => {
                self.wave_edit.total_frames = after_total;
                self.wave_edit.trim_start = after_start;
                self.wave_edit.trim_end = after_end;
            }
            ReversibleOp::WaveEditNormalized { after, .. } => {
                self.wave_edit.normalized = after;
            }
            ReversibleOp::WaveEditFade {
                after_in,
                after_out,
                ..
            } => {
                self.wave_edit.fade_in_frames = after_in;
                self.wave_edit.fade_out_frames = after_out;
            }
            ReversibleOp::WaveEditReversed { after, .. } => {
                self.wave_edit.reversed = after;
            }
            ReversibleOp::WaveEditScale { after, .. } => {
                self.wave_edit.scale_pct = after;
            }
            ReversibleOp::Prophet6Owner { after, .. } => {
                self.prophet6.owner = after;
                self.prophet6.pin133_locked_zero = true;
            }
            ReversibleOp::Prophet6ParamBits { index, after, .. } => {
                let _ = self.prophet6.set_param(index, f32::from_bits(after));
                self.prophet6.pin133_locked_zero = true;
            }
            ReversibleOp::Prophet6Bypass { after, .. } => {
                self.prophet6.bypassed = after;
                self.prophet6.pin133_locked_zero = true;
            }
            ReversibleOp::LaunchMode { after, .. } => {
                self.launch_mode = after;
            }
            ReversibleOp::GlobalBusVolume { bus_idx, after, .. } => {
                self.apply_global_bus_volume(bus_idx, after);
            }
            ReversibleOp::XyFx { after, .. } => {
                self.xy_fx = after;
            }
        }
    }

    fn apply_global_bus_volume(&mut self, bus_idx: u8, vol: u8) {
        let clamped = vol.min(MAX_BUS_VOL);
        let linear = bus_vol_u8_to_linear(clamped);
        match bus_idx {
            0 => {
                self.send_a_vol = clamped;
                self.global_buses.send_a_return = linear;
            }
            1 => {
                self.send_b_vol = clamped;
                self.global_buses.send_b_return = linear;
            }
            2 => {
                self.master_vol = clamped;
                self.global_buses.master_volume = linear;
            }
            _ => {}
        }
    }

    fn apply_op_before(&mut self, op: ReversibleOp) {
        self.mark_dirty_for_op(op);
        match op {
            ReversibleOp::Focus { before, .. } => self.focus = before,
            ReversibleOp::Screen { before, .. } => {
                self.active_screen = before;
                if before == ScreenId::Home {
                    self.previous_screen = ScreenId::Home;
                }
            }
            ReversibleOp::TrackGainMilli {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].set_gain_milli(before);
            }
            ReversibleOp::TrackMute {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].mute = before;
            }
            ReversibleOp::TrackSolo {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].solo = before;
            }
            ReversibleOp::TrackVolumeBits {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].volume = f32::from_bits(before);
            }
            ReversibleOp::TrackPanBits {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].pan = f32::from_bits(before);
            }
            ReversibleOp::TrackSendABits {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].send_a = f32::from_bits(before);
            }
            ReversibleOp::TrackSendBBits {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].send_b = f32::from_bits(before);
            }
            ReversibleOp::TrackOutputRoute {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].output_route = before;
            }
            ReversibleOp::TrackChokeGroup {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].choke_group = before;
            }
            ReversibleOp::TrackPatternLength {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                let r_idx = rack.index();
                let t_idx = track.index();
                let active = racks[r_idx].active_pattern;
                let trk = &mut racks[r_idx].tracks[t_idx];
                trk.pattern_length = before;
                let active_idx = usize::from(active.min(MAX_PATTERN_INDEX));
                if trk.patterns[active_idx].is_some() || before != DEFAULT_PATTERN_LENGTH {
                    trk.pattern_mut(active).length = before;
                }
            }
            ReversibleOp::TrackStretchRatio {
                rack,
                track,
                before_ratio_bits,
                before_bpm_x100,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                let trk = &mut racks[rack.index()].tracks[track.index()];
                trk.stretch_ratio = f32::from_bits(before_ratio_bits);
                trk.source_bpm_x100 = before_bpm_x100;
            }
            ReversibleOp::TrackSidechainSource {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].sidechain_source = before;
            }
            ReversibleOp::TrackSamplerQuality {
                rack,
                track,
                before,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].tracks[track.index()].sampler_sinc16 = before;
            }
            ReversibleOp::RackMute { rack, before, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].mute = before;
            }
            ReversibleOp::RackSolo { rack, before, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].solo = before;
            }
            ReversibleOp::RackVolumeBits { rack, before, .. } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].volume = f32::from_bits(before);
            }
            ReversibleOp::RackActivePattern {
                rack,
                before,
                prev_queued_pattern,
                ..
            } => {
                let racks = Arc::make_mut(&mut self.racks);
                racks[rack.index()].active_pattern = before;
                racks[rack.index()].queued_pattern = prev_queued_pattern;
            }
            ReversibleOp::FxSlot { target, before, .. } => {
                self.set_fx_slot_state(target, FxSlotState::from_undo_bits(before));
            }
            ReversibleOp::SwapTrackFxSlots {
                rack,
                track,
                slot_a,
                slot_b,
            } => {
                self.swap_track_fx_slots(rack, track, slot_a, slot_b);
            }
            ReversibleOp::BpmX100 { before, .. } => self.bpm_x100 = before,
            ReversibleOp::KnobValue { col, before, .. } => self.set_knob_value(col, before),
            ReversibleOp::ArrangerSectionRackMask {
                section, before, ..
            } => {
                if let Some(sec) = self.arranger.sections.get_mut(section) {
                    sec.rack_mask = before;
                }
            }
            ReversibleOp::ArrangerSectionBars {
                section, before, ..
            } => {
                if let Some(sec) = self.arranger.sections.get_mut(section) {
                    sec.bars = before;
                }
            }
            ReversibleOp::ArrangerSectionRackPattern {
                section,
                rack,
                before,
                ..
            } => {
                if let Some(sec) = self.arranger.sections.get_mut(section) {
                    sec.set_rack_pattern(rack, before);
                }
            }
            ReversibleOp::ArrangerSectionTempoOverride {
                section, before, ..
            } => {
                if let Some(sec) = self.arranger.sections.get_mut(section) {
                    sec.tempo_override_x100 = before;
                }
            }
            ReversibleOp::ArrangerActiveSection { before, .. } => {
                if before < self.arranger.sections.len() {
                    self.arranger.active_section = before;
                }
            }
            ReversibleOp::WaveEditTrim {
                before_total,
                before_start,
                before_end,
                ..
            } => {
                self.wave_edit.total_frames = before_total;
                self.wave_edit.trim_start = before_start;
                self.wave_edit.trim_end = before_end;
            }
            ReversibleOp::WaveEditNormalized { before, .. } => {
                self.wave_edit.normalized = before;
            }
            ReversibleOp::WaveEditFade {
                before_in,
                before_out,
                ..
            } => {
                self.wave_edit.fade_in_frames = before_in;
                self.wave_edit.fade_out_frames = before_out;
            }
            ReversibleOp::WaveEditReversed { before, .. } => {
                self.wave_edit.reversed = before;
            }
            ReversibleOp::WaveEditScale { before, .. } => {
                self.wave_edit.scale_pct = before;
            }
            ReversibleOp::Prophet6Owner { before, .. } => {
                self.prophet6.owner = before;
                self.prophet6.pin133_locked_zero = true;
            }
            ReversibleOp::Prophet6ParamBits { index, before, .. } => {
                let _ = self.prophet6.set_param(index, f32::from_bits(before));
                self.prophet6.pin133_locked_zero = true;
            }
            ReversibleOp::Prophet6Bypass { before, .. } => {
                self.prophet6.bypassed = before;
                self.prophet6.pin133_locked_zero = true;
            }
            ReversibleOp::LaunchMode { before, .. } => {
                self.launch_mode = before;
            }
            ReversibleOp::GlobalBusVolume {
                bus_idx, before, ..
            } => {
                self.apply_global_bus_volume(bus_idx, before);
            }
            ReversibleOp::XyFx { before, .. } => {
                self.xy_fx = before;
            }
        }
    }
}

impl Default for AppModel {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transactional_undo_log_commit_rollback_undo_redo_and_bound() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t2 = TrackId::from_const(2);

        assert!(model.begin_tx(10).is_ok());
        model.dispatch(Command::SetBpmX100(13_500));
        model.dispatch(Command::SetTrackGainMilli {
            rack: r0,
            track: t2,
            gain_milli: 750,
        });
        assert_eq!(model.bpm_x100(), 13_500);
        assert_eq!(model.track_gain_milli(r0, t2), 750);

        assert_eq!(model.rollback_tx(), Ok(()));
        assert_eq!(model.bpm_x100(), DEFAULT_BPM_X100);
        assert_eq!(model.track_gain_milli(r0, t2), DEFAULT_TRACK_GAIN_MILLI);
        assert_eq!(model.undo_log().undo_len(), 0);

        assert!(model.begin_tx(11).is_ok());
        model.dispatch(Command::SetBpmX100(12_800));
        model.dispatch(Command::SetTrackMute {
            rack: r0,
            track: t2,
            muted: true,
        });
        assert!(model.commit_tx().is_ok());
        assert_eq!(model.undo_log().undo_len(), 1);

        model.dispatch(Command::Undo);
        assert_eq!(model.bpm_x100(), DEFAULT_BPM_X100);
        assert!(!model.track_muted(r0, t2));
        assert_eq!(model.undo_log().redo_len(), 1);

        model.dispatch(Command::Redo);
        assert_eq!(model.bpm_x100(), 12_800);
        assert!(model.track_muted(r0, t2));
    }

    #[test]
    fn undo_log_evicts_oldest_beyond_256_groups() {
        let mut model = AppModel::new();
        for idx in 0u16..300u16 {
            let bpm = MIN_BPM_X100 + 100 + idx;
            model.dispatch(Command::SetBpmX100(bpm));
        }
        assert_eq!(model.undo_log().undo_len(), MAX_UNDO_GROUPS);
    }

    #[test]
    fn touch_cal_5_point_fsm_solve_test_save_abort_and_singular_rejection() {
        let mut model = AppModel::new();
        let initial_cal = model.config().touch_calibration;

        model.dispatch(Command::SetScreen(ScreenId::Utility));
        model.dispatch(Command::SetUtilityTab(UtilityTab::TouchCal));
        model.dispatch(Command::StartTouchCal);
        assert_eq!(model.active_screen(), ScreenId::TouchCal);
        assert_eq!(model.touch_cal().map(|s| s.step), Some(0));

        // Collinear samples must fail with SingularMatrix, reset step to 0, and leave saved cal untouched.
        let collinear = [
            RawTouchSample::new(100, 100),
            RawTouchSample::new(250, 250),
            RawTouchSample::new(400, 400),
            RawTouchSample::new(550, 550),
            RawTouchSample::new(700, 700),
        ];
        for s in collinear {
            model.dispatch(Command::RecordTouchCalSample(s));
        }
        if let Some(cal_state) = model.touch_cal() {
            assert_eq!(cal_state.step, 0);
            assert_eq!(cal_state.candidate, None);
            assert_eq!(cal_state.last_error, Some(TouchCalError::SingularMatrix));
        }
        assert_eq!(model.config().touch_calibration, initial_cal);

        // SaveTouchCal without candidate is a safe no-op.
        model.dispatch(Command::SaveTouchCal);
        assert_eq!(model.active_screen(), ScreenId::TouchCal);

        // Valid 5-point capture matching targets: (40,40), (760,40), (760,440), (40,440), (400,240).
        let valid_samples = [
            RawTouchSample::new(920, 90),
            RawTouchSample::new(80, 90),
            RawTouchSample::new(80, 870),
            RawTouchSample::new(920, 870),
            RawTouchSample::new(500, 480),
        ];
        for s in valid_samples {
            model.dispatch(Command::RecordTouchCalSample(s));
        }
        assert!(model
            .touch_cal()
            .is_some_and(TouchCalState::is_ready_to_save));

        // Test live crosshair mapping via candidate before saving.
        model.dispatch(Command::TestTouchCalSample(RawTouchSample::new(500, 480)));
        let test_pt = model.touch_cal().and_then(|s| s.test_point);
        assert!(test_pt.is_some());
        if let Some(pt) = test_pt {
            assert!(pt.x.abs_diff(400) <= 2 && pt.y.abs_diff(240) <= 2);
        }

        // Abort via NavigateBack preserves prior calibration and returns to Utility/TouchCal.
        model.dispatch(Command::NavigateBack);
        assert_eq!(model.active_screen(), ScreenId::Utility);
        assert_eq!(model.utility_tab(), UtilityTab::TouchCal);
        assert!(model.touch_cal().is_none());
        assert_eq!(model.config().touch_calibration, initial_cal);

        // Repeat valid capture and commit via SaveTouchCal.
        model.dispatch(Command::StartTouchCal);
        for s in valid_samples {
            model.dispatch(Command::RecordTouchCalSample(s));
        }
        let solved_candidate = model.touch_cal().and_then(|s| s.candidate);
        assert!(solved_candidate.is_some());
        model.dispatch(Command::SaveTouchCal);
        assert_eq!(model.active_screen(), ScreenId::Utility);
        assert_eq!(model.utility_tab(), UtilityTab::TouchCal);
        assert!(model.touch_cal().is_none());
        assert_eq!(Some(model.config().touch_calibration), solved_candidate);

        // ResetTouchCalDefault restores factory_default().
        model.dispatch(Command::ResetTouchCalDefault);
        assert_eq!(
            model.config().touch_calibration,
            TouchCalibration::factory_default()
        );
    }

    #[test]
    fn power_sheet_knobs_undo_and_navigate_back_workflows() {
        let mut model = AppModel::new();

        // WF-01 Power sheet open, close via BACK, and exit requests.
        model.dispatch(Command::OpenPowerSheet);
        let snap_open = model.snapshot();
        assert!(snap_open.power_sheet_open);
        assert_eq!(snap_open.active_modal(), Some(ModalSnapshot::PowerSheet));

        model.dispatch(Command::NavigateBack);
        assert!(!model.snapshot().power_sheet_open);

        model.dispatch(Command::OpenPowerSheet);
        model.dispatch(Command::RequestReturnToBootmenu);
        assert_eq!(
            model.snapshot().pending_exit,
            Some(ExitRequest::ReturnToBootmenu)
        );
        assert!(!model.snapshot().power_sheet_open);

        model.dispatch(Command::RequestSafePowerOff);
        assert_eq!(
            model.snapshot().pending_exit,
            Some(ExitRequest::SafePowerOff)
        );

        // WF-03 Knobs adjust (coarse & fine), SWING sync, INV-V3-07 ResetKnobToDefault + Undo/Redo.
        model.dispatch(Command::AdjustKnob {
            col: 0,
            delta: -25,
            fine: false,
        });
        assert_eq!(model.knobs()[0].value, 75);

        model.dispatch(Command::AdjustKnob {
            col: 0,
            delta: 20,
            fine: true,
        });
        assert_eq!(model.knobs()[0].value, 77);

        model.dispatch(Command::ResetKnobToDefault(0));
        assert_eq!(model.knobs()[0].value, 100);

        model.dispatch(Command::Undo);
        assert_eq!(model.knobs()[0].value, 77);
        model.dispatch(Command::Redo);
        assert_eq!(model.knobs()[0].value, 100);

        // SWING knob (col 5) stays synced with swing_pct and clamps to 0..=75.
        model.dispatch(Command::AdjustKnob {
            col: 5,
            delta: 40,
            fine: false,
        });
        assert_eq!(model.swing_pct(), MAX_SWING_PCT);
        assert_eq!(model.knobs()[5].value, MAX_SWING_PCT as i32);

        model.dispatch(Command::ResetKnobToDefault(5));
        assert_eq!(model.swing_pct(), DEFAULT_SWING_PCT);

        // Utility controls clamp properly.
        model.dispatch(Command::SetBacklightLevel(99));
        assert_eq!(model.config().backlight_level, MAX_BACKLIGHT_LEVEL);
        model.dispatch(Command::SetBacklightLevel(0));
        assert_eq!(model.config().backlight_level, MIN_BACKLIGHT_LEVEL);

        model.dispatch(Command::SetLedDimmer(99));
        assert_eq!(model.config().led_dimmer, MAX_LED_DIMMER);
        model.dispatch(Command::SetLedDimmer(0));
        assert_eq!(model.config().led_dimmer, MIN_LED_DIMMER);

        model.dispatch(Command::SetHeaderTelemetry(HeaderTelemetryMode::Cpu));
        assert_eq!(model.config().header_telemetry, HeaderTelemetryMode::Cpu);

        // Rack layer toggle + BACK on Home returns to Track layer.
        model.dispatch(Command::ToggleRackLayerView);
        assert!(model.rack_layer_view());
        model.dispatch(Command::NavigateBack);
        assert!(!model.rack_layer_view());

        // Navigation stack: Home -> Mixer -> Utility -> BACK -> Mixer -> BACK -> Home.
        model.dispatch(Command::SetScreen(ScreenId::Mixer));
        model.dispatch(Command::SetScreen(ScreenId::Utility));
        assert_eq!(model.active_screen(), ScreenId::Utility);
        assert_eq!(model.previous_screen(), ScreenId::Mixer);

        model.dispatch(Command::NavigateBack);
        assert_eq!(model.active_screen(), ScreenId::Mixer);
        model.dispatch(Command::NavigateBack);
        assert_eq!(model.active_screen(), ScreenId::Home);
    }

    #[test]
    fn fx_picker_assigns_exact_target_slot_never_overwriting_slot_0_and_supports_swap_undo() {
        let mut model = AppModel::new();
        let r2 = RackId::from_const(2);
        let t4 = TrackId::from_const(4);

        // Populate FX1 first.
        let slot0 = FxSlotTarget::Track {
            rack: r2,
            track: t4,
            slot: 0,
        };
        let slot1 = FxSlotTarget::Track {
            rack: r2,
            track: t4,
            slot: 1,
        };
        let slot2 = FxSlotTarget::Track {
            rack: r2,
            track: t4,
            slot: 2,
        };

        model.dispatch(Command::OpenFxPicker(slot0));
        assert!(model.fx_picker().open);
        assert_eq!(
            model.snapshot().active_modal(),
            Some(ModalSnapshot::FxPicker)
        );
        model.dispatch(Command::AssignFxFromPicker(FxDescriptorId::STOCK_FILTER));
        assert!(!model.fx_picker().open);

        // Assign FX3 via picker -> MUST NOT overwrite FX1 (slot 0) or FX2 (slot 1)!
        model.dispatch(Command::OpenFxPicker(slot2));
        model.dispatch(Command::SetFxPickerTab(FxPickerTab::Stock));
        model.dispatch(Command::SetFxPickerCategory(FxCategoryChip::Reverb));
        model.dispatch(Command::AssignFxFromPicker(FxDescriptorId::STOCK_REVERB));

        let trk = model.track(r2, t4);
        assert_eq!(
            trk.fx_slots[0].descriptor,
            Some(FxDescriptorId::STOCK_FILTER)
        );
        assert_eq!(trk.fx_slots[1].descriptor, None);
        assert_eq!(
            trk.fx_slots[2].descriptor,
            Some(FxDescriptorId::STOCK_REVERB)
        );
        assert_eq!(trk.selected_fx_slot, 2);

        // Assign Rack, SendA, SendB, Master slots independently.
        let rack_fx = FxSlotTarget::Rack { rack: r2, slot: 1 };
        let send_a = FxSlotTarget::SendA { slot: 2 };
        let send_b = FxSlotTarget::SendB { slot: 1 };
        let master = FxSlotTarget::Master { slot: 3 };
        for (tgt, desc) in [
            (rack_fx, FxDescriptorId::STUDIO_COMP),
            (send_a, FxDescriptorId::STOCK_DELAY),
            (send_b, FxDescriptorId::STOCK_CHORUS),
            (master, FxDescriptorId::STUDIO_LIMITER),
        ] {
            model.dispatch(Command::OpenFxPicker(tgt));
            model.dispatch(Command::AssignFxFromPicker(desc));
            assert_eq!(model.fx_slot(tgt).and_then(|s| s.descriptor), Some(desc));
        }

        // Bypass & Undo/Redo on FX3.
        model.dispatch(Command::BypassFxSlot(slot2));
        assert!(model.track(r2, t4).fx_slots[2].bypassed);
        model.dispatch(Command::Undo);
        assert!(!model.track(r2, t4).fx_slots[2].bypassed);

        // Swap FX1 (slot 0) and FX3 (slot 2) + Undo/Redo (WF-07).
        model.dispatch(Command::SwapTrackFxSlots {
            rack: r2,
            track: t4,
            slot_a: 0,
            slot_b: 2,
        });
        assert_eq!(
            model.track(r2, t4).fx_slots[0].descriptor,
            Some(FxDescriptorId::STOCK_REVERB)
        );
        assert_eq!(
            model.track(r2, t4).fx_slots[2].descriptor,
            Some(FxDescriptorId::STOCK_FILTER)
        );
        model.dispatch(Command::Undo);
        assert_eq!(
            model.track(r2, t4).fx_slots[0].descriptor,
            Some(FxDescriptorId::STOCK_FILTER)
        );
        assert_eq!(
            model.track(r2, t4).fx_slots[2].descriptor,
            Some(FxDescriptorId::STOCK_REVERB)
        );

        // Remove FX3 + Undo restores it cleanly.
        model.dispatch(Command::RemoveFxSlot(slot2));
        assert_eq!(model.track(r2, t4).fx_slots[2].descriptor, None);
        model.dispatch(Command::Undo);
        assert_eq!(
            model.track(r2, t4).fx_slots[2].descriptor,
            Some(FxDescriptorId::STOCK_REVERB)
        );

        // slot1 stays untouched throughout.
        assert_eq!(model.fx_slot(slot1).and_then(|s| s.descriptor), None);
    }

    #[test]
    fn focus_selected_fx_slot_tracks_slot_selection_and_picker_targets() {
        let mut model = AppModel::new();
        let r1 = RackId::from_const(1);
        let t3 = TrackId::from_const(3);
        assert_eq!(
            model.focus().selected_fx_slot,
            sp16_core::FxSlotTarget::Track {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                slot: sp16_core::FxSlotId::ZERO,
            }
        );

        model.dispatch(Command::SelectTrackFxSlot {
            rack: r1,
            track: t3,
            slot: 1,
        });
        assert_eq!(
            model.focus().selected_fx_slot,
            FxSlotTarget::Track {
                rack: r1,
                track: t3,
                slot: 1,
            }
            .to_core_target()
        );

        model.dispatch(Command::SelectTrackFxSlot {
            rack: r1,
            track: t3,
            slot: 2,
        });
        assert_eq!(
            model.focus().selected_fx_slot,
            FxSlotTarget::Track {
                rack: r1,
                track: t3,
                slot: 2,
            }
            .to_core_target()
        );

        for target in [
            FxSlotTarget::Track {
                rack: r1,
                track: t3,
                slot: 1,
            },
            FxSlotTarget::Rack { rack: r1, slot: 1 },
            FxSlotTarget::SendA { slot: 2 },
            FxSlotTarget::SendB { slot: 1 },
            FxSlotTarget::Master { slot: 2 },
        ] {
            model.dispatch(Command::OpenFxPicker(target));
            assert_eq!(model.focus().selected_fx_slot, target.to_core_target());
        }
    }

    #[test]
    fn focus_selected_fx_slot_follows_rack_track_and_bundle_load() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t3 = TrackId::from_const(3);

        model.dispatch(Command::SelectTrackFxSlot {
            rack: r0,
            track: t0,
            slot: 2,
        });
        assert_eq!(
            model.focus().selected_fx_slot,
            FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 2,
            }
            .to_core_target()
        );

        model.dispatch(Command::SelectRack(r1));
        assert_eq!(
            model.focus().selected_fx_slot,
            FxSlotTarget::Track {
                rack: r1,
                track: t0,
                slot: 2,
            }
            .to_core_target()
        );

        model.dispatch(Command::SelectTrack(t3));
        assert_eq!(
            model.focus().selected_fx_slot,
            FxSlotTarget::Track {
                rack: r1,
                track: t3,
                slot: 2,
            }
            .to_core_target()
        );

        // Non-track targets stay sticky across rack/track focus changes.
        model.dispatch(Command::OpenFxPicker(FxSlotTarget::Rack {
            rack: r1,
            slot: 1,
        }));
        assert_eq!(
            model.focus().selected_fx_slot,
            FxSlotTarget::Rack { rack: r1, slot: 1 }.to_core_target()
        );
        model.dispatch(Command::SelectRack(r0));
        assert_eq!(
            model.focus().selected_fx_slot,
            FxSlotTarget::Rack { rack: r1, slot: 1 }.to_core_target()
        );

        // Loading a bundle derives selected_fx_slot from the loaded focus + track slot.
        let mut saved = AppModel::new();
        saved.dispatch(Command::SelectTrackFxSlot {
            rack: r1,
            track: t3,
            slot: 2,
        });
        saved.dispatch(Command::SelectRack(r1));
        saved.dispatch(Command::SelectTrack(t3));

        let base_dir =
            std::env::temp_dir().join(format!("sp16_focus_fx_bundle_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base_dir);
        let bundle_dir = base_dir.join("focusfx.sixteen");
        let afs = AtomicFs::new();
        assert!(afs.save_bundle(&saved, &bundle_dir).is_ok());
        let loaded = AtomicFs::load_bundle(&bundle_dir);
        assert!(loaded.is_ok());
        if let Ok(loaded) = loaded {
            assert_eq!(
                loaded.model.focus().selected_fx_slot,
                FxSlotTarget::Track {
                    rack: r1,
                    track: t3,
                    slot: 2,
                }
                .to_core_target()
            );
        }
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn set_rack_active_pattern_undo_restores_queued_pattern() {
        let mut model = AppModel::new();
        let r1 = RackId::from_const(1);
        model.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::Rack));
        model.dispatch(Command::QueuePattern {
            rack: r1,
            pattern: 6,
        });
        assert_eq!(model.rack(r1).queued_pattern, Some(6));

        model.dispatch(Command::SetRackActivePattern {
            rack: r1,
            pattern: 2,
        });
        assert_eq!(model.rack(r1).active_pattern, 2);
        assert_eq!(model.rack(r1).queued_pattern, None);

        model.dispatch(Command::Undo);
        assert_eq!(model.rack(r1).active_pattern, 0);
        assert_eq!(model.rack(r1).queued_pattern, Some(6));

        model.dispatch(Command::Redo);
        assert_eq!(model.rack(r1).active_pattern, 2);
        assert_eq!(model.rack(r1).queued_pattern, None);
    }

    #[test]
    fn sample_browser_live_kit_build_keeps_screen_open_and_supports_undo() {
        let mut model = AppModel::new();
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);
        let r4 = RackId::from_const(4);
        let t2 = TrackId::from_const(2);

        model.dispatch(Command::OpenSampleBrowser {
            rack: r1,
            track: t0,
        });
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
        model.dispatch(Command::SetBrowserEntries(vec![
            BrowserEntry::sample("kit/kick.wav", "kick.wav", 420, 44_100, 2),
            BrowserEntry::sample("kit/snare.wav", "snare.wav", 310, 44_100, 2),
            BrowserEntry::sample("kit/hat.wav", "hat.wav", 150, 44_100, 2),
        ]));

        // Load kick into R02·T01 -> SampleBrowser MUST remain open!
        model.dispatch(Command::BrowserLoadSelected);
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
        assert_eq!(
            model.track(r1, t0).sample_id.as_deref(),
            Some("kit/kick.wav")
        );

        // Tap PAD 2 (SelectBrowserSoundTarget R02·T02) & load snare -> STILL open!
        model.dispatch(Command::SelectBrowserSoundTarget {
            rack: r1,
            track: t1,
        });
        model.dispatch(Command::SetBrowserCursor(1));
        model.dispatch(Command::BrowserLoadSelected);
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
        assert_eq!(
            model.track(r1, t1).sample_id.as_deref(),
            Some("kit/snare.wav")
        );

        // HOLD SCENE + Pad 5 -> switch target Rack live without closing browser.
        model.dispatch(Command::SelectBrowserSoundTarget {
            rack: r4,
            track: t2,
        });
        model.dispatch(Command::SetBrowserCursor(2));
        model.dispatch(Command::BrowserLoadSelected);
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
        assert_eq!(
            model.track(r4, t2).sample_id.as_deref(),
            Some("kit/hat.wav")
        );

        // Undo reverts hat load cleanly.
        model.dispatch(Command::Undo);
        assert_eq!(model.track(r4, t2).sample_id, None);
    }

    #[test]
    fn mixer_polymeter_pattern_launch_scope_and_atomic_arm_mute_latch() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let r2 = RackId::from_const(2);
        let t3 = TrackId::from_const(3);

        // 2-Level Mixer commands + Undo.
        model.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(r1)));
        assert_eq!(model.mixer_level(), MixerLevel::RackTracks(r1));
        model.dispatch(Command::RackSolo {
            rack: r1,
            solo: true,
        });
        model.dispatch(Command::TrackSolo {
            rack: r1,
            track: t3,
            solo: true,
        });
        model.dispatch(Command::TrackVolume {
            rack: r1,
            track: t3,
            volume: 1.5,
        });
        model.dispatch(Command::TrackPan {
            rack: r1,
            track: t3,
            pan: -0.5,
        });
        model.dispatch(Command::TrackOutputRoute {
            rack: r1,
            track: t3,
            route: OutputRoute::Out56,
        });
        assert!(model.rack(r1).solo);
        assert!(model.track(r1, t3).solo);
        assert_eq!(model.track(r1, t3).volume, 1.5);
        assert_eq!(model.track(r1, t3).pan, -0.5);
        assert_eq!(model.track(r1, t3).output_route, OutputRoute::Out56);

        // Polymeter length clamping (1..=64) + Undo.
        model.dispatch(Command::SetTrackPatternLength {
            rack: r1,
            track: t3,
            len: 0,
        });
        assert_eq!(model.track(r1, t3).pattern_length, 1);
        model.dispatch(Command::SetTrackPatternLength {
            rack: r1,
            track: t3,
            len: 99,
        });
        assert_eq!(model.track(r1, t3).pattern_length, 64);
        model.dispatch(Command::Undo);
        assert_eq!(model.track(r1, t3).pattern_length, 1);

        // Pattern Launch Scope: Rack vs All.
        model.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::Rack));
        model.dispatch(Command::QueuePattern {
            rack: r1,
            pattern: 5,
        });
        assert_eq!(model.rack(r1).queued_pattern, Some(5));
        assert_eq!(model.rack(r0).queued_pattern, None);

        model.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::All));
        model.dispatch(Command::QueuePattern {
            rack: r1,
            pattern: 9,
        });
        assert!(model.racks().iter().all(|r| r.queued_pattern == Some(9)));
        model.dispatch(Command::CommitQueuedPatterns);
        assert!(model
            .racks()
            .iter()
            .all(|r| r.active_pattern == 9 && r.queued_pattern.is_none()));

        // Arm Mute Latch (INV-V3-14): staging does NOT alter mutes until commit; cancel discards.
        model.dispatch(Command::ArmMuteEnter);
        assert!(model.arm_mute_latch().is_armed());
        model.dispatch(Command::ArmMuteToggleRack(r0));
        model.dispatch(Command::ArmMuteToggleTrack(r1, t3));
        assert!(!model.rack(r0).mute);
        assert!(!model.track(r1, t3).mute);
        model.dispatch(Command::ArmMuteCancel);
        assert!(!model.arm_mute_latch().is_armed());
        assert!(!model.rack(r0).mute);
        assert!(!model.track(r1, t3).mute);

        // Re-arm, stage R00 + R02 + (R01,T03), commit atomically in 1 Undo group!
        model.dispatch(Command::ArmMuteEnter);
        model.dispatch(Command::ArmMuteToggleRack(r0));
        model.dispatch(Command::ArmMuteToggleRack(r2));
        model.dispatch(Command::ArmMuteToggleTrack(r1, t3));
        model.dispatch(Command::ArmMuteCommit);
        assert!(!model.arm_mute_latch().is_armed());
        assert!(model.rack(r0).mute);
        assert!(model.rack(r2).mute);
        assert!(model.track(r1, t3).mute);

        // Single Undo reverts ALL 3 mutes atomically!
        model.dispatch(Command::Undo);
        assert!(!model.rack(r0).mute);
        assert!(!model.rack(r2).mute);
        assert!(!model.track(r1, t3).mute);
    }

    #[test]
    fn m2_arranger_4x4_rack_mask_and_full_undo_redo() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let r2 = RackId::from_const(2);

        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerAddSection);
        assert_eq!(model.arranger().sections.len(), 3);
        assert_eq!(model.arranger().active_section, 2);

        model.dispatch(Command::ArrangerSelectSection(0));
        assert_eq!(model.arranger().active_section, 0);
        model.dispatch(Command::ArrangerToggleRackMask {
            section: 0,
            rack: r0,
        });
        model.dispatch(Command::ArrangerToggleRackMask {
            section: 1,
            rack: r0,
        });
        model.dispatch(Command::ArrangerToggleRackMask {
            section: 1,
            rack: r1,
        });
        model.dispatch(Command::ArrangerSetSectionBars {
            section: 1,
            bars: 16,
        });
        model.dispatch(Command::ArrangerSetRackPattern {
            section: 1,
            rack: r1,
            pattern: 5,
        });
        model.dispatch(Command::ArrangerSetTempoOverride {
            section: 1,
            tempo_override_x100: Some(13_200),
        });

        assert_eq!(model.arranger().sections[0].rack_mask, 0b0001);
        assert_eq!(model.arranger().sections[1].rack_mask, 0b0011);
        assert_eq!(model.arranger().sections[1].bars, 16);
        assert_eq!(model.arranger().sections[1].rack_patterns[1], 5);
        assert_eq!(
            model.arranger().sections[1].tempo_override_x100,
            Some(13_200)
        );

        // Undo tempo, pattern, bars, rack mask, select, add section!
        model.dispatch(Command::Undo);
        assert_eq!(model.arranger().sections[1].tempo_override_x100, None);
        model.dispatch(Command::Undo);
        assert_eq!(model.arranger().sections[1].rack_patterns[1], 0);
        model.dispatch(Command::Undo);
        assert_eq!(model.arranger().sections[1].bars, DEFAULT_SECTION_BARS);
        model.dispatch(Command::Undo);
        assert_eq!(model.arranger().sections[1].rack_mask, 0b0001);
        model.dispatch(Command::Redo);
        assert_eq!(model.arranger().sections[1].rack_mask, 0b0011);

        // Toggle rack 2 then verify ArrangerAddSection undo shrinks sections cleanly.
        model.dispatch(Command::ArrangerToggleRackMask {
            section: 2,
            rack: r2,
        });
        assert!(model.arranger().sections[2].is_rack_enabled(r2));
        model.dispatch(Command::ArrangerAddSection);
        assert_eq!(model.arranger().sections.len(), 4);
        model.dispatch(Command::Undo);
        assert_eq!(model.arranger().sections.len(), 3);
        model.dispatch(Command::Redo);
        assert_eq!(model.arranger().sections.len(), 4);
    }

    #[test]
    fn m2_wave_edit_record_trim_norm_fade_reverse_slice_scale_and_undo() {
        let mut model = AppModel::new();
        let r1 = RackId::from_const(1);
        let t2 = TrackId::from_const(2);

        model.dispatch(Command::WaveEditLoadBuffer {
            rack: r1,
            track: t2,
            total_frames: 44_100,
        });
        model.dispatch(Command::WaveEditStartRecord);
        assert!(model.wave_edit().recording);
        model.dispatch(Command::WaveEditStopRecord);
        assert!(!model.wave_edit().recording);

        model.dispatch(Command::WaveEditTrim {
            start: 1_000,
            end: 22_050,
        });
        assert_eq!(model.wave_edit().trim_start, 1_000);
        assert_eq!(model.wave_edit().trim_end, 22_050);

        model.dispatch(Command::WaveEditNormalize);
        assert!(model.wave_edit().normalized);

        model.dispatch(Command::WaveEditFade {
            fade_in_frames: 512,
            fade_out_frames: 1_024,
        });
        assert_eq!(model.wave_edit().fade_in_frames, 512);
        assert_eq!(model.wave_edit().fade_out_frames, 1_024);

        model.dispatch(Command::WaveEditReverse);
        assert!(model.wave_edit().reversed);

        model.dispatch(Command::WaveEditAutoSlice(vec![
            12_000, 4_000, 4_000, 99_999, 8_000,
        ]));
        assert_eq!(model.wave_edit().slice_markers, vec![4_000, 8_000, 12_000]);

        model.dispatch(Command::WaveEditScale(150));
        assert_eq!(model.wave_edit().scale_pct, 150);

        // Undo reverses scale -> slice -> reverse -> fade -> normalize -> trim cleanly!
        model.dispatch(Command::Undo);
        assert_eq!(model.wave_edit().scale_pct, DEFAULT_WAVE_SCALE_PCT);
        model.dispatch(Command::Undo);
        assert!(model.wave_edit().slice_markers.is_empty());
        model.dispatch(Command::Undo);
        assert!(!model.wave_edit().reversed);
        model.dispatch(Command::Undo);
        assert_eq!(model.wave_edit().fade_in_frames, 0);
        assert_eq!(model.wave_edit().fade_out_frames, 0);
        model.dispatch(Command::Undo);
        assert!(!model.wave_edit().normalized);
        model.dispatch(Command::Undo);
        assert_eq!(model.wave_edit().trim_start, 0);
        assert_eq!(model.wave_edit().trim_end, 44_100);
    }

    #[test]
    fn m2_prophet6_exclusive_arbitration_and_err11_pin133_locked_zero() {
        let mut model = AppModel::new();
        let r2 = RackId::from_const(2);
        let t4 = TrackId::from_const(4);

        assert!(model.prophet6().pin133_locked_zero);
        assert_eq!(model.prophet6().owner, Prophet6Owner::None);
        assert_eq!(model.prophet6().active_owner_count(), 0);

        model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
        assert_eq!(model.prophet6().owner, Prophet6Owner::Master);
        assert_eq!(model.prophet6().active_owner_count(), 1);

        // Claiming on Track atomically revokes Master (maxActive = 1)!
        model.dispatch(Command::Prophet6Claim(Prophet6Owner::Track(r2, t4)));
        assert_eq!(model.prophet6().owner, Prophet6Owner::Track(r2, t4));
        assert_eq!(model.prophet6().active_owner_count(), 1);
        assert!(model.prophet6().pin133_locked_zero);

        model.dispatch(Command::Prophet6SetParam {
            index: PROPHET6_PARAM_CUTOFF,
            value: 0.35,
        });
        model.dispatch(Command::Prophet6SetParam {
            index: PROPHET6_PARAM_RESONANCE,
            value: f32::NAN,
        });
        assert!((model.prophet6().cutoff - 0.35).abs() < 1e-6);
        assert_eq!(model.prophet6().resonance, DEFAULT_PROPHET6_RESONANCE);
        assert!(model.prophet6().pin133_locked_zero);

        model.dispatch(Command::Prophet6Release);
        assert_eq!(model.prophet6().owner, Prophet6Owner::None);

        // Undo restores Track(r2, t4) owner and previous cutoff cleanly.
        model.dispatch(Command::Undo);
        assert_eq!(model.prophet6().owner, Prophet6Owner::Track(r2, t4));
        model.dispatch(Command::Undo);
        assert_eq!(model.prophet6().cutoff, DEFAULT_PROPHET6_CUTOFF);
        model.dispatch(Command::Undo);
        assert_eq!(model.prophet6().owner, Prophet6Owner::Master);
        assert!(model.prophet6().pin133_locked_zero);
    }

    #[test]
    fn m2_clap_catalog_studio_6_fx_missing_placeholder_and_quarantine() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t1 = TrackId::from_const(1);
        let slot1 = FxSlotTarget::Track {
            rack: r0,
            track: t1,
            slot: 1,
        };

        // [STUDIO] lists the exact 6 M2 Studio FX.
        let studio = model.fx_picker_catalog(FxPickerTab::Studio, FxCategoryChip::All);
        assert_eq!(studio.len(), 6);
        let studio_ids: Vec<FxDescriptorId> = studio.iter().map(|e| e.id).collect();
        assert!(studio_ids.contains(&FxDescriptorId::STUDIO_EQ));
        assert!(studio_ids.contains(&FxDescriptorId::STUDIO_COMP));
        assert!(studio_ids.contains(&FxDescriptorId::STUDIO_DUCKER));
        assert!(studio_ids.contains(&FxDescriptorId::STUDIO_MULTI_DELAY));
        assert!(studio_ids.contains(&FxDescriptorId::STUDIO_MULTI_REVERB));
        assert!(studio_ids.contains(&FxDescriptorId::STUDIO_SATURATOR));

        // Register both a CLAP Instrument and a CLAP Effect -> both appear under [PLUGIN]!
        let synth = ClapPluginDescriptor {
            id: "org.sp16.synth.mono".to_owned(),
            name: "SP16 MONO".to_owned(),
            vendor: "SP16LAB".to_owned(),
            kind: ClapPluginKind::Instrument,
            abi_verified: true,
            remote_controls: [
                "OSC".to_owned(),
                "CUTOFF".to_owned(),
                "RES".to_owned(),
                "ENV".to_owned(),
                "DECAY".to_owned(),
                "VOL".to_owned(),
            ],
        };
        let tape = ClapPluginDescriptor {
            id: "org.sp16.fx.tape".to_owned(),
            name: "TAPE ECHO".to_owned(),
            vendor: "SP16LAB".to_owned(),
            kind: ClapPluginKind::Effect,
            abi_verified: true,
            remote_controls: [
                "TIME".to_owned(),
                "FDBK".to_owned(),
                "WOW".to_owned(),
                "TONE".to_owned(),
                "DRIVE".to_owned(),
                "MIX".to_owned(),
            ],
        };
        model.dispatch(Command::RegisterClapPlugin(synth));
        model.dispatch(Command::RegisterClapPlugin(tape));

        let plugins = model.fx_picker_catalog(FxPickerTab::Plugin, FxCategoryChip::All);
        assert_eq!(plugins.len(), 2);
        assert!(plugins
            .iter()
            .any(|p| p.plugin_kind == Some(ClapPluginKind::Instrument)));
        assert!(plugins
            .iter()
            .any(|p| p.plugin_kind == Some(ClapPluginKind::Effect)));

        // Missing-plugin placeholder preserves opaque_state and auto-bypasses slot!
        let opaque = vec![0xDE, 0xAD, 0xBE, 0xEF, 0x01, 0x02];
        model.dispatch(Command::SetClapSlotOpaqueState {
            target: slot1,
            plugin_id: "org.vendor.absent".to_owned(),
            state: opaque.clone(),
            missing: true,
        });
        let rec = model.clap_slot(slot1);
        assert!(rec.is_some());
        if let Some(r) = rec {
            assert_eq!(r.opaque_state, opaque);
            assert!(r.missing);
            assert!(r.auto_bypassed);
            assert!(!r.quarantined);
        }
        assert!(model.fx_slot(slot1).is_some_and(|s| s.bypassed));

        // Quarantine marks slot quarantined + auto-bypassed + records reason + toast!
        model.dispatch(Command::SetClapSlotQuarantined {
            target: slot1,
            reason: "SIGSEGV in sp16-clap-probe".to_owned(),
        });
        if let Some(r) = model.clap_slot(slot1) {
            assert!(r.quarantined);
            assert!(r.auto_bypassed);
            assert_eq!(r.opaque_state, opaque);
        }
        assert_eq!(
            model.clap_quarantine_reason(slot1),
            Some("SIGSEGV in sp16-clap-probe")
        );
        assert!(model
            .toast()
            .is_some_and(|t| t.contains("CLAP QUARANTINED")));
    }

    #[test]
    fn m2_context_sheet_global_panic_and_stage_lock_protection() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);

        // Populate R0·T0 then Copy -> Paste to R0·T1 -> Clear -> Undo -> DuplicateRack -> ClearPattern -> AssignProphet6!
        model.dispatch(Command::SetTrackSample {
            rack: r0,
            track: t0,
            sample_id: Some("samples/kick.wav".to_owned()),
        });
        model.dispatch(Command::SetTrackPatternLength {
            rack: r0,
            track: t0,
            len: 12,
        });
        model.dispatch(Command::OpenContextSheet);
        assert!(model.context_sheet().open);
        assert_eq!(
            model.snapshot().active_modal(),
            Some(ModalSnapshot::ContextSheet)
        );
        model.dispatch(Command::ExecuteContextAction(ContextAction::CopyTrack));
        assert!(!model.context_sheet().open);
        assert!(model.context_sheet().clipboard_track.is_some());

        model.dispatch(Command::SelectTrack(t1));
        model.dispatch(Command::ExecuteContextAction(ContextAction::PasteTrack));
        assert_eq!(
            model.track(r0, t1).sample_id.as_deref(),
            Some("samples/kick.wav")
        );
        assert_eq!(model.track(r0, t1).pattern_length, 12);

        // Undo PasteTrack restores empty T1!
        model.dispatch(Command::Undo);
        assert_eq!(model.track(r0, t1).sample_id, None);
        model.dispatch(Command::Redo);
        assert_eq!(
            model.track(r0, t1).sample_id.as_deref(),
            Some("samples/kick.wav")
        );

        // ClearTrack + Undo
        model.dispatch(Command::ExecuteContextAction(ContextAction::ClearTrack));
        assert_eq!(model.track(r0, t1).sample_id, None);
        model.dispatch(Command::Undo);
        assert_eq!(
            model.track(r0, t1).sample_id.as_deref(),
            Some("samples/kick.wav")
        );

        // DuplicateRack (R0 -> R1) + Undo
        model.dispatch(Command::ExecuteContextAction(ContextAction::DuplicateRack));
        assert_eq!(
            model.track(r1, t0).sample_id.as_deref(),
            Some("samples/kick.wav")
        );
        model.dispatch(Command::Undo);
        assert_eq!(model.track(r1, t0).sample_id, None);

        // ClearPattern + Undo
        let prev_clear_epoch = model.pattern_clear_epoch();
        model.dispatch(Command::ExecuteContextAction(ContextAction::ClearPattern));
        assert_eq!(model.track(r0, t1).pattern_length, DEFAULT_PATTERN_LENGTH);
        assert_eq!(model.pattern_clear_epoch(), prev_clear_epoch + 1);
        model.dispatch(Command::Undo);
        assert_eq!(model.track(r0, t1).pattern_length, 12);
        assert_eq!(model.pattern_clear_epoch(), prev_clear_epoch);

        // AssignProphet6 + Undo
        model.dispatch(Command::ExecuteContextAction(ContextAction::AssignProphet6));
        assert_eq!(model.prophet6().owner, Prophet6Owner::Track(r0, t1));
        model.dispatch(Command::Undo);
        assert_eq!(model.prophet6().owner, Prophet6Owner::None);

        // GlobalPanic clears armed mute latch, queued patterns, recording, preview, and bumps panic_epoch!
        model.dispatch(Command::TogglePlay);
        model.dispatch(Command::ArrangerSetPlayingSong(true));
        model.dispatch(Command::ArmMuteEnter);
        model.dispatch(Command::ArmMuteToggleRack(r0));
        model.dispatch(Command::QueuePattern {
            rack: r0,
            pattern: 7,
        });
        model.dispatch(Command::WaveEditStartRecord);
        model.dispatch(Command::WaveEditSetResampleArmed(true));
        model.dispatch(Command::SetBrowserPreviewActive(true));
        assert_eq!(model.panic_epoch(), 0);

        model.dispatch(Command::GlobalPanic);
        assert_eq!(model.panic_epoch(), 1);
        assert!(!model.is_playing());
        assert!(!model.arranger().playing_song);
        assert!(!model.arm_mute_latch().is_armed());
        assert!(model.racks().iter().all(|r| r.queued_pattern.is_none()));
        assert!(!model.wave_edit().recording);
        assert!(!model.wave_edit().resample_armed);
        assert!(!model.sample_browser().preview_active);

        // Pro DJ Link, MIDI & stage_lock protection!
        model.dispatch(Command::SetProjectName("LiveStageSet".to_owned()));
        model.dispatch(Command::SetProDjLinkEnabled(true));
        model.dispatch(Command::SetStageLock(true));
        model.dispatch(Command::UpdateProDjLinkTelemetry {
            peer_count: 3,
            master_bpm_x100: 12_800,
            beat_phase: 2,
        });
        model.dispatch(Command::SetMidiClockTx(true));
        assert!(model.pro_dj_link().enabled);
        assert!(model.pro_dj_link().stage_lock);
        assert_eq!(model.pro_dj_link().peer_count, 3);
        assert!(model.midi().clock_tx);

        assert_eq!(
            model.try_dispatch(Command::ResetProject),
            Err(ModelError::StageLockActive)
        );
        assert_eq!(
            model.try_dispatch(Command::LoadProject {
                project_name: "Other".to_owned(),
            }),
            Err(ModelError::StageLockActive)
        );
        assert_eq!(
            model.try_replace_project(AppModel::new()),
            Err(ModelError::StageLockActive)
        );
        assert_eq!(model.project_name(), "LiveStageSet");

        // Disabling stage_lock permits project load cleanly.
        model.dispatch(Command::SetStageLock(false));
        assert_eq!(
            model.try_dispatch(Command::LoadProject {
                project_name: "EncoreSet".to_owned(),
            }),
            Ok(())
        );
        assert_eq!(model.project_name(), "EncoreSet");
    }

    #[test]
    fn m3_launch_mode_storage_lease_prj_report_and_prophet6_cal_commands() {
        let mut model = AppModel::new();
        assert_eq!(model.launch_mode(), LaunchMode::Concurrent);
        assert_eq!(
            model.storage_lease().phase(),
            StorageLeasePhase::LiveMounted
        );
        assert!(model.last_prj_report().is_none());
        assert!(!model.prophet6().calibration.calibrated);

        // SetLaunchMode is undoable/redoable.
        model.dispatch(Command::SetLaunchMode(LaunchMode::Exclusive));
        assert_eq!(model.launch_mode(), LaunchMode::Exclusive);
        model.dispatch(Command::Undo);
        assert_eq!(model.launch_mode(), LaunchMode::Concurrent);
        model.dispatch(Command::Redo);
        assert_eq!(model.launch_mode(), LaunchMode::Exclusive);

        // StorageLease blocked while stage_lock is active.
        model.dispatch(Command::SetStageLock(true));
        assert_eq!(
            model.try_dispatch(Command::StorageLeaseBegin),
            Err(ModelError::StageLockActive)
        );
        assert_eq!(
            model.storage_lease().phase(),
            StorageLeasePhase::LiveMounted
        );

        // Full StorageLease command lifecycle when unlocked.
        model.dispatch(Command::SetStageLock(false));
        assert_eq!(model.try_dispatch(Command::StorageLeaseBegin), Ok(()));
        assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Quiescing);
        model.dispatch(Command::StorageLeaseAdvance);
        assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Synced);
        model.dispatch(Command::StorageLeaseAdvance);
        assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Unmounted);
        model.dispatch(Command::StorageLeaseAdvance);
        assert_eq!(
            model.storage_lease().phase(),
            StorageLeasePhase::UsbExported
        );
        model.dispatch(Command::StorageLeaseReturnLive);
        assert_eq!(
            model.storage_lease().phase(),
            StorageLeasePhase::LiveMounted
        );

        // RecordPrjReport and RecordProphet6Calibration surface in AppSnapshot.
        let report = PrjCompatReport {
            exported_scenes: 16,
            exported_tracks: 256,
            exported_patterns: 16,
            warnings: vec!["FX3 omitted".to_owned()],
        };
        model.dispatch(Command::RecordPrjReport(report.clone()));
        model.dispatch(Command::RecordProphet6Calibration {
            lag_samples: 36,
            signed_corr: -0.9784,
            polarity_ok: true,
        });

        let snap = model.snapshot();
        assert_eq!(snap.launch_mode, LaunchMode::Exclusive);
        assert_eq!(snap.storage_lease.phase(), StorageLeasePhase::LiveMounted);
        assert_eq!(snap.last_prj_report, Some(report));
        assert!(snap.prophet6.calibration.calibrated);
        assert!(snap.prophet6.calibration.inverted_polarity_ok);
        assert_eq!(snap.prophet6.calibration.measured_lag_samples, 36);
        assert!(snap.prophet6.pin133_locked_zero);
    }

    #[test]
    fn euclidean_pattern_length_updates_both_track_and_pattern_fields() {
        let mut model = AppModel::new();
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        model.dispatch(Command::ApplyEuclideanPattern {
            rack: r0,
            track: t0,
            pattern: 0,
            pulses: 5,
            steps: 12,
            rotation: 0,
            velocity: 110,
        });
        assert_eq!(model.track(r0, t0).pattern_length, 12);
        let pat = model.track(r0, t0).pattern_or_default(0);
        assert_eq!(pat.length, 12);
        assert_eq!(pat.active_step_count(), 5);

        model.dispatch(Command::Undo);
        assert_eq!(model.track(r0, t0).pattern_length, DEFAULT_PATTERN_LENGTH);
        model.dispatch(Command::Redo);
        assert_eq!(model.track(r0, t0).pattern_length, 12);
        assert_eq!(model.track(r0, t0).pattern_or_default(0).length, 12);
    }

    #[test]
    fn wave1_undo_coalescing_byte_cap_dirty_checkpoint_and_musician_commands() {
        // 1. UndoLog 1000 ms coalescing + clean/dirty checkpoint + tight byte eviction
        let mut log = UndoLog::with_limits(64, 512);
        assert!(!log.is_dirty());
        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;

        let op1 = ReversibleOp::TrackVolumeBits {
            rack: r0,
            track: t0,
            before: 1.0f32.to_bits(),
            after: 0.8f32.to_bits(),
        };
        let op2 = ReversibleOp::TrackVolumeBits {
            rack: r0,
            track: t0,
            before: 0.8f32.to_bits(),
            after: 0.5f32.to_bits(),
        };
        let op3 = ReversibleOp::TrackVolumeBits {
            rack: r0,
            track: t0,
            before: 0.5f32.to_bits(),
            after: 0.25f32.to_bits(),
        };

        assert_eq!(log.record_coalesced(7, op1, 1_000), Ok(false));
        assert_eq!(log.record_coalesced(7, op2, 1_500), Ok(true)); // within 1000 ms -> coalesced!
        assert_eq!(log.undo_len(), 1);
        assert!(log.is_dirty());

        // After > 1000 ms, starts a second distinct undo group.
        assert_eq!(log.record_coalesced(7, op3, 3_000), Ok(false));
        assert_eq!(log.undo_len(), 2);

        log.mark_saved();
        assert!(!log.is_dirty());
        assert!(log.undo().is_some());
        assert!(log.is_dirty());
        assert!(log.redo().is_some());
        assert!(!log.is_dirty());

        // Byte-cap eviction bounds memory strictly.
        let mut tiny = UndoLog::with_limits(256, 256);
        for i in 0..20u16 {
            let _ = tiny.begin_tx(i);
            let _ = tiny.record(ReversibleOp::BpmX100 {
                before: 12_000 + i,
                after: 12_001 + i,
            });
            let _ = tiny.commit_tx();
        }
        assert!(tiny.estimated_bytes() <= tiny.max_bytes());
        assert!(tiny.undo_len() < 20);

        // 2. AppModel pattern steps, p-locks, Euclidean, ADSR, LFO, ModMatrix, TouchStrip, Scale/Chord, Preset
        let mut model = AppModel::new();
        model.mark_saved();
        assert!(!model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 0);

        model.dispatch(Command::ApplyEuclideanPattern {
            rack: r0,
            track: t0,
            pattern: 0,
            pulses: 5,
            steps: 16,
            rotation: 1,
            velocity: 112,
        });
        assert_eq!(model.dirty_scenes_mask(), 1);
        assert!(model.is_dirty());
        assert_eq!(
            model
                .track(r0, t0)
                .pattern_or_default(0)
                .active_step_count(),
            5
        );

        model.dispatch(Command::SetStepPLock {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 1,
            param_idx: 0,
            value: Some(0.65),
        });
        assert_eq!(
            model.track(r0, t0).pattern_or_default(0).steps[1].p_locks[0],
            Some(0.65)
        );
        model.dispatch(Command::Undo);
        assert_eq!(
            model.track(r0, t0).pattern_or_default(0).steps[1].p_locks[0],
            None
        );

        let mut adsr = AdsrConfig::new();
        adsr.attack_ms = 12.5;
        model.dispatch(Command::SetTrackAdsr {
            rack: r0,
            track: t0,
            adsr,
        });
        assert!((model.track(r0, t0).adsr.attack_ms - 12.5).abs() < 1e-4);

        let preset = FxPreset::new(
            "Acid Filter",
            "Filter",
            FxDescriptorId::STOCK_FILTER,
            [0.2, 0.8, 0.5, 0.5, 0.5, 0.5],
        );
        let fx_target = FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 1,
        };
        model.dispatch(Command::ApplyFxPreset {
            target: fx_target,
            preset,
        });
        assert_eq!(
            model.track(r0, t0).fx_slots[1].descriptor,
            Some(FxDescriptorId::STOCK_FILTER)
        );
    }

    #[test]
    fn global_bus_volume_command_undo_and_cbor_compat() {
        let mut model = AppModel::new();
        assert_eq!(model.send_a_vol(), DEFAULT_BUS_VOL);
        assert_eq!(model.send_b_vol(), DEFAULT_BUS_VOL);
        assert_eq!(model.master_vol(), DEFAULT_BUS_VOL);

        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 64,
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 1,
            volume: 200, // clamped to 127
        });
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 2,
            volume: 85,
        });
        // Out-of-range bus index is a safe no-op.
        model.dispatch(Command::SetGlobalBusVolume {
            bus_idx: 9,
            volume: 10,
        });

        let snap = model.snapshot();
        assert_eq!(snap.send_a_vol, 64);
        assert_eq!(snap.send_b_vol, 127);
        assert_eq!(snap.master_vol, 85);
        assert!((snap.global_buses.send_a_return - 0.64).abs() < 1e-4);
        assert!((snap.global_buses.send_b_return - 1.27).abs() < 1e-4);
        assert!((snap.global_buses.master_volume - 0.85).abs() < 1e-4);

        // Undo/Redo round-trip on Master volume.
        model.dispatch(Command::Undo);
        assert_eq!(model.master_vol(), DEFAULT_BUS_VOL);
        assert!((model.global_buses().master_volume - 1.0).abs() < 1e-4);
        model.dispatch(Command::Redo);
        assert_eq!(model.master_vol(), 85);
        assert!((model.global_buses().master_volume - 0.85).abs() < 1e-4);

        // CBOR v2 round-trip via AtomicFs::save_bundle + AtomicFs::load_bundle.
        let base_dir =
            std::env::temp_dir().join(format!("sp16_global_bus_vol_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base_dir);
        let bundle_dir = base_dir.join("busvol.sixteen");
        let afs = AtomicFs::new();
        let save_res = afs.save_bundle(&model, &bundle_dir);
        assert!(save_res.is_ok());

        let loaded = AtomicFs::load_bundle(&bundle_dir);
        assert!(loaded.is_ok());
        if let Ok(loaded_bundle) = loaded {
            assert_eq!(loaded_bundle.model.send_a_vol(), 64);
            assert_eq!(loaded_bundle.model.send_b_vol(), 127);
            assert_eq!(loaded_bundle.model.master_vol(), 85);
        }
        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn undo_log_eviction_genuinely_drops_heap_payloads_and_bounds_ram() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);

        // Create an initial pattern and take a Weak handle to its Arc<TrackPatternData>.
        model.dispatch(Command::ToggleStep {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 0,
        });
        let first_arc = model.track(r0, t0).patterns[0].as_ref().map(Arc::clone);
        assert!(first_arc.is_some());
        let weak_first = first_arc.as_ref().map(Arc::downgrade);
        drop(first_arc);

        // Push > MAX_UNDO_GROUPS pattern mutations so the first UndoGroup is evicted!
        for i in 0..(MAX_UNDO_GROUPS + 32) {
            model.dispatch(Command::ToggleStep {
                rack: r0,
                track: t0,
                pattern: 0,
                step: (i % 64) as u8,
            });
        }
        assert_eq!(model.undo_log().undo_len(), MAX_UNDO_GROUPS);
        assert!(model.undo_log().estimated_bytes() <= MAX_UNDO_BYTES);

        // Because the unbounded append-only `pattern_undo_pool` is GONE, evicting the oldest
        // UndoGroup dropped every strong reference to the first pattern snapshot!
        assert!(
            weak_first.and_then(|w| w.upgrade()).is_none(),
            "evicted UndoGroup must release Arc<TrackPatternData> with zero pool leak"
        );
    }

    #[test]
    fn missing_dirty_scenes_mask_mutations_mark_affected_scenes() {
        let mut model = AppModel::new();
        let r3 = RackId::from_const(3);
        let r5 = RackId::from_const(5);
        let t2 = TrackId::from_const(2);

        // 1. OpenFxPicker on Track mutates selected_fx_slot -> marks rack bit.
        model.mark_saved();
        assert_eq!(model.dirty_scenes_mask(), 0);
        model.dispatch(Command::OpenFxPicker(FxSlotTarget::Track {
            rack: r3,
            track: t2,
            slot: 1,
        }));
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 3);

        // 2. SelectTrackFxSlot mutates selected_fx_slot -> marks rack bit.
        model.mark_saved();
        model.dispatch(Command::SelectTrackFxSlot {
            rack: r5,
            track: t2,
            slot: 2,
        });
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);

        // 3. QueuePattern (Rack scope) marks only target rack; All scope marks all 16.
        model.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::Rack));
        model.mark_saved();
        model.dispatch(Command::QueuePattern {
            rack: r3,
            pattern: 4,
        });
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 3);

        // 4. CommitQueuedPatterns marks the rack whose active_pattern changed.
        model.mark_saved();
        model.dispatch(Command::CommitQueuedPatterns);
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 3);
        assert_eq!(model.rack(r3).active_pattern, 4);

        // 5. GlobalPanic clearing queued_pattern marks affected rack bit.
        model.dispatch(Command::QueuePattern {
            rack: r5,
            pattern: 7,
        });
        model.mark_saved();
        model.dispatch(Command::GlobalPanic);
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);
        assert_eq!(model.rack(r5).queued_pattern, None);

        // 6. QueuePattern under All scope marks all 16 scenes.
        model.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::All));
        model.mark_saved();
        model.dispatch(Command::QueuePattern {
            rack: r3,
            pattern: 2,
        });
        assert_eq!(model.dirty_scenes_mask(), u16::MAX);
    }

    #[test]
    fn r1a_stretch_sidechain_sampler_quality_fx_modes_and_preset_commands_undo_redo() {
        let mut model = AppModel::new();
        let r1 = RackId::from_const(1);
        let t4 = TrackId::from_const(4);
        let target = FxSlotTarget::Track {
            rack: r1,
            track: t4,
            slot: 0,
        };

        // Stretch ratio + source BPM (clamped) + undo/redo
        model.dispatch(Command::SetTrackStretchRatio {
            rack: r1,
            track: t4,
            ratio: 1.5,
            source_bpm_x100: Some(12_800),
        });
        assert!((model.track(r1, t4).stretch_ratio - 1.5).abs() < 1e-6);
        assert_eq!(model.track(r1, t4).source_bpm_x100, 12_800);
        model.dispatch(Command::Undo);
        assert!((model.track(r1, t4).stretch_ratio - DEFAULT_STRETCH_RATIO).abs() < 1e-6);
        assert_eq!(model.track(r1, t4).source_bpm_x100, DEFAULT_SOURCE_BPM_X100);
        model.dispatch(Command::Redo);
        assert!((model.track(r1, t4).stretch_ratio - 1.5).abs() < 1e-6);

        // Sidechain source + undo/redo
        model.dispatch(Command::SetTrackSidechainSource {
            rack: r1,
            track: t4,
            source: Some((0, 0)),
        });
        assert_eq!(model.track(r1, t4).sidechain_source, Some((0, 0)));
        model.dispatch(Command::Undo);
        assert_eq!(model.track(r1, t4).sidechain_source, None);
        model.dispatch(Command::Redo);
        assert_eq!(model.track(r1, t4).sidechain_source, Some((0, 0)));

        // Sampler quality (Sinc16) + undo/redo
        model.dispatch(Command::SetTrackSamplerQuality {
            rack: r1,
            track: t4,
            sinc16: true,
        });
        assert!(model.track(r1, t4).sampler_sinc16);
        model.dispatch(Command::Undo);
        assert!(!model.track(r1, t4).sampler_sinc16);
        model.dispatch(Command::Redo);
        assert!(model.track(r1, t4).sampler_sinc16);

        // FX tempo_sync & tape_mode + undo/redo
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
        assert!(model
            .fx_slot(target)
            .is_some_and(|s| s.tempo_sync && s.tape_mode));
        model.dispatch(Command::Undo);
        assert!(model
            .fx_slot(target)
            .is_some_and(|s| s.tempo_sync && !s.tape_mode));
        model.dispatch(Command::Undo);
        assert!(model
            .fx_slot(target)
            .is_some_and(|s| !s.tempo_sync && !s.tape_mode));

        // ApplyLoadedFxPreset with real CLAP opaque state + undo/redo restores both slot and clap_slots!
        let preset = FxPreset::new(
            "Acid Lead",
            "CLAP",
            FxDescriptorId::new(0x1000_0042),
            [0.2, 0.4, 0.6, 0.8, 0.9, 0.3],
        )
        .with_clap_state("org.sp16.acid", vec![0xCA, 0xFE, 0xBA, 0xBE]);
        model.dispatch(Command::ApplyLoadedFxPreset { target, preset });
        assert_eq!(
            model.clap_slot(target).map(|c| c.opaque_state.as_slice()),
            Some(&[0xCA, 0xFE, 0xBA, 0xBE][..])
        );
        assert!(model
            .fx_slot(target)
            .is_some_and(|s| (s.params[3] - 0.8).abs() < 1e-5));
        model.dispatch(Command::Undo);
        assert!(model.clap_slot(target).is_none());
        assert_eq!(
            model.fx_slot(target).and_then(|s| s.descriptor),
            Some(FxDescriptorId::STOCK_DELAY)
        );
        model.dispatch(Command::Redo);
        assert_eq!(
            model.clap_slot(target).map(|c| c.plugin_id.as_str()),
            Some("org.sp16.acid")
        );
    }

    #[test]
    fn undo_log_clear_redo_restores_estimated_bytes() {
        let mut log = UndoLog::new();
        assert!(log.begin_tx(1).is_ok());
        assert!(log
            .record(ReversibleOp::BpmX100 {
                before: 12_000,
                after: 12_001,
            })
            .is_ok());
        assert!(log.commit_tx().is_ok());
        let past_only_after_first = log.estimated_bytes();

        assert!(log.begin_tx(2).is_ok());
        assert!(log
            .record(ReversibleOp::BpmX100 {
                before: 12_001,
                after: 12_002,
            })
            .is_ok());
        assert!(log.commit_tx().is_ok());

        assert!(log.undo().is_some());
        assert_eq!(log.redo_len(), 1);
        log.clear_redo();
        assert_eq!(log.redo_len(), 0);
        assert_eq!(log.estimated_bytes(), past_only_after_first);
    }

    #[test]
    fn undo_log_mark_clean_at_clears_dirty_when_past_nonempty() {
        let mut log = UndoLog::new();
        assert!(log.begin_tx(1).is_ok());
        assert!(log
            .record(ReversibleOp::BpmX100 {
                before: 12_000,
                after: 12_001,
            })
            .is_ok());
        assert!(log.commit_tx().is_ok());
        assert!(log.is_dirty());

        let sid = log.state_id();
        log.mark_clean_at(sid);
        assert!(!log.is_dirty());

        // stale state id keeps dirty
        assert!(log.begin_tx(2).is_ok());
        assert!(log
            .record(ReversibleOp::BpmX100 {
                before: 12_001,
                after: 12_002,
            })
            .is_ok());
        assert!(log.commit_tx().is_ok());
        assert!(log.is_dirty());
        log.mark_clean_at(sid.wrapping_add(1));
        assert!(log.is_dirty());

        // empty past + mark_clean_at(0) stays clean
        let mut empty_log = UndoLog::new();
        assert!(!empty_log.is_dirty());
        empty_log.mark_clean_at(0);
        assert!(!empty_log.is_dirty());
    }

    #[test]
    fn undo_log_state_id_race_guard_covers_record_commit_undo_redo_and_coalesce() {
        let mut log = UndoLog::new();
        let sid0 = log.state_id();
        assert!(log.begin_tx(1).is_ok());
        assert_eq!(log.state_id(), sid0);
        assert!(log
            .record(ReversibleOp::BpmX100 {
                before: 12_000,
                after: 12_001,
            })
            .is_ok());
        let sid_record = log.state_id();
        assert_eq!(sid_record, sid0.wrapping_add(1));
        assert!(log.commit_tx().is_ok());
        let sid_commit = log.state_id();
        assert_eq!(sid_commit, sid_record.wrapping_add(1));

        // Empty commit does not mutate project state and must not bump state_id.
        assert!(log.begin_tx(2).is_ok());
        assert_eq!(log.commit_tx(), Ok(None));
        assert_eq!(log.state_id(), sid_commit);

        // Saved state captured after tx1 is clean; an edit after capture keeps dirty.
        log.mark_clean_at(sid_commit);
        assert!(!log.is_dirty());
        assert!(log.begin_tx(3).is_ok());
        assert!(log
            .record(ReversibleOp::BpmX100 {
                before: 12_001,
                after: 12_002,
            })
            .is_ok());
        assert!(log.commit_tx().is_ok());
        let sid_tx3 = log.state_id();
        assert_ne!(sid_tx3, sid_commit);
        log.mark_clean_at(sid_commit);
        assert!(log.is_dirty());

        // Undo bumps state_id; a stale save completion must not clear dirty.
        log.mark_clean_at(sid_tx3);
        assert!(!log.is_dirty());
        assert!(log.undo().is_some());
        let sid_undo = log.state_id();
        assert_eq!(sid_undo, sid_tx3.wrapping_add(1));
        assert!(log.is_dirty());
        log.mark_clean_at(sid_tx3);
        assert!(log.is_dirty());

        // Redo bumps state_id; a stale save completion from the undone state keeps dirty.
        log.mark_clean_at(sid_undo);
        assert!(!log.is_dirty());
        assert!(log.redo().is_some());
        let sid_redo = log.state_id();
        assert_eq!(sid_redo, sid_undo.wrapping_add(1));
        assert!(log.is_dirty());
        log.mark_clean_at(sid_undo);
        assert!(log.is_dirty());

        // touch() continues to bump state_id.
        log.touch();
        assert_eq!(log.state_id(), sid_redo.wrapping_add(1));

        // Coalesced edits bump state_id on both coalesce and new-group paths.
        let mut clog = UndoLog::new();
        let op1 = ReversibleOp::BpmX100 {
            before: 12_000,
            after: 12_001,
        };
        let op2 = ReversibleOp::BpmX100 {
            before: 12_001,
            after: 12_002,
        };
        let op3 = ReversibleOp::BpmX100 {
            before: 12_002,
            after: 12_003,
        };
        assert_eq!(clog.record_coalesced(7, op1, 1_000), Ok(false));
        let c1 = clog.state_id();
        assert_ne!(c1, 0);
        assert_eq!(clog.record_coalesced(7, op2, 1_500), Ok(true));
        let c2 = clog.state_id();
        assert_eq!(c2, c1.wrapping_add(1));
        assert_eq!(clog.record_coalesced(7, op3, 3_000), Ok(false));
        let c3 = clog.state_id();
        assert_ne!(c3, c2);
        let saved_c3 = clog.state_id();
        clog.mark_clean_at(saved_c3);
        assert!(!clog.is_dirty());
        assert_eq!(clog.record_coalesced(7, op1, 4_500), Ok(false));
        assert_ne!(clog.state_id(), saved_c3);
        clog.mark_clean_at(saved_c3);
        assert!(clog.is_dirty());

        // Active-tx coalesced record path and rollback bump state_id.
        let mut rlog = UndoLog::new();
        assert!(rlog.begin_tx(9).is_ok());
        let before_record = rlog.state_id();
        assert_eq!(rlog.record_coalesced(9, op1, 10), Ok(false));
        assert_eq!(rlog.state_id(), before_record.wrapping_add(1));
        let before_rollback = rlog.state_id();
        assert!(rlog.rollback_tx_entries().is_ok());
        assert_eq!(rlog.state_id(), before_rollback.wrapping_add(1));
        assert!(rlog.begin_tx(10).is_ok());
        let before_empty_rollback = rlog.state_id();
        assert!(rlog.rollback_tx_entries().is_ok());
        assert_eq!(rlog.state_id(), before_empty_rollback);
    }

    #[test]
    fn undo_log_seal_blocks_coalescing_until_commit_resets_seal() {
        let mut log = UndoLog::new();
        let op1 = ReversibleOp::BpmX100 {
            before: 12_000,
            after: 12_100,
        };
        let op2 = ReversibleOp::BpmX100 {
            before: 12_100,
            after: 12_200,
        };
        let op3 = ReversibleOp::BpmX100 {
            before: 12_200,
            after: 12_300,
        };
        assert_eq!(log.record_coalesced(5, op1, 1_000), Ok(false));
        log.seal();
        assert_eq!(log.record_coalesced(5, op2, 1_200), Ok(false));
        assert_eq!(log.undo_len(), 2);
        assert_eq!(log.record_coalesced(5, op3, 1_300), Ok(true));
        assert_eq!(log.undo_len(), 2);
    }

    #[test]
    fn undo_log_touch_marks_dirty_and_blocks_coalescing() {
        let mut log = UndoLog::new();
        let op1 = ReversibleOp::BpmX100 {
            before: 12_000,
            after: 12_100,
        };
        let op2 = ReversibleOp::BpmX100 {
            before: 12_100,
            after: 12_200,
        };
        assert_eq!(log.record_coalesced(6, op1, 1_000), Ok(false));
        log.mark_saved();
        assert!(!log.is_dirty());
        let saved_sid = log.state_id();
        log.touch();
        assert_eq!(log.state_id(), saved_sid.wrapping_add(1));
        assert!(log.is_dirty());
        log.mark_clean_at(saved_sid);
        assert!(log.is_dirty());
        assert_eq!(log.record_coalesced(6, op2, 1_100), Ok(false));
        assert_eq!(log.undo_len(), 2);
    }

    #[test]
    fn undo_log_touch_invalidates_redo_stack() {
        let mut log = UndoLog::new();
        let op = ReversibleOp::BpmX100 {
            before: 12_000,
            after: 12_100,
        };
        assert_eq!(log.record_coalesced(5, op, 1_000), Ok(false));
        assert!(log.undo().is_some());
        assert_eq!(log.redo_len(), 1);
        log.touch();
        assert_eq!(log.redo_len(), 0);
        assert!(log.redo().is_none());
    }

    #[test]
    fn undo_log_undo_seals_exposed_group_against_coalescing() {
        let mut log = UndoLog::new();
        let op1 = ReversibleOp::BpmX100 {
            before: 12_000,
            after: 12_001,
        };
        let op2 = ReversibleOp::BpmX100 {
            before: 12_001,
            after: 12_002,
        };
        let op3 = ReversibleOp::BpmX100 {
            before: 12_002,
            after: 12_003,
        };
        let op4 = ReversibleOp::BpmX100 {
            before: 12_003,
            after: 12_004,
        };
        assert_eq!(log.record_coalesced(7, op1, 1_000), Ok(false));
        assert_eq!(log.record_coalesced(7, op2, 1_500), Ok(true));
        assert_eq!(log.undo_len(), 1);
        assert_eq!(log.record_coalesced(7, op3, 3_000), Ok(false));
        assert_eq!(log.undo_len(), 2);
        assert!(log.undo().is_some());
        assert_eq!(log.undo_len(), 1);
        assert_eq!(log.record_coalesced(7, op4, 2_000), Ok(false));
        assert_eq!(log.undo_len(), 2);
    }

    #[test]
    fn rack_and_track_mut_bump_revision_and_mark_scene_dirty() {
        let mut model = AppModel::new();
        model.mark_saved();
        assert_eq!(model.dirty_scenes_mask(), 0);
        let r5 = RackId::from_const(5);
        let r9 = RackId::from_const(9);
        let t3 = TrackId::from_const(3);

        let rev0 = model.snapshot().revision;
        {
            let rack = model.rack_mut(r5);
            rack.name = "R05-MUT".to_owned();
        }
        assert_eq!(model.rack(r5).name, "R05-MUT");
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);
        assert_eq!(model.snapshot().revision, rev0.wrapping_add(1));

        let rev1 = model.snapshot().revision;
        {
            let track = model.track_mut(r9, t3);
            track.name = "T03-MUT".to_owned();
        }
        assert_eq!(model.track(r9, t3).name, "T03-MUT");
        assert_eq!(model.dirty_scenes_mask(), (1u16 << 5) | (1u16 << 9));
        assert_eq!(model.snapshot().revision, rev1.wrapping_add(1));
        assert!(model.is_dirty());
    }

    #[test]
    fn mark_saved_at_race_guard_keeps_dirty_when_newer_edit_occurred() {
        let mut model = AppModel::new();
        model.dispatch(Command::ToggleStep {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            step: 0,
        });
        let saved_state_id = model.undo_log().state_id();
        model.mark_saved_at(saved_state_id);
        assert!(!model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 0);

        model.dispatch(Command::ToggleStep {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            step: 1,
        });
        let dirty_mask = model.dirty_scenes_mask();
        assert!(dirty_mask != 0);
        model.mark_saved_at(saved_state_id);
        assert!(model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), dirty_mask);
    }

    #[test]
    fn undo_pattern_byte_accounting_includes_step_locks_heap_capacity() {
        use sp16_core::LockSlot;
        use sp16_seq::LockChange;

        let mut with_locks = TrackPatternData::new();
        for step in 0..16u8 {
            with_locks.set_step_lock(ModelStepLock {
                step,
                slot: LockSlot::TrackVolume,
                value: 0.5,
                change: LockChange::Hold,
            });
        }
        let lock_heap = with_locks
            .step_locks
            .capacity()
            .saturating_mul(core::mem::size_of::<ModelStepLock>());
        assert!(lock_heap > 0);

        let empty_pattern = Arc::new(TrackPatternData::new());
        let locked_pattern = Arc::new(with_locks);
        let base_replace = UndoEntry::PatternReplace {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            before: Some(Arc::clone(&empty_pattern)),
            after: None,
        };
        let locked_replace = UndoEntry::PatternReplace {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            before: Some(Arc::clone(&locked_pattern)),
            after: None,
        };
        assert_eq!(
            locked_replace.estimated_bytes(),
            base_replace.estimated_bytes().saturating_add(lock_heap)
        );

        let base_clear = UndoEntry::ClearPattern {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            before_pattern: Some(empty_pattern),
            after_pattern: None,
            before_len: 16,
            after_len: 16,
            before_queued: None,
            after_queued: None,
            before_epoch: 0,
            after_epoch: 0,
        };
        let locked_clear = UndoEntry::ClearPattern {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            before_pattern: Some(Arc::clone(&locked_pattern)),
            after_pattern: None,
            before_len: 16,
            after_len: 16,
            before_queued: None,
            after_queued: None,
            before_epoch: 0,
            after_epoch: 0,
        };
        assert_eq!(
            locked_clear.estimated_bytes(),
            base_clear.estimated_bytes().saturating_add(lock_heap)
        );

        let mut trk_empty = TrackModel::new(0);
        trk_empty.patterns[0] = Some(Arc::new(TrackPatternData::new()));
        let mut trk_locks = TrackModel::new(0);
        trk_locks.patterns[0] = Some(locked_pattern);
        assert_eq!(
            estimate_track_bytes(&trk_locks),
            estimate_track_bytes(&trk_empty).saturating_add(lock_heap)
        );
    }

    #[test]
    fn non_undoable_persisted_mutations_advance_state_id_and_persisted_revision() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let r5 = RackId::from_const(5);
        model.mark_saved();
        assert!(!model.is_dirty());

        let saved_state_id = model.undo_log().state_id();
        let saved_persisted = model.persisted_revision();
        model.dispatch(Command::SelectTrackFxSlot {
            rack: r5,
            track: t0,
            slot: 2,
        });
        assert!(model.persisted_revision() > saved_persisted);
        assert_ne!(model.undo_log().state_id(), saved_state_id);
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);
        model.mark_saved_at(saved_state_id);
        model.mark_saved_if_unchanged(saved_state_id, saved_persisted);
        assert!(model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);

        model.mark_saved();
        assert!(!model.is_dirty());
        let saved_state_id2 = model.undo_log().state_id();
        let saved_persisted2 = model.persisted_revision();
        let target = FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        };
        model.dispatch(Command::SetClapSlotOpaqueState {
            target,
            plugin_id: "org.example.synth".to_owned(),
            state: vec![1, 2, 3],
            missing: false,
        });
        assert!(model.persisted_revision() > saved_persisted2);
        assert_ne!(model.undo_log().state_id(), saved_state_id2);
        model.mark_saved_at(saved_state_id2);
        assert!(model.is_dirty());

        model.mark_saved();
        assert!(!model.is_dirty());
    }

    #[test]
    fn undo_log_commit_tx_drops_single_oversized_group() {
        let mut log = UndoLog::with_limits(8, 256);
        assert!(log.begin_tx(1).is_ok());
        for idx in 0..64u16 {
            assert!(log
                .record(ReversibleOp::BpmX100 {
                    before: 12_000 + idx,
                    after: 12_001 + idx,
                })
                .is_ok());
        }
        assert_eq!(log.commit_tx(), Ok(None));
        assert_eq!(log.undo_len(), 0);
        assert_eq!(log.estimated_bytes(), 0);
        assert!(log.estimated_bytes() <= log.max_bytes());

        assert!(log.begin_tx(2).is_ok());
        assert!(log
            .record(ReversibleOp::BpmX100 {
                before: 12_000,
                after: 12_001,
            })
            .is_ok());
        assert!(matches!(log.commit_tx(), Ok(Some(_))));
        assert_eq!(log.undo_len(), 1);
        assert!(log.estimated_bytes() <= log.max_bytes());
    }

    #[test]
    fn mark_saved_if_unchanged_clears_dirty_only_when_state_and_revision_match() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        model.mark_saved();
        assert!(!model.is_dirty());

        model.dispatch(Command::ToggleStep {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 2,
        });
        assert!(model.is_dirty());
        assert_ne!(model.dirty_scenes_mask(), 0);
        let saved_sid = model.undo_log().state_id();
        let saved_rev = model.persisted_revision();

        // Same state id but stale persisted revision must keep scene dirtiness.
        model.mark_saved_if_unchanged(saved_sid, saved_rev.wrapping_add(1));
        assert!(model.is_dirty());
        assert_ne!(model.dirty_scenes_mask(), 0);

        // Matching both state id and persisted revision clears every dirty flag.
        model.mark_saved_if_unchanged(saved_sid, saved_rev);
        assert!(!model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 0);

        // A new edit advances both; stale state id alone must not clear dirty.
        model.dispatch(Command::ToggleStep {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 3,
        });
        let stale_sid = saved_sid;
        let current_sid = model.undo_log().state_id();
        let current_rev = model.persisted_revision();
        model.mark_saved_if_unchanged(stale_sid, current_rev);
        assert!(model.is_dirty());
        assert_ne!(model.dirty_scenes_mask(), 0);

        // Then matching the current pair clears again.
        model.mark_saved_if_unchanged(current_sid, current_rev);
        assert!(!model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 0);
    }

    #[test]
    fn non_undoable_edits_require_exact_persisted_revision_before_mark_saved() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let r5 = RackId::from_const(5);
        model.mark_saved();
        assert!(!model.is_dirty());

        let saved_sid = model.undo_log().state_id();
        let saved_rev = model.persisted_revision();
        model.dispatch(Command::SelectTrackFxSlot {
            rack: r5,
            track: t0,
            slot: 2,
        });
        let sid_after_fx = model.undo_log().state_id();
        let rev_after_fx = model.persisted_revision();
        assert_eq!(rev_after_fx, saved_rev.wrapping_add(1));
        assert_eq!(sid_after_fx, saved_sid.wrapping_add(1));
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);
        assert!(model.is_dirty());

        // State matches but revision is stale => keep dirty.
        model.mark_saved_if_unchanged(sid_after_fx, saved_rev);
        assert!(model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);
        // Stale state id + stale revision => keep dirty.
        model.mark_saved_if_unchanged(saved_sid, saved_rev);
        assert!(model.is_dirty());
        // Exact pair clears dirty.
        model.mark_saved_if_unchanged(sid_after_fx, rev_after_fx);
        assert!(!model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 0);

        // Re-selecting the already selected slot is a persisted no-op.
        let sid_noop = model.undo_log().state_id();
        let rev_noop = model.persisted_revision();
        model.dispatch(Command::SelectTrackFxSlot {
            rack: r5,
            track: t0,
            slot: 2,
        });
        assert_eq!(model.undo_log().state_id(), sid_noop);
        assert_eq!(model.persisted_revision(), rev_noop);
        assert!(!model.is_dirty());

        // CLAP opaque-state persistence advances revision/state and keeps dirty
        // until a save captured the exact revision succeeds.
        model.mark_saved();
        let saved_sid2 = model.undo_log().state_id();
        let saved_rev2 = model.persisted_revision();
        let target = FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        };
        model.dispatch(Command::SetClapSlotOpaqueState {
            target,
            plugin_id: "org.example.synth".to_owned(),
            state: vec![1, 2, 3, 4],
            missing: false,
        });
        let sid_after_clap = model.undo_log().state_id();
        let rev_after_clap = model.persisted_revision();
        assert_ne!(rev_after_clap, saved_rev2);
        assert_ne!(sid_after_clap, saved_sid2);
        assert!(rev_after_clap > saved_rev2);
        assert!(model.is_dirty());
        model.mark_saved_if_unchanged(saved_sid2, saved_rev2);
        assert!(model.is_dirty());
        model.mark_saved_if_unchanged(saved_sid2, rev_after_clap);
        assert!(model.is_dirty());
        model.mark_saved_if_unchanged(sid_after_clap, saved_rev2);
        assert!(model.is_dirty());
        model.mark_saved_if_unchanged(sid_after_clap, rev_after_clap);
        assert!(!model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 0);
    }

    #[test]
    fn undo_log_bump_state_id_invalidates_clean_checkpoint_and_undo_redo_bump_state() {
        let mut log = UndoLog::new();
        assert!(!log.is_dirty());
        assert_eq!(
            log.record_coalesced(
                1,
                ReversibleOp::BpmX100 {
                    before: 12_000,
                    after: 12_050,
                },
                0,
            ),
            Ok(false)
        );
        let sid_edit = log.state_id();
        log.mark_saved();
        assert!(!log.is_dirty());
        let bytes_saved = log.estimated_bytes();

        log.bump_state_id();
        assert_eq!(log.state_id(), sid_edit.wrapping_add(1));
        assert!(log.is_dirty());
        log.mark_clean_at(sid_edit);
        assert!(log.is_dirty());

        let sid_after_bump = log.state_id();
        log.mark_clean_at(sid_after_bump);
        assert!(!log.is_dirty());

        // Undo/redo each advance state_id by one and restore dirty cleanliness.
        assert!(log.undo().is_some());
        let sid_undone = log.state_id();
        assert_eq!(sid_undone, sid_after_bump.wrapping_add(1));
        assert!(log.is_dirty());
        assert_eq!(log.redo_len(), 1);
        assert!(log.redo().is_some());
        let sid_redone = log.state_id();
        assert_eq!(sid_redone, sid_undone.wrapping_add(1));
        assert!(!log.is_dirty());
        assert_eq!(log.estimated_bytes(), bytes_saved);

        // Empty undo/redo stacks do not bump state_id.
        assert!(log.redo().is_none());
        assert_eq!(log.state_id(), sid_redone);
        assert!(log.undo().is_some());
        let sid_undone_again = log.state_id();
        assert!(log.undo().is_none());
        assert_eq!(log.state_id(), sid_undone_again);
    }

    #[test]
    fn undo_log_oversized_single_group_preserves_prior_history_within_byte_cap() {
        let mut log = UndoLog::with_limits(8, 512);
        assert!(log.begin_tx(1).is_ok());
        assert!(log
            .record(ReversibleOp::BpmX100 {
                before: 12_000,
                after: 12_001,
            })
            .is_ok());
        assert!(matches!(log.commit_tx(), Ok(Some(_))));
        let bytes_after_first = log.estimated_bytes();
        assert!(bytes_after_first > 0);
        assert!(bytes_after_first <= log.max_bytes());
        assert_eq!(log.undo_len(), 1);

        // A single heap-heavy entry exceeding max_bytes is dropped at commit.
        assert!(log.begin_tx(2).is_ok());
        let oversized = UndoEntry::TrackName {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            before: "x".repeat(4096),
            after: "y".repeat(4096),
        };
        assert!(log.record_entry(oversized).is_ok());
        let sid_before_commit = log.state_id();
        assert_eq!(log.commit_tx(), Ok(None));
        assert_eq!(log.state_id(), sid_before_commit);
        assert_eq!(log.undo_len(), 1);
        assert_eq!(log.estimated_bytes(), bytes_after_first);
        assert!(log.estimated_bytes() <= log.max_bytes());

        // Prior history remains usable after the oversized group drop.
        assert!(log.undo().is_some());
        assert_eq!(log.redo_len(), 1);
    }

    #[test]
    fn rack_mut_track_mut_and_scene_dirty_helpers_bump_revision_and_state_id() {
        let mut model = AppModel::new();
        let r5 = RackId::from_const(5);
        let r7 = RackId::from_const(7);
        let t3 = TrackId::from_const(3);
        model.mark_saved();
        assert!(!model.is_dirty());

        let rev0 = model.persisted_revision();
        let sid0 = model.undo_log().state_id();
        {
            let rack = model.rack_mut(r5);
            rack.name = "R05-DIRTY".to_owned();
        }
        assert_eq!(model.persisted_revision(), rev0.wrapping_add(1));
        assert_eq!(model.undo_log().state_id(), sid0.wrapping_add(1));
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);
        assert!(model.is_dirty());
        model.mark_saved_if_unchanged(model.undo_log().state_id(), model.persisted_revision());
        assert!(!model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 0);

        let rev1 = model.persisted_revision();
        let sid1 = model.undo_log().state_id();
        {
            let track = model.track_mut(r5, t3);
            track.name = "T03-DIRTY".to_owned();
        }
        assert_eq!(model.persisted_revision(), rev1.wrapping_add(1));
        assert_eq!(model.undo_log().state_id(), sid1.wrapping_add(1));
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);
        assert!(model.is_dirty());
        model.mark_saved_if_unchanged(model.undo_log().state_id(), model.persisted_revision());
        assert!(!model.is_dirty());

        let rev2 = model.persisted_revision();
        let sid2 = model.undo_log().state_id();
        model.mark_scene_dirty(r7);
        assert_eq!(model.persisted_revision(), rev2.wrapping_add(1));
        assert_eq!(model.undo_log().state_id(), sid2.wrapping_add(1));
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 7);
        model.mark_saved_if_unchanged(model.undo_log().state_id(), model.persisted_revision());
        assert!(!model.is_dirty());

        let rev3 = model.persisted_revision();
        let sid3 = model.undo_log().state_id();
        model.mark_all_scenes_dirty();
        assert_eq!(model.persisted_revision(), rev3.wrapping_add(1));
        assert_eq!(model.undo_log().state_id(), sid3.wrapping_add(1));
        assert_eq!(model.dirty_scenes_mask(), u16::MAX);
        assert!(model.is_dirty());
        model.mark_saved_if_unchanged(model.undo_log().state_id(), model.persisted_revision());
        assert!(!model.is_dirty());
        assert_eq!(model.dirty_scenes_mask(), 0);
    }
}
