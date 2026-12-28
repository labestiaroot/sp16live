//! PR #16 Wave 4 exhaustive executable coverage for `sp16-model` project model domain
//! sanitization/clamping/undo and `.sixteen` CBOR v2 bundle WAL edge cases.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_model::{
    encode_cbor, AdsrConfig, AlsaBufferFrames, AppModel, ArmMuteLatchState, ArrangerSection,
    ArrangerState, AtomicFs, BrowserEntry, BrowserSortOrder, BrowserStorageRoot, BundleError,
    CborValue, Command, ContextAction, FaultHook, FixedFreeSpaceChecker, FreeSpaceGuard,
    FxDescriptorId, FxPreset, FxSlotTarget, GlobalBusesModel, HeaderTelemetryMode, LfoConfig,
    LfoDest, LfoMode, LfoShape, MidiConfig, MidiControllerProfile, MidiTrackConfig, MixerLevel,
    ModMatrixSlot, ModSource, OfflineRenderConfig, PatternLaunchScope, PresetEntry, PresetError,
    PresetStore, ProDjLinkConfig, ProjectBrowserAction, ProjectBrowserEntry, ProjectFormat,
    Prophet6Owner, RackModel, RecoveryOutcome, RenderBitDepth, RenderMode, RenderTailMode,
    SampleBrowserState, ScaleChordConfig, ScaleType, SoundTarget, StepData, StepKind, StretchMode,
    TouchStripConfig, TouchStripMode, TouchStripTarget, TrackModel, TrackPatternData,
    TrigCondition, UtilityTab, WaveEditState, DEFAULT_PATTERN_LENGTH, DEFAULT_WAVE_SCALE_PCT,
    EMMC_MIN_FREE_BYTES, MAX_BACKLIGHT_LEVEL, MAX_BPM_X100, MAX_PATTERN_LENGTH, MAX_SWING_PCT,
    MAX_VOLUME, MAX_WAVE_SCALE_PCT, MIN_BACKLIGHT_LEVEL, MIN_BPM_X100, MIN_LED_DIMMER,
    MIN_PATTERN_LENGTH, MIN_WAVE_SCALE_PCT, STEPS_PER_PATTERN, UNDO_COALESCE_WINDOW_MS,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

trait TestUnwrap<T> {
    fn test(self, ctx: &str) -> Result<T, String>;
}

impl<T> TestUnwrap<T> for Option<T> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Some(v) => Ok(v),
            None => Err(format!("expected Some: {ctx}")),
        }
    }
}

impl<T, E: std::fmt::Debug> TestUnwrap<T> for Result<T, E> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(format!("expected Ok: {ctx}: {e:?}")),
        }
    }
}

fn make_temp_dir(tag: &str) -> Result<PathBuf, String> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("sp16_w4_model_{tag}_{}_{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("create temp dir {tag}: {e}"))?;
    Ok(dir)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {dst:?}: {e}"))?;
    let entries = fs::read_dir(src).map_err(|e| format!("read_dir {src:?}: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&from).map_err(|e| format!("meta {from:?}: {e}"))?;
        if meta.file_type().is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| format!("copy {from:?}: {e}"))?;
        }
    }
    Ok(())
}

fn free_space_1g() -> AtomicFs {
    AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(1_024 * 1024 * 1024)),
    )
}

#[test]
fn project_domain_sanitization_clamping_and_bounded_types() -> Result<(), String> {
    // finite_clamp and bus volume linearization.
    assert_eq!(sp16_model::finite_clamp(f32::NAN, 0.0, 2.0, 1.0), 1.0);
    assert_eq!(sp16_model::finite_clamp(f32::INFINITY, -1.0, 1.0, 0.0), 0.0);
    assert_eq!(sp16_model::finite_clamp(-9.0, 0.0, 2.0, 1.0), 0.0);
    assert_eq!(sp16_model::finite_clamp(9.0, 0.0, 2.0, 1.0), 2.0);
    let unity = sp16_model::bus_vol_u8_to_linear(sp16_model::DEFAULT_BUS_VOL);
    assert!((unity - 1.0).abs() < 1e-5);
    assert_eq!(sp16_model::linear_to_bus_vol_u8(1.0), 100);
    assert_eq!(sp16_model::linear_to_bus_vol_u8(0.0), 0);

    // StepData/StepKind/TrigCondition edge sanitization.
    assert_eq!(StepKind::from_u8(0), StepKind::Off);
    for kind in [
        StepKind::Off,
        StepKind::Trigger,
        StepKind::Accent,
        StepKind::Tie,
        StepKind::Skip,
    ] {
        assert_eq!(StepKind::from_u8(kind.as_u8()), kind);
    }
    for cond in [
        TrigCondition::Always,
        TrigCondition::Fill,
        TrigCondition::NotFill,
        TrigCondition::Pre,
        TrigCondition::NotPre,
        TrigCondition::Nei,
        TrigCondition::NotNei,
        TrigCondition::First,
        TrigCondition::Ratio { num: 3, den: 4 },
    ] {
        let (kind, num, den) = cond.to_code();
        assert_eq!(TrigCondition::from_code(kind, num, den), cond);
    }
    assert_eq!(
        TrigCondition::Ratio { num: 99, den: 0 }.sanitized(),
        TrigCondition::Ratio { num: 1, den: 1 }
    );
    assert_eq!(
        TrigCondition::Ratio { num: 0, den: 99 }.sanitized(),
        TrigCondition::Ratio { num: 1, den: 8 }
    );
    assert_eq!(TrigCondition::from_code(200, 1, 1), TrigCondition::Always);

    let dirty = StepData {
        active: true,
        kind: StepKind::Off,
        velocity: 0,
        probability: 250,
        micro_offset: 100,
        ratchet: 99,
        pitch: -100,
        gate_ticks: 0,
        p_locks: [
            Some(f32::NAN),
            Some(-2.0),
            Some(9.0),
            Some(0.25),
            None,
            Some(f32::INFINITY),
        ],
        condition: TrigCondition::Ratio { num: 8, den: 3 },
    }
    .sanitized();
    assert_eq!(dirty.kind, StepKind::Trigger);
    assert_eq!(dirty.velocity, 1);
    assert_eq!(dirty.probability, 100);
    assert_eq!(dirty.micro_offset, 24);
    assert_eq!(dirty.ratchet, 8);
    assert_eq!(dirty.pitch, -24);
    assert_eq!(dirty.gate_ticks, 1);
    assert_eq!(dirty.p_locks[0], Some(0.5));
    assert_eq!(dirty.p_locks[1], Some(0.0));
    assert_eq!(dirty.p_locks[2], Some(1.0));
    assert_eq!(dirty.p_locks[5], Some(0.5));
    assert_eq!(dirty.condition, TrigCondition::Ratio { num: 3, den: 3 });
    let mut inactive = StepData::trigger(90);
    inactive.active = false;
    inactive.kind = StepKind::Accent;
    assert_eq!(inactive.sanitized().kind, StepKind::Off);
    assert!(StepData::empty().is_default_empty());
    assert_eq!(StepData::trigger(0).velocity, 1);
    assert_eq!(StepData::trigger(255).velocity, 127);

    // TrackPatternData Euclidean generation, swing/length/motion & clear.
    let mut pat = TrackPatternData::new();
    assert!(pat.is_default_empty());
    pat.apply_euclidean(5, 16, 1, 110);
    assert_eq!(pat.length, 16);
    assert_eq!(pat.active_step_count(), 5);
    pat.apply_euclidean(0, 0, 200, 0);
    assert_eq!(pat.length, MIN_PATTERN_LENGTH);
    assert_eq!(pat.active_step_count(), 0);
    pat.apply_euclidean(99, 255, 255, 255);
    assert_eq!(pat.length, MAX_PATTERN_LENGTH);
    assert_eq!(pat.active_step_count(), usize::from(MAX_PATTERN_LENGTH));
    assert_eq!(pat.steps[0].velocity, 127);
    pat.motion_lanes[0][3] = 200;
    pat.motion_enabled[0] = true;
    pat.swing_pct = Some(40);
    assert!(!pat.is_default_empty());
    pat.clear();
    assert_eq!(pat.length, MAX_PATTERN_LENGTH);
    assert_eq!(pat.active_step_count(), 0);
    assert!(pat.motion_enabled.iter().all(|&e| !e));
    assert!(pat.swing_pct.is_none());
    pat.length = DEFAULT_PATTERN_LENGTH;
    assert!(pat.is_default_empty());

    // TrackModel/RackModel/GlobalBusesModel defaults and accessors.
    let mut trk = TrackModel::new(17);
    assert!(trk.pattern(1).is_none());
    assert!(trk.pattern_or_default(99).is_default_empty());
    assert_eq!(trk.pattern_mut(2).length, DEFAULT_PATTERN_LENGTH);
    assert!(trk.pattern(2).is_some());
    trk.clear_pattern(2);
    assert!(trk.pattern(2).is_none());
    trk.set_gain_milli(5_000);
    assert_eq!(trk.gain_milli(), 2_000);
    assert_eq!(trk.volume, MAX_VOLUME);
    let rack = RackModel::new(0);
    assert_eq!(rack.name, "R01");
    assert_eq!(rack.tracks.len(), TRACK_COUNT);
    let buses = GlobalBusesModel::new();
    assert_eq!(buses, GlobalBusesModel::default());

    // ADSR/LFO/ModMatrix/TouchStrip/OfflineRenderConfig sanitization.
    let adsr = AdsrConfig {
        attack_ms: f32::NAN,
        hold_ms: -5.0,
        decay_ms: f32::INFINITY,
        sustain: 2.0,
        release_ms: 99_999.0,
        curve: -9.0,
        ..AdsrConfig::default()
    }
    .sanitized();
    assert_eq!(adsr.attack_ms, 0.0);
    assert_eq!(adsr.hold_ms, 0.0);
    assert_eq!(adsr.decay_ms, 250.0);
    assert_eq!(adsr.sustain, 1.0);
    assert_eq!(adsr.release_ms, 10_000.0);
    assert_eq!(adsr.curve, -1.0);
    let adsr_hi = AdsrConfig {
        attack_ms: f32::INFINITY,
        hold_ms: 99_999.0,
        decay_ms: -1.0,
        sustain: f32::NAN,
        release_ms: f32::NAN,
        curve: 9.0,
        ..AdsrConfig::default()
    }
    .sanitized();
    assert_eq!(adsr_hi.attack_ms, 0.0);
    assert_eq!(adsr_hi.hold_ms, 10_000.0);
    assert_eq!(adsr_hi.decay_ms, 0.0);
    assert_eq!(adsr_hi.sustain, 1.0);
    assert_eq!(adsr_hi.release_ms, 60.0);
    assert_eq!(adsr_hi.curve, 1.0);

    let lfo = LfoConfig {
        shape: LfoShape::Square,
        mode: LfoMode::Sync,
        sync: true,
        rate_hz: f32::NAN,
        sync_div: 200,
        depth: 9.0,
        dest: LfoDest::Cutoff,
        phase_deg: 725,
        ..LfoConfig::default()
    }
    .sanitized();
    assert_eq!(lfo.shape, LfoShape::Square);
    assert_eq!(lfo.mode, LfoMode::Sync);
    assert_eq!(lfo.rate_hz, 2.0);
    assert_eq!(lfo.sync_div, 15);
    assert_eq!(lfo.depth, 1.0);
    assert_eq!(lfo.dest, LfoDest::Cutoff);
    assert_eq!(lfo.phase_deg, 5);

    let slot = ModMatrixSlot {
        source: ModSource::Velocity,
        dest: LfoDest::Pan,
        amount: f32::NAN,
        enabled: true,
    }
    .sanitized();
    assert_eq!(slot.amount, 0.0);
    assert_eq!(ModMatrixSlot::default().amount, 0.0);

    let target = TouchStripTarget {
        enabled: true,
        rack: RackId::from_const(2),
        track: TrackId::from_const(3),
        dest: LfoDest::SendA,
        min: f32::NAN,
        max: 9.0,
        label: "X".repeat(100),
    }
    .sanitized();
    assert_eq!(target.min, 0.0);
    assert_eq!(target.max, 1.0);
    assert_eq!(target.label.len(), 32);
    assert_eq!(TouchStripConfig::new().user_targets.len(), 8);
    assert_eq!(TouchStripConfig::default(), TouchStripConfig::new());

    let render_cfg = OfflineRenderConfig {
        bit_depth: RenderBitDepth::Float32,
        mode: RenderMode::RackStems,
        tail_mode: RenderTailMode::LeaveTail { max_tail_secs: 0 },
        normalize: true,
        start_bar: 0,
        end_bar: 0,
        output_name: String::new(),
        active: true,
        progress_pct: 255,
    }
    .sanitized();
    assert_eq!(render_cfg.start_bar, 1);
    assert_eq!(render_cfg.end_bar, 1);
    assert_eq!(render_cfg.progress_pct, 100);
    assert_eq!(render_cfg.output_name, "Mixdown");
    assert_eq!(
        render_cfg.tail_mode,
        RenderTailMode::LeaveTail { max_tail_secs: 1 }
    );
    let render_cfg2 = OfflineRenderConfig {
        start_bar: 4,
        end_bar: 2,
        output_name: "N".repeat(80),
        tail_mode: RenderTailMode::LeaveTail { max_tail_secs: 99 },
        progress_pct: 5,
        ..OfflineRenderConfig::new()
    }
    .sanitized();
    assert_eq!(render_cfg2.end_bar, 4);
    assert_eq!(render_cfg2.output_name, "Mixdown");
    assert_eq!(
        render_cfg2.tail_mode,
        RenderTailMode::LeaveTail { max_tail_secs: 30 }
    );
    assert_eq!(RenderBitDepth::from_u8(16), RenderBitDepth::Pcm16);
    assert_eq!(RenderBitDepth::from_u8(24), RenderBitDepth::Pcm24);
    assert_eq!(RenderBitDepth::from_u8(32), RenderBitDepth::Float32);
    assert_eq!(RenderBitDepth::Pcm24.as_u8(), 24);
    assert_eq!(RenderMode::from_u8(1), RenderMode::RackStems);
    assert_eq!(RenderMode::from_u8(2), RenderMode::TrackStems);
    assert_eq!(RenderMode::from_u8(42), RenderMode::MasterMix);
    assert_eq!(RenderMode::TrackStems.as_u8(), 2);
    assert_eq!(ProjectFormat::SixteenV2.label(), ".sixteen v2");
    assert_eq!(ProjectFormat::PioneerPrj.label(), ".prj");

    // Sample browser filtering/sorting/path jail and filesystem scan.
    let mut browser = SampleBrowserState {
        entries: vec![
            BrowserEntry::sample("samples/b_kick.wav", "B_Kick.wav", 500, 44_100, 2),
            BrowserEntry::dir("Drums", "Drums"),
            BrowserEntry::sample("samples/a_snare.wav", "a_snare.wav", 250, 44_100, 1),
        ],
        sort_order: BrowserSortOrder::DirsFirst,
        ..Default::default()
    };
    let dirs_first = browser.filtered_sorted_entries();
    assert_eq!(dirs_first[0].name, "Drums");
    browser.sort_order = BrowserSortOrder::NameAsc;
    assert_eq!(browser.filtered_sorted_entries()[0].name, "a_snare.wav");
    browser.sort_order = BrowserSortOrder::NameDesc;
    assert_eq!(browser.filtered_sorted_entries()[0].name, "Drums");
    browser.sort_order = BrowserSortOrder::DurationAsc;
    assert_eq!(browser.filtered_sorted_entries()[0].name, "Drums");
    browser.sort_order = BrowserSortOrder::DurationDesc;
    assert_eq!(browser.filtered_sorted_entries()[0].name, "Drums");
    browser.search_query = "snare".to_owned();
    assert_eq!(browser.filtered_sorted_entries().len(), 1);
    browser.search_query.clear();
    assert!(browser.enter_directory("Drums"));
    assert!(browser.enter_directory("909"));
    assert!(!browser.enter_directory("../escape"));
    assert!(!browser.enter_directory("a/b"));
    assert!(!browser.enter_directory(""));
    assert_eq!(browser.current_path, "Drums/909");
    assert!(browser.navigate_up());
    assert!(browser.navigate_up());
    assert!(!browser.navigate_up());
    browser.set_root(BrowserStorageRoot::Usb);
    assert_eq!(browser.root, BrowserStorageRoot::Usb);
    assert!(browser.current_path.is_empty());
    assert_eq!(BrowserStorageRoot::Usb.label(), "USB");

    let scan_root = make_temp_dir("scan")?;
    fs::create_dir_all(scan_root.join("Drums")).map_err(|e| format!("mkdir Drums: {e}"))?;
    fs::write(scan_root.join("Drums").join("kick.wav"), b"RIFF")
        .map_err(|e| format!("write kick: {e}"))?;
    fs::write(scan_root.join("Drums").join("notes.txt"), b"x")
        .map_err(|e| format!("write notes: {e}"))?;
    fs::write(scan_root.join("Drums").join(".hidden.wav"), b"x")
        .map_err(|e| format!("write hidden: {e}"))?;
    let scanned = SampleBrowserState::scan_directory(&scan_root, "Drums");
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].name, "kick.wav");
    assert!(SampleBrowserState::scan_directory(&scan_root, "../escape").is_empty());
    let _ = fs::remove_dir_all(&scan_root);

    let mut proj_browser = sp16_model::ProjectBrowserState::default();
    assert!(proj_browser.selected_entry().is_none());
    proj_browser.entries.push(ProjectBrowserEntry {
        name: "Set".to_owned(),
        path: "Set.sixteen".to_owned(),
        format: ProjectFormat::SixteenV2,
        modified_unix_ms: 1,
        size_bytes: 10,
    });
    assert_eq!(
        proj_browser.selected_entry().map(|e| e.name.as_str()),
        Some("Set")
    );

    // Scope/ArmMute/Arranger state helpers.
    assert_eq!(
        PatternLaunchScope::from_token("all"),
        Some(PatternLaunchScope::All)
    );
    assert_eq!(
        PatternLaunchScope::from_token("rack"),
        Some(PatternLaunchScope::Rack)
    );
    assert_eq!(
        PatternLaunchScope::from_token("track"),
        Some(PatternLaunchScope::Track)
    );
    assert_eq!(PatternLaunchScope::from_token("nope"), None);
    let mut latch = ArmMuteLatchState::default();
    assert!(!latch.has_staged());
    latch.armed = true;
    latch.staged_rack_toggle_mask = 1;
    assert!(latch.has_staged());
    assert!(latch.is_rack_staged(RackId::ZERO));
    latch.staged_track_toggle_masks[0] = 1;
    assert!(latch.is_track_staged(RackId::ZERO, TrackId::ZERO));
    latch.clear();
    assert!(!latch.has_staged());
    assert!(!latch.armed);

    assert_eq!(ArrangerSection::clamp_bars(0), 1);
    assert_eq!(ArrangerSection::clamp_bars(255), 99);
    assert_eq!(
        ArrangerSection::clamp_tempo_override(0),
        MIN_BPM_X100 as u32
    );
    assert_eq!(
        ArrangerSection::clamp_tempo_override(999_999),
        MAX_BPM_X100 as u32
    );
    let mut sec = ArrangerSection::new("Intro");
    sec.set_rack_enabled(RackId::from_const(0), true);
    assert!(sec.is_rack_enabled(RackId::from_const(0)));
    assert_eq!(sec.enabled_rack_count(), 1);
    sec.toggle_rack(RackId::from_const(0));
    assert_eq!(sec.enabled_rack_count(), 0);
    sec.set_rack_pattern(RackId::from_const(1), 250);
    assert_eq!(sec.rack_pattern(RackId::from_const(1)), 15);
    let mut arranger = ArrangerState::new();
    assert!(arranger.active().is_none());
    arranger.sections.push(sec);
    assert!(arranger.active().is_some());

    // WaveEditState static helpers.
    assert_eq!(WaveEditState::clamp_scale_pct(0), MIN_WAVE_SCALE_PCT);
    assert_eq!(WaveEditState::clamp_scale_pct(999), MAX_WAVE_SCALE_PCT);
    assert_eq!(WaveEditState::clamp_scale_pct(150), 150);
    assert_eq!(
        WaveEditState::sanitize_slice_markers(vec![500, 100, 100, 9999, 250], 1000),
        vec![100, 250, 500]
    );
    let many: Vec<usize> = (0..128).map(|i| i * 10).collect();
    assert_eq!(
        WaveEditState::sanitize_slice_markers(many, 0).len(),
        sp16_model::MAX_SLICE_MARKERS
    );
    let peaks = WaveEditState::sanitize_waveform_peaks(vec![(100, -100), (-5, 5)]);
    assert_eq!(peaks, vec![(-100, 100), (-5, 5)]);
    let computed = WaveEditState::compute_waveform_peaks(&[f32::NAN, 0.5, -0.5, 1.0], 2);
    assert_eq!(computed.len(), 2);
    assert!(WaveEditState::compute_waveform_peaks(&[], 2).is_empty());
    assert!(WaveEditState::compute_waveform_peaks(&[0.1], 0).is_empty());
    assert_eq!(StretchMode::from_token("pvoc"), Some(StretchMode::Pvoc));
    assert_eq!(StretchMode::from_token("beats"), Some(StretchMode::Wsola));
    assert_eq!(StretchMode::from_token("???"), None);
    assert_eq!(StretchMode::Pvoc.as_str(), "pvoc");
    assert_eq!(StretchMode::Pvoc.label(), "PVOC");
    assert_eq!(
        SoundTarget::new(RackId::from_const(1), TrackId::from_const(2)).to_core_target(),
        sp16_core::SoundTarget::Track {
            rack: RackId::from_const(1),
            track: TrackId::from_const(2),
        }
    );
    Ok(())
}

#[test]
fn model_commands_rename_copy_patterns_coalescing_and_sanitization() -> Result<(), String> {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);
    let r5 = RackId::from_const(5);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);

    // Invalid rename commands are no-ops.
    let undo_before = model.undo_log().undo_len();
    model.dispatch(Command::SetProjectName(String::new()));
    model.dispatch(Command::SetProjectName("N".repeat(200)));
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: String::new(),
    });
    model.dispatch(Command::SetRackName {
        rack: r0,
        name: "R".repeat(100),
    });
    assert_eq!(model.project_name(), "Untitled");
    assert_eq!(model.undo_log().undo_len(), undo_before);

    model.dispatch(Command::SetProjectName("PR16 Wave4".to_owned()));
    model.dispatch(Command::SetRackName {
        rack: r0,
        name: "Drums".to_owned(),
    });
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "Kick".to_owned(),
    });
    assert_eq!(model.project_name(), "PR16 Wave4");
    assert_eq!(model.rack(r0).name, "Drums");
    assert_eq!(model.track(r0, t0).name, "Kick");
    model.dispatch(Command::Undo);
    assert_eq!(model.track(r0, t0).name, "T01");
    model.dispatch(Command::Redo);
    assert_eq!(model.track(r0, t0).name, "Kick");

    // CopyTrackTo / CopyRackTo self no-op + real copy + undo/redo.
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
    let before_self = model.undo_log().undo_len();
    model.dispatch(Command::CopyTrackTo {
        source_rack: r0,
        source_track: t0,
        destination_rack: r0,
        destination_track: t0,
    });
    assert_eq!(model.undo_log().undo_len(), before_self);
    model.dispatch(Command::CopyTrackTo {
        source_rack: r0,
        source_track: t0,
        destination_rack: r0,
        destination_track: t1,
    });
    assert_eq!(model.track(r0, t1).name, "Kick");
    assert_eq!(
        model.track(r0, t1).sample_id.as_deref(),
        Some("samples/kick.wav")
    );
    assert_eq!(model.track(r0, t1).pattern_length, 12);
    model.dispatch(Command::Undo);
    assert!(model.track(r0, t1).sample_id.is_none());
    model.dispatch(Command::Redo);
    assert_eq!(model.track(r0, t1).pattern_length, 12);

    let before_rack_self = model.undo_log().undo_len();
    model.dispatch(Command::CopyRackTo {
        source_rack: r0,
        destination_rack: r0,
    });
    assert_eq!(model.undo_log().undo_len(), before_rack_self);
    let r2 = RackId::from_const(2);
    model.dispatch(Command::CopyRackTo {
        source_rack: r0,
        destination_rack: r2,
    });
    assert_eq!(model.rack(r2).name, "Drums");
    assert_eq!(
        model.track(r2, t1).sample_id.as_deref(),
        Some("samples/kick.wav")
    );
    model.dispatch(Command::Undo);
    assert_eq!(model.rack(r2).name, "R03");
    model.dispatch(Command::Redo);
    assert_eq!(model.rack(r2).name, "Drums");

    // Context Sheet copy/paste/clear/duplicate/clear-pattern/assign Prophet-6.
    model.dispatch(Command::SelectRack(r0));
    model.dispatch(Command::SelectTrack(t0));
    model.dispatch(Command::OpenContextSheet);
    model.dispatch(Command::SelectContextAction(99));
    assert_eq!(model.context_sheet().selected, 5);
    model.dispatch(Command::CloseContextSheet);
    assert!(!model.context_sheet().open);
    model.dispatch(Command::ExecuteContextAction(ContextAction::CopyTrack));
    assert!(model.context_sheet().clipboard_track.is_some());
    model.dispatch(Command::SelectTrack(t1));
    model.dispatch(Command::ExecuteContextAction(ContextAction::PasteTrack));
    assert_eq!(model.track(r0, t1).name, "Kick");
    model.dispatch(Command::ExecuteContextAction(ContextAction::ClearTrack));
    assert!(model.track(r0, t1).sample_id.is_none());
    assert_eq!(model.track(r0, t1).pattern_length, DEFAULT_PATTERN_LENGTH);
    model.dispatch(Command::SelectTrack(t0));
    model.dispatch(Command::ExecuteContextAction(ContextAction::DuplicateRack));
    assert_eq!(model.rack(RackId::from_const(1)).name, "Drums");
    model.dispatch(Command::Undo);
    assert_eq!(model.rack(RackId::from_const(1)).name, "R02");
    let clear_epoch = model.pattern_clear_epoch();
    model.dispatch(Command::ExecuteContextAction(ContextAction::ClearPattern));
    assert_eq!(model.pattern_clear_epoch(), clear_epoch + 1);
    model.dispatch(Command::Undo);
    assert_eq!(model.pattern_clear_epoch(), clear_epoch);
    model.dispatch(Command::ExecuteContextAction(ContextAction::AssignProphet6));
    assert_eq!(model.prophet6().owner, Prophet6Owner::Track(r0, t0));
    model.dispatch(Command::Undo);
    assert_eq!(model.prophet6().owner, Prophet6Owner::None);

    // Step/motion/euclidean/swing/clear pattern commands and sanitization.
    let sanitized_input = StepData {
        active: true,
        kind: StepKind::Off,
        velocity: 0,
        probability: 200,
        micro_offset: -99,
        ratchet: 99,
        pitch: 99,
        gate_ticks: 0,
        p_locks: [Some(f32::NAN), Some(-1.0), None, None, None, None],
        condition: TrigCondition::Ratio { num: 9, den: 0 },
    };
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        data: sanitized_input,
    });
    let step0 = model.track(r0, t0).pattern_or_default(0).steps[0];
    assert_eq!(step0.kind, StepKind::Trigger);
    assert_eq!(step0.velocity, 1);
    assert_eq!(step0.micro_offset, -24);
    assert_eq!(step0.ratchet, 8);
    assert_eq!(step0.pitch, 24);
    assert_eq!(step0.p_locks[0], Some(0.5));
    assert_eq!(step0.p_locks[1], Some(0.0));
    assert_eq!(step0.condition, TrigCondition::Ratio { num: 1, den: 1 });
    let before_invalid_step = model.undo_log().undo_len();
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 200,
        data: StepData::trigger(100),
    });
    assert_eq!(model.undo_log().undo_len(), before_invalid_step);
    assert_eq!(STEPS_PER_PATTERN, 64);

    model.dispatch(Command::SetStepCondition {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        condition: TrigCondition::Ratio { num: 5, den: 2 },
    });
    assert_eq!(
        model.track(r0, t0).pattern_or_default(0).steps[0].condition,
        TrigCondition::Ratio { num: 2, den: 2 }
    );
    model.dispatch(Command::SetStepPLock {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        param_idx: 0,
        value: Some(0.75),
    });
    model.dispatch(Command::SetStepPLock {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        param_idx: 9,
        value: Some(0.1),
    });
    assert_eq!(
        model.track(r0, t0).pattern_or_default(0).steps[0].p_locks[0],
        Some(0.75)
    );
    model.dispatch(Command::ClearStepPLocks {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
    });
    assert!(model.track(r0, t0).pattern_or_default(0).steps[0]
        .p_locks
        .iter()
        .all(Option::is_none));

    model.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 0,
        step: 0,
        value: 180,
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 9,
        step: 0,
        value: 180,
    });
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 0,
        enabled: true,
    });
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 0,
        enabled: false,
    });
    let pat0 = model.track(r0, t0).pattern_or_default(0);
    assert_eq!(pat0.motion_lanes[0][0], 180);
    assert!(!pat0.motion_enabled[0]);

    model.dispatch(Command::ApplyEuclideanPattern {
        rack: r0,
        track: t0,
        pattern: 2,
        pulses: 5,
        steps: 16,
        rotation: 1,
        velocity: 110,
    });
    assert_eq!(model.track(r0, t0).pattern_length, 16);
    let pat2 = model.track(r0, t0).pattern_or_default(2);
    assert_eq!(pat2.active_step_count(), 5);
    model.dispatch(Command::SetPatternSwing {
        rack: r0,
        track: t0,
        pattern: 2,
        swing_pct: Some(200),
    });
    assert_eq!(
        model.track(r0, t0).pattern_or_default(2).swing_pct,
        Some(MAX_SWING_PCT)
    );
    model.dispatch(Command::SetPatternSwing {
        rack: r0,
        track: t0,
        pattern: 2,
        swing_pct: None,
    });
    assert_eq!(model.track(r0, t0).pattern_or_default(2).swing_pct, None);

    model.dispatch(Command::ClearTrackPattern {
        rack: r0,
        track: t0,
        pattern: 2,
    });
    assert!(model.track(r0, t0).pattern(2).is_none());
    let clear_len = model.undo_log().undo_len();
    model.dispatch(Command::ClearTrackPattern {
        rack: r0,
        track: t0,
        pattern: 2,
    });
    assert_eq!(model.undo_log().undo_len(), clear_len);
    model.dispatch(Command::Undo);
    assert_eq!(
        model
            .track(r0, t0)
            .pattern_or_default(2)
            .active_step_count(),
        5
    );
    model.dispatch(Command::Redo);
    assert!(model.track(r0, t0).pattern(2).is_none());

    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 0,
        enabled: true,
    });
    assert!(model.track(r0, t0).pattern_or_default(0).motion_enabled[0]);

    // Dirty scene tracking mask transitions.
    model.mark_saved();
    assert_eq!(model.dirty_scenes_mask(), 0);
    assert!(!model.is_dirty());
    model.dispatch(Command::SetTrackSample {
        rack: r5,
        track: TrackId::from_const(5),
        sample_id: Some("samples/r5.wav".to_owned()),
    });
    assert_eq!(model.dirty_scenes_mask(), 1u16 << 5);
    assert!(model.is_dirty());
    model.mark_scene_dirty(RackId::from_const(7));
    assert_eq!(model.dirty_scenes_mask(), (1u16 << 5) | (1u16 << 7));
    model.mark_all_scenes_dirty();
    assert_eq!(model.dirty_scenes_mask(), u16::MAX);
    model.mark_saved();
    assert_eq!(model.dirty_scenes_mask(), 0);

    // Undo/redo coalescing on continuous TrackVolume and GlobalBusVolume edits.
    let base_undo = model.undo_log().undo_len();
    model.dispatch_coalesced(
        Command::TrackVolume {
            rack: r0,
            track: t0,
            volume: 0.8,
        },
        7,
        1_000,
    );
    model.dispatch_coalesced(
        Command::TrackVolume {
            rack: r0,
            track: t0,
            volume: 1.4,
        },
        7,
        1_000 + UNDO_COALESCE_WINDOW_MS,
    );
    assert_eq!(model.undo_log().undo_len(), base_undo + 1);
    assert_eq!(model.track(r0, t0).volume, 1.4);
    model.dispatch(Command::Undo);
    assert_eq!(model.track(r0, t0).volume, 1.0);
    model.dispatch(Command::Redo);
    assert_eq!(model.track(r0, t0).volume, 1.4);

    // Outside coalesce window creates a new group; mismatched target cannot coalesce.
    model.dispatch_coalesced(
        Command::TrackVolume {
            rack: r0,
            track: t0,
            volume: 0.5,
        },
        7,
        1_000 + UNDO_COALESCE_WINDOW_MS * 2 + 5,
    );
    assert_eq!(model.undo_log().undo_len(), base_undo + 2);
    model.dispatch_coalesced(
        Command::TrackVolume {
            rack: r0,
            track: t1,
            volume: 0.25,
        },
        7,
        1_000 + UNDO_COALESCE_WINDOW_MS * 2 + 10,
    );
    assert_eq!(model.undo_log().undo_len(), base_undo + 3);

    let bus_undo = model.undo_log().undo_len();
    model.dispatch_coalesced(
        Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 90,
        },
        99,
        2_000,
    );
    model.dispatch_coalesced(
        Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 70,
        },
        99,
        2_100,
    );
    model.dispatch_coalesced(
        Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 40,
        },
        99,
        2_200,
    );
    assert_eq!(model.undo_log().undo_len(), bus_undo + 1);
    assert_eq!(model.send_a_vol(), 40);
    model.dispatch(Command::Undo);
    assert_eq!(model.send_a_vol(), 100);
    model.dispatch(Command::Redo);
    assert_eq!(model.send_a_vol(), 40);

    // Sanitization through AppModel commands (ADSR/LFO/ModMatrix/MIDI/TouchStrip/Scale/Browser).
    model.dispatch(Command::SetTrackAdsr {
        rack: r0,
        track: t0,
        adsr: AdsrConfig {
            attack_ms: f32::NAN,
            hold_ms: -1.0,
            decay_ms: 50_000.0,
            sustain: 2.0,
            release_ms: -5.0,
            curve: 9.0,
            ..AdsrConfig::default()
        },
    });
    let adsr = model.track(r0, t0).adsr;
    assert_eq!(adsr.attack_ms, 0.0);
    assert_eq!(adsr.hold_ms, 0.0);
    assert_eq!(adsr.decay_ms, 10_000.0);
    assert_eq!(adsr.sustain, 1.0);
    assert_eq!(adsr.release_ms, 0.0);
    assert_eq!(adsr.curve, 1.0);

    model.dispatch(Command::SetTrackLfo {
        rack: r0,
        track: t0,
        lfo: LfoConfig {
            shape: LfoShape::SawUp,
            mode: LfoMode::OneShot,
            sync: true,
            rate_hz: f32::NAN,
            sync_div: 250,
            depth: -9.0,
            dest: LfoDest::Volume,
            phase_deg: 361,
            ..LfoConfig::default()
        },
    });
    let lfo = model.track(r0, t0).lfo;
    assert_eq!(lfo.rate_hz, 2.0);
    assert_eq!(lfo.sync_div, 15);
    assert_eq!(lfo.depth, -1.0);
    assert_eq!(lfo.phase_deg, 1);

    model.dispatch(Command::SetTrackModSlot {
        rack: r0,
        track: t0,
        slot: 0,
        mod_slot: ModMatrixSlot {
            source: ModSource::Lfo1,
            dest: LfoDest::Cutoff,
            amount: f32::NAN,
            enabled: true,
        },
    });
    model.dispatch(Command::SetTrackModSlot {
        rack: r0,
        track: t0,
        slot: 99,
        mod_slot: ModMatrixSlot::empty(),
    });
    assert_eq!(model.track(r0, t0).mod_matrix[0].amount, 0.0);

    model.dispatch(Command::SetTrackMidiConfig {
        rack: r0,
        track: t0,
        midi: MidiTrackConfig {
            is_midi_track: true,
            as1_mode: true,
            midi_channel: 0,
            program_change: Some(200),
            bank_msb: Some(250),
            bank_lsb: Some(130),
            cc_map: [200, 1, 2, 3, 4, 250],
            ..MidiTrackConfig::default()
        },
    });
    let mtc = model.track(r0, t0).midi_track;
    assert!(mtc.is_midi_track);
    assert_eq!(mtc.midi_channel, 1);
    assert_eq!(mtc.program_change, Some(127));
    assert_eq!(mtc.bank_msb, Some(127));
    assert_eq!(mtc.bank_lsb, Some(127));
    assert_eq!(mtc.cc_map[0], 127);
    assert_eq!(mtc.cc_map[5], 127);
    model.dispatch(Command::SetTrackMidiConfig {
        rack: r0,
        track: t0,
        midi: MidiTrackConfig {
            midi_channel: 40,
            ..MidiTrackConfig::default()
        },
    });
    assert_eq!(model.track(r0, t0).midi_track.midi_channel, 16);

    model.dispatch(Command::SetTouchStripMode(TouchStripMode::User2));
    model.dispatch(Command::SetTouchStripHold(true));
    model.dispatch(Command::SetTouchStripPosition(f32::NAN));
    assert_eq!(model.touch_strip().mode, TouchStripMode::User2);
    assert!(model.touch_strip().hold);
    assert_eq!(model.touch_strip().position, 0.5);
    model.dispatch(Command::SetTouchStripUserTarget {
        slot: 7,
        target: TouchStripTarget {
            enabled: true,
            rack: r0,
            track: t0,
            dest: LfoDest::Pitch,
            min: 9.0,
            max: -9.0,
            label: "L".repeat(80),
        },
    });
    model.dispatch(Command::SetTouchStripUserTarget {
        slot: 20,
        target: TouchStripTarget::empty(0),
    });
    let ts_target = model.touch_strip().user_targets[7].clone();
    assert_eq!(ts_target.min, 1.0);
    assert_eq!(ts_target.max, 0.0);
    assert_eq!(ts_target.label.len(), 32);

    model.dispatch(Command::SetScaleChordConfig(ScaleChordConfig {
        enabled: true,
        root_note: 25,
        scale: ScaleType::Dorian,
        chord_mode: sp16_model::ChordMode::Seventh,
        octave: 99,
    }));
    let sc = model.scale_chord();
    assert_eq!(sc.root_note, 1);
    assert_eq!(sc.octave, 6);
    assert_eq!(sc.scale, ScaleType::Dorian);
    assert!(sc.enabled);

    let mut profile = MidiControllerProfile::new("");
    profile.midi_channel = 99;
    profile.cc_assignments = (0..100u8)
        .map(|i| (i.wrapping_mul(3), "T".repeat(80)))
        .collect();
    model.dispatch(Command::SetMidiControllerProfile(profile));
    let clean_profile = model.midi_profile();
    assert_eq!(clean_profile.name, "Default MIDI");
    assert_eq!(clean_profile.midi_channel, 16);
    assert_eq!(clean_profile.cc_assignments.len(), 64);
    assert!(clean_profile
        .cc_assignments
        .iter()
        .all(|(cc, target)| *cc <= 127 && target.len() <= 64));

    model.dispatch(Command::SetOfflineRenderConfig(OfflineRenderConfig {
        start_bar: 0,
        end_bar: 0,
        output_name: String::new(),
        progress_pct: 200,
        tail_mode: RenderTailMode::LeaveTail { max_tail_secs: 88 },
        ..OfflineRenderConfig::new()
    }));
    assert_eq!(model.offline_render().start_bar, 1);
    assert_eq!(model.offline_render().end_bar, 1);
    assert_eq!(model.offline_render().progress_pct, 100);
    assert_eq!(model.offline_render().output_name, "Mixdown");
    assert_eq!(
        model.offline_render().tail_mode,
        RenderTailMode::LeaveTail { max_tail_secs: 30 }
    );
    model.dispatch(Command::SetOfflineRenderProgress {
        active: true,
        progress_pct: 250,
    });
    assert!(model.offline_render().active);
    assert_eq!(model.offline_render().progress_pct, 100);

    // Browser commands, project browser, presets list and FX preset sanitization.
    model.dispatch(Command::SetBrowserStorageRoot(BrowserStorageRoot::Usb));
    model.dispatch(Command::BrowserEnterDir("Drums".to_owned()));
    model.dispatch(Command::BrowserEnterDir("909".to_owned()));
    model.dispatch(Command::BrowserEnterDir("../bad".to_owned()));
    assert_eq!(model.sample_browser().current_path, "Drums/909");
    model.dispatch(Command::BrowserNavigateUp);
    assert_eq!(model.sample_browser().current_path, "Drums");
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry::sample("samples/kick.wav", "kick.wav", 400, 44_100, 2),
        BrowserEntry::dir("Dir", "Dir"),
    ]));
    model.dispatch(Command::SetBrowserCursor(99));
    assert_eq!(model.sample_browser().cursor, 1);
    model.dispatch(Command::SetBrowserCursor(0));
    model.dispatch(Command::SetBrowserPreviewActive(true));
    model.dispatch(Command::SetBrowserPreviewVolume(f32::NAN));
    assert_eq!(model.sample_browser().preview_volume, 0.8);
    model.dispatch(Command::SetBrowserSortOrder(BrowserSortOrder::DurationDesc));
    model.dispatch(Command::SetBrowserSearchQuery("Q".repeat(100)));
    assert_eq!(model.sample_browser().search_query.len(), 64);
    model.dispatch(Command::OpenSampleBrowser {
        rack: r0,
        track: t0,
    });
    model.dispatch(Command::SelectBrowserSoundTarget {
        rack: r0,
        track: t1,
    });
    model.dispatch(Command::SetBrowserCursor(0));
    model.dispatch(Command::BrowserLoadSelected);
    assert_eq!(
        model.track(r0, t1).sample_id.as_deref(),
        Some("samples/kick.wav")
    );

    model.dispatch(Command::SetProjectBrowserEntries {
        root_dir: "projects".to_owned(),
        entries: vec![ProjectBrowserEntry {
            name: "A".to_owned(),
            path: "A.sixteen".to_owned(),
            format: ProjectFormat::SixteenV2,
            modified_unix_ms: 1,
            size_bytes: 2,
        }],
    });
    model.dispatch(Command::SetProjectBrowserCursor(99));
    assert_eq!(model.project_browser().cursor, 0);
    model.dispatch(Command::RequestProjectAction(
        ProjectBrowserAction::Rename {
            from: "A".to_owned(),
            to: "B".to_owned(),
        },
    ));
    assert!(model.project_browser().pending_action.is_some());
    model.dispatch(Command::ClearProjectAction);
    assert!(model.project_browser().pending_action.is_none());

    let preset_entry = PresetEntry {
        filename: "Dub_Echo.preset".to_owned(),
        name: "Dub Echo".to_owned(),
        category: "Delay".to_owned(),
        descriptor: FxDescriptorId::STOCK_DELAY,
        plugin_id: None,
    };
    model.dispatch(Command::SetFxPresetsList(vec![preset_entry.clone()]));
    assert_eq!(model.fx_presets(), &[preset_entry]);
    let fx_target = FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 1,
    };
    model.dispatch(Command::ApplyFxPreset {
        target: fx_target,
        preset: FxPreset::new(
            "Bad Params",
            "Filter",
            FxDescriptorId::STOCK_FILTER,
            [f32::NAN, -1.0, 2.0, 0.4, 0.5, 0.6],
        ),
    });
    let slot = model.fx_slot(fx_target).test("fx slot after preset")?;
    assert_eq!(slot.descriptor, Some(FxDescriptorId::STOCK_FILTER));
    assert_eq!(slot.params[0], DEFAULT_FX_VALUE);
    assert_eq!(slot.params[1], 0.0);
    assert_eq!(slot.params[2], 1.0);

    // Arranger, utility, mixer, launch scope, arm mute latch and sync/Prophet commands.
    model.dispatch(Command::SetUtilityTab(UtilityTab::MidiSync));
    assert_eq!(model.utility_tab(), UtilityTab::MidiSync);
    model.dispatch(Command::SetBacklightLevel(99));
    assert_eq!(model.config().backlight_level, MAX_BACKLIGHT_LEVEL);
    model.dispatch(Command::SetBacklightLevel(0));
    assert_eq!(model.config().backlight_level, MIN_BACKLIGHT_LEVEL);
    model.dispatch(Command::SetLedDimmer(99));
    assert_eq!(model.config().led_dimmer, sp16_model::MAX_LED_DIMMER);
    model.dispatch(Command::SetLedDimmer(0));
    assert_eq!(model.config().led_dimmer, MIN_LED_DIMMER);
    model.dispatch(Command::SetHeaderTelemetry(HeaderTelemetryMode::Cpu));
    assert_eq!(model.config().header_telemetry, HeaderTelemetryMode::Cpu);
    model.dispatch(Command::SetBufferFrames(AlsaBufferFrames::F256));
    assert_eq!(model.config().buffer_frames, AlsaBufferFrames::F256);
    model.dispatch(Command::SetAnalogLimiter(true));
    model.dispatch(Command::SetMidiPass(true));
    model.dispatch(Command::ToggleRackLayerView);
    model.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(r5)));
    assert_eq!(model.mixer_level(), MixerLevel::RackTracks(r5));
    model.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::Rack));
    model.dispatch(Command::RackSolo {
        rack: r0,
        solo: true,
    });
    model.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 99,
    });
    assert_eq!(model.rack(r0).active_pattern, 15);
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t0,
        volume: f32::NAN,
    });
    assert_eq!(model.track(r0, t0).volume, 1.0);

    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerAddSection);
    assert_eq!(model.arranger().sections.len(), 2);
    model.dispatch(Command::ArrangerSelectSection(0));
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r0,
    });
    model.dispatch(Command::ArrangerSetSectionBars {
        section: 0,
        bars: 250,
    });
    model.dispatch(Command::ArrangerSetRackPattern {
        section: 0,
        rack: r0,
        pattern: 250,
    });
    model.dispatch(Command::ArrangerSetTempoOverride {
        section: 0,
        tempo_override_x100: Some(1),
    });
    let sec = &model.arranger().sections[0];
    assert_eq!(sec.bars, 99);
    assert_eq!(sec.rack_pattern(r0), 15);
    assert_eq!(sec.tempo_override_x100, Some(MIN_BPM_X100 as u32));
    model.dispatch(Command::ArrangerSetPlayingSong(true));
    assert!(model.arranger().playing_song);
    model.dispatch(Command::ArrangerRemoveSection(1));
    assert_eq!(model.arranger().sections.len(), 1);
    model.dispatch(Command::ArrangerRemoveSection(0));
    assert!(model.arranger().sections.is_empty());
    assert!(model.arranger().active().is_none());

    model.dispatch(Command::ArmMuteEnter);
    model.dispatch(Command::ArmMuteToggleRack(r0));
    model.dispatch(Command::ArmMuteToggleTrack(r0, t0));
    assert!(model.arm_mute_latch().is_armed());
    assert!(model.arm_mute_latch().has_staged());
    model.dispatch(Command::ArmMuteCommit);
    assert!(!model.arm_mute_latch().is_armed());
    assert!(model.rack(r0).mute);
    assert!(model.track(r0, t0).mute);
    model.dispatch(Command::Undo);
    assert!(!model.rack(r0).mute);
    assert!(!model.track(r0, t0).mute);
    model.dispatch(Command::QueuePattern {
        rack: r0,
        pattern: 7,
    });
    model.dispatch(Command::CommitQueuedPatterns);
    assert_eq!(model.rack(r0).active_pattern, 7);
    assert!(model.rack(r0).queued_pattern.is_none());

    let dirty_prodj = ProDjLinkConfig {
        enabled: true,
        sync_guard: true,
        stage_lock: true,
        audio_beat_sync_enabled: true,
        peer_count: 4,
        master_bpm_x100: 999_999,
        beat_phase: 250,
    };
    model.dispatch(Command::SetProDjLinkConfig(dirty_prodj));
    assert!(model.pro_dj_link().enabled);
    assert!(model.pro_dj_link().stage_lock);
    assert_eq!(model.pro_dj_link().master_bpm_x100, MAX_BPM_X100 as u32);
    assert_eq!(model.pro_dj_link().beat_phase, sp16_model::MAX_BEAT_PHASE);
    model.dispatch(Command::UpdateProDjLinkTelemetry {
        peer_count: 3,
        master_bpm_x100: 12_800,
        beat_phase: 2,
    });
    assert_eq!(model.pro_dj_link().peer_count, 3);
    model.dispatch(Command::SetMidiConfig(MidiConfig {
        din_in: false,
        din_out: true,
        usb_b_in: false,
        usb_b_out: true,
        clock_tx: true,
        clock_rx: true,
        transport_tx: false,
        transport_rx: true,
    }));
    assert!(model.midi().clock_tx);
    assert!(!model.midi().din_in);
    model.dispatch(Command::SetMidiDinOut(false));
    model.dispatch(Command::SetMidiUsbBIn(true));
    model.dispatch(Command::SetMidiUsbBOut(false));
    model.dispatch(Command::SetMidiClockRx(false));
    model.dispatch(Command::SetMidiTransportTx(true));
    model.dispatch(Command::SetMidiTransportRx(false));
    model.dispatch(Command::SetSyncGuard(false));
    assert!(!model.pro_dj_link().sync_guard);

    model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
    model.dispatch(Command::Prophet6SetParam {
        index: sp16_model::PROPHET6_PARAM_CUTOFF,
        value: 0.5,
    });
    model.dispatch(Command::Prophet6SetParam {
        index: sp16_model::PROPHET6_PARAM_RESONANCE,
        value: f32::NAN,
    });
    model.dispatch(Command::Prophet6SetParam {
        index: 99,
        value: 0.5,
    });
    model.dispatch(Command::Prophet6SetBypass(true));
    model.dispatch(Command::Prophet6Release);
    assert_eq!(model.prophet6().owner, Prophet6Owner::None);
    assert!(model.prophet6().bypassed);
    assert!(model.prophet6().pin133_locked_zero);

    model.dispatch(Command::SetXyFxMode(sp16_model::XyFxMode::Filter));
    model.dispatch(Command::SetXyFxPosition {
        x: 0.25,
        y: 0.75,
        touch: true,
    });
    model.dispatch(Command::SetXyFxToggle {
        hold: Some(true),
        latch: Some(false),
        strip_enabled: Some(true),
        bypass: Some(false),
        reverse: Some(true),
        limiter: Some(true),
    });
    assert_eq!(model.xy_fx().x, 0.25);
    assert!(model.xy_fx().touch);
    assert!(model.xy_fx().hold);
    model.dispatch(Command::SetXyFxMix(0.5));
    model.dispatch(Command::SetXyFxTarget(sp16_model::XyFxTarget::Master));
    model.dispatch(Command::SetXyFxReleaseMs(250.0));
    model.dispatch(Command::SetXyFxTrackMask(0x00FF));
    assert_eq!(model.xy_fx().track_mask, 0x00FF);

    // Wave Edit command lifecycle and undo chain.
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: r0,
        track: t0,
        total_frames: 44_100,
    });
    model.dispatch(Command::WaveEditStartRecord);
    assert!(model.wave_edit().recording);
    model.dispatch(Command::WaveEditStopRecord);
    assert!(!model.wave_edit().recording);
    model.dispatch(Command::WaveEditSetResampleArmed(true));
    assert!(model.wave_edit().resample_armed);
    model.dispatch(Command::WaveEditTrim {
        start: 1_000,
        end: 22_050,
    });
    model.dispatch(Command::WaveEditNormalize);
    model.dispatch(Command::WaveEditFade {
        fade_in_frames: 512,
        fade_out_frames: 1_024,
    });
    model.dispatch(Command::WaveEditReverse);
    model.dispatch(Command::WaveEditAutoSlice(vec![
        12_000, 4_000, 4_000, 99_999, 8_000,
    ]));
    model.dispatch(Command::WaveEditScale(999));
    assert_eq!(model.wave_edit().scale_pct, MAX_WAVE_SCALE_PCT);
    model.dispatch(Command::WaveEditSetLoop {
        start: 3_000,
        end: 500,
    });
    assert_eq!(model.wave_edit().loop_start, 500);
    assert_eq!(model.wave_edit().loop_end, 3_000);
    model.dispatch(Command::WaveEditSetStretchMode(StretchMode::Pvoc));
    model.dispatch(Command::WaveEditSetWaveformPeaks(vec![(50, -50), (10, 20)]));
    assert_eq!(model.wave_edit().slice_markers, vec![4_000, 8_000, 12_000]);
    assert_eq!(model.wave_edit().waveform_peaks, vec![(-50, 50), (10, 20)]);
    assert_eq!(model.wave_edit().stretch_mode, StretchMode::Pvoc);
    assert_eq!(model.wave_edit().scale_pct, MAX_WAVE_SCALE_PCT);
    model.dispatch(Command::Undo);
    assert_eq!(model.wave_edit().scale_pct, DEFAULT_WAVE_SCALE_PCT);
    Ok(())
}

const DEFAULT_FX_VALUE: f32 = 0.5;

#[test]
fn bundle_roundtrip_all_scenes_incremental_save_and_wal_error_paths() -> Result<(), String> {
    let root = make_temp_dir("bundle")?;
    let afs = free_space_1g();
    let bundle = root.join("pr16_roundtrip.sixteen");

    let mut model = AppModel::new();
    model.dispatch(Command::SetProjectName("PR16 Bundle".to_owned()));
    model.dispatch(Command::SetBpmX100(12_875));
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: RackId::from_const(1),
        track: TrackId::from_const(2),
        total_frames: 44_100,
    });
    model.dispatch(Command::WaveEditAutoSlice(vec![4_000, 8_000, 12_000]));
    model.dispatch(Command::WaveEditSetLoop {
        start: 500,
        end: 30_000,
    });
    model.dispatch(Command::WaveEditSetStretchMode(StretchMode::Pvoc));
    model.dispatch(Command::WaveEditSetWaveformPeaks(vec![(10, -10)]));

    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        let track = TrackId::clamped(((r * 3) % TRACK_COUNT) as u8);
        model.dispatch(Command::SetRackName {
            rack,
            name: format!("SCENE_{:02}", r + 1),
        });
        model.dispatch(Command::RackVolume {
            rack,
            volume: 0.5 + (r as f32) * 0.02,
        });
        model.dispatch(Command::SetTrackName {
            rack,
            track,
            name: format!("TRK_{:02}", r + 1),
        });
        model.dispatch(Command::SetTrackSample {
            rack,
            track,
            sample_id: Some(format!("samples/scene_{:02}.wav", r + 1)),
        });
        model.dispatch(Command::SetTrackPatternLength {
            rack,
            track,
            len: ((r % 8) + 5) as u8,
        });
        model.dispatch(Command::SetTrackAdsr {
            rack,
            track,
            adsr: AdsrConfig {
                attack_ms: 5.0,
                hold_ms: 1.0,
                decay_ms: 120.0,
                sustain: 0.65,
                release_ms: 80.0,
                curve: 0.25,
                ..AdsrConfig::default()
            },
        });
        model.dispatch(Command::SetTrackLfo {
            rack,
            track,
            lfo: LfoConfig {
                shape: LfoShape::Triangle,
                mode: LfoMode::Trigger,
                sync: true,
                rate_hz: 4.0,
                sync_div: 4,
                depth: 0.5,
                dest: LfoDest::Cutoff,
                phase_deg: 90,
                ..LfoConfig::default()
            },
        });
        model.dispatch(Command::SetTrackModSlot {
            rack,
            track,
            slot: (r % 4) as u8,
            mod_slot: ModMatrixSlot {
                source: ModSource::Lfo1,
                dest: LfoDest::Cutoff,
                amount: 0.25,
                enabled: true,
            },
        });
        model.dispatch(Command::SetTrackSlices {
            rack,
            track,
            markers: vec![100, 200, 100],
        });
        model.dispatch(Command::SetTrackWaveformPeaks {
            rack,
            track,
            peaks: vec![(20, 5), (-10, 10)],
        });
        model.dispatch(Command::SetTrackLoop {
            rack,
            track,
            loop_start: 512,
            loop_end: 2_048,
        });
        model.dispatch(Command::SetTrackReverse {
            rack,
            track,
            reverse: r % 2 == 0,
        });
        model.dispatch(Command::SetTrackStretchMode {
            rack,
            track,
            mode: StretchMode::Wsola,
        });
        model.dispatch(Command::SetTrackStretchRatio {
            rack,
            track,
            ratio: 1.25,
            source_bpm_x100: Some(12_000),
        });
        model.dispatch(Command::SetTrackSidechainSource {
            rack,
            track,
            source: Some((0, 0)),
        });
        model.dispatch(Command::SetTrackSamplerQuality {
            rack,
            track,
            sinc16: true,
        });
        model.dispatch(Command::SetTrackMidiConfig {
            rack,
            track,
            midi: MidiTrackConfig {
                is_midi_track: true,
                as1_mode: false,
                midi_channel: 5,
                program_change: Some(12),
                bank_msb: Some(1),
                bank_lsb: Some(2),
                cc_map: [74, 71, 73, 72, 91, 93],
                ..MidiTrackConfig::default()
            },
        });
        let track_fx = FxSlotTarget::Track {
            rack,
            track,
            slot: 0,
        };
        model.dispatch(Command::AssignFxSlot {
            target: track_fx,
            descriptor: FxDescriptorId::STOCK_FILTER,
        });
        model.dispatch(Command::SetFxSlotParam {
            target: track_fx,
            param_idx: 0,
            value: 0.4,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Rack { rack, slot: 1 },
            descriptor: FxDescriptorId::STUDIO_REVERB,
        });
        model.dispatch(Command::SetStepData {
            rack,
            track,
            pattern: 0,
            step: 0,
            data: StepData::trigger(100 + (r as u8 % 20)),
        });
        model.dispatch(Command::SetMotionLaneStep {
            rack,
            track,
            pattern: 0,
            lane: (r % 6) as u8,
            step: 0,
            value: 200,
        });
        model.dispatch(Command::SetMotionLaneEnabled {
            rack,
            track,
            pattern: 0,
            lane: (r % 6) as u8,
            enabled: true,
        });
        model.dispatch(Command::ApplyEuclideanPattern {
            rack,
            track,
            pattern: 1,
            pulses: 5,
            steps: 16,
            rotation: (r % 4) as u8,
            velocity: 110,
        });
        model.dispatch(Command::SetPatternSwing {
            rack,
            track,
            pattern: 1,
            swing_pct: Some(60),
        });
    }
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerSelectSection(1));
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 1,
        rack: RackId::from_const(0),
    });
    model.dispatch(Command::ArrangerSetSectionBars {
        section: 1,
        bars: 250,
    });
    model.dispatch(Command::ArrangerSetRackPattern {
        section: 1,
        rack: RackId::from_const(1),
        pattern: 250,
    });
    model.dispatch(Command::ArrangerSetTempoOverride {
        section: 1,
        tempo_override_x100: Some(1),
    });
    model.dispatch(Command::SetTouchStripMode(TouchStripMode::User1));
    model.dispatch(Command::SetTouchStripHold(true));
    model.dispatch(Command::SetScaleChordConfig(ScaleChordConfig {
        enabled: true,
        root_note: 2,
        scale: ScaleType::Dorian,
        chord_mode: sp16_model::ChordMode::Triad,
        octave: 3,
    }));
    model.dispatch(Command::SetXyFxMode(sp16_model::XyFxMode::Delay));
    model.dispatch(Command::SetXyFxPosition {
        x: 0.6,
        y: 0.3,
        touch: true,
    });

    let manifest = afs
        .save_bundle_and_mark(&mut model, &bundle)
        .test("save populated bundle")?;
    assert_eq!(manifest.chunks.len(), 1 + RACK_COUNT);
    assert_eq!(manifest.format_version, 2);
    assert_eq!(model.dirty_scenes_mask(), 0);
    let origin = model.loaded_bundle_origin().test("saved origin")?;
    assert_eq!(
        origin.0,
        fs::canonicalize(&bundle).map_err(|e| format!("canon {e}"))?
    );

    let loaded = AtomicFs::load_bundle(&bundle).test("load populated bundle")?;
    assert_eq!(loaded.recovery.outcome, RecoveryOutcome::NoAction);
    assert_eq!(loaded.model.project_name(), "PR16 Bundle");
    assert_eq!(loaded.model.bpm_x100(), 12_875);
    assert_eq!(loaded.model.dirty_scenes_mask(), 0);
    assert_eq!(loaded.model.arranger().sections.len(), 2);
    assert_eq!(loaded.model.arranger().sections[1].bars, 99);
    assert_eq!(
        loaded.model.arranger().sections[1].rack_pattern(RackId::from_const(1)),
        15
    );
    assert_eq!(
        loaded.model.arranger().sections[1].tempo_override_x100,
        Some(MIN_BPM_X100 as u32)
    );
    assert_eq!(loaded.model.touch_strip().mode, TouchStripMode::User1);
    assert!(loaded.model.touch_strip().hold);
    assert_eq!(loaded.model.scale_chord().scale, ScaleType::Dorian);

    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        let track = TrackId::clamped(((r * 3) % TRACK_COUNT) as u8);
        let scene = loaded.model.rack(rack);
        assert_eq!(scene.name, model.rack(rack).name);
        assert_eq!(scene.tracks.len(), TRACK_COUNT);
        assert!((scene.volume - model.rack(rack).volume).abs() < 1e-5);
        let trk = loaded.model.track(rack, track);
        assert_eq!(trk.name, model.track(rack, track).name);
        assert_eq!(trk.sample_id, model.track(rack, track).sample_id);
        assert_eq!(trk.pattern_length, model.track(rack, track).pattern_length);
        assert_eq!(trk.adsr, model.track(rack, track).adsr);
        assert_eq!(trk.lfo, model.track(rack, track).lfo);
        assert_eq!(trk.mod_matrix, model.track(rack, track).mod_matrix);
        assert_eq!(trk.slice_markers, vec![100, 200]);
        assert_eq!(trk.waveform_peaks, vec![(5, 20), (-10, 10)]);
        assert_eq!(trk.loop_start, 512);
        assert_eq!(trk.loop_end, 2_048);
        assert_eq!(trk.reverse, r % 2 == 0);
        assert_eq!(trk.stretch_mode, StretchMode::Wsola);
        assert!((trk.stretch_ratio - 1.25).abs() < 1e-5);
        assert_eq!(trk.source_bpm_x100, 12_000);
        assert_eq!(trk.sidechain_source, Some((0, 0)));
        assert!(trk.sampler_sinc16);
        assert_eq!(trk.midi_track.midi_channel, 5);
        assert_eq!(
            trk.fx_slots[0].descriptor,
            Some(FxDescriptorId::STOCK_FILTER)
        );
        assert_eq!(trk.fx_slots[0].params[0], 0.4);
        assert_eq!(
            scene.fx_slots[1].descriptor,
            Some(FxDescriptorId::STUDIO_REVERB)
        );
        let pat0 = trk.pattern_or_default(0);
        assert!(pat0.steps[0].active);
        assert_eq!(pat0.motion_lanes[r % 6][0], 200);
        assert!(pat0.motion_enabled[r % 6]);
        let pat1 = trk.pattern_or_default(1);
        assert_eq!(pat1.length, 16);
        assert_eq!(pat1.active_step_count(), 5);
        assert_eq!(pat1.swing_pct, Some(60));
    }

    // Incremental dirty-scene save: mutate only Rack 5, save with origin match; others carried over.
    let mut inc = loaded.model;
    assert_eq!(inc.dirty_scenes_mask(), 0);
    let r5 = RackId::from_const(5);
    inc.dispatch(Command::SetTrackSample {
        rack: r5,
        track: TrackId::from_const(0),
        sample_id: Some("samples/incremental.wav".to_owned()),
    });
    assert_eq!(inc.dirty_scenes_mask(), 1u16 << 5);
    let inc_manifest = afs
        .save_bundle_and_mark(&mut inc, &bundle)
        .test("incremental save")?;
    assert_eq!(inc_manifest.chunks.len(), 1 + RACK_COUNT);
    assert_eq!(inc.dirty_scenes_mask(), 0);
    let reloaded = AtomicFs::load_bundle(&bundle).test("reload incremental")?;
    assert_eq!(
        reloaded
            .model
            .track(r5, TrackId::from_const(0))
            .sample_id
            .as_deref(),
        Some("samples/incremental.wav")
    );
    assert_eq!(
        reloaded
            .model
            .track(RackId::from_const(0), TrackId::from_const(0))
            .sample_id
            .as_deref(),
        Some("samples/scene_01.wav")
    );
    assert_eq!(reloaded.model.rack(RackId::from_const(0)).name, "SCENE_01");

    // Cross-destination save must not corrupt original and forces full rewrite.
    let other_bundle = root.join("other_copy.sixteen");
    let mut other = reloaded.model.clone();
    other.dispatch(Command::SetProjectName("Other Copy".to_owned()));
    let _ = afs
        .save_bundle_and_mark(&mut other, &other_bundle)
        .test("save second bundle")?;
    let original_again = AtomicFs::load_bundle(&bundle).test("original intact")?;
    assert_eq!(original_again.model.project_name(), "PR16 Bundle");

    // Path traversal / forbidden path guards & asset path jail.
    assert!(sp16_model::validate_bundle_path(Path::new("ok.sixteen")).is_ok());
    for bad in ["", "../escape.sixteen", "sub/../../escape.sixteen"] {
        assert_eq!(
            sp16_model::validate_bundle_path(Path::new(bad)),
            Err(BundleError::InvalidPath)
        );
    }
    for forbidden in ["/dev/zero", "/sys/class/x", "/proc/self/x"] {
        assert_eq!(
            sp16_model::validate_bundle_path(Path::new(forbidden)),
            Err(BundleError::ForbiddenPath)
        );
    }
    assert!(sp16_model::is_safe_rel_asset_path("samples/kick.wav"));
    for bad_asset in [
        "",
        "/abs.wav",
        "\\win.wav",
        "../escape.wav",
        "samples/../escape.wav",
        "samples/./kick.wav",
        "samples//kick.wav",
        "bad\0name.wav",
        &"a".repeat(600),
    ] {
        assert!(
            !sp16_model::is_safe_rel_asset_path(bad_asset),
            "asset path must be rejected: {bad_asset:?}"
        );
    }

    // Copy base bundle to multiple corruption cases.
    let corrupt_root = root.join("corrupt");
    fs::create_dir_all(&corrupt_root).map_err(|e| format!("mkdir corrupt: {e}"))?;

    let missing_manifest = corrupt_root.join("missing_manifest.sixteen");
    copy_dir_recursive(&bundle, &missing_manifest)?;
    fs::remove_file(missing_manifest.join("manifest.cbor"))
        .map_err(|e| format!("remove manifest: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&missing_manifest).err(),
        Some(BundleError::MissingFile("manifest.cbor".to_owned()))
    );

    let corrupt_manifest = corrupt_root.join("corrupt_manifest.sixteen");
    copy_dir_recursive(&bundle, &corrupt_manifest)?;
    fs::write(corrupt_manifest.join("manifest.cbor"), b"")
        .map_err(|e| format!("truncate manifest: {e}"))?;
    let err = AtomicFs::load_bundle(&corrupt_manifest)
        .err()
        .test("corrupt manifest must error")?;
    assert!(matches!(
        err,
        BundleError::Cbor(_)
            | BundleError::InvalidMagic
            | BundleError::InvalidFieldType(_)
            | BundleError::MissingField(_)
    ));

    let empty_map_manifest = corrupt_root.join("empty_map_manifest.sixteen");
    copy_dir_recursive(&bundle, &empty_map_manifest)?;
    let empty_map = encode_cbor(&CborValue::Map(Vec::new())).test("encode empty map cbor")?;
    fs::write(empty_map_manifest.join("manifest.cbor"), empty_map)
        .map_err(|e| format!("write empty map manifest: {e}"))?;
    assert!(matches!(
        AtomicFs::load_bundle(&empty_map_manifest).err(),
        Some(BundleError::MissingField(_))
    ));

    let corrupt_project = corrupt_root.join("corrupt_project.sixteen");
    copy_dir_recursive(&bundle, &corrupt_project)?;
    let mut raw = fs::read(corrupt_project.join("project.cbor"))
        .map_err(|e| format!("read project cbor: {e}"))?;
    if let Some(last) = raw.last_mut() {
        *last ^= 0x5A;
    }
    fs::write(corrupt_project.join("project.cbor"), raw)
        .map_err(|e| format!("write corrupt project: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&corrupt_project).err(),
        Some(BundleError::ChecksumMismatch {
            path: "project.cbor".to_owned()
        })
    );

    let corrupt_scene = corrupt_root.join("corrupt_scene.sixteen");
    copy_dir_recursive(&bundle, &corrupt_scene)?;
    let scene_path = corrupt_scene.join("scene-02.cbor");
    let mut raw = fs::read(&scene_path).map_err(|e| format!("read scene: {e}"))?;
    raw.truncate(raw.len() / 2);
    fs::write(&scene_path, raw).map_err(|e| format!("write truncated scene: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&corrupt_scene).err(),
        Some(BundleError::ChecksumMismatch {
            path: "scene-02.cbor".to_owned()
        })
    );

    let legacy_bundle = corrupt_root.join("legacy_rank.sixteen");
    copy_dir_recursive(&bundle, &legacy_bundle)?;
    fs::write(legacy_bundle.join("RACK-03.CBOR"), b"legacy")
        .map_err(|e| format!("write legacy rack: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&legacy_bundle).err(),
        Some(BundleError::SchemaConflict("RACK-03.CBOR".to_owned()))
    );
    assert_eq!(
        afs.save_bundle(&reloaded.model, &legacy_bundle).err(),
        Some(BundleError::SchemaConflict("RACK-03.CBOR".to_owned()))
    );

    let not_dir = root.join("plain_file.sixteen");
    fs::write(&not_dir, b"not a directory").map_err(|e| format!("write plain file: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&not_dir).err(),
        Some(BundleError::NotADirectory)
    );
    assert_eq!(
        AtomicFs::load_bundle(Path::new("../escape.sixteen")).err(),
        Some(BundleError::InvalidPath)
    );

    // Stage lock blocks bundle save/load_into.
    let mut locked = reloaded.model.clone();
    locked.dispatch(Command::SetStageLock(true));
    assert_eq!(
        afs.save_bundle(&locked, &bundle).err(),
        Some(BundleError::StageLockActive)
    );
    assert_eq!(
        AtomicFs::load_bundle_into(&mut locked, &bundle).err(),
        Some(BundleError::StageLockActive)
    );
    assert_eq!(locked.project_name(), "PR16 Bundle");

    // Free-space guard refusal (< 256 MiB) and acceptance.
    let low_fs = AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(200 * 1024 * 1024)),
    );
    let low_bundle = root.join("low_space.sixteen");
    assert!(matches!(
        low_fs.save_bundle(&AppModel::new(), &low_bundle),
        Err(BundleError::InsufficientSpace { available, required })
            if available == 200 * 1024 * 1024 && required >= EMMC_MIN_FREE_BYTES
    ));
    assert!(!low_bundle.exists());

    // Fault injection + orphan preservation.
    let fault_bundle = root.join("fault.sixteen");
    let base = AppModel::new();
    let _ = afs
        .save_bundle(&base, &fault_bundle)
        .test("base for fault")?;
    let mut mutated = AppModel::new();
    mutated.dispatch(Command::SetProjectName("Mutated".to_owned()));
    assert_eq!(
        afs.save_bundle_with_fault(&mutated, &fault_bundle, FaultHook::FailAfterPhase2Sync)
            .err(),
        Some(BundleError::InjectedFault(FaultHook::FailAfterPhase2Sync))
    );
    let recovery = AtomicFs::recover(&fault_bundle).test("recover fault")?;
    assert_eq!(recovery.outcome, RecoveryOutcome::QuarantinedStaging);
    assert!(!recovery.orphan_paths.is_empty());
    for orphan in &recovery.orphan_paths {
        assert!(orphan.exists());
    }
    let post_fault = AtomicFs::load_bundle(&fault_bundle).test("load after fault recover")?;
    assert_eq!(post_fault.model.project_name(), "Untitled");

    // Uncommitted staging plus live+old without B.commit: quarantine both without deleting live.
    let wal_dir = root.join("wal_orphans");
    fs::create_dir_all(&wal_dir).map_err(|e| format!("mkdir wal orphans: {e}"))?;
    let wal_bundle = wal_dir.join("wal.sixteen");
    fs::create_dir_all(&wal_bundle).map_err(|e| format!("mkdir live placeholder: {e}"))?;
    fs::create_dir_all(wal_dir.join("wal.sixteen.staging"))
        .map_err(|e| format!("mkdir staging: {e}"))?;
    fs::write(
        wal_dir.join("wal.sixteen.staging").join("partial.txt"),
        b"partial",
    )
    .map_err(|e| format!("write staging partial: {e}"))?;
    fs::create_dir_all(wal_dir.join("wal.sixteen.old")).map_err(|e| format!("mkdir old: {e}"))?;
    let report = AtomicFs::recover(&wal_bundle).test("recover staging+old")?;
    assert_eq!(report.outcome, RecoveryOutcome::QuarantinedStaging);
    assert_eq!(report.orphan_paths.len(), 2);
    assert!(!wal_dir.join("wal.sixteen.staging").exists());
    assert!(!wal_dir.join("wal.sixteen.old").exists());
    assert!(wal_bundle.exists());

    // Corrupt B.commit marker quarantines staging and removes marker without touching live.
    let marker_dir = root.join("wal_marker");
    fs::create_dir_all(&marker_dir).map_err(|e| format!("mkdir marker dir: {e}"))?;
    let marker_bundle = marker_dir.join("marker.sixteen");
    fs::create_dir_all(marker_dir.join("marker.sixteen.staging"))
        .map_err(|e| format!("mkdir marker staging: {e}"))?;
    fs::write(marker_dir.join("marker.sixteen.staging").join("x"), b"x")
        .map_err(|e| format!("write marker staging: {e}"))?;
    fs::write(marker_dir.join("marker.sixteen.B.commit"), b"garbage")
        .map_err(|e| format!("write bad marker: {e}"))?;
    let marker_report = AtomicFs::recover(&marker_bundle).test("recover bad marker")?;
    assert_eq!(marker_report.outcome, RecoveryOutcome::QuarantinedStaging);
    assert_eq!(marker_report.orphan_paths.len(), 1);
    assert!(!marker_dir.join("marker.sixteen.B.commit").exists());
    assert!(!marker_dir.join("marker.sixteen.staging").exists());

    // Real `.preset` store round-trip, rename, list, delete + traversal rejection.
    let preset_dir = root.join("presets");
    let preset = FxPreset::new(
        "PR16 Dub Echo",
        "Delay",
        FxDescriptorId::STUDIO_MULTI_DELAY,
        [0.1, 0.2, 0.3, 0.4, 0.5, 0.6],
    )
    .with_clap_state("org.sp16.wave4.delay", vec![0xDE, 0xAD, 0xBE, 0xEF]);
    let saved_path = PresetStore::save_preset(&preset_dir, &preset).test("save preset")?;
    assert!(saved_path.is_file());
    let loaded_preset = PresetStore::load_preset(&saved_path).test("load preset")?;
    assert_eq!(loaded_preset, preset);
    let listed = PresetStore::list_presets(&preset_dir).test("list presets")?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].filename, "PR16_Dub_Echo.preset");
    let renamed = PresetStore::rename_preset(&preset_dir, "PR16_Dub_Echo.preset", "PR16 Echo 2")
        .test("rename preset")?;
    assert!(renamed.is_file());
    assert_eq!(
        PresetStore::load_preset(&renamed)
            .test("load renamed preset")?
            .name,
        "PR16 Echo 2"
    );
    assert_eq!(
        PresetStore::delete_preset(&preset_dir, "../PR16_Echo_2.preset"),
        Err(PresetError::InvalidPath)
    );
    assert!(PresetStore::delete_preset(&preset_dir, "PR16_Echo_2.preset").is_ok());
    assert!(PresetStore::list_presets(&preset_dir)
        .test("list after delete")?
        .is_empty());

    let _ = fs::remove_dir_all(&root);
    Ok(())
}
