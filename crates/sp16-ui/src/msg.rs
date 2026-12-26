//! Pure Elm/TEA messages (`UiMsg`), side-effect descriptors (`UiEffects`),
//! and state transition reducer (`update`).

use sp16_core::{
    PadMode, RackId, RackLayer, RawTouchSample, ScreenId, SoundTarget, SurfaceAction, TouchPoint,
    TrackId, RACK_COUNT, TRACK_COUNT,
};
use sp16_model::{
    AlsaBufferFrames, AppModel, Command, ContextAction, FxCategoryChip, FxDescriptorId,
    FxPickerTab, FxSlotTarget, HeaderTelemetryMode, LaunchMode, MixerLevel, OutputRoute,
    PatternLaunchScope, PrjCompatReport, Prophet6Owner, Prophet6State, TouchCalState, UtilityTab,
    MAX_PATTERN_INDEX, MAX_PATTERN_LENGTH, MAX_SECTION_BARS, MAX_VOLUME, MIN_PATTERN_LENGTH,
    MIN_SECTION_BARS, MIN_VOLUME, PROPHET6_PARAM_COUNT, TRACK_FX_SLOT_COUNT,
};

/// Declarative host side effects returned by pure `update()`.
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

/// Pure Elm/TEA message space covering resistive touch, hardware surface actions,
/// persistent chrome navigation, M1 workflows (`WF-04..WF-12`), utility settings,
/// touch calibration, and power sheet.
#[derive(Copy, Clone, PartialEq, Debug)]
pub enum UiMsg {
    // --- M0 Core & Platform Messages (preserved 100%) ---
    TouchDown(TouchPoint),
    Surface(SurfaceAction),
    NavScreen(ScreenId),
    SelectMiniRack(RackId),
    TapMatrixCell(u8),
    ToggleRackLayerView,
    SetRackLayerView(bool),
    TogglePlay,
    SelectTrack(TrackId),
    ToggleTrackMute(TrackId),
    SelectUtilityTab(UtilityTab),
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

    // --- M1 Live Kit-Build SampleBrowser (WF-04, WF-06, INV-V3-09/10) ---
    OpenSampleBrowser,
    SelectBrowserTarget {
        rack: RackId,
        track: TrackId,
    },
    SelectBrowserCursor(usize),
    ScrollBrowser(i8),
    ToggleBrowserPreview,
    BrowserLoadSelected,

    // --- M1 2-Level Mixer & Arm Mute Latch (WF-05, WF-10, WF-11, WF-12, INV-V3-14) ---
    SetMixerLevel(MixerLevel),
    ToggleRackMute(RackId),
    ToggleRackSolo(RackId),
    ToggleTrackSolo(TrackId),
    AdjustRackVolume {
        rack: RackId,
        delta_pct: i8,
    },
    AdjustTrackVolume {
        track: TrackId,
        delta_pct: i8,
    },
    CycleTrackOutputRoute(TrackId),
    ToggleArmMuteLatch,
    ArmMuteCommit,
    ArmMuteCancel,

    // --- M1 Sequencer, Polymeter & 3-Scope Pattern Launch (WF-08, WF-10, WF-11) ---
    SetSequencerPage(u8),
    SetPatternLaunchScope(PatternLaunchScope),
    CyclePatternLaunchScope,
    QueuePattern(u8),
    CommitQueuedPatterns,
    SetTrackPatternLength(u8),
    AdjustTrackPatternLength(i8),
    TogglePolymeterBanner,
    SetPatternHold(bool),

    // --- M2 Arranger 4x4 Visual Rack Mask (WF-14, INV-V3-11) ---
    ArrangerAddSection,
    ArrangerRemoveSection(usize),
    ArrangerSelectSection(usize),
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
    ArrangerCycleRackPattern {
        section: usize,
        rack: RackId,
    },
    ArrangerTogglePlayingSong,

    // --- M2 Live Sampling & Wave Edit (WF-15) ---
    WaveEditToggleRecord,
    WaveEditStopRecord,
    WaveEditToggleResample,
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
    WaveEditScale(u16),
    WaveEditScaleStep(i16),

    // --- M2 Prophet-6 AFS Exclusive Arbitration (WF-16, ERR-11) ---
    Prophet6Claim(Prophet6Owner),
    Prophet6Release,
    Prophet6ToggleBypass,
    Prophet6AdjustParam {
        index: u8,
        delta: i16,
    },

    // --- M2 1-Hand Context Action Sheet & Global Undo/Panic (WF-17) ---
    OpenContextSheet,
    CloseContextSheet,
    SelectContextAction(usize),
    ExecuteContextAction(ContextAction),
    GlobalUndo,
    GlobalRedo,
    GlobalPanic,

    // --- M2 Pro DJ Link & MIDI Settings (WF-17) ---
    SetProDjLinkEnabled(bool),
    SetSyncGuard(bool),
    SetStageLock(bool),
    SetMidiDinIn(bool),
    SetMidiDinOut(bool),
    SetMidiUsbBIn(bool),
    SetMidiUsbBOut(bool),
    SetMidiClockTx(bool),
    SetMidiClockRx(bool),

    // --- M3 Pioneer .prj Interop, StorageLease & Prophet-6 Calibration (WF-18) ---
    ToggleLaunchMode,
    StorageLeaseBegin,
    StorageLeaseAdvance,
    StorageLeaseReturnLive,
    RequestPrjImport,
    RequestPrjExport,
    RunProphet6Calibration {
        lag_samples: u16,
        signed_corr: f32,
        polarity_ok: bool,
    },
}

/// Pure Elm/TEA reducer transforming `AppModel` in response to `UiMsg`.
pub fn update(model: &mut AppModel, msg: UiMsg) -> UiEffects {
    match msg {
        UiMsg::TouchDown(pt) => {
            let plan = crate::view(&model.snapshot());
            let Some(action) = plan.hit_test(pt) else {
                return UiEffects::default();
            };
            // Guard against recursive TouchDown if a caller ever constructed one.
            if matches!(action, UiMsg::TouchDown(_)) {
                return UiEffects::default();
            }
            apply_direct(model, action)
        }
        other => apply_direct(model, other),
    }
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

fn apply_direct(model: &mut AppModel, msg: UiMsg) -> UiEffects {
    let mut effects = UiEffects::default();

    match msg {
        UiMsg::TouchDown(_) | UiMsg::NoOp => {}
        UiMsg::Surface(action) => apply_surface_action(model, action, &mut effects),
        UiMsg::NavScreen(screen) => {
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
                model.dispatch(Command::SetScreen(screen));
            }
        }
        UiMsg::SelectMiniRack(rack) => {
            if model.active_screen() == ScreenId::SampleBrowser {
                let track = model.sample_browser().target.track;
                model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
            } else {
                model.dispatch(Command::SelectRack(rack));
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
        }
        UiMsg::SetRackLayerView(enabled) => {
            if model.rack_layer_view() != enabled {
                model.dispatch(Command::ToggleRackLayerView);
            }
        }
        UiMsg::TogglePlay => {
            model.dispatch(Command::TogglePlay);
        }
        UiMsg::SelectTrack(track) => {
            if model.active_screen() == ScreenId::SampleBrowser {
                let rack = model.sample_browser().target.rack;
                model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
            } else {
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
            model.dispatch(Command::SetBufferFrames(frames));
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
            if model.shift_held() {
                if model.active_screen() == ScreenId::FxBuses
                    && (col as usize) < PROPHET6_PARAM_COUNT
                {
                    if let Some(def) = Prophet6State::default_param(col) {
                        model.dispatch(Command::Prophet6SetParam {
                            index: col,
                            value: def,
                        });
                    }
                } else {
                    model.dispatch(Command::ResetKnobToDefault(col));
                }
            }
        }
        UiMsg::TurnKnob { col, delta } => {
            let fine = model.shift_held();
            if model.active_screen() == ScreenId::FxBuses && (col as usize) < PROPHET6_PARAM_COUNT {
                if let Some(cur) = model.prophet6().param(col) {
                    let step = if fine { 0.005 } else { 0.02 };
                    let next = (cur + (delta as f32) * step).clamp(0.0, 1.0);
                    model.dispatch(Command::Prophet6SetParam {
                        index: col,
                        value: next,
                    });
                }
            } else {
                model.dispatch(Command::AdjustKnob { col, delta, fine });
            }
        }
        UiMsg::SetShift(held) => {
            model.dispatch(Command::SetShiftHeld(held));
        }
        UiMsg::NavigateBack => {
            apply_navigate_back(model);
        }
        UiMsg::ClearToast => {
            model.dispatch(Command::ClearToast);
        }

        // --- M1 Track View & Unified FxPickerSheet ---
        UiMsg::SelectTrackChainNode(node) => {
            apply_track_chain_node(model, node);
        }
        UiMsg::SelectTrackFxSlot(slot) => {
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
            let picker = *model.fx_picker();
            let entries = model.active_fx_picker_entries();
            if !entries.is_empty() {
                let max_idx = entries.len() - 1;
                let step = (delta_pages as isize) * 8;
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

        // --- M1 Live Kit-Build SampleBrowser ---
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
            let len = model.sample_browser().entries.len();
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
            model.dispatch(Command::BrowserLoadSelected);
        }

        // --- M1 2-Level Mixer & Arm Mute Latch ---
        UiMsg::SetMixerLevel(level) => {
            if let MixerLevel::RackTracks(rack) = level {
                model.dispatch(Command::SelectRack(rack));
            }
            model.dispatch(Command::SetMixerLevel(level));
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

        // --- M1 Sequencer, Polymeter & Pattern Launch Scope ---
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

        // --- M2 Arranger 4x4 Visual Rack Mask (WF-14, INV-V3-11) ---
        UiMsg::ArrangerAddSection => {
            model.dispatch(Command::ArrangerAddSection);
        }
        UiMsg::ArrangerRemoveSection(section) => {
            model.dispatch(Command::ArrangerRemoveSection(section));
        }
        UiMsg::ArrangerSelectSection(section) => {
            model.dispatch(Command::ArrangerSelectSection(section));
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
            let next = !model.arranger().playing_song;
            model.dispatch(Command::ArrangerSetPlayingSong(next));
        }

        // --- M2 Live Sampling & Wave Edit (WF-15) ---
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
        UiMsg::WaveEditToggleResample => {
            let next = !model.wave_edit().resample_armed;
            model.dispatch(Command::WaveEditSetResampleArmed(next));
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
            let span = end.saturating_sub(start).max(8);
            let markers: Vec<usize> = (0..8usize).map(|i| start + (span * i) / 8).collect();
            model.dispatch(Command::WaveEditAutoSlice(markers));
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

        // --- M2 Prophet-6 AFS Exclusive Arbitration (WF-16, ERR-11) ---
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

        // --- M2 1-Hand Context Action Sheet & Global Undo/Panic (WF-17) ---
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

        // --- M2 Pro DJ Link & MIDI Settings (WF-17) ---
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

        // --- M3 Pioneer .prj Interop, StorageLease & Prophet-6 Calibration (WF-18) ---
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
                // Fail-closed under stage_lock via model's destructive load guard (sets toast + error).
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
    }

    effects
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
            let len = model.sample_browser().entries.len();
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
            model.dispatch(Command::BrowserLoadSelected);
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

fn apply_surface_action(model: &mut AppModel, action: SurfaceAction, effects: &mut UiEffects) {
    match action {
        SurfaceAction::OpenScreen(screen) => {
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
                // INV-V3-09/10 / WF-04/WF-06: PAD 1..16 updates SoundTarget.track live WITHOUT closing browser.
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
                model.dispatch(Command::SelectTrack(track));
            }
        }
        SurfaceAction::SetRack { rack } => {
            if model.active_screen() == ScreenId::SampleBrowser {
                // INV-V3-09/10: HOLD SCENE + Pad R updates SoundTarget.rack live WITHOUT closing browser.
                let track = model.sample_browser().target.track;
                model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
            } else {
                model.dispatch(Command::SelectRack(rack));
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
                _ => {}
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
            if model.active_screen() == ScreenId::FxBuses && (col as usize) < PROPHET6_PARAM_COUNT {
                if let Some(def) = Prophet6State::default_param(col) {
                    model.dispatch(Command::Prophet6SetParam {
                        index: col,
                        value: def,
                    });
                }
            } else {
                model.dispatch(Command::ResetKnobToDefault(col));
            }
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
        SurfaceAction::AdjustParam { .. }
        | SurfaceAction::RecordArmToggle
        | SurfaceAction::MotionRecordArmToggle
        | SurfaceAction::SaveProject
        | SurfaceAction::StripModulate { .. }
        | SurfaceAction::CycleStripMode
        | SurfaceAction::OpenStripAssignSheet
        | SurfaceAction::ToggleStripHold
        | SurfaceAction::ResetStripHold
        | SurfaceAction::UsbRescan => {}
    }
}
