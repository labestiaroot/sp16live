//! Bidirectional Pioneer stock `.prj` import & export (`PRD §8.3`, `WF-18`, `TM-V3-03`/`TM-V3-08`).
//!
//! Enforces:
//! - `LaunchMode` (`Concurrent | Exclusive`): v3 projects default to `Concurrent`;
//!   every imported Pioneer stock `.prj` MUST set `LaunchMode::Exclusive`.
//! - Strict `<= 64 MiB` (`PRJ_MAX_INFLATE_BYTES`) cumulative read/inflate cap enforced
//!   before allocation and inside the bounded read loop (`InflateCapExceeded`).
//! - Zero `..` path traversal, zero symlinks, zero `/dev|/sys|/proc` access (`PathTraversal`).
//! - Strict UTF-8 & header magic validation (`InvalidUtf8`, `InvalidHeader`).
//! - `finite_clamp()` on every floating-point field (never `f32::clamp(NaN, ...)`).
//! - Deterministic `PrjCompatReport` warnings on export for all v3-only capabilities
//!   (`LaunchMode::Concurrent`, non-empty `FX3`, Studio FX, CLAP plugins, polymeter
//!   lengths not in `{16, 32, 64}`, Arranger multi-rack masks).

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

use sp16_core::{RackId, TrackId, RACK_COUNT, TRACK_COUNT};

use crate::project::{
    finite_clamp, FxDescriptorId, FxSlotState, FxSlotTarget, OutputRoute, RackModel, TrackModel,
    DEFAULT_FX_PARAM, DEFAULT_PAN, DEFAULT_PROJECT_NAME, DEFAULT_SEND, DEFAULT_VOLUME,
    FX_PARAM_COUNT, MAX_CHOKE_GROUP, MAX_PAN, MAX_PATTERN_INDEX, MAX_PATTERN_LENGTH, MAX_SEND,
    MAX_VOLUME, MIN_PAN, MIN_PATTERN_LENGTH, MIN_SEND, MIN_VOLUME,
};
use crate::{
    AppModel, DEFAULT_BPM_X100, DEFAULT_SWING_PCT, MAX_BPM_X100, MAX_SWING_PCT, MIN_BPM_X100,
    SWING_KNOB_COL,
};

/// Hard `64 MiB` cap for `.prj` import read/inflate (`Threat Model §3.3`, `TM-V3-08`).
pub const PRJ_MAX_INFLATE_BYTES: usize = 64 * 1024 * 1024;

/// Clean-room canonical Pioneer `.prj` metadata header magic.
pub const PRJ_HEADER_MAGIC: &str = "SP16PRJ1";
/// Clean-room canonical Pioneer `.scn` scene metadata header magic.
pub const SCN_HEADER_MAGIC: &str = "SP16SCN1";
/// Clean-room canonical Pioneer `.pat` pattern metadata header magic.
pub const PAT_HEADER_MAGIC: &str = "SP16PAT1";

const READ_CHUNK_BYTES: usize = 8_192;

/// Scene/Rack launch exclusivity mode (`PRD §8.3`, `WF-18`).
///
/// Native SP16:LIVE v3 projects default to `Concurrent` (all 16 Racks may play simultaneously).
/// Imported Pioneer stock `.prj` projects MUST default to `Exclusive` so stock single-scene
/// semantics are preserved 1:1 until the user explicitly switches modes.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum LaunchMode {
    #[default]
    Concurrent,
    Exclusive,
}

impl LaunchMode {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Concurrent => "concurrent",
            Self::Exclusive => "exclusive",
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Concurrent => "CONCURRENT",
            Self::Exclusive => "EXCLUSIVE",
        }
    }

    #[inline]
    pub fn from_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "concurrent" | "layered" => Some(Self::Concurrent),
            "exclusive" => Some(Self::Exclusive),
            _ => None,
        }
    }

    #[inline]
    pub const fn is_exclusive(self) -> bool {
        matches!(self, Self::Exclusive)
    }

    #[inline]
    pub const fn is_concurrent(self) -> bool {
        matches!(self, Self::Concurrent)
    }
}

/// Errors produced by Pioneer stock `.prj` import or export.
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum PrjError {
    Io(ErrorKind),
    InvalidHeader,
    InflateCapExceeded { limit: usize, actual: usize },
    PathTraversal,
    InvalidUtf8,
    StageLockActive,
}

impl fmt::Display for PrjError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(kind) => write!(f, "I/O error during .prj operation: {kind:?}"),
            Self::InvalidHeader => write!(f, "invalid or unrecognized Pioneer .prj header"),
            Self::InflateCapExceeded { limit, actual } => write!(
                f,
                ".prj read/inflate cap exceeded: actual={actual} B > limit={limit} B"
            ),
            Self::PathTraversal => {
                write!(f, "unsafe path traversal, symlink, or system path rejected")
            }
            Self::InvalidUtf8 => write!(f, "invalid UTF-8 sequence in .prj metadata"),
            Self::StageLockActive => {
                write!(f, "stage_lock is active: .prj import/export blocked")
            }
        }
    }
}

impl std::error::Error for PrjError {}

impl From<std::io::Error> for PrjError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.kind())
    }
}

/// Deterministic compatibility summary produced by [`export_pioneer_prj`].
#[derive(Clone, Eq, PartialEq, Debug, Default)]
pub struct PrjCompatReport {
    pub exported_scenes: u8,
    pub exported_tracks: u16,
    pub exported_patterns: u16,
    pub warnings: Vec<String>,
}

impl PrjCompatReport {
    #[inline]
    pub fn is_lossless(&self) -> bool {
        self.warnings.is_empty()
    }

    pub fn format_text(&self) -> String {
        let mut out = String::new();
        out.push_str("SP16:LIVE v3 -> Pioneer Stock .prj Compatibility Report\n");
        out.push_str(&format!("exported_scenes={}\n", self.exported_scenes));
        out.push_str(&format!("exported_tracks={}\n", self.exported_tracks));
        out.push_str(&format!("exported_patterns={}\n", self.exported_patterns));
        out.push_str(&format!("warning_count={}\n", self.warnings.len()));
        for (idx, w) in self.warnings.iter().enumerate() {
            out.push_str(&format!("warning.{:03}={w}\n", idx + 1));
        }
        out
    }
}

/// Imports a Pioneer stock `.prj` directory or `.prj` file into a clean `AppModel`
/// with `launch_mode == LaunchMode::Exclusive` and strict `<= 64 MiB` cap enforcement.
pub fn import_pioneer_prj(dir_or_file: &Path) -> Result<AppModel, PrjError> {
    import_pioneer_prj_with_limit(dir_or_file, PRJ_MAX_INFLATE_BYTES)
}

/// Imports a Pioneer stock `.prj` directly into an existing `AppModel`, refusing with
/// [`PrjError::StageLockActive`] when `stage_lock == true`.
pub fn import_pioneer_prj_into(model: &mut AppModel, dir_or_file: &Path) -> Result<(), PrjError> {
    if model.pro_dj_link().stage_lock {
        return Err(PrjError::StageLockActive);
    }
    let imported = import_pioneer_prj(dir_or_file)?;
    model
        .try_replace_project(imported)
        .map_err(|_| PrjError::StageLockActive)
}

/// Bounded variant of [`import_pioneer_prj`] with an explicit byte limit (capped at `PRJ_MAX_INFLATE_BYTES`).
pub fn import_pioneer_prj_with_limit(
    dir_or_file: &Path,
    max_bytes: usize,
) -> Result<AppModel, PrjError> {
    let limit = max_bytes.min(PRJ_MAX_INFLATE_BYTES);
    validate_external_path(dir_or_file)?;

    let root_meta = fs::symlink_metadata(dir_or_file)?;
    if root_meta.file_type().is_symlink() {
        return Err(PrjError::PathTraversal);
    }

    let (base_dir, prj_file): (PathBuf, PathBuf) = if root_meta.is_dir() {
        let candidate = dir_or_file.join("project.prj");
        (dir_or_file.to_path_buf(), candidate)
    } else if root_meta.is_file() {
        let parent = dir_or_file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        (parent, dir_or_file.to_path_buf())
    } else {
        return Err(PrjError::PathTraversal);
    };

    let mut total_read: usize = 0;

    // 1. Read & parse project.prj
    let prj_text = read_regular_utf8_bounded(&prj_file, limit, &mut total_read)?;
    let mut model = AppModel::new();
    let mut master_volume = DEFAULT_VOLUME;
    let mut focused_rack = RackId::ZERO;
    let mut selected_track = TrackId::ZERO;
    let mut project_name = DEFAULT_PROJECT_NAME.to_owned();
    let mut bpm_x100 = DEFAULT_BPM_X100;
    let mut swing_pct = DEFAULT_SWING_PCT;

    let mut prj_lines = prj_text.lines();
    let Some(first_line) = prj_lines.next().map(str::trim) else {
        return Err(PrjError::InvalidHeader);
    };
    if first_line != PRJ_HEADER_MAGIC {
        return Err(PrjError::InvalidHeader);
    }

    for raw_line in prj_lines {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "name" => {
                if !val.is_empty() && val.len() <= 128 && !val.contains('\0') {
                    project_name = val.to_owned();
                }
            }
            "bpm_x100" => {
                if let Ok(raw) = val.parse::<u16>() {
                    bpm_x100 = raw.clamp(MIN_BPM_X100, MAX_BPM_X100);
                }
            }
            "bpm" | "tempo" => {
                if let Ok(f) = val.parse::<f32>() {
                    if f.is_finite() {
                        let scaled = (f * 100.0).round();
                        if scaled.is_finite() && scaled >= 0.0 {
                            bpm_x100 = (scaled as u32)
                                .clamp(MIN_BPM_X100 as u32, MAX_BPM_X100 as u32)
                                as u16;
                        }
                    }
                }
            }
            "swing_pct" => {
                if let Ok(raw) = val.parse::<u8>() {
                    swing_pct = raw.min(MAX_SWING_PCT);
                }
            }
            "focused_scene" => {
                if let Ok(scene_1based) = val.parse::<u8>() {
                    if (1..=(RACK_COUNT as u8)).contains(&scene_1based) {
                        focused_rack = RackId::clamped(scene_1based - 1);
                    }
                }
            }
            "selected_track" => {
                if let Ok(track_1based) = val.parse::<u8>() {
                    if (1..=(TRACK_COUNT as u8)).contains(&track_1based) {
                        selected_track = TrackId::clamped(track_1based - 1);
                    }
                }
            }
            "master_volume" => {
                if let Ok(f) = val.parse::<f32>() {
                    master_volume = finite_clamp(f, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
                }
            }
            // Note: launch_mode in stock .prj is always forced to LaunchMode::Exclusive on import.
            _ => {}
        }
    }

    // 2. Validate optional samples/ directory (reject symlinks & unsafe entry names)
    let samples_dir = base_dir.join("samples");
    if let Ok(samples_meta) = fs::symlink_metadata(&samples_dir) {
        if samples_meta.file_type().is_symlink() || !samples_meta.is_dir() {
            return Err(PrjError::PathTraversal);
        }
        validate_samples_dir_no_symlinks(&samples_dir)?;
    }

    // 3. Parse optional scene_01.scn .. scene_16.scn
    let mut racks: Vec<RackModel> = (0..RACK_COUNT).map(RackModel::new).collect();
    for (rack_idx, rack) in racks.iter_mut().enumerate() {
        let scn_path = base_dir.join(format!("scene_{:02}.scn", rack_idx + 1));
        if fs::symlink_metadata(&scn_path).is_err() {
            continue;
        }
        let scn_text = read_regular_utf8_bounded(&scn_path, limit, &mut total_read)?;
        parse_scene_text(&scn_text, rack, &base_dir)?;
    }

    // 4. Parse optional pattern_*.pat files (sorted deterministically)
    let mut pat_files: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(&base_dir) {
        for entry_res in entries {
            let entry = entry_res?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("pattern_") && name.ends_with(".pat") {
                let meta = fs::symlink_metadata(&path)?;
                if meta.file_type().is_symlink() {
                    return Err(PrjError::PathTraversal);
                }
                pat_files.push(path);
            }
        }
    }
    pat_files.sort();
    for pat_path in pat_files {
        let pat_text = read_regular_utf8_bounded(&pat_path, limit, &mut total_read)?;
        parse_pattern_text(&pat_text, &mut racks)?;
    }

    // 5. Populate AppModel and enforce LaunchMode::Exclusive & ERR-11 pin133 invariant
    model.set_imported_prj_state(
        project_name,
        bpm_x100,
        swing_pct,
        focused_rack,
        selected_track,
        master_volume,
        racks,
        LaunchMode::Exclusive,
    );
    model.knobs[SWING_KNOB_COL].value = swing_pct as i32;
    Ok(model)
}

/// Exports `model` to a deterministic Pioneer stock `.prj` directory layout (`project.prj`,
/// `scene_01.scn..scene_16.scn`, `pattern_01.pat..pattern_16.pat`, `compat_report.txt`),
/// emitting explicit warnings for every v3-only feature omitted or downgraded.
pub fn export_pioneer_prj(model: &AppModel, out_dir: &Path) -> Result<PrjCompatReport, PrjError> {
    if model.pro_dj_link().stage_lock {
        return Err(PrjError::StageLockActive);
    }
    validate_external_path(out_dir)?;

    if let Ok(meta) = fs::symlink_metadata(out_dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(PrjError::PathTraversal);
        }
    } else {
        fs::create_dir_all(out_dir)?;
    }

    let mut warnings: Vec<String> = Vec::new();

    // Warning 1: LaunchMode::Concurrent multi-rack play
    if model.launch_mode() == LaunchMode::Concurrent {
        warnings.push(
            "LaunchMode::Concurrent multi-rack playback downgraded to stock LaunchMode::Exclusive"
                .to_owned(),
        );
    }

    // Track already-warned CLAP slots to avoid duplicate warnings.
    let mut warned_clap_targets: BTreeSet<FxSlotTarget> = BTreeSet::new();

    // Scan all 16 Racks x 16 Tracks for FX3, Studio FX, CLAP plugins, and polymeter lengths.
    for (r_idx, rack) in model.racks().iter().enumerate() {
        let rack_id = RackId::clamped(r_idx as u8);
        for (slot_idx, slot) in rack.fx_slots.iter().enumerate() {
            if let Some(desc) = slot.descriptor {
                let target = FxSlotTarget::Rack {
                    rack: rack_id,
                    slot: slot_idx as u8,
                };
                if desc.is_studio() {
                    warnings.push(format!(
                        "{}: Studio FX (0x{:04x}) omitted in stock .prj export",
                        target.breadcrumb(),
                        desc.raw()
                    ));
                } else if desc.is_plugin() {
                    warned_clap_targets.insert(target);
                    warnings.push(format!(
                        "{}: CLAP plugin (0x{:08x}) omitted in stock .prj export",
                        target.breadcrumb(),
                        desc.raw()
                    ));
                }
            }
        }

        for (t_idx, trk) in rack.tracks.iter().enumerate() {
            let track_id = TrackId::clamped(t_idx as u8);
            // Polymeter length not in stock {16, 32, 64}
            if !matches!(trk.pattern_length, 16 | 32 | 64) {
                warnings.push(format!(
                    "R{:02}·T{:02}: polymeter track length {} mapped to stock length {} (stock supports {{16, 32, 64}})",
                    r_idx + 1,
                    t_idx + 1,
                    trk.pattern_length,
                    map_stock_pattern_length(trk.pattern_length)
                ));
            }

            // Track FX1..FX3 checks
            for (slot_idx, slot) in trk.fx_slots.iter().enumerate() {
                let Some(desc) = slot.descriptor else {
                    continue;
                };
                let target = FxSlotTarget::Track {
                    rack: rack_id,
                    track: track_id,
                    slot: slot_idx as u8,
                };
                if slot_idx == 2 {
                    warnings.push(format!(
                        "{}: non-empty FX3 track slot omitted (stock .prj supports FX1..FX2 only)",
                        target.breadcrumb()
                    ));
                }
                if desc.is_studio() {
                    warnings.push(format!(
                        "{}: Studio FX (0x{:04x}) omitted in stock .prj export",
                        target.breadcrumb(),
                        desc.raw()
                    ));
                } else if desc.is_plugin() {
                    warned_clap_targets.insert(target);
                    warnings.push(format!(
                        "{}: CLAP plugin (0x{:08x}) omitted in stock .prj export",
                        target.breadcrumb(),
                        desc.raw()
                    ));
                }
            }
        }
    }

    // Scan Send A, Send B, and Master FX for Studio FX & CLAP plugins
    let buses = model.global_buses();
    for (slot_idx, slot) in buses.send_a_fx.iter().enumerate() {
        check_global_fx_slot_warnings(
            FxSlotTarget::SendA {
                slot: slot_idx as u8,
            },
            slot,
            &mut warned_clap_targets,
            &mut warnings,
        );
    }
    for (slot_idx, slot) in buses.send_b_fx.iter().enumerate() {
        check_global_fx_slot_warnings(
            FxSlotTarget::SendB {
                slot: slot_idx as u8,
            },
            slot,
            &mut warned_clap_targets,
            &mut warnings,
        );
    }
    for (slot_idx, slot) in buses.master_fx.iter().enumerate() {
        check_global_fx_slot_warnings(
            FxSlotTarget::Master {
                slot: slot_idx as u8,
            },
            slot,
            &mut warned_clap_targets,
            &mut warnings,
        );
    }

    // Any remaining CLAP opaque state records not already covered by descriptor scan
    for (&target, rec) in model.clap_slots() {
        if warned_clap_targets.insert(target) {
            warnings.push(format!(
                "{}: CLAP plugin '{}' state omitted in stock .prj export",
                target.breadcrumb(),
                rec.plugin_id
            ));
        }
    }

    // Arranger multi-rack masks (more than 1 rack active simultaneously in a section)
    for sec in &model.arranger().sections {
        let count = sec.enabled_rack_count();
        if count > 1 {
            warnings.push(format!(
                "Arranger section '{}': multi-rack mask ({count} concurrent racks) not supported in stock .prj",
                sec.name
            ));
        }
    }

    // Write project.prj
    let mut prj_buf = String::new();
    prj_buf.push_str(PRJ_HEADER_MAGIC);
    prj_buf.push('\n');
    prj_buf.push_str(&format!(
        "name={}\n",
        sanitize_line_value(model.project_name())
    ));
    prj_buf.push_str(&format!("bpm_x100={}\n", model.bpm_x100()));
    prj_buf.push_str(&format!("swing_pct={}\n", model.swing_pct()));
    prj_buf.push_str("launch_mode=exclusive\n");
    prj_buf.push_str(&format!(
        "focused_scene={}\n",
        model.focus().focused_rack.get() + 1
    ));
    prj_buf.push_str(&format!(
        "selected_track={}\n",
        model.focus().selected_track.get() + 1
    ));
    prj_buf.push_str(&format!(
        "master_volume={:.6}\n",
        finite_clamp(buses.master_volume, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME)
    ));
    write_regular_file_checked(&out_dir.join("project.prj"), prj_buf.as_bytes())?;

    // Write scene_01.scn .. scene_16.scn and pattern_01.pat .. pattern_16.pat
    for (r_idx, rack) in model.racks().iter().enumerate() {
        let scn_content = format_scene_text(r_idx, rack);
        write_regular_file_checked(
            &out_dir.join(format!("scene_{:02}.scn", r_idx + 1)),
            scn_content.as_bytes(),
        )?;

        let pat_content = format_pattern_text(r_idx, rack);
        write_regular_file_checked(
            &out_dir.join(format!("pattern_{:02}.pat", r_idx + 1)),
            pat_content.as_bytes(),
        )?;
    }

    let report = PrjCompatReport {
        exported_scenes: RACK_COUNT as u8,
        exported_tracks: (RACK_COUNT * TRACK_COUNT) as u16,
        exported_patterns: RACK_COUNT as u16,
        warnings,
    };

    write_regular_file_checked(
        &out_dir.join("compat_report.txt"),
        report.format_text().as_bytes(),
    )?;

    Ok(report)
}

fn check_global_fx_slot_warnings(
    target: FxSlotTarget,
    slot: &FxSlotState,
    warned_clap: &mut BTreeSet<FxSlotTarget>,
    warnings: &mut Vec<String>,
) {
    let Some(desc) = slot.descriptor else {
        return;
    };
    if desc.is_studio() {
        warnings.push(format!(
            "{}: Studio FX (0x{:04x}) omitted in stock .prj export",
            target.breadcrumb(),
            desc.raw()
        ));
    } else if desc.is_plugin() {
        warned_clap.insert(target);
        warnings.push(format!(
            "{}: CLAP plugin (0x{:08x}) omitted in stock .prj export",
            target.breadcrumb(),
            desc.raw()
        ));
    }
}

fn map_stock_pattern_length(len: u8) -> u8 {
    if len <= 16 {
        16
    } else if len <= 32 {
        32
    } else {
        64
    }
}

fn sanitize_line_value(s: &str) -> String {
    s.chars()
        .filter(|&c| c != '\n' && c != '\r' && c != '\0')
        .collect()
}

fn format_scene_text(rack_idx: usize, rack: &RackModel) -> String {
    let mut out = String::new();
    out.push_str(SCN_HEADER_MAGIC);
    out.push('\n');
    out.push_str(&format!("scene={}\n", rack_idx + 1));
    out.push_str(&format!("name={}\n", sanitize_line_value(&rack.name)));
    out.push_str(&format!(
        "volume={:.6}\n",
        finite_clamp(rack.volume, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME)
    ));
    out.push_str(&format!("mute={}\n", u8::from(rack.mute)));
    out.push_str(&format!("solo={}\n", u8::from(rack.solo)));
    out.push_str(&format!(
        "active_pattern={}\n",
        rack.active_pattern.min(MAX_PATTERN_INDEX)
    ));

    for (t_idx, trk) in rack.tracks.iter().enumerate() {
        let prefix = format!("track.{:02}", t_idx + 1);
        out.push_str(&format!(
            "{prefix}.name={}\n",
            sanitize_line_value(&trk.name)
        ));
        if let Some(sample) = &trk.sample_id {
            if is_safe_prj_rel_path(sample) {
                out.push_str(&format!("{prefix}.sample={sample}\n"));
            }
        }
        out.push_str(&format!(
            "{prefix}.volume={:.6}\n",
            finite_clamp(trk.volume, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME)
        ));
        out.push_str(&format!(
            "{prefix}.pan={:.6}\n",
            finite_clamp(trk.pan, MIN_PAN, MAX_PAN, DEFAULT_PAN)
        ));
        out.push_str(&format!(
            "{prefix}.send_a={:.6}\n",
            finite_clamp(trk.send_a, MIN_SEND, MAX_SEND, DEFAULT_SEND)
        ));
        out.push_str(&format!(
            "{prefix}.send_b={:.6}\n",
            finite_clamp(trk.send_b, MIN_SEND, MAX_SEND, DEFAULT_SEND)
        ));
        out.push_str(&format!("{prefix}.mute={}\n", u8::from(trk.mute)));
        out.push_str(&format!("{prefix}.solo={}\n", u8::from(trk.solo)));
        out.push_str(&format!(
            "{prefix}.choke_group={}\n",
            trk.choke_group.min(MAX_CHOKE_GROUP)
        ));
        out.push_str(&format!(
            "{prefix}.pattern_length={}\n",
            map_stock_pattern_length(trk.pattern_length)
        ));
        out.push_str(&format!(
            "{prefix}.output_route={}\n",
            trk.output_route.as_str()
        ));

        // Stock SP-16 supports FX1 and FX2 (Stock FX descriptors only)
        for (slot_idx, slot) in trk.fx_slots.iter().enumerate().take(2) {
            if let Some(desc) = slot.descriptor {
                if desc.is_stock() {
                    out.push_str(&format!(
                        "{prefix}.fx{}={}:{}:{:.4},{:.4},{:.4},{:.4},{:.4},{:.4}\n",
                        slot_idx + 1,
                        desc.raw(),
                        u8::from(slot.bypassed),
                        finite_clamp(slot.params[0], 0.0, 1.0, DEFAULT_FX_PARAM),
                        finite_clamp(slot.params[1], 0.0, 1.0, DEFAULT_FX_PARAM),
                        finite_clamp(slot.params[2], 0.0, 1.0, DEFAULT_FX_PARAM),
                        finite_clamp(slot.params[3], 0.0, 1.0, DEFAULT_FX_PARAM),
                        finite_clamp(slot.params[4], 0.0, 1.0, DEFAULT_FX_PARAM),
                        finite_clamp(slot.params[5], 0.0, 1.0, DEFAULT_FX_PARAM),
                    ));
                }
            }
        }
    }
    out
}

fn format_pattern_text(rack_idx: usize, rack: &RackModel) -> String {
    let mut out = String::new();
    out.push_str(PAT_HEADER_MAGIC);
    out.push('\n');
    out.push_str(&format!("scene={}\n", rack_idx + 1));
    out.push_str(&format!(
        "pattern={}\n",
        rack.active_pattern.min(MAX_PATTERN_INDEX)
    ));
    for (t_idx, trk) in rack.tracks.iter().enumerate() {
        out.push_str(&format!(
            "track.{:02}.length={}\n",
            t_idx + 1,
            map_stock_pattern_length(trk.pattern_length)
        ));
    }
    out
}

fn parse_scene_text(text: &str, rack: &mut RackModel, base_dir: &Path) -> Result<(), PrjError> {
    let mut lines = text.lines();
    let Some(first) = lines.next().map(str::trim) else {
        return Err(PrjError::InvalidHeader);
    };
    if first != SCN_HEADER_MAGIC {
        return Err(PrjError::InvalidHeader);
    }

    for raw_line in lines {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "name" => {
                if !val.is_empty() && val.len() <= 64 && !val.contains('\0') {
                    rack.name = val.to_owned();
                }
            }
            "volume" => {
                if let Ok(f) = val.parse::<f32>() {
                    rack.volume = finite_clamp(f, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
                }
            }
            "mute" => {
                rack.mute = val == "1" || val.eq_ignore_ascii_case("true");
            }
            "solo" => {
                rack.solo = val == "1" || val.eq_ignore_ascii_case("true");
            }
            "active_pattern" => {
                if let Ok(p) = val.parse::<u8>() {
                    rack.active_pattern = p.min(MAX_PATTERN_INDEX);
                }
            }
            other => {
                if let Some(rest) = other.strip_prefix("track.") {
                    parse_track_kv(rest, val, &mut rack.tracks, base_dir)?;
                }
            }
        }
    }
    Ok(())
}

fn parse_track_kv(
    rest: &str,
    val: &str,
    tracks: &mut [TrackModel; TRACK_COUNT],
    base_dir: &Path,
) -> Result<(), PrjError> {
    let Some((idx_str, field)) = rest.split_once('.') else {
        return Ok(());
    };
    let Ok(track_1based) = idx_str.parse::<usize>() else {
        return Ok(());
    };
    if track_1based == 0 || track_1based > TRACK_COUNT {
        return Ok(());
    }
    let trk = &mut tracks[track_1based - 1];
    match field {
        "name" => {
            if !val.is_empty() && val.len() <= 64 && !val.contains('\0') {
                trk.name = val.to_owned();
            }
        }
        "sample" => {
            if val.is_empty() {
                trk.sample_id = None;
            } else {
                if !is_safe_prj_rel_path(val) {
                    return Err(PrjError::PathTraversal);
                }
                let candidate = base_dir.join(val);
                if let Ok(meta) = fs::symlink_metadata(&candidate) {
                    if meta.file_type().is_symlink() {
                        return Err(PrjError::PathTraversal);
                    }
                }
                trk.sample_id = Some(val.to_owned());
            }
        }
        "volume" => {
            if let Ok(f) = val.parse::<f32>() {
                trk.volume = finite_clamp(f, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
            }
        }
        "pan" => {
            if let Ok(f) = val.parse::<f32>() {
                trk.pan = finite_clamp(f, MIN_PAN, MAX_PAN, DEFAULT_PAN);
            }
        }
        "send_a" => {
            if let Ok(f) = val.parse::<f32>() {
                trk.send_a = finite_clamp(f, MIN_SEND, MAX_SEND, DEFAULT_SEND);
            }
        }
        "send_b" => {
            if let Ok(f) = val.parse::<f32>() {
                trk.send_b = finite_clamp(f, MIN_SEND, MAX_SEND, DEFAULT_SEND);
            }
        }
        "mute" => {
            trk.mute = val == "1" || val.eq_ignore_ascii_case("true");
        }
        "solo" => {
            trk.solo = val == "1" || val.eq_ignore_ascii_case("true");
        }
        "choke_group" => {
            if let Ok(cg) = val.parse::<u8>() {
                trk.choke_group = cg.min(MAX_CHOKE_GROUP);
            }
        }
        "pattern_length" => {
            if let Ok(len) = val.parse::<u8>() {
                trk.pattern_length = len.clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH);
            }
        }
        "output_route" => {
            if let Some(route) = OutputRoute::from_token(val) {
                trk.output_route = route;
            }
        }
        "fx1" => {
            if let Some(slot) = parse_stock_fx_slot(val) {
                trk.fx_slots[0] = slot;
            }
        }
        "fx2" => {
            if let Some(slot) = parse_stock_fx_slot(val) {
                trk.fx_slots[1] = slot;
            }
        }
        _ => {}
    }
    Ok(())
}

fn parse_stock_fx_slot(spec: &str) -> Option<FxSlotState> {
    let mut parts = spec.split(':');
    let id_raw = parts.next()?.parse::<u32>().ok()?;
    let desc = FxDescriptorId::new(id_raw);
    if !desc.is_stock() {
        return None;
    }
    let bypassed = parts.next().is_some_and(|b| b == "1" || b == "true");
    let mut params = [DEFAULT_FX_PARAM; FX_PARAM_COUNT];
    if let Some(param_csv) = parts.next() {
        for (dst, tok) in params.iter_mut().zip(param_csv.split(',')) {
            if let Ok(v) = tok.trim().parse::<f32>() {
                *dst = finite_clamp(v, 0.0, 1.0, DEFAULT_FX_PARAM);
            }
        }
    }
    Some(FxSlotState {
        descriptor: Some(desc),
        bypassed,
        params,
    })
}

fn parse_pattern_text(text: &str, racks: &mut [RackModel]) -> Result<(), PrjError> {
    let mut lines = text.lines();
    let Some(first) = lines.next().map(str::trim) else {
        return Err(PrjError::InvalidHeader);
    };
    if first != PAT_HEADER_MAGIC {
        return Err(PrjError::InvalidHeader);
    }

    let mut scene_idx: usize = 0;
    let mut pattern_idx: Option<u8> = None;
    let mut track_lengths: Vec<(usize, u8)> = Vec::new();

    for raw_line in lines {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "scene" => {
                if let Ok(s) = val.parse::<usize>() {
                    if (1..=RACK_COUNT).contains(&s) {
                        scene_idx = s - 1;
                    }
                }
            }
            "pattern" => {
                if let Ok(p) = val.parse::<u8>() {
                    pattern_idx = Some(p.min(MAX_PATTERN_INDEX));
                }
            }
            other => {
                if let Some(rest) = other.strip_prefix("track.") {
                    if let Some((idx_str, "length")) = rest.split_once('.') {
                        if let (Ok(t1), Ok(len)) = (idx_str.parse::<usize>(), val.parse::<u8>()) {
                            if (1..=TRACK_COUNT).contains(&t1) {
                                track_lengths.push((
                                    t1 - 1,
                                    len.clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH),
                                ));
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(rack) = racks.get_mut(scene_idx) {
        if let Some(p) = pattern_idx {
            rack.active_pattern = p;
        }
        for (t_idx, len) in track_lengths {
            if let Some(trk) = rack.tracks.get_mut(t_idx) {
                trk.pattern_length = len.clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH);
            }
        }
    }
    Ok(())
}

fn validate_external_path(path: &Path) -> Result<(), PrjError> {
    if path.as_os_str().is_empty() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(PrjError::PathTraversal);
    }
    let mut is_root = false;
    let mut first_normal_checked = false;
    for comp in path.components() {
        match comp {
            Component::ParentDir => return Err(PrjError::PathTraversal),
            Component::RootDir => is_root = true,
            Component::Normal(seg) => {
                if is_root && !first_normal_checked {
                    first_normal_checked = true;
                    if seg == "dev" || seg == "sys" || seg == "proc" {
                        return Err(PrjError::PathTraversal);
                    }
                }
            }
            Component::CurDir | Component::Prefix(_) => {}
        }
    }
    Ok(())
}

fn is_safe_prj_rel_path(rel: &str) -> bool {
    if rel.is_empty()
        || rel.len() > 512
        || rel.starts_with('/')
        || rel.starts_with('\\')
        || rel.contains('\0')
        || rel.contains('\\')
    {
        return false;
    }
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return false;
        }
    }
    true
}

fn validate_samples_dir_no_symlinks(dir: &Path) -> Result<(), PrjError> {
    let entries = fs::read_dir(dir)?;
    for entry_res in entries {
        let entry = entry_res?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(PrjError::PathTraversal);
        }
        if meta.is_dir() {
            validate_samples_dir_no_symlinks(&path)?;
        }
    }
    Ok(())
}

fn read_regular_utf8_bounded(
    path: &Path,
    limit: usize,
    total_read: &mut usize,
) -> Result<String, PrjError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(PrjError::PathTraversal);
    }

    let declared_len = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    let projected = total_read.saturating_add(declared_len);
    if projected > limit {
        return Err(PrjError::InflateCapExceeded {
            limit,
            actual: projected,
        });
    }

    let mut file = File::open(path)?;
    let mut bytes = Vec::with_capacity(declared_len.min(65_536));
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let next_total = total_read.saturating_add(n);
        if next_total > limit {
            return Err(PrjError::InflateCapExceeded {
                limit,
                actual: next_total,
            });
        }
        *total_read = next_total;
        bytes.extend_from_slice(&chunk[..n]);
    }

    String::from_utf8(bytes).map_err(|_| PrjError::InvalidUtf8)
}

fn write_regular_file_checked(path: &Path, bytes: &[u8]) -> Result<(), PrjError> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(PrjError::PathTraversal);
        }
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_prj_dir(label: &str) -> PathBuf {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sp16_prj_unit_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn export_and_reimport_sets_exclusive_mode_and_emits_v3_compat_warnings() {
        let dir = temp_prj_dir("roundtrip");
        let mut model = AppModel::new();
        assert_eq!(model.launch_mode(), LaunchMode::Concurrent);

        model.dispatch(Command::SetProjectName("StageSet".to_owned()));
        model.dispatch(Command::SetBpmX100(12_850));
        model.dispatch(Command::SetTrackSample {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            sample_id: Some("samples/kick.wav".to_owned()),
        });
        model.dispatch(Command::SetTrackPatternLength {
            rack: RackId::ZERO,
            track: TrackId::from_const(3),
            len: 12,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                slot: 0,
            },
            descriptor: FxDescriptorId::STOCK_FILTER,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                slot: 1,
            },
            descriptor: FxDescriptorId::STUDIO_EQ,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                slot: 2,
            },
            descriptor: FxDescriptorId::STOCK_DELAY,
        });
        model.dispatch(Command::SetClapSlotOpaqueState {
            target: FxSlotTarget::Master { slot: 0 },
            plugin_id: "com.acme.limiter".to_owned(),
            state: vec![1, 2, 3],
            missing: false,
        });
        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerToggleRackMask {
            section: 0,
            rack: RackId::from_const(0),
        });
        model.dispatch(Command::ArrangerToggleRackMask {
            section: 0,
            rack: RackId::from_const(1),
        });

        let report = export_pioneer_prj(&model, &dir);
        assert!(report.is_ok(), "export failed: {report:?}");
        if let Ok(rep) = report {
            assert_eq!(rep.exported_scenes, 16);
            assert_eq!(rep.exported_tracks, 256);
            assert_eq!(rep.exported_patterns, 16);
            assert!(rep.warnings.iter().any(|w| w.contains("Concurrent")));
            assert!(rep.warnings.iter().any(|w| w.contains("FX3")));
            assert!(rep.warnings.iter().any(|w| w.contains("Studio FX")));
            assert!(rep.warnings.iter().any(|w| w.contains("CLAP")));
            assert!(rep.warnings.iter().any(|w| w.contains("polymeter")));
            assert!(rep.warnings.iter().any(|w| w.contains("multi-rack mask")));
        }

        let imported = import_pioneer_prj(&dir);
        assert!(imported.is_ok(), "import failed: {imported:?}");
        if let Ok(m) = imported {
            assert_eq!(m.launch_mode(), LaunchMode::Exclusive);
            assert_eq!(m.project_name(), "StageSet");
            assert_eq!(m.bpm_x100(), 12_850);
            assert_eq!(
                m.track(RackId::ZERO, TrackId::ZERO).sample_id.as_deref(),
                Some("samples/kick.wav")
            );
            assert_eq!(
                m.track(RackId::ZERO, TrackId::ZERO).fx_slots[0].descriptor,
                Some(FxDescriptorId::STOCK_FILTER)
            );
            // Studio FX and FX3 were omitted on stock export.
            assert!(m.track(RackId::ZERO, TrackId::ZERO).fx_slots[1].is_empty());
            assert!(m.track(RackId::ZERO, TrackId::ZERO).fx_slots[2].is_empty());
            assert_eq!(
                m.track(RackId::ZERO, TrackId::from_const(3)).pattern_length,
                16
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_rejects_traversal_bad_header_bad_utf8_and_inflate_cap() {
        let dir = temp_prj_dir("security");
        assert!(fs::create_dir_all(&dir).is_ok());

        // Path traversal rejected
        assert_eq!(
            import_pioneer_prj(Path::new("../escape.prj")).err(),
            Some(PrjError::PathTraversal)
        );
        assert_eq!(
            import_pioneer_prj(Path::new("/dev/mmcblk0")).err(),
            Some(PrjError::PathTraversal)
        );

        // Invalid header rejected
        let prj = dir.join("project.prj");
        assert!(fs::write(&prj, b"NOT_A_PRJ\nname=bad\n").is_ok());
        assert_eq!(
            import_pioneer_prj(&dir).err(),
            Some(PrjError::InvalidHeader)
        );

        // Invalid UTF-8 rejected
        assert!(fs::write(&prj, [0xFFu8, 0xFE, 0x00, 0x80]).is_ok());
        assert_eq!(import_pioneer_prj(&dir).err(), Some(PrjError::InvalidUtf8));

        // Inflate cap exceeded rejected cleanly without large allocation
        let payload = format!("{PRJ_HEADER_MAGIC}\nname={}\n", "A".repeat(2048));
        assert!(fs::write(&prj, payload.as_bytes()).is_ok());
        assert!(matches!(
            import_pioneer_prj_with_limit(&dir, 256),
            Err(PrjError::InflateCapExceeded { limit: 256, .. })
        ));

        // Sample path traversal inside scene rejected
        assert!(fs::write(&prj, format!("{PRJ_HEADER_MAGIC}\nname=Safe\n")).is_ok());
        assert!(fs::write(
            dir.join("scene_01.scn"),
            format!("{SCN_HEADER_MAGIC}\ntrack.01.sample=../../etc/passwd\n")
        )
        .is_ok());
        assert_eq!(
            import_pioneer_prj(&dir).err(),
            Some(PrjError::PathTraversal)
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
