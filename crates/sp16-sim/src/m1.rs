use std::collections::HashSet;
use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};

use sp16_audio::{
    AudioEngine, BlockOutput, OutputRoute as AudioOutputRoute, RtCommand, RtTelemetry,
    TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R, TDM_SLOT_OUT34_L, TDM_SLOT_OUT34_R,
};
use sp16_core::{
    modifier, ControlId, FxSlotId, FxSlotTarget as CoreFxSlotTarget, GestureTrigger, InputRouter,
    PadMode, RackId, ScreenId, StepIdx, SurfaceAction, TouchPoint, TrackId, RACK_COUNT,
    TRACK_COUNT,
};
use sp16_dsp::{
    peak_abs, AhdsrParams, FxParams, PlaybackMode, StockFxKind, BLOCK_FRAMES, F32_EXP_MASK,
    SAMPLE_RATE_F32,
};
use sp16_model::{
    AppModel, AtomicFs, BrowserEntry, BundleError, Command, FaultHook, FixedFreeSpaceChecker,
    FreeSpaceGuard, FxCategoryChip, FxDescriptorId, FxPickerTab, FxSlotTarget as ModelFxSlotTarget,
    MixerLevel, OutputRoute as ModelOutputRoute, PatternLaunchScope, RecoveryOutcome,
};
use sp16_render::{
    DamageTracker, HeadlessRenderer, RendererBackend, SoftwareRasterizer, FRAMEBUFFER_BYTES,
};
use sp16_ui::{
    update, view_with_telemetry, DrawCmd, FxVisualSnapshot as UiFxVisualSnapshot, RenderPlan,
    TelemetrySnapshot, UiMsg, HEADER_H, SCREEN_W,
};

use crate::smoke::{verify_plan_invariants, verify_png_bytes};
use crate::wav::{verify_wav_stereo_pcm16, write_wav_stereo_f32, WavStats, WAV_SAMPLE_RATE_HZ};

pub const REQUIRED_M1_PNGS: [&str; 6] = [
    "wf04-browser-kit.png",
    "wf05-mixer-2level.png",
    "wf06-fx-picker.png",
    "wf07-track-fx-swap.png",
    "wf08-seq-polymeter.png",
    "wf11-arm-mute.png",
];

pub const REQUIRED_M1_WAVS: [&str; 4] = [
    "wf04-browser-kit.wav",
    "wf07-fx-swap.wav",
    "wf09-multirack.wav",
    "wf10-muted-zero-cost.wav",
];

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum WorkflowScope {
    All,
    M0,
    M1,
    M2,
    M3,
    W3,
}

impl WorkflowScope {
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "all" => Some(Self::All),
            "m0" => Some(Self::M0),
            "m1" => Some(Self::M1),
            "m2" => Some(Self::M2),
            "m3" => Some(Self::M3),
            "w3" => Some(Self::W3),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::M0 => "m0",
            Self::M1 => "m1",
            Self::M2 => "m2",
            Self::M3 => "m3",
            Self::W3 => "w3",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "WF-01..WF-22",
            Self::M0 => "WF-01..WF-03",
            Self::M1 => "WF-04..WF-12",
            Self::M2 => "WF-13..WF-17",
            Self::M3 => "WF-18",
            Self::W3 => "WF-19..WF-22",
        }
    }

    pub const fn includes_m0(self) -> bool {
        matches!(self, Self::All | Self::M0)
    }

    pub const fn includes_m1(self) -> bool {
        matches!(self, Self::All | Self::M1)
    }

    pub const fn includes_m2(self) -> bool {
        matches!(self, Self::All | Self::M2)
    }

    pub const fn includes_m3(self) -> bool {
        matches!(self, Self::All | Self::M3)
    }

    pub const fn includes_w3(self) -> bool {
        matches!(self, Self::All | Self::W3)
    }
}

#[derive(Clone, Debug)]
pub struct WavArtifactReport {
    pub filename: String,
    pub path: PathBuf,
    pub stats: WavStats,
}

#[derive(Clone, Debug)]
pub struct WorkflowRecord {
    pub id: &'static str,
    pub milestone: &'static str,
    pub name: &'static str,
    pub pngs: Vec<String>,
    pub wavs: Vec<String>,
    pub summary: String,
}

#[derive(Clone, Debug)]
pub struct M1SuiteResult {
    pub workflows: Vec<WorkflowRecord>,
    pub wav_artifacts: Vec<WavArtifactReport>,
    pub bundle_path: PathBuf,
}

#[inline]
pub fn is_strictly_clean_f32(x: f32) -> bool {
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

pub(crate) fn check_block_output_clean(out: &BlockOutput, context: &str) -> Result<(), String> {
    for (ch_idx, ch) in out.tdm.iter().enumerate() {
        for &s in ch {
            if !is_strictly_clean_f32(s) {
                return Err(format!(
                    "{context}: non-finite/subnormal sample in TDM ch {ch_idx} (0x{:08X})",
                    s.to_bits()
                ));
            }
        }
    }
    for &s in out
        .main_l
        .iter()
        .chain(out.main_r.iter())
        .chain(out.cue_l.iter())
        .chain(out.cue_r.iter())
    {
        if !is_strictly_clean_f32(s) {
            return Err(format!(
                "{context}: non-finite/subnormal sample in main/cue (0x{:08X})",
                s.to_bits()
            ));
        }
    }
    Ok(())
}

/// Converts live `AudioEngine` RT telemetry into a `sp16-ui::TelemetrySnapshot` for
/// genuine Wire-to-Glass rendering via `sp16_ui::view_with_telemetry`.
pub fn telemetry_from_rt(rt: &RtTelemetry) -> TelemetrySnapshot {
    let mut snap = TelemetrySnapshot::default();
    for r in 0..RACK_COUNT {
        snap.rack_vu[r] = (rt.rack_vu[r].max_peak().clamp(0.0, 1.0) * 100.0).round() as u8;
    }
    for t in 0..TRACK_COUNT {
        snap.track_vu[t] =
            (rt.active_rack_track_vu[t].max_peak().clamp(0.0, 1.0) * 100.0).round() as u8;
    }
    snap.master_vu = (rt.master_vu.max_peak().clamp(0.0, 1.0) * 100.0).round() as u8;
    snap.muted_zero_cost_mask = rt.muted_zero_cost_mask;
    snap.dsp_load_pct = rt.dsp_load_pct.clamp(0.0, 100.0).round() as u8;
    snap.eq_spectrum = rt.last_eq_spectrum;
    snap.detected_input_bpm = rt.detected_input_bpm;
    let fv = &rt.focused_fx_visual;
    snap.fx_visual = UiFxVisualSnapshot {
        input_level: rt_db_to_unit_level(fv.comp_in_db),
        output_level: rt_db_to_unit_level(fv.comp_out_db),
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
    snap
}

#[inline]
fn rt_db_to_unit_level(db: f32) -> f32 {
    if !db.is_finite() || db <= -60.0 {
        return 0.0;
    }
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

pub(crate) fn make_sine_sample(
    freq_hz: f32,
    frames: usize,
    amp: f32,
    fade_edge: usize,
) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames);
    let edge = fade_edge.min(frames / 2);
    for i in 0..frames {
        let mut env = 1.0f32;
        if edge > 0 {
            if i < edge {
                env = (i as f32) / (edge as f32);
            } else if i + edge >= frames {
                env = ((frames - 1 - i) as f32) / (edge as f32);
            }
        }
        let s = amp * env * (TAU * freq_hz * (i as f32) / SAMPLE_RATE_F32).sin();
        out.push(s);
    }
    out
}

pub(crate) fn append_block_main_stereo(out: &BlockOutput, dst: &mut Vec<f32>) {
    for i in 0..BLOCK_FRAMES {
        dst.push(out.main_l[i]);
        dst.push(out.main_r[i]);
    }
}

pub(crate) fn plan_contains_text(plan: &RenderPlan, needle: &str) -> bool {
    plan.commands.iter().any(|cmd| match cmd {
        DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } => text.contains(needle),
        _ => false,
    })
}

pub(crate) fn find_hit_center(
    plan: &RenderPlan,
    expected: UiMsg,
    label: &str,
) -> Result<TouchPoint, String> {
    plan.hit_targets
        .iter()
        .chain(plan.compact_hit_targets.iter())
        .rev()
        .find_map(|target| {
            if target.action == expected {
                let cx = (target.rect.x + (target.rect.w as i16) / 2) as u16;
                let cy = (target.rect.y + (target.rect.h as i16) / 2) as u16;
                Some(TouchPoint::new_clamped(cx, cy))
            } else {
                None
            }
        })
        .ok_or_else(|| {
            format!(
                "missing touch target '{label}' ({expected:?}) on {:?}",
                plan.active_screen
            )
        })
}

fn verify_zero_overlap_bands(plan: &RenderPlan, label: &str) -> Result<(), String> {
    if plan.active_screen == ScreenId::TouchCal {
        return Ok(());
    }
    let scrim_y = HEADER_H as i16;
    let body_h = sp16_ui::BODY_H;
    let scrim = sp16_ui::RectI16::new(0, scrim_y, SCREEN_W, body_h);
    let scrim_pos = plan.hit_targets.iter().position(|t| t.rect == scrim);

    let mut header_rects = Vec::new();
    let mut body_rects = Vec::new();
    let mut modal_rects = Vec::new();
    let mut footer_rects = Vec::new();

    for (idx, target) in plan.hit_targets.iter().enumerate() {
        let r = target.rect;
        if let Some(sp) = scrim_pos {
            if idx == sp {
                continue;
            }
            if idx > sp {
                modal_rects.push(r);
                continue;
            }
        }
        if r.bottom() <= i32::from(HEADER_H) {
            header_rects.push(r);
        } else if r.y >= scrim_y && r.bottom() <= i32::from(HEADER_H + body_h) {
            body_rects.push(r);
        } else {
            footer_rects.push(r);
        }
    }

    for (layer, rects) in [
        ("header", &header_rects),
        ("body", &body_rects),
        ("modal", &modal_rects),
        ("footer", &footer_rects),
    ] {
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[(i + 1)..] {
                if a.intersects(*b) {
                    return Err(format!(
                        "{label}: overlapping {layer} targets {a:?} and {b:?} on {:?}",
                        plan.active_screen
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Renders a `RenderPlan` through both `HeadlessRenderer` and `SoftwareRasterizer`, verifies
/// chrome/touch/LED/overlap invariants + non-blank pixel diversity + PNG CRC/IHDR + on-disk round-trip.
pub fn render_and_capture_png_checked(
    plan: &RenderPlan,
    out_dir: &Path,
    filename: &str,
    expect_header: bool,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<usize, String> {
    verify_plan_invariants(plan, expect_header)?;
    verify_zero_overlap_bands(plan, filename)?;

    let mut tracker = DamageTracker::new();
    tracker.mark_full_screen();

    let mut headless = HeadlessRenderer::new();
    headless
        .submit(plan, tracker.rects())
        .map_err(|err| format!("{filename}: HeadlessRenderer failed: {err:?}"))?;

    let mut rast = SoftwareRasterizer::new();
    rast.submit(plan, tracker.rects())
        .map_err(|err| format!("{filename}: SoftwareRasterizer failed: {err:?}"))?;

    let fb = rast.framebuffer();
    if fb.len() != FRAMEBUFFER_BYTES {
        return Err(format!("{filename}: framebuffer size mismatch"));
    }

    let first_px = [fb[0], fb[1], fb[2], fb[3]];
    let mut non_bg_pixels = 0usize;
    let mut distinct_colors: HashSet<[u8; 4]> = HashSet::new();
    for chunk in fb.chunks_exact(4) {
        let px = [chunk[0], chunk[1], chunk[2], chunk[3]];
        if px != first_px {
            non_bg_pixels += 1;
        }
        if distinct_colors.len() < 64 {
            distinct_colors.insert(px);
        }
    }
    if distinct_colors.len() < 4 || non_bg_pixels < 5_000 {
        return Err(format!(
            "{filename}: rendered framebuffer appears blank (distinct_colors={}, non_bg_pixels={non_bg_pixels})",
            distinct_colors.len()
        ));
    }

    let png = rast
        .to_png()
        .map_err(|err| format!("{filename}: PNG encode failed: {err:?}"))?;
    verify_png_bytes(&png, filename)?;

    let out_path = out_dir.join(filename);
    fs::write(&out_path, &png).map_err(|err| format!("{filename}: failed to write PNG: {err}"))?;

    let on_disk =
        fs::read(&out_path).map_err(|err| format!("{filename}: failed to read PNG: {err}"))?;
    verify_png_bytes(&on_disk, filename)?;
    if on_disk != png {
        return Err(format!("{filename}: on-disk PNG mismatch after write"));
    }

    captured.push((filename.to_owned(), png));
    Ok(distinct_colors.len())
}

pub(crate) fn write_and_verify_wav(
    out_dir: &Path,
    filename: &str,
    interleaved: &[f32],
    min_rms: f32,
) -> Result<WavArtifactReport, String> {
    let expected_frames = interleaved.len() / 2;
    let path = out_dir.join(filename);
    let stats = write_wav_stereo_f32(&path, WAV_SAMPLE_RATE_HZ, interleaved)?;
    if stats.non_finite_scrubbed != 0 {
        return Err(format!(
            "{filename}: detected {} non-finite samples during WAV write",
            stats.non_finite_scrubbed
        ));
    }
    if stats.peak_abs > 1.0 || stats.rms < min_rms {
        return Err(format!(
            "{filename}: WAV stats out of range (rms={:.4} < {min_rms}, peak={:.4})",
            stats.rms, stats.peak_abs
        ));
    }

    let raw = fs::read(&path).map_err(|err| format!("{filename}: failed to read WAV: {err}"))?;
    let verified = verify_wav_stereo_pcm16(&raw, WAV_SAMPLE_RATE_HZ, expected_frames)?;
    if verified.peak_abs > 1.0 || verified.rms < min_rms {
        return Err(format!(
            "{filename}: verified PCM16 WAV stats out of range (rms={:.4}, peak={:.4})",
            verified.rms, verified.peak_abs
        ));
    }

    Ok(WavArtifactReport {
        filename: filename.to_owned(),
        path,
        stats,
    })
}

/// WF-04: Live Kit-Build `SampleBrowser` stays open across loading samples onto `R1 T1..T4` +
/// switching to `R2 T1` (`HOLD SCENE + Pad 2`), renders `wf04-browser-kit.png` (`800x480`,
/// non-blank, distinct pixels) + triggers all loaded samples in `AudioEngine` verifying real
/// non-zero RMS WAV (`wf04-browser-kit.wav`).
fn run_wf04(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
    wavs: &mut Vec<WavArtifactReport>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut engine = AudioEngine::new();
    let r1 = RackId::from_const(0);
    let r2 = RackId::from_const(1);

    let kit_specs: [(&str, &str, f32); 5] = [
        ("kits/bd_909.wav", "BD_909.WAV", 110.0),
        ("kits/sd_808.wav", "SD_808.WAV", 220.0),
        ("kits/ch_hat.wav", "CH_HAT.WAV", 880.0),
        ("kits/cl_clap.wav", "CL_CLAP.WAV", 440.0),
        ("kits/bass_sub.wav", "BASS_SUB.WAV", 164.8),
    ];

    model.dispatch(Command::SetBrowserEntries(
        kit_specs
            .iter()
            .map(|(path, name, _)| BrowserEntry::sample(*path, *name, 350, WAV_SAMPLE_RATE_HZ, 1))
            .collect(),
    ));

    let _ = update(&mut model, UiMsg::OpenSampleBrowser);
    if model.active_screen() != ScreenId::SampleBrowser {
        return Err("WF-04: failed to open SampleBrowser".to_owned());
    }

    // Load samples onto R1 T1..T4 via live Pad taps + [LOAD], asserting browser NEVER closes!
    for (idx, (sample_path, _, freq_hz)) in kit_specs[..4].iter().enumerate() {
        let track = TrackId::clamped(idx as u8);
        let _ = update(
            &mut model,
            UiMsg::Surface(SurfaceAction::TriggerPad {
                index: idx as u8,
                velocity: 112,
            }),
        );
        if model.active_screen() != ScreenId::SampleBrowser {
            return Err(format!(
                "WF-04: SampleBrowser closed on Pad {} tap",
                idx + 1
            ));
        }
        if model.sample_browser().target.rack != r1 || model.sample_browser().target.track != track
        {
            return Err(format!(
                "WF-04: SoundTarget mismatch on R1 T{} tap",
                idx + 1
            ));
        }

        let _ = update(&mut model, UiMsg::SelectBrowserCursor(idx));
        let tel = TelemetrySnapshot::from_snapshot(&model.snapshot());
        let plan = view_with_telemetry(&model.snapshot(), &tel);
        let load_pt = find_hit_center(&plan, UiMsg::BrowserLoadSelected, "LOAD button")?;
        let _ = update(&mut model, UiMsg::TouchDown(load_pt));

        if model.active_screen() != ScreenId::SampleBrowser {
            return Err(format!(
                "WF-04: SampleBrowser closed after loading R1 T{}",
                idx + 1
            ));
        }
        if model.track(r1, track).sample_id.as_deref() != Some(*sample_path) {
            return Err(format!("WF-04: sample not bound to R1 T{}", idx + 1));
        }

        let pcm = make_sine_sample(*freq_hz, 3_600, 0.55, 32);
        engine
            .load_track_sample_mono(r1, track, &pcm)
            .map_err(|err| {
                format!("WF-04: failed to load AudioEngine sample R1 T{idx}: {err:?}")
            })?;
    }

    // Switch to R2 T1 via HOLD SCENE + Pad 2 (`SetRack { rack: R2 }`) + Pad 1 (`TriggerPad { index: 0 }`)
    // without closing SampleBrowser!
    let _ = update(
        &mut model,
        UiMsg::Surface(SurfaceAction::SetRack { rack: r2 }),
    );
    if model.active_screen() != ScreenId::SampleBrowser || model.sample_browser().target.rack != r2
    {
        return Err(
            "WF-04: HOLD SCENE + Pad 2 did not switch SoundTarget to R2 while keeping browser open"
                .to_owned(),
        );
    }
    let _ = update(
        &mut model,
        UiMsg::Surface(SurfaceAction::TriggerPad {
            index: 0,
            velocity: 118,
        }),
    );
    if model.active_screen() != ScreenId::SampleBrowser
        || model.sample_browser().target.rack != r2
        || model.sample_browser().target.track != TrackId::from_const(0)
    {
        return Err(
            "WF-04: Pad 1 did not target R2 T1 while keeping SampleBrowser open".to_owned(),
        );
    }

    let _ = update(&mut model, UiMsg::SelectBrowserCursor(4));
    let _ = update(&mut model, UiMsg::BrowserLoadSelected);
    if model.active_screen() != ScreenId::SampleBrowser
        || model.track(r2, TrackId::from_const(0)).sample_id.as_deref() != Some(kit_specs[4].0)
    {
        return Err("WF-04: loading R2 T1 failed or closed SampleBrowser".to_owned());
    }
    let r2_pcm = make_sine_sample(kit_specs[4].2, 4_800, 0.60, 32);
    engine
        .load_track_sample_mono(r2, TrackId::from_const(0), &r2_pcm)
        .map_err(|err| format!("WF-04: failed to load AudioEngine sample R2 T1: {err:?}"))?;

    // Trigger all 5 loaded samples across staggered audio blocks and capture stereo WAV!
    let trigger_schedule: [(usize, RackId, TrackId); 5] = [
        (0, r1, TrackId::from_const(0)),
        (40, r1, TrackId::from_const(1)),
        (80, r1, TrackId::from_const(2)),
        (120, r1, TrackId::from_const(3)),
        (160, r2, TrackId::from_const(0)),
    ];
    let total_blocks = 260usize;
    let mut audio_interleaved = Vec::with_capacity(total_blocks * BLOCK_FRAMES * 2);
    let mut active_voice_seen = false;

    for blk in 0..total_blocks {
        for &(sched_blk, rack, track) in &trigger_schedule {
            if blk == sched_blk {
                engine
                    .push_command(RtCommand::TriggerTrack {
                        rack,
                        track,
                        velocity: 120,
                        pitch_semitones: 0,
                        sample_offset: 0,
                    })
                    .map_err(|_| "WF-04: command ring full".to_owned())?;
            }
        }
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-04")?;
        append_block_main_stereo(out, &mut audio_interleaved);
        if engine.last_telemetry().active_voices > 0 {
            active_voice_seen = true;
        }
    }
    if !active_voice_seen {
        return Err("WF-04: AudioEngine never activated voices for loaded kit".to_owned());
    }

    let wav_rep = write_and_verify_wav(out_dir, "wf04-browser-kit.wav", &audio_interleaved, 0.05)?;

    // Render SampleBrowser with live RT telemetry and assert TARGET: R02 · T01 breadcrumb.
    let live_tel = telemetry_from_rt(engine.last_telemetry());
    let plan = view_with_telemetry(&model.snapshot(), &live_tel);
    if !plan_contains_text(&plan, "TARGET: R02 · T01") {
        return Err("WF-04: SampleBrowser missing 'TARGET: R02 · T01' breadcrumb".to_owned());
    }
    let colors =
        render_and_capture_png_checked(&plan, out_dir, "wf04-browser-kit.png", true, captured)?;

    let summary = format!(
        "5 kit samples loaded across R1 T1..T4 & R2 T1 without closing browser; WAV rms={:.3} peak={:.3}, PNG colors={colors}",
        wav_rep.stats.rms, wav_rep.stats.peak_abs
    );
    wavs.push(wav_rep);

    Ok(WorkflowRecord {
        id: "WF-04",
        milestone: "M1",
        name: "Live Kit-Build SampleBrowser + Multi-Track Audio",
        pngs: vec!["wf04-browser-kit.png".to_owned()],
        wavs: vec!["wf04-browser-kit.wav".to_owned()],
        summary,
    })
}

/// WF-05: 2-level Mixer (`[RACKS 1-16]` & `[R01 TRACKS]`), route track to `Out34` and verify TDM
/// channels reflect `Out34` + `wf05-mixer-2level.png`.
fn run_wf05(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut engine = AudioEngine::new();
    let router = InputRouter::new();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);
    let t2 = TrackId::from_const(1);

    // Open Mixer via SHIFT + SCENE (InputRouter -> SurfaceAction::OpenScreen(Mixer)).
    let Some(open_mix) = router.resolve(
        ControlId::SceneBtn,
        GestureTrigger::Tap,
        modifier::SHIFT,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-05: SHIFT + SCENE did not resolve".to_owned());
    };
    let _ = update(&mut model, UiMsg::Surface(open_mix));
    if model.active_screen() != ScreenId::Mixer || model.mixer_level() != MixerLevel::Racks1To16 {
        return Err("WF-05: SHIFT + SCENE did not open Mixer at [RACKS 1-16]".to_owned());
    }

    // Verify Level 1 [RACKS 1-16] view invariants and rack volume adjustment.
    let _ = update(
        &mut model,
        UiMsg::AdjustRackVolume {
            rack: r1,
            delta_pct: -5,
        },
    );
    let level1_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    verify_plan_invariants(&level1_plan, true)?;
    verify_zero_overlap_bands(&level1_plan, "WF-05 level1")?;

    // Switch to full-height [R01 TRK] zoom mode via real touch hit-test on Split-Screen Mixer.
    let mut ui = sp16_ui::UiState::default();
    let r1_tracks_pt = find_hit_center(
        &level1_plan,
        UiMsg::SetMixerViewMode(sp16_ui::MixerViewMode::Tracks),
        "[TRACKS] tab",
    )?;
    let _ = sp16_ui::update_ui(&mut model, &mut ui, UiMsg::TouchDown(r1_tracks_pt));
    if ui.mixer_mode != sp16_ui::MixerViewMode::Tracks {
        return Err("WF-05: failed to switch Mixer to [TRACKS]".to_owned());
    }

    // Cycle T01 output route Main -> Out12 -> Out34 via touch target.
    for expected_route in [ModelOutputRoute::Out12, ModelOutputRoute::Out34] {
        let cur_plan = view_with_telemetry(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
        );
        let route_pt = find_hit_center(
            &cur_plan,
            UiMsg::CycleTrackOutputRoute(t1),
            "T01 route pill",
        )?;
        let _ = update(&mut model, UiMsg::TouchDown(route_pt));
        if model.track(r1, t1).output_route != expected_route {
            return Err(format!("WF-05: expected T01 route {expected_route:?}"));
        }
    }

    // Mirror routing in real AudioEngine and verify TDM slots 8/10 (Out34) vs 12/14 (Main)!
    let tone_t1 = make_sine_sample(440.0, 2_048, 0.70, 16);
    let tone_t2 = make_sine_sample(330.0, 2_048, 0.50, 16);
    engine
        .load_track_sample_mono(r1, t1, &tone_t1)
        .map_err(|err| format!("WF-05: load T1 failed: {err:?}"))?;
    engine
        .load_track_sample_mono(r1, t2, &tone_t2)
        .map_err(|err| format!("WF-05: load T2 failed: {err:?}"))?;

    engine.apply_command(RtCommand::SetTrackOutputRoute {
        rack: r1,
        track: t1,
        route: AudioOutputRoute::Out34,
    });
    engine.apply_command(RtCommand::TriggerTrack {
        rack: r1,
        track: t1,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });

    // Block 1 finishes 64-sample SelectorFade; block 2 is 100% isolated on TDM Out34 (slots 8/10)!
    let b1 = engine.process_block_with_elapsed_us(300.0).clone();
    check_block_output_clean(&b1, "WF-05 block1")?;
    let b2 = engine.process_block_with_elapsed_us(300.0).clone();
    check_block_output_clean(&b2, "WF-05 block2")?;

    let out34_l_peak = peak_abs(&b2.tdm[TDM_SLOT_OUT34_L]);
    let out34_r_peak = peak_abs(&b2.tdm[TDM_SLOT_OUT34_R]);
    let main_l_peak_isolated = peak_abs(&b2.tdm[TDM_SLOT_MAIN_L]);
    let main_r_peak_isolated = peak_abs(&b2.tdm[TDM_SLOT_MAIN_R]);
    if out34_l_peak <= 0.20 || out34_r_peak <= 0.20 {
        return Err(format!(
            "WF-05: TDM Out34 L/R missing signal (L={out34_l_peak:.4}, R={out34_r_peak:.4})"
        ));
    }
    if main_l_peak_isolated > 1e-4 || main_r_peak_isolated > 1e-4 {
        return Err(format!(
            "WF-05: Out34-routed track bled into TDM Main (L={main_l_peak_isolated:.5}, R={main_r_peak_isolated:.5})"
        ));
    }

    // Now trigger T2 (routed to Main) so live telemetry has active Track + Master VUs for PNG capture.
    engine.apply_command(RtCommand::TriggerTrack {
        rack: r1,
        track: t2,
        velocity: 120,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    let b3 = engine.process_block_with_elapsed_us(300.0).clone();
    check_block_output_clean(&b3, "WF-05 block3")?;
    let main_l_with_t2 = peak_abs(&b3.tdm[TDM_SLOT_MAIN_L]);
    if main_l_with_t2 <= 0.10 {
        return Err(format!(
            "WF-05: Main-routed T2 missing signal ({main_l_with_t2:.4})"
        ));
    }

    model.dispatch(Command::TogglePlay);
    let live_tel = telemetry_from_rt(engine.last_telemetry());
    let level2_plan = view_with_telemetry(&model.snapshot(), &live_tel);
    if !plan_contains_text(&level2_plan, "3-4") {
        return Err("WF-05: Mixer Level 2 did not display '3-4' Out34 route badge".to_owned());
    }
    let colors = render_and_capture_png_checked(
        &level2_plan,
        out_dir,
        "wf05-mixer-2level.png",
        true,
        captured,
    )?;

    Ok(WorkflowRecord {
        id: "WF-05",
        milestone: "M1",
        name: "2-Level Mixer + Out34 TDM Routing",
        pngs: vec!["wf05-mixer-2level.png".to_owned()],
        wavs: Vec::new(),
        summary: format!(
            "TDM Out34 L/R peak={out34_l_peak:.3}/{out34_r_peak:.3} (Main bleed={main_l_peak_isolated:.5}), PNG colors={colors}"
        ),
    })
}

/// WF-06: Track View 6-node strip -> select `FX2` (slot index 1) -> open unified `FxPickerSheet` ->
/// assign `StockDelay` -> assert `FX2 == StockDelay` AND `FX1` remained untouched (`EMPTY`, NEVER
/// overwritten!), render `wf06-fx-picker.png`.
fn run_wf06(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut engine = AudioEngine::new();
    let router = InputRouter::new();
    let r2 = RackId::from_const(1);
    let t4 = TrackId::from_const(3);

    // Non-Rack-1 focus proves zero Rack-1 pinning!
    model.dispatch(Command::SelectRack(r2));
    model.dispatch(Command::SelectTrack(t4));
    let Some(open_trk) = router.resolve(
        ControlId::TrackBtn,
        GestureTrigger::Tap,
        modifier::SHIFT,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-06: SHIFT + TRACK did not resolve".to_owned());
    };
    let _ = update(&mut model, UiMsg::Surface(open_trk));
    if model.active_screen() != ScreenId::TrackView {
        return Err("WF-06: SHIFT + TRACK did not open TrackView".to_owned());
    }

    // Step 6-node strip: SRC(0) -> ADSR(1) -> LFO(2) -> FX1(3) -> FX2(4).
    for _ in 0..4 {
        let _ = update(&mut model, UiMsg::SelectorStep(1));
    }
    if model.track(r2, t4).selected_fx_slot != 1 {
        return Err("WF-06: rotary selector failed to focus FX2 (slot 1)".to_owned());
    }
    if model.track(r2, t4).fx_slots[0].descriptor.is_some() {
        return Err("WF-06: FX1 was not initially EMPTY".to_owned());
    }

    // Press SelectorPush -> opens unified FxPickerSheet bound strictly to R02·T04·FX2 (slot 1).
    let _ = update(&mut model, UiMsg::SelectorPush);
    let expected_target = ModelFxSlotTarget::Track {
        rack: r2,
        track: t4,
        slot: 1,
    };
    if !model.fx_picker().open || model.fx_picker().target != expected_target {
        return Err(format!(
            "WF-06: FxPickerSheet target mismatch (open={}, target={:?})",
            model.fx_picker().open,
            model.fx_picker().target
        ));
    }

    // Filter [STOCK] + [DELAY] and capture wf06-fx-picker.png with live telemetry.
    let _ = update(&mut model, UiMsg::SetFxPickerTab(FxPickerTab::Stock));
    let _ = update(
        &mut model,
        UiMsg::SetFxPickerCategory(FxCategoryChip::Delay),
    );
    let picker_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    if !plan_contains_text(&picker_plan, "R02·T04·FX2")
        || !plan_contains_text(&picker_plan, "STOCK")
        || !plan_contains_text(&picker_plan, "STUDIO")
        || !plan_contains_text(&picker_plan, "PLUGIN")
    {
        return Err("WF-06: FxPickerSheet missing target breadcrumb or 3-tab chrome".to_owned());
    }
    let colors = render_and_capture_png_checked(
        &picker_plan,
        out_dir,
        "wf06-fx-picker.png",
        true,
        captured,
    )?;

    // Tap [ASSIGN] via hit-test -> assigns STOCK_DELAY strictly to FX2 (slot 1), leaving FX1 EMPTY!
    let assign_pt = find_hit_center(
        &picker_plan,
        UiMsg::AssignSelectedFxFromPicker,
        "[ASSIGN] button",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(assign_pt));

    if model.fx_picker().open {
        return Err("WF-06: FxPickerSheet did not close after ASSIGN".to_owned());
    }
    if model.track(r2, t4).fx_slots[1].descriptor != Some(FxDescriptorId::STOCK_DELAY) {
        return Err(format!(
            "WF-06: FX2 was not assigned STOCK_DELAY (got {:?})",
            model.track(r2, t4).fx_slots[1].descriptor
        ));
    }
    if model.track(r2, t4).fx_slots[0].descriptor.is_some() {
        return Err(
            "WF-06: INV-V3-08 VIOLATION — FX1 was overwritten when assigning FX2!".to_owned(),
        );
    }
    if model.track(r2, t4).fx_slots[2].descriptor.is_some() {
        return Err("WF-06: FX3 was unexpectedly modified".to_owned());
    }

    // Mirror into AudioEngine and verify exact slot isolation.
    engine
        .assign_fx(
            CoreFxSlotTarget::Track {
                rack: r2,
                track: t4,
                slot: FxSlotId::from_const(1),
            },
            StockFxKind::Delay,
        )
        .map_err(|err| format!("WF-06: AudioEngine assign_fx(FX2) failed: {err:?}"))?;
    if engine.track_fx.slot_kind(r2, t4, 1) != Some(StockFxKind::Delay)
        || engine.track_fx.slot_kind(r2, t4, 0).is_some()
    {
        return Err("WF-06: AudioEngine track FX slot isolation failed".to_owned());
    }

    Ok(WorkflowRecord {
        id: "WF-06",
        milestone: "M1",
        name: "Track View 6-Node Strip + FxPickerSheet FX2 Isolation",
        pngs: vec!["wf06-fx-picker.png".to_owned()],
        wavs: Vec::new(),
        summary: format!(
            "R02·T04·FX2 assigned STOCK_DELAY while FX1 remained EMPTY in AppModel & AudioEngine; PNG colors={colors}"
        ),
    })
}

/// WF-07: Load `StockFilter` on `FX1` and `StockDrive` on `FX2` -> `SwapTrackFxSlots(0, 1)` during
/// live audio playback -> assert `441`-sample crossfade produces continuous audio with bounded max
/// sample-to-sample click delta (`< 0.35`) and renders `wf07-track-fx-swap.png` + `wf07-fx-swap.wav`.
fn run_wf07(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
    wavs: &mut Vec<WavArtifactReport>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut engine = AudioEngine::new();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);

    model.dispatch(Command::SetScreen(ScreenId::TrackView));
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 1,
        },
        descriptor: FxDescriptorId::STOCK_DRIVE,
    });
    model.dispatch(Command::SelectTrackFxSlot {
        rack: r1,
        track: t1,
        slot: 1,
    });
    model.dispatch(Command::TogglePlay);

    // Mirror FX1=Filter, FX2=Drive on AudioEngine with continuous looped 220 Hz sine wave.
    let sine_loop = make_sine_sample(220.0, 44_100, 0.42, 0);
    engine
        .load_track_sample_mono(r1, t1, &sine_loop)
        .map_err(|err| format!("WF-07: load_track_sample_mono failed: {err:?}"))?;
    engine.apply_command(RtCommand::SetTrackPlaybackMode {
        rack: r1,
        track: t1,
        mode: PlaybackMode::Loop,
    });
    engine.apply_command(RtCommand::SetTrackEnv {
        rack: r1,
        track: t1,
        params: AhdsrParams::new(64, 0, 0, 1.0, 256),
    });

    let fx1_target = CoreFxSlotTarget::Track {
        rack: r1,
        track: t1,
        slot: FxSlotId::from_const(0),
    };
    let fx2_target = CoreFxSlotTarget::Track {
        rack: r1,
        track: t1,
        slot: FxSlotId::from_const(1),
    };
    engine
        .assign_fx(fx1_target, StockFxKind::Filter)
        .map_err(|err| format!("WF-07: assign FX1 Filter failed: {err:?}"))?;
    engine
        .assign_fx(fx2_target, StockFxKind::Drive)
        .map_err(|err| format!("WF-07: assign FX2 Drive failed: {err:?}"))?;
    let _ = engine.set_fx_params(fx1_target, FxParams([0.55, 0.10, 0.0, 0.0, 0.0, 1.0]));
    let _ = engine.set_fx_params(fx2_target, FxParams([0.35, 0.60, 0.0, 0.50, 0.0, 1.0]));

    engine.apply_command(RtCommand::TriggerTrack {
        rack: r1,
        track: t1,
        velocity: 120,
        pitch_semitones: 0,
        sample_offset: 0,
    });

    let total_blocks = 160usize; // 10,240 frames ~= 0.232 s
    let swap_block = 40usize;
    let mut audio_interleaved = Vec::with_capacity(total_blocks * BLOCK_FRAMES * 2);
    let mut prev_l = 0.0f32;
    let mut prev_r = 0.0f32;
    let mut max_swap_delta = 0.0f32;
    let mut observed_reordering = false;

    for blk in 0..total_blocks {
        if blk == swap_block {
            // Execute SwapTrackFxSlots(0, 1) on BOTH AppModel and AudioEngine!
            let _ = update(
                &mut model,
                UiMsg::SwapTrackFxSlots {
                    slot_a: 0,
                    slot_b: 1,
                },
            );
            engine
                .push_command(RtCommand::SwapTrackFxSlots {
                    rack: r1,
                    track: t1,
                    slot_a: 0,
                    slot_b: 1,
                })
                .map_err(|_| "WF-07: command ring full on swap".to_owned())?;
        }

        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-07")?;

        // Measure sample-to-sample step delta across swap window (and post-attack steady state).
        for i in 0..BLOCK_FRAMES {
            let l = out.main_l[i];
            let r = out.main_r[i];
            if blk >= swap_block && blk < swap_block + 12 {
                let dl = (l - prev_l).abs();
                let dr = (r - prev_r).abs();
                if dl > max_swap_delta {
                    max_swap_delta = dl;
                }
                if dr > max_swap_delta {
                    max_swap_delta = dr;
                }
            }
            prev_l = l;
            prev_r = r;
        }
        append_block_main_stereo(out, &mut audio_interleaved);

        if blk == swap_block && engine.track_fx.is_track_reordering(r1, t1) {
            observed_reordering = true;
        }
        if blk >= swap_block + 8 && engine.track_fx.is_track_reordering(r1, t1) {
            return Err("WF-07: 441-sample crossfade did not complete within 8 blocks".to_owned());
        }
    }

    if !observed_reordering {
        return Err("WF-07: 441-sample crossfade reorder was not engaged on swap block".to_owned());
    }
    if max_swap_delta >= 0.35 {
        return Err(format!(
            "WF-07: FX swap click delta {max_swap_delta:.4} exceeded 0.35 ceiling"
        ));
    }
    if model.track(r1, t1).fx_slots[0].descriptor != Some(FxDescriptorId::STOCK_DRIVE)
        || model.track(r1, t1).fx_slots[1].descriptor != Some(FxDescriptorId::STOCK_FILTER)
        || engine.track_fx.slot_kind(r1, t1, 0) != Some(StockFxKind::Drive)
        || engine.track_fx.slot_kind(r1, t1, 1) != Some(StockFxKind::Filter)
    {
        return Err("WF-07: swapped FX1/FX2 state mismatch in AppModel or AudioEngine".to_owned());
    }

    let wav_rep = write_and_verify_wav(out_dir, "wf07-fx-swap.wav", &audio_interleaved, 0.05)?;
    let live_tel = telemetry_from_rt(engine.last_telemetry());
    let trk_plan = view_with_telemetry(&model.snapshot(), &live_tel);
    if !plan_contains_text(&trk_plan, "WARM DRIVE") || !plan_contains_text(&trk_plan, "SVF FILTER")
    {
        return Err("WF-07: TrackView missing swapped WARM DRIVE / SVF FILTER labels".to_owned());
    }
    let colors = render_and_capture_png_checked(
        &trk_plan,
        out_dir,
        "wf07-track-fx-swap.png",
        true,
        captured,
    )?;

    let summary = format!(
        "FX1<->FX2 441-sample swap completed cleanly; max_delta={max_swap_delta:.4} (<0.35), WAV rms={:.3}, PNG colors={colors}",
        wav_rep.stats.rms
    );
    wavs.push(wav_rep);

    Ok(WorkflowRecord {
        id: "WF-07",
        milestone: "M1",
        name: "Track FX1<->FX2 441-Sample Clickless Swap",
        pngs: vec!["wf07-track-fx-swap.png".to_owned()],
        wavs: vec!["wf07-fx-swap.wav".to_owned()],
        summary,
    })
}

/// WF-08: Sequencer polymeter (`R1 T1 len=16`, `R1 T2 len=12` -> 48-step polyrhythm) + 3-scope
/// Pattern Launch (`All | Rack | Track`), render `wf08-seq-polymeter.png`.
fn run_wf08(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut engine = AudioEngine::new();
    let router = InputRouter::new();
    let r1 = RackId::from_const(0);
    let r2 = RackId::from_const(1);
    let t1 = TrackId::from_const(0);
    let t2 = TrackId::from_const(1);

    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Sequencer));
    model.dispatch(Command::SelectTrack(t2));

    // SHIFT + PATTERN opens amber POLYMETER banner; tap step 12 -> sets R1 T2 length to 12.
    let Some(poly_act) = router.resolve(
        ControlId::PatternBtn,
        GestureTrigger::Tap,
        modifier::SHIFT,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-08: SHIFT + PATTERN did not resolve".to_owned());
    };
    let _ = update(&mut model, UiMsg::Surface(poly_act));
    let poly_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    if !plan_contains_text(&poly_plan, "POLYMETER") {
        return Err("WF-08: SHIFT + PATTERN did not display POLYMETER banner".to_owned());
    }

    let step12_pt = find_hit_center(&poly_plan, UiMsg::SetTrackPatternLength(12), "step 12 tile")?;
    let _ = update(&mut model, UiMsg::TouchDown(step12_pt));
    if model.track(r1, t1).pattern_length != 16 || model.track(r1, t2).pattern_length != 12 {
        return Err("WF-08: polymeter lengths did not set to R1 T1=16 / R1 T2=12".to_owned());
    }

    // Capture wf08-seq-polymeter.png showing the active amber POLYMETER banner (LEN: 12/64).
    let captured_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    let colors = render_and_capture_png_checked(
        &captured_plan,
        out_dir,
        "wf08-seq-polymeter.png",
        true,
        captured,
    )?;
    let _ = update(&mut model, UiMsg::TogglePolymeterBanner);

    // Verify exact 48-step polyrhythm (LCM(16, 12) = 48) in AudioEngine's real SequencerGrid!
    engine.apply_command(RtCommand::SetPatternLength {
        rack: r1,
        track: t1,
        length_steps: 16,
    });
    engine.apply_command(RtCommand::SetPatternLength {
        rack: r1,
        track: t2,
        length_steps: 12,
    });
    engine.apply_command(RtCommand::ToggleStep {
        rack: r1,
        track: t1,
        step: StepIdx::from_const(0),
    });
    engine.apply_command(RtCommand::ToggleStep {
        rack: r1,
        track: t2,
        step: StepIdx::from_const(0),
    });

    // Check rational PPQ step mapping across the entire 48-step LCM cycle (240 ticks/step).
    let step_div = 240i64;
    let mut t1_wraps = 0usize;
    let mut t2_wraps = 0usize;
    for step_idx in 1i64..=48 {
        let ppq = step_idx * step_div;
        let s1 = engine.seq.step_at(r1, t1, ppq).get();
        let s2 = engine.seq.step_at(r1, t2, ppq).get();
        if s1 != (step_idx % 16) as u8 || s2 != (step_idx % 12) as u8 {
            return Err(format!(
                "WF-08: polymeter drift at step {step_idx} (got T1={s1}, T2={s2})"
            ));
        }
        if s1 == 0 {
            t1_wraps += 1;
        }
        if s2 == 0 {
            t2_wraps += 1;
        }
    }
    if t1_wraps != 3 || t2_wraps != 4 {
        return Err(format!(
            "WF-08: expected 3x16 and 4x12 wraps over 48 steps, got {t1_wraps} and {t2_wraps}"
        ));
    }

    // Exercise 3-scope Pattern Launch (All | Rack | Track) via HOLD PATTERN banner.
    let _ = update(&mut model, UiMsg::SetPatternHold(true));
    let scope_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    if !plan_contains_text(&scope_plan, "PATTERN SCOPE:") {
        return Err("WF-08: HOLD PATTERN did not display PATTERN SCOPE banner".to_owned());
    }

    // 1. Track scope: queues & commits on R1 without touching R2.
    let trk_scope_pt = find_hit_center(
        &scope_plan,
        UiMsg::SetPatternLaunchScope(PatternLaunchScope::Track),
        "TRACK scope button",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(trk_scope_pt));
    if model.pattern_launch_scope() != PatternLaunchScope::Track {
        return Err("WF-08: failed to select Track pattern launch scope".to_owned());
    }
    let _ = update(&mut model, UiMsg::QueuePattern(1));
    let _ = update(&mut model, UiMsg::CommitQueuedPatterns);
    if model.rack(r1).active_pattern != 1 || model.rack(r2).active_pattern != 0 {
        return Err("WF-08: Track scope leaked to sibling rack".to_owned());
    }

    // 2. Rack scope: queues & commits ONLY on R1, R2 remains on P01.
    let rack_scope_pt = find_hit_center(
        &view_with_telemetry(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
        ),
        UiMsg::SetPatternLaunchScope(PatternLaunchScope::Rack),
        "RACK scope button",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(rack_scope_pt));
    if model.pattern_launch_scope() != PatternLaunchScope::Rack {
        return Err("WF-08: failed to select Rack pattern launch scope".to_owned());
    }
    let _ = update(&mut model, UiMsg::QueuePattern(2));
    if model.rack(r1).queued_pattern != Some(2) || model.rack(r2).queued_pattern.is_some() {
        return Err("WF-08: Rack scope queued sibling rack".to_owned());
    }
    let _ = update(&mut model, UiMsg::CommitQueuedPatterns);
    if model.rack(r1).active_pattern != 2 || model.rack(r2).active_pattern != 0 {
        return Err("WF-08: Rack scope commit mismatch".to_owned());
    }

    // 3. All scope: queues & commits ALL 16 racks atomically to P04 (idx 3).
    let all_scope_pt = find_hit_center(
        &view_with_telemetry(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
        ),
        UiMsg::SetPatternLaunchScope(PatternLaunchScope::All),
        "ALL scope button",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(all_scope_pt));
    let _ = update(&mut model, UiMsg::QueuePattern(3));
    for r in 0..RACK_COUNT {
        if model.rack(RackId::clamped(r as u8)).queued_pattern != Some(3) {
            return Err(format!("WF-08: All scope missed rack {r}"));
        }
    }
    let _ = update(&mut model, UiMsg::CommitQueuedPatterns);
    for r in 0..RACK_COUNT {
        if model.rack(RackId::clamped(r as u8)).active_pattern != 3 {
            return Err(format!("WF-08: All scope commit missed rack {r}"));
        }
    }
    let _ = update(&mut model, UiMsg::SetPatternHold(false));

    Ok(WorkflowRecord {
        id: "WF-08",
        milestone: "M1",
        name: "Sequencer Polymeter (16 vs 12 -> 48) + 3-Scope Pattern Launch",
        pngs: vec!["wf08-seq-polymeter.png".to_owned()],
        wavs: Vec::new(),
        summary: format!(
            "R1 T1=16 (3 wraps) vs R1 T2=12 (4 wraps) exact 48-step LCM + Track/Rack/All scopes verified; PNG colors={colors}"
        ),
    })
}

/// WF-09: Concurrent multi-rack `16x16` playback (`R1` + `R2` + `R3` active simultaneously) with
/// per-rack isolated `ChokeGroup 1` (`R1` choke NEVER kills `R2` voice!), verify real stereo WAV
/// energy (`wf09-multirack.wav`).
fn run_wf09(out_dir: &Path, wavs: &mut Vec<WavArtifactReport>) -> Result<WorkflowRecord, String> {
    let mut engine = AudioEngine::new();
    let r1 = RackId::from_const(0);
    let r2 = RackId::from_const(1);
    let r3 = RackId::from_const(2);
    let t1 = TrackId::from_const(0);
    let t2 = TrackId::from_const(1);

    let r1_t1_pcm = make_sine_sample(220.0, 12_000, 0.35, 16);
    let r1_t2_pcm = make_sine_sample(330.0, 4_000, 0.30, 16);
    let r2_t1_pcm = make_sine_sample(440.0, 22_050, 0.35, 16);
    let r3_t1_pcm = make_sine_sample(660.0, 8_000, 0.25, 16);

    engine
        .load_track_sample_mono(r1, t1, &r1_t1_pcm)
        .map_err(|err| format!("WF-09: load R1 T1 failed: {err:?}"))?;
    engine
        .load_track_sample_mono(r1, t2, &r1_t2_pcm)
        .map_err(|err| format!("WF-09: load R1 T2 failed: {err:?}"))?;
    engine
        .load_track_sample_mono(r2, t1, &r2_t1_pcm)
        .map_err(|err| format!("WF-09: load R2 T1 failed: {err:?}"))?;
    engine
        .load_track_sample_mono(r3, t1, &r3_t1_pcm)
        .map_err(|err| format!("WF-09: load R3 T1 failed: {err:?}"))?;

    // Assign ChokeGroup 1 to R1 T1, R1 T2, and R2 T1 (INV-V3-12: per-rack choke isolation!).
    for (rack, track) in [(r1, t1), (r1, t2), (r2, t1)] {
        engine.apply_command(RtCommand::SetTrackChokeGroup {
            rack,
            track,
            group: 1,
        });
    }
    // Mute R4..R16 so only R1, R2, R3 are active.
    for r in 3..RACK_COUNT {
        engine.apply_command(RtCommand::SetRackMute {
            rack: RackId::clamped(r as u8),
            muted: true,
        });
    }

    // Trigger R1 T1, R2 T1, and R3 T1 concurrently.
    let a_r1_t1 = engine
        .trigger_track_voice(r1, t1, 120, 0, 0)
        .ok_or_else(|| "WF-09: failed to trigger R1 T1".to_owned())?;
    let a_r2_t1 = engine
        .trigger_track_voice(r2, t1, 120, 0, 0)
        .ok_or_else(|| "WF-09: failed to trigger R2 T1".to_owned())?;
    let _a_r3_t1 = engine
        .trigger_track_voice(r3, t1, 120, 0, 0)
        .ok_or_else(|| "WF-09: failed to trigger R3 T1".to_owned())?;

    let mut audio_interleaved = Vec::with_capacity(345 * BLOCK_FRAMES * 2);
    let mut peak_racks = [0.0f32; 3];

    for blk in 0..4usize {
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-09 pre-choke")?;
        append_block_main_stereo(out, &mut audio_interleaved);
        for (idx, slot) in peak_racks.iter_mut().enumerate() {
            *slot = slot.max(engine.last_telemetry().rack_vu[idx].max_peak());
        }
        if blk == 3 {
            // Trigger R1 T2 (ChokeGroup 1 on R1): MUST choke R1 T1 ONLY, NEVER R2 T1!
            let choke_alloc = engine
                .trigger_track_voice(r1, t2, 120, 0, 0)
                .ok_or_else(|| "WF-09: failed to trigger R1 T2 choke".to_owned())?;
            if choke_alloc.choked_count != 1 {
                return Err(format!(
                    "WF-09: expected R1 T2 to choke exactly 1 voice on R1, got {}",
                    choke_alloc.choked_count
                ));
            }
            if !engine
                .voices
                .voice(a_r1_t1.voice_index)
                .is_some_and(|v| v.fade_out_16_rem > 0 || v.sampler.is_fading_out())
            {
                return Err("WF-09: R1 T1 voice was not choked by R1 T2".to_owned());
            }
            if engine
                .voices
                .voice(a_r2_t1.voice_index)
                .is_some_and(|v| v.fade_out_16_rem > 0 || v.sampler.is_fading_out())
            {
                return Err(
                    "WF-09: INV-V3-12 VIOLATION — R1 ChokeGroup 1 choked R2 voice!".to_owned(),
                );
            }
        }
    }

    // Confirm R2 sustains cleanly after R1 choke + run sequenced 3-rack groove for ~0.5 s!
    let mut r2_peak_after_choke = 0.0f32;
    for step in [0u8, 4, 8, 12] {
        engine.apply_command(RtCommand::ToggleStep {
            rack: r1,
            track: t1,
            step: StepIdx::from_const(step),
        });
        engine.apply_command(RtCommand::ToggleStep {
            rack: r3,
            track: t1,
            step: StepIdx::from_const(step),
        });
    }
    engine.apply_command(RtCommand::ToggleStep {
        rack: r2,
        track: t1,
        step: StepIdx::from_const(0),
    });
    engine.apply_command(RtCommand::SetBpmX100(14_000));
    engine.apply_command(RtCommand::Play);

    for blk in 0..341usize {
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-09 playback")?;
        append_block_main_stereo(out, &mut audio_interleaved);
        for (idx, slot) in peak_racks.iter_mut().enumerate() {
            *slot = slot.max(engine.last_telemetry().rack_vu[idx].max_peak());
        }
        if blk < 16 {
            r2_peak_after_choke =
                r2_peak_after_choke.max(engine.last_telemetry().rack_vu[1].max_peak());
        }
    }

    if r2_peak_after_choke <= 0.10 {
        return Err(format!(
            "WF-09: R2 voice lost energy after R1 choke (peak={r2_peak_after_choke:.4})"
        ));
    }
    for (idx, &p) in peak_racks.iter().enumerate() {
        if p <= 0.05 {
            return Err(format!(
                "WF-09: concurrent Rack {} produced insufficient energy ({p:.4})",
                idx + 1
            ));
        }
    }

    let wav_rep = write_and_verify_wav(out_dir, "wf09-multirack.wav", &audio_interleaved, 0.05)?;
    let summary = format!(
        "R1/R2/R3 concurrent peaks={:.2}/{:.2}/{:.2}, R1 ChokeGroup 1 isolated from R2 (post-choke R2 peak={r2_peak_after_choke:.2}); WAV rms={:.3}",
        peak_racks[0], peak_racks[1], peak_racks[2], wav_rep.stats.rms
    );
    wavs.push(wav_rep);

    Ok(WorkflowRecord {
        id: "WF-09",
        milestone: "M1",
        name: "Concurrent Multi-Rack Playback + Per-Rack Choke Isolation",
        pngs: Vec::new(),
        wavs: vec!["wf09-multirack.wav".to_owned()],
        summary,
    })
}

/// WF-10: Muted-Rack Zero-Cost Gate: mute `R2`, run audio blocks until `active_racks_mask` clears
/// bit 1 (`racks_processed_blocks` stops incrementing for `R2`), verify `R2` sequencer stays
/// phase-locked with `R1`, unmute `R2` and verify immediate on-beat audio with zero drift
/// (`wf10-muted-zero-cost.wav`).
fn run_wf10(out_dir: &Path, wavs: &mut Vec<WavArtifactReport>) -> Result<WorkflowRecord, String> {
    let mut engine = AudioEngine::new();
    let r1 = RackId::from_const(0);
    let r2 = RackId::from_const(1);
    let t1 = TrackId::from_const(0);

    let r1_pulse = make_sine_sample(220.0, 22_050, 0.45, 16);
    let r2_pulse = make_sine_sample(550.0, 22_050, 0.45, 16);
    engine
        .load_track_sample_mono(r1, t1, &r1_pulse)
        .map_err(|err| format!("WF-10: load R1 failed: {err:?}"))?;
    engine
        .load_track_sample_mono(r2, t1, &r2_pulse)
        .map_err(|err| format!("WF-10: load R2 failed: {err:?}"))?;

    for rack in [r1, r2] {
        engine.set_pattern_data(rack, t1, sp16_seq::PatternData::new());
        for step in [0u8, 4, 8, 12] {
            let mut step_ev = sp16_seq::StepEvent::trigger(100);
            step_ev.gate_ticks = 0;
            engine.apply_command(RtCommand::SetStepEvent {
                rack,
                track: t1,
                step: StepIdx::from_const(step),
                event: step_ev,
            });
        }
    }
    for r in 2..RACK_COUNT {
        engine.apply_command(RtCommand::SetRackMute {
            rack: RackId::clamped(r as u8),
            muted: true,
        });
    }
    engine.apply_command(RtCommand::SetBpmX100(12_000));
    engine.apply_command(RtCommand::Play);

    let mut audio_interleaved = Vec::with_capacity(600 * BLOCK_FRAMES * 2);

    // 1. Settle R3..R16 into MutedZeroCost -> active_racks_mask == 0b0011.
    for _ in 0..12 {
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-10 warmup")?;
        append_block_main_stereo(out, &mut audio_interleaved);
    }
    if engine.active_racks_mask() != 0b0011 {
        return Err(format!(
            "WF-10: expected active_racks_mask 0b0011, got 0x{:04X}",
            engine.active_racks_mask()
        ));
    }

    // 2. Mute R2 and advance until bit 1 clears (fade + 4 silent blocks < -90 dBFS).
    engine.apply_command(RtCommand::SetRackMute {
        rack: r2,
        muted: true,
    });
    for _ in 0..24 {
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-10 mute settle")?;
        append_block_main_stereo(out, &mut audio_interleaved);
        if (engine.active_racks_mask() & 0b0010) == 0 {
            break;
        }
    }
    if engine.active_racks_mask() != 0b0001 {
        return Err(format!(
            "WF-10: R2 did not enter MutedZeroCost (mask=0x{:04X})",
            engine.active_racks_mask()
        ));
    }

    // 3. Run 160 blocks while R2 is muted -> racks_processed_blocks increments by EXACTLY 160!
    let before_racks = engine.racks_processed_blocks();
    for _ in 0..160 {
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-10 muted window")?;
        append_block_main_stereo(out, &mut audio_interleaved);
        if engine.last_telemetry().rack_vu[1].max_peak() != 0.0 {
            return Err("WF-10: muted zero-cost R2 emitted non-zero VU".to_owned());
        }
    }
    let processed_delta = engine.racks_processed_blocks() - before_racks;
    if processed_delta != 160 {
        return Err(format!(
            "WF-10: expected exactly 160 rack-blocks (R1 only), got {processed_delta}"
        ));
    }

    // 4. Verify R2 sequencer remained bit-for-bit phase-locked with R1 (0 drift)!
    if engine.seq.track(r2, t1).step_cursor != engine.seq.track(r1, t1).step_cursor
        || engine.seq.track(r2, t1).tick_in_step != engine.seq.track(r1, t1).tick_in_step
        || engine.seq.track(r2, t1).total_ticks != engine.seq.track(r1, t1).total_ticks
    {
        return Err("WF-10: muted R2 drifted out of phase with R1".to_owned());
    }

    // 5. Unmute R2 -> bit 1 wakes immediately and produces on-beat audio with 0 phase drift!
    engine.apply_command(RtCommand::SetRackMute {
        rack: r2,
        muted: false,
    });
    let first_after = engine.process_block_with_elapsed_us(300.0);
    check_block_output_clean(first_after, "WF-10 unmute")?;
    append_block_main_stereo(first_after, &mut audio_interleaved);
    if engine.active_racks_mask() != 0b0011 {
        return Err(
            "WF-10: unmuting R2 did not immediately restore active_racks_mask bit 1".to_owned(),
        );
    }

    let mut r2_peak_unmuted = 0.0f32;
    for _ in 0..380 {
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-10 post-unmute")?;
        append_block_main_stereo(out, &mut audio_interleaved);
        r2_peak_unmuted = r2_peak_unmuted.max(engine.last_telemetry().rack_vu[1].max_peak());
    }
    if r2_peak_unmuted <= 0.05 {
        return Err(format!(
            "WF-10: unmuted R2 produced no audible on-beat signal (peak={r2_peak_unmuted:.4})"
        ));
    }
    if engine.seq.track(r2, t1).step_cursor != engine.seq.track(r1, t1).step_cursor
        || engine.seq.track(r2, t1).tick_in_step != engine.seq.track(r1, t1).tick_in_step
        || engine.seq.track(r2, t1).total_ticks != engine.seq.track(r1, t1).total_ticks
    {
        return Err("WF-10: R2 drifted after unmute".to_owned());
    }

    let wav_rep = write_and_verify_wav(
        out_dir,
        "wf10-muted-zero-cost.wav",
        &audio_interleaved,
        0.03,
    )?;
    let summary = format!(
        "R2 cleared active_racks_mask (160/160 R1-only rack-blocks), 0-tick phase drift, unmuted peak={r2_peak_unmuted:.2}; WAV rms={:.3}",
        wav_rep.stats.rms
    );
    wavs.push(wav_rep);

    Ok(WorkflowRecord {
        id: "WF-10",
        milestone: "M1",
        name: "Muted-Rack Zero-Cost Gate + Phase-Locked Unmute",
        pngs: Vec::new(),
        wavs: vec!["wf10-muted-zero-cost.wav".to_owned()],
        summary,
    })
}

/// WF-11: `ARM MUTE` Latch (`INV-V3-14`): arm latch, stage `R1` mute + `R2` unmute, verify NO
/// state change before bar boundary, advance to exact bar boundary -> verify atomic single-tick
/// flip + `wf11-arm-mute.png`.
fn run_wf11(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut engine = AudioEngine::new();
    let router = InputRouter::new();
    let r1 = RackId::from_const(0);
    let r2 = RackId::from_const(1);
    let t1 = TrackId::from_const(0);

    // Initial state: R1 unmuted, R2 muted.
    model.dispatch(Command::SetScreen(ScreenId::Mixer));
    model.dispatch(Command::SetMixerLevel(MixerLevel::Racks1To16));
    model.dispatch(Command::RackMute {
        rack: r1,
        muted: false,
    });
    model.dispatch(Command::RackMute {
        rack: r2,
        muted: true,
    });
    model.dispatch(Command::TogglePlay);

    let tone = make_sine_sample(330.0, 512, 0.5, 16);
    engine
        .load_track_sample_mono(r1, t1, &tone)
        .map_err(|err| format!("WF-11: load R1 failed: {err:?}"))?;
    engine
        .load_track_sample_mono(r2, t1, &tone)
        .map_err(|err| format!("WF-11: load R2 failed: {err:?}"))?;
    for rack in [r1, r2] {
        engine.apply_command(RtCommand::ToggleStep {
            rack,
            track: t1,
            step: StepIdx::from_const(0),
        });
    }
    engine.apply_command(RtCommand::SetRackMute {
        rack: r1,
        muted: false,
    });
    engine.apply_command(RtCommand::SetRackMute {
        rack: r2,
        muted: true,
    });
    for r in 2..RACK_COUNT {
        engine.apply_command(RtCommand::SetRackMute {
            rack: RackId::clamped(r as u8),
            muted: true,
        });
    }
    engine.apply_command(RtCommand::SetBpmX100(12_000));
    engine.apply_command(RtCommand::Play);

    // Arm latch via SHIFT + MUTE (`SurfaceAction::ToggleArmMuteLatch`) in AppModel.
    let Some(arm_act) = router.resolve(
        ControlId::MuteBtn,
        GestureTrigger::Tap,
        modifier::SHIFT,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-11: SHIFT + MUTE did not resolve".to_owned());
    };
    let _ = update(&mut model, UiMsg::Surface(arm_act));
    if !model.arm_mute_latch().armed {
        return Err("WF-11: SHIFT + MUTE did not arm ArmMuteLatch".to_owned());
    }
    let _ = update(&mut model, UiMsg::ToggleRackMute(r1));
    let _ = update(&mut model, UiMsg::ToggleRackMute(r2));
    if model.rack(r1).mute || !model.rack(r2).mute {
        return Err("WF-11: staged toggles mutated live AppModel mutes prematurely".to_owned());
    }
    if !model.arm_mute_latch().is_rack_staged(r1) || !model.arm_mute_latch().is_rack_staged(r2) {
        return Err("WF-11: R1/R2 not staged in AppModel ArmMuteLatch".to_owned());
    }

    // Arm & stage identically in AudioEngine mid-bar (10 blocks into Bar 1).
    for _ in 0..10 {
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-11 pre-stage")?;
    }
    engine.apply_command(RtCommand::ArmMuteLatch { armed: true });
    engine.apply_command(RtCommand::StageRackMute { rack: r1 });
    engine.apply_command(RtCommand::StageRackMute { rack: r2 });

    // Capture wf11-arm-mute.png showing the armed ARM MUTE latch banner with staged racks & live telemetry!
    let live_tel = telemetry_from_rt(engine.last_telemetry());
    let armed_plan = view_with_telemetry(&model.snapshot(), &live_tel);
    if !plan_contains_text(&armed_plan, "ARM MUTE") {
        return Err("WF-11: Mixer missing ARM MUTE latch banner".to_owned());
    }
    let colors =
        render_and_capture_png_checked(&armed_plan, out_dir, "wf11-arm-mute.png", true, captured)?;

    // Advance block-by-block until Bar 2 boundary (tick 3840).
    let mut commit_tick: Option<u64> = None;
    let mut commit_racks_mask: u16 = 0;
    let mut pre_bar_blocks = 0usize;

    for _ in 0..1_500 {
        let tick_before = engine.seq.global_tick;
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, "WF-11 advance")?;

        if let Some(report) = engine.seq.take_last_commit_report() {
            if commit_tick.is_some() {
                return Err("WF-11: duplicate ArmMuteLatch commit observed".to_owned());
            }
            commit_tick = Some(report.committed_at_tick);
            commit_racks_mask = report.racks_toggled;
            if !engine.seq.is_rack_muted(r1) || engine.seq.is_rack_muted(r2) {
                return Err("WF-11: R1/R2 did not flip atomically on exact commit block".to_owned());
            }
            if engine.seq.arm_mute.armed {
                return Err("WF-11: ArmMuteLatch stayed armed after commit".to_owned());
            }
            break;
        }

        if tick_before < 3_840 {
            pre_bar_blocks += 1;
            if engine.seq.is_rack_muted(r1) || !engine.seq.is_rack_muted(r2) {
                return Err(format!(
                    "WF-11: INV-V3-14 VIOLATION — mute flipped before bar boundary at tick {tick_before}"
                ));
            }
        }
    }

    if commit_tick != Some(3_840) || commit_racks_mask != 0b0011 {
        return Err(format!(
            "WF-11: expected atomic commit at tick 3840 with mask 0b0011, got tick={commit_tick:?} mask=0x{commit_racks_mask:04X}"
        ));
    }

    // Commit in AppModel via touch target [COMMIT] and assert exact final state.
    let commit_pt = find_hit_center(&armed_plan, UiMsg::ArmMuteCommit, "[COMMIT] button")?;
    let _ = update(&mut model, UiMsg::TouchDown(commit_pt));
    if model.arm_mute_latch().armed || !model.rack(r1).mute || model.rack(r2).mute {
        return Err("WF-11: AppModel ArmMuteCommit did not flip R1/R2 cleanly".to_owned());
    }

    Ok(WorkflowRecord {
        id: "WF-11",
        milestone: "M1",
        name: "ARM MUTE Latch Atomic Bar-Boundary Flip (INV-V3-14)",
        pngs: vec!["wf11-arm-mute.png".to_owned()],
        wavs: Vec::new(),
        summary: format!(
            "0 premature flips across {pre_bar_blocks} pre-bar blocks; atomic commit at tick 3840 (mask=0b0011); PNG colors={colors}"
        ),
    })
}

fn build_populated_m1_model(project_name: &str, bpm_x100: u16) -> AppModel {
    let mut model = AppModel::new();
    let r1 = RackId::from_const(0);
    let r2 = RackId::from_const(1);
    let r3 = RackId::from_const(2);
    let t1 = TrackId::from_const(0);
    let t2 = TrackId::from_const(1);

    model.dispatch(Command::SetProjectName(project_name.to_owned()));
    model.dispatch(Command::SetBpmX100(bpm_x100));
    model.dispatch(Command::SetRackName {
        rack: r1,
        name: "DRUMS".to_owned(),
    });
    model.dispatch(Command::SetRackName {
        rack: r2,
        name: "BASS".to_owned(),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r1,
        track: t1,
        sample_id: Some("kits/bd_909.wav".to_owned()),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r1,
        track: t2,
        sample_id: Some("kits/sd_808.wav".to_owned()),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r2,
        track: t1,
        sample_id: Some("kits/bass_sub.wav".to_owned()),
    });
    model.dispatch(Command::TrackOutputRoute {
        rack: r1,
        track: t1,
        route: ModelOutputRoute::Out34,
    });
    model.dispatch(Command::SetTrackChokeGroup {
        rack: r1,
        track: t2,
        choke_group: 1,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r1,
        track: t2,
        len: 12,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 1,
        },
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 1,
        },
        param_idx: 2,
        value: 0.375,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::SendA { slot: 0 },
        descriptor: FxDescriptorId::STOCK_REVERB,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Master { slot: 0 },
        descriptor: FxDescriptorId::STOCK_DRIVE,
    });
    model.dispatch(Command::RackMute {
        rack: r3,
        muted: true,
    });
    model.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::Rack));
    model.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(r2)));
    model
}

pub(crate) fn cleanup_bundle_artifacts(parent: &Path, stem: &str) {
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == stem || name.starts_with(&format!("{stem}.")) {
                let p = entry.path();
                if p.is_dir() {
                    let _ = fs::remove_dir_all(&p);
                } else {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }
}

/// WF-12: `.sixteen` CBOR v2 `AtomicFs` Save + Reload + Power-Cut `B.commit` WAL recovery
/// round-trip in `<out-dir>/wf12-project.sixteen`, asserting bit-exact model restoration +
/// `SchemaConflict` rejection when `rack-01.cbor` is injected.
fn run_wf12(out_dir: &Path) -> Result<(WorkflowRecord, PathBuf), String> {
    let bundle_name = "wf12-project.sixteen";
    cleanup_bundle_artifacts(out_dir, bundle_name);
    let bundle_path = out_dir.join(bundle_name);

    let atomic_fs = AtomicFs::new();
    let model_v1 = build_populated_m1_model("W2G-M1-LiveSet", 12_850);

    // 1. Clean 6-phase save + bit-exact reload check.
    let manifest_v1 = atomic_fs
        .save_bundle(&model_v1, &bundle_path)
        .map_err(|err| format!("WF-12: initial save_bundle failed: {err}"))?;
    if manifest_v1.chunks.len() != 17 {
        return Err(format!(
            "WF-12: expected 17 CBOR chunks (project + 16 scenes), got {}",
            manifest_v1.chunks.len()
        ));
    }
    let loaded_v1 = AtomicFs::load_bundle(&bundle_path)
        .map_err(|err| format!("WF-12: initial load_bundle failed: {err}"))?;
    if loaded_v1.model.project_name() != model_v1.project_name()
        || loaded_v1.model.bpm_x100() != model_v1.bpm_x100()
        || loaded_v1.model.swing_pct() != model_v1.swing_pct()
        || loaded_v1.model.pattern_launch_scope() != model_v1.pattern_launch_scope()
        || loaded_v1.model.mixer_level() != model_v1.mixer_level()
        || loaded_v1.model.global_buses() != model_v1.global_buses()
        || loaded_v1.model.racks() != model_v1.racks()
    {
        return Err("WF-12: reloaded v1 bundle was not bit-exact".to_owned());
    }

    // 2. Power-cut BEFORE B.commit (Phase 2 Sync) -> pre-read recover() quarantines .staging to
    //    B.orphan-* and preserves v1 completely intact!
    let model_v2 = build_populated_m1_model("W2G-M1-PowerCut-V2", 13_500);
    let cut_pre =
        atomic_fs.save_bundle_with_fault(&model_v2, &bundle_path, FaultHook::FailAfterPhase2Sync);
    if !matches!(
        cut_pre,
        Err(BundleError::InjectedFault(FaultHook::FailAfterPhase2Sync))
    ) {
        return Err("WF-12: FailAfterPhase2Sync hook did not trigger".to_owned());
    }
    let after_pre_cut = AtomicFs::load_bundle(&bundle_path)
        .map_err(|err| format!("WF-12: load after pre-commit cut failed: {err}"))?;
    if after_pre_cut.recovery.outcome != RecoveryOutcome::QuarantinedStaging
        || after_pre_cut.recovery.orphan_paths.is_empty()
    {
        return Err(format!(
            "WF-12: expected QuarantinedStaging with preserved B.orphan-*, got {:?}",
            after_pre_cut.recovery
        ));
    }
    if after_pre_cut.model.bpm_x100() != 12_850
        || after_pre_cut.model.project_name() != "W2G-M1-LiveSet"
        || after_pre_cut.model.racks() != model_v1.racks()
    {
        return Err("WF-12: pre-commit power cut failed to preserve committed v1".to_owned());
    }

    // 3. Power-cut AFTER B.commit + Phase 4 rename (.old present, .staging ready) -> pre-read
    //    recover() rolls forward and restores bit-exact v2!
    let cut_post = atomic_fs.save_bundle_with_fault(
        &model_v2,
        &bundle_path,
        FaultHook::FailAfterPhase4RenameOld,
    );
    if !matches!(
        cut_post,
        Err(BundleError::InjectedFault(
            FaultHook::FailAfterPhase4RenameOld
        ))
    ) {
        return Err("WF-12: FailAfterPhase4RenameOld hook did not trigger".to_owned());
    }
    let after_post_cut = AtomicFs::load_bundle(&bundle_path)
        .map_err(|err| format!("WF-12: load after post-commit cut failed: {err}"))?;
    if after_post_cut.recovery.outcome != RecoveryOutcome::RolledForward {
        return Err(format!(
            "WF-12: expected RolledForward after Phase 4 cut, got {:?}",
            after_post_cut.recovery.outcome
        ));
    }
    if after_post_cut.model.bpm_x100() != 13_500
        || after_post_cut.model.project_name() != "W2G-M1-PowerCut-V2"
        || after_post_cut.model.racks() != model_v2.racks()
    {
        return Err("WF-12: post-commit roll-forward did not restore bit-exact v2".to_owned());
    }

    // 4. Verify FreeSpaceGuard (< 256 MiB) refuses write safely before touching disk.
    let tight_fs = AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(200 * 1024 * 1024)),
    );
    let tight_res = tight_fs.save_bundle(&model_v1, &bundle_path);
    if !matches!(tight_res, Err(BundleError::InsufficientSpace { .. })) {
        return Err(format!(
            "WF-12: < 256 MiB FreeSpaceGuard failed to refuse save (got {tight_res:?})"
        ));
    }

    // 5. Inject forbidden legacy `rack-01.cbor` into a sibling test bundle -> assert SchemaConflict!
    let conflict_name = "wf12-schema-conflict.sixteen";
    cleanup_bundle_artifacts(out_dir, conflict_name);
    let conflict_path = out_dir.join(conflict_name);
    let _ = atomic_fs
        .save_bundle(&model_v2, &conflict_path)
        .map_err(|err| format!("WF-12: conflict test bundle save failed: {err}"))?;
    fs::write(conflict_path.join("rack-01.cbor"), b"legacy-rack-schema")
        .map_err(|err| format!("WF-12: failed to inject rack-01.cbor: {err}"))?;
    let conflict_err = AtomicFs::load_bundle(&conflict_path);
    let _ = fs::remove_dir_all(&conflict_path);
    if !matches!(
        conflict_err,
        Err(BundleError::SchemaConflict(ref name)) if name == "rack-01.cbor"
    ) {
        return Err(format!(
            "WF-12: expected BundleError::SchemaConflict(\"rack-01.cbor\"), got {conflict_err:?}"
        ));
    }

    let record = WorkflowRecord {
        id: "WF-12",
        milestone: "M1",
        name: ".sixteen CBOR v2 AtomicFs Save/Reload + B.commit WAL + SchemaConflict",
        pngs: Vec::new(),
        wavs: Vec::new(),
        summary: format!(
            "17 CBOR v2 chunks bit-exact round-trip, Phase 2 rollback (B.orphan-* preserved) & Phase 4 roll-forward, <256 MiB guard & rack-01.cbor SchemaConflict verified at {}",
            bundle_path.display()
        ),
    };
    Ok((record, bundle_path))
}

pub fn run_m1_workflows(
    out_dir: &Path,
    captured_pngs: &mut Vec<(String, Vec<u8>)>,
) -> Result<M1SuiteResult, String> {
    let mut workflows = Vec::with_capacity(9);
    let mut wav_artifacts = Vec::with_capacity(4);

    workflows.push(run_wf04(out_dir, captured_pngs, &mut wav_artifacts)?);
    workflows.push(run_wf05(out_dir, captured_pngs)?);
    workflows.push(run_wf06(out_dir, captured_pngs)?);
    workflows.push(run_wf07(out_dir, captured_pngs, &mut wav_artifacts)?);
    workflows.push(run_wf08(out_dir, captured_pngs)?);
    workflows.push(run_wf09(out_dir, &mut wav_artifacts)?);
    workflows.push(run_wf10(out_dir, &mut wav_artifacts)?);
    workflows.push(run_wf11(out_dir, captured_pngs)?);
    let (wf12_rec, bundle_path) = run_wf12(out_dir)?;
    workflows.push(wf12_rec);

    Ok(M1SuiteResult {
        workflows,
        wav_artifacts,
        bundle_path,
    })
}

fn escape_json_str(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

fn json_string_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push_str(", ");
        }
        out.push('"');
        out.push_str(&escape_json_str(item));
        out.push('"');
    }
    out.push(']');
    out
}

pub fn write_w2g_report_json(
    out_dir: &Path,
    scope: WorkflowScope,
    workflows: &[WorkflowRecord],
    png_files: &[String],
    wav_artifacts: &[WavArtifactReport],
    config_path: Option<&Path>,
    bundle_path: Option<&Path>,
) -> Result<PathBuf, String> {
    let mut json = String::with_capacity(4096);
    json.push_str("{\n");
    json.push_str("  \"schema_version\": 1,\n");
    json.push_str(&format!("  \"scope\": \"{}\",\n", scope.as_str()));
    json.push_str(&format!("  \"workflow_range\": \"{}\",\n", scope.label()));
    json.push_str("  \"status\": \"PASS\",\n");
    json.push_str(&format!("  \"passed_workflows\": {},\n", workflows.len()));
    json.push_str(&format!("  \"total_workflows\": {},\n", workflows.len()));
    json.push_str(&format!(
        "  \"out_dir\": \"{}\",\n",
        escape_json_str(&out_dir.display().to_string())
    ));
    match config_path {
        Some(p) => json.push_str(&format!(
            "  \"config_path\": \"{}\",\n",
            escape_json_str(&p.display().to_string())
        )),
        None => json.push_str("  \"config_path\": null,\n"),
    }
    match bundle_path {
        Some(p) => json.push_str(&format!(
            "  \"bundle_path\": \"{}\",\n",
            escape_json_str(&p.display().to_string())
        )),
        None => json.push_str("  \"bundle_path\": null,\n"),
    }
    json.push_str(&format!(
        "  \"png_files\": {},\n",
        json_string_array(png_files)
    ));

    json.push_str("  \"wav_files\": [\n");
    for (idx, w) in wav_artifacts.iter().enumerate() {
        let comma = if idx + 1 < wav_artifacts.len() {
            ","
        } else {
            ""
        };
        json.push_str(&format!(
            "    {{\"file\": \"{}\", \"sample_rate_hz\": {}, \"frames\": {}, \"bytes\": {}, \"rms\": {:.6}, \"peak_abs\": {:.6}, \"non_finite_scrubbed\": {}}}{comma}\n",
            escape_json_str(&w.filename),
            w.stats.sample_rate_hz,
            w.stats.frames,
            w.stats.bytes_written,
            w.stats.rms,
            w.stats.peak_abs,
            w.stats.non_finite_scrubbed
        ));
    }
    json.push_str("  ],\n");

    json.push_str("  \"workflows\": [\n");
    for (idx, wf) in workflows.iter().enumerate() {
        let comma = if idx + 1 < workflows.len() { "," } else { "" };
        json.push_str(&format!(
            "    {{\"id\": \"{}\", \"milestone\": \"{}\", \"name\": \"{}\", \"status\": \"PASS\", \"pngs\": {}, \"wavs\": {}, \"summary\": \"{}\"}}{comma}\n",
            escape_json_str(wf.id),
            escape_json_str(wf.milestone),
            escape_json_str(wf.name),
            json_string_array(&wf.pngs),
            json_string_array(&wf.wavs),
            escape_json_str(&wf.summary),
        ));
    }
    json.push_str("  ]\n");
    json.push_str("}\n");

    let m1_report_path = out_dir.join("w2g-m1-report.json");
    fs::write(&m1_report_path, json.as_bytes())
        .map_err(|err| format!("failed to write w2g-m1-report.json: {err}"))?;

    let mut primary_path = m1_report_path;

    if scope.includes_m2() {
        let m2_report_path = out_dir.join("w2g-m2-report.json");
        fs::write(&m2_report_path, json.as_bytes())
            .map_err(|err| format!("failed to write w2g-m2-report.json: {err}"))?;
        primary_path = m2_report_path;
    }

    if scope.includes_m3() {
        let v1_report_path = out_dir.join("w2g-v1-report.json");
        fs::write(&v1_report_path, json.as_bytes())
            .map_err(|err| format!("failed to write w2g-v1-report.json: {err}"))?;
        primary_path = v1_report_path;
    }

    Ok(primary_path)
}
