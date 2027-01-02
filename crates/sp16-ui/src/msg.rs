//! Pure Elm/TEA messages (`UiMsg`), side-effect descriptors (`UiEffects`),
//! interactive transient UI state (`UiState`), and state transition reducers
//! (`update`, `update_ui`).

use sp16_core::{
    PadMode, RackId, RackLayer, RawTouchSample, ScreenId, SoundTarget, SurfaceAction, TouchPoint,
    TrackId, XyFxMode, XyFxParams, XyFxTarget, RACK_COUNT, TRACK_COUNT,
};
use sp16_model::{
    AlsaBufferFrames, AppModel, AppSnapshot, BrowserSortOrder, BrowserStorageRoot, ChordMode,
    Command, ContextAction, FxCategoryChip, FxDescriptorId, FxPickerTab, FxPreset, FxSlotTarget,
    HeaderTelemetryMode, LaunchMode, LfoDest, LfoMode, LfoShape, MixerLevel, ModSource,
    OutputRoute, PatternLaunchScope, PrjCompatReport, ProjectBrowserAction, Prophet6Owner,
    Prophet6State, RenderBitDepth, RenderMode, RenderTailMode, ScaleType, StepData, StepKind,
    StretchMode, TouchCalState, TouchStripMode, TrackPatternData, TrigCondition, UtilityTab,
    DEFAULT_BUS_VOL, DEFAULT_PATTERN_LENGTH, DEFAULT_SWING_PCT, MAX_PATTERN_INDEX,
    MAX_PATTERN_LENGTH, MAX_SECTION_BARS, MAX_VOLUME, MIN_PATTERN_LENGTH, MIN_SECTION_BARS,
    MIN_VOLUME, MOTION_LANE_COUNT, PROPHET6_PARAM_COUNT, TRACK_FX_SLOT_COUNT,
};

use crate::RectI16;

/// Declarative host side effects returned by pure `update()` / `update_ui()`.
///
/// `sp16-ui` never performs filesystem, hardware, or audio I/O directly; callers
/// (`sp16-app` / `sp16-sim`) inspect `UiEffects` and execute the requested action.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct UiEffects {
    /// Target written to `/run/sp16-next` (`Some("menu")` or `Some("poweroff")`).
    pub write_next_target: Option<&'static str>,
    /// Requests atomic persistence of `PlatformConfig` (`config/sp16live.cbor`).
    pub save_config: bool,
    /// Requests immediate RT audio + MIDI All-Notes-Off panic flush.
    pub request_panic: bool,
    /// Requests Pioneer stock `.prj` import from host storage (`WF-18`).
    pub request_prj_import: bool,
    /// Requests Pioneer stock `.prj` export to host storage (`WF-18`).
    pub request_prj_export: bool,
    /// Requests a real audio ping-correlation measurement through Prophet-6 AFS.
    pub request_prophet6_ping_cal: bool,
    /// Requests host CLAP plugin filesystem discovery + out-of-process ABI probe.
    pub request_clap_rescan: bool,
    /// Requests host offline stem/master WAV render using `model.offline_render()`.
    pub request_offline_render: bool,
    /// Requests atomic `.sixteen` CBOR v2 project bundle save.
    pub request_project_save: bool,
    /// Requests host filesystem scan refresh for `SampleBrowser`.
    pub request_browser_refresh: bool,
    /// Requests host USB mount/device rescan.
    pub request_usb_rescan: bool,
    /// Requests host deletion of the currently selected FX preset file from disk.
    pub request_preset_delete: bool,
    /// Requests host rename of the currently selected FX preset file on disk.
    pub request_preset_rename: bool,
}

/// Focused module along the Track View 6-node horizontal signal chain (`PRD §7.2`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum TrackChainNode {
    #[default]
    Src,
    Adsr,
    Lfo,
    Fx1,
    Fx2,
    Fx3,
}

impl TrackChainNode {
    pub const ALL: [Self; 6] = [
        Self::Src,
        Self::Adsr,
        Self::Lfo,
        Self::Fx1,
        Self::Fx2,
        Self::Fx3,
    ];

    #[inline]
    pub const fn from_focus(layer: RackLayer, selected_fx_slot: u8) -> Self {
        match layer {
            RackLayer::Sample => Self::Src,
            RackLayer::Synth => Self::Adsr,
            RackLayer::Mod => Self::Lfo,
            RackLayer::Fx => match selected_fx_slot {
                0 => Self::Fx1,
                1 => Self::Fx2,
                _ => Self::Fx3,
            },
        }
    }

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Src => 0,
            Self::Adsr => 1,
            Self::Lfo => 2,
            Self::Fx1 => 3,
            Self::Fx2 => 4,
            Self::Fx3 => 5,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Src,
            1 => Self::Adsr,
            2 => Self::Lfo,
            3 => Self::Fx1,
            4 => Self::Fx2,
            _ => Self::Fx3,
        }
    }

    #[inline]
    pub const fn fx_slot(self) -> Option<u8> {
        match self {
            Self::Fx1 => Some(0),
            Self::Fx2 => Some(1),
            Self::Fx3 => Some(2),
            Self::Src | Self::Adsr | Self::Lfo => None,
        }
    }
}

/// Dual-Layer Mixer layout mode (`SPLIT` is the flagship default).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum MixerViewMode {
    /// Simultaneous Top Racks + Bottom Focused Rack Tracks + Full-Height Send A/B/Master.
    #[default]
    Split,
    /// Full-height surgical Racks 1-16 faders.
    Racks,
    /// Full-height surgical Focused Rack Tracks 1-16 faders.
    Tracks,
    /// Prophet-6 AFS (analog filter drive/cutoff/resonance/routing).
    Afs,
    /// Prophet-6 AFS (analog filter drive/cutoff/resonance/routing) (alias).
    AFS,
}

/// BUSES (19) sub-tab selector.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum BusesTab {
    #[default]
    Tracks,
    Racks,
    GlobalBuses,
    Outputs,
}

/// Type aliases for BUSES (19) sub-tab selectors (compatibility).
pub type BusesView = BusesTab;
pub type BusesViewMode = BusesTab;
pub type BusesSubTab = BusesTab;
pub type BusesMode = BusesTab;
pub type BusesScreenTab = BusesTab;

/// Home / Perform sub-layout selector (`DualSplit` matches flagship dual-pane Racks+Tracks).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum HomeViewMode {
    #[default]
    DualSplit,
    Tracks4x4,
    Racks4x4,
    PerfStrip,
}

/// Step Sequencer bottom inspector mode.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum SeqSubmode {
    #[default]
    Steps,
    PLocks,
    Motion,
    Euclid,
}

/// MOD view sub-tab inside Track View MOD layer.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ModSubTab {
    #[default]
    AmpEnvelope,
    Lfo,
    MidiAs1,
    Motion,
    Sequence,
    Browse,
}

/// Track View `MIDI / AS-1` internal sub-tabs.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum MidiAs1SubTab {
    #[default]
    MidiNote,
    Cc1,
    Cc2,
    SetScale,
}

impl MidiAs1SubTab {
    pub const ALL: [Self; 4] = [Self::MidiNote, Self::Cc1, Self::Cc2, Self::SetScale];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::MidiNote => "MIDI NOTE",
            Self::Cc1 => "CC1",
            Self::Cc2 => "CC2",
            Self::SetScale => "SET SCALE",
        }
    }
}

/// Utility -> Storage & Projects subview selector.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum UtilityStorageSubView {
    #[default]
    StorageUsb,
    Projects,
    OfflineRender,
}

/// Utility Hub / 15 subpages (UI-only navigation; preserves model `UtilityTab`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum UtilityPage {
    #[default]
    Hub,
    Audio,
    ChMapInOut,
    Controllers,
    Display,
    Info,
    KeyboardMap,
    Library,
    Midi,
    MidiPorts,
    Pads,
    Playback,
    StripUser,
    Sync,
    System,
    TouchCal,
}

impl UtilityPage {
    pub const ALL_SUBPAGES: [Self; 15] = [
        Self::Audio,
        Self::ChMapInOut,
        Self::Controllers,
        Self::Display,
        Self::Info,
        Self::KeyboardMap,
        Self::Library,
        Self::Midi,
        Self::MidiPorts,
        Self::Pads,
        Self::Playback,
        Self::StripUser,
        Self::Sync,
        Self::System,
        Self::TouchCal,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hub => "UTILITY",
            Self::Audio => "AUDIO",
            Self::ChMapInOut => "CH MAP I/O",
            Self::Controllers => "CONTROLLERS",
            Self::Display => "DISPLAY",
            Self::Info => "INFO",
            Self::KeyboardMap => "KEYBOARD MAP",
            Self::Library => "LIBRARY",
            Self::Midi => "MIDI",
            Self::MidiPorts => "MIDI PORTS",
            Self::Pads => "PADS",
            Self::Playback => "PLAYBACK",
            Self::StripUser => "STRIP USER 1/2",
            Self::Sync => "SYNC",
            Self::System => "SYSTEM",
            Self::TouchCal => "TOUCH CAL",
        }
    }

    #[inline]
    pub const fn from_utility_tab(tab: UtilityTab) -> Self {
        match tab {
            UtilityTab::Audio => Self::Audio,
            UtilityTab::Display => Self::Display,
            UtilityTab::TouchCal => Self::TouchCal,
            UtilityTab::MidiSync => Self::Sync,
            UtilityTab::StorageUsb => Self::System,
            UtilityTab::PluginsClap => Self::Library,
            UtilityTab::SystemPower => Self::System,
        }
    }

    #[inline]
    pub const fn to_utility_tab(self) -> Option<UtilityTab> {
        match self {
            Self::Audio => Some(UtilityTab::Audio),
            Self::Display => Some(UtilityTab::Display),
            Self::TouchCal => Some(UtilityTab::TouchCal),
            Self::Sync => Some(UtilityTab::MidiSync),
            Self::System => Some(UtilityTab::StorageUsb),
            Self::Library => Some(UtilityTab::PluginsClap),
            _ => None,
        }
    }
}

/// Sampling slice mode selector (Set Slice / pop-slice-grid).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum WaveSliceMode {
    #[default]
    Grid,
    Transient,
    Manual,
}

impl WaveSliceMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Grid => "GRID",
            Self::Transient => "TRANSIENT",
            Self::Manual => "MANUAL",
        }
    }
    pub const fn next(self) -> Self {
        match self {
            Self::Grid => Self::Transient,
            Self::Transient => Self::Manual,
            Self::Manual => Self::Grid,
        }
    }
}

/// Target binding for the on-screen `SoftwareKeyboard` modal sheet.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum KeyboardTarget {
    BrowserSearch,
    ProjectSaveAs,
    ProjectNew,
    RenameTrack,
    RenameRack,
    PresetRename,
    PresetSaveAs,
}

/// Quick-tag preset pills displayed inside the floating Rename / Keyboard dialog.
pub const KEYBOARD_QUICK_TAGS: [&str; 8] =
    ["KICK", "SNARE", "CLAP", "HAT", "BASS", "LEAD", "PAD", "FX"];

impl KeyboardTarget {
    #[inline]
    pub const fn title(self) -> &'static str {
        match self {
            Self::BrowserSearch => "SEARCH SAMPLES",
            Self::ProjectSaveAs => "SAVE PROJECT AS",
            Self::ProjectNew => "NEW PROJECT NAME",
            Self::RenameTrack => "RENAME TRACK",
            Self::RenameRack => "RENAME RACK",
            Self::PresetRename => "RENAME PRESET",
            Self::PresetSaveAs => "SAVE PRESET AS",
        }
    }

    #[inline]
    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::BrowserSearch => "Enter sample search filter",
            Self::ProjectSaveAs => "Enter project name",
            Self::ProjectNew => "Enter new project name",
            Self::RenameTrack => "Enter track name",
            Self::RenameRack => "Enter rack name",
            Self::PresetRename => "Enter preset name",
            Self::PresetSaveAs => "Enter new preset name",
        }
    }
}

/// On-screen touch QWERTY keyboard state.
#[derive(Clone, Eq, PartialEq, Debug, Default)]
pub struct SoftwareKeyboardState {
    pub open: bool,
    pub target: Option<KeyboardTarget>,
    pub buffer: String,
    pub uppercase: bool,
    pub symbols: bool,
}

/// Global bus identifier for fader dragging and level adjustments.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum GlobalBusId {
    SendA,
    SendB,
    Master,
}

/// Continuous touch-drag surface identifier (`TouchDown` -> `TouchMove` -> `TouchUp`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum DragKind {
    RackFader(RackId),
    TrackFader { rack: RackId, track: TrackId },
    GlobalBusFader(GlobalBusId),
    WaveStartHandle,
    WaveLoopHandle,
    WaveEndHandle,
    AdsrGraph,
    EqBodeGraph,
    MotionCurveLane { lane: u8, page: u8 },
    TouchStripBar,
    BrowserListScroll,
    XyFxPad,
}

/// Interactive drag-sensitive hit region emitted on `RenderPlan`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct DragTarget {
    pub rect: RectI16,
    pub kind: DragKind,
}

/// Active touch drag gesture tracked inside `UiState`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ActiveDrag {
    pub rect: RectI16,
    pub kind: DragKind,
    pub last_y: u16,
    pub down_y: u16,
}

/// Optional embedded RGBA8 frame pushed from a live CLAP plugin GUI window.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ClapGuiFrame {
    pub target: FxSlotTarget,
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u8>,
}

/// Destructive actions that require an explicit centered confirmation dialog.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ConfirmDialogKind {
    DeleteTrack,
    DeleteRack,
    DeleteProject,
    DiscardSample,
}

impl ConfirmDialogKind {
    pub const ALL: [Self; 4] = [
        Self::DeleteTrack,
        Self::DeleteRack,
        Self::DeleteProject,
        Self::DiscardSample,
    ];

    #[inline]
    pub const fn title(self) -> &'static str {
        match self {
            Self::DeleteTrack => "DELETE TRACK?",
            Self::DeleteRack => "DELETE RACK?",
            Self::DeleteProject => "DELETE PROJECT?",
            Self::DiscardSample => "DISCARD SAMPLE?",
        }
    }

    #[inline]
    pub const fn message(self) -> &'static str {
        match self {
            Self::DeleteTrack => "Clear this track's sound, pattern and sequence data.",
            Self::DeleteRack => "Clear all 16 tracks in this rack and free its state.",
            Self::DeleteProject => "Move the selected project to Trash. This cannot be undone.",
            Self::DiscardSample => "Discard unsaved edits to the current sample recording.",
        }
    }
}

/// Destination scope for the floating Copy Target popup (`COPY TO TRACK` / `COPY TO RACK` / `COPY TO SCENE`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum CopyTargetKind {
    #[default]
    Track,
    Rack,
    Scene,
}

impl CopyTargetKind {
    #[inline]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Track => "COPY TO TRACK",
            Self::Rack => "COPY TO RACK",
            Self::Scene => "COPY TO SCENE",
        }
    }

    #[inline]
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Track => "T",
            Self::Rack => "R",
            Self::Scene => "S",
        }
    }
}

/// State for the floating Copy Target popup.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct CopyTargetPopup {
    pub kind: CopyTargetKind,
    pub include_seq: bool,
    pub all_scenes: bool,
}

impl Default for CopyTargetPopup {
    fn default() -> Self {
        Self::new(CopyTargetKind::default())
    }
}

impl CopyTargetPopup {
    pub const fn new(kind: CopyTargetKind) -> Self {
        Self {
            kind,
            include_seq: true,
            all_scenes: false,
        }
    }
}

/// Compact floating pitch-range picker.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct PitchRangePopup {
    pub open: bool,
    pub semitones: u8,
}

/// Compact floating input-source picker.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct InputSourcesPopup {
    pub open: bool,
    pub selected: u8,
}

/// Compact floating MIDI channel picker.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct MidiChannelsPopup {
    pub open: bool,
    pub in_channel: u8,
    pub out_channel: u8,
}

/// Compact floating ADSR setting popup (attack/release curves + retrigger).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct AdsrSettingPopup {
    pub open: bool,
    pub attack_curve: u8,
    pub release_curve: u8,
    pub retrigger: bool,
}

/// Compact floating LFO setting popup (trigger mode + trigger on + random start).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct LfoSettingPopup {
    pub open: bool,
    pub trigger_mode: u8,
    pub trigger_on: bool,
    pub random_start: bool,
}

/// Compact floating 8-shape LFO picker popup.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct LfoShapePickerPopup {
    pub open: bool,
    pub selected_shape: u8,
}

/// Pure UI-session transient state (zero hardware/IO, deterministic, multi-instance safe).
#[derive(Clone, PartialEq, Debug)]
pub struct UiState {
    pub mixer_mode: MixerViewMode,
    /// Send A tap point (`true` = post-fader `SND A: POST`, `false` = pre-fader).
    pub send_a_post: bool,
    /// Send B tap point (`true` = post-fader `SND B: POST`, `false` = pre-fader).
    pub send_b_post: bool,
    pub buses_tab: BusesTab,
    pub buses_view: BusesTab,
    pub buses_subtab: BusesTab,
    pub buses_mode: BusesTab,
    pub buses_screen_tab: BusesTab,
    pub xy_fx_open: bool,
    pub show_xy_fx: bool,
    pub xy_fx_view: bool,
    pub xy_fx_active: bool,
    pub xy_fx_screen: bool,
    pub xy_fx_advanced: bool,
    pub xy_fx: XyFxParams,
    pub home_mode: HomeViewMode,
    pub seq_submode: SeqSubmode,
    pub mod_subtab: ModSubTab,
    pub midi_as1_subtab: MidiAs1SubTab,
    pub seq_selected_step: u8,
    pub seq_motion_lane: u8,
    pub euclid_pulses: u8,
    pub euclid_steps: u8,
    pub euclid_rotation: u8,
    pub wave_zoom: u8,
    pub wave_overdub: bool,
    pub wave_threshold_db: i8,
    pub wave_quantize_bars: u8,
    pub wave_zero_cross: bool,
    pub wave_slice_count: u8,
    pub wave_slice_mode: WaveSliceMode,
    pub utility_storage_view: UtilityStorageSubView,
    pub utility_page: UtilityPage,
    pub fx_presets_open: bool,
    pub preset_popup_open: bool,
    pub preset_selected_idx: usize,
    pub project_popup_open: bool,
    pub bpm_popup_open: bool,
    pub bpm_quantize_idx: u8,
    pub bpm_rack_launch_idx: u8,
    pub scale_popup_open: bool,
    pub sidechain_popup_open: bool,
    pub sidechain_source_idx: u8,
    pub strip_param_popup_open: bool,
    pub strip_param_idx: u8,
    pub copy_popup: Option<CopyTargetKind>,
    pub copy_target_popup: CopyTargetPopup,
    pub track_type_popup_open: bool,
    pub slice_grid_popup_open: bool,
    pub motion_param_popup_open: bool,
    pub progress_modal: Option<(String, u8)>,
    pub confirm_dialog: Option<ConfirmDialogKind>,
    pub toast_message: Option<String>,
    pub toast_kind: u8,
    pub keyboard: SoftwareKeyboardState,
    pub active_drag: Option<ActiveDrag>,
    pub clap_gui: Option<ClapGuiFrame>,
    pub pitch_range_popup: PitchRangePopup,
    pub input_sources_popup: InputSourcesPopup,
    pub midi_channels_popup: MidiChannelsPopup,
    pub adsr_setting_popup: AdsrSettingPopup,
    pub lfo_setting_popup: LfoSettingPopup,
    pub lfo_shape_popup: LfoShapePickerPopup,
    pub last_screen: Option<ScreenId>,
    pub last_revision: u64,
}

impl Default for UiState {
    fn default() -> Self {
        Self::new()
    }
}

impl UiState {
    pub fn new() -> Self {
        Self {
            mixer_mode: MixerViewMode::Split,
            send_a_post: true,
            send_b_post: true,
            buses_tab: BusesTab::GlobalBuses,
            buses_view: BusesTab::GlobalBuses,
            buses_subtab: BusesTab::GlobalBuses,
            buses_mode: BusesTab::GlobalBuses,
            buses_screen_tab: BusesTab::GlobalBuses,
            xy_fx_open: false,
            show_xy_fx: false,
            xy_fx_view: false,
            xy_fx_active: false,
            xy_fx_screen: false,
            xy_fx_advanced: false,
            xy_fx: XyFxParams::default(),
            home_mode: HomeViewMode::DualSplit,
            seq_submode: SeqSubmode::Steps,
            mod_subtab: ModSubTab::AmpEnvelope,
            midi_as1_subtab: MidiAs1SubTab::default(),
            seq_selected_step: 0,
            seq_motion_lane: 0,
            euclid_pulses: 5,
            euclid_steps: 16,
            euclid_rotation: 0,
            wave_zoom: 1,
            wave_overdub: false,
            wave_threshold_db: -24,
            wave_quantize_bars: 1,
            wave_zero_cross: true,
            wave_slice_count: 8,
            wave_slice_mode: WaveSliceMode::Grid,
            utility_storage_view: UtilityStorageSubView::StorageUsb,
            utility_page: UtilityPage::Hub,
            fx_presets_open: false,
            preset_popup_open: false,
            preset_selected_idx: 0,
            project_popup_open: false,
            bpm_popup_open: false,
            bpm_quantize_idx: 3,
            bpm_rack_launch_idx: 4,
            scale_popup_open: false,
            sidechain_popup_open: false,
            sidechain_source_idx: 0,
            strip_param_popup_open: false,
            strip_param_idx: 0,
            copy_popup: None,
            copy_target_popup: CopyTargetPopup::default(),
            track_type_popup_open: false,
            slice_grid_popup_open: false,
            motion_param_popup_open: false,
            progress_modal: None,
            confirm_dialog: None,
            toast_message: None,
            toast_kind: 0,
            keyboard: SoftwareKeyboardState::default(),
            active_drag: None,
            clap_gui: None,
            pitch_range_popup: PitchRangePopup::default(),
            input_sources_popup: InputSourcesPopup::default(),
            midi_channels_popup: MidiChannelsPopup::default(),
            adsr_setting_popup: AdsrSettingPopup::default(),
            lfo_setting_popup: LfoSettingPopup::default(),
            lfo_shape_popup: LfoShapePickerPopup::default(),
            last_screen: None,
            last_revision: 0,
        }
    }

    /// Derives deterministic default `UiState` from an `AppSnapshot` for stateless `view(&snap)`.
    pub fn from_snapshot(snap: &AppSnapshot) -> Self {
        let mut s = Self::new();
        s.home_mode = if snap.rack_layer_view {
            HomeViewMode::Racks4x4
        } else {
            HomeViewMode::DualSplit
        };
        s.utility_page = UtilityPage::from_utility_tab(snap.utility_tab);
        s.send_a_post = snap.send_a_post;
        s.send_b_post = snap.send_b_post;
        s
    }

    /// Returns `true` when any modal, popup, dialog, or keyboard sheet is open.
    pub fn any_modal_open(&self, snap: &AppSnapshot) -> bool {
        let model_modal = !matches!(
            snap.active_modal(),
            None | Some(sp16_model::ModalSnapshot::Toast(_))
        );
        model_modal
            || self.keyboard.open
            || self.preset_popup_open
            || self.project_popup_open
            || self.bpm_popup_open
            || self.scale_popup_open
            || self.sidechain_popup_open
            || self.strip_param_popup_open
            || self.copy_popup.is_some()
            || self.track_type_popup_open
            || self.slice_grid_popup_open
            || self.motion_param_popup_open
            || self.progress_modal.is_some()
            || self.confirm_dialog.is_some()
            || self.pitch_range_popup.open
            || self.input_sources_popup.open
            || self.midi_channels_popup.open
            || self.adsr_setting_popup.open
            || self.lfo_setting_popup.open
            || self.lfo_shape_popup.open
    }

    pub fn open_pitch_range_popup(&mut self) {
        self.pitch_range_popup.open = true;
    }

    pub fn select_pitch_range(&mut self, semitones: u8) {
        self.pitch_range_popup.semitones = match semitones {
            2 | 5 | 7 | 12 | 24 => semitones,
            _ => self.pitch_range_popup.semitones,
        };
        self.pitch_range_popup.open = false;
    }

    pub fn close_pitch_range_popup(&mut self) {
        self.pitch_range_popup.open = false;
    }

    pub fn open_input_sources_popup(&mut self) {
        self.input_sources_popup.open = true;
    }

    pub fn select_input_source(&mut self, selected: u8) {
        self.input_sources_popup.selected = selected.min(3);
        self.input_sources_popup.open = false;
    }

    pub fn close_input_sources_popup(&mut self) {
        self.input_sources_popup.open = false;
    }

    pub fn open_midi_channels_popup(&mut self) {
        self.midi_channels_popup.open = true;
    }

    pub fn set_midi_in_channel(&mut self, in_channel: u8) {
        self.midi_channels_popup.in_channel = in_channel.min(16);
    }

    pub fn set_midi_out_channel(&mut self, out_channel: u8) {
        self.midi_channels_popup.out_channel = out_channel.clamp(1, 16);
    }

    pub fn close_midi_channels_popup(&mut self) {
        self.midi_channels_popup.open = false;
    }

    pub fn open_adsr_setting_popup(&mut self) {
        self.adsr_setting_popup.open = true;
    }

    pub fn close_adsr_setting_popup(&mut self) {
        self.adsr_setting_popup.open = false;
    }

    pub fn open_lfo_setting_popup(&mut self) {
        self.lfo_setting_popup.open = true;
    }

    pub fn close_lfo_setting_popup(&mut self) {
        self.lfo_setting_popup.open = false;
    }

    pub fn open_lfo_shape_popup(&mut self) {
        self.lfo_shape_popup.open = true;
    }

    pub fn close_lfo_shape_popup(&mut self) {
        self.lfo_shape_popup.open = false;
    }

    pub fn close_extra_popups(&mut self) {
        self.pitch_range_popup.open = false;
        self.input_sources_popup.open = false;
        self.midi_channels_popup.open = false;
        self.adsr_setting_popup.open = false;
        self.lfo_setting_popup.open = false;
        self.lfo_shape_popup.open = false;
    }

    /// Returns `true` when any of the six UI-only floating popups is open.
    pub fn any_extra_popup_open(&self) -> bool {
        self.pitch_range_popup.open
            || self.input_sources_popup.open
            || self.midi_channels_popup.open
            || self.adsr_setting_popup.open
            || self.lfo_setting_popup.open
            || self.lfo_shape_popup.open
    }

    pub fn toggle_copy_include_seq(&mut self) {
        if self.copy_popup.is_some() {
            self.copy_target_popup.include_seq = !self.copy_target_popup.include_seq;
        }
    }

    pub fn toggle_copy_all_scenes(&mut self) {
        if self.copy_popup.is_some() {
            self.copy_target_popup.all_scenes = !self.copy_target_popup.all_scenes;
        }
    }
}

/// Pure Elm/TEA message space covering resistive touch (`Down`/`Move`/`Up`),
/// hardware surface actions, persistent chrome navigation, Split-Screen Mixer,
/// Track View DSP editors, 64-step Sequencer + P-Locks + Motion curves,
/// Sampling & 64-Slice Wave Edit, Hierarchical Browser + SoftwareKeyboard,
/// Touch Strip, Arranger, Project/Render, and Utility calibration.
#[derive(Clone, PartialEq, Debug)]
pub enum UiMsg {
    // --- M0 Core & Platform Messages (preserved 100%) ---
    TouchDown(TouchPoint),
    TouchMove(TouchPoint),
    TouchUp(TouchPoint),
    Surface(SurfaceAction),
    NavScreen(ScreenId),
    SelectMiniRack(RackId),
    TapMatrixCell(u8),
    ToggleRackLayerView,
    SetRackLayerView(bool),
    SetHomeViewMode(HomeViewMode),
    OpenTouchStripScreen,
    TogglePlay,
    SelectTrack(TrackId),
    ToggleTrackMute(TrackId),
    SelectUtilityTab(UtilityTab),
    OpenUtilityTab(UtilityTab),
    SetBacklight(u8),
    SetDimmer(u8),
    SetHeaderTelemetry(HeaderTelemetryMode),
    SetBufferFrames(AlsaBufferFrames),
    SetAnalogLimiter(bool),
    SetMidiPass(bool),
    StartTouchCal,
    TouchCalRawSample(RawTouchSample),
    SaveTouchCal,
    ResetTouchCalDefault,
    AbortTouchCal,
    OpenPowerSheet,
    PowerReturnToBootmenu,
    PowerSafeOff,
    PowerCancel,
    TapKnobCol(u8),
    TurnKnob {
        col: u8,
        delta: i16,
    },
    SetShift(bool),
    NavigateBack,
    ClearToast,
    NoOp,

    // --- M1 Track View & Independent 3-Slot FX (WF-06, WF-07, WF-08, INV-V3-08) ---
    SelectTrackChainNode(TrackChainNode),
    SelectTrackFxSlot(u8),
    SelectorStep(i8),
    SelectorPush,
    OpenFxPicker(FxSlotTarget),
    CloseFxPicker,
    SetFxPickerTab(FxPickerTab),
    SetFxPickerCategory(FxCategoryChip),
    SelectFxPickerIndex(usize),
    ScrollFxPicker(i8),
    AssignFxFromPicker(FxDescriptorId),
    AssignSelectedFxFromPicker,
    BypassFxSlot(FxSlotTarget),
    RemoveFxSlot(FxSlotTarget),
    SwapTrackFxSlots {
        slot_a: u8,
        slot_b: u8,
    },
    ToggleFxPresetsDrawer,
    ApplyFxPresetIndex(usize),
    OpenPresetPopup,
    ClosePresetPopup,
    SelectPresetIndex(usize),
    LoadSelectedPreset,
    SaveSelectedPreset,
    RenameSelectedPreset,
    DeleteSelectedPreset,
    AdjustFxSlotParam {
        target: FxSlotTarget,
        param_idx: u8,
        delta: f32,
    },

    // --- Wave 2A Track SRC / ADSR / LFO / ModMatrix / Scale ---
    CycleTrackStretchMode,
    ToggleTrackReverse,
    ToggleTrackLoop,
    AdjustTrackAdsr {
        field: u8,
        delta: f32,
    },
    CycleLfoShape,
    CycleLfoMode,
    ToggleLfoSync,
    CycleLfoDest,
    AdjustLfoRate(f32),
    AdjustLfoDepth(f32),
    ToggleModSlot(u8),
    CycleModSlotSource(u8),
    CycleModSlotDest(u8),
    AdjustModSlotAmount {
        slot: u8,
        delta: f32,
    },
    ToggleScaleChordEnabled,
    CycleScaleType,
    CycleChordMode,
    AdjustScaleRoot(i8),
    OpenBpmPopup,
    CloseBpmPopup,
    SetBpmX100(u16),
    AdjustBpm(i16),
    TapTempo,
    SetRecordQuantize(u8),
    SetRackLaunchQuantize(u8),
    OpenScalePopup,
    CloseScalePopup,
    SelectScaleType(ScaleType),

    // --- M1/W2A Hierarchical Live Kit-Build SampleBrowser ---
    OpenSampleBrowser,
    SelectBrowserTarget {
        rack: RackId,
        track: TrackId,
    },
    SelectBrowserCursor(usize),
    ScrollBrowser(i8),
    ToggleBrowserPreview,
    BrowserLoadSelected,
    SetBrowserStorageRoot(BrowserStorageRoot),
    BrowserEnterSelectedDir,
    BrowserNavigateUp,
    CycleBrowserSortOrder,
    AdjustBrowserPreviewVolume(f32),

    // --- M1/W2A Split-Screen Two-Layer 16-Ch Simultaneous Mixer & Arm Mute Latch ---
    SetMixerLevel(MixerLevel),
    SetMixerViewMode(MixerViewMode),
    ToggleSendAPost,
    ToggleSendBPost,
    ToggleMotionRecord,
    ClearMixerSoloMute,
    // BUSES (19) sub-tabs
    SetBusesTab(BusesTab),
    SetBusesView(BusesTab),
    SetBusesViewMode(BusesTab),
    SetBusesSubTab(BusesTab),
    SetBusesMode(BusesTab),
    SetBusesScreenTab(BusesTab),
    SelectBusesTab(BusesTab),
    SwitchBusesTab(BusesTab),
    SetBusesTabIndex(usize),
    // XY FX
    SetXyFxMode(XyFxMode),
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
    CycleXyFxMode,
    CycleXyFxTarget,
    OpenXyFx,
    OpenXyFxScreen,
    ShowXyFx,
    SetXyFxOpen(bool),
    SetXyFxView(bool),
    SetXyFxActive(bool),
    SetXyFxScreen(bool),
    SetXyFxAdvanced(bool),
    ToggleXyFx,
    NavXyFx,
    ToggleRackMute(RackId),
    ToggleRackSolo(RackId),
    ToggleTrackSolo(TrackId),
    AdjustRackVolume {
        rack: RackId,
        delta_pct: i8,
    },
    SetRackVolume {
        rack: RackId,
        volume: f32,
    },
    AdjustTrackVolume {
        track: TrackId,
        delta_pct: i8,
    },
    SetTrackVolume {
        rack: RackId,
        track: TrackId,
        volume: f32,
    },
    AdjustTrackPan {
        track: TrackId,
        delta: f32,
    },
    AdjustTrackSendA {
        track: TrackId,
        delta: f32,
    },
    AdjustTrackSendB {
        track: TrackId,
        delta: f32,
    },
    CycleTrackOutputRoute(TrackId),
    ToggleArmMuteLatch,
    ArmMuteCommit,
    ArmMuteCancel,

    // --- M1/W2A Real 64-Step Sequencer, P-Locks, Motion Curves & Euclidean ---
    SetSequencerPage(u8),
    SetPatternLaunchScope(PatternLaunchScope),
    CyclePatternLaunchScope,
    QueuePattern(u8),
    CommitQueuedPatterns,
    SetTrackPatternLength(u8),
    AdjustTrackPatternLength(i8),
    TogglePolymeterBanner,
    SetPatternHold(bool),
    ToggleSeqStep(u8),
    SelectSeqStep(u8),
    CycleSeqStepKind(u8),
    SetSeqSubmode(SeqSubmode),
    SetModSubTab(ModSubTab),
    SetMidiAs1SubTab(MidiAs1SubTab),
    AdjustStepVelocity {
        step: u8,
        delta: i8,
    },
    AdjustStepProbability {
        step: u8,
        delta: i8,
    },
    AdjustStepMicroOffset {
        step: u8,
        delta: i8,
    },
    AdjustStepRatchet {
        step: u8,
        delta: i8,
    },
    CycleStepCondition(u8),
    ToggleStepPLock {
        step: u8,
        param_idx: u8,
    },
    SetStepPLock {
        step: u8,
        param_idx: u8,
        value: Option<f32>,
    },
    ClearStepPLocks(u8),
    SelectMotionLane(u8),
    ToggleMotionLane(u8),
    SetMotionLaneStep {
        lane: u8,
        step: u8,
        value: u8,
    },
    AdjustEuclidPulses(i8),
    AdjustEuclidSteps(i8),
    AdjustEuclidRotation(i8),
    ApplyEuclidean,
    AdjustPatternSwing(i8),
    ClearTrackPattern,

    // --- M2/W2A Arranger 4x4 Visual Rack Mask & BPM Override ---
    ArrangerAddSection,
    ArrangerRemoveSection(usize),
    ArrangerSelectSection(usize),
    ArrangerDuplicateSection(usize),
    ArrangerMoveSection {
        section: usize,
        delta: i8,
    },
    ArrangerToggleRackMask {
        section: usize,
        rack: RackId,
    },
    ArrangerSetSectionBars {
        section: usize,
        bars: u8,
    },
    ArrangerAdjustSectionBars {
        section: usize,
        delta: i8,
    },
    ArrangerAdjustTempoOverride {
        section: usize,
        delta_bpm: i16,
    },
    ArrangerClearTempoOverride(usize),
    ArrangerCycleRackPattern {
        section: usize,
        rack: RackId,
    },
    ArrangerTogglePlayingSong,

    // --- M2/W2A Live Sampling & 64-Slice Wave Edit ---
    WaveEditToggleRecord,
    WaveEditStopRecord,
    WaveEditToggleResample,
    WaveEditToggleOverdub,
    WaveEditCycleThreshold,
    WaveEditCycleQuantize,
    WaveEditToggleZeroCross,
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
    WaveEditAutoSlice,
    WaveEditSliceCountStep(i8),
    WaveEditCycleStretchMode,
    WaveEditCycleSliceMode,
    WaveEditCommit,
    WaveEditZoomStep(i8),
    WaveEditScale(u16),
    WaveEditScaleStep(i16),

    // --- Wave 2A Touch Strip / Perf Strip ---
    SetTouchStripMode(TouchStripMode),
    ToggleTouchStripHold,
    SetTouchStripPosition(f32),
    ToggleTouchStripTargetEnabled(u8),
    CycleTouchStripTargetDest(u8),

    // --- M2 Prophet-6 AFS Exclusive Arbitration ---
    Prophet6Claim(Prophet6Owner),
    Prophet6Release,
    Prophet6ToggleBypass,
    Prophet6AdjustParam {
        index: u8,
        delta: i16,
    },

    // --- M2 1-Hand Context Action Sheet & Global Undo/Panic ---
    OpenContextSheet,
    CloseContextSheet,
    SelectContextAction(usize),
    ExecuteContextAction(ContextAction),
    GlobalUndo,
    GlobalRedo,
    GlobalPanic,

    // --- M2 Pro DJ Link & MIDI Settings ---
    SetProDjLinkEnabled(bool),
    SetSyncGuard(bool),
    SetStageLock(bool),
    ToggleAudioBeatSync,
    SetMidiDinIn(bool),
    SetMidiDinOut(bool),
    SetMidiUsbBIn(bool),
    SetMidiUsbBOut(bool),
    SetMidiClockTx(bool),
    SetMidiClockRx(bool),
    SetMidiTransportTx(bool),
    SetMidiTransportRx(bool),

    // --- M3/W2A Pioneer .prj Interop, StorageLease, Projects, Offline Render, CLAP & P6 Ping Cal ---
    ToggleLaunchMode,
    StorageLeaseBegin,
    StorageLeaseAdvance,
    StorageLeaseReturnLive,
    RequestPrjImport,
    RequestPrjExport,
    SetUtilityStorageSubView(UtilityStorageSubView),
    OpenUtilityPage(UtilityPage),
    UtilityBackToHub,
    ProjectSelectCursor(usize),
    ProjectOpenSelected,
    ProjectSaveCurrent,
    ProjectDeleteSelected,
    OpenProjectPopup,
    CloseProjectPopup,
    /// Project modal `RENDER AUDIO`: closes modal and jumps to Utility -> Storage -> OfflineRender.
    ProjectRenderAudio,
    RenderCycleBitDepth,
    RenderCycleMode,
    RenderCycleTailMode,
    RenderToggleNormalize,
    RenderAdjustEndBar(i16),
    StartOfflineRender,
    RescanClapPlugins,
    /// Emits `UiEffects::request_prophet6_ping_cal = true` so `sp16-app` measures real audio ping.
    RunProphet6PingCal,
    /// Records the measured audio ping correlation returned by `sp16-app` into `AppModel`.
    RunProphet6Calibration {
        lag_samples: u16,
        signed_corr: f32,
        polarity_ok: bool,
    },

    // --- Wave 2A On-Screen Software Keyboard ---
    OpenKeyboard(KeyboardTarget),
    KeyboardChar(char),
    KeyboardBackspace,
    KeyboardClear,
    KeyboardToggleShift,
    KeyboardToggleSymbols,
    KeyboardQuickTag(u8),
    KeyboardSubmit,
    KeyboardCancel,

    // --- Pass 10/10 Remaining Live Floating Popups ---
    OpenSidechainPopup,
    CloseSidechainPopup,
    SelectSidechainSource(u8),
    OpenStripParamPopup,
    CloseStripParamPopup,
    SelectStripParam(u8),
    OpenConfirmDialog(ConfirmDialogKind),
    CancelConfirmDialog,
    AcceptConfirmDialog,
    ShowToast(String, u8),
    DismissToast,
    OpenAdsrSettingPopup,
    CloseExtraPopups,

    // --- PR #7 Remaining Live Floating Popups ---
    OpenCopyPopup(CopyTargetKind),
    CloseCopyPopup,
    ToggleCopyIncludeSeq,
    SelectCopyDestination(u8),
    OpenTrackTypePopup,
    CloseTrackTypePopup,
    SelectTrackType(u8),
    OpenSliceGridPopup,
    CloseSliceGridPopup,
    SelectSliceGridCount(u8),
    OpenMotionParamPopup,
    CloseMotionParamPopup,
    AddMotionParam(u8),
    ShowProgressModal(String, u8),
    HideProgressModal,
}

/// Pure Elm/TEA stateless reducer transforming `AppModel` in response to `UiMsg`.
pub fn update(model: &mut AppModel, msg: UiMsg) -> UiEffects {
    let mut ephemeral = UiState::from_snapshot(&model.snapshot());
    update_ui(model, &mut ephemeral, msg)
}

/// Pure Elm/TEA stateful reducer transforming `AppModel` and transient `UiState`
/// in response to `UiMsg` (including continuous `TouchDown`/`TouchMove`/`TouchUp` drags,
/// Split Mixer mode, SoftwareKeyboard, and interactive graphs).
pub fn update_ui(model: &mut AppModel, ui: &mut UiState, msg: UiMsg) -> UiEffects {
    let prev_screen = model.active_screen();
    let fx = update_ui_inner(model, ui, msg);
    if ui.any_modal_open(&model.snapshot()) {
        ui.active_drag = None;
    }
    ui.last_screen = Some(prev_screen);
    ui.last_revision = model.snapshot().revision;
    fx
}

fn update_ui_inner(model: &mut AppModel, ui: &mut UiState, msg: UiMsg) -> UiEffects {
    ui.xy_fx = *model.xy_fx();
    match msg {
        UiMsg::TouchDown(pt) => {
            let snap = model.snapshot();
            let tel = crate::TelemetrySnapshot::from_snapshot(&snap);
            let plan = crate::view::view_ui(&snap, &tel, ui);

            // Check if the touch hit a continuous drag region first when no higher modal blocks it.
            let has_modal = ui.any_modal_open(&snap);
            if !has_modal {
                if let Some(drag) = plan.drag_hit_test(pt) {
                    ui.active_drag = Some(ActiveDrag {
                        rect: drag.rect,
                        kind: drag.kind,
                        last_y: pt.y,
                        down_y: pt.y,
                    });
                    // Apply immediate drag response for direct-manipulation graphs/strips,
                    // while also letting tap hit-targets fire if matched.
                    let drag_fx = apply_drag_point(model, ui, drag.rect, drag.kind, pt, true);
                    if let Some(action) = plan.hit_test(pt) {
                        if !matches!(
                            action,
                            UiMsg::TouchDown(_) | UiMsg::TouchMove(_) | UiMsg::TouchUp(_)
                        ) {
                            let tap_fx = apply_direct(model, ui, action);
                            return merge_effects(drag_fx, tap_fx);
                        }
                    }
                    return drag_fx;
                }
            }

            let Some(action) = plan.hit_test(pt) else {
                return UiEffects::default();
            };
            if matches!(
                action,
                UiMsg::TouchDown(_) | UiMsg::TouchMove(_) | UiMsg::TouchUp(_)
            ) {
                return UiEffects::default();
            }
            apply_direct(model, ui, action)
        }
        UiMsg::TouchMove(pt) => {
            let snap = model.snapshot();
            if ui.any_modal_open(&snap) {
                ui.active_drag = None;
                return UiEffects::default();
            }
            if let Some(mut active) = ui.active_drag {
                let fx = apply_drag_point(model, ui, active.rect, active.kind, pt, false);
                if active.kind == DragKind::BrowserListScroll {
                    let dy = i32::from(pt.y) - i32::from(active.last_y);
                    if dy.abs() >= 18 {
                        active.last_y = pt.y;
                    }
                } else {
                    active.last_y = pt.y;
                }
                ui.active_drag = Some(active);
                fx
            } else {
                UiEffects::default()
            }
        }
        UiMsg::TouchUp(pt) => {
            let snap = model.snapshot();
            if ui.any_modal_open(&snap) {
                ui.active_drag = None;
                return UiEffects::default();
            }
            if let Some(active) = ui.active_drag.take() {
                if active.kind == DragKind::TouchStripBar && !model.touch_strip().hold {
                    // Release non-held Touch Strip cleanly back to center on Pitch mode.
                    if model.touch_strip().mode == TouchStripMode::Pitch {
                        model.dispatch(Command::SetTouchStripPosition(0.5));
                    }
                    return UiEffects::default();
                }
                if active.kind == DragKind::XyFxPad {
                    let w = f32::from(active.rect.w.max(1));
                    let h = f32::from(active.rect.h.max(1));
                    let x = ((f32::from(pt.x) - f32::from(active.rect.x)) / w).clamp(0.0, 1.0);
                    let y = ((f32::from(pt.y) - f32::from(active.rect.y)) / h).clamp(0.0, 1.0);
                    model.dispatch(Command::SetXyFxPosition { x, y, touch: false });
                    return UiEffects::default();
                }
                // 4 px deadzone: tapping a fader strip selects it without jumping its level.
                let moved = (pt.y as i32 - active.down_y as i32).abs();
                if moved < 4
                    && matches!(
                        active.kind,
                        DragKind::RackFader(_)
                            | DragKind::TrackFader { .. }
                            | DragKind::GlobalBusFader(_)
                    )
                {
                    return UiEffects::default();
                }
                apply_drag_point(model, ui, active.rect, active.kind, pt, false)
            } else {
                UiEffects::default()
            }
        }
        other => apply_direct(model, ui, other),
    }
}

fn merge_effects(a: UiEffects, b: UiEffects) -> UiEffects {
    UiEffects {
        write_next_target: b.write_next_target.or(a.write_next_target),
        save_config: a.save_config || b.save_config,
        request_panic: a.request_panic || b.request_panic,
        request_prj_import: a.request_prj_import || b.request_prj_import,
        request_prj_export: a.request_prj_export || b.request_prj_export,
        request_prophet6_ping_cal: a.request_prophet6_ping_cal || b.request_prophet6_ping_cal,
        request_clap_rescan: a.request_clap_rescan || b.request_clap_rescan,
        request_offline_render: a.request_offline_render || b.request_offline_render,
        request_project_save: a.request_project_save || b.request_project_save,
        request_browser_refresh: a.request_browser_refresh || b.request_browser_refresh,
        request_usb_rescan: a.request_usb_rescan || b.request_usb_rescan,
        request_preset_delete: a.request_preset_delete || b.request_preset_delete,
        request_preset_rename: a.request_preset_rename || b.request_preset_rename,
    }
}

/// Maps normalized `(x, y)` coordinates inside `rect` onto the active continuous `DragKind`.
fn apply_drag_point(
    model: &mut AppModel,
    ui: &mut UiState,
    rect: RectI16,
    kind: DragKind,
    pt: TouchPoint,
    is_initial_down: bool,
) -> UiEffects {
    let w = f32::from(rect.w.max(1));
    let h = f32::from(rect.h.max(1));
    let norm_x = ((f32::from(pt.x) - f32::from(rect.x)) / w).clamp(0.0, 1.0);
    let norm_y_top_down = ((f32::from(pt.y) - f32::from(rect.y)) / h).clamp(0.0, 1.0);
    let norm_y_bottom_up = 1.0 - norm_y_top_down;

    match kind {
        DragKind::XyFxPad => {
            let x = norm_x;
            let y = norm_y_top_down;
            model.dispatch(Command::SetXyFxPosition { x, y, touch: true });
        }
        DragKind::RackFader(rack) => {
            if !is_initial_down {
                let vol = (norm_y_bottom_up * MAX_VOLUME).clamp(MIN_VOLUME, MAX_VOLUME);
                model.dispatch(Command::RackVolume { rack, volume: vol });
            }
        }
        DragKind::TrackFader { rack, track } => {
            if !is_initial_down {
                let vol = (norm_y_bottom_up * MAX_VOLUME).clamp(MIN_VOLUME, MAX_VOLUME);
                model.dispatch(Command::TrackVolume {
                    rack,
                    track,
                    volume: vol,
                });
            }
        }
        DragKind::GlobalBusFader(bus) => {
            if !is_initial_down {
                let bus_idx = match bus {
                    GlobalBusId::SendA => 0,
                    GlobalBusId::SendB => 1,
                    GlobalBusId::Master => 2,
                };
                let volume = (norm_y_bottom_up * 127.0).round().clamp(0.0, 127.0) as u8;
                model.dispatch(Command::SetGlobalBusVolume { bus_idx, volume });
            }
        }
        DragKind::WaveStartHandle => {
            let total = model.wave_edit().total_frames.max(1_024);
            let start = ((norm_x * total as f32).round() as usize).min(total.saturating_sub(64));
            let end = model.wave_edit().trim_end.max(start + 64).min(total);
            model.dispatch(Command::WaveEditTrim { start, end });
        }
        DragKind::WaveLoopHandle => {
            let total = model.wave_edit().total_frames.max(1_024);
            let loop_start =
                ((norm_x * total as f32).round() as usize).min(total.saturating_sub(64));
            let loop_end = model.wave_edit().loop_end.max(loop_start + 64).min(total);
            model.dispatch(Command::WaveEditSetLoop {
                start: loop_start,
                end: loop_end,
            });
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            model.dispatch(Command::SetTrackLoop {
                rack,
                track,
                loop_start,
                loop_end,
            });
        }
        DragKind::WaveEndHandle => {
            let total = model.wave_edit().total_frames.max(1_024);
            let start = model.wave_edit().trim_start.min(total.saturating_sub(64));
            let end = ((norm_x * total as f32).round() as usize)
                .max(start + 64)
                .min(total);
            model.dispatch(Command::WaveEditTrim { start, end });
        }
        DragKind::AdsrGraph => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let mut adsr = model.track(rack, track).adsr;
            if norm_x < 0.25 {
                adsr.attack_ms = (norm_x / 0.25) * 2_000.0;
            } else if norm_x < 0.45 {
                adsr.hold_ms = ((norm_x - 0.25) / 0.20) * 1_000.0;
            } else if norm_x < 0.75 {
                adsr.decay_ms = ((norm_x - 0.45) / 0.30) * 4_000.0;
                adsr.sustain = norm_y_bottom_up;
            } else {
                adsr.release_ms = ((norm_x - 0.75) / 0.25) * 4_000.0;
            }
            model.dispatch(Command::SetTrackAdsr { rack, track, adsr });
        }
        DragKind::EqBodeGraph => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let slot = model.track(rack, track).selected_fx_slot;
            let target = FxSlotTarget::Track { rack, track, slot };
            // 2D drag on StudioEq Bode: horizontal selects band/freq, vertical sets gain.
            for (param_idx, value) in
                crate::view::fx_visuals::studio_eq_drag_params(norm_x, norm_y_bottom_up)
            {
                model.dispatch(Command::SetFxSlotParam {
                    target,
                    param_idx,
                    value,
                });
            }
        }
        DragKind::MotionCurveLane { lane, page } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let step_in_page = ((norm_x * 16.0).floor() as u8).min(15);
            let step = (page.min(3) * 16).saturating_add(step_in_page);
            let value = (norm_y_bottom_up * 255.0).round().clamp(0.0, 255.0) as u8;
            model.dispatch(Command::SetMotionLaneEnabled {
                rack,
                track,
                pattern,
                lane: lane.min((MOTION_LANE_COUNT - 1) as u8),
                enabled: true,
            });
            model.dispatch(Command::SetMotionLaneStep {
                rack,
                track,
                pattern,
                lane: lane.min((MOTION_LANE_COUNT - 1) as u8),
                step,
                value,
            });
        }
        DragKind::TouchStripBar => {
            model.dispatch(Command::SetTouchStripPosition(norm_x));
        }
        DragKind::BrowserListScroll => {
            if !is_initial_down {
                if let Some(active) = ui.active_drag {
                    let dy = (pt.y as i32) - (active.last_y as i32);
                    if dy.abs() >= 18 {
                        let len = sample_browser_filtered_len(model.sample_browser());
                        if len > 0 {
                            let step = if dy > 0 { -1isize } else { 1isize };
                            let cur = model.sample_browser().cursor as isize;
                            let next = (cur + step).clamp(0, (len - 1) as isize) as usize;
                            model.dispatch(Command::SetBrowserCursor(next));
                        }
                    }
                }
            }
        }
    }

    UiEffects::default()
}

fn active_track_rack(model: &AppModel) -> RackId {
    match model.active_screen() {
        ScreenId::Mixer => match model.mixer_level() {
            MixerLevel::RackTracks(rack) => rack,
            MixerLevel::Racks1To16 => model.focus().focused_rack,
        },
        ScreenId::SampleBrowser => model.sample_browser().target.rack,
        _ => model.focus().focused_rack,
    }
}

fn next_output_route(current: OutputRoute) -> OutputRoute {
    match current {
        OutputRoute::Main => OutputRoute::Out12,
        OutputRoute::Out12 => OutputRoute::Out34,
        OutputRoute::Out34 => OutputRoute::Out56,
        OutputRoute::Out56 => OutputRoute::Out78,
        OutputRoute::Out78 => OutputRoute::Cue,
        OutputRoute::Cue => OutputRoute::Main,
    }
}

fn next_pattern_scope(current: PatternLaunchScope) -> PatternLaunchScope {
    match current {
        PatternLaunchScope::All => PatternLaunchScope::Rack,
        PatternLaunchScope::Rack => PatternLaunchScope::Track,
        PatternLaunchScope::Track => PatternLaunchScope::All,
    }
}

fn grid_slice_markers(model: &AppModel, count: usize) -> Vec<usize> {
    let we = model.wave_edit();
    let total = if we.total_frames > 0 {
        we.total_frames
    } else {
        44_100
    };
    let start = we.trim_start.min(total);
    let end = if we.trim_end > start && we.trim_end <= total {
        we.trim_end
    } else {
        total
    };
    let count = count.clamp(2, 64);
    let span = end.saturating_sub(start).max(count);
    (0..count).map(|i| start + (span * i) / count).collect()
}

fn next_stretch_mode(cur: StretchMode) -> StretchMode {
    match cur {
        StretchMode::Off => StretchMode::Wsola,
        StretchMode::Wsola => StretchMode::Pvoc,
        StretchMode::Pvoc => StretchMode::MasterTempo,
        StretchMode::MasterTempo => StretchMode::Off,
    }
}

fn next_trig_condition(cur: TrigCondition) -> TrigCondition {
    match cur {
        TrigCondition::Always => TrigCondition::Fill,
        TrigCondition::Fill => TrigCondition::NotFill,
        TrigCondition::NotFill => TrigCondition::Pre,
        TrigCondition::Pre => TrigCondition::NotPre,
        TrigCondition::NotPre => TrigCondition::Nei,
        TrigCondition::Nei => TrigCondition::NotNei,
        TrigCondition::NotNei => TrigCondition::First,
        TrigCondition::First => TrigCondition::Ratio { num: 1, den: 2 },
        TrigCondition::Ratio { num: 1, den: 2 } => TrigCondition::Ratio { num: 2, den: 2 },
        TrigCondition::Ratio { num: 2, den: 2 } => TrigCondition::Ratio { num: 1, den: 4 },
        TrigCondition::Ratio { .. } => TrigCondition::Always,
    }
}

fn next_sort_order(cur: BrowserSortOrder) -> BrowserSortOrder {
    match cur {
        BrowserSortOrder::DirsFirst => BrowserSortOrder::NameAsc,
        BrowserSortOrder::NameAsc => BrowserSortOrder::NameDesc,
        BrowserSortOrder::NameDesc => BrowserSortOrder::DurationAsc,
        BrowserSortOrder::DurationAsc => BrowserSortOrder::DurationDesc,
        BrowserSortOrder::DurationDesc => BrowserSortOrder::DirsFirst,
    }
}

pub(crate) fn sample_browser_filtered_len(sb: &sp16_model::SampleBrowserState) -> usize {
    let q_lower = sb.search_query.to_ascii_lowercase();
    if q_lower.is_empty() {
        return sb.entries.len();
    }
    sb.entries
        .iter()
        .filter(|entry| entry.name.to_ascii_lowercase().contains(&q_lower))
        .count()
}

pub(crate) fn sample_browser_selected_orig_index(
    sb: &sp16_model::SampleBrowserState,
) -> Option<usize> {
    let q_lower = sb.search_query.to_ascii_lowercase();
    sb.entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            q_lower.is_empty() || entry.name.to_ascii_lowercase().contains(&q_lower)
        })
        .nth(sb.cursor)
        .map(|(orig_idx, _)| orig_idx)
}

pub(crate) fn sample_browser_selected_entry(
    sb: &sp16_model::SampleBrowserState,
) -> Option<&sp16_model::BrowserEntry> {
    sample_browser_selected_orig_index(sb).and_then(|orig_idx| sb.entries.get(orig_idx))
}

fn dispatch_browser_selected_load(model: &mut AppModel) -> bool {
    let sb = model.sample_browser().clone();
    let Some(entry) = sample_browser_selected_entry(&sb).cloned() else {
        model.dispatch(Command::BrowserLoadSelected);
        return false;
    };
    if entry.is_dir {
        model.dispatch(Command::BrowserEnterDir(entry.name));
        return true;
    }
    let filtered_cursor = sb.cursor;
    match sample_browser_selected_orig_index(&sb) {
        Some(orig_idx) if orig_idx != filtered_cursor => {
            model.dispatch(Command::SetBrowserCursor(orig_idx));
            model.dispatch(Command::BrowserLoadSelected);
            model.dispatch(Command::SetBrowserCursor(filtered_cursor));
        }
        _ => model.dispatch(Command::BrowserLoadSelected),
    }
    false
}

#[derive(Clone)]
struct TrackSeqSnapshot {
    pattern_length: u8,
    patterns: Vec<Option<TrackPatternData>>,
}

#[derive(Clone)]
struct RackSeqSnapshot {
    active_pattern: u8,
    tracks: Vec<TrackSeqSnapshot>,
}

fn snapshot_track_seq(model: &AppModel, rack: RackId, track: TrackId) -> TrackSeqSnapshot {
    let trk = model.track(rack, track);
    TrackSeqSnapshot {
        pattern_length: trk.pattern_length,
        patterns: trk
            .patterns
            .iter()
            .map(|pat| pat.as_deref().cloned())
            .collect(),
    }
}

fn snapshot_rack_seq(model: &AppModel, rack: RackId) -> RackSeqSnapshot {
    RackSeqSnapshot {
        active_pattern: model.rack(rack).active_pattern,
        tracks: (0..TRACK_COUNT)
            .map(|idx| snapshot_track_seq(model, rack, TrackId::clamped(idx as u8)))
            .collect(),
    }
}

fn restore_track_pattern(
    model: &mut AppModel,
    rack: RackId,
    track: TrackId,
    pattern_idx: u8,
    pat: &TrackPatternData,
) {
    let same = model.track(rack, track).patterns[usize::from(pattern_idx)]
        .as_deref()
        .is_some_and(|current| current == pat);
    if same {
        return;
    }
    model.dispatch(Command::ClearTrackPattern {
        rack,
        track,
        pattern: pattern_idx,
    });
    model.dispatch(Command::SetPatternSwing {
        rack,
        track,
        pattern: pattern_idx,
        swing_pct: pat.swing_pct,
    });
    for (step_idx, step) in pat.steps.iter().enumerate() {
        if *step != StepData::empty() {
            model.dispatch(Command::SetStepData {
                rack,
                track,
                pattern: pattern_idx,
                step: step_idx as u8,
                data: *step,
            });
        }
    }
    for lane_idx in 0..MOTION_LANE_COUNT {
        let lane = &pat.motion_lanes[lane_idx];
        let any_nonzero = lane.iter().any(|&value| value != 0);
        if any_nonzero {
            for (step_idx, &value) in lane.iter().enumerate() {
                if value != 0 {
                    model.dispatch(Command::SetMotionLaneStep {
                        rack,
                        track,
                        pattern: pattern_idx,
                        lane: lane_idx as u8,
                        step: step_idx as u8,
                        value,
                    });
                }
            }
            if !pat.motion_enabled[lane_idx] {
                model.dispatch(Command::SetMotionLaneEnabled {
                    rack,
                    track,
                    pattern: pattern_idx,
                    lane: lane_idx as u8,
                    enabled: false,
                });
            }
        } else if pat.motion_enabled[lane_idx] {
            model.dispatch(Command::SetMotionLaneEnabled {
                rack,
                track,
                pattern: pattern_idx,
                lane: lane_idx as u8,
                enabled: true,
            });
        }
    }
}

fn restore_track_seq(
    model: &mut AppModel,
    rack: RackId,
    track: TrackId,
    snap: &TrackSeqSnapshot,
    desired_active_pattern: u8,
) {
    for (idx, maybe_pat) in snap.patterns.iter().enumerate() {
        let pattern_idx = idx as u8;
        match maybe_pat {
            Some(pat) => {
                restore_track_pattern(model, rack, track, pattern_idx, pat);
                if pat.length != DEFAULT_PATTERN_LENGTH
                    && model
                        .track(rack, track)
                        .pattern_or_default(pattern_idx)
                        .length
                        != pat.length
                {
                    if model.rack(rack).active_pattern != pattern_idx {
                        model.dispatch(Command::SetRackActivePattern {
                            rack,
                            pattern: pattern_idx,
                        });
                    }
                    model.dispatch(Command::SetTrackPatternLength {
                        rack,
                        track,
                        len: pat.length,
                    });
                }
            }
            None => {
                if model.track(rack, track).patterns[idx].is_some() {
                    model.dispatch(Command::ClearTrackPattern {
                        rack,
                        track,
                        pattern: pattern_idx,
                    });
                }
            }
        }
    }
    if model.rack(rack).active_pattern != desired_active_pattern {
        model.dispatch(Command::SetRackActivePattern {
            rack,
            pattern: desired_active_pattern,
        });
    }
    model.dispatch(Command::SetTrackPatternLength {
        rack,
        track,
        len: snap.pattern_length,
    });
}

fn restore_rack_seq(model: &mut AppModel, rack: RackId, snap: &RackSeqSnapshot) {
    for (idx, track_snap) in snap.tracks.iter().enumerate() {
        restore_track_seq(
            model,
            rack,
            TrackId::clamped(idx as u8),
            track_snap,
            snap.active_pattern,
        );
    }
    if model.rack(rack).active_pattern != snap.active_pattern {
        model.dispatch(Command::SetRackActivePattern {
            rack,
            pattern: snap.active_pattern,
        });
    }
}

fn apply_track_chain_node(model: &mut AppModel, node: TrackChainNode) {
    let rack = model.focus().focused_rack;
    let track = model.focus().selected_track;
    match node {
        TrackChainNode::Src => model.dispatch(Command::SetRackLayer(RackLayer::Sample)),
        TrackChainNode::Adsr => model.dispatch(Command::SetRackLayer(RackLayer::Synth)),
        TrackChainNode::Lfo => model.dispatch(Command::SetRackLayer(RackLayer::Mod)),
        TrackChainNode::Fx1 => {
            model.dispatch(Command::SetRackLayer(RackLayer::Fx));
            model.dispatch(Command::SelectTrackFxSlot {
                rack,
                track,
                slot: 0,
            });
        }
        TrackChainNode::Fx2 => {
            model.dispatch(Command::SetRackLayer(RackLayer::Fx));
            model.dispatch(Command::SelectTrackFxSlot {
                rack,
                track,
                slot: 1,
            });
        }
        TrackChainNode::Fx3 => {
            model.dispatch(Command::SetRackLayer(RackLayer::Fx));
            model.dispatch(Command::SelectTrackFxSlot {
                rack,
                track,
                slot: 2,
            });
        }
    }
}

fn dismiss_modal_popups(ui: &mut UiState) {
    ui.keyboard.open = false;
    ui.fx_presets_open = false;
    ui.preset_popup_open = false;
    ui.project_popup_open = false;
    ui.bpm_popup_open = false;
    ui.scale_popup_open = false;
    ui.sidechain_popup_open = false;
    ui.strip_param_popup_open = false;
    ui.copy_popup = None;
    ui.track_type_popup_open = false;
    ui.slice_grid_popup_open = false;
    ui.motion_param_popup_open = false;
    ui.progress_modal = None;
    ui.confirm_dialog = None;
    ui.close_extra_popups();
}

fn apply_direct(model: &mut AppModel, ui: &mut UiState, msg: UiMsg) -> UiEffects {
    let mut effects = UiEffects::default();

    match msg {
        UiMsg::TouchDown(_) | UiMsg::TouchMove(_) | UiMsg::TouchUp(_) | UiMsg::NoOp => {}
        UiMsg::Surface(action) => apply_surface_action(model, ui, action, &mut effects),
        UiMsg::NavScreen(screen) => {
            ui.keyboard.open = false;
            ui.fx_presets_open = false;
            ui.preset_popup_open = false;
            ui.project_popup_open = false;
            ui.sidechain_popup_open = false;
            ui.sidechain_source_idx = 0;
            ui.strip_param_popup_open = false;
            ui.strip_param_idx = 0;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.confirm_dialog = None;
            ui.active_drag = None;
            ui.close_extra_popups();
            if screen == ScreenId::FxBuses || model.active_screen() == ScreenId::FxBuses {
                clear_xy_fx_overlay(ui);
            }
            if screen == ScreenId::Sequencer {
                model.dispatch(Command::SetRackLayer(RackLayer::Sample));
            }
            if screen == ScreenId::Home && ui.home_mode == HomeViewMode::PerfStrip {
                ui.home_mode = if model.rack_layer_view() {
                    HomeViewMode::Racks4x4
                } else {
                    HomeViewMode::Tracks4x4
                };
            }
            if model.active_screen() == ScreenId::TouchCal && screen != ScreenId::TouchCal {
                model.dispatch(Command::AbortTouchCal);
            }
            if model.power_sheet().visible {
                model.dispatch(Command::ClosePowerSheet);
            }
            if model.fx_picker().open {
                model.dispatch(Command::CloseFxPicker);
            }
            if model.context_sheet().open {
                model.dispatch(Command::CloseContextSheet);
            }
            ui.bpm_popup_open = false;
            ui.scale_popup_open = false;
            if screen == ScreenId::SampleBrowser {
                let rack = model.focus().focused_rack;
                let track = model.focus().selected_track;
                model.dispatch(Command::OpenSampleBrowser { rack, track });
            } else {
                model.dispatch(Command::SetScreen(screen));
            }
        }
        UiMsg::SelectMiniRack(rack) => {
            if model.active_screen() == ScreenId::SampleBrowser {
                let track = model.sample_browser().target.track;
                model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
            } else {
                model.dispatch(Command::SelectRack(rack));
                if model.active_screen() == ScreenId::Home
                    && ui.home_mode == HomeViewMode::DualSplit
                    && !model.rack_layer_view()
                {
                    model.dispatch(Command::ToggleRackLayerView);
                }
                if model.active_screen() == ScreenId::Mixer
                    && matches!(model.mixer_level(), MixerLevel::RackTracks(_))
                {
                    model.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(rack)));
                }
            }
        }
        UiMsg::TapMatrixCell(cell) => {
            if model.arm_mute_latch().armed {
                if model.rack_layer_view() {
                    if let Some(rack) = RackId::new(cell) {
                        model.dispatch(Command::ArmMuteToggleRack(rack));
                    }
                } else if let Some(track) = TrackId::new(cell) {
                    let rack = model.focus().focused_rack;
                    model.dispatch(Command::ArmMuteToggleTrack(rack, track));
                }
            } else if model.focus().pad_mode == PadMode::Mute {
                if model.rack_layer_view() {
                    if let Some(rack) = RackId::new(cell) {
                        let muted = !model.rack(rack).mute;
                        model.dispatch(Command::RackMute { rack, muted });
                    }
                } else if let Some(track) = TrackId::new(cell) {
                    let rack = model.focus().focused_rack;
                    let muted = !model.track_muted(rack, track);
                    model.dispatch(Command::TrackMute { rack, track, muted });
                }
            } else if model.active_screen() == ScreenId::Home
                && ui.home_mode == HomeViewMode::DualSplit
            {
                // In DualSplit, TapMatrixCell is emitted by the right-pane 4x4 Tracks grid.
                // Selecting a Track focuses the Tracks plane while remaining in DualSplit.
                if let Some(track) = TrackId::new(cell) {
                    if model.rack_layer_view() {
                        model.dispatch(Command::ToggleRackLayerView);
                    }
                    model.dispatch(Command::SelectTrack(track));
                }
            } else if model.rack_layer_view() {
                if let Some(rack) = RackId::new(cell) {
                    model.dispatch(Command::SelectRack(rack));
                }
            } else if let Some(track) = TrackId::new(cell) {
                model.dispatch(Command::SelectTrack(track));
            }
        }
        UiMsg::ToggleRackLayerView => {
            model.dispatch(Command::ToggleRackLayerView);
            if ui.home_mode != HomeViewMode::DualSplit {
                ui.home_mode = if model.rack_layer_view() {
                    HomeViewMode::Racks4x4
                } else {
                    HomeViewMode::Tracks4x4
                };
            }
        }
        UiMsg::SetRackLayerView(enabled) => {
            if model.rack_layer_view() != enabled {
                model.dispatch(Command::ToggleRackLayerView);
            }
            if ui.home_mode != HomeViewMode::DualSplit {
                ui.home_mode = if enabled {
                    HomeViewMode::Racks4x4
                } else {
                    HomeViewMode::Tracks4x4
                };
            }
        }
        UiMsg::SetHomeViewMode(mode) => {
            ui.home_mode = mode;
            match mode {
                HomeViewMode::Tracks4x4 => {
                    if model.rack_layer_view() {
                        model.dispatch(Command::ToggleRackLayerView);
                    }
                }
                HomeViewMode::Racks4x4 => {
                    if !model.rack_layer_view() {
                        model.dispatch(Command::ToggleRackLayerView);
                    }
                }
                HomeViewMode::DualSplit | HomeViewMode::PerfStrip => {}
            }
        }
        UiMsg::OpenTouchStripScreen => {
            ui.home_mode = HomeViewMode::PerfStrip;
            model.dispatch(Command::SetScreen(ScreenId::Home));
        }
        UiMsg::TogglePlay => {
            model.dispatch(Command::TogglePlay);
        }
        UiMsg::SelectTrack(track) => {
            if model.active_screen() == ScreenId::SampleBrowser {
                let rack = model.sample_browser().target.rack;
                model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
            } else {
                if model.active_screen() == ScreenId::Home
                    && ui.home_mode == HomeViewMode::DualSplit
                    && model.rack_layer_view()
                {
                    model.dispatch(Command::ToggleRackLayerView);
                }
                model.dispatch(Command::SelectTrack(track));
            }
        }
        UiMsg::ToggleTrackMute(track) => {
            let rack = active_track_rack(model);
            if model.arm_mute_latch().armed {
                model.dispatch(Command::ArmMuteToggleTrack(rack, track));
            } else {
                let muted = !model.track_muted(rack, track);
                model.dispatch(Command::TrackMute { rack, track, muted });
            }
        }
        UiMsg::SelectUtilityTab(tab) => {
            model.dispatch(Command::SetUtilityTab(tab));
            ui.utility_page = UtilityPage::from_utility_tab(tab);
        }
        UiMsg::OpenUtilityTab(tab) => {
            model.dispatch(Command::SetScreen(ScreenId::Utility));
            model.dispatch(Command::SetUtilityTab(tab));
            ui.utility_page = UtilityPage::from_utility_tab(tab);
        }
        UiMsg::OpenUtilityPage(page) => {
            ui.keyboard.open = false;
            ui.utility_page = page;
            if let Some(tab) = page.to_utility_tab() {
                model.dispatch(Command::SetUtilityTab(tab));
            }
        }
        UiMsg::UtilityBackToHub => {
            ui.keyboard.open = false;
            ui.utility_page = UtilityPage::Hub;
        }
        UiMsg::SetBacklight(level) => {
            model.dispatch(Command::SetBacklightLevel(level));
            effects.save_config = true;
        }
        UiMsg::SetDimmer(dimmer) => {
            model.dispatch(Command::SetLedDimmer(dimmer));
            effects.save_config = true;
        }
        UiMsg::SetHeaderTelemetry(mode) => {
            model.dispatch(Command::SetHeaderTelemetry(mode));
            effects.save_config = true;
        }
        UiMsg::SetBufferFrames(frames) => {
            if model.config().buffer_frames != frames {
                model.dispatch(Command::SetBufferFrames(frames));
                ui.toast_message = Some("BUFFER SIZE SAVED · APPLIES ON NEXT START".to_owned());
                ui.toast_kind = 1;
            }
            effects.save_config = true;
        }
        UiMsg::SetAnalogLimiter(enabled) => {
            model.dispatch(Command::SetAnalogLimiter(enabled));
            effects.save_config = true;
        }
        UiMsg::SetMidiPass(enabled) => {
            model.dispatch(Command::SetMidiPass(enabled));
            effects.save_config = true;
        }
        UiMsg::StartTouchCal => {
            ui.keyboard.open = false;
            if model.power_sheet().visible {
                model.dispatch(Command::ClosePowerSheet);
            }
            if model.fx_picker().open {
                model.dispatch(Command::CloseFxPicker);
            }
            if model.context_sheet().open {
                model.dispatch(Command::CloseContextSheet);
            }
            model.dispatch(Command::StartTouchCal);
        }
        UiMsg::TouchCalRawSample(sample) => {
            let is_capturing = model.touch_cal().is_some_and(TouchCalState::is_capturing);
            let is_ready = model
                .touch_cal()
                .is_some_and(TouchCalState::is_ready_to_save);
            if is_capturing {
                model.dispatch(Command::RecordTouchCalSample(sample));
            } else if is_ready {
                model.dispatch(Command::TestTouchCalSample(sample));
            }
        }
        UiMsg::SaveTouchCal => {
            if model
                .touch_cal()
                .is_some_and(TouchCalState::is_ready_to_save)
            {
                model.dispatch(Command::SaveTouchCal);
                effects.save_config = true;
            }
        }
        UiMsg::ResetTouchCalDefault => {
            model.dispatch(Command::ResetTouchCalDefault);
            effects.save_config = true;
        }
        UiMsg::AbortTouchCal => {
            model.dispatch(Command::AbortTouchCal);
        }
        UiMsg::OpenPowerSheet => {
            model.dispatch(Command::OpenPowerSheet);
        }
        UiMsg::PowerReturnToBootmenu => {
            model.dispatch(Command::RequestReturnToBootmenu);
            effects.write_next_target = Some("menu");
            effects.save_config = true;
        }
        UiMsg::PowerSafeOff => {
            model.dispatch(Command::RequestSafePowerOff);
            effects.write_next_target = Some("poweroff");
            effects.save_config = true;
        }
        UiMsg::PowerCancel => {
            model.dispatch(Command::ClosePowerSheet);
        }
        UiMsg::TapKnobCol(col) => {
            apply_tap_knob_col(model, ui, col);
        }
        UiMsg::TurnKnob { col, delta } => {
            apply_turn_knob(model, ui, col, delta);
        }
        UiMsg::SetShift(held) => {
            model.dispatch(Command::SetShiftHeld(held));
        }
        UiMsg::NavigateBack => {
            ui.active_drag = None;
            let had_preset_popup = ui.preset_popup_open;
            let had_project_popup = ui.project_popup_open;
            let had_sidechain_popup = ui.sidechain_popup_open;
            let had_strip_param_popup = ui.strip_param_popup_open;
            let had_copy_popup = ui.copy_popup.is_some();
            let had_track_type_popup = ui.track_type_popup_open;
            let had_slice_grid_popup = ui.slice_grid_popup_open;
            let had_motion_param_popup = ui.motion_param_popup_open;
            let had_progress_modal = ui.progress_modal.is_some();
            let had_confirm_dialog = ui.confirm_dialog.is_some();
            let had_extra_popup = ui.any_extra_popup_open();
            ui.preset_popup_open = false;
            ui.project_popup_open = false;
            ui.sidechain_popup_open = false;
            ui.sidechain_source_idx = 0;
            ui.strip_param_popup_open = false;
            ui.strip_param_idx = 0;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.confirm_dialog = None;
            ui.close_extra_popups();
            if had_preset_popup
                || had_project_popup
                || had_sidechain_popup
                || had_strip_param_popup
                || had_copy_popup
                || had_track_type_popup
                || had_slice_grid_popup
                || had_motion_param_popup
                || had_progress_modal
                || had_confirm_dialog
                || had_extra_popup
            {
                // BACK closes the active floating modal without navigating away.
            } else if ui.keyboard.open {
                ui.keyboard.open = false;
            } else if ui.bpm_popup_open {
                ui.bpm_popup_open = false;
            } else if ui.scale_popup_open {
                ui.scale_popup_open = false;
            } else if ui.fx_presets_open {
                ui.fx_presets_open = false;
            } else if ui.home_mode == HomeViewMode::PerfStrip
                && model.active_screen() == ScreenId::Home
            {
                ui.home_mode = HomeViewMode::Tracks4x4;
            } else {
                apply_navigate_back(model);
                if model.active_screen() == ScreenId::Home
                    && !model.rack_layer_view()
                    && ui.home_mode == HomeViewMode::Racks4x4
                {
                    ui.home_mode = HomeViewMode::Tracks4x4;
                }
            }
        }
        UiMsg::ClearToast => {
            model.dispatch(Command::ClearToast);
            ui.toast_message = None;
            ui.toast_kind = 0;
        }

        // --- M1 Track View & Unified FxPickerSheet ---
        UiMsg::SelectTrackChainNode(node) => {
            ui.fx_presets_open = false;
            apply_track_chain_node(model, node);
            if node == TrackChainNode::Lfo {
                ui.mod_subtab = ModSubTab::Lfo;
            }
        }
        UiMsg::SelectTrackFxSlot(slot) => {
            ui.fx_presets_open = false;
            let clamped = (slot as usize).min(TRACK_FX_SLOT_COUNT - 1) as u8;
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            model.dispatch(Command::SetRackLayer(RackLayer::Fx));
            model.dispatch(Command::SelectTrackFxSlot {
                rack,
                track,
                slot: clamped,
            });
        }
        UiMsg::SelectorStep(delta) => {
            apply_selector_step(model, delta);
        }
        UiMsg::SelectorPush => {
            apply_selector_push(model);
        }
        UiMsg::OpenFxPicker(target) => {
            ui.fx_presets_open = false;
            if let FxSlotTarget::Track { rack, track, slot } = target {
                model.dispatch(Command::SetRackLayer(RackLayer::Fx));
                model.dispatch(Command::SelectTrackFxSlot { rack, track, slot });
            }
            model.dispatch(Command::OpenFxPicker(target));
        }
        UiMsg::CloseFxPicker => {
            model.dispatch(Command::CloseFxPicker);
        }
        UiMsg::SetFxPickerTab(tab) => {
            model.dispatch(Command::SetFxPickerTab(tab));
        }
        UiMsg::SetFxPickerCategory(category) => {
            model.dispatch(Command::SetFxPickerCategory(category));
        }
        UiMsg::SelectFxPickerIndex(index) => {
            let entries = model.active_fx_picker_entries();
            if !entries.is_empty() {
                let clamped = index.min(entries.len() - 1);
                model.dispatch(Command::SetFxPickerSelectedIndex(clamped));
            }
        }
        UiMsg::ScrollFxPicker(delta_pages) => {
            const PAGE_SIZE: usize = 15;
            let picker = *model.fx_picker();
            let entries = model.active_fx_picker_entries();
            if entries.len() > PAGE_SIZE {
                let max_idx = entries.len() - 1;
                let step = (delta_pages as isize) * PAGE_SIZE as isize;
                let next = (picker.selected_index as isize + step).clamp(0, max_idx as isize);
                model.dispatch(Command::SetFxPickerSelectedIndex(next as usize));
            }
        }
        UiMsg::AssignFxFromPicker(descriptor) => {
            model.dispatch(Command::AssignFxFromPicker(descriptor));
        }
        UiMsg::AssignSelectedFxFromPicker => {
            let picker = *model.fx_picker();
            if picker.open {
                let entries = model.active_fx_picker_entries();
                if let Some(entry) = entries.get(picker.selected_index) {
                    model.dispatch(Command::AssignFxFromPicker(entry.id));
                }
            }
        }
        UiMsg::BypassFxSlot(target) => {
            model.dispatch(Command::BypassFxSlot(target));
        }
        UiMsg::RemoveFxSlot(target) => {
            model.dispatch(Command::RemoveFxSlot(target));
        }
        UiMsg::SwapTrackFxSlots { slot_a, slot_b } => {
            let a = slot_a as usize;
            let b = slot_b as usize;
            if a < TRACK_FX_SLOT_COUNT && b < TRACK_FX_SLOT_COUNT && a != b {
                let rack = model.focus().focused_rack;
                let track = model.focus().selected_track;
                model.dispatch(Command::SwapTrackFxSlots {
                    rack,
                    track,
                    slot_a,
                    slot_b,
                });
                model.dispatch(Command::SetRackLayer(RackLayer::Fx));
                model.dispatch(Command::SelectTrackFxSlot {
                    rack,
                    track,
                    slot: slot_b,
                });
            }
        }
        UiMsg::ToggleFxPresetsDrawer => {
            ui.fx_presets_open = !ui.fx_presets_open;
        }
        UiMsg::OpenPresetPopup => {
            ui.keyboard.open = false;
            ui.bpm_popup_open = false;
            ui.scale_popup_open = false;
            ui.project_popup_open = false;
            ui.sidechain_popup_open = false;
            ui.strip_param_popup_open = false;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.confirm_dialog = None;
            ui.fx_presets_open = false;
            ui.close_extra_popups();
            ui.preset_popup_open = true;
        }
        UiMsg::ClosePresetPopup => {
            ui.preset_popup_open = false;
        }
        UiMsg::SelectPresetIndex(idx) => {
            let max_idx = model.fx_presets().len();
            ui.preset_selected_idx = idx.min(max_idx);
        }
        UiMsg::LoadSelectedPreset => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let slot = model
                .track(rack, track)
                .selected_fx_slot
                .min(TRACK_FX_SLOT_COUNT as u8 - 1);
            let target = FxSlotTarget::Track { rack, track, slot };
            let selected = ui.preset_selected_idx;
            let loaded_name = if selected == 0 {
                if let Some(desc) = model.track(rack, track).fx_slots[usize::from(slot)].descriptor
                {
                    let preset = FxPreset::new("INIT", "FACTORY", desc, [0.5; 6]);
                    model.dispatch(Command::ApplyFxPreset { target, preset });
                    Some("INIT".to_owned())
                } else {
                    None
                }
            } else if let Some(entry) = model.fx_presets().get(selected - 1).cloned() {
                let name = entry.name.clone();
                let preset = FxPreset::new(entry.name, entry.category, entry.descriptor, [0.5; 6]);
                model.dispatch(Command::ApplyFxPreset { target, preset });
                Some(name)
            } else {
                None
            };
            if let Some(name) = loaded_name {
                ui.toast_message = Some(format!("PRESET LOADED: {name}"));
                ui.toast_kind = 1;
            } else {
                ui.toast_message = Some("NO PRESET SELECTED".to_owned());
                ui.toast_kind = 2;
            }
            ui.preset_popup_open = false;
        }
        UiMsg::SaveSelectedPreset => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let slot = model
                .track(rack, track)
                .selected_fx_slot
                .min(TRACK_FX_SLOT_COUNT as u8 - 1);
            let target = FxSlotTarget::Track { rack, track, slot };
            let current = &model.track(rack, track).fx_slots[usize::from(slot)];
            let saved_name = if let Some(desc) = current.descriptor {
                let selected = ui.preset_selected_idx;
                let (name, category) = if selected == 0 {
                    ("INIT".to_owned(), "FACTORY".to_owned())
                } else if let Some(entry) = model.fx_presets().get(selected - 1) {
                    (entry.name.clone(), entry.category.clone())
                } else {
                    ("USER PRESET".to_owned(), "USER".to_owned())
                };
                let preset = FxPreset::new(name.clone(), category, desc, current.params);
                model.dispatch(Command::ApplyFxPreset { target, preset });
                Some(name)
            } else {
                None
            };
            if let Some(name) = saved_name {
                ui.toast_message = Some(format!("PRESET SAVED: {name}"));
                ui.toast_kind = 1;
            } else {
                ui.toast_message = Some("NO FX IN SLOT".to_owned());
                ui.toast_kind = 2;
            }
            ui.preset_popup_open = false;
        }
        UiMsg::RenameSelectedPreset => {
            let selected = ui.preset_selected_idx;
            let existing = if selected > 0 {
                model.fx_presets().get(selected - 1).cloned()
            } else {
                None
            };
            if let Some(entry) = existing {
                dismiss_modal_popups(ui);
                ui.keyboard.open = true;
                ui.keyboard.target = Some(KeyboardTarget::PresetRename);
                ui.keyboard.uppercase = false;
                ui.keyboard.symbols = false;
                ui.keyboard.buffer = entry.name;
            } else {
                ui.toast_message = Some("NO PRESET SELECTED".to_owned());
                ui.toast_kind = 2;
            }
        }
        UiMsg::DeleteSelectedPreset => {
            let selected = ui.preset_selected_idx;
            let existing = if selected > 0 {
                model.fx_presets().get(selected - 1).cloned()
            } else {
                None
            };
            if let Some(entry) = existing {
                effects.request_preset_delete = true;
                ui.toast_message = Some(format!("PRESET DELETED: {}", entry.name));
                ui.toast_kind = 1;
                ui.preset_popup_open = false;
            } else {
                ui.toast_message = Some("NO PRESET SELECTED".to_owned());
                ui.toast_kind = 2;
            }
        }
        UiMsg::ApplyFxPresetIndex(idx) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let slot = model.track(rack, track).selected_fx_slot;
            let target = FxSlotTarget::Track { rack, track, slot };
            if let Some(entry) = model.fx_presets().get(idx).cloned() {
                let preset = FxPreset::new(entry.name, entry.category, entry.descriptor, [0.5; 6]);
                model.dispatch(Command::ApplyFxPreset { target, preset });
                ui.fx_presets_open = false;
            }
        }
        UiMsg::AdjustFxSlotParam {
            target,
            param_idx,
            delta,
        } => {
            let cur = current_fx_slot_param(model, target, param_idx);
            let next = (cur + delta).clamp(0.0, 1.0);
            model.dispatch(Command::SetFxSlotParam {
                target,
                param_idx,
                value: next,
            });
        }

        // --- Wave 2A Track SRC / ADSR / LFO / ModMatrix / Scale ---
        UiMsg::CycleTrackStretchMode => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let next = next_stretch_mode(model.track(rack, track).stretch_mode);
            model.dispatch(Command::SetTrackStretchMode {
                rack,
                track,
                mode: next,
            });
        }
        UiMsg::ToggleTrackReverse => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let reverse = !model.track(rack, track).reverse;
            model.dispatch(Command::SetTrackReverse {
                rack,
                track,
                reverse,
            });
        }
        UiMsg::ToggleTrackLoop => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let trk = model.track(rack, track);
            let (loop_start, loop_end) = if trk.loop_end > trk.loop_start {
                (0, 0)
            } else {
                let total = model.wave_edit().total_frames.max(44_100);
                (0, total)
            };
            model.dispatch(Command::SetTrackLoop {
                rack,
                track,
                loop_start,
                loop_end,
            });
        }
        UiMsg::AdjustTrackAdsr { field, delta } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let mut adsr = model.track(rack, track).adsr;
            match field {
                0 => adsr.attack_ms = (adsr.attack_ms + delta).clamp(0.0, 10_000.0),
                1 => adsr.hold_ms = (adsr.hold_ms + delta).clamp(0.0, 10_000.0),
                2 => adsr.decay_ms = (adsr.decay_ms + delta).clamp(0.0, 10_000.0),
                3 => adsr.sustain = (adsr.sustain + delta).clamp(0.0, 1.0),
                4 => adsr.release_ms = (adsr.release_ms + delta).clamp(0.0, 10_000.0),
                6 => {
                    let curve = delta.round().clamp(0.0, 2.0) as u8;
                    adsr.attack_curve = f32::from(curve) * 0.5;
                    ui.adsr_setting_popup.attack_curve = curve;
                }
                7 => {
                    let curve = delta.round().clamp(0.0, 2.0) as u8;
                    adsr.release_curve = f32::from(curve) * 0.5;
                    ui.adsr_setting_popup.release_curve = curve;
                }
                8 => {
                    let retrigger = delta >= 0.5;
                    adsr.retrigger = retrigger;
                    ui.adsr_setting_popup.retrigger = retrigger;
                }
                _ => adsr.curve = (adsr.curve + delta).clamp(-1.0, 1.0),
            }
            model.dispatch(Command::SetTrackAdsr { rack, track, adsr });
        }
        UiMsg::CycleLfoShape => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let mut lfo = model.track(rack, track).lfo;
            lfo.shape = LfoShape::from_u8((lfo.shape.as_u8() + 1) % 8);
            model.dispatch(Command::SetTrackLfo { rack, track, lfo });
        }
        UiMsg::CycleLfoMode => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let mut lfo = model.track(rack, track).lfo;
            lfo.mode = LfoMode::from_u8((lfo.mode.as_u8() + 1) % 4);
            model.dispatch(Command::SetTrackLfo { rack, track, lfo });
        }
        UiMsg::ToggleLfoSync => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let mut lfo = model.track(rack, track).lfo;
            lfo.sync = !lfo.sync;
            model.dispatch(Command::SetTrackLfo { rack, track, lfo });
        }
        UiMsg::CycleLfoDest => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let mut lfo = model.track(rack, track).lfo;
            lfo.dest = LfoDest::from_u8((lfo.dest.as_u8() + 1) % (LfoDest::ALL.len() as u8));
            model.dispatch(Command::SetTrackLfo { rack, track, lfo });
        }
        UiMsg::AdjustLfoRate(delta) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let mut lfo = model.track(rack, track).lfo;
            if ui.lfo_shape_popup.open {
                let shape = delta.round().clamp(0.0, 7.0) as u8;
                ui.lfo_shape_popup.selected_shape = shape;
                lfo.shape = LfoShape::from_u8(shape);
                model.dispatch(Command::SetTrackLfo { rack, track, lfo });
                return effects;
            }
            if ui.lfo_setting_popup.open {
                let mode = delta.round().clamp(0.0, 2.0) as u8;
                ui.lfo_setting_popup.trigger_mode = mode;
                lfo.mode = match mode {
                    1 => LfoMode::Sync,
                    2 => LfoMode::OneShot,
                    _ => LfoMode::Free,
                };
                model.dispatch(Command::SetTrackLfo { rack, track, lfo });
                return effects;
            }
            lfo.rate_hz = (lfo.rate_hz + delta).clamp(0.05, 40.0);
            model.dispatch(Command::SetTrackLfo { rack, track, lfo });
        }
        UiMsg::AdjustLfoDepth(delta) => {
            if ui.lfo_setting_popup.open {
                let code = delta.round() as i32;
                match code {
                    0 | 1 => {
                        let on = code == 1;
                        ui.lfo_setting_popup.trigger_on = on;
                        let rack = model.focus().focused_rack;
                        let track = model.focus().selected_track;
                        let mut lfo = model.track(rack, track).lfo;
                        lfo.trigger_on = on;
                        model.dispatch(Command::SetTrackLfo { rack, track, lfo });
                    }
                    2 | 3 => {
                        ui.lfo_setting_popup.random_start = code == 3;
                    }
                    _ => {}
                }
                return effects;
            }
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let mut lfo = model.track(rack, track).lfo;
            lfo.depth = (lfo.depth + delta).clamp(-1.0, 1.0);
            model.dispatch(Command::SetTrackLfo { rack, track, lfo });
        }
        UiMsg::ToggleModSlot(slot) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let idx = (slot as usize).min(3);
            let mut ms = model.track(rack, track).mod_matrix[idx];
            ms.enabled = !ms.enabled;
            if ms.enabled && ms.dest == LfoDest::None {
                ms.dest = LfoDest::Cutoff;
                ms.amount = 0.5;
            }
            model.dispatch(Command::SetTrackModSlot {
                rack,
                track,
                slot: idx as u8,
                mod_slot: ms,
            });
        }
        UiMsg::CycleModSlotSource(slot) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let idx = (slot as usize).min(3);
            let mut ms = model.track(rack, track).mod_matrix[idx];
            ms.source = ModSource::from_u8((ms.source.as_u8() + 1) % 8);
            model.dispatch(Command::SetTrackModSlot {
                rack,
                track,
                slot: idx as u8,
                mod_slot: ms,
            });
        }
        UiMsg::CycleModSlotDest(slot) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let idx = (slot as usize).min(3);
            let mut ms = model.track(rack, track).mod_matrix[idx];
            ms.dest = LfoDest::from_u8((ms.dest.as_u8() + 1) % (LfoDest::ALL.len() as u8));
            ms.enabled = ms.dest != LfoDest::None;
            model.dispatch(Command::SetTrackModSlot {
                rack,
                track,
                slot: idx as u8,
                mod_slot: ms,
            });
        }
        UiMsg::AdjustModSlotAmount { slot, delta } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let idx = (slot as usize).min(3);
            let mut ms = model.track(rack, track).mod_matrix[idx];
            ms.amount = (ms.amount + delta).clamp(-1.0, 1.0);
            model.dispatch(Command::SetTrackModSlot {
                rack,
                track,
                slot: idx as u8,
                mod_slot: ms,
            });
        }
        UiMsg::ToggleScaleChordEnabled => {
            let mut sc = *model.scale_chord();
            sc.enabled = !sc.enabled;
            model.dispatch(Command::SetScaleChordConfig(sc));
        }
        UiMsg::CycleScaleType => {
            let mut sc = *model.scale_chord();
            let pos = ScaleType::ALL
                .iter()
                .position(|&s| s == sc.scale)
                .unwrap_or(0);
            sc.scale = ScaleType::ALL[(pos + 1) % ScaleType::ALL.len()];
            sc.enabled = true;
            model.dispatch(Command::SetScaleChordConfig(sc));
        }
        UiMsg::CycleChordMode => {
            let mut sc = *model.scale_chord();
            let pos = ChordMode::ALL
                .iter()
                .position(|&c| c == sc.chord_mode)
                .unwrap_or(0);
            sc.chord_mode = ChordMode::ALL[(pos + 1) % ChordMode::ALL.len()];
            sc.enabled = true;
            model.dispatch(Command::SetScaleChordConfig(sc));
        }
        UiMsg::AdjustScaleRoot(delta) => {
            let mut sc = *model.scale_chord();
            sc.root_note = ((sc.root_note as i16 + delta as i16).rem_euclid(12)) as u8;
            sc.enabled = true;
            model.dispatch(Command::SetScaleChordConfig(sc));
        }
        UiMsg::OpenBpmPopup => {
            ui.scale_popup_open = false;
            ui.fx_presets_open = false;
            ui.preset_popup_open = false;
            ui.project_popup_open = false;
            ui.sidechain_popup_open = false;
            ui.strip_param_popup_open = false;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.confirm_dialog = None;
            ui.close_extra_popups();
            ui.bpm_popup_open = true;
        }
        UiMsg::CloseBpmPopup => {
            ui.bpm_popup_open = false;
        }
        UiMsg::SetBpmX100(bpm_x100) => {
            model.dispatch(Command::SetBpmX100(bpm_x100));
        }
        UiMsg::AdjustBpm(delta_x100) => {
            let step = if model.shift_held() {
                (delta_x100 / 10).clamp(-100, 100)
            } else {
                delta_x100
            };
            let next = (i32::from(model.bpm_x100()) + i32::from(step)).clamp(2_000, 30_000) as u16;
            model.dispatch(Command::SetBpmX100(next));
        }
        UiMsg::TapTempo => {
            let cur = model.bpm_x100();
            model.dispatch(Command::SetBpmX100(cur));
        }
        UiMsg::SetRecordQuantize(idx) => {
            ui.bpm_quantize_idx = idx.min(5);
        }
        UiMsg::SetRackLaunchQuantize(idx) => {
            ui.bpm_rack_launch_idx = idx.min(4);
        }
        UiMsg::OpenScalePopup => {
            ui.bpm_popup_open = false;
            ui.fx_presets_open = false;
            ui.preset_popup_open = false;
            ui.project_popup_open = false;
            ui.sidechain_popup_open = false;
            ui.strip_param_popup_open = false;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.confirm_dialog = None;
            ui.close_extra_popups();
            ui.scale_popup_open = true;
        }
        UiMsg::CloseScalePopup => {
            ui.scale_popup_open = false;
        }
        UiMsg::SelectScaleType(scale) => {
            let mut sc = *model.scale_chord();
            sc.scale = scale;
            sc.enabled = true;
            model.dispatch(Command::SetScaleChordConfig(sc));
            ui.scale_popup_open = false;
        }

        // --- M1/W2A Hierarchical Live Kit-Build SampleBrowser ---
        UiMsg::OpenSampleBrowser => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            model.dispatch(Command::OpenSampleBrowser { rack, track });
        }
        UiMsg::SelectBrowserTarget { rack, track } => {
            model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
        }
        UiMsg::SelectBrowserCursor(cursor) => {
            model.dispatch(Command::SetBrowserCursor(cursor));
        }
        UiMsg::ScrollBrowser(delta) => {
            let len = sample_browser_filtered_len(model.sample_browser());
            if len > 0 {
                let cur = model.sample_browser().cursor as isize;
                let next = (cur + delta as isize).clamp(0, (len - 1) as isize) as usize;
                model.dispatch(Command::SetBrowserCursor(next));
            }
        }
        UiMsg::ToggleBrowserPreview => {
            let next = !model.sample_browser().preview_active;
            model.dispatch(Command::SetBrowserPreviewActive(next));
        }
        UiMsg::BrowserLoadSelected => {
            if dispatch_browser_selected_load(model) {
                effects.request_browser_refresh = true;
            }
        }
        UiMsg::SetBrowserStorageRoot(root) => {
            model.dispatch(Command::SetBrowserStorageRoot(root));
            effects.request_browser_refresh = true;
        }
        UiMsg::BrowserEnterSelectedDir => {
            let sb = model.sample_browser().clone();
            if let Some(entry) = sample_browser_selected_entry(&sb).cloned() {
                if entry.is_dir {
                    model.dispatch(Command::BrowserEnterDir(entry.name));
                    effects.request_browser_refresh = true;
                }
            }
        }
        UiMsg::BrowserNavigateUp => {
            model.dispatch(Command::BrowserNavigateUp);
            effects.request_browser_refresh = true;
        }
        UiMsg::CycleBrowserSortOrder => {
            let next = next_sort_order(model.sample_browser().sort_order);
            model.dispatch(Command::SetBrowserSortOrder(next));
        }
        UiMsg::AdjustBrowserPreviewVolume(delta) => {
            let next = (model.sample_browser().preview_volume + delta).clamp(0.0, 1.0);
            model.dispatch(Command::SetBrowserPreviewVolume(next));
        }

        // --- M1/W2A Split-Screen Two-Layer 16-Ch Simultaneous Mixer & Arm Mute Latch ---
        UiMsg::SetMixerLevel(level) => {
            if let MixerLevel::RackTracks(rack) = level {
                model.dispatch(Command::SelectRack(rack));
            }
            model.dispatch(Command::SetMixerLevel(level));
        }
        UiMsg::SetMixerViewMode(mode) => {
            ui.mixer_mode = mode;
            match mode {
                MixerViewMode::Racks => {
                    model.dispatch(Command::SetMixerLevel(MixerLevel::Racks1To16));
                }
                MixerViewMode::Tracks => {
                    let rack = model.focus().focused_rack;
                    model.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(rack)));
                }
                MixerViewMode::Split => {}
                MixerViewMode::Afs | MixerViewMode::AFS => {}
            }
        }
        UiMsg::ToggleSendAPost => {
            let post = !model.send_a_post();
            ui.send_a_post = post;
            model.dispatch(Command::SetSendAPost(post));
        }
        UiMsg::ToggleSendBPost => {
            let post = !model.send_b_post();
            ui.send_b_post = post;
            model.dispatch(Command::SetSendBPost(post));
        }
        UiMsg::ToggleMotionRecord => {
            model.dispatch(Command::ToggleMotionRecord);
        }
        UiMsg::ClearMixerSoloMute => {
            let mut cmds: Vec<Command> = Vec::new();
            for (r_idx, rack) in model.racks().iter().enumerate() {
                let rack_id = RackId::clamped(r_idx as u8);
                if rack.mute {
                    cmds.push(Command::RackMute {
                        rack: rack_id,
                        muted: false,
                    });
                }
                if rack.solo {
                    cmds.push(Command::RackSolo {
                        rack: rack_id,
                        solo: false,
                    });
                }
                for (t_idx, trk) in rack.tracks.iter().enumerate() {
                    let track_id = TrackId::clamped(t_idx as u8);
                    if trk.mute {
                        cmds.push(Command::TrackMute {
                            rack: rack_id,
                            track: track_id,
                            muted: false,
                        });
                    }
                    if trk.solo {
                        cmds.push(Command::TrackSolo {
                            rack: rack_id,
                            track: track_id,
                            solo: false,
                        });
                    }
                }
            }
            for cmd in cmds {
                model.dispatch(cmd);
            }
        }
        // BUSES (19) sub-tabs
        UiMsg::SetBusesTab(tab)
        | UiMsg::SetBusesView(tab)
        | UiMsg::SetBusesViewMode(tab)
        | UiMsg::SetBusesSubTab(tab)
        | UiMsg::SetBusesMode(tab)
        | UiMsg::SetBusesScreenTab(tab)
        | UiMsg::SelectBusesTab(tab)
        | UiMsg::SwitchBusesTab(tab) => {
            ui.buses_tab = tab;
            ui.buses_view = tab;
            ui.buses_subtab = tab;
            ui.buses_mode = tab;
            ui.buses_screen_tab = tab;
        }
        UiMsg::SetBusesTabIndex(idx) => {
            let tab = match idx % 4 {
                0 => BusesTab::Tracks,
                1 => BusesTab::Racks,
                2 => BusesTab::GlobalBuses,
                _ => BusesTab::Outputs,
            };
            ui.buses_tab = tab;
            ui.buses_view = tab;
            ui.buses_subtab = tab;
            ui.buses_mode = tab;
            ui.buses_screen_tab = tab;
        }
        // XY FX controls
        UiMsg::SetXyFxMode(mode) => {
            model.dispatch(Command::SetXyFxMode(mode));
        }
        UiMsg::SetXyFxToggle {
            hold,
            latch,
            strip_enabled,
            bypass,
            reverse,
            limiter,
        } => {
            model.dispatch(Command::SetXyFxToggle {
                hold,
                latch,
                strip_enabled,
                bypass,
                reverse,
                limiter,
            });
        }
        UiMsg::SetXyFxMix(mix) => {
            model.dispatch(Command::SetXyFxMix(mix));
        }
        UiMsg::SetXyFxTarget(target) => {
            model.dispatch(Command::SetXyFxTarget(target));
        }
        UiMsg::CycleXyFxMode => {
            let cur = model.xy_fx().mode;
            let idx = XyFxMode::ALL.iter().position(|m| *m == cur).unwrap_or(0);
            let next = XyFxMode::ALL[(idx + 1) % XyFxMode::ALL.len()];
            model.dispatch(Command::SetXyFxMode(next));
        }
        UiMsg::CycleXyFxTarget => {
            let next = match model.xy_fx().target {
                XyFxTarget::Master => XyFxTarget::SendA,
                XyFxTarget::SendA => XyFxTarget::SendB,
                XyFxTarget::SendB => XyFxTarget::Track {
                    rack: model.focus().focused_rack.get(),
                    track: model.focus().selected_track.get(),
                },
                _ => XyFxTarget::Master,
            };
            model.dispatch(Command::SetXyFxTarget(next));
        }
        // XY FX screen toggles
        UiMsg::OpenXyFx | UiMsg::OpenXyFxScreen | UiMsg::ShowXyFx | UiMsg::NavXyFx => {
            ui.xy_fx_open = true;
            ui.show_xy_fx = true;
            ui.xy_fx_view = true;
            ui.xy_fx_active = true;
            ui.xy_fx_screen = true;
        }
        UiMsg::ToggleXyFx => {
            let v = !ui.xy_fx_open;
            ui.xy_fx_open = v;
            ui.show_xy_fx = v;
            ui.xy_fx_view = v;
            ui.xy_fx_active = v;
            ui.xy_fx_screen = v;
        }
        UiMsg::SetXyFxOpen(v)
        | UiMsg::SetXyFxView(v)
        | UiMsg::SetXyFxActive(v)
        | UiMsg::SetXyFxScreen(v) => {
            ui.xy_fx_open = v;
            ui.show_xy_fx = v;
            ui.xy_fx_view = v;
            ui.xy_fx_active = v;
            ui.xy_fx_screen = v;
        }
        UiMsg::SetXyFxAdvanced(v) => {
            ui.xy_fx_advanced = v;
            ui.xy_fx_open = true;
            ui.show_xy_fx = true;
            ui.xy_fx_view = true;
            ui.xy_fx_active = true;
            ui.xy_fx_screen = true;
        }
        UiMsg::ToggleRackMute(rack) => {
            if model.arm_mute_latch().armed {
                model.dispatch(Command::ArmMuteToggleRack(rack));
            } else {
                let muted = !model.rack(rack).mute;
                model.dispatch(Command::RackMute { rack, muted });
            }
        }
        UiMsg::ToggleRackSolo(rack) => {
            let solo = !model.rack(rack).solo;
            model.dispatch(Command::RackSolo { rack, solo });
        }
        UiMsg::ToggleTrackSolo(track) => {
            let rack = active_track_rack(model);
            let solo = !model.track(rack, track).solo;
            model.dispatch(Command::TrackSolo { rack, track, solo });
        }
        UiMsg::AdjustRackVolume { rack, delta_pct } => {
            let cur = model.rack(rack).volume;
            let next = (cur + (delta_pct as f32) / 100.0).clamp(MIN_VOLUME, MAX_VOLUME);
            model.dispatch(Command::RackVolume { rack, volume: next });
        }
        UiMsg::SetRackVolume { rack, volume } => {
            model.dispatch(Command::RackVolume {
                rack,
                volume: volume.clamp(MIN_VOLUME, MAX_VOLUME),
            });
        }
        UiMsg::AdjustTrackVolume { track, delta_pct } => {
            let rack = active_track_rack(model);
            let cur = model.track(rack, track).volume;
            let next = (cur + (delta_pct as f32) / 100.0).clamp(MIN_VOLUME, MAX_VOLUME);
            model.dispatch(Command::TrackVolume {
                rack,
                track,
                volume: next,
            });
        }
        UiMsg::SetTrackVolume {
            rack,
            track,
            volume,
        } => {
            model.dispatch(Command::TrackVolume {
                rack,
                track,
                volume: volume.clamp(MIN_VOLUME, MAX_VOLUME),
            });
        }
        UiMsg::AdjustTrackPan { track, delta } => {
            let rack = active_track_rack(model);
            let pan = (model.track(rack, track).pan + delta).clamp(-1.0, 1.0);
            model.dispatch(Command::TrackPan { rack, track, pan });
        }
        UiMsg::AdjustTrackSendA { track, delta } => {
            let rack = active_track_rack(model);
            let send_a = (model.track(rack, track).send_a + delta).clamp(0.0, 1.0);
            model.dispatch(Command::TrackSendA {
                rack,
                track,
                send_a,
            });
        }
        UiMsg::AdjustTrackSendB { track, delta } => {
            let rack = active_track_rack(model);
            let send_b = (model.track(rack, track).send_b + delta).clamp(0.0, 1.0);
            model.dispatch(Command::TrackSendB {
                rack,
                track,
                send_b,
            });
        }
        UiMsg::CycleTrackOutputRoute(track) => {
            let rack = active_track_rack(model);
            let next = next_output_route(model.track(rack, track).output_route);
            model.dispatch(Command::TrackOutputRoute {
                rack,
                track,
                route: next,
            });
        }
        UiMsg::ToggleArmMuteLatch => {
            apply_toggle_arm_mute_latch(model);
        }
        UiMsg::ArmMuteCommit => {
            model.dispatch(Command::ArmMuteCommit);
        }
        UiMsg::ArmMuteCancel => {
            model.dispatch(Command::ArmMuteCancel);
        }

        // --- M1/W2A Real 64-Step Sequencer, P-Locks, Motion Curves & Euclidean ---
        UiMsg::SetSequencerPage(page) => {
            model.dispatch(Command::SetRackLayer(RackLayer::from_bits(page & 0x03)));
        }
        UiMsg::SetPatternLaunchScope(scope) => {
            model.dispatch(Command::SetPatternLaunchScope(scope));
        }
        UiMsg::CyclePatternLaunchScope => {
            let next = next_pattern_scope(model.pattern_launch_scope());
            model.dispatch(Command::SetPatternLaunchScope(next));
        }
        UiMsg::QueuePattern(pattern) => {
            let rack = model.focus().focused_rack;
            let clamped = pattern.min(MAX_PATTERN_INDEX);
            model.dispatch(Command::QueuePattern {
                rack,
                pattern: clamped,
            });
        }
        UiMsg::CommitQueuedPatterns => {
            model.dispatch(Command::CommitQueuedPatterns);
        }
        UiMsg::SetTrackPatternLength(len) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let clamped = len.clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH);
            model.dispatch(Command::SetTrackPatternLength {
                rack,
                track,
                len: clamped,
            });
        }
        UiMsg::AdjustTrackPatternLength(delta) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let cur = model.track(rack, track).pattern_length as i16;
            let next =
                (cur + delta as i16).clamp(MIN_PATTERN_LENGTH as i16, MAX_PATTERN_LENGTH as i16);
            model.dispatch(Command::SetTrackPatternLength {
                rack,
                track,
                len: next as u8,
            });
        }
        UiMsg::TogglePolymeterBanner => {
            apply_toggle_polymeter(model);
        }
        UiMsg::SetPatternHold(held) => {
            if held {
                model.dispatch(Command::SetPadMode(PadMode::Pattern));
            } else if model.focus().pad_mode == PadMode::Pattern {
                model.dispatch(Command::SetPadMode(PadMode::TrackTrigger));
            }
        }
        UiMsg::ToggleSeqStep(step) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let clamped = step.min(63);
            ui.seq_selected_step = clamped;
            model.dispatch(Command::ToggleStep {
                rack,
                track,
                pattern,
                step: clamped,
            });
        }
        UiMsg::SelectSeqStep(step) => {
            ui.seq_selected_step = step.min(63);
        }
        UiMsg::CycleSeqStepKind(step) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let clamped = step.min(63);
            ui.seq_selected_step = clamped;
            let mut data =
                model.track(rack, track).pattern_or_default(pattern).steps[usize::from(clamped)];
            let (next_active, next_kind) = match data.kind {
                StepKind::Off => (true, StepKind::Trigger),
                StepKind::Trigger => (true, StepKind::Accent),
                StepKind::Accent => (true, StepKind::Tie),
                StepKind::Tie => (false, StepKind::Skip),
                StepKind::Skip => (false, StepKind::Off),
            };
            data.active = next_active;
            data.kind = next_kind;
            if next_kind == StepKind::Accent {
                data.velocity = 127;
            }
            model.dispatch(Command::SetStepData {
                rack,
                track,
                pattern,
                step: clamped,
                data,
            });
        }
        UiMsg::SetSeqSubmode(mode) => {
            ui.seq_submode = mode;
        }
        UiMsg::SetModSubTab(tab) => {
            ui.mod_subtab = tab;
        }
        UiMsg::SetMidiAs1SubTab(tab) => {
            ui.mod_subtab = ModSubTab::MidiAs1;
            ui.midi_as1_subtab = tab;
        }
        UiMsg::AdjustStepVelocity { step, delta } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let s = step.min(63);
            let mut data =
                model.track(rack, track).pattern_or_default(pattern).steps[usize::from(s)];
            data.velocity = (data.velocity as i16 + delta as i16).clamp(1, 127) as u8;
            model.dispatch(Command::SetStepData {
                rack,
                track,
                pattern,
                step: s,
                data,
            });
        }
        UiMsg::AdjustStepProbability { step, delta } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let s = step.min(63);
            let mut data =
                model.track(rack, track).pattern_or_default(pattern).steps[usize::from(s)];
            data.probability = (data.probability as i16 + delta as i16).clamp(0, 100) as u8;
            model.dispatch(Command::SetStepData {
                rack,
                track,
                pattern,
                step: s,
                data,
            });
        }
        UiMsg::AdjustStepMicroOffset { step, delta } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let s = step.min(63);
            let mut data =
                model.track(rack, track).pattern_or_default(pattern).steps[usize::from(s)];
            data.micro_offset = (data.micro_offset as i16 + delta as i16).clamp(-24, 24) as i8;
            model.dispatch(Command::SetStepData {
                rack,
                track,
                pattern,
                step: s,
                data,
            });
        }
        UiMsg::AdjustStepRatchet { step, delta } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let s = step.min(63);
            let mut data =
                model.track(rack, track).pattern_or_default(pattern).steps[usize::from(s)];
            data.ratchet = (data.ratchet as i16 + delta as i16).clamp(1, 8) as u8;
            model.dispatch(Command::SetStepData {
                rack,
                track,
                pattern,
                step: s,
                data,
            });
        }
        UiMsg::CycleStepCondition(step) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let s = step.min(63);
            let cur = model.track(rack, track).pattern_or_default(pattern).steps[usize::from(s)]
                .condition;
            model.dispatch(Command::SetStepCondition {
                rack,
                track,
                pattern,
                step: s,
                condition: next_trig_condition(cur),
            });
        }
        UiMsg::ToggleStepPLock { step, param_idx } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let s = step.min(63);
            let p = param_idx.min(5);
            let cur = model.track(rack, track).pattern_or_default(pattern).steps[usize::from(s)]
                .p_locks[usize::from(p)];
            let next = if cur.is_some() { None } else { Some(0.75) };
            model.dispatch(Command::SetStepPLock {
                rack,
                track,
                pattern,
                step: s,
                param_idx: p,
                value: next,
            });
        }
        UiMsg::SetStepPLock {
            step,
            param_idx,
            value,
        } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            model.dispatch(Command::SetStepPLock {
                rack,
                track,
                pattern,
                step: step.min(63),
                param_idx: param_idx.min(5),
                value: value.map(|v| v.clamp(0.0, 1.0)),
            });
        }
        UiMsg::ClearStepPLocks(step) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            model.dispatch(Command::ClearStepPLocks {
                rack,
                track,
                pattern,
                step: step.min(63),
            });
        }
        UiMsg::SelectMotionLane(lane) => {
            ui.seq_motion_lane = lane.min((MOTION_LANE_COUNT - 1) as u8);
        }
        UiMsg::ToggleMotionLane(lane) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let l = lane.min((MOTION_LANE_COUNT - 1) as u8);
            let enabled = !model
                .track(rack, track)
                .pattern_or_default(pattern)
                .motion_enabled[usize::from(l)];
            model.dispatch(Command::SetMotionLaneEnabled {
                rack,
                track,
                pattern,
                lane: l,
                enabled,
            });
        }
        UiMsg::SetMotionLaneStep { lane, step, value } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let l = lane.min((MOTION_LANE_COUNT - 1) as u8);
            model.dispatch(Command::SetMotionLaneEnabled {
                rack,
                track,
                pattern,
                lane: l,
                enabled: true,
            });
            model.dispatch(Command::SetMotionLaneStep {
                rack,
                track,
                pattern,
                lane: l,
                step: step.min(63),
                value,
            });
        }
        UiMsg::AdjustEuclidPulses(delta) => {
            ui.euclid_pulses =
                (ui.euclid_pulses as i16 + delta as i16).clamp(0, ui.euclid_steps as i16) as u8;
        }
        UiMsg::AdjustEuclidSteps(delta) => {
            ui.euclid_steps = (ui.euclid_steps as i16 + delta as i16).clamp(1, 64) as u8;
            if ui.euclid_pulses > ui.euclid_steps {
                ui.euclid_pulses = ui.euclid_steps;
            }
        }
        UiMsg::AdjustEuclidRotation(delta) => {
            let steps = ui.euclid_steps.max(1) as i16;
            ui.euclid_rotation =
                ((ui.euclid_rotation as i16 + delta as i16).rem_euclid(steps)) as u8;
        }
        UiMsg::ApplyEuclidean => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            model.dispatch(Command::ApplyEuclideanPattern {
                rack,
                track,
                pattern,
                pulses: ui.euclid_pulses,
                steps: ui.euclid_steps,
                rotation: ui.euclid_rotation,
                velocity: 112,
            });
        }
        UiMsg::AdjustPatternSwing(delta) => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let cur = model
                .track(rack, track)
                .pattern_or_default(pattern)
                .swing_pct
                .unwrap_or(model.swing_pct());
            let next = (cur as i16 + delta as i16).clamp(50, 75) as u8;
            model.dispatch(Command::SetPatternSwing {
                rack,
                track,
                pattern,
                swing_pct: Some(next),
            });
        }
        UiMsg::ClearTrackPattern => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            model.dispatch(Command::ClearTrackPattern {
                rack,
                track,
                pattern,
            });
        }

        // --- M2/W2A Arranger 4x4 Visual Rack Mask & BPM Override ---
        UiMsg::ArrangerAddSection => {
            model.dispatch(Command::ArrangerAddSection);
        }
        UiMsg::ArrangerRemoveSection(section) => {
            model.dispatch(Command::ArrangerRemoveSection(section));
        }
        UiMsg::ArrangerSelectSection(section) => {
            model.dispatch(Command::ArrangerSelectSection(section));
        }
        UiMsg::ArrangerDuplicateSection(section) => {
            if let Some(src) = model.arranger().sections.get(section).cloned() {
                model.dispatch(Command::ArrangerAddSection);
                let new_idx = model.arranger().sections.len().saturating_sub(1);
                model.dispatch(Command::ArrangerSetSectionBars {
                    section: new_idx,
                    bars: src.bars,
                });
                model.dispatch(Command::ArrangerSetTempoOverride {
                    section: new_idx,
                    tempo_override_x100: src.tempo_override_x100,
                });
                for r in 0..RACK_COUNT {
                    let rid = RackId::clamped(r as u8);
                    if src.is_rack_enabled(rid) {
                        model.dispatch(Command::ArrangerToggleRackMask {
                            section: new_idx,
                            rack: rid,
                        });
                    }
                    let pat = src.rack_pattern(rid);
                    if pat != 0 {
                        model.dispatch(Command::ArrangerSetRackPattern {
                            section: new_idx,
                            rack: rid,
                            pattern: pat,
                        });
                    }
                }
                model.dispatch(Command::ArrangerSelectSection(new_idx));
            }
        }
        UiMsg::ArrangerMoveSection { section, delta } => {
            let len = model.arranger().sections.len();
            if len > 1 && section < len {
                let target =
                    (section as isize + delta as isize).clamp(0, (len - 1) as isize) as usize;
                if target != section {
                    // Swap bars, tempo override, rack mask & patterns via model commands.
                    let a = model.arranger().sections[section].clone();
                    let b = model.arranger().sections[target].clone();
                    for (dst_idx, src) in [(section, &b), (target, &a)] {
                        model.dispatch(Command::ArrangerSetSectionBars {
                            section: dst_idx,
                            bars: src.bars,
                        });
                        model.dispatch(Command::ArrangerSetTempoOverride {
                            section: dst_idx,
                            tempo_override_x100: src.tempo_override_x100,
                        });
                        for r in 0..RACK_COUNT {
                            let rid = RackId::clamped(r as u8);
                            let cur_en = model.arranger().sections[dst_idx].is_rack_enabled(rid);
                            if cur_en != src.is_rack_enabled(rid) {
                                model.dispatch(Command::ArrangerToggleRackMask {
                                    section: dst_idx,
                                    rack: rid,
                                });
                            }
                            model.dispatch(Command::ArrangerSetRackPattern {
                                section: dst_idx,
                                rack: rid,
                                pattern: src.rack_pattern(rid),
                            });
                        }
                    }
                    model.dispatch(Command::ArrangerSelectSection(target));
                }
            }
        }
        UiMsg::ArrangerToggleRackMask { section, rack } => {
            if model.arranger().sections.is_empty() && section == 0 {
                model.dispatch(Command::ArrangerAddSection);
            }
            model.dispatch(Command::ArrangerToggleRackMask { section, rack });
        }
        UiMsg::ArrangerSetSectionBars { section, bars } => {
            model.dispatch(Command::ArrangerSetSectionBars { section, bars });
        }
        UiMsg::ArrangerAdjustSectionBars { section, delta } => {
            if let Some(sec) = model.arranger().sections.get(section) {
                let next = (sec.bars as i16 + delta as i16)
                    .clamp(MIN_SECTION_BARS as i16, MAX_SECTION_BARS as i16)
                    as u8;
                model.dispatch(Command::ArrangerSetSectionBars {
                    section,
                    bars: next,
                });
            }
        }
        UiMsg::ArrangerAdjustTempoOverride { section, delta_bpm } => {
            if let Some(sec) = model.arranger().sections.get(section) {
                let base = sec
                    .tempo_override_x100
                    .unwrap_or_else(|| u32::from(model.bpm_x100()));
                let next = (base as i64 + (delta_bpm as i64) * 100).clamp(3_000, 30_000) as u32;
                model.dispatch(Command::ArrangerSetTempoOverride {
                    section,
                    tempo_override_x100: Some(next),
                });
            }
        }
        UiMsg::ArrangerClearTempoOverride(section) => {
            model.dispatch(Command::ArrangerSetTempoOverride {
                section,
                tempo_override_x100: None,
            });
        }
        UiMsg::ArrangerCycleRackPattern { section, rack } => {
            if let Some(sec) = model.arranger().sections.get(section) {
                let cur = sec.rack_pattern(rack);
                let next = (cur.wrapping_add(1)) % (MAX_PATTERN_INDEX + 1);
                model.dispatch(Command::ArrangerSetRackPattern {
                    section,
                    rack,
                    pattern: next,
                });
            }
        }
        UiMsg::ArrangerTogglePlayingSong => {
            if model.arranger().playing_song {
                model.dispatch(Command::ArrangerSetPlayingSong(false));
            } else if model.arranger().sections.is_empty() {
                ui.toast_message = Some("ADD A SECTION FIRST".to_owned());
                ui.toast_kind = 2;
            } else {
                model.dispatch(Command::ArrangerSetPlayingSong(true));
            }
        }

        // --- M2/W2A Live Sampling & 64-Slice Wave Edit ---
        UiMsg::WaveEditToggleRecord => {
            if model.wave_edit().recording {
                model.dispatch(Command::WaveEditStopRecord);
            } else {
                model.dispatch(Command::WaveEditStartRecord);
            }
        }
        UiMsg::WaveEditStopRecord => {
            model.dispatch(Command::WaveEditStopRecord);
        }
        UiMsg::WaveEditCommit => {
            let (rack, track, markers, loop_start, loop_end, mode) = {
                let we = model.wave_edit();
                (
                    we.source_rack,
                    we.source_track,
                    we.slice_markers.clone(),
                    we.loop_start,
                    we.loop_end,
                    we.stretch_mode,
                )
            };
            model.dispatch(Command::SetTrackSlices {
                rack,
                track,
                markers,
            });
            model.dispatch(Command::SetTrackLoop {
                rack,
                track,
                loop_start,
                loop_end,
            });
            model.dispatch(Command::SetTrackStretchMode { rack, track, mode });
        }
        UiMsg::WaveEditToggleResample => {
            let next = !model.wave_edit().resample_armed;
            model.dispatch(Command::WaveEditSetResampleArmed(next));
        }
        UiMsg::WaveEditToggleOverdub => {
            ui.wave_overdub = !ui.wave_overdub;
        }
        UiMsg::WaveEditCycleThreshold => {
            ui.wave_threshold_db = match ui.wave_threshold_db {
                -48 => -36,
                -36 => -24,
                -24 => -12,
                -12 => -6,
                _ => -48,
            };
        }
        UiMsg::WaveEditCycleQuantize => {
            ui.wave_quantize_bars = match ui.wave_quantize_bars {
                0 => 1,
                1 => 2,
                2 => 4,
                4 => 8,
                _ => 0,
            };
        }
        UiMsg::WaveEditToggleZeroCross => {
            ui.wave_zero_cross = !ui.wave_zero_cross;
        }
        UiMsg::WaveEditTrim { start, end } => {
            model.dispatch(Command::WaveEditTrim { start, end });
        }
        UiMsg::WaveEditNormalize => {
            model.dispatch(Command::WaveEditNormalize);
        }
        UiMsg::WaveEditFade {
            fade_in_frames,
            fade_out_frames,
        } => {
            model.dispatch(Command::WaveEditFade {
                fade_in_frames,
                fade_out_frames,
            });
        }
        UiMsg::WaveEditReverse => {
            model.dispatch(Command::WaveEditReverse);
        }
        UiMsg::WaveEditAutoSlice => {
            let count = usize::from(ui.wave_slice_count.clamp(2, 64));
            let markers = grid_slice_markers(model, count);
            let we = model.wave_edit();
            let rack = we.source_rack;
            let track = we.source_track;
            model.dispatch(Command::WaveEditAutoSlice(markers.clone()));
            model.dispatch(Command::SetTrackSlices {
                rack,
                track,
                markers,
            });
        }
        UiMsg::WaveEditSliceCountStep(delta) => {
            let presets: [u8; 6] = [4, 8, 16, 32, 48, 64];
            let pos = presets
                .iter()
                .position(|&p| p == ui.wave_slice_count)
                .unwrap_or(1);
            let next = if delta >= 0 {
                (pos + 1) % presets.len()
            } else {
                (pos + presets.len() - 1) % presets.len()
            };
            ui.wave_slice_count = presets[next];
        }
        UiMsg::WaveEditCycleStretchMode => {
            let next = next_stretch_mode(model.wave_edit().stretch_mode);
            let rack = model.wave_edit().source_rack;
            let track = model.wave_edit().source_track;
            model.dispatch(Command::WaveEditSetStretchMode(next));
            model.dispatch(Command::SetTrackStretchMode {
                rack,
                track,
                mode: next,
            });
        }
        UiMsg::WaveEditCycleSliceMode => {
            ui.wave_slice_mode = ui.wave_slice_mode.next();
        }
        UiMsg::WaveEditZoomStep(delta) => {
            let levels: [u8; 4] = [1, 2, 4, 8];
            let pos = levels.iter().position(|&z| z == ui.wave_zoom).unwrap_or(0);
            let next =
                (pos as isize + delta as isize).clamp(0, (levels.len() - 1) as isize) as usize;
            ui.wave_zoom = levels[next];
        }
        UiMsg::WaveEditScale(pct) => {
            model.dispatch(Command::WaveEditScale(pct));
        }
        UiMsg::WaveEditScaleStep(delta) => {
            let cur = model.wave_edit().scale_pct as i32;
            let raw = cur + (delta as i32);
            let wrapped = if raw > 200 {
                50
            } else if raw < 25 {
                200
            } else {
                raw
            } as u16;
            model.dispatch(Command::WaveEditScale(wrapped));
        }

        // --- Wave 2A Touch Strip / Perf Strip ---
        UiMsg::SetTouchStripMode(mode) => {
            model.dispatch(Command::SetTouchStripMode(mode));
        }
        UiMsg::ToggleTouchStripHold => {
            let next = !model.touch_strip().hold;
            model.dispatch(Command::SetTouchStripHold(next));
        }
        UiMsg::SetTouchStripPosition(pos) => {
            model.dispatch(Command::SetTouchStripPosition(pos.clamp(0.0, 1.0)));
        }
        UiMsg::ToggleTouchStripTargetEnabled(slot) => {
            let idx = (slot as usize).min(7);
            let mut tgt = model.touch_strip().user_targets[idx].clone();
            tgt.enabled = !tgt.enabled;
            model.dispatch(Command::SetTouchStripUserTarget {
                slot: idx as u8,
                target: tgt,
            });
        }
        UiMsg::CycleTouchStripTargetDest(slot) => {
            let idx = (slot as usize).min(7);
            let mut tgt = model.touch_strip().user_targets[idx].clone();
            tgt.dest = LfoDest::from_u8((tgt.dest.as_u8() + 1) % (LfoDest::ALL.len() as u8));
            tgt.enabled = tgt.dest != LfoDest::None;
            model.dispatch(Command::SetTouchStripUserTarget {
                slot: idx as u8,
                target: tgt,
            });
        }

        // --- M2 Prophet-6 AFS Exclusive Arbitration ---
        UiMsg::Prophet6Claim(owner) => {
            model.dispatch(Command::Prophet6Claim(owner));
        }
        UiMsg::Prophet6Release => {
            model.dispatch(Command::Prophet6Release);
        }
        UiMsg::Prophet6ToggleBypass => {
            let next = !model.prophet6().bypassed;
            model.dispatch(Command::Prophet6SetBypass(next));
        }
        UiMsg::Prophet6AdjustParam { index, delta } => {
            if let Some(cur) = model.prophet6().param(index) {
                let step = if model.shift_held() { 0.005 } else { 0.02 };
                let next = (cur + (delta as f32) * step).clamp(0.0, 1.0);
                model.dispatch(Command::Prophet6SetParam { index, value: next });
            }
        }

        // --- M2 1-Hand Context Action Sheet & Global Undo/Panic ---
        UiMsg::OpenContextSheet => {
            model.dispatch(Command::OpenContextSheet);
        }
        UiMsg::CloseContextSheet => {
            model.dispatch(Command::CloseContextSheet);
        }
        UiMsg::SelectContextAction(idx) => {
            model.dispatch(Command::SelectContextAction(idx));
        }
        UiMsg::ExecuteContextAction(action) => {
            model.dispatch(Command::ExecuteContextAction(action));
        }
        UiMsg::GlobalUndo => {
            model.dispatch(Command::Undo);
        }
        UiMsg::GlobalRedo => {
            model.dispatch(Command::Redo);
        }
        UiMsg::GlobalPanic => {
            model.dispatch(Command::GlobalPanic);
            effects.request_panic = true;
        }

        // --- M2 Pro DJ Link & MIDI Settings ---
        UiMsg::SetProDjLinkEnabled(enabled) => {
            model.dispatch(Command::SetProDjLinkEnabled(enabled));
            effects.save_config = true;
        }
        UiMsg::SetSyncGuard(sync_guard) => {
            model.dispatch(Command::SetSyncGuard(sync_guard));
            effects.save_config = true;
        }
        UiMsg::SetStageLock(stage_lock) => {
            model.dispatch(Command::SetStageLock(stage_lock));
            effects.save_config = true;
        }
        UiMsg::ToggleAudioBeatSync => {
            let next = !model.pro_dj_link().audio_beat_sync_enabled;
            model.dispatch(Command::SetAudioBeatSyncEnabled(next));
            effects.save_config = true;
        }
        UiMsg::SetMidiDinIn(v) => {
            model.dispatch(Command::SetMidiDinIn(v));
            effects.save_config = true;
        }
        UiMsg::SetMidiDinOut(v) => {
            model.dispatch(Command::SetMidiDinOut(v));
            effects.save_config = true;
        }
        UiMsg::SetMidiUsbBIn(v) => {
            model.dispatch(Command::SetMidiUsbBIn(v));
            effects.save_config = true;
        }
        UiMsg::SetMidiUsbBOut(v) => {
            model.dispatch(Command::SetMidiUsbBOut(v));
            effects.save_config = true;
        }
        UiMsg::SetMidiClockTx(v) => {
            model.dispatch(Command::SetMidiClockTx(v));
            effects.save_config = true;
        }
        UiMsg::SetMidiClockRx(v) => {
            model.dispatch(Command::SetMidiClockRx(v));
            effects.save_config = true;
        }
        UiMsg::SetMidiTransportTx(v) => {
            model.dispatch(Command::SetMidiTransportTx(v));
            effects.save_config = true;
        }
        UiMsg::SetMidiTransportRx(v) => {
            model.dispatch(Command::SetMidiTransportRx(v));
            effects.save_config = true;
        }

        // --- M3/W2A Pioneer .prj Interop, StorageLease, Projects, Render, CLAP & P6 Ping Cal ---
        UiMsg::ToggleLaunchMode => {
            let next = match model.launch_mode() {
                LaunchMode::Concurrent => LaunchMode::Exclusive,
                LaunchMode::Exclusive => LaunchMode::Concurrent,
            };
            model.dispatch(Command::SetLaunchMode(next));
        }
        UiMsg::StorageLeaseBegin => {
            model.dispatch(Command::StorageLeaseBegin);
        }
        UiMsg::StorageLeaseAdvance => {
            model.dispatch(Command::StorageLeaseAdvance);
        }
        UiMsg::StorageLeaseReturnLive => {
            model.dispatch(Command::StorageLeaseReturnLive);
        }
        UiMsg::RequestPrjImport => {
            if model.pro_dj_link().stage_lock {
                model.dispatch(Command::LoadProject {
                    project_name: "pioneer.prj".to_owned(),
                });
            } else {
                effects.request_prj_import = true;
                model.dispatch(Command::SetLaunchMode(LaunchMode::Exclusive));
                model.dispatch(Command::RecordPrjReport(PrjCompatReport {
                    exported_scenes: RACK_COUNT as u8,
                    exported_tracks: (RACK_COUNT * TRACK_COUNT) as u16,
                    exported_patterns: RACK_COUNT as u16,
                    warnings: Vec::new(),
                }));
            }
        }
        UiMsg::RequestPrjExport => {
            if model.pro_dj_link().stage_lock {
                model.dispatch(Command::LoadProject {
                    project_name: "pioneer.prj".to_owned(),
                });
            } else {
                effects.request_prj_export = true;
                let report = build_prj_compat_preview(model);
                model.dispatch(Command::RecordPrjReport(report));
            }
        }
        UiMsg::SetUtilityStorageSubView(sub) => {
            ui.utility_storage_view = sub;
        }
        UiMsg::ProjectSelectCursor(idx) => {
            model.dispatch(Command::SetProjectBrowserCursor(idx));
        }
        UiMsg::ProjectOpenSelected => {
            if let Some(entry) = model.project_browser().selected_entry().cloned() {
                model.dispatch(Command::RequestProjectAction(ProjectBrowserAction::Open(
                    entry.path,
                )));
            }
        }
        UiMsg::ProjectSaveCurrent => {
            effects.request_project_save = true;
            let name = model.project_name().to_owned();
            model.dispatch(Command::RequestProjectAction(ProjectBrowserAction::SaveAs(
                name,
            )));
        }
        UiMsg::ProjectDeleteSelected => {
            if let Some(entry) = model.project_browser().selected_entry().cloned() {
                model.dispatch(Command::RequestProjectAction(ProjectBrowserAction::Delete(
                    entry.path,
                )));
            }
        }
        UiMsg::OpenProjectPopup => {
            ui.keyboard.open = false;
            ui.bpm_popup_open = false;
            ui.scale_popup_open = false;
            ui.preset_popup_open = false;
            ui.sidechain_popup_open = false;
            ui.strip_param_popup_open = false;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.confirm_dialog = None;
            ui.fx_presets_open = false;
            ui.close_extra_popups();
            ui.project_popup_open = true;
        }
        UiMsg::CloseProjectPopup => {
            ui.project_popup_open = false;
        }
        UiMsg::ProjectRenderAudio => {
            ui.project_popup_open = false;
            ui.utility_storage_view = UtilityStorageSubView::OfflineRender;
            ui.utility_page = UtilityPage::from_utility_tab(UtilityTab::StorageUsb);
            model.dispatch(Command::SetUtilityTab(UtilityTab::StorageUsb));
            model.dispatch(Command::SetScreen(ScreenId::Utility));
        }
        UiMsg::RenderCycleBitDepth => {
            let mut cfg = model.offline_render().clone();
            cfg.bit_depth = match cfg.bit_depth {
                RenderBitDepth::Pcm16 => RenderBitDepth::Pcm24,
                RenderBitDepth::Pcm24 => RenderBitDepth::Float32,
                RenderBitDepth::Float32 => RenderBitDepth::Pcm16,
            };
            model.dispatch(Command::SetOfflineRenderConfig(cfg));
        }
        UiMsg::RenderCycleMode => {
            let mut cfg = model.offline_render().clone();
            cfg.mode = match cfg.mode {
                RenderMode::MasterMix => RenderMode::RackStems,
                RenderMode::RackStems => RenderMode::TrackStems,
                RenderMode::TrackStems => RenderMode::MasterMix,
            };
            model.dispatch(Command::SetOfflineRenderConfig(cfg));
        }
        UiMsg::RenderCycleTailMode => {
            let mut cfg = model.offline_render().clone();
            cfg.tail_mode = match cfg.tail_mode {
                RenderTailMode::CutAtEnd => RenderTailMode::LeaveTail { max_tail_secs: 4 },
                RenderTailMode::LeaveTail { .. } => RenderTailMode::WrapAround,
                RenderTailMode::WrapAround => RenderTailMode::CutAtEnd,
            };
            model.dispatch(Command::SetOfflineRenderConfig(cfg));
        }
        UiMsg::RenderToggleNormalize => {
            let mut cfg = model.offline_render().clone();
            cfg.normalize = !cfg.normalize;
            model.dispatch(Command::SetOfflineRenderConfig(cfg));
        }
        UiMsg::RenderAdjustEndBar(delta) => {
            let mut cfg = model.offline_render().clone();
            let next = (cfg.end_bar as i32 + delta as i32).clamp(cfg.start_bar as i32, 999) as u16;
            cfg.end_bar = next;
            model.dispatch(Command::SetOfflineRenderConfig(cfg));
        }
        UiMsg::StartOfflineRender => {
            effects.request_offline_render = true;
            model.dispatch(Command::SetOfflineRenderProgress {
                active: true,
                progress_pct: 0,
            });
        }
        UiMsg::RescanClapPlugins => {
            effects.request_clap_rescan = true;
        }
        UiMsg::RunProphet6PingCal => {
            effects.request_prophet6_ping_cal = true;
        }
        UiMsg::RunProphet6Calibration {
            lag_samples,
            signed_corr,
            polarity_ok,
        } => {
            model.dispatch(Command::RecordProphet6Calibration {
                lag_samples,
                signed_corr,
                polarity_ok,
            });
        }

        // --- Pass 10/10 Remaining Live Floating Popups & Non-Blocking Toast ---
        UiMsg::OpenSidechainPopup => {
            ui.keyboard.open = false;
            ui.preset_popup_open = false;
            ui.project_popup_open = false;
            ui.bpm_popup_open = false;
            ui.scale_popup_open = false;
            ui.strip_param_popup_open = false;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.confirm_dialog = None;
            ui.close_extra_popups();
            ui.sidechain_popup_open = true;
        }
        UiMsg::CloseSidechainPopup => {
            ui.sidechain_popup_open = false;
        }
        UiMsg::SelectSidechainSource(idx) => {
            let clamped = idx.min(TRACK_COUNT as u8);
            ui.sidechain_source_idx = clamped;
            ui.sidechain_popup_open = false;
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let source = if clamped == 0 {
                None
            } else {
                let src_track = (clamped - 1).min((TRACK_COUNT as u8).saturating_sub(1));
                Some((rack.get(), src_track))
            };
            model.dispatch(Command::SetTrackSidechainSource {
                rack,
                track,
                source,
            });
        }
        UiMsg::OpenStripParamPopup => {
            ui.keyboard.open = false;
            ui.preset_popup_open = false;
            ui.project_popup_open = false;
            ui.bpm_popup_open = false;
            ui.scale_popup_open = false;
            ui.sidechain_popup_open = false;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.confirm_dialog = None;
            ui.close_extra_popups();
            ui.strip_param_popup_open = true;
        }
        UiMsg::CloseStripParamPopup => {
            ui.strip_param_popup_open = false;
        }
        UiMsg::SelectStripParam(idx) => {
            let row = idx.min(7);
            ui.strip_param_idx = row;
            ui.strip_param_popup_open = false;
            let (label, dest) = match row {
                0 => ("PAN", LfoDest::Pan),
                1 => ("SEND A", LfoDest::SendA),
                2 => ("SEND B", LfoDest::SendB),
                3 => ("PITCH", LfoDest::Pitch),
                4 => ("CUTOFF", LfoDest::Cutoff),
                5 => ("RESONANCE", LfoDest::Resonance),
                6 => ("AMP DECAY", LfoDest::Volume),
                _ => ("FX MIX", LfoDest::Fx1Param1),
            };
            let active_slot = model
                .touch_strip()
                .user_targets
                .iter()
                .position(|t| t.enabled)
                .unwrap_or(0);
            let mut tgt = model.touch_strip().user_targets[active_slot].clone();
            tgt.dest = dest;
            tgt.enabled = dest != LfoDest::None;
            model.dispatch(Command::SetTouchStripUserTarget {
                slot: active_slot as u8,
                target: tgt,
            });
            ui.toast_message = Some(format!("TOUCH STRIP DEST: {label}"));
            ui.toast_kind = 1;
        }
        UiMsg::OpenConfirmDialog(kind) => {
            ui.toast_message = None;
            ui.toast_kind = 0;
            ui.keyboard.open = false;
            ui.preset_popup_open = false;
            ui.project_popup_open = false;
            ui.bpm_popup_open = false;
            ui.scale_popup_open = false;
            ui.sidechain_popup_open = false;
            ui.strip_param_popup_open = false;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.close_extra_popups();
            ui.confirm_dialog = Some(kind);
        }
        UiMsg::CancelConfirmDialog => {
            ui.confirm_dialog = None;
        }
        UiMsg::AcceptConfirmDialog => {
            if let Some(kind) = ui.confirm_dialog.take() {
                match kind {
                    ConfirmDialogKind::DeleteTrack => {
                        let rack = model.focus().focused_rack;
                        let track = model.focus().selected_track;
                        let pattern = model.rack(rack).active_pattern;
                        model.dispatch(Command::ClearTrackPattern {
                            rack,
                            track,
                            pattern,
                        });
                        model.dispatch(Command::SetTrackSample {
                            rack,
                            track,
                            sample_id: None,
                        });
                    }
                    ConfirmDialogKind::DeleteRack => {
                        let rack = model.focus().focused_rack;
                        model.dispatch(Command::RackMute { rack, muted: true });
                        let pattern = model.rack(rack).active_pattern;
                        for t in 0..TRACK_COUNT {
                            let track = TrackId::clamped(t as u8);
                            model.dispatch(Command::ClearTrackPattern {
                                rack,
                                track,
                                pattern,
                            });
                            model.dispatch(Command::SetTrackSample {
                                rack,
                                track,
                                sample_id: None,
                            });
                        }
                    }
                    ConfirmDialogKind::DeleteProject => {
                        if let Some(entry) = model.project_browser().selected_entry().cloned() {
                            model.dispatch(Command::RequestProjectAction(
                                ProjectBrowserAction::Delete(entry.path),
                            ));
                        }
                    }
                    ConfirmDialogKind::DiscardSample => {
                        model.dispatch(Command::WaveEditStopRecord);
                        model.dispatch(Command::WaveEditSetResampleArmed(false));
                    }
                }
                let (message, kind_code) = match kind {
                    ConfirmDialogKind::DeleteTrack => ("TRACK DELETED", 2u8),
                    ConfirmDialogKind::DeleteRack => ("RACK DELETED", 2u8),
                    ConfirmDialogKind::DeleteProject => ("PROJECT DELETED", 2u8),
                    ConfirmDialogKind::DiscardSample => ("SAMPLE DISCARDED", 2u8),
                };
                ui.toast_message = Some(message.to_owned());
                ui.toast_kind = kind_code;
            }
        }
        UiMsg::ShowToast(message, kind) => {
            ui.toast_message = Some(message);
            ui.toast_kind = kind.min(3);
        }
        UiMsg::DismissToast => {
            ui.toast_message = None;
            ui.toast_kind = 0;
        }
        UiMsg::OpenAdsrSettingPopup => {
            dismiss_modal_popups(ui);
            ui.open_adsr_setting_popup();
        }
        UiMsg::CloseExtraPopups => {
            ui.close_extra_popups();
        }

        // --- PR #7 Remaining Live Floating Popups ---
        UiMsg::OpenCopyPopup(kind) => {
            dismiss_modal_popups(ui);
            ui.copy_target_popup = CopyTargetPopup::new(kind);
            ui.copy_popup = Some(kind);
        }
        UiMsg::CloseCopyPopup => {
            ui.copy_popup = None;
        }
        UiMsg::ToggleCopyIncludeSeq => {
            ui.toggle_copy_include_seq();
        }
        UiMsg::SelectCopyDestination(idx) => {
            if let Some(kind) = ui.copy_popup.take() {
                let source_rack = model.focus().focused_rack;
                let source_track = model.focus().selected_track;
                let include_seq = ui.copy_target_popup.include_seq;
                let clamped = match kind {
                    CopyTargetKind::Track => {
                        let dst = idx.min((TRACK_COUNT as u8).saturating_sub(1));
                        let destination_track = TrackId::clamped(dst);
                        let seq_snapshot = if include_seq {
                            None
                        } else {
                            Some(snapshot_track_seq(model, source_rack, destination_track))
                        };
                        let active_pattern = model.rack(source_rack).active_pattern;
                        model.dispatch(Command::CopyTrackTo {
                            source_rack,
                            source_track,
                            destination_rack: source_rack,
                            destination_track,
                        });
                        if let Some(snap) = seq_snapshot.as_ref() {
                            restore_track_seq(
                                model,
                                source_rack,
                                destination_track,
                                snap,
                                active_pattern,
                            );
                        }
                        dst
                    }
                    CopyTargetKind::Rack | CopyTargetKind::Scene => {
                        let dst = idx.min((RACK_COUNT as u8).saturating_sub(1));
                        let destination_rack = RackId::clamped(dst);
                        let seq_snapshot = if include_seq {
                            None
                        } else {
                            Some(snapshot_rack_seq(model, destination_rack))
                        };
                        model.dispatch(Command::CopyRackTo {
                            source_rack,
                            destination_rack,
                        });
                        if let Some(snap) = seq_snapshot.as_ref() {
                            restore_rack_seq(model, destination_rack, snap);
                        }
                        dst
                    }
                };
                ui.toast_message = Some(format!(
                    "COPIED TO {}{:02}",
                    kind.prefix(),
                    u16::from(clamped) + 1
                ));
                ui.toast_kind = 1;
            }
        }
        UiMsg::OpenTrackTypePopup => {
            dismiss_modal_popups(ui);
            ui.track_type_popup_open = true;
        }
        UiMsg::CloseTrackTypePopup => {
            ui.track_type_popup_open = false;
        }
        UiMsg::SelectTrackType(idx) => {
            const TRACK_TYPE_LABELS: [&str; 5] =
                ["SAMPLE", "THRU", "MIDI", "AS-1", "CLAP INSTRUMENT"];
            let kind = idx.min(4);
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let mut midi = model.track(rack, track).midi_track;
            match kind {
                0 => {
                    midi.is_midi_track = false;
                    midi.as1_mode = false;
                }
                1 => {
                    midi.is_midi_track = false;
                    midi.as1_mode = false;
                }
                2 => {
                    midi.is_midi_track = true;
                    midi.as1_mode = false;
                }
                3 => {
                    midi.is_midi_track = true;
                    midi.as1_mode = true;
                }
                _ => {
                    midi.is_midi_track = false;
                    midi.as1_mode = false;
                }
            }
            model.dispatch(Command::SetTrackMidiConfig { rack, track, midi });
            model.dispatch(Command::TrackOutputRoute {
                rack,
                track,
                route: if kind == 1 {
                    OutputRoute::Cue
                } else {
                    OutputRoute::Main
                },
            });
            if kind == 4 {
                let has_plugin = model
                    .track(rack, track)
                    .fx_slots
                    .iter()
                    .any(|slot| slot.descriptor.is_some_and(|desc| desc.is_plugin()));
                if !has_plugin {
                    if let Some(slot) = model
                        .track(rack, track)
                        .fx_slots
                        .iter()
                        .position(|slot| slot.is_empty())
                    {
                        model.dispatch(Command::AssignFxSlot {
                            target: FxSlotTarget::Track {
                                rack,
                                track,
                                slot: slot as u8,
                            },
                            descriptor: FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE),
                        });
                    }
                }
            } else {
                for slot in 0..TRACK_FX_SLOT_COUNT {
                    let is_plugin = model.track(rack, track).fx_slots[slot]
                        .descriptor
                        .is_some_and(|desc| desc.is_plugin());
                    if is_plugin {
                        model.dispatch(Command::RemoveFxSlot(FxSlotTarget::Track {
                            rack,
                            track,
                            slot: slot as u8,
                        }));
                    }
                }
            }
            ui.track_type_popup_open = false;
            ui.toast_message = Some(format!(
                "TRACK TYPE: {}",
                TRACK_TYPE_LABELS[usize::from(kind)]
            ));
            ui.toast_kind = 1;
        }
        UiMsg::OpenSliceGridPopup => {
            dismiss_modal_popups(ui);
            ui.slice_grid_popup_open = true;
        }
        UiMsg::CloseSliceGridPopup => {
            ui.slice_grid_popup_open = false;
        }
        UiMsg::SelectSliceGridCount(idx) => {
            let count = match idx.min(5) {
                0 => 4u8,
                1 => 8,
                2 => 16,
                3 => 32,
                4 => 64,
                _ => 0,
            };
            if count > 0 {
                ui.wave_slice_count = count;
                ui.wave_slice_mode = WaveSliceMode::Grid;
                let markers = grid_slice_markers(model, usize::from(count));
                let we = model.wave_edit();
                let rack = we.source_rack;
                let track = we.source_track;
                model.dispatch(Command::WaveEditAutoSlice(markers.clone()));
                model.dispatch(Command::SetTrackSlices {
                    rack,
                    track,
                    markers,
                });
                ui.toast_message = Some(format!("SLICES: {count}"));
            } else {
                ui.wave_slice_mode = WaveSliceMode::Transient;
                ui.toast_message = Some("SLICES: TRANSIENT".to_owned());
            }
            ui.toast_kind = 1;
            ui.slice_grid_popup_open = false;
        }
        UiMsg::OpenMotionParamPopup => {
            dismiss_modal_popups(ui);
            ui.motion_param_popup_open = true;
        }
        UiMsg::CloseMotionParamPopup => {
            ui.motion_param_popup_open = false;
        }
        UiMsg::AddMotionParam(idx) => {
            const MOTION_PARAM_LABELS: [&str; 8] = [
                "LEVEL",
                "PAN",
                "PITCH",
                "CUTOFF",
                "RESONANCE",
                "AMP DECAY",
                "SEND A",
                "SEND B",
            ];
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let lane = idx.min((MOTION_LANE_COUNT - 1) as u8);
            model.dispatch(Command::SetMotionLaneEnabled {
                rack,
                track,
                pattern,
                lane,
                enabled: true,
            });
            ui.seq_motion_lane = lane;
            ui.motion_param_popup_open = false;
            ui.toast_message = Some(format!(
                "MOTION PARAM: {}",
                MOTION_PARAM_LABELS[usize::from(idx.min(7))]
            ));
            ui.toast_kind = 1;
        }
        UiMsg::ShowProgressModal(title, pct) => {
            ui.progress_modal = Some((title, pct.min(100)));
        }
        UiMsg::HideProgressModal => {
            ui.progress_modal = None;
        }

        // --- Wave 2A On-Screen Software Keyboard ---
        UiMsg::OpenKeyboard(target) => {
            ui.preset_popup_open = false;
            ui.project_popup_open = false;
            ui.bpm_popup_open = false;
            ui.scale_popup_open = false;
            ui.sidechain_popup_open = false;
            ui.strip_param_popup_open = false;
            ui.copy_popup = None;
            ui.track_type_popup_open = false;
            ui.slice_grid_popup_open = false;
            ui.motion_param_popup_open = false;
            ui.progress_modal = None;
            ui.confirm_dialog = None;
            ui.close_extra_popups();
            ui.keyboard.open = true;
            ui.keyboard.target = Some(target);
            ui.keyboard.uppercase = false;
            ui.keyboard.symbols = false;
            ui.keyboard.buffer = match target {
                KeyboardTarget::BrowserSearch => model.sample_browser().search_query.clone(),
                KeyboardTarget::ProjectSaveAs => model.project_name().to_owned(),
                KeyboardTarget::ProjectNew => "NewProject".to_owned(),
                KeyboardTarget::RenameTrack => {
                    let r = model.focus().focused_rack;
                    let t = model.focus().selected_track;
                    model.track(r, t).name.clone()
                }
                KeyboardTarget::RenameRack => {
                    let r = model.focus().focused_rack;
                    model.rack(r).name.clone()
                }
                KeyboardTarget::PresetRename => {
                    let selected = ui.preset_selected_idx;
                    if selected > 0 {
                        model
                            .fx_presets()
                            .get(selected - 1)
                            .map(|e| e.name.clone())
                            .unwrap_or_default()
                    } else {
                        String::new()
                    }
                }
                KeyboardTarget::PresetSaveAs => {
                    let selected = ui.preset_selected_idx;
                    model
                        .fx_presets()
                        .get(selected.saturating_sub(1))
                        .map(|e| e.name.clone())
                        .unwrap_or_else(|| "USER PRESET".to_owned())
                }
            };
        }
        UiMsg::KeyboardChar(ch) => {
            if ui.keyboard.open && ui.keyboard.buffer.len() < 24 {
                let out = if ui.keyboard.uppercase {
                    ch.to_ascii_uppercase()
                } else {
                    ch
                };
                ui.keyboard.buffer.push(out);
            }
        }
        UiMsg::KeyboardBackspace => {
            if ui.keyboard.open {
                ui.keyboard.buffer.pop();
            }
        }
        UiMsg::KeyboardClear => {
            if ui.keyboard.open {
                ui.keyboard.buffer.clear();
            }
        }
        UiMsg::KeyboardToggleShift => {
            ui.keyboard.uppercase = !ui.keyboard.uppercase;
        }
        UiMsg::KeyboardToggleSymbols => {
            ui.keyboard.symbols = !ui.keyboard.symbols;
        }
        UiMsg::KeyboardQuickTag(idx) => {
            if ui.keyboard.open {
                if let Some(&tag) = KEYBOARD_QUICK_TAGS.get(usize::from(idx)) {
                    ui.keyboard.buffer.clear();
                    ui.keyboard.buffer.push_str(tag);
                }
            }
        }
        UiMsg::KeyboardSubmit => {
            if ui.keyboard.open {
                let text = ui.keyboard.buffer.trim().to_owned();
                if let Some(target) = ui.keyboard.target {
                    match target {
                        KeyboardTarget::BrowserSearch => {
                            model.dispatch(Command::SetBrowserSearchQuery(text));
                        }
                        KeyboardTarget::ProjectSaveAs => {
                            if !text.is_empty() {
                                model.dispatch(Command::SetProjectName(text.clone()));
                                model.dispatch(Command::RequestProjectAction(
                                    ProjectBrowserAction::SaveAs(text),
                                ));
                                effects.request_project_save = true;
                            }
                        }
                        KeyboardTarget::ProjectNew => {
                            if !text.is_empty() {
                                model.dispatch(Command::RequestProjectAction(
                                    ProjectBrowserAction::New(text),
                                ));
                            }
                        }
                        KeyboardTarget::RenameTrack => {
                            if !text.is_empty() {
                                let rack = model.focus().focused_rack;
                                let track = model.focus().selected_track;
                                model.dispatch(Command::SetTrackName {
                                    rack,
                                    track,
                                    name: text,
                                });
                            }
                        }
                        KeyboardTarget::RenameRack => {
                            if !text.is_empty() {
                                let rack = model.focus().focused_rack;
                                model.dispatch(Command::SetRackName { rack, name: text });
                            }
                        }
                        KeyboardTarget::PresetRename => {
                            if !text.is_empty() {
                                effects.request_preset_rename = true;
                            }
                        }
                        KeyboardTarget::PresetSaveAs => {
                            if !text.is_empty() {
                                let rack = model.focus().focused_rack;
                                let track = model.focus().selected_track;
                                let slot = model
                                    .track(rack, track)
                                    .selected_fx_slot
                                    .min(TRACK_FX_SLOT_COUNT as u8 - 1);
                                let target = FxSlotTarget::Track { rack, track, slot };
                                let current = &model.track(rack, track).fx_slots[usize::from(slot)];
                                if let Some(desc) = current.descriptor {
                                    let preset =
                                        FxPreset::new(text.clone(), "USER", desc, current.params);
                                    model.dispatch(Command::ApplyFxPreset { target, preset });
                                    ui.toast_message = Some(format!("PRESET SAVED: {text}"));
                                    ui.toast_kind = 1;
                                } else {
                                    ui.toast_message = Some("NO FX IN SLOT".to_owned());
                                    ui.toast_kind = 2;
                                }
                                ui.preset_popup_open = false;
                            }
                        }
                    }
                }
                ui.keyboard.open = false;
            }
        }
        UiMsg::KeyboardCancel => {
            ui.keyboard.open = false;
        }
    }

    effects
}

fn current_fx_slot_param(model: &AppModel, target: FxSlotTarget, param_idx: u8) -> f32 {
    let idx = (param_idx as usize).min(5);
    let slot = match target {
        FxSlotTarget::Track { rack, track, slot } => {
            model.track(rack, track).fx_slots.get(slot as usize)
        }
        FxSlotTarget::Rack { rack, slot } => model.rack(rack).fx_slots.get(slot as usize),
        FxSlotTarget::SendA { slot } => model.global_buses().send_a_fx.get(slot as usize),
        FxSlotTarget::SendB { slot } => model.global_buses().send_b_fx.get(slot as usize),
        FxSlotTarget::Master { slot } => model.global_buses().master_fx.get(slot as usize),
    };
    slot.map_or(0.5, |s| s.params[idx])
}

fn xy_fx_overlay_active(ui: &UiState) -> bool {
    ui.xy_fx_open || ui.show_xy_fx || ui.xy_fx_view || ui.xy_fx_active || ui.xy_fx_screen
}

fn clear_xy_fx_overlay(ui: &mut UiState) {
    ui.xy_fx_open = false;
    ui.show_xy_fx = false;
    ui.xy_fx_view = false;
    ui.xy_fx_active = false;
    ui.xy_fx_screen = false;
}

fn prev_stretch_mode(cur: StretchMode) -> StretchMode {
    match cur {
        StretchMode::Off => StretchMode::MasterTempo,
        StretchMode::Wsola => StretchMode::Off,
        StretchMode::Pvoc => StretchMode::Wsola,
        StretchMode::MasterTempo => StretchMode::Pvoc,
    }
}

fn step_xy_fx_target(cur: XyFxTarget, delta: i16, rack: RackId, track: TrackId) -> XyFxTarget {
    if delta == 0 {
        return cur;
    }
    let total: isize = 3 + 16 + 256;
    let cur_idx = match cur {
        XyFxTarget::Master => 0,
        XyFxTarget::SendA => 1,
        XyFxTarget::SendB => 2,
        XyFxTarget::Rack(r) => 3 + isize::from(r.min(15)),
        XyFxTarget::Track { rack: r, track: t } => {
            19 + isize::from(r.min(15)) * 16 + isize::from(t.min(15))
        }
    };
    let step = if delta > 0 { 1isize } else { -1isize };
    let next = (cur_idx + step).rem_euclid(total);
    if next == 0 {
        XyFxTarget::Master
    } else if next == 1 {
        XyFxTarget::SendA
    } else if next == 2 {
        XyFxTarget::SendB
    } else if next < 19 {
        XyFxTarget::Rack(((next - 3).clamp(0, 15)) as u8)
    } else {
        let idx = (next - 19).clamp(0, 255);
        let r = (idx / 16) as u8;
        let t = (idx % 16) as u8;
        let _ = (rack, track);
        XyFxTarget::Track { rack: r, track: t }
    }
}

/// Handles `TapKnobCol(col)` (SHIFT + Tap resets the exact dynamically-bound parameter to default).
fn apply_tap_knob_col(model: &mut AppModel, ui: &mut UiState, col: u8) {
    if !model.shift_held() {
        return;
    }
    let rack = active_track_rack(model);
    let track = model.focus().selected_track;
    match model.active_screen() {
        ScreenId::FxBuses if xy_fx_overlay_active(ui) => {
            let def = XyFxParams::default();
            match col {
                0 => model.dispatch(Command::SetXyFxMode(def.mode)),
                1 | 2 => model.dispatch(Command::SetXyFxPosition {
                    x: def.x,
                    y: def.y,
                    touch: false,
                }),
                3 => model.dispatch(Command::SetXyFxMix(def.mix)),
                4 => model.dispatch(Command::SetXyFxToggle {
                    hold: Some(def.hold),
                    latch: None,
                    strip_enabled: None,
                    bypass: None,
                    reverse: None,
                    limiter: None,
                }),
                5 => model.dispatch(Command::SetXyFxTarget(def.target)),
                _ => {}
            }
        }
        ScreenId::FxBuses if (col as usize) < PROPHET6_PARAM_COUNT => {
            if let Some(def) = Prophet6State::default_param(col) {
                model.dispatch(Command::Prophet6SetParam {
                    index: col,
                    value: def,
                });
            }
        }
        ScreenId::FxBuses => match col {
            4 => model.dispatch(Command::SetGlobalBusVolume {
                bus_idx: 0,
                volume: DEFAULT_BUS_VOL,
            }),
            5 => model.dispatch(Command::SetGlobalBusVolume {
                bus_idx: 2,
                volume: DEFAULT_BUS_VOL,
            }),
            _ => model.dispatch(Command::ResetKnobToDefault(col)),
        },
        ScreenId::TrackView => {
            let slot = model.track(rack, track).selected_fx_slot;
            let node = TrackChainNode::from_focus(model.focus().rack_layer, slot);
            match node {
                TrackChainNode::Adsr => {
                    let mut adsr = model.track(rack, track).adsr;
                    let def = sp16_model::AdsrConfig::new();
                    match col {
                        0 => adsr.attack_ms = def.attack_ms,
                        1 => adsr.hold_ms = def.hold_ms,
                        2 => adsr.decay_ms = def.decay_ms,
                        3 => adsr.sustain = def.sustain,
                        4 => adsr.release_ms = def.release_ms,
                        _ => adsr.curve = def.curve,
                    }
                    model.dispatch(Command::SetTrackAdsr { rack, track, adsr });
                }
                TrackChainNode::Lfo => {
                    let mut lfo = model.track(rack, track).lfo;
                    let def = sp16_model::LfoConfig::new();
                    match col {
                        0 => lfo.rate_hz = def.rate_hz,
                        1 => lfo.depth = def.depth,
                        2 => lfo.phase_deg = def.phase_deg,
                        3 => lfo.shape = def.shape,
                        4 => lfo.dest = def.dest,
                        _ => lfo.mode = def.mode,
                    }
                    model.dispatch(Command::SetTrackLfo { rack, track, lfo });
                }
                TrackChainNode::Fx1 | TrackChainNode::Fx2 | TrackChainNode::Fx3 => {
                    let target = FxSlotTarget::Track { rack, track, slot };
                    model.dispatch(Command::SetFxSlotParam {
                        target,
                        param_idx: col.min(5),
                        value: 0.5,
                    });
                }
                TrackChainNode::Src => {
                    model.dispatch(Command::ResetKnobToDefault(col));
                }
            }
        }
        ScreenId::Mixer => match col {
            0 => model.dispatch(Command::TrackVolume {
                rack,
                track,
                volume: 1.0,
            }),
            1 => model.dispatch(Command::TrackPan {
                rack,
                track,
                pan: 0.0,
            }),
            2 => model.dispatch(Command::TrackSendA {
                rack,
                track,
                send_a: 0.0,
            }),
            3 => model.dispatch(Command::TrackSendB {
                rack,
                track,
                send_b: 0.0,
            }),
            4 => model.dispatch(Command::RackVolume { rack, volume: 1.0 }),
            5 => model.dispatch(Command::SetGlobalBusVolume {
                bus_idx: 2,
                volume: DEFAULT_BUS_VOL,
            }),
            _ => model.dispatch(Command::ResetKnobToDefault(col)),
        },
        ScreenId::SampleBrowser => match col {
            0 => model.dispatch(Command::SetBrowserStorageRoot(BrowserStorageRoot::Emmc)),
            1 => model.dispatch(Command::SetBrowserSortOrder(BrowserSortOrder::DirsFirst)),
            2 => model.dispatch(Command::SetBrowserPreviewActive(false)),
            3 => model.dispatch(Command::SelectBrowserSoundTarget {
                rack: RackId::clamped(0),
                track: TrackId::clamped(0),
            }),
            4 => model.dispatch(Command::SetBrowserPreviewVolume(
                sp16_model::SampleBrowserState::default().preview_volume,
            )),
            5 => model.dispatch(Command::SetBrowserCursor(0)),
            _ => {}
        },
        ScreenId::Sampling => {
            let we = model.wave_edit().clone();
            let total = we.total_frames.max(44_100);
            let cur_end = if we.trim_end > 0 {
                we.trim_end.min(total)
            } else {
                total
            };
            match col {
                0 => model.dispatch(Command::WaveEditTrim {
                    start: 0,
                    end: cur_end,
                }),
                1 => model.dispatch(Command::WaveEditTrim {
                    start: we.trim_start.min(total),
                    end: total,
                }),
                2 => model.dispatch(Command::WaveEditScale(sp16_model::DEFAULT_WAVE_SCALE_PCT)),
                3 => ui.wave_slice_count = 8,
                4 => ui.wave_zoom = 1,
                5 => {
                    model.dispatch(Command::WaveEditSetStretchMode(StretchMode::Off));
                    model.dispatch(Command::SetTrackStretchMode {
                        rack: we.source_rack,
                        track: we.source_track,
                        mode: StretchMode::Off,
                    });
                }
                _ => {}
            }
        }
        ScreenId::Home if ui.home_mode == HomeViewMode::PerfStrip => {
            let ts = model.touch_strip().clone();
            match col {
                0 => model.dispatch(Command::SetTouchStripMode(TouchStripMode::Pitch)),
                1 => model.dispatch(Command::SetTouchStripPosition(0.5)),
                2 => model.dispatch(Command::SetTouchStripHold(false)),
                3 => {
                    let mut sc = *model.scale_chord();
                    let def = sp16_model::ScaleChordConfig::new();
                    sc.scale = def.scale;
                    sc.enabled = def.enabled;
                    model.dispatch(Command::SetScaleChordConfig(sc));
                }
                4 => {
                    let mut sc = *model.scale_chord();
                    sc.chord_mode = sp16_model::ScaleChordConfig::new().chord_mode;
                    model.dispatch(Command::SetScaleChordConfig(sc));
                }
                5 => {
                    for (slot, target) in ts.user_targets.iter().enumerate() {
                        if target.enabled {
                            let mut cleared = target.clone();
                            cleared.enabled = false;
                            model.dispatch(Command::SetTouchStripUserTarget {
                                slot: slot as u8,
                                target: cleared,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        ScreenId::Sequencer => {
            let pattern = model.rack(rack).active_pattern;
            let step = ui.seq_selected_step.min(63);
            match col {
                0..=3 => {
                    let mut data = model.track(rack, track).pattern_or_default(pattern).steps
                        [usize::from(step)];
                    let default = StepData::empty();
                    match col {
                        0 => data.velocity = default.velocity,
                        1 => data.probability = default.probability,
                        2 => data.micro_offset = default.micro_offset,
                        _ => data.ratchet = default.ratchet,
                    }
                    model.dispatch(Command::SetStepData {
                        rack,
                        track,
                        pattern,
                        step,
                        data,
                    });
                }
                4 => model.dispatch(Command::SetTrackPatternLength {
                    rack,
                    track,
                    len: DEFAULT_PATTERN_LENGTH,
                }),
                _ => model.dispatch(Command::SetPatternSwing {
                    rack,
                    track,
                    pattern,
                    swing_pct: Some(DEFAULT_SWING_PCT),
                }),
            }
        }
        _ => {
            let _ = ui;
            model.dispatch(Command::ResetKnobToDefault(col));
        }
    }
}

/// Handles `TurnKnob { col, delta }` dynamically bound to the active screen/focus.
fn apply_turn_knob(model: &mut AppModel, ui: &mut UiState, col: u8, delta: i16) {
    let fine = model.shift_held();
    let step_f = if fine { 0.005 } else { 0.025 };
    let step_i: isize = {
        let total = model.wave_edit().total_frames.max(44_100);
        if fine {
            (total / 1000).max(1) as isize
        } else {
            (total / 100).max(1) as isize
        }
    };
    let rack = active_track_rack(model);
    let track = model.focus().selected_track;

    match model.active_screen() {
        ScreenId::FxBuses if xy_fx_overlay_active(ui) => {
            let xy = *model.xy_fx();
            match col {
                0 => {
                    let idx = XyFxMode::ALL
                        .iter()
                        .position(|m| *m == xy.mode)
                        .unwrap_or(0);
                    let next = if delta > 0 {
                        (idx + 1) % XyFxMode::ALL.len()
                    } else if delta < 0 {
                        (idx + XyFxMode::ALL.len() - 1) % XyFxMode::ALL.len()
                    } else {
                        idx
                    };
                    model.dispatch(Command::SetXyFxMode(XyFxMode::ALL[next]));
                }
                1 => {
                    let x = (xy.x + delta as f32 * step_f).clamp(0.0, 1.0);
                    model.dispatch(Command::SetXyFxPosition {
                        x,
                        y: xy.y,
                        touch: false,
                    });
                }
                2 => {
                    let y = (xy.y + delta as f32 * step_f).clamp(0.0, 1.0);
                    model.dispatch(Command::SetXyFxPosition {
                        x: xy.x,
                        y,
                        touch: false,
                    });
                }
                3 => {
                    let mix = (xy.mix + delta as f32 * step_f).clamp(0.0, 1.0);
                    model.dispatch(Command::SetXyFxMix(mix));
                }
                4 => {
                    if delta != 0 {
                        model.dispatch(Command::SetXyFxToggle {
                            hold: Some(!xy.hold),
                            latch: None,
                            strip_enabled: None,
                            bypass: None,
                            reverse: None,
                            limiter: None,
                        });
                    }
                }
                5 => {
                    let target = step_xy_fx_target(xy.target, delta, rack, track);
                    model.dispatch(Command::SetXyFxTarget(target));
                }
                _ => {}
            }
        }
        ScreenId::FxBuses if (col as usize) < PROPHET6_PARAM_COUNT => {
            if let Some(cur) = model.prophet6().param(col) {
                let step = if fine { 0.005 } else { 0.02 };
                let next = (cur + (delta as f32) * step).clamp(0.0, 1.0);
                model.dispatch(Command::Prophet6SetParam {
                    index: col,
                    value: next,
                });
            }
        }
        ScreenId::FxBuses => match col {
            4 => {
                let cur = i32::from(model.send_a_vol());
                let step = if fine { 1 } else { 3 };
                let next = (cur + i32::from(delta) * step).clamp(0, 127) as u8;
                model.dispatch(Command::SetGlobalBusVolume {
                    bus_idx: 0,
                    volume: next,
                });
            }
            5 => {
                let cur = i32::from(model.master_vol());
                let step = if fine { 1 } else { 3 };
                let next = (cur + i32::from(delta) * step).clamp(0, 127) as u8;
                model.dispatch(Command::SetGlobalBusVolume {
                    bus_idx: 2,
                    volume: next,
                });
            }
            _ => {
                model.dispatch(Command::AdjustKnob { col, delta, fine });
            }
        },
        ScreenId::TrackView => {
            let slot = model.track(rack, track).selected_fx_slot;
            let node = TrackChainNode::from_focus(model.focus().rack_layer, slot);
            match node {
                TrackChainNode::Adsr => {
                    let mut adsr = model.track(rack, track).adsr;
                    let ms_step = if fine { 2.0 } else { 25.0 };
                    match col {
                        0 => {
                            adsr.attack_ms =
                                (adsr.attack_ms + delta as f32 * ms_step).clamp(0.0, 10_000.0)
                        }
                        1 => {
                            adsr.hold_ms =
                                (adsr.hold_ms + delta as f32 * ms_step).clamp(0.0, 10_000.0)
                        }
                        2 => {
                            adsr.decay_ms =
                                (adsr.decay_ms + delta as f32 * ms_step).clamp(0.0, 10_000.0)
                        }
                        3 => adsr.sustain = (adsr.sustain + delta as f32 * step_f).clamp(0.0, 1.0),
                        4 => {
                            adsr.release_ms =
                                (adsr.release_ms + delta as f32 * ms_step).clamp(0.0, 10_000.0)
                        }
                        _ => adsr.curve = (adsr.curve + delta as f32 * step_f).clamp(-1.0, 1.0),
                    }
                    model.dispatch(Command::SetTrackAdsr { rack, track, adsr });
                }
                TrackChainNode::Lfo => {
                    let mut lfo = model.track(rack, track).lfo;
                    match col {
                        0 => {
                            lfo.rate_hz = (lfo.rate_hz
                                + delta as f32 * if fine { 0.05 } else { 0.25 })
                            .clamp(0.05, 40.0)
                        }
                        1 => lfo.depth = (lfo.depth + delta as f32 * step_f).clamp(-1.0, 1.0),
                        2 => {
                            lfo.phase_deg =
                                ((lfo.phase_deg as i32 + delta as i32 * 10).rem_euclid(360)) as u16
                        }
                        3 => {
                            lfo.shape = LfoShape::from_u8(
                                ((lfo.shape.as_u8() as i16 + delta.signum()).rem_euclid(8)) as u8,
                            )
                        }
                        4 => {
                            let n = LfoDest::ALL.len() as i16;
                            lfo.dest = LfoDest::from_u8(
                                ((lfo.dest.as_u8() as i16 + delta.signum()).rem_euclid(n)) as u8,
                            );
                        }
                        _ => {
                            lfo.mode = LfoMode::from_u8(
                                ((lfo.mode.as_u8() as i16 + delta.signum()).rem_euclid(4)) as u8,
                            )
                        }
                    }
                    model.dispatch(Command::SetTrackLfo { rack, track, lfo });
                }
                TrackChainNode::Fx1 | TrackChainNode::Fx2 | TrackChainNode::Fx3 => {
                    let target = FxSlotTarget::Track { rack, track, slot };
                    let cur = current_fx_slot_param(model, target, col);
                    let next = (cur + delta as f32 * step_f).clamp(0.0, 1.0);
                    model.dispatch(Command::SetFxSlotParam {
                        target,
                        param_idx: col.min(5),
                        value: next,
                    });
                }
                TrackChainNode::Src => {
                    model.dispatch(Command::AdjustKnob { col, delta, fine });
                }
            }
        }
        ScreenId::Mixer => match col {
            0 => {
                let cur = model.track(rack, track).volume;
                model.dispatch(Command::TrackVolume {
                    rack,
                    track,
                    volume: (cur + delta as f32 * step_f).clamp(MIN_VOLUME, MAX_VOLUME),
                });
            }
            1 => {
                let cur = model.track(rack, track).pan;
                model.dispatch(Command::TrackPan {
                    rack,
                    track,
                    pan: (cur + delta as f32 * step_f).clamp(-1.0, 1.0),
                });
            }
            2 => {
                let cur = model.track(rack, track).send_a;
                model.dispatch(Command::TrackSendA {
                    rack,
                    track,
                    send_a: (cur + delta as f32 * step_f).clamp(0.0, 1.0),
                });
            }
            3 => {
                let cur = model.track(rack, track).send_b;
                model.dispatch(Command::TrackSendB {
                    rack,
                    track,
                    send_b: (cur + delta as f32 * step_f).clamp(0.0, 1.0),
                });
            }
            4 => {
                let cur = model.rack(rack).volume;
                model.dispatch(Command::RackVolume {
                    rack,
                    volume: (cur + delta as f32 * step_f).clamp(MIN_VOLUME, MAX_VOLUME),
                });
            }
            5 => {
                let cur = i32::from(model.master_vol());
                let step = if fine { 1 } else { 3 };
                let next = (cur + i32::from(delta) * step).clamp(0, 127) as u8;
                model.dispatch(Command::SetGlobalBusVolume {
                    bus_idx: 2,
                    volume: next,
                });
            }
            _ => {
                model.dispatch(Command::AdjustKnob { col, delta, fine });
            }
        },
        ScreenId::Sequencer => {
            let pattern = model.rack(rack).active_pattern;
            let step = ui.seq_selected_step.min(63);
            let mut data =
                model.track(rack, track).pattern_or_default(pattern).steps[usize::from(step)];
            match col {
                0 => {
                    data.velocity = (data.velocity as i16 + delta).clamp(1, 127) as u8;
                    model.dispatch(Command::SetStepData {
                        rack,
                        track,
                        pattern,
                        step,
                        data,
                    });
                }
                1 => {
                    data.probability = (data.probability as i16 + delta).clamp(0, 100) as u8;
                    model.dispatch(Command::SetStepData {
                        rack,
                        track,
                        pattern,
                        step,
                        data,
                    });
                }
                2 => {
                    data.micro_offset = (data.micro_offset as i16 + delta).clamp(-24, 24) as i8;
                    model.dispatch(Command::SetStepData {
                        rack,
                        track,
                        pattern,
                        step,
                        data,
                    });
                }
                3 => {
                    data.ratchet = (data.ratchet as i16 + delta.signum()).clamp(1, 8) as u8;
                    model.dispatch(Command::SetStepData {
                        rack,
                        track,
                        pattern,
                        step,
                        data,
                    });
                }
                4 => {
                    let cur_len = model.track(rack, track).pattern_length as i16;
                    let next_len = (cur_len + delta.signum())
                        .clamp(MIN_PATTERN_LENGTH as i16, MAX_PATTERN_LENGTH as i16)
                        as u8;
                    model.dispatch(Command::SetTrackPatternLength {
                        rack,
                        track,
                        len: next_len,
                    });
                }
                _ => {
                    let cur = model
                        .track(rack, track)
                        .pattern_or_default(pattern)
                        .swing_pct
                        .unwrap_or(model.swing_pct());
                    let next = (cur as i16 + delta.signum()).clamp(50, 75) as u8;
                    model.dispatch(Command::SetPatternSwing {
                        rack,
                        track,
                        pattern,
                        swing_pct: Some(next),
                    });
                }
            }
        }
        ScreenId::SampleBrowser => {
            let sb = model.sample_browser().clone();
            match col {
                0 => {
                    let cur = if sb.root == BrowserStorageRoot::Usb {
                        1isize
                    } else {
                        0isize
                    };
                    if delta != 0 {
                        let next = ((cur + if delta > 0 { 1 } else { -1 }).rem_euclid(2)) as u8;
                        let root = if next == 1 {
                            BrowserStorageRoot::Usb
                        } else {
                            BrowserStorageRoot::Emmc
                        };
                        if root != sb.root {
                            model.dispatch(Command::SetBrowserStorageRoot(root));
                        }
                    }
                }
                1 => {
                    const ORDERS: [BrowserSortOrder; 5] = [
                        BrowserSortOrder::DirsFirst,
                        BrowserSortOrder::NameAsc,
                        BrowserSortOrder::NameDesc,
                        BrowserSortOrder::DurationAsc,
                        BrowserSortOrder::DurationDesc,
                    ];
                    let idx = ORDERS.iter().position(|&o| o == sb.sort_order).unwrap_or(0);
                    if delta != 0 {
                        let next = if delta > 0 {
                            (idx + 1) % ORDERS.len()
                        } else {
                            (idx + ORDERS.len() - 1) % ORDERS.len()
                        };
                        model.dispatch(Command::SetBrowserSortOrder(ORDERS[next]));
                    }
                }
                2 => {
                    if delta != 0 {
                        model.dispatch(Command::SetBrowserPreviewActive(!sb.preview_active));
                    }
                }
                3 => {
                    if delta != 0 {
                        let cur = sb.target.rack.index() * 16 + sb.target.track.index();
                        let step: isize = if delta > 0 { 1 } else { -1 };
                        let next = ((cur as isize + step).rem_euclid(256)) as usize;
                        model.dispatch(Command::SelectBrowserSoundTarget {
                            rack: RackId::clamped((next / 16) as u8),
                            track: TrackId::clamped((next % 16) as u8),
                        });
                    }
                }
                4 => {
                    let next = (sb.preview_volume + delta as f32 * step_f).clamp(0.0, 1.0);
                    model.dispatch(Command::SetBrowserPreviewVolume(next));
                }
                5 => {
                    let len = sample_browser_filtered_len(&sb);
                    if len > 0 && delta != 0 {
                        let step: isize = if delta > 0 { 1 } else { -1 };
                        let next =
                            (sb.cursor as isize + step).clamp(0, (len - 1) as isize) as usize;
                        model.dispatch(Command::SetBrowserCursor(next));
                    }
                }
                _ => {}
            }
        }
        ScreenId::Sampling => {
            let we = model.wave_edit().clone();
            let total = we.total_frames.max(44_100);
            let cur_end = if we.trim_end > 0 {
                we.trim_end.min(total)
            } else {
                total
            };
            match col {
                0 => {
                    let max_start = cur_end.saturating_sub(1) as isize;
                    let start = (we.trim_start as isize + delta as isize * step_i)
                        .clamp(0, max_start) as usize;
                    if start != we.trim_start {
                        model.dispatch(Command::WaveEditTrim {
                            start,
                            end: cur_end,
                        });
                    }
                }
                1 => {
                    let min_end = we.trim_start.saturating_add(1).min(total) as isize;
                    let end = (cur_end as isize + delta as isize * step_i)
                        .clamp(min_end, total as isize) as usize;
                    if end != cur_end {
                        model.dispatch(Command::WaveEditTrim {
                            start: we.trim_start.min(end),
                            end,
                        });
                    }
                }
                2 => {
                    let pct_step = if fine { 1i32 } else { 5i32 };
                    let cur = i32::from(we.scale_pct);
                    let raw = cur + i32::from(delta.signum()) * pct_step;
                    let wrapped = if raw > i32::from(sp16_model::MAX_WAVE_SCALE_PCT) {
                        i32::from(sp16_model::MIN_WAVE_SCALE_PCT)
                    } else if raw < i32::from(sp16_model::MIN_WAVE_SCALE_PCT) {
                        i32::from(sp16_model::MAX_WAVE_SCALE_PCT)
                    } else {
                        raw
                    };
                    model.dispatch(Command::WaveEditScale(wrapped as u16));
                }
                3 => {
                    let presets = [4u8, 8, 16, 32, 48, 64];
                    let pos = presets
                        .iter()
                        .position(|&p| p == ui.wave_slice_count)
                        .unwrap_or(1);
                    if delta > 0 {
                        ui.wave_slice_count = presets[(pos + 1) % presets.len()];
                    } else if delta < 0 {
                        ui.wave_slice_count = presets[(pos + presets.len() - 1) % presets.len()];
                    }
                }
                4 => {
                    let levels = [1u8, 2, 4, 8];
                    let pos = levels.iter().position(|&z| z == ui.wave_zoom).unwrap_or(0);
                    if delta > 0 {
                        ui.wave_zoom = levels[(pos + 1).min(levels.len() - 1)];
                    } else if delta < 0 {
                        ui.wave_zoom = levels[pos.saturating_sub(1)];
                    }
                }
                5 => {
                    let next = if delta > 0 {
                        next_stretch_mode(we.stretch_mode)
                    } else if delta < 0 {
                        prev_stretch_mode(we.stretch_mode)
                    } else {
                        we.stretch_mode
                    };
                    if next != we.stretch_mode {
                        model.dispatch(Command::WaveEditSetStretchMode(next));
                        model.dispatch(Command::SetTrackStretchMode {
                            rack: we.source_rack,
                            track: we.source_track,
                            mode: next,
                        });
                    }
                }
                _ => {}
            }
        }
        ScreenId::Home if ui.home_mode == HomeViewMode::PerfStrip => {
            let ts = model.touch_strip().clone();
            match col {
                0 => {
                    let idx = TouchStripMode::ALL
                        .iter()
                        .position(|m| *m == ts.mode)
                        .unwrap_or(0);
                    if delta != 0 {
                        let next = if delta > 0 {
                            (idx + 1) % TouchStripMode::ALL.len()
                        } else {
                            (idx + TouchStripMode::ALL.len() - 1) % TouchStripMode::ALL.len()
                        };
                        model.dispatch(Command::SetTouchStripMode(TouchStripMode::ALL[next]));
                    }
                }
                1 => {
                    let pos = (ts.position + delta as f32 * step_f).clamp(0.0, 1.0);
                    model.dispatch(Command::SetTouchStripPosition(pos));
                }
                2 => {
                    if delta != 0 {
                        model.dispatch(Command::SetTouchStripHold(!ts.hold));
                    }
                }
                3 => {
                    if delta != 0 {
                        let mut sc = *model.scale_chord();
                        let idx = ScaleType::ALL
                            .iter()
                            .position(|&s| s == sc.scale)
                            .unwrap_or(0);
                        let next = if delta > 0 {
                            (idx + 1) % ScaleType::ALL.len()
                        } else {
                            (idx + ScaleType::ALL.len() - 1) % ScaleType::ALL.len()
                        };
                        sc.scale = ScaleType::ALL[next];
                        sc.enabled = true;
                        model.dispatch(Command::SetScaleChordConfig(sc));
                    }
                }
                4 => {
                    if delta != 0 {
                        let mut sc = *model.scale_chord();
                        let idx = ChordMode::ALL
                            .iter()
                            .position(|&c| c == sc.chord_mode)
                            .unwrap_or(0);
                        let next = if delta > 0 {
                            (idx + 1) % ChordMode::ALL.len()
                        } else {
                            (idx + ChordMode::ALL.len() - 1) % ChordMode::ALL.len()
                        };
                        sc.chord_mode = ChordMode::ALL[next];
                        sc.enabled = true;
                        model.dispatch(Command::SetScaleChordConfig(sc));
                    }
                }
                5 => {
                    if delta > 0 {
                        if let Some((slot, target)) =
                            ts.user_targets.iter().enumerate().find(|(_, t)| !t.enabled)
                        {
                            let mut enabled = target.clone();
                            enabled.enabled = true;
                            model.dispatch(Command::SetTouchStripUserTarget {
                                slot: slot as u8,
                                target: enabled,
                            });
                        }
                    } else if delta < 0 {
                        if let Some((slot, target)) = ts
                            .user_targets
                            .iter()
                            .enumerate()
                            .rev()
                            .find(|(_, t)| t.enabled)
                        {
                            let mut disabled = target.clone();
                            disabled.enabled = false;
                            model.dispatch(Command::SetTouchStripUserTarget {
                                slot: slot as u8,
                                target: disabled,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        _ => {
            model.dispatch(Command::AdjustKnob { col, delta, fine });
        }
    }
}

fn build_prj_compat_preview(model: &AppModel) -> PrjCompatReport {
    let mut warnings = Vec::new();
    if model.launch_mode() == LaunchMode::Concurrent {
        warnings.push(
            "LaunchMode::Concurrent multi-rack playback downgraded to stock LaunchMode::Exclusive"
                .to_owned(),
        );
    }

    for (r_idx, rack) in model.racks().iter().enumerate() {
        for (slot_idx, slot) in rack.fx_slots.iter().enumerate() {
            if let Some(desc) = slot.descriptor {
                if desc.is_studio() {
                    warnings.push(format!(
                        "R{:02}·FX{}: Studio FX omitted",
                        r_idx + 1,
                        slot_idx + 1
                    ));
                } else if desc.is_plugin() {
                    warnings.push(format!(
                        "R{:02}·FX{}: CLAP plugin omitted",
                        r_idx + 1,
                        slot_idx + 1
                    ));
                }
            }
        }
        for (t_idx, trk) in rack.tracks.iter().enumerate() {
            if !matches!(trk.pattern_length, 16 | 32 | 64) {
                warnings.push(format!(
                    "R{:02}·T{:02}: polymeter length {} mapped to stock {{16,32,64}}",
                    r_idx + 1,
                    t_idx + 1,
                    trk.pattern_length
                ));
            }
            for (slot_idx, slot) in trk.fx_slots.iter().enumerate() {
                if let Some(desc) = slot.descriptor {
                    if slot_idx == 2 {
                        warnings.push(format!(
                            "R{:02}·T{:02}·FX3: omitted (stock supports FX1..FX2)",
                            r_idx + 1,
                            t_idx + 1
                        ));
                    }
                    if desc.is_studio() {
                        warnings.push(format!(
                            "R{:02}·T{:02}·FX{}: Studio FX omitted",
                            r_idx + 1,
                            t_idx + 1,
                            slot_idx + 1
                        ));
                    } else if desc.is_plugin() {
                        warnings.push(format!(
                            "R{:02}·T{:02}·FX{}: CLAP plugin omitted",
                            r_idx + 1,
                            t_idx + 1,
                            slot_idx + 1
                        ));
                    }
                }
            }
        }
    }

    let buses = model.global_buses();
    for (bus_name, slots) in [
        ("SEND A", buses.send_a_fx.as_slice()),
        ("SEND B", buses.send_b_fx.as_slice()),
        ("MASTER", buses.master_fx.as_slice()),
    ] {
        for (slot_idx, slot) in slots.iter().enumerate() {
            if let Some(desc) = slot.descriptor {
                if desc.is_studio() {
                    warnings.push(format!("{bus_name}·FX{}: Studio FX omitted", slot_idx + 1));
                } else if desc.is_plugin() {
                    warnings.push(format!(
                        "{bus_name}·FX{}: CLAP plugin omitted",
                        slot_idx + 1
                    ));
                }
            }
        }
    }

    PrjCompatReport {
        exported_scenes: RACK_COUNT as u8,
        exported_tracks: (RACK_COUNT * TRACK_COUNT) as u16,
        exported_patterns: RACK_COUNT as u16,
        warnings,
    }
}

fn apply_navigate_back(model: &mut AppModel) {
    if model.arm_mute_latch().armed {
        model.dispatch(Command::ArmMuteCancel);
        return;
    }
    if model.active_screen() == ScreenId::Sequencer
        && matches!(
            model.focus().pad_mode,
            PadMode::StepSelect | PadMode::Pattern
        )
    {
        model.dispatch(Command::SetPadMode(PadMode::TrackTrigger));
        return;
    }
    model.dispatch(Command::NavigateBack);
}

fn apply_toggle_arm_mute_latch(model: &mut AppModel) {
    if model.arm_mute_latch().armed {
        if model.arm_mute_latch().has_staged() {
            model.dispatch(Command::ArmMuteCommit);
        } else {
            model.dispatch(Command::ArmMuteCancel);
        }
    } else {
        model.dispatch(Command::ArmMuteEnter);
    }
}

fn apply_toggle_polymeter(model: &mut AppModel) {
    if model.focus().pad_mode == PadMode::StepSelect {
        model.dispatch(Command::SetPadMode(PadMode::TrackTrigger));
    } else {
        if model.active_screen() != ScreenId::Sequencer {
            model.dispatch(Command::SetScreen(ScreenId::Sequencer));
        }
        model.dispatch(Command::SetPadMode(PadMode::StepSelect));
    }
}

fn apply_selector_step(model: &mut AppModel, delta: i8) {
    if delta == 0 {
        return;
    }
    if model.context_sheet().open {
        let max_idx = (ContextAction::ALL.len() - 1) as isize;
        let next =
            (model.context_sheet().selected as isize + delta as isize).clamp(0, max_idx) as usize;
        model.dispatch(Command::SelectContextAction(next));
        return;
    }
    if model.fx_picker().open {
        let picker = *model.fx_picker();
        let entries = model.active_fx_picker_entries();
        if !entries.is_empty() {
            let max_idx = (entries.len() - 1) as isize;
            let next = (picker.selected_index as isize + delta as isize).clamp(0, max_idx) as usize;
            model.dispatch(Command::SetFxPickerSelectedIndex(next));
        }
        return;
    }

    if model.focus().pad_mode == PadMode::Pattern {
        let next = if delta > 0 {
            next_pattern_scope(model.pattern_launch_scope())
        } else {
            match model.pattern_launch_scope() {
                PatternLaunchScope::All => PatternLaunchScope::Track,
                PatternLaunchScope::Rack => PatternLaunchScope::All,
                PatternLaunchScope::Track => PatternLaunchScope::Rack,
            }
        };
        model.dispatch(Command::SetPatternLaunchScope(next));
        return;
    }

    match model.active_screen() {
        ScreenId::TrackView => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let slot = model.track(rack, track).selected_fx_slot;
            let cur = TrackChainNode::from_focus(model.focus().rack_layer, slot);
            let next_idx = (cur.index() as isize + delta as isize).clamp(0, 5) as usize;
            apply_track_chain_node(model, TrackChainNode::from_index(next_idx));
        }
        ScreenId::SampleBrowser => {
            let len = sample_browser_filtered_len(model.sample_browser());
            if len > 0 {
                let next = (model.sample_browser().cursor as isize + delta as isize)
                    .clamp(0, (len - 1) as isize) as usize;
                model.dispatch(Command::SetBrowserCursor(next));
            }
        }
        ScreenId::Arranger => {
            let len = model.arranger().sections.len();
            if len > 0 {
                let next = (model.arranger().active_section as isize + delta as isize)
                    .clamp(0, (len - 1) as isize) as usize;
                model.dispatch(Command::ArrangerSelectSection(next));
            }
        }
        ScreenId::Mixer => match model.mixer_level() {
            MixerLevel::Racks1To16 => {
                let next = (model.focus().focused_rack.get() as i16 + delta as i16).clamp(0, 15);
                model.dispatch(Command::SelectRack(RackId::clamped(next as u8)));
            }
            MixerLevel::RackTracks(_) => {
                let next = (model.focus().selected_track.get() as i16 + delta as i16).clamp(0, 15);
                model.dispatch(Command::SelectTrack(TrackId::clamped(next as u8)));
            }
        },
        _ => {
            if model.rack_layer_view() {
                let next = (model.focus().focused_rack.get() as i16 + delta as i16).clamp(0, 15);
                model.dispatch(Command::SelectRack(RackId::clamped(next as u8)));
            } else {
                let next = (model.focus().selected_track.get() as i16 + delta as i16).clamp(0, 15);
                model.dispatch(Command::SelectTrack(TrackId::clamped(next as u8)));
            }
        }
    }
}

fn apply_selector_push(model: &mut AppModel) {
    if model.context_sheet().open {
        let action = model.context_sheet().selected_action();
        model.dispatch(Command::ExecuteContextAction(action));
        return;
    }
    if model.fx_picker().open {
        let picker = *model.fx_picker();
        let entries = model.active_fx_picker_entries();
        if let Some(entry) = entries.get(picker.selected_index) {
            model.dispatch(Command::AssignFxFromPicker(entry.id));
        }
        return;
    }

    match model.active_screen() {
        ScreenId::TrackView => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let selected_slot = model.track(rack, track).selected_fx_slot;
            let node = TrackChainNode::from_focus(model.focus().rack_layer, selected_slot);
            if let Some(slot) = node.fx_slot() {
                model.dispatch(Command::OpenFxPicker(FxSlotTarget::Track {
                    rack,
                    track,
                    slot,
                }));
            } else if node == TrackChainNode::Src {
                model.dispatch(Command::OpenSampleBrowser { rack, track });
            }
        }
        ScreenId::SampleBrowser => {
            let _ = dispatch_browser_selected_load(model);
        }
        ScreenId::Home => {
            if model.rack_layer_view() {
                model.dispatch(Command::ToggleRackLayerView);
            } else {
                model.dispatch(Command::SetScreen(ScreenId::TrackView));
            }
        }
        ScreenId::Mixer if model.mixer_level() == MixerLevel::Racks1To16 => {
            let rack = model.focus().focused_rack;
            model.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(rack)));
        }
        _ => {}
    }
}

fn apply_surface_action(
    model: &mut AppModel,
    ui: &mut UiState,
    action: SurfaceAction,
    effects: &mut UiEffects,
) {
    match action {
        SurfaceAction::OpenScreen(screen) => {
            dismiss_modal_popups(ui);
            ui.active_drag = None;
            if screen == ScreenId::FxBuses || model.active_screen() == ScreenId::FxBuses {
                clear_xy_fx_overlay(ui);
            }
            if model.active_screen() == ScreenId::TouchCal && screen != ScreenId::TouchCal {
                model.dispatch(Command::AbortTouchCal);
            }
            if model.power_sheet().visible {
                model.dispatch(Command::ClosePowerSheet);
            }
            if model.fx_picker().open {
                model.dispatch(Command::CloseFxPicker);
            }
            if model.context_sheet().open {
                model.dispatch(Command::CloseContextSheet);
            }
            if screen == ScreenId::SampleBrowser {
                let rack = model.focus().focused_rack;
                let track = model.focus().selected_track;
                model.dispatch(Command::OpenSampleBrowser { rack, track });
            } else {
                if screen == ScreenId::Mixer {
                    model.dispatch(Command::SetMixerLevel(MixerLevel::Racks1To16));
                }
                model.dispatch(Command::SetScreen(screen));
            }
        }
        SurfaceAction::ToggleRackLayer => {
            model.dispatch(Command::ToggleRackLayerView);
            if ui.home_mode != HomeViewMode::DualSplit {
                ui.home_mode = if model.rack_layer_view() {
                    HomeViewMode::Racks4x4
                } else {
                    HomeViewMode::Tracks4x4
                };
            }
        }
        SurfaceAction::ToggleSilentTrackMode => {
            let mut next = *model.focus();
            next.pads_silent = !next.pads_silent;
            next.epoch = next.epoch.wrapping_add(1);
            model.dispatch(Command::SetFocus(next));
        }
        SurfaceAction::TogglePolymeterMode => {
            apply_toggle_polymeter(model);
        }
        SurfaceAction::ToggleArmMuteLatch => {
            apply_toggle_arm_mute_latch(model);
        }
        SurfaceAction::ToggleMuteMode => {
            let next_mode = if model.focus().pad_mode == PadMode::Mute {
                PadMode::TrackTrigger
            } else {
                PadMode::Mute
            };
            model.dispatch(Command::SetPadMode(next_mode));
        }
        SurfaceAction::ToggleSliceMode => {
            let next_mode = if model.focus().pad_mode == PadMode::Slice {
                PadMode::TrackTrigger
            } else {
                PadMode::Slice
            };
            model.dispatch(Command::SetPadMode(next_mode));
        }
        SurfaceAction::ToggleScaleMode => {
            let next_mode = if model.focus().pad_mode == PadMode::Chromatic {
                PadMode::TrackTrigger
            } else {
                PadMode::Chromatic
            };
            model.dispatch(Command::SetPadMode(next_mode));
        }
        SurfaceAction::OpenSliceEditor | SurfaceAction::OpenScaleEditor => {
            model.dispatch(Command::SetScreen(ScreenId::TrackView));
        }
        SurfaceAction::TriggerPad { index, .. } => {
            if model.active_screen() == ScreenId::SampleBrowser {
                if let Some(track) = TrackId::new(index) {
                    let rack = model.sample_browser().target.rack;
                    model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
                }
            } else if model.arm_mute_latch().armed {
                let rack_scope = model.rack_layer_view()
                    || (model.active_screen() == ScreenId::Mixer
                        && model.mixer_level() == MixerLevel::Racks1To16);
                if rack_scope {
                    if let Some(rack) = RackId::new(index) {
                        model.dispatch(Command::ArmMuteToggleRack(rack));
                    }
                } else if let Some(track) = TrackId::new(index) {
                    let rack = active_track_rack(model);
                    model.dispatch(Command::ArmMuteToggleTrack(rack, track));
                }
            } else if model.focus().pad_mode == PadMode::Mute {
                let rack_scope = model.rack_layer_view()
                    || (model.active_screen() == ScreenId::Mixer
                        && model.mixer_level() == MixerLevel::Racks1To16);
                if rack_scope {
                    if let Some(rack) = RackId::new(index) {
                        let muted = !model.rack(rack).mute;
                        model.dispatch(Command::RackMute { rack, muted });
                    }
                } else if let Some(track) = TrackId::new(index) {
                    let rack = active_track_rack(model);
                    let muted = !model.track_muted(rack, track);
                    model.dispatch(Command::TrackMute { rack, track, muted });
                }
            } else if model.rack_layer_view() {
                if let Some(rack) = RackId::new(index) {
                    model.dispatch(Command::SelectRack(rack));
                }
            } else if let Some(track) = TrackId::new(index) {
                model.dispatch(Command::SelectTrack(track));
            }
        }
        SurfaceAction::SelectTrack { track } => {
            if model.active_screen() == ScreenId::SampleBrowser {
                let rack = model.sample_browser().target.rack;
                model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
            } else {
                if model.active_screen() == ScreenId::Home
                    && ui.home_mode == HomeViewMode::DualSplit
                    && model.rack_layer_view()
                {
                    model.dispatch(Command::ToggleRackLayerView);
                }
                model.dispatch(Command::SelectTrack(track));
            }
        }
        SurfaceAction::SetRack { rack } => {
            if model.active_screen() == ScreenId::SampleBrowser {
                let track = model.sample_browser().target.track;
                model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
            } else {
                model.dispatch(Command::SelectRack(rack));
                if model.active_screen() == ScreenId::Home
                    && ui.home_mode == HomeViewMode::DualSplit
                    && !model.rack_layer_view()
                {
                    model.dispatch(Command::ToggleRackLayerView);
                }
                if model.active_screen() == ScreenId::Mixer
                    && matches!(model.mixer_level(), MixerLevel::RackTracks(_))
                {
                    model.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(rack)));
                }
            }
        }
        SurfaceAction::SetPadMode(mode) => {
            model.dispatch(Command::SetPadMode(mode));
        }
        SurfaceAction::SetRackLayer(layer) => {
            model.dispatch(Command::SetRackLayer(layer));
        }
        SurfaceAction::ToggleStep { step } => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            match model.focus().pad_mode {
                PadMode::StepSelect => {
                    let len = step
                        .get()
                        .saturating_add(1)
                        .clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH);
                    model.dispatch(Command::SetTrackPatternLength { rack, track, len });
                }
                PadMode::Pattern => {
                    let pattern = step.get().min(MAX_PATTERN_INDEX);
                    model.dispatch(Command::QueuePattern { rack, pattern });
                }
                _ => {
                    let page = model.focus().rack_layer.as_u8() & 0x03;
                    let abs_step = (page * 16).saturating_add(step.get()).min(63);
                    let pattern = model.rack(rack).active_pattern;
                    ui.seq_selected_step = abs_step;
                    model.dispatch(Command::ToggleStep {
                        rack,
                        track,
                        pattern,
                        step: abs_step,
                    });
                }
            }
        }
        SurfaceAction::ToggleMute(target) => match target {
            SoundTarget::Track { rack, track } => {
                if model.arm_mute_latch().armed {
                    model.dispatch(Command::ArmMuteToggleTrack(rack, track));
                } else {
                    let muted = !model.track_muted(rack, track);
                    model.dispatch(Command::TrackMute { rack, track, muted });
                }
            }
            SoundTarget::RackBus { rack } => {
                if model.arm_mute_latch().armed {
                    model.dispatch(Command::ArmMuteToggleRack(rack));
                } else {
                    let muted = !model.rack(rack).mute;
                    model.dispatch(Command::RackMute { rack, muted });
                }
            }
            SoundTarget::SendBus { .. } | SoundTarget::Master => {}
        },
        SurfaceAction::ToggleSolo(target) => match target {
            SoundTarget::Track { rack, track } => {
                let solo = !model.track(rack, track).solo;
                model.dispatch(Command::TrackSolo { rack, track, solo });
            }
            SoundTarget::RackBus { rack } => {
                let solo = !model.rack(rack).solo;
                model.dispatch(Command::RackSolo { rack, solo });
            }
            SoundTarget::SendBus { .. } | SoundTarget::Master => {}
        },
        SurfaceAction::TransportToggle => {
            model.dispatch(Command::TogglePlay);
        }
        SurfaceAction::TransportRestart => {
            if !model.is_playing() {
                model.dispatch(Command::TogglePlay);
            }
        }
        SurfaceAction::TransportStop => {
            model.dispatch(Command::Stop);
        }
        SurfaceAction::GLOBAL_PANIC => {
            model.dispatch(Command::GlobalPanic);
            effects.request_panic = true;
        }
        SurfaceAction::GLOBAL_UNDO => {
            model.dispatch(Command::Undo);
        }
        SurfaceAction::Redo => {
            model.dispatch(Command::Redo);
        }
        SurfaceAction::OPEN_CONTEXT_SHEET => {
            model.dispatch(Command::OpenContextSheet);
        }
        SurfaceAction::ToggleAfsActive => {
            if model.prophet6().owner.is_claimed() {
                let next = !model.prophet6().bypassed;
                model.dispatch(Command::Prophet6SetBypass(next));
            } else {
                let rack = model.focus().focused_rack;
                let track = model.focus().selected_track;
                model.dispatch(Command::Prophet6Claim(Prophet6Owner::Track(rack, track)));
            }
        }
        SurfaceAction::OpenAfsRoutingSheet => {
            model.dispatch(Command::SetScreen(ScreenId::FxBuses));
        }
        SurfaceAction::ResetBoundParam(col) => {
            let was_shift = model.shift_held();
            model.dispatch(Command::SetShiftHeld(true));
            apply_tap_knob_col(model, ui, col);
            model.dispatch(Command::SetShiftHeld(was_shift));
        }
        SurfaceAction::NavigateBack => {
            apply_navigate_back(model);
        }
        SurfaceAction::RequestPowerSheet => {
            model.dispatch(Command::OpenPowerSheet);
        }
        SurfaceAction::RequestStandby => {
            model.dispatch(Command::RequestSafePowerOff);
            effects.write_next_target = Some("poweroff");
            effects.save_config = true;
        }
        SurfaceAction::UsbSafeEject => {
            model.dispatch(Command::StorageLeaseBegin);
        }
        SurfaceAction::AdjustParam {
            param_id, delta, ..
        } => {
            apply_turn_knob(model, ui, (param_id % 6) as u8, delta);
        }
        SurfaceAction::RecordArmToggle => {
            if model.wave_edit().recording {
                model.dispatch(Command::WaveEditStopRecord);
            } else {
                model.dispatch(Command::WaveEditStartRecord);
            }
        }
        SurfaceAction::MotionRecordArmToggle => {
            let rack = model.focus().focused_rack;
            let track = model.focus().selected_track;
            let pattern = model.rack(rack).active_pattern;
            let lane = ui.seq_motion_lane;
            let enabled = !model
                .track(rack, track)
                .pattern_or_default(pattern)
                .motion_enabled[usize::from(lane)];
            model.dispatch(Command::SetMotionLaneEnabled {
                rack,
                track,
                pattern,
                lane,
                enabled,
            });
            ui.seq_submode = SeqSubmode::Motion;
        }
        SurfaceAction::SaveProject => {
            effects.request_project_save = true;
        }
        SurfaceAction::StripModulate { pos, .. } => {
            let norm = (f32::from(pos) / 255.0).clamp(0.0, 1.0);
            model.dispatch(Command::SetTouchStripPosition(norm));
        }
        SurfaceAction::CycleStripMode => {
            let cur = model.touch_strip().mode;
            let next = TouchStripMode::from_u8((cur.as_u8() + 1) % 5);
            model.dispatch(Command::SetTouchStripMode(next));
        }
        SurfaceAction::OpenStripAssignSheet => {
            ui.home_mode = HomeViewMode::PerfStrip;
            model.dispatch(Command::SetScreen(ScreenId::Home));
        }
        SurfaceAction::ToggleStripHold => {
            let next = !model.touch_strip().hold;
            model.dispatch(Command::SetTouchStripHold(next));
        }
        SurfaceAction::ResetStripHold => {
            model.dispatch(Command::SetTouchStripHold(false));
            model.dispatch(Command::SetTouchStripPosition(0.5));
        }
        SurfaceAction::UsbRescan => {
            effects.request_usb_rescan = true;
            effects.request_browser_refresh = true;
        }
    }
}

#[cfg(test)]
mod c20_ui_regressions {
    use super::{
        sample_browser_selected_orig_index, update_ui, ActiveDrag, ConfirmDialogKind,
        CopyTargetKind, DragKind, FxSlotTarget, KeyboardTarget, UiMsg, UiState,
    };
    use crate::HomeViewMode;
    use crate::RectI16;
    use sp16_core::{RackId, ScreenId, SurfaceAction, TrackId};
    use sp16_model::{AppModel, Command, FxCategoryChip, MixerLevel};

    fn open_extra_popup(ui: &mut UiState, idx: usize) {
        match idx {
            0 => ui.open_pitch_range_popup(),
            1 => ui.open_input_sources_popup(),
            2 => ui.open_midi_channels_popup(),
            3 => ui.open_adsr_setting_popup(),
            4 => ui.open_lfo_setting_popup(),
            _ => ui.open_lfo_shape_popup(),
        }
    }

    #[test]
    fn c01_mixer_rack_tracks_knobs_target_displayed_rack() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let r0 = RackId::from_const(0);
        let r3 = RackId::from_const(3);
        let t0 = TrackId::from_const(0);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        // Dispatch the model command directly: `UiMsg::SetMixerLevel` also
        // selects rack `r3`, which would mask the divergence under test.
        // The red-team case is a displayed `RackTracks(r3)` level while
        // `focused_rack` still points at `r0`.
        model.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(r3)));
        model.dispatch(Command::SelectRack(r0));
        assert_eq!(model.mixer_level(), MixerLevel::RackTracks(r3));
        assert_eq!(model.focus().focused_rack, r0);
        model.dispatch(Command::TrackVolume {
            rack: r3,
            track: t0,
            volume: 0.20,
        });
        model.dispatch(Command::TrackVolume {
            rack: r0,
            track: t0,
            volume: 0.45,
        });

        let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: 4 });
        assert!((model.track(r3, t0).volume - 0.30).abs() < 1e-4);
        assert!((model.track(r0, t0).volume - 0.45).abs() < 1e-4);

        let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(true));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TapKnobCol(0));
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(false));
        assert!((model.track(r3, t0).volume - 1.0).abs() < 1e-6);
        assert!((model.track(r0, t0).volume - 0.45).abs() < 1e-4);
    }

    #[test]
    fn c02_open_screen_dismisses_all_popups_and_clears_active_drag() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        ui.keyboard.open = true;
        ui.preset_popup_open = true;
        ui.project_popup_open = true;
        ui.bpm_popup_open = true;
        ui.scale_popup_open = true;
        ui.sidechain_popup_open = true;
        ui.strip_param_popup_open = true;
        ui.copy_popup = Some(CopyTargetKind::Track);
        ui.track_type_popup_open = true;
        ui.slice_grid_popup_open = true;
        ui.motion_param_popup_open = true;
        ui.progress_modal = Some(("RENDERING".to_owned(), 50));
        ui.confirm_dialog = Some(ConfirmDialogKind::DeleteTrack);
        for idx in 0..6 {
            open_extra_popup(&mut ui, idx);
        }
        ui.active_drag = Some(ActiveDrag {
            rect: RectI16::new(0, 0, 44, 40),
            kind: DragKind::RackFader(RackId::from_const(0)),
            last_y: 12,
            down_y: 4,
        });
        assert!(ui.any_modal_open(&model.snapshot()));
        assert!(ui.any_extra_popup_open());

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::Surface(SurfaceAction::OpenScreen(ScreenId::Mixer)),
        );
        assert_eq!(model.active_screen(), ScreenId::Mixer);
        assert!(!ui.keyboard.open);
        assert!(!ui.preset_popup_open);
        assert!(!ui.project_popup_open);
        assert!(!ui.bpm_popup_open);
        assert!(!ui.scale_popup_open);
        assert!(!ui.sidechain_popup_open);
        assert!(!ui.strip_param_popup_open);
        assert!(ui.copy_popup.is_none());
        assert!(!ui.track_type_popup_open);
        assert!(!ui.slice_grid_popup_open);
        assert!(!ui.motion_param_popup_open);
        assert!(ui.progress_modal.is_none());
        assert!(ui.confirm_dialog.is_none());
        assert!(!ui.any_extra_popup_open());
        assert!(ui.active_drag.is_none());
        assert!(!ui.any_modal_open(&model.snapshot()));
    }

    #[test]
    fn c05_navscreen_navigateback_and_close_msg_clear_extra_popups() {
        for idx in 0..6 {
            let mut model = AppModel::new();
            let mut ui = UiState::new();
            open_extra_popup(&mut ui, idx);
            let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
            assert!(!ui.any_extra_popup_open());
        }

        for idx in 0..6 {
            let mut model = AppModel::new();
            let mut ui = UiState::new();
            let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
            open_extra_popup(&mut ui, idx);
            let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
            assert!(!ui.any_extra_popup_open());
            // BACK with an extra popup open dismisses it without navigating.
            assert_eq!(model.active_screen(), ScreenId::Mixer);
        }

        let mut model = AppModel::new();
        let mut ui = UiState::new();
        for idx in 0..6 {
            open_extra_popup(&mut ui, idx);
        }
        assert!(ui.any_extra_popup_open());
        let _ = update_ui(&mut model, &mut ui, UiMsg::CloseExtraPopups);
        assert!(!ui.any_extra_popup_open());
    }

    #[test]
    fn c20_w1_02_open_screen_clears_fx_presets_drawer() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        ui.fx_presets_open = true;
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::Surface(SurfaceAction::OpenScreen(ScreenId::Mixer)),
        );
        assert_eq!(model.active_screen(), ScreenId::Mixer);
        assert!(!ui.fx_presets_open);
    }

    #[test]
    fn c20_w1_03_xy_fx_flags_reset_on_fxbuses_transitions() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenXyFx);
        assert!(ui.xy_fx_open);
        assert!(ui.show_xy_fx);
        assert!(ui.xy_fx_view);
        assert!(ui.xy_fx_active);
        assert!(ui.xy_fx_screen);

        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        assert!(!ui.xy_fx_open);
        assert!(!ui.show_xy_fx);
        assert!(!ui.xy_fx_view);
        assert!(!ui.xy_fx_active);
        assert!(!ui.xy_fx_screen);

        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
        let _ = update_ui(&mut model, &mut ui, UiMsg::ShowXyFx);
        assert!(ui.xy_fx_open);
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::Surface(SurfaceAction::OpenScreen(ScreenId::Sequencer)),
        );
        assert_eq!(model.active_screen(), ScreenId::Sequencer);
        assert!(!ui.xy_fx_open);
        assert!(!ui.show_xy_fx);
        assert!(!ui.xy_fx_view);
        assert!(!ui.xy_fx_active);
        assert!(!ui.xy_fx_screen);

        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::Surface(SurfaceAction::OpenScreen(ScreenId::Home)),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenXyFx);
        assert!(ui.xy_fx_open);
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::Surface(SurfaceAction::OpenScreen(ScreenId::FxBuses)),
        );
        assert_eq!(model.active_screen(), ScreenId::FxBuses);
        assert!(!ui.xy_fx_open);
        assert!(!ui.show_xy_fx);
        assert!(!ui.xy_fx_view);
        assert!(!ui.xy_fx_active);
        assert!(!ui.xy_fx_screen);
    }

    #[test]
    fn c20_w1_04_navigate_back_clears_active_drag() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let rack = RackId::from_const(0);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        ui.active_drag = Some(ActiveDrag {
            rect: RectI16::new(100, 100, 44, 200),
            kind: DragKind::RackFader(rack),
            last_y: 150,
            down_y: 150,
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchMove(sp16_core::TouchPoint::from_f32_clamped(110.0, 120.0)),
        );
        assert!(ui.active_drag.is_some());
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
        assert!(ui.active_drag.is_none());
        let after_back = model.rack(rack).volume;
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchMove(sp16_core::TouchPoint::from_f32_clamped(110.0, 280.0)),
        );
        assert_eq!(model.rack(rack).volume, after_back);
        assert!(ui.active_drag.is_none());
    }

    #[test]
    fn c32_touch_move_and_up_ignore_drags_and_clear_active_drag_while_modal_open() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let rack = RackId::from_const(0);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        let fader_rect = RectI16::new(100, 100, 44, 200);
        let baseline_volume = model.rack(rack).volume;

        ui.active_drag = Some(ActiveDrag {
            rect: fader_rect,
            kind: DragKind::RackFader(rack),
            last_y: 150,
            down_y: 150,
        });
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPowerSheet);
        assert!(ui.active_drag.is_none());

        ui.active_drag = Some(ActiveDrag {
            rect: fader_rect,
            kind: DragKind::RackFader(rack),
            last_y: 150,
            down_y: 150,
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchMove(sp16_core::TouchPoint::from_f32_clamped(110.0, 400.0)),
        );
        assert!(ui.active_drag.is_none());
        assert_eq!(model.rack(rack).volume, baseline_volume);

        ui.active_drag = Some(ActiveDrag {
            rect: fader_rect,
            kind: DragKind::RackFader(rack),
            last_y: 150,
            down_y: 150,
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchUp(sp16_core::TouchPoint::from_f32_clamped(110.0, 400.0)),
        );
        assert!(ui.active_drag.is_none());
        assert_eq!(model.rack(rack).volume, baseline_volume);

        let _ = update_ui(&mut model, &mut ui, UiMsg::PowerCancel);
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenContextSheet);
        assert!(ui.active_drag.is_none());
        let xy_before = *model.xy_fx();
        let xy_rect = RectI16::new(0, 0, 200, 100);

        ui.active_drag = Some(ActiveDrag {
            rect: xy_rect,
            kind: DragKind::XyFxPad,
            last_y: 10,
            down_y: 10,
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchMove(sp16_core::TouchPoint::from_f32_clamped(150.0, 80.0)),
        );
        assert!(ui.active_drag.is_none());
        assert_eq!(*model.xy_fx(), xy_before);

        ui.active_drag = Some(ActiveDrag {
            rect: xy_rect,
            kind: DragKind::XyFxPad,
            last_y: 10,
            down_y: 10,
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchUp(sp16_core::TouchPoint::from_f32_clamped(150.0, 80.0)),
        );
        assert!(ui.active_drag.is_none());
        assert_eq!(*model.xy_fx(), xy_before);
    }

    #[test]
    fn c35_scroll_fx_picker_advances_past_page_zero_on_first_next_tap() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenFxPicker(FxSlotTarget::default()),
        );
        assert!(model.active_fx_picker_entries().len() > 15);
        assert_eq!(model.fx_picker().selected_index, 0);

        let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollFxPicker(1));
        assert_eq!(model.fx_picker().selected_index, 15);
    }

    #[test]
    fn c37_scroll_fx_picker_is_noop_when_single_page() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenFxPicker(FxSlotTarget::default()),
        );
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetFxPickerCategory(FxCategoryChip::Filter),
        );
        let entries = model.active_fx_picker_entries();
        assert!(!entries.is_empty());
        assert!(entries.len() <= 15);
        let selected = 1.min(entries.len() - 1);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectFxPickerIndex(selected));
        assert_eq!(model.fx_picker().selected_index, selected);

        let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollFxPicker(1));
        assert_eq!(model.fx_picker().selected_index, selected);
        let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollFxPicker(-1));
        assert_eq!(model.fx_picker().selected_index, selected);
    }

    #[test]
    fn c35_opening_modal_popup_dismisses_open_extra_popup() {
        let messages = [
            UiMsg::OpenPresetPopup,
            UiMsg::OpenBpmPopup,
            UiMsg::OpenScalePopup,
            UiMsg::OpenProjectPopup,
            UiMsg::OpenSidechainPopup,
            UiMsg::OpenStripParamPopup,
            UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteTrack),
            UiMsg::OpenKeyboard(KeyboardTarget::RenameTrack),
        ];
        for msg in messages {
            let mut model = AppModel::new();
            let mut ui = UiState::new();
            for idx in 0..6 {
                open_extra_popup(&mut ui, idx);
            }
            assert!(ui.any_extra_popup_open());
            let _ = update_ui(&mut model, &mut ui, msg);
            assert!(!ui.any_extra_popup_open());
        }
    }

    #[test]
    fn c36_slow_browser_list_scroll_accumulates_sub_threshold_moves() {
        let mut model = AppModel::new();
        model.dispatch(Command::SetBrowserEntries(vec![
            sp16_model::BrowserEntry::sample("a.wav", "A.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("b.wav", "B.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("c.wav", "C.WAV", 100, 44_100, 2),
        ]));
        model.dispatch(Command::SetBrowserCursor(0));
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSampleBrowser);
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);

        let start = sp16_core::TouchPoint::new_clamped(200, 370);
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(start));
        let drag = ui.active_drag;
        assert!(drag.is_some());
        assert_eq!(drag.map(|d| d.kind), Some(DragKind::BrowserListScroll));

        // First sub-threshold move: no scroll and baseline remains anchored.
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchMove(sp16_core::TouchPoint::new_clamped(200, 360)),
        );
        assert_eq!(model.sample_browser().cursor, 0);
        assert_eq!(ui.active_drag.map(|d| d.last_y), Some(370));

        // Accumulated 19 px delta crosses the threshold and scrolls one row.
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchMove(sp16_core::TouchPoint::new_clamped(200, 351)),
        );
        assert_eq!(model.sample_browser().cursor, 1);
        assert_eq!(ui.active_drag.map(|d| d.last_y), Some(351));
    }

    #[test]
    fn c38_select_clap_track_type_uses_first_empty_fx_slot() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let rack = RackId::from_const(0);
        let track = TrackId::from_const(0);
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack,
                track,
                slot: 0,
            },
            descriptor: sp16_model::FxDescriptorId::STOCK_TAPE_DELAY,
        });

        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(4));
        let slots = model.track(rack, track).fx_slots;
        assert_eq!(
            slots[0].descriptor,
            Some(sp16_model::FxDescriptorId::STOCK_TAPE_DELAY)
        );
        assert!(slots[1].descriptor.is_some_and(|d| d.is_plugin()));
        assert!(slots[2].is_empty());
    }

    #[test]
    fn c38_copy_include_seq_target_toggles_popup_setting() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenCopyPopup(CopyTargetKind::Track),
        );
        let snap = model.snapshot();
        let tel = crate::TelemetrySnapshot::from_snapshot(&snap);
        let plan = crate::view::view_ui(&snap, &tel, &ui);
        let inc_pt = sp16_core::TouchPoint::new_clamped(150, 402);
        assert_eq!(plan.hit_test(inc_pt), Some(UiMsg::ToggleCopyIncludeSeq));

        assert!(ui.copy_target_popup.include_seq);
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(inc_pt));
        assert_eq!(ui.copy_popup, Some(CopyTargetKind::Track));
        assert!(!ui.copy_target_popup.include_seq);
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(inc_pt));
        assert_eq!(ui.copy_popup, Some(CopyTargetKind::Track));
        assert!(ui.copy_target_popup.include_seq);
    }

    #[test]
    fn c38_filtered_sample_browser_scroll_clamps_to_filtered_count() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        model.dispatch(Command::SetScreen(sp16_core::ScreenId::SampleBrowser));
        model.dispatch(Command::SetBrowserEntries(vec![
            sp16_model::BrowserEntry::sample("kick_a.wav", "KICK_A.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_1.wav", "SNARE_1.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_2.wav", "SNARE_2.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_3.wav", "SNARE_3.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_4.wav", "SNARE_4.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_5.wav", "SNARE_5.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("kick_b.wav", "KICK_B.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_6.wav", "SNARE_6.WAV", 100, 44_100, 2),
        ]));
        model.dispatch(Command::SetBrowserSearchQuery("kick".to_owned()));
        model.dispatch(Command::SetBrowserCursor(7));
        assert_eq!(
            super::sample_browser_filtered_len(model.sample_browser()),
            2
        );

        let snap = model.snapshot();
        let tel = crate::TelemetrySnapshot::from_snapshot(&snap);
        let plan = crate::view::view_ui(&snap, &tel, &ui);
        let shows_filtered = plan.commands.iter().any(|cmd| {
            matches!(
                cmd,
                crate::DrawCmd::StyledText { text, .. } | crate::DrawCmd::TextLabel { text, .. }
                    if text == "KICK_A.WAV" || text == "KICK_B.WAV"
            )
        });
        assert!(shows_filtered);

        let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollBrowser(5));
        assert_eq!(model.sample_browser().cursor, 1);
        let snap = model.snapshot();
        let tel = crate::TelemetrySnapshot::from_snapshot(&snap);
        let plan = crate::view::view_ui(&snap, &tel, &ui);
        let still_shows_filtered = plan.commands.iter().any(|cmd| {
            matches!(
                cmd,
                crate::DrawCmd::StyledText { text, .. } | crate::DrawCmd::TextLabel { text, .. }
                    if text == "KICK_A.WAV" || text == "KICK_B.WAV"
            )
        });
        assert!(still_shows_filtered);
    }

    #[test]
    fn c39_filtered_sample_browser_cursor_maps_orig_index_for_highlight_preview_and_load() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        model.dispatch(Command::OpenSampleBrowser {
            rack: r0,
            track: t0,
        });
        model.dispatch(Command::SetBrowserEntries(vec![
            sp16_model::BrowserEntry::sample("kick_a.wav", "KICK_A.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_1.wav", "SNARE_1.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_2.wav", "SNARE_2.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_3.wav", "SNARE_3.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_4.wav", "SNARE_4.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_5.wav", "SNARE_5.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("kick_b.wav", "KICK_B.WAV", 100, 44_100, 2),
            sp16_model::BrowserEntry::sample("snare_6.wav", "SNARE_6.WAV", 100, 44_100, 2),
        ]));
        model.dispatch(Command::SetBrowserSearchQuery("kick".to_owned()));
        model.dispatch(Command::SetBrowserCursor(1));
        assert_eq!(
            sample_browser_selected_orig_index(model.sample_browser()),
            Some(6)
        );

        let snap = model.snapshot();
        let tel = crate::TelemetrySnapshot::from_snapshot(&snap);
        let plan = crate::view::view_ui(&snap, &tel, &ui);
        let selected_kick_b = plan.commands.iter().any(|cmd| {
            matches!(
                cmd,
                crate::DrawCmd::StyledText { text, style, .. }
                    if text == "KICK_B.WAV" && *style == crate::UiTextStyle::BodyStrong
            )
        });
        assert!(selected_kick_b);

        let _ = update_ui(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
        assert_eq!(model.track(r0, t0).sample_id.as_deref(), Some("kick_b.wav"));
        assert_eq!(model.sample_browser().cursor, 1);
    }

    #[test]
    fn c39_select_clap_track_type_does_not_overwrite_full_fx_slots() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let rack = RackId::from_const(0);
        let track = TrackId::from_const(0);
        let descriptors = [
            sp16_model::FxDescriptorId::STOCK_FILTER,
            sp16_model::FxDescriptorId::STOCK_TAPE_DELAY,
            sp16_model::FxDescriptorId::STOCK_REVERB,
        ];
        for (slot, descriptor) in descriptors.iter().copied().enumerate() {
            model.dispatch(Command::AssignFxSlot {
                target: FxSlotTarget::Track {
                    rack,
                    track,
                    slot: slot as u8,
                },
                descriptor,
            });
        }

        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(4));
        let slots = model.track(rack, track).fx_slots;
        for (slot, expected) in descriptors.iter().copied().enumerate() {
            assert_eq!(slots[slot].descriptor, Some(expected));
            assert!(!slots[slot].descriptor.is_some_and(|desc| desc.is_plugin()));
        }
    }

    #[test]
    fn c39_copy_destination_honors_include_seq_for_track_and_rack() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let r0 = RackId::from_const(0);
        let src = TrackId::from_const(0);
        let dst = TrackId::from_const(1);
        model.dispatch(Command::SetTrackSample {
            rack: r0,
            track: src,
            sample_id: Some("kick.wav".to_owned()),
        });
        model.dispatch(Command::SetStepData {
            rack: r0,
            track: src,
            pattern: 0,
            step: 0,
            data: sp16_model::StepData::trigger(100),
        });
        model.dispatch(Command::SetStepData {
            rack: r0,
            track: dst,
            pattern: 0,
            step: 2,
            data: sp16_model::StepData::trigger(90),
        });

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenCopyPopup(CopyTargetKind::Track),
        );
        let snap = model.snapshot();
        let tel = crate::TelemetrySnapshot::from_snapshot(&snap);
        let plan = crate::view::view_ui(&snap, &tel, &ui);
        let shows_on = plan.commands.iter().any(|cmd| {
            matches!(
                cmd,
                crate::DrawCmd::StyledText { text, .. } if text == "INCLUDE SEQ: ON"
            )
        });
        assert!(shows_on);

        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(1));
        assert_eq!(model.track(r0, dst).sample_id.as_deref(), Some("kick.wav"));
        assert!(model.track(r0, dst).pattern_or_default(0).steps[0].active);
        assert!(!model.track(r0, dst).pattern_or_default(0).steps[2].active);

        let dst_off = TrackId::from_const(2);
        model.dispatch(Command::SetStepData {
            rack: r0,
            track: dst_off,
            pattern: 0,
            step: 3,
            data: sp16_model::StepData::trigger(70),
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenCopyPopup(CopyTargetKind::Track),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleCopyIncludeSeq);
        let snap = model.snapshot();
        let tel = crate::TelemetrySnapshot::from_snapshot(&snap);
        let plan = crate::view::view_ui(&snap, &tel, &ui);
        let shows_off = plan.commands.iter().any(|cmd| {
            matches!(
                cmd,
                crate::DrawCmd::StyledText { text, .. } if text == "INCLUDE SEQ: OFF"
            )
        });
        assert!(shows_off);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(2));
        assert!(model.track(r0, dst_off).pattern_or_default(0).steps[3].active);
        assert!(!model.track(r0, dst_off).pattern_or_default(0).steps[0].active);

        let dst_rack = RackId::from_const(2);
        model.dispatch(Command::SetStepData {
            rack: dst_rack,
            track: dst,
            pattern: 0,
            step: 4,
            data: sp16_model::StepData::trigger(80),
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(2));
        assert!(model.track(dst_rack, dst).pattern_or_default(0).steps[0].active);
        assert!(!model.track(dst_rack, dst).pattern_or_default(0).steps[4].active);
    }

    #[test]
    fn c39_open_bpm_or_scale_popup_closes_fx_presets_drawer() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        ui.fx_presets_open = true;
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenBpmPopup);
        assert!(ui.bpm_popup_open);
        assert!(!ui.fx_presets_open);

        ui.fx_presets_open = true;
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenScalePopup);
        assert!(ui.scale_popup_open);
        assert!(!ui.fx_presets_open);
    }

    #[test]
    fn bm04_dualsplit_toggle_rack_layer_keeps_dualsplit_and_switches_selector_target() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        assert_eq!(model.active_screen(), ScreenId::Home);
        assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
        assert!(!model.rack_layer_view());

        // Initially Tracks 4x4 is focused: SelectorStep moves selected_track.
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(2));
        assert_eq!(model.focus().selected_track, TrackId::from_const(2));
        assert_eq!(model.focus().focused_rack, RackId::from_const(0));

        // Toggling rack_layer_view in DualSplit keeps DualSplit and focuses Racks 4x4.
        let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleRackLayerView);
        assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
        assert!(model.rack_layer_view());

        // Visual focus indicator highlights left Racks pane (x=6) with 2px ACCENT_BLUE border & header.
        let snap_racks = model.snapshot();
        let tel_racks = crate::TelemetrySnapshot::from_snapshot(&snap_racks);
        let plan_racks = crate::view::view_ui(&snap_racks, &tel_racks, &ui);
        assert!(plan_racks.commands.iter().any(|cmd| matches!(
            cmd,
            crate::DrawCmd::StrokeRoundedRect { rect, stroke_width: 2, color, .. }
                if rect.x == 6 && *color == crate::theme::ACCENT_BLUE
        )));
        assert!(plan_racks.commands.iter().any(|cmd| matches!(
            cmd,
            crate::DrawCmd::StyledText { rect, color, .. }
                if rect.x == 14 && *color == crate::theme::ACCENT_BLUE
        )));

        // SelectorStep now navigates focused_rack (R01..R16) while selected_track stays unchanged.
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(3));
        assert_eq!(model.focus().focused_rack, RackId::from_const(3));
        assert_eq!(model.focus().selected_track, TrackId::from_const(2));

        // SurfaceAction::ToggleRackLayer toggles back to Tracks while staying in DualSplit.
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::Surface(SurfaceAction::ToggleRackLayer),
        );
        assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
        assert!(!model.rack_layer_view());

        // Visual focus indicator now highlights right Tracks pane (x=404) with 2px ACCENT_BLUE border & header.
        let snap_tracks = model.snapshot();
        let tel_tracks = crate::TelemetrySnapshot::from_snapshot(&snap_tracks);
        let plan_tracks = crate::view::view_ui(&snap_tracks, &tel_tracks, &ui);
        assert!(plan_tracks.commands.iter().any(|cmd| matches!(
            cmd,
            crate::DrawCmd::StrokeRoundedRect { rect, stroke_width: 2, color, .. }
                if rect.x == 404 && *color == crate::theme::ACCENT_BLUE
        )));
        assert!(plan_tracks.commands.iter().any(|cmd| matches!(
            cmd,
            crate::DrawCmd::StyledText { rect, color, .. }
                if rect.x == 412 && *color == crate::theme::ACCENT_BLUE
        )));

        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
        assert_eq!(model.focus().selected_track, TrackId::from_const(3));
        assert_eq!(model.focus().focused_rack, RackId::from_const(3));

        // Explicit SetHomeViewMode(Racks4x4) zooms to Racks with rack_layer_view=true,
        // and SetHomeViewMode(DualSplit) preserves rack_layer_view=true.
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetHomeViewMode(HomeViewMode::Racks4x4),
        );
        assert_eq!(ui.home_mode, HomeViewMode::Racks4x4);
        assert!(model.rack_layer_view());

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetHomeViewMode(HomeViewMode::DualSplit),
        );
        assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
        assert!(model.rack_layer_view());
    }

    #[test]
    fn bm04_dualsplit_tapping_rack_or_track_cell_switches_selector_focus_plane() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
        assert!(!model.rack_layer_view());

        // Tapping a Rack cell in DualSplit focuses Racks 4x4 while staying in DualSplit.
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectMiniRack(RackId::from_const(4)),
        );
        assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
        assert!(model.rack_layer_view());
        assert_eq!(model.focus().focused_rack, RackId::from_const(4));

        // SelectorStep now moves focused_rack.
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(2));
        assert_eq!(model.focus().focused_rack, RackId::from_const(6));
        assert_eq!(model.focus().selected_track, TrackId::from_const(0));

        // Tapping a Track cell in DualSplit (TapMatrixCell) focuses Tracks 4x4 while staying in DualSplit.
        let _ = update_ui(&mut model, &mut ui, UiMsg::TapMatrixCell(5));
        assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
        assert!(!model.rack_layer_view());
        assert_eq!(model.focus().selected_track, TrackId::from_const(5));
        assert_eq!(model.focus().focused_rack, RackId::from_const(6));

        // SelectorStep now moves selected_track.
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(2));
        assert_eq!(model.focus().selected_track, TrackId::from_const(7));
        assert_eq!(model.focus().focused_rack, RackId::from_const(6));

        // Explicit UiMsg::SelectTrack also focuses Tracks when rack_layer_view is true in DualSplit.
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectMiniRack(RackId::from_const(1)),
        );
        assert!(model.rack_layer_view());
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectTrack(TrackId::from_const(3)),
        );
        assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
        assert!(!model.rack_layer_view());
        assert_eq!(model.focus().selected_track, TrackId::from_const(3));
    }
}
