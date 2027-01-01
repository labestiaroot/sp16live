//! Bidirectional Pioneer TORAIZ SP-16 `.prj` (real `"vltrgzip"` + JUCE binary ValueTree + legacy
//! text) & `.tpkg`/`.sp16`/`.scn` PKWARE ZIP import/export (`PRD §8.3`, `WF-18`, `TM-V3-03`/`TM-V3-08`,
//! `PLG-P0-16`).
//!
//! Enforces:
//! - Real stock Pioneer `"vltrgzip"` 8-byte magic container (`b"vltrgzip"` + RFC 1950 zlib level-1
//!   `0x78 0x01`) wrapping real stock JUCE binary `ValueTree` (`ProjectData` `versionNo = 3` ->
//!   `SceneData0..15` -> `TrackData0..15` / `PatternData0..15` with track-major `16 × 64 × 152 B`
//!   inner-zlib `Steps` matrix + `ArrangementData.Sections` `999 × 8 B` + `RibbonData` +
//!   `MidiSettingData`), with graceful v1 (`112 B`) and v2 (`184 B`) step-matrix decoding.
//! - Real `.tpkg` / `.sp16` / `.scn` (`uid.spid` `ScenePackId`) PKWARE ZIP packages preserving and
//!   extracting all WAV/AIFF/FLAC sample payloads + `.dat` sidecars in [`PioneerImportReport`].
//! - Auto-detection across `.tpkg`/`.sp16`/`.scn` ZIP, `"vltrgzip"` `.prj`, raw zlib `.prj`, and
//!   legacy `SP16PRJ1` text fixtures.
//! - `LaunchMode` (`Concurrent | Exclusive`): every imported Pioneer stock `.prj`/package forces
//!   `LaunchMode::Exclusive`.
//! - Strict `<= 64 MiB` (`PRJ_MAX_INFLATE_BYTES`) cumulative read/inflate cap, bounded ValueTree
//!   limits (`max_total_nodes <= 16_384`, `max_total_vars <= 262_144`), zero path traversal/symlinks,
//!   and `finite_clamp()` on every floating-point field.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

use sp16_core::{RackId, TrackId, PATTERN_COUNT, RACK_COUNT, TRACK_COUNT};

use crate::arranger::{ArrangerSection, ArrangerState, MAX_ARRANGER_SECTIONS};
use crate::project::{
    bus_vol_u8_to_linear, finite_clamp, linear_to_bus_vol_u8, AdsrConfig, FxDescriptorId,
    FxSlotState, FxSlotTarget, LfoConfig, LfoDest, LfoMode, LfoShape, OutputRoute, RackModel,
    StepData, StepKind, TrackModel, TrackPatternData, TrigCondition, DEFAULT_FX_PARAM, DEFAULT_PAN,
    DEFAULT_PROJECT_NAME, DEFAULT_SEND, DEFAULT_VOLUME, FX_PARAM_COUNT, MAX_CHOKE_GROUP, MAX_PAN,
    MAX_PATTERN_INDEX, MAX_PATTERN_LENGTH, MAX_SEND, MAX_VOLUME, MIN_PAN, MIN_PATTERN_LENGTH,
    MIN_SEND, MIN_VOLUME, MOTION_LANE_COUNT, STEPS_PER_PATTERN,
};
use crate::prophet6::Prophet6Owner;
use crate::wave_edit::{StretchMode, WaveEditState};
use crate::zlib_zip::{
    looks_like_raw_zlib, looks_like_vltrgzip, looks_like_zip, looks_like_zlib, read_zip, write_zip,
    zlib_compress, zlib_compress_vltrgzip, zlib_decompress, zlib_decompress_vltrgzip, ZipEntry,
    ZipLimits, ZlibZipError, DEFAULT_MAX_ZIP_ENTRIES, VLTRGZIP_MAGIC,
};
use crate::{
    AppModel, DEFAULT_BPM_X100, DEFAULT_SWING_PCT, MAX_BPM_X100, MAX_SWING_PCT, MIN_BPM_X100,
    SWING_KNOB_COL,
};

/// Hard `64 MiB` cap for `.prj` / `.tpkg` / `.sp16` / `.scn` read/inflate (`Threat Model §3.3`).
pub const PRJ_MAX_INFLATE_BYTES: usize = 64 * 1024 * 1024;

/// Clean-room canonical Pioneer `.prj` text fixture header magic.
pub const PRJ_HEADER_MAGIC: &str = "SP16PRJ1";
/// Clean-room canonical Pioneer `.scn` scene metadata header magic.
pub const SCN_HEADER_MAGIC: &str = "SP16SCN1";
/// Clean-room canonical Pioneer `.pat` pattern metadata header magic.
pub const PAT_HEADER_MAGIC: &str = "SP16PAT1";

/// Stock Pioneer SP-16 `.scn` scene-package ID filename (`ScenePackId` inside `"vltrgzip"`).
pub const STOCK_SCENE_PACK_ID_ENTRY: &str = "uid.spid";

/// Stock Pioneer `PatternData.Steps` matrix geometry (`16 tracks × 64 steps × 152 B = 155,648 B`).
pub const STOCK_STEP_COUNT: usize = 64;
pub const STOCK_TRACK_COUNT: usize = 16;
pub const STOCK_LOCK_WORD_COUNT: usize = 35;
pub const STOCK_STEP_RECORD_V1_BYTES: usize = 112;
pub const STOCK_STEP_RECORD_V2_BYTES: usize = 184;
pub const STOCK_STEP_RECORD_V3_BYTES: usize = 152;
pub const STOCK_STEPS_V3_BYTES: usize =
    STOCK_TRACK_COUNT * STOCK_STEP_COUNT * STOCK_STEP_RECORD_V3_BYTES;

/// Stock Pioneer `ArrangementData.Sections` geometry (`999 × 8 B = 7,992 B`).
pub const STOCK_SECTION_COUNT: usize = 999;
pub const STOCK_SECTIONS_BYTES: usize = STOCK_SECTION_COUNT * 8;

/// Structural caps for JUCE binary ValueTree decoding (`Threat Model §3.3`, `PLG-P0-16`).
pub const VT_MAX_DEPTH: usize = 64;
pub const VT_MAX_CHILDREN: usize = 4_096;
pub const VT_MAX_PROPS_PER_NODE: usize = 4_096;
pub const VT_MAX_TOTAL_NODES: usize = 16_384;
pub const VT_MAX_TOTAL_VARS: usize = 262_144;
pub const VT_MAX_STRING_BYTES: usize = 1024 * 1024;
pub const VT_MAX_BINARY_BYTES: usize = 16 * 1024 * 1024;

const READ_CHUNK_BYTES: usize = 8_192;

// JUCE var::writeToStream binary type markers
const VT_VAR_INT: u8 = 1;
const VT_VAR_BOOL_TRUE: u8 = 2;
const VT_VAR_BOOL_FALSE: u8 = 3;
const VT_VAR_DOUBLE: u8 = 4;
const VT_VAR_STRING: u8 = 5;
const VT_VAR_INT64: u8 = 6;
const VT_VAR_ARRAY: u8 = 7;
const VT_VAR_BINARY: u8 = 8;
const VT_VAR_UNDEFINED: u8 = 9;

/// Scene/Rack launch exclusivity mode (`PRD §8.3`, `WF-18`).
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

/// Errors produced by Pioneer stock `.prj` / `.tpkg` / `.sp16` / `.scn` import or export.
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum PrjError {
    Io(ErrorKind),
    InvalidHeader,
    InflateCapExceeded { limit: usize, actual: usize },
    PathTraversal,
    InvalidUtf8,
    StageLockActive,
    InvalidValueTree(&'static str),
    Compression(ZlibZipError),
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
            Self::InvalidValueTree(msg) => {
                write!(f, "corrupt or out-of-bounds binary ValueTree: {msg}")
            }
            Self::Compression(err) => write!(f, "compression/ZIP error: {err}"),
        }
    }
}

impl std::error::Error for PrjError {}

impl From<std::io::Error> for PrjError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.kind())
    }
}

impl From<ZlibZipError> for PrjError {
    fn from(err: ZlibZipError) -> Self {
        match err {
            ZlibZipError::InflateCapExceeded { limit, actual } => {
                Self::InflateCapExceeded { limit, actual }
            }
            ZlibZipError::UnsafeEntryName(_) | ZlibZipError::SymlinkEntryForbidden(_) => {
                Self::PathTraversal
            }
            ZlibZipError::InvalidUtf8 => Self::InvalidUtf8,
            other => Self::Compression(other),
        }
    }
}

/// Deterministic compatibility summary produced by Pioneer `.prj` / `.tpkg` / `.sp16` export.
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

/// Rich result of importing a Pioneer stock `.tpkg`, `.sp16`, `.scn`, or `.prj` package,
/// preserving every extracted WAV/AIFF/FLAC sample and `.dat` sidecar instead of discarding them.
#[derive(Clone, Debug)]
pub struct PioneerImportReport {
    pub model: AppModel,
    /// Extracted audio sample payloads `(safe_relative_path, raw_bytes)` from ZIP packages.
    pub extracted_samples: Vec<(String, Vec<u8>)>,
    /// Extracted `SampleAdjunctData` (`.dat`) sidecars `(safe_relative_path, raw_bytes)`.
    pub extracted_sidecars: Vec<(String, Vec<u8>)>,
    /// `true` when the package contained a stock `uid.spid` (`ScenePackId`) scene-package header.
    pub is_scene_package: bool,
    /// Entry filename of the `.prj` inside the ZIP package (when imported from ZIP).
    pub project_entry_name: Option<String>,
    /// Non-fatal migration/import diagnostics.
    pub warnings: Vec<String>,
}

// ===========================================================================
// Clean-Room JUCE Binary ValueTree Codec (Bounded per Threat Model §3.3)
// ===========================================================================

/// Structural decode ceilings for binary ValueTree streams (`PLG-P0-16`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ValueTreeLimits {
    pub max_depth: usize,
    pub max_children: usize,
    pub max_props_per_node: usize,
    pub max_total_nodes: usize,
    pub max_total_vars: usize,
    pub max_string_bytes: usize,
    pub max_binary_bytes: usize,
}

impl ValueTreeLimits {
    pub const fn new() -> Self {
        Self {
            max_depth: VT_MAX_DEPTH,
            max_children: VT_MAX_CHILDREN,
            max_props_per_node: VT_MAX_PROPS_PER_NODE,
            max_total_nodes: VT_MAX_TOTAL_NODES,
            max_total_vars: VT_MAX_TOTAL_VARS,
            max_string_bytes: VT_MAX_STRING_BYTES,
            max_binary_bytes: VT_MAX_BINARY_BYTES,
        }
    }

    #[inline]
    pub const fn clamped(self) -> Self {
        Self {
            max_depth: min_usize(self.max_depth, VT_MAX_DEPTH),
            max_children: min_usize(self.max_children, VT_MAX_CHILDREN),
            max_props_per_node: min_usize(self.max_props_per_node, VT_MAX_PROPS_PER_NODE),
            max_total_nodes: min_usize(self.max_total_nodes, VT_MAX_TOTAL_NODES),
            max_total_vars: min_usize(self.max_total_vars, VT_MAX_TOTAL_VARS),
            max_string_bytes: min_usize(self.max_string_bytes, VT_MAX_STRING_BYTES),
            max_binary_bytes: min_usize(self.max_binary_bytes, VT_MAX_BINARY_BYTES),
        }
    }
}

impl Default for ValueTreeLimits {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
const fn min_usize(a: usize, b: usize) -> usize {
    if a < b {
        a
    } else {
        b
    }
}

/// Typed property variant inside a JUCE binary ValueTree node.
#[derive(Clone, PartialEq, Debug)]
pub enum VtVar {
    Void,
    Int(i32),
    Int64(i64),
    Bool(bool),
    Double(f64),
    String(String),
    Binary(Vec<u8>),
    Array(Vec<VtVar>),
}

impl VtVar {
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(i64::from(*v)),
            Self::Int64(v) => Some(*v),
            Self::Bool(b) => Some(i64::from(*b)),
            Self::Double(d) if d.is_finite() => Some(d.round() as i64),
            Self::String(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Double(d) if d.is_finite() => Some(*d),
            Self::Int(v) => Some(f64::from(*v)),
            Self::Int64(v) => Some(*v as f64),
            Self::String(s) => s.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            Self::Int(v) => Some(*v != 0),
            Self::Int64(v) => Some(*v != 0),
            Self::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "1" | "true" => Some(true),
                "0" | "false" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[VtVar]> {
        match self {
            Self::Array(arr) => Some(arr.as_slice()),
            _ => None,
        }
    }

    pub fn as_binary(&self) -> Option<&[u8]> {
        match self {
            Self::Binary(b) => Some(b.as_slice()),
            _ => None,
        }
    }
}

/// Clean-room JUCE binary ValueTree node (`tag`, typed `props`, recursive `children`).
#[derive(Clone, PartialEq, Debug)]
pub struct ValueTreeNode {
    pub tag: String,
    pub props: Vec<(String, VtVar)>,
    pub children: Vec<ValueTreeNode>,
}

impl ValueTreeNode {
    pub fn new(tag: impl Into<String>) -> Self {
        Self {
            tag: tag.into(),
            props: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn set_prop(&mut self, name: impl Into<String>, value: VtVar) {
        let key = name.into();
        if let Some((_, existing)) = self.props.iter_mut().find(|(k, _)| k == &key) {
            *existing = value;
        } else {
            self.props.push((key, value));
        }
    }

    pub fn prop(&self, name: &str) -> Option<&VtVar> {
        self.props.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    pub fn add_child(&mut self, child: ValueTreeNode) {
        self.children.push(child);
    }

    pub fn child(&self, tag: &str) -> Option<&ValueTreeNode> {
        self.children.iter().find(|c| c.tag == tag)
    }
}

/// Writes a JUCE signed compressed integer: 1 header byte `(len | (negative << 7))` (`len <= 4`)
/// followed by `len` little-endian magnitude bytes (minimal encoding).
fn write_compressed_int(val: i64, out: &mut Vec<u8>) {
    let negative = val < 0;
    let mag: u64 = val.unsigned_abs();
    let mut len = 0usize;
    let mut tmp = mag;
    while tmp != 0 && len < 4 {
        len += 1;
        tmp >>= 8;
    }
    let head = (len as u8) | if negative { 0x80 } else { 0x00 };
    out.push(head);
    for k in 0..len {
        out.push(((mag >> (8 * k)) & 0xFF) as u8);
    }
}

fn write_cstr(s: &str, out: &mut Vec<u8>) {
    for &b in s.as_bytes() {
        if b != 0 {
            out.push(b);
        }
    }
    out.push(0);
}

fn encode_vt_var_payload(val: &VtVar, out: &mut Vec<u8>, depth: usize) -> Result<(), PrjError> {
    if depth > VT_MAX_DEPTH {
        return Err(PrjError::InvalidValueTree("variant nesting depth exceeded"));
    }
    match val {
        VtVar::Void => {}
        VtVar::Int(v) => {
            out.push(VT_VAR_INT);
            out.extend_from_slice(&v.to_le_bytes());
        }
        VtVar::Bool(true) => out.push(VT_VAR_BOOL_TRUE),
        VtVar::Bool(false) => out.push(VT_VAR_BOOL_FALSE),
        VtVar::Double(d) => {
            let clean = if d.is_finite() { *d } else { 0.0 };
            out.push(VT_VAR_DOUBLE);
            out.extend_from_slice(&clean.to_le_bytes());
        }
        VtVar::String(s) => {
            out.push(VT_VAR_STRING);
            write_cstr(s, out);
        }
        VtVar::Int64(v) => {
            out.push(VT_VAR_INT64);
            out.extend_from_slice(&v.to_le_bytes());
        }
        VtVar::Array(items) => {
            out.push(VT_VAR_ARRAY);
            write_compressed_int(items.len() as i64, out);
            for item in items {
                let mut elem_buf = Vec::new();
                encode_vt_var_payload(item, &mut elem_buf, depth + 1)?;
                write_compressed_int(elem_buf.len() as i64, out);
                out.extend_from_slice(&elem_buf);
            }
        }
        VtVar::Binary(bytes) => {
            out.push(VT_VAR_BINARY);
            out.extend_from_slice(bytes);
        }
    }
    Ok(())
}

fn encode_vt_node_into(
    node: &ValueTreeNode,
    out: &mut Vec<u8>,
    depth: usize,
) -> Result<(), PrjError> {
    if depth > VT_MAX_DEPTH {
        return Err(PrjError::InvalidValueTree("ValueTree depth exceeded"));
    }
    write_cstr(&node.tag, out);
    write_compressed_int(node.props.len() as i64, out);
    for (k, v) in &node.props {
        write_cstr(k, out);
        let mut payload = Vec::new();
        encode_vt_var_payload(v, &mut payload, depth + 1)?;
        write_compressed_int(payload.len() as i64, out);
        out.extend_from_slice(&payload);
    }
    write_compressed_int(node.children.len() as i64, out);
    for child in &node.children {
        encode_vt_node_into(child, out, depth + 1)?;
    }
    Ok(())
}

/// Encodes a [`ValueTreeNode`] into canonical JUCE binary ValueTree bytes.
pub fn encode_value_tree(root: &ValueTreeNode) -> Result<Vec<u8>, PrjError> {
    let mut out = Vec::with_capacity(4_096);
    encode_vt_node_into(root, &mut out, 0)?;
    Ok(out)
}

struct VtDecoder<'a> {
    data: &'a [u8],
    pos: usize,
    limits: ValueTreeLimits,
    total_nodes: usize,
    total_vars: usize,
}

impl<'a> VtDecoder<'a> {
    fn read_u8(&mut self) -> Result<u8, PrjError> {
        let Some(&b) = self.data.get(self.pos) else {
            return Err(PrjError::InvalidValueTree("unexpected EOF"));
        };
        self.pos += 1;
        Ok(b)
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8], PrjError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(PrjError::InvalidValueTree("length overflow"))?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or(PrjError::InvalidValueTree("unexpected EOF"))?;
        self.pos = end;
        Ok(slice)
    }

    /// Reads a JUCE signed compressed integer honoring bit 7 (`head & 0x80`) as sign bit.
    fn read_compressed_int(&mut self) -> Result<i64, PrjError> {
        let head = self.read_u8()?;
        let num_bytes = usize::from(head & 0x7F);
        if num_bytes > 4 {
            return Err(PrjError::InvalidValueTree("compressed int width > 4"));
        }
        let mut raw: u64 = 0;
        if num_bytes > 0 {
            let slice = self.read_exact(num_bytes)?;
            for (k, &b) in slice.iter().enumerate() {
                raw |= u64::from(b) << (8 * k);
            }
        }
        let negative = (head & 0x80) != 0;
        Ok(if negative { -(raw as i64) } else { raw as i64 })
    }

    fn read_compressed_nonneg(&mut self) -> Result<usize, PrjError> {
        let v = self.read_compressed_int()?;
        if v < 0 {
            return Err(PrjError::InvalidValueTree("negative compressed int count"));
        }
        usize::try_from(v).map_err(|_| PrjError::InvalidValueTree("compressed int overflow"))
    }

    fn read_cstr(&mut self) -> Result<String, PrjError> {
        let start = self.pos;
        let max_end = self
            .pos
            .saturating_add(self.limits.max_string_bytes)
            .min(self.data.len());
        let mut cursor = start;
        while cursor < max_end {
            if self.data[cursor] == 0 {
                let raw = &self.data[start..cursor];
                self.pos = cursor + 1;
                let s = core::str::from_utf8(raw).map_err(|_| PrjError::InvalidUtf8)?;
                return Ok(s.to_owned());
            }
            cursor += 1;
        }
        if cursor >= self.data.len() {
            Err(PrjError::InvalidValueTree("unterminated string"))
        } else {
            Err(PrjError::InvalidValueTree(
                "string exceeds max_string_bytes",
            ))
        }
    }

    fn decode_var(&mut self, payload: &[u8], depth: usize) -> Result<VtVar, PrjError> {
        self.total_vars = self.total_vars.saturating_add(1);
        if self.total_vars > self.limits.max_total_vars {
            return Err(PrjError::InvalidValueTree("max_total_vars exceeded"));
        }
        if depth > self.limits.max_depth {
            return Err(PrjError::InvalidValueTree("variant max_depth exceeded"));
        }
        if payload.is_empty() {
            return Ok(VtVar::Void);
        }
        let marker = payload[0];
        let body = &payload[1..];
        match marker {
            VT_VAR_INT => {
                if body.len() != 4 {
                    return Err(PrjError::InvalidValueTree("invalid int32 var length"));
                }
                Ok(VtVar::Int(i32::from_le_bytes([
                    body[0], body[1], body[2], body[3],
                ])))
            }
            VT_VAR_BOOL_TRUE => {
                if !body.is_empty() {
                    return Err(PrjError::InvalidValueTree("non-empty bool var payload"));
                }
                Ok(VtVar::Bool(true))
            }
            VT_VAR_BOOL_FALSE => {
                if !body.is_empty() {
                    return Err(PrjError::InvalidValueTree("non-empty bool var payload"));
                }
                Ok(VtVar::Bool(false))
            }
            VT_VAR_DOUBLE => {
                if body.len() != 8 {
                    return Err(PrjError::InvalidValueTree("invalid double var length"));
                }
                let raw = f64::from_le_bytes([
                    body[0], body[1], body[2], body[3], body[4], body[5], body[6], body[7],
                ]);
                Ok(VtVar::Double(if raw.is_finite() { raw } else { 0.0 }))
            }
            VT_VAR_STRING => {
                if body.len() > self.limits.max_string_bytes + 1 {
                    return Err(PrjError::InvalidValueTree("string var exceeds limit"));
                }
                let raw = if body.last() == Some(&0) {
                    &body[..body.len() - 1]
                } else {
                    body
                };
                let s = core::str::from_utf8(raw).map_err(|_| PrjError::InvalidUtf8)?;
                Ok(VtVar::String(s.to_owned()))
            }
            VT_VAR_INT64 => {
                if body.len() != 8 {
                    return Err(PrjError::InvalidValueTree("invalid int64 var length"));
                }
                Ok(VtVar::Int64(i64::from_le_bytes([
                    body[0], body[1], body[2], body[3], body[4], body[5], body[6], body[7],
                ])))
            }
            VT_VAR_ARRAY => {
                let mut sub = VtDecoder {
                    data: body,
                    pos: 0,
                    limits: self.limits,
                    total_nodes: self.total_nodes,
                    total_vars: self.total_vars,
                };
                let count = sub.read_compressed_nonneg()?;
                if count > self.limits.max_children {
                    return Err(PrjError::InvalidValueTree("array var exceeds max_children"));
                }
                let mut items = Vec::with_capacity(count.min(256));
                for _ in 0..count {
                    let item_len = sub.read_compressed_nonneg()?;
                    let item_slice = sub.read_exact(item_len)?;
                    let item = sub.decode_var(item_slice, depth + 1)?;
                    items.push(item);
                }
                if sub.pos != sub.data.len() {
                    return Err(PrjError::InvalidValueTree("trailing bytes in array var"));
                }
                self.total_vars = sub.total_vars;
                Ok(VtVar::Array(items))
            }
            VT_VAR_BINARY => {
                if body.len() > self.limits.max_binary_bytes {
                    return Err(PrjError::InvalidValueTree("binary var exceeds limit"));
                }
                Ok(VtVar::Binary(body.to_vec()))
            }
            VT_VAR_UNDEFINED => {
                if !body.is_empty() {
                    return Err(PrjError::InvalidValueTree(
                        "non-empty undefined var payload",
                    ));
                }
                Ok(VtVar::Void)
            }
            _ => Err(PrjError::InvalidValueTree("unknown variant type marker")),
        }
    }

    fn decode_node(&mut self, depth: usize) -> Result<ValueTreeNode, PrjError> {
        if depth > self.limits.max_depth {
            return Err(PrjError::InvalidValueTree("max_depth exceeded"));
        }
        self.total_nodes = self.total_nodes.saturating_add(1);
        if self.total_nodes > self.limits.max_total_nodes {
            return Err(PrjError::InvalidValueTree("max_total_nodes exceeded"));
        }

        let tag = self.read_cstr()?;
        let num_props = self.read_compressed_nonneg()?;
        if num_props > self.limits.max_props_per_node {
            return Err(PrjError::InvalidValueTree("max_props_per_node exceeded"));
        }

        let mut props = Vec::with_capacity(num_props.min(64));
        for _ in 0..num_props {
            let key = self.read_cstr()?;
            let val_len = self.read_compressed_nonneg()?;
            if val_len > self.limits.max_binary_bytes + 1 {
                return Err(PrjError::InvalidValueTree("property value exceeds cap"));
            }
            let payload = self.read_exact(val_len)?;
            let var = self.decode_var(payload, depth + 1)?;
            props.push((key, var));
        }

        let num_children = self.read_compressed_nonneg()?;
        if num_children > self.limits.max_children {
            return Err(PrjError::InvalidValueTree("max_children exceeded"));
        }
        let mut children = Vec::with_capacity(num_children.min(64));
        for _ in 0..num_children {
            children.push(self.decode_node(depth + 1)?);
        }

        Ok(ValueTreeNode {
            tag,
            props,
            children,
        })
    }
}

/// Decodes a JUCE binary ValueTree strictly bounded by `limits` (clamped to Threat Model §3.3).
pub fn decode_value_tree(bytes: &[u8], limits: ValueTreeLimits) -> Result<ValueTreeNode, PrjError> {
    let mut dec = VtDecoder {
        data: bytes,
        pos: 0,
        limits: limits.clamped(),
        total_nodes: 0,
        total_vars: 0,
    };
    let root = dec.decode_node(0)?;
    if dec.pos != dec.data.len() {
        return Err(PrjError::InvalidValueTree("trailing bytes after root node"));
    }
    Ok(root)
}

// ===========================================================================
// Pioneer Binary `.prj` & `.sp16` ZIP Bidirectional Mapping
// ===========================================================================

fn build_compat_report(model: &AppModel) -> PrjCompatReport {
    let mut warnings: Vec<String> = Vec::new();

    if model.launch_mode() == LaunchMode::Concurrent {
        warnings.push(
            "LaunchMode::Concurrent multi-rack playback downgraded to stock LaunchMode::Exclusive"
                .to_owned(),
        );
    }

    let mut warned_clap_targets: BTreeSet<FxSlotTarget> = BTreeSet::new();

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
            if !matches!(trk.pattern_length, 16 | 32 | 64) {
                warnings.push(format!(
                    "R{:02}·T{:02}: polymeter track length {} mapped to stock length {} (stock supports {{16, 32, 64}})",
                    r_idx + 1,
                    t_idx + 1,
                    trk.pattern_length,
                    map_stock_pattern_length(trk.pattern_length)
                ));
            }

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

    for (&target, rec) in model.clap_slots() {
        if warned_clap_targets.insert(target) {
            warnings.push(format!(
                "{}: CLAP plugin '{}' state omitted in stock .prj export",
                target.breadcrumb(),
                rec.plugin_id
            ));
        }
    }

    for sec in &model.arranger().sections {
        let count = sec.enabled_rack_count();
        if count > 1 {
            warnings.push(format!(
                "Arranger section '{}': multi-rack mask ({count} concurrent racks) not supported in stock .prj",
                sec.name
            ));
        }
    }

    PrjCompatReport {
        exported_scenes: RACK_COUNT as u8,
        exported_tracks: (RACK_COUNT * TRACK_COUNT) as u16,
        exported_patterns: RACK_COUNT as u16,
        warnings,
    }
}

// ===========================================================================
// Real Stock Pioneer TORAIZ SP-16 StepMatrix & ArrangementData Binary Codecs
// ===========================================================================

const STOCK_VALUE_FULL: f64 = 2_097_151.0; // (1 << 21) - 1
const STOCK_EMPTY_TRACK: i32 = -127;
const STOCK_EMPTY_STEP: i32 = -126;
const STOCK_LOCK_NONE_VAL: i32 = -32_768;
const STOCK_FX_FIRST_SLOT: usize = 23;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
struct StockLockWord {
    vct: u8,
    value22: i32,
    idx: u8,
    empty: bool,
}

impl StockLockWord {
    #[inline]
    const fn none_index(slot: usize) -> u8 {
        if slot < STOCK_FX_FIRST_SLOT {
            slot as u8
        } else {
            (5 + (slot - STOCK_FX_FIRST_SLOT) % 6) as u8
        }
    }

    #[inline]
    const fn empty_for_slot(slot: usize) -> Self {
        Self {
            vct: 0,
            value22: STOCK_LOCK_NONE_VAL,
            idx: Self::none_index(slot),
            empty: true,
        }
    }

    #[inline]
    const fn with_value(slot: usize, value22: i32) -> Self {
        Self {
            vct: 1,
            value22,
            idx: Self::none_index(slot),
            empty: false,
        }
    }

    #[inline]
    const fn unpack(word: u32) -> Self {
        let idx = (word & 0xFF) as u8;
        let raw22 = (word >> 8) & 0x3F_FFFF;
        let value22 = if (raw22 & 0x20_0000) != 0 {
            (raw22 as i32) - 0x40_0000
        } else {
            raw22 as i32
        };
        let vct = (word >> 30) as u8;
        let empty = vct == 0 && value22 == STOCK_LOCK_NONE_VAL;
        Self {
            vct,
            value22,
            idx,
            empty,
        }
    }

    #[inline]
    const fn pack(self) -> u32 {
        if self.empty {
            0x3F80_0000u32 | (self.idx as u32)
        } else {
            let clamped = if self.value22 < -0x20_0000 {
                -0x20_0000
            } else if self.value22 > 0x1F_FFFF {
                0x1F_FFFF
            } else {
                self.value22
            };
            (((self.vct & 3) as u32) << 30)
                | (((clamped as u32) & 0x3F_FFFF) << 8)
                | (self.idx as u32)
        }
    }
}

#[derive(Clone, Eq, PartialEq, Debug)]
struct StockStepRecord {
    trigger: i32,
    value2: i32,
    type_flags: i32,
    slots: [StockLockWord; STOCK_LOCK_WORD_COUNT],
}

impl StockStepRecord {
    fn empty() -> Self {
        let mut slots = [StockLockWord::empty_for_slot(0); STOCK_LOCK_WORD_COUNT];
        for (s, dst) in slots.iter_mut().enumerate() {
            *dst = StockLockWord::empty_for_slot(s);
        }
        Self {
            trigger: STOCK_EMPTY_TRACK,
            value2: STOCK_EMPTY_STEP,
            type_flags: 15,
            slots,
        }
    }

    #[inline]
    fn programmed(&self) -> bool {
        (0..(STOCK_TRACK_COUNT as i32)).contains(&self.trigger)
    }

    #[inline]
    fn has_locks(&self) -> bool {
        self.slots.iter().any(|w| !w.empty)
    }

    fn check_validity(&mut self) {
        if self.trigger > 15 {
            self.trigger = STOCK_EMPTY_TRACK;
        }
        if self.value2 > 63 {
            self.value2 = STOCK_EMPTY_STEP;
        }
        if !matches!(self.type_flags, 0 | 8 | 9 | 10 | 11 | 12 | 15) {
            self.type_flags = 15;
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
struct StepLayout {
    record_bytes: usize,
    main_words_in_file: usize,
    kept_main_words: usize,
}

impl StepLayout {
    const fn for_version(version_no: i32) -> Self {
        match version_no {
            1 => Self {
                record_bytes: STOCK_STEP_RECORD_V1_BYTES,
                main_words_in_file: 13,
                kept_main_words: 13,
            },
            2 => Self {
                record_bytes: STOCK_STEP_RECORD_V2_BYTES,
                main_words_in_file: 31,
                kept_main_words: 13,
            },
            _ => Self {
                record_bytes: STOCK_STEP_RECORD_V3_BYTES,
                main_words_in_file: 23,
                kept_main_words: 23,
            },
        }
    }

    const fn blob_bytes(self) -> usize {
        STOCK_TRACK_COUNT * STOCK_STEP_COUNT * self.record_bytes
    }
}

#[inline]
fn read_i32_le(buf: &[u8], off: usize) -> i32 {
    i32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn encode_stock_steps_zlib(records: &[StockStepRecord]) -> Vec<u8> {
    let total = STOCK_TRACK_COUNT * STOCK_STEP_COUNT;
    let mut raw = Vec::with_capacity(STOCK_STEPS_V3_BYTES);
    let empty_fallback = StockStepRecord::empty();
    for idx in 0..total {
        let rec = records.get(idx).unwrap_or(&empty_fallback);
        raw.extend_from_slice(&rec.trigger.to_le_bytes());
        raw.extend_from_slice(&rec.value2.to_le_bytes());
        raw.extend_from_slice(&rec.type_flags.to_le_bytes());
        for w in &rec.slots {
            raw.extend_from_slice(&w.pack().to_le_bytes());
        }
    }
    zlib_compress(&raw)
}

fn map_zlib_budget_error(
    err: ZlibZipError,
    remaining_before: usize,
    total_limit: usize,
) -> PrjError {
    match err {
        ZlibZipError::InflateCapExceeded { actual, .. } => PrjError::InflateCapExceeded {
            limit: total_limit,
            actual: total_limit
                .saturating_sub(remaining_before)
                .saturating_add(actual),
        },
        other => PrjError::from(other),
    }
}

fn decompress_zlib_with_budget(
    blob: &[u8],
    vltrgzip: bool,
    remaining_inflate_budget: &mut usize,
    total_limit: usize,
) -> Result<Vec<u8>, PrjError> {
    let before = *remaining_inflate_budget;
    let result = if vltrgzip {
        zlib_decompress_vltrgzip(blob, before)
    } else {
        zlib_decompress(blob, before)
    };
    let inflated = result.map_err(|err| map_zlib_budget_error(err, before, total_limit))?;
    if inflated.len() > before {
        return Err(PrjError::InflateCapExceeded {
            limit: total_limit,
            actual: total_limit
                .saturating_sub(before)
                .saturating_add(inflated.len()),
        });
    }
    *remaining_inflate_budget = before - inflated.len();
    Ok(inflated)
}

fn inflate_stock_blob_with_budget(
    blob: &[u8],
    max_output: usize,
    remaining_inflate_budget: &mut usize,
    total_limit: usize,
) -> Result<Vec<u8>, PrjError> {
    let before = *remaining_inflate_budget;
    let cap = max_output.min(before);
    let inflated = if looks_like_raw_zlib(blob) {
        zlib_decompress(blob, cap).map_err(|err| map_zlib_budget_error(err, before, total_limit))?
    } else if looks_like_vltrgzip(blob) {
        zlib_decompress_vltrgzip(blob, cap)
            .map_err(|err| map_zlib_budget_error(err, before, total_limit))?
    } else if blob.len() <= cap {
        blob.to_vec()
    } else {
        return Err(PrjError::InflateCapExceeded {
            limit: total_limit,
            actual: total_limit
                .saturating_sub(before)
                .saturating_add(blob.len()),
        });
    };
    if inflated.len() > before {
        return Err(PrjError::InflateCapExceeded {
            limit: total_limit,
            actual: total_limit
                .saturating_sub(before)
                .saturating_add(inflated.len()),
        });
    }
    *remaining_inflate_budget = before - inflated.len();
    Ok(inflated)
}

fn decode_stock_steps_zlib(
    blob: &[u8],
    version_no: i32,
    remaining_inflate_budget: &mut usize,
    total_limit: usize,
) -> Result<Vec<StockStepRecord>, PrjError> {
    let layout = StepLayout::for_version(version_no);
    let inflated = inflate_stock_blob_with_budget(
        blob,
        layout.blob_bytes().saturating_mul(2),
        remaining_inflate_budget,
        total_limit,
    )?;

    let total = STOCK_TRACK_COUNT * STOCK_STEP_COUNT;
    let mut records = vec![StockStepRecord::empty(); total];
    for (k, rec) in records.iter_mut().enumerate() {
        let base = k * layout.record_bytes;
        if base + layout.record_bytes > inflated.len() {
            break;
        }
        let trigger = read_i32_le(&inflated, base);
        if !(STOCK_EMPTY_TRACK..=15).contains(&trigger) {
            // Firmware stops decoding pattern on out-of-range track sentinel.
            break;
        }
        rec.trigger = trigger;
        rec.value2 = read_i32_le(&inflated, base + 4);
        rec.type_flags = read_i32_le(&inflated, base + 8);
        for (s, dst) in rec
            .slots
            .iter_mut()
            .enumerate()
            .take(layout.kept_main_words)
        {
            *dst = StockLockWord::unpack(read_u32_le(&inflated, base + 12 + s * 4));
        }
        let fx_off = base + 12 + layout.main_words_in_file * 4;
        for f in 0..12 {
            rec.slots[STOCK_FX_FIRST_SLOT + f] =
                StockLockWord::unpack(read_u32_le(&inflated, fx_off + f * 4));
        }
        rec.check_validity();
    }
    Ok(records)
}

fn encode_stock_sections_zlib(arranger: &ArrangerState) -> Vec<u8> {
    let mut raw = Vec::with_capacity(STOCK_SECTIONS_BYTES);
    for idx in 0..STOCK_SECTION_COUNT {
        if let Some(sec) = arranger.sections.get(idx) {
            let scene: u8 = (0..RACK_COUNT)
                .find(|&r| (sec.rack_mask & (1u16 << r)) != 0)
                .unwrap_or(0) as u8;
            let pattern = sec
                .rack_pattern(RackId::clamped(scene))
                .min(MAX_PATTERN_INDEX);
            let repeats = sec.bars.clamp(1, 99);
            let a = i32::from(scene) | (i32::from(pattern) << 8) | (i32::from(repeats) << 16);
            let fixed_bpm: f32 = sec
                .tempo_override_x100
                .map(|x| x as f32 / 100.0)
                .unwrap_or(0.0);
            let b = fixed_bpm.to_bits() as i32;
            raw.extend_from_slice(&a.to_le_bytes());
            raw.extend_from_slice(&b.to_le_bytes());
        } else {
            // Stock default empty section: scene=0, pattern=0, repeats=1 (0x0001_0000), fixedBpm=0.
            raw.extend_from_slice(&0x0001_0000i32.to_le_bytes());
            raw.extend_from_slice(&0i32.to_le_bytes());
        }
    }
    zlib_compress(&raw)
}

fn decode_stock_sections_zlib(
    blob: &[u8],
    declared_len: usize,
    remaining_inflate_budget: &mut usize,
    total_limit: usize,
) -> Result<Vec<ArrangerSection>, PrjError> {
    let inflated = inflate_stock_blob_with_budget(
        blob,
        STOCK_SECTIONS_BYTES.saturating_mul(4),
        remaining_inflate_budget,
        total_limit,
    )?;
    let count = declared_len
        .min(MAX_ARRANGER_SECTIONS)
        .min(inflated.len() / 8);
    let mut sections = Vec::with_capacity(count);
    for idx in 0..count {
        let off = idx * 8;
        let a = read_u32_le(&inflated, off);
        let b = read_u32_le(&inflated, off + 4);
        let scene = ((a & 0xFF) as usize).min(RACK_COUNT - 1);
        let pattern = (((a >> 8) & 0xFF) as u8).min(MAX_PATTERN_INDEX);
        let repeats = (((a >> 16) & 0xFF) as u8).clamp(1, 99);
        let fixed_bpm = f32::from_bits(b);
        let mut sec = ArrangerSection::new(format!("SEC {:02}", idx + 1));
        sec.rack_mask = 1u16 << scene;
        sec.set_rack_pattern(RackId::clamped(scene as u8), pattern);
        sec.bars = ArrangerSection::clamp_bars(repeats);
        sec.repeat_count = repeats;
        if fixed_bpm.is_finite() && fixed_bpm > 0.0 {
            let scaled = (fixed_bpm * 100.0).round();
            if scaled.is_finite() && scaled >= 0.0 {
                sec.tempo_override_x100 =
                    Some(ArrangerSection::clamp_tempo_override(scaled as u32));
            }
        }
        sections.push(sec);
    }
    Ok(sections)
}

// ===========================================================================
// Stock Pioneer Naming, URL & Parameter Mapping Helpers
// ===========================================================================

fn stock_fx_type_name(desc: FxDescriptorId) -> Option<&'static str> {
    match desc {
        FxDescriptorId::STOCK_FILTER | FxDescriptorId::STOCK_AUTO_FILTER => {
            Some("FxType_MultiModeFilter")
        }
        FxDescriptorId::STOCK_DELAY => Some("FxType_InsertDelay"),
        FxDescriptorId::STOCK_TAPE_DELAY => Some("FxType_Delay"),
        FxDescriptorId::STOCK_REVERB => Some("FxType_Reverb"),
        FxDescriptorId::STOCK_DRIVE => Some("FxType_Distortion"),
        FxDescriptorId::STOCK_BITCRUSHER => Some("FxType_LoFi"),
        FxDescriptorId::STOCK_CHORUS => Some("FxType_Chorus"),
        FxDescriptorId::STOCK_PHASER => Some("FxType_Phaser"),
        FxDescriptorId::STOCK_FLANGER => Some("FxType_Flanger"),
        FxDescriptorId::STOCK_LIMITER => Some("FxType_Compressor"),
        FxDescriptorId::STOCK_VINTAGE_PITCH => Some("FxType_VintagePitch"),
        FxDescriptorId::STOCK_STEREO_WIDTH | FxDescriptorId::STOCK_UTILITY => {
            Some("FxType_2BandEQ")
        }
        FxDescriptorId::STOCK_BEAT_REPEAT => Some("FxType_InsertDelay"),
        _ if desc.is_stock() => Some("FxType_MultiModeFilter"),
        _ => None,
    }
}

fn parse_stock_fx_type_name(raw: &str) -> Option<FxDescriptorId> {
    let trimmed = raw
        .trim()
        .strip_prefix("FxType_")
        .or_else(|| raw.trim().strip_prefix("EffectType_"))
        .unwrap_or(raw.trim());
    match trimmed.to_ascii_lowercase().as_str() {
        "" | "off" | "none" | "bypass" => None,
        "multimodefilter" | "filter" | "hpf" | "lpf" => Some(FxDescriptorId::STOCK_FILTER),
        "insertdelay" | "senddelay" => Some(FxDescriptorId::STOCK_DELAY),
        "delay" | "tapedelay" | "tapeecho" => Some(FxDescriptorId::STOCK_TAPE_DELAY),
        "reverb" => Some(FxDescriptorId::STOCK_REVERB),
        "distortion" | "overdrive" | "drive" => Some(FxDescriptorId::STOCK_DRIVE),
        "lofi" | "bitcrusher" => Some(FxDescriptorId::STOCK_BITCRUSHER),
        "chorus" => Some(FxDescriptorId::STOCK_CHORUS),
        "phaser" => Some(FxDescriptorId::STOCK_PHASER),
        "flanger" => Some(FxDescriptorId::STOCK_FLANGER),
        "compressor" | "limiter" => Some(FxDescriptorId::STOCK_LIMITER),
        "vintagepitch" => Some(FxDescriptorId::STOCK_VINTAGE_PITCH),
        "ducker" => Some(FxDescriptorId::STUDIO_DUCKER),
        "2bandeq" | "parametriceq2" | "eq" => Some(FxDescriptorId::STOCK_STEREO_WIDTH),
        _ => None,
    }
}

fn stock_output_route_name(route: OutputRoute) -> &'static str {
    match route {
        OutputRoute::Main | OutputRoute::Out12 | OutputRoute::Cue => "AssignTo12",
        OutputRoute::Out34 => "AssignTo34",
        OutputRoute::Out56 => "AssignTo56",
        OutputRoute::Out78 => "AssignTo78",
    }
}

fn parse_stock_output_route(raw: &str) -> Option<OutputRoute> {
    let clean = raw
        .trim()
        .strip_prefix("AssignTo")
        .or_else(|| raw.trim().strip_prefix("AssignableOutCh_"))
        .unwrap_or(raw.trim());
    match clean.to_ascii_lowercase().as_str() {
        "null" | "12" | "main" | "1-2" | "out12" => Some(OutputRoute::Main),
        "34" | "3-4" | "out34" => Some(OutputRoute::Out34),
        "56" | "5-6" | "out56" => Some(OutputRoute::Out56),
        "78" | "7-8" | "out78" => Some(OutputRoute::Out78),
        _ => OutputRoute::from_token(raw),
    }
}

fn stock_lfo_shape_name(shape: LfoShape) -> &'static str {
    match shape {
        LfoShape::Sine => "Sine",
        LfoShape::Triangle => "Triangle",
        LfoShape::SawUp => "SawUp",
        LfoShape::SawDown => "SawDown",
        LfoShape::Square => "Square",
        LfoShape::SampleAndHold | LfoShape::RandomSmooth | LfoShape::Exponential => "Random",
    }
}

fn parse_stock_lfo_shape(raw: &str) -> LfoShape {
    let clean = raw
        .trim()
        .strip_prefix("LfoType_")
        .or_else(|| raw.trim().strip_prefix("LfoShape_"))
        .unwrap_or(raw.trim());
    match clean.to_ascii_lowercase().as_str() {
        "sine" => LfoShape::Sine,
        "triangle" | "tri" => LfoShape::Triangle,
        "sawup" | "saw" => LfoShape::SawUp,
        "sawdown" => LfoShape::SawDown,
        "square" => LfoShape::Square,
        "random" | "sh" | "sampleandhold" => LfoShape::SampleAndHold,
        _ => LfoShape::Sine,
    }
}

fn stock_lfo_mode_name(mode: LfoMode) -> &'static str {
    match mode {
        LfoMode::Free => "Free",
        LfoMode::Trigger | LfoMode::Sync => "Trigger",
        LfoMode::OneShot => "OneShot",
    }
}

fn parse_stock_lfo_mode(raw: &str) -> LfoMode {
    let clean = raw
        .trim()
        .strip_prefix("LfoTriggerMode_")
        .unwrap_or(raw.trim());
    match clean.to_ascii_lowercase().as_str() {
        "free" => LfoMode::Free,
        "trigger" | "retrig" => LfoMode::Trigger,
        "oneshot" => LfoMode::OneShot,
        _ => LfoMode::Free,
    }
}

fn stock_lfo_dest_id(dest: LfoDest) -> i32 {
    match dest {
        LfoDest::None => 0,
        LfoDest::Pitch => 10,
        LfoDest::SampleStart => 20,
        LfoDest::Volume => 30,
        LfoDest::Pan => 31,
        LfoDest::SendA | LfoDest::SendB => 32,
        LfoDest::Cutoff => 100,
        LfoDest::Resonance => 101,
        LfoDest::Fx1Param1 => 102,
    }
}

fn parse_stock_lfo_dest_id(id: i64) -> LfoDest {
    match id {
        10 => LfoDest::Pitch,
        20 => LfoDest::SampleStart,
        30 => LfoDest::Volume,
        31 => LfoDest::Pan,
        32 => LfoDest::SendA,
        100 => LfoDest::Cutoff,
        101 => LfoDest::Resonance,
        102..=299 => LfoDest::Fx1Param1,
        _ => LfoDest::None,
    }
}

fn to_stock_audio_url(rel_path: &str) -> String {
    if rel_path.starts_with("$Int0/")
        || rel_path.starts_with("$Ext0/")
        || rel_path.starts_with("$/")
    {
        rel_path.to_owned()
    } else {
        format!("$Int0/%Smp/{rel_path}")
    }
}

/// Normalizes a stock Pioneer sample URL (`$Int0/%Smp/...`, `$Ext0/%Smp/...`, `$Int0/%Tmp/...`,
/// `$/tmp/...`, or bare relative path) into a validated safe relative path.
fn normalize_stock_audio_url(raw: &str) -> Result<Option<String>, PrjError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let stripped = trimmed
        .strip_prefix("$Int0/%Smp/")
        .or_else(|| trimmed.strip_prefix("$Ext0/%Smp/"))
        .or_else(|| trimmed.strip_prefix("$Int0/%Tmp/"))
        .or_else(|| trimmed.strip_prefix("$Ext0/%Tmp/"))
        .or_else(|| trimmed.strip_prefix("$/tmp/"))
        .or_else(|| trimmed.strip_prefix("$/Tmp/"))
        .or_else(|| trimmed.strip_prefix("$Int0/"))
        .or_else(|| trimmed.strip_prefix("$Ext0/"))
        .unwrap_or(trimmed);
    if stripped.is_empty() {
        return Ok(None);
    }
    if !is_safe_prj_rel_path(stripped) {
        return Err(PrjError::PathTraversal);
    }
    Ok(Some(stripped.to_owned()))
}

fn build_stock_fx_node(tag: &str, slot: &FxSlotState, is_insert: bool) -> ValueTreeNode {
    let mut fx = ValueTreeNode::new(tag);
    let fx_type = slot
        .descriptor
        .and_then(stock_fx_type_name)
        .unwrap_or("Off");
    fx.set_prop("effectType", VtVar::String(fx_type.to_owned()));
    let pairs: Vec<VtVar> = slot
        .params
        .iter()
        .map(|&v| {
            VtVar::Array(vec![
                VtVar::String("None".to_owned()),
                VtVar::Double(f64::from(finite_clamp(v, 0.0, 1.0, DEFAULT_FX_PARAM))),
            ])
        })
        .collect();
    fx.set_prop("params", VtVar::Array(pairs));
    fx.set_prop("bSync", VtVar::Bool(slot.tempo_sync));
    fx.set_prop(
        "bBypass",
        VtVar::Bool(if is_insert { slot.bypassed } else { false }),
    );
    fx.set_prop("bType1", VtVar::String("FilterTypeOff".to_owned()));
    fx.set_prop("bType2", VtVar::String("FilterTypeOff".to_owned()));
    fx
}

fn parse_stock_fx_node(node: &ValueTreeNode) -> Option<FxSlotState> {
    let desc = node
        .prop("effectType")
        .and_then(VtVar::as_str)
        .and_then(parse_stock_fx_type_name)?;
    let bypassed = node
        .prop("bBypass")
        .or_else(|| node.prop("bypass"))
        .and_then(VtVar::as_bool)
        .unwrap_or(false);
    let tempo_sync = node
        .prop("bSync")
        .or_else(|| node.prop("sync"))
        .and_then(VtVar::as_bool)
        .unwrap_or(false);
    let mut params = [DEFAULT_FX_PARAM; FX_PARAM_COUNT];
    if let Some(arr) = node.prop("params").and_then(VtVar::as_array) {
        for (dst, item) in params.iter_mut().zip(arr.iter()) {
            let maybe_val = if let Some(pair) = item.as_array() {
                pair.get(1).and_then(VtVar::as_f64)
            } else {
                item.as_f64()
            };
            if let Some(v) = maybe_val {
                *dst = finite_clamp(v as f32, 0.0, 1.0, DEFAULT_FX_PARAM);
            }
        }
    }
    Some(FxSlotState {
        descriptor: Some(desc),
        bypassed,
        params,
        tempo_sync,
        tape_mode: desc == FxDescriptorId::STOCK_TAPE_DELAY,
    })
}

fn decode_stock_volume_var(var: &VtVar) -> f32 {
    match var {
        VtVar::Int(v) => bus_vol_u8_to_linear((*v).clamp(0, 127) as u8),
        VtVar::Int64(v) => bus_vol_u8_to_linear((*v).clamp(0, 127) as u8),
        VtVar::Double(d) if d.is_finite() => {
            if *d <= 2.0 {
                finite_clamp(*d as f32, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME)
            } else {
                bus_vol_u8_to_linear(d.round().clamp(0.0, 127.0) as u8)
            }
        }
        _ => DEFAULT_VOLUME,
    }
}

fn decode_stock_pan_var(var: &VtVar) -> f32 {
    match var {
        VtVar::Int(v) => finite_clamp(
            (*v).clamp(-64, 64) as f32 / 64.0,
            MIN_PAN,
            MAX_PAN,
            DEFAULT_PAN,
        ),
        VtVar::Int64(v) => finite_clamp(
            (*v).clamp(-64, 64) as f32 / 64.0,
            MIN_PAN,
            MAX_PAN,
            DEFAULT_PAN,
        ),
        VtVar::Double(d) if d.is_finite() => {
            if (-1.0..=1.0).contains(d) {
                finite_clamp(*d as f32, MIN_PAN, MAX_PAN, DEFAULT_PAN)
            } else {
                finite_clamp(
                    (d.clamp(-64.0, 64.0) / 64.0) as f32,
                    MIN_PAN,
                    MAX_PAN,
                    DEFAULT_PAN,
                )
            }
        }
        _ => DEFAULT_PAN,
    }
}

// ===========================================================================
// Real Stock Pioneer Binary ValueTree Builder & Decoder
// ===========================================================================

fn model_to_value_tree(model: &AppModel) -> ValueTreeNode {
    model_to_value_tree_with_options(model, None, None)
}

fn model_to_value_tree_with_options(
    model: &AppModel,
    scene_only: Option<usize>,
    url_rewrite: Option<&BTreeMap<String, String>>,
) -> ValueTreeNode {
    let buses = model.global_buses();
    let p6 = model.prophet6();
    let bpm = f64::from(model.bpm_x100()) / 100.0;

    let mut root = ValueTreeNode::new("ProjectData");
    root.set_prop("versionNo", VtVar::Int(3));
    root.set_prop("minorVersionNo", VtVar::Int(1));
    root.set_prop("projectBpm", VtVar::Double(bpm));
    root.set_prop("swingRate", VtVar::Int(i32::from(model.swing_pct())));
    root.set_prop(
        "masterVolume",
        VtVar::Int(i32::from(linear_to_bus_vol_u8(buses.master_volume))),
    );
    root.set_prop("headphoneVolume", VtVar::Int(100));
    root.set_prop(
        "sendTrackVolume",
        VtVar::Int(i32::from(linear_to_bus_vol_u8(buses.send_a_return))),
    );
    let afs_active = !p6.bypassed && p6.owner != Prophet6Owner::None;
    root.set_prop("bDaveSmithFilter", VtVar::Bool(afs_active));
    let route_mode = match p6.owner {
        Prophet6Owner::None => "Off",
        Prophet6Owner::Master => "Master",
        Prophet6Owner::Rack(_) | Prophet6Owner::Track(_, _) => "Post",
    };
    root.set_prop("daveSmithRouteMode", VtVar::String(route_mode.to_owned()));
    root.set_prop(
        "bPlayArrangement",
        VtVar::Bool(model.arranger().playing_song),
    );
    root.set_prop(
        "sceneIndex",
        VtVar::Int(i32::from(model.focus().focused_rack.get())),
    );
    root.set_prop(
        "trackIndex",
        VtVar::Int(i32::from(model.focus().selected_track.get())),
    );
    root.set_prop(
        "patternIndex",
        VtVar::Int(i32::from(
            model
                .rack(model.focus().focused_rack)
                .active_pattern
                .min(MAX_PATTERN_INDEX),
        )),
    );
    root.set_prop(
        "projectFilePath",
        VtVar::String(format!("$Int0/%Prj/{}.prj", model.project_name())),
    );

    let scene_indices: Vec<usize> = match scene_only {
        Some(idx) if idx < RACK_COUNT => vec![idx],
        _ => (0..RACK_COUNT).collect(),
    };

    for (out_scene_idx, r_idx) in scene_indices.into_iter().enumerate() {
        let rack = &model.racks()[r_idx];
        let mut scene_node = ValueTreeNode::new(format!("SceneData{out_scene_idx}"));
        scene_node.set_prop("name", VtVar::String(rack.name.clone()));
        scene_node.set_prop("colourIndex", VtVar::Int((r_idx % 16) as i32));
        scene_node.set_prop("bpm", VtVar::Double(bpm));
        scene_node.set_prop(
            "patternIndex",
            VtVar::Int(i32::from(rack.active_pattern.min(MAX_PATTERN_INDEX))),
        );

        let mut routing_node = ValueTreeNode::new("RoutingData");

        for (t_idx, trk) in rack.tracks.iter().enumerate() {
            let mut trk_node = ValueTreeNode::new(format!("TrackData{t_idx}"));
            trk_node.set_prop("name", VtVar::String(trk.name.clone()));
            trk_node.set_prop(
                "trackMode",
                VtVar::String(
                    if trk.midi_track.is_midi_track {
                        "Midi"
                    } else {
                        "Sample"
                    }
                    .to_owned(),
                ),
            );
            trk_node.set_prop("triggerMode", VtVar::String("OneShot".to_owned()));
            trk_node.set_prop(
                "chokeGroup",
                VtVar::Int(i32::from(trk.choke_group.min(MAX_CHOKE_GROUP))),
            );
            trk_node.set_prop(
                "volume",
                VtVar::Int(i32::from(linear_to_bus_vol_u8(trk.volume))),
            );
            let pan_i32 = (finite_clamp(trk.pan, MIN_PAN, MAX_PAN, DEFAULT_PAN) * 64.0)
                .round()
                .clamp(-64.0, 64.0) as i32;
            trk_node.set_prop("pan", VtVar::Int(pan_i32));
            trk_node.set_prop("muteSetting", VtVar::Bool(trk.mute));
            trk_node.set_prop("soloSetting", VtVar::Bool(trk.solo));
            trk_node.set_prop("colourIndex", VtVar::Int((t_idx % 16) as i32));
            trk_node.set_prop(
                "assignableOutCh",
                VtVar::String(stock_output_route_name(trk.output_route).to_owned()),
            );

            // Track routing child under SceneData.RoutingData
            let mut tr_route = ValueTreeNode::new(format!("TrackRoutingData{t_idx}"));
            tr_route.set_prop(
                "assignableOutCh",
                VtVar::String(stock_output_route_name(trk.output_route).to_owned()),
            );
            routing_node.add_child(tr_route);

            // PlaybackData
            let mut pb = ValueTreeNode::new("PlaybackData");
            let audio_url = match trk.sample_id.as_deref() {
                Some(rel) if is_safe_prj_rel_path(rel) => {
                    if let Some(rewritten) = url_rewrite.and_then(|m| m.get(rel)) {
                        rewritten.clone()
                    } else {
                        to_stock_audio_url(rel)
                    }
                }
                _ => String::new(),
            };
            pb.set_prop("audioSourceUrl", VtVar::String(audio_url));
            pb.set_prop("startSample", VtVar::Int64(0));
            pb.set_prop("loopStartSample", VtVar::Int64(trk.loop_start as i64));
            pb.set_prop("lengthSample", VtVar::Int64(trk.loop_end as i64));
            pb.set_prop("bLoop", VtVar::Bool(trk.loop_end > trk.loop_start));
            pb.set_prop("bReverse", VtVar::Bool(trk.reverse));
            pb.set_prop("pitchCent", VtVar::Int(0));
            pb.set_prop(
                "stretchMode",
                VtVar::String(
                    match trk.stretch_mode {
                        StretchMode::Off => "Off",
                        StretchMode::Wsola => "MT",
                        StretchMode::Pvoc => "RS",
                        StretchMode::MasterTempo => "MT",
                    }
                    .to_owned(),
                ),
            );
            pb.set_prop("bBypass", VtVar::Bool(false));
            trk_node.add_child(pb);

            // AmpEnvelopeData
            let mut env = ValueTreeNode::new("AmpEnvelopeData");
            env.set_prop(
                "attackNorm",
                VtVar::Double(f64::from(finite_clamp(
                    trk.adsr.attack_ms / 5_000.0,
                    0.0,
                    1.0,
                    0.0,
                ))),
            );
            env.set_prop(
                "holdNorm",
                VtVar::Double(f64::from(finite_clamp(
                    trk.adsr.hold_ms / 5_000.0,
                    0.0,
                    1.0,
                    0.0,
                ))),
            );
            env.set_prop(
                "releaseNorm",
                VtVar::Double(f64::from(finite_clamp(
                    trk.adsr.release_ms / 5_000.0,
                    0.0,
                    1.0,
                    0.02,
                ))),
            );
            env.set_prop(
                "volumeIndex",
                VtVar::Int(i32::from(linear_to_bus_vol_u8(trk.volume))),
            );
            env.set_prop("bSync", VtVar::Bool(false));
            env.set_prop("bVelocityEffective", VtVar::Bool(true));
            env.set_prop("bRetriggerMode", VtVar::Bool(false));
            env.set_prop("attackCurveType", VtVar::String("Linear".to_owned()));
            env.set_prop("releaseCurveType", VtVar::String("Linear".to_owned()));
            env.set_prop("bBypass", VtVar::Bool(false));
            trk_node.add_child(env);

            // SequencerData
            let mut seq_data = ValueTreeNode::new("SequencerData");
            seq_data.set_prop("retriggerCount", VtVar::Int(1));
            seq_data.set_prop("retriggerSpeed", VtVar::Int(0));
            seq_data.set_prop("offset", VtVar::Int(0));
            seq_data.set_prop("stepShiftArea", VtVar::Int(0));
            seq_data.set_prop("transpose", VtVar::Int(0));
            trk_node.add_child(seq_data);

            // SliceData
            let mut slice_node = ValueTreeNode::new("SliceData");
            slice_node.set_prop(
                "grids",
                VtVar::Array(
                    trk.slice_markers
                        .iter()
                        .map(|&m| VtVar::Int64(m as i64))
                        .collect(),
                ),
            );
            slice_node.set_prop("nGrids", VtVar::Int(trk.slice_markers.len() as i32));
            slice_node.set_prop("windowOffset", VtVar::Int(0));
            trk_node.add_child(slice_node);

            // InsertFx0 & InsertFx1
            trk_node.add_child(build_stock_fx_node("InsertFx0", &trk.fx_slots[0], true));
            trk_node.add_child(build_stock_fx_node("InsertFx1", &trk.fx_slots[1], true));

            // SendData
            let mut send_node = ValueTreeNode::new("SendData");
            let (send_ch, send_amt) = if trk.send_b > trk.send_a {
                (1i32, trk.send_b)
            } else {
                (0i32, trk.send_a)
            };
            send_node.set_prop("sendChannel", VtVar::Int(send_ch));
            send_node.set_prop(
                "sendAmount",
                VtVar::Int(
                    (finite_clamp(send_amt, MIN_SEND, MAX_SEND, DEFAULT_SEND) * 127.0)
                        .round()
                        .clamp(0.0, 127.0) as i32,
                ),
            );
            trk_node.add_child(send_node);

            // LfoData
            let mut lfo_node = ValueTreeNode::new("LfoData");
            lfo_node.set_prop(
                "speed",
                VtVar::Double(f64::from(finite_clamp(
                    trk.lfo.rate_hz / 20.0,
                    0.0,
                    1.0,
                    0.165,
                ))),
            );
            lfo_node.set_prop(
                "depth",
                VtVar::Int(
                    (finite_clamp(trk.lfo.depth, 0.0, 1.0, 0.0) * 127.0)
                        .round()
                        .clamp(0.0, 127.0) as i32,
                ),
            );
            lfo_node.set_prop(
                "phaseOffset",
                VtVar::Int((f64::from(trk.lfo.phase_deg) / 360.0 * 127.0).round() as i32),
            );
            lfo_node.set_prop("destination", VtVar::Int(stock_lfo_dest_id(trk.lfo.dest)));
            lfo_node.set_prop(
                "type",
                VtVar::String(stock_lfo_shape_name(trk.lfo.shape).to_owned()),
            );
            lfo_node.set_prop(
                "triggerMode",
                VtVar::String(stock_lfo_mode_name(trk.lfo.mode).to_owned()),
            );
            lfo_node.set_prop("triggerOn", VtVar::String("Step".to_owned()));
            lfo_node.set_prop("sync", VtVar::Bool(trk.lfo.sync));
            lfo_node.set_prop("randStartNum", VtVar::Int(0));
            lfo_node.set_prop("bypass", VtVar::Bool(trk.lfo.dest == LfoDest::None));
            trk_node.add_child(lfo_node);

            // MidiTrackData
            let mut midi_trk = ValueTreeNode::new("MidiTrackData");
            let mut midi_note = ValueTreeNode::new("MidiNoteData");
            midi_note.set_prop("note", VtVar::Int(60));
            midi_note.set_prop("velocity", VtVar::Int(100));
            midi_trk.add_child(midi_note);
            let mut midi_other = ValueTreeNode::new("MidiOtherData");
            midi_other.set_prop(
                "bankselmsb",
                VtVar::Int(trk.midi_track.bank_msb.map_or(-1, i32::from)),
            );
            midi_other.set_prop(
                "banksellsb",
                VtVar::Int(trk.midi_track.bank_lsb.map_or(-1, i32::from)),
            );
            midi_other.set_prop(
                "programchange",
                VtVar::Int(trk.midi_track.program_change.map_or(-1, i32::from)),
            );
            midi_trk.add_child(midi_other);
            let mut midi_mode = ValueTreeNode::new("MidiModeData");
            midi_mode.set_prop(
                "channelNo",
                VtVar::Int(i32::from(trk.midi_track.midi_channel)),
            );
            midi_trk.add_child(midi_mode);
            trk_node.add_child(midi_trk);

            // ScaleSetting
            let mut scale_node = ValueTreeNode::new("ScaleSetting");
            scale_node.set_prop("scaleType", VtVar::String("Chromatic".to_owned()));
            scale_node.set_prop("keyShift", VtVar::Int(0));
            scale_node.set_prop("windowOffset", VtVar::Int(0));
            trk_node.add_child(scale_node);

            scene_node.add_child(trk_node);
        }

        // PatternData0..15 under SceneData{out_scene_idx} (real stock hierarchy!)
        for pat_idx in 0..PATTERN_COUNT {
            let has_data = rack.tracks.iter().any(|trk| {
                trk.pattern(pat_idx as u8)
                    .is_some_and(|p| !p.is_default_empty())
            });
            if pat_idx != 0 && pat_idx != usize::from(rack.active_pattern) && !has_data {
                continue;
            }
            let mut pat_len = map_stock_pattern_length(rack.tracks[0].pattern_length);
            let mut records = vec![StockStepRecord::empty(); STOCK_TRACK_COUNT * STOCK_STEP_COUNT];
            for (t_idx, trk) in rack.tracks.iter().enumerate() {
                if let Some(pat) = trk.pattern(pat_idx as u8) {
                    if !pat.is_default_empty() {
                        pat_len = map_stock_pattern_length(pat.length);
                    }
                    for (s_idx, st) in pat.steps.iter().enumerate() {
                        if st.is_default_empty() {
                            continue;
                        }
                        let rec = &mut records[t_idx * STOCK_STEP_COUNT + s_idx];
                        if st.active {
                            rec.trigger = t_idx as i32;
                            rec.value2 = s_idx as i32;
                            rec.type_flags = match st.kind {
                                StepKind::Accent => 11,
                                _ => 15,
                            };
                            rec.slots[4] = StockLockWord::with_value(4, i32::from(st.velocity));
                        } else if st.p_locks.iter().any(Option::is_some) {
                            rec.trigger = STOCK_EMPTY_TRACK;
                            rec.value2 = STOCK_EMPTY_STEP;
                            rec.type_flags = 8;
                        }
                        if st.pitch != 0 {
                            rec.slots[0] = StockLockWord::with_value(0, i32::from(st.pitch) * 100);
                        }
                        if st.micro_offset != 0 {
                            rec.slots[10] =
                                StockLockWord::with_value(10, i32::from(st.micro_offset) * 2);
                        }
                        if st.ratchet > 1 {
                            rec.slots[11] = StockLockWord::with_value(11, i32::from(st.ratchet));
                        }
                        for (pi, opt) in st.p_locks.iter().enumerate() {
                            if let Some(v) = *opt {
                                let clamped = finite_clamp(v, 0.0, 1.0, DEFAULT_FX_PARAM);
                                let v22 = (f64::from(clamped) * STOCK_VALUE_FULL).round() as i32;
                                let slot = STOCK_FX_FIRST_SLOT + pi;
                                rec.slots[slot] = StockLockWord::with_value(slot, v22);
                            }
                        }
                    }
                }
            }

            let mut pat_node = ValueTreeNode::new(format!("PatternData{pat_idx}"));
            pat_node.set_prop("Length", VtVar::Int(i32::from(pat_len)));
            pat_node.set_prop(
                "TrackMutes",
                VtVar::Array(rack.tracks.iter().map(|t| VtVar::Bool(t.mute)).collect()),
            );
            pat_node.set_prop(
                "TrackSolos",
                VtVar::Array(rack.tracks.iter().map(|t| VtVar::Bool(t.solo)).collect()),
            );
            pat_node.set_prop("Steps", VtVar::Binary(encode_stock_steps_zlib(&records)));
            scene_node.add_child(pat_node);
        }

        scene_node.add_child(build_stock_fx_node("SendFx", &buses.send_a_fx[0], false));
        scene_node.add_child(build_stock_fx_node("MasterFx", &buses.master_fx[0], false));
        scene_node.add_child(routing_node);
        root.add_child(scene_node);
    }

    // ArrangementData (999 x 8 B inner zlib Sections)
    let mut arr_node = ValueTreeNode::new("ArrangementData");
    arr_node.set_prop(
        "length",
        VtVar::Int(model.arranger().sections.len().min(STOCK_SECTION_COUNT) as i32),
    );
    arr_node.set_prop(
        "Sections",
        VtVar::Binary(encode_stock_sections_zlib(model.arranger())),
    );
    root.add_child(arr_node);

    // RibbonData (Touch Strip)
    let mut ribbon_node = ValueTreeNode::new("RibbonData");
    let mut pitch_setting = ValueTreeNode::new("PitchSetting");
    pitch_setting.set_prop("range", VtVar::Int(12));
    ribbon_node.add_child(pitch_setting);
    let mut user0 = ValueTreeNode::new("UserSetting0");
    user0.set_prop("name", VtVar::String("User1".to_owned()));
    for item_idx in 0..8 {
        let mut item = ValueTreeNode::new(format!("Item{item_idx}"));
        item.set_prop("destination", VtVar::Int(0));
        item.set_prop("range", VtVar::Int(127));
        user0.add_child(item);
    }
    ribbon_node.add_child(user0);
    root.add_child(ribbon_node);

    // MidiSettingData
    let mut midi_root = ValueTreeNode::new("MidiSettingData");
    let mut midi_in = ValueTreeNode::new("Input");
    midi_in.set_prop("bUseClock", VtVar::Bool(model.midi().clock_rx));
    midi_in.set_prop("bUseStartStop", VtVar::Bool(model.midi().clock_rx));
    midi_in.set_prop(
        "bUseNoteCC",
        VtVar::Bool(model.midi().din_in || model.midi().usb_b_in),
    );
    midi_in.set_prop("bUseSongPosition", VtVar::Bool(false));
    midi_root.add_child(midi_in);
    let mut midi_out = ValueTreeNode::new("Output");
    midi_out.set_prop("bUseClock", VtVar::Bool(model.midi().clock_tx));
    midi_out.set_prop("bUseStartStop", VtVar::Bool(model.midi().clock_tx));
    midi_out.set_prop(
        "bUseNoteCC",
        VtVar::Bool(model.midi().din_out || model.midi().usb_b_out),
    );
    midi_out.set_prop("bUseSongPosition", VtVar::Bool(false));
    midi_root.add_child(midi_out);
    root.add_child(midi_root);

    root
}

fn value_tree_to_model(
    root: &ValueTreeNode,
    remaining_inflate_budget: &mut usize,
    total_limit: usize,
) -> Result<AppModel, PrjError> {
    if !matches!(
        root.tag.as_str(),
        "ProjectData" | "PROJECT" | "Project" | "SP16Project"
    ) {
        return Err(PrjError::InvalidHeader);
    }

    let version_raw = root.prop("versionNo").and_then(VtVar::as_i64).unwrap_or(3);
    let version_no = i32::try_from(version_raw).map_err(|_| PrjError::InvalidHeader)?;
    if !(1..=4).contains(&version_no) {
        return Err(PrjError::InvalidHeader);
    }

    let mut project_name = DEFAULT_PROJECT_NAME.to_owned();
    if let Some(name) = root.prop("name").and_then(VtVar::as_str) {
        if !name.is_empty() && name.len() <= 128 && !name.contains('\0') {
            project_name = name.to_owned();
        }
    } else if let Some(path_str) = root.prop("projectFilePath").and_then(VtVar::as_str) {
        let base = path_str
            .rsplit('/')
            .next()
            .unwrap_or(path_str)
            .strip_suffix(".prj")
            .unwrap_or_else(|| path_str.rsplit('/').next().unwrap_or(path_str));
        if !base.is_empty() && base.len() <= 128 && !base.contains('\0') {
            project_name = base.to_owned();
        }
    }

    let mut bpm_x100 = DEFAULT_BPM_X100;
    if let Some(tempo) = root
        .prop("projectBpm")
        .or_else(|| root.prop("tempo"))
        .and_then(VtVar::as_f64)
    {
        if tempo.is_finite() && tempo > 0.0 {
            let scaled = (tempo * 100.0).round();
            if scaled.is_finite() && scaled >= 0.0 {
                bpm_x100 =
                    (scaled as u32).clamp(u32::from(MIN_BPM_X100), u32::from(MAX_BPM_X100)) as u16;
            }
        }
    } else if let Some(raw) = root.prop("bpmX100").and_then(VtVar::as_i64) {
        bpm_x100 = (raw.clamp(i64::from(MIN_BPM_X100), i64::from(MAX_BPM_X100))) as u16;
    }

    let swing_pct = root
        .prop("swingRate")
        .or_else(|| root.prop("swing"))
        .and_then(VtVar::as_i64)
        .map(|s| s.clamp(0, i64::from(MAX_SWING_PCT)) as u8)
        .unwrap_or(DEFAULT_SWING_PCT);

    let focused_rack = root
        .prop("sceneIndex")
        .and_then(VtVar::as_i64)
        .map(|i| RackId::clamped(i.clamp(0, (RACK_COUNT - 1) as i64) as u8))
        .unwrap_or(RackId::ZERO);

    let selected_track = root
        .prop("trackIndex")
        .and_then(VtVar::as_i64)
        .map(|i| TrackId::clamped(i.clamp(0, (TRACK_COUNT - 1) as i64) as u8))
        .unwrap_or(TrackId::ZERO);

    let master_volume = root
        .prop("masterVolume")
        .map(decode_stock_volume_var)
        .unwrap_or(DEFAULT_VOLUME);

    let send_a_vol = root
        .prop("sendTrackVolume")
        .and_then(VtVar::as_i64)
        .map(|v| v.clamp(0, 127) as u8);

    let afs_enabled = root.prop("bDaveSmithFilter").and_then(VtVar::as_bool);
    let afs_owner = root
        .prop("daveSmithRouteMode")
        .and_then(VtVar::as_str)
        .map(|raw| {
            let clean = raw
                .trim()
                .strip_prefix("DaveSmithRouteMode_")
                .unwrap_or(raw.trim());
            match clean.to_ascii_lowercase().as_str() {
                "off" | "none" => Prophet6Owner::None,
                "master" => Prophet6Owner::Master,
                _ => Prophet6Owner::Rack(focused_rack),
            }
        });

    let mut racks: Vec<RackModel> = (0..RACK_COUNT).map(RackModel::new).collect();
    let mut arranger_opt: Option<ArrangerState> = None;
    let mut send_fx0: Option<FxSlotState> = None;
    let mut master_fx0: Option<FxSlotState> = None;
    let mut midi_clock_rx: Option<bool> = None;
    let mut midi_clock_tx: Option<bool> = None;

    for (child_pos, child_node) in root.children.iter().enumerate() {
        if child_node.tag == "ArrangementData" {
            let declared_len = child_node
                .prop("length")
                .and_then(VtVar::as_i64)
                .map(|v| v.clamp(0, STOCK_SECTION_COUNT as i64) as usize)
                .unwrap_or(0);
            if let Some(blob) = child_node.prop("Sections").and_then(VtVar::as_binary) {
                let sections = decode_stock_sections_zlib(
                    blob,
                    declared_len,
                    remaining_inflate_budget,
                    total_limit,
                )?;
                let mut arr = ArrangerState::new();
                arr.sections = sections;
                arr.playing_song = root
                    .prop("bPlayArrangement")
                    .and_then(VtVar::as_bool)
                    .unwrap_or(false);
                arranger_opt = Some(arr);
            }
            continue;
        }
        if child_node.tag == "MidiSettingData" {
            if let Some(inp) = child_node.child("Input") {
                if let Some(clk) = inp.prop("bUseClock").and_then(VtVar::as_bool) {
                    midi_clock_rx = Some(clk);
                }
            }
            if let Some(outp) = child_node.child("Output") {
                if let Some(clk) = outp.prop("bUseClock").and_then(VtVar::as_bool) {
                    midi_clock_tx = Some(clk);
                }
            }
            continue;
        }

        let scene_idx = if let Some(rest) = child_node.tag.strip_prefix("SceneData") {
            if rest.is_empty() {
                child_node
                    .prop("index")
                    .and_then(VtVar::as_i64)
                    .and_then(|v| usize::try_from(v).ok())
                    .unwrap_or(child_pos)
            } else {
                rest.parse::<usize>().unwrap_or(RACK_COUNT)
            }
        } else if child_node.tag == "Scene" {
            child_node
                .prop("index")
                .and_then(VtVar::as_i64)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(child_pos)
        } else {
            continue;
        };
        if scene_idx >= RACK_COUNT {
            continue;
        }
        let rack = &mut racks[scene_idx];
        if let Some(name) = child_node.prop("name").and_then(VtVar::as_str) {
            if !name.is_empty() && name.len() <= 64 && !name.contains('\0') {
                rack.name = name.to_owned();
            }
        }
        if let Some(vol) = child_node.prop("volume").and_then(VtVar::as_f64) {
            rack.volume = finite_clamp(vol as f32, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
        }
        if let Some(m) = child_node.prop("mute").and_then(VtVar::as_bool) {
            rack.mute = m;
        }
        if let Some(s) = child_node.prop("solo").and_then(VtVar::as_bool) {
            rack.solo = s;
        }
        if let Some(pat) = child_node.prop("patternIndex").and_then(VtVar::as_i64) {
            rack.active_pattern = pat.clamp(0, i64::from(MAX_PATTERN_INDEX)) as u8;
        }

        // First pass: decode TrackData0..15, RoutingData, SendFx, MasterFx
        for (t_pos, sub) in child_node.children.iter().enumerate() {
            if sub.tag == "SendFx" {
                if scene_idx == focused_rack.index() || send_fx0.is_none() {
                    if let Some(slot) = parse_stock_fx_node(sub) {
                        send_fx0 = Some(slot);
                    }
                }
                continue;
            }
            if sub.tag == "MasterFx" {
                if scene_idx == focused_rack.index() || master_fx0.is_none() {
                    if let Some(slot) = parse_stock_fx_node(sub) {
                        master_fx0 = Some(slot);
                    }
                }
                continue;
            }
            if sub.tag == "RoutingData" {
                for tr in &sub.children {
                    if let Some(rest) = tr.tag.strip_prefix("TrackRoutingData") {
                        if let Ok(t_idx) = rest.parse::<usize>() {
                            if t_idx < TRACK_COUNT {
                                if let Some(tok) =
                                    tr.prop("assignableOutCh").and_then(VtVar::as_str)
                                {
                                    if let Some(route) = parse_stock_output_route(tok) {
                                        rack.tracks[t_idx].output_route = route;
                                    }
                                }
                            }
                        }
                    }
                }
                continue;
            }
            let track_idx = if let Some(rest) = sub.tag.strip_prefix("TrackData") {
                if rest.is_empty() {
                    sub.prop("index")
                        .and_then(VtVar::as_i64)
                        .and_then(|v| usize::try_from(v).ok())
                        .unwrap_or(t_pos)
                } else {
                    rest.parse::<usize>().unwrap_or(TRACK_COUNT)
                }
            } else if sub.tag == "Track" {
                sub.prop("index")
                    .and_then(VtVar::as_i64)
                    .and_then(|v| usize::try_from(v).ok())
                    .unwrap_or(t_pos)
            } else {
                continue;
            };
            if track_idx >= TRACK_COUNT {
                continue;
            }
            parse_vt_track_node(sub, &mut rack.tracks[track_idx], rack.active_pattern)?;
        }

        // Second pass: decode real stock SceneData -> PatternData0..15 with binary `Steps` matrix!
        for sub in &child_node.children {
            let Some(rest) = sub.tag.strip_prefix("PatternData") else {
                continue;
            };
            let pat_idx = if rest.is_empty() {
                sub.prop("index").and_then(VtVar::as_i64).unwrap_or(-1)
            } else {
                rest.parse::<i64>().unwrap_or(-1)
            };
            if !(0..(PATTERN_COUNT as i64)).contains(&pat_idx) {
                continue;
            }
            parse_stock_scene_pattern_node(
                sub,
                pat_idx as u8,
                rack,
                version_no,
                remaining_inflate_budget,
                total_limit,
            )?;
        }
    }

    let mut model = AppModel::new();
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
    model.apply_imported_prj_extras(
        arranger_opt,
        afs_enabled,
        afs_owner,
        send_fx0,
        master_fx0,
        send_a_vol,
        midi_clock_rx,
        midi_clock_tx,
    );
    model.knobs[SWING_KNOB_COL].value = swing_pct as i32;
    Ok(model)
}

fn parse_stock_scene_pattern_node(
    node: &ValueTreeNode,
    pat_idx: u8,
    rack: &mut RackModel,
    version_no: i32,
    remaining_inflate_budget: &mut usize,
    total_limit: usize,
) -> Result<(), PrjError> {
    let length_prop = node
        .prop("Length")
        .or_else(|| node.prop("length"))
        .and_then(VtVar::as_i64);
    let pat_len = length_prop
        .map(|l| l.clamp(i64::from(MIN_PATTERN_LENGTH), i64::from(MAX_PATTERN_LENGTH)) as u8)
        .unwrap_or(16);
    let swing_prop = node
        .prop("swing")
        .or_else(|| node.prop("Swing"))
        .and_then(VtVar::as_i64);
    let pat_swing = swing_prop.map(|sw| sw.clamp(0, i64::from(MAX_SWING_PCT)) as u8);
    let has_metadata = length_prop.is_some() || swing_prop.is_some();

    if pat_idx == rack.active_pattern {
        if let Some(mutes) = node.prop("TrackMutes").and_then(VtVar::as_array) {
            for (trk, flag) in rack.tracks.iter_mut().zip(mutes.iter()) {
                if let Some(b) = flag.as_bool() {
                    trk.mute = b;
                }
            }
        }
        if let Some(solos) = node.prop("TrackSolos").and_then(VtVar::as_array) {
            for (trk, flag) in rack.tracks.iter_mut().zip(solos.iter()) {
                if let Some(b) = flag.as_bool() {
                    trk.solo = b;
                }
            }
        }
    }

    let steps_blob = node.prop("Steps").and_then(VtVar::as_binary);
    let Some(steps_blob) = steps_blob else {
        if has_metadata {
            for trk in rack.tracks.iter_mut() {
                let mut pat = TrackPatternData::new();
                pat.length = pat_len;
                pat.swing_pct = pat_swing;
                if pat_idx == rack.active_pattern {
                    trk.pattern_length = pat_len;
                }
                *trk.pattern_mut(pat_idx) = pat;
            }
        }
        return Ok(());
    };
    let records = decode_stock_steps_zlib(
        steps_blob,
        version_no,
        remaining_inflate_budget,
        total_limit,
    )?;

    for (t_idx, trk) in rack.tracks.iter_mut().enumerate() {
        let mut pat = TrackPatternData::new();
        pat.length = pat_len;
        pat.swing_pct = pat_swing;
        let mut any_step = false;

        for s_idx in 0..STOCK_STEP_COUNT {
            let rec = &records[t_idx * STOCK_STEP_COUNT + s_idx];
            if !rec.programmed() && !rec.has_locks() {
                continue;
            }
            let mut st = StepData::empty();
            if rec.programmed() {
                match rec.type_flags {
                    15 => {
                        st.active = true;
                        st.kind = StepKind::Trigger;
                    }
                    11 => {
                        st.active = true;
                        st.kind = StepKind::Accent;
                    }
                    8 => {
                        st.active = false;
                        st.kind = StepKind::Off;
                    }
                    _ => {
                        st.active = true;
                        st.kind = StepKind::Trigger;
                    }
                }
                any_step = true;
            } else if rec.type_flags == 8 && rec.has_locks() {
                st.active = false;
                st.kind = StepKind::Off;
                any_step = true;
            }

            if rec.has_locks() {
                // Slot 0: Pitch in cents
                if !rec.slots[0].empty {
                    let semi = (f64::from(rec.slots[0].value22) / 100.0)
                        .round()
                        .clamp(-24.0, 24.0) as i8;
                    st.pitch = semi;
                    any_step = true;
                }
                // Slot 4: Velocity (1..=127)
                if !rec.slots[4].empty {
                    st.velocity = rec.slots[4].value22.clamp(1, 127) as u8;
                    any_step = true;
                }
                // Slot 10: Micro-timing offset (1/48th step -> 1/24th step)
                if !rec.slots[10].empty {
                    st.micro_offset = (rec.slots[10].value22 / 2).clamp(-24, 24) as i8;
                    any_step = true;
                }
                // Slot 11: Retrigger count -> ratchet
                if !rec.slots[11].empty {
                    st.ratchet = rec.slots[11].value22.clamp(1, 8) as u8;
                    any_step = true;
                }
                // Slots 23..=28: InsertFx0 (FX1) P1..P6 (exact 0.0..=1.0 lock values)
                for pi in 0..FX_PARAM_COUNT {
                    let w = rec.slots[STOCK_FX_FIRST_SLOT + pi];
                    if !w.empty {
                        let norm = (f64::from(w.value22) / STOCK_VALUE_FULL) as f32;
                        st.p_locks[pi] = Some(finite_clamp(norm, 0.0, 1.0, DEFAULT_FX_PARAM));
                        any_step = true;
                    }
                }
                // Fallback mapping for real stock mixer locks (Volume/Pan/Send) if FX1 slot unused
                if st.p_locks[0].is_none() && !rec.slots[15].empty {
                    let norm = (f64::from(rec.slots[15].value22) / 127.0) as f32;
                    st.p_locks[0] = Some(finite_clamp(norm, 0.0, 1.0, DEFAULT_FX_PARAM));
                    any_step = true;
                }
                if st.p_locks[1].is_none() && !rec.slots[14].empty {
                    let norm = ((f64::from(rec.slots[14].value22) + 64.0) / 128.0) as f32;
                    st.p_locks[1] = Some(finite_clamp(norm, 0.0, 1.0, DEFAULT_FX_PARAM));
                    any_step = true;
                }
                if st.p_locks[3].is_none() && !rec.slots[13].empty {
                    let norm = (f64::from(rec.slots[13].value22) / 127.0) as f32;
                    st.p_locks[3] = Some(finite_clamp(norm, 0.0, 1.0, DEFAULT_FX_PARAM));
                    any_step = true;
                }
            }

            if any_step {
                pat.steps[s_idx] = st.sanitized();
            }
        }

        if any_step || has_metadata {
            if pat_idx == rack.active_pattern {
                trk.pattern_length = pat_len;
            }
            *trk.pattern_mut(pat_idx) = pat;
        }
    }
    Ok(())
}

fn parse_vt_track_node(
    node: &ValueTreeNode,
    trk: &mut TrackModel,
    active_pattern: u8,
) -> Result<(), PrjError> {
    if let Some(name) = node.prop("name").and_then(VtVar::as_str) {
        if !name.is_empty() && name.len() <= 64 && !name.contains('\0') {
            trk.name = name.to_owned();
        }
    }
    if let Some(mode) = node.prop("trackMode").and_then(VtVar::as_str) {
        let clean = mode
            .trim()
            .strip_prefix("TrackMode_")
            .unwrap_or(mode.trim());
        trk.midi_track.is_midi_track =
            clean.eq_ignore_ascii_case("midi") || clean.eq_ignore_ascii_case("instrument");
    }
    if let Some(sample) = node.prop("samplePath").and_then(VtVar::as_str) {
        trk.sample_id = normalize_stock_audio_url(sample)?;
    }
    if let Some(v) = node.prop("volume") {
        trk.volume = decode_stock_volume_var(v);
    }
    if let Some(v) = node.prop("pan") {
        trk.pan = decode_stock_pan_var(v);
    }
    if let Some(v) = node.prop("sendA").and_then(VtVar::as_f64) {
        trk.send_a = finite_clamp(v as f32, MIN_SEND, MAX_SEND, DEFAULT_SEND);
    }
    if let Some(v) = node.prop("sendB").and_then(VtVar::as_f64) {
        trk.send_b = finite_clamp(v as f32, MIN_SEND, MAX_SEND, DEFAULT_SEND);
    }
    if let Some(b) = node
        .prop("muteSetting")
        .or_else(|| node.prop("mute"))
        .and_then(VtVar::as_bool)
    {
        trk.mute = b;
    }
    if let Some(b) = node
        .prop("soloSetting")
        .or_else(|| node.prop("solo"))
        .and_then(VtVar::as_bool)
    {
        trk.solo = b;
    }
    if let Some(cg) = node.prop("chokeGroup").and_then(VtVar::as_i64) {
        trk.choke_group = cg.clamp(0, i64::from(MAX_CHOKE_GROUP)) as u8;
    }
    if let Some(len) = node.prop("patternLength").and_then(VtVar::as_i64) {
        trk.pattern_length =
            len.clamp(i64::from(MIN_PATTERN_LENGTH), i64::from(MAX_PATTERN_LENGTH)) as u8;
    }
    if let Some(route_tok) = node
        .prop("assignableOutCh")
        .or_else(|| node.prop("outputRoute"))
        .and_then(VtVar::as_str)
    {
        if let Some(route) = parse_stock_output_route(route_tok) {
            trk.output_route = route;
        }
    }
    if let Some(rev) = node.prop("reverse").and_then(VtVar::as_bool) {
        trk.reverse = rev;
    }
    if let Some(ls) = node.prop("loopStart").and_then(VtVar::as_i64) {
        trk.loop_start = ls.max(0) as usize;
    }
    if let Some(le) = node.prop("loopEnd").and_then(VtVar::as_i64) {
        trk.loop_end = le.max(0) as usize;
    }
    if let Some(st) = node.prop("stretchMode").and_then(VtVar::as_str) {
        if let Some(mode) = StretchMode::from_token(st) {
            trk.stretch_mode = mode;
        }
    }
    if let Some(arr) = node.prop("slices").and_then(VtVar::as_array) {
        let mut raw_slices = Vec::with_capacity(arr.len().min(64));
        for item in arr {
            if let Some(off) = item.as_i64() {
                if off >= 0 {
                    raw_slices.push(off as usize);
                }
            }
        }
        trk.slice_markers = WaveEditState::sanitize_slice_markers(raw_slices, 0);
    }

    // Legacy v4 flat FX properties fallback
    for (slot_idx, fx_slot) in trk.fx_slots.iter_mut().enumerate().take(2) {
        let pfx = format!("fx{}", slot_idx + 1);
        if let Some(id_i64) = node.prop(&format!("{pfx}Id")).and_then(VtVar::as_i64) {
            if let Ok(id_u32) = u32::try_from(id_i64) {
                let desc = FxDescriptorId::new(id_u32);
                if desc.is_stock() {
                    let bypassed = node
                        .prop(&format!("{pfx}Bypass"))
                        .and_then(VtVar::as_bool)
                        .unwrap_or(false);
                    let mut params = [DEFAULT_FX_PARAM; FX_PARAM_COUNT];
                    if let Some(arr) = node.prop(&format!("{pfx}Params")).and_then(VtVar::as_array)
                    {
                        for (dst, item) in params.iter_mut().zip(arr.iter()) {
                            if let Some(val) = item.as_f64() {
                                *dst = finite_clamp(val as f32, 0.0, 1.0, DEFAULT_FX_PARAM);
                            }
                        }
                    }
                    *fx_slot = FxSlotState {
                        descriptor: Some(desc),
                        bypassed,
                        params,
                        tempo_sync: false,
                        tape_mode: desc == FxDescriptorId::STOCK_TAPE_DELAY,
                    };
                }
            }
        }
    }

    // Real stock TrackData child nodes (plus legacy v4 child fallback)
    for child in &node.children {
        match child.tag.as_str() {
            "PlaybackData" => {
                if let Some(url) = child.prop("audioSourceUrl").and_then(VtVar::as_str) {
                    trk.sample_id = normalize_stock_audio_url(url)?;
                }
                if let Some(ls) = child.prop("loopStartSample").and_then(VtVar::as_i64) {
                    trk.loop_start = ls.max(0) as usize;
                }
                if let Some(len) = child.prop("lengthSample").and_then(VtVar::as_i64) {
                    trk.loop_end = len.max(0) as usize;
                }
                if let Some(rev) = child.prop("bReverse").and_then(VtVar::as_bool) {
                    trk.reverse = rev;
                }
                if let Some(st) = child.prop("stretchMode").and_then(VtVar::as_str) {
                    trk.stretch_mode = match st.trim().to_ascii_lowercase().as_str() {
                        "mt" | "mastertempo" | "wsola" => StretchMode::Wsola,
                        "rs" | "resample" | "pvoc" => StretchMode::Pvoc,
                        _ => StretchMode::Off,
                    };
                }
            }
            "AmpEnvelopeData" => {
                let mut adsr = trk.adsr;
                if let Some(v) = child
                    .prop("attackNorm")
                    .or_else(|| child.prop("attack"))
                    .and_then(VtVar::as_f64)
                {
                    adsr.attack_ms = finite_clamp(v as f32, 0.0, 1.0, 0.0) * 5_000.0;
                }
                if let Some(v) = child
                    .prop("holdNorm")
                    .or_else(|| child.prop("hold"))
                    .and_then(VtVar::as_f64)
                {
                    adsr.hold_ms = finite_clamp(v as f32, 0.0, 1.0, 0.0) * 5_000.0;
                }
                if let Some(v) = child
                    .prop("releaseNorm")
                    .or_else(|| child.prop("release"))
                    .and_then(VtVar::as_f64)
                {
                    adsr.release_ms = finite_clamp(v as f32, 0.0, 1.0, 0.02) * 5_000.0;
                }
                trk.adsr = adsr.sanitized();
            }
            "SliceData" => {
                if let Some(arr) = child.prop("grids").and_then(VtVar::as_array) {
                    let mut raw_slices = Vec::with_capacity(arr.len().min(64));
                    for item in arr {
                        if let Some(off) = item.as_i64() {
                            if off >= 0 {
                                raw_slices.push(off as usize);
                            }
                        }
                    }
                    trk.slice_markers = WaveEditState::sanitize_slice_markers(raw_slices, 0);
                }
            }
            "InsertFx0" => {
                if let Some(slot) = parse_stock_fx_node(child) {
                    trk.fx_slots[0] = slot;
                }
            }
            "InsertFx1" => {
                if let Some(slot) = parse_stock_fx_node(child) {
                    trk.fx_slots[1] = slot;
                }
            }
            "SendData" => {
                let ch = child
                    .prop("sendChannel")
                    .and_then(VtVar::as_i64)
                    .unwrap_or(0);
                if let Some(amt) = child.prop("sendAmount").and_then(VtVar::as_i64) {
                    let norm = finite_clamp(
                        (amt.clamp(0, 127) as f32) / 127.0,
                        MIN_SEND,
                        MAX_SEND,
                        DEFAULT_SEND,
                    );
                    if ch == 1 {
                        trk.send_b = norm;
                    } else {
                        trk.send_a = norm;
                    }
                }
            }
            "LfoData" => {
                let mut lfo = LfoConfig::new();
                if let Some(spd) = child.prop("speed").and_then(VtVar::as_f64) {
                    let norm = if (0.0..=1.0).contains(&spd) {
                        spd
                    } else {
                        (spd / 127.0).clamp(0.0, 1.0)
                    };
                    lfo.rate_hz = (norm as f32) * 20.0;
                }
                if let Some(depth) = child.prop("depth").and_then(VtVar::as_i64) {
                    lfo.depth = (depth.clamp(0, 127) as f32) / 127.0;
                }
                if let Some(phase) = child.prop("phaseOffset").and_then(VtVar::as_i64) {
                    lfo.phase_deg = ((phase.clamp(0, 127) as f32) / 127.0 * 359.0).round() as u16;
                }
                if let Some(dest_id) = child.prop("destination").and_then(VtVar::as_i64) {
                    lfo.dest = parse_stock_lfo_dest_id(dest_id);
                }
                if let Some(shape) = child.prop("type").and_then(VtVar::as_str) {
                    lfo.shape = parse_stock_lfo_shape(shape);
                }
                if let Some(mode) = child.prop("triggerMode").and_then(VtVar::as_str) {
                    lfo.mode = parse_stock_lfo_mode(mode);
                }
                if let Some(sync) = child.prop("sync").and_then(VtVar::as_bool) {
                    lfo.sync = sync;
                }
                trk.lfo = lfo.sanitized();
            }
            "MidiTrackData" => {
                if let Some(mode_node) = child.child("MidiModeData") {
                    if let Some(ch) = mode_node.prop("channelNo").and_then(VtVar::as_i64) {
                        trk.midi_track.midi_channel = ch.clamp(1, 16) as u8;
                    }
                }
                if let Some(other) = child.child("MidiOtherData") {
                    if let Some(msb) = other.prop("bankselmsb").and_then(VtVar::as_i64) {
                        trk.midi_track.bank_msb = if (0..=127).contains(&msb) {
                            Some(msb as u8)
                        } else {
                            None
                        };
                    }
                    if let Some(lsb) = other.prop("banksellsb").and_then(VtVar::as_i64) {
                        trk.midi_track.bank_lsb = if (0..=127).contains(&lsb) {
                            Some(lsb as u8)
                        } else {
                            None
                        };
                    }
                    if let Some(pc) = other.prop("programchange").and_then(VtVar::as_i64) {
                        trk.midi_track.program_change = if (0..=127).contains(&pc) {
                            Some(pc as u8)
                        } else {
                            None
                        };
                    }
                }
                trk.midi_track = trk.midi_track.sanitized();
            }
            // Legacy v4 fallback children
            "Adsr" => {
                let mut adsr = AdsrConfig::new();
                if let Some(v) = child.prop("attackMs").and_then(VtVar::as_f64) {
                    adsr.attack_ms = v as f32;
                }
                if let Some(v) = child.prop("holdMs").and_then(VtVar::as_f64) {
                    adsr.hold_ms = v as f32;
                }
                if let Some(v) = child.prop("decayMs").and_then(VtVar::as_f64) {
                    adsr.decay_ms = v as f32;
                }
                if let Some(v) = child.prop("sustain").and_then(VtVar::as_f64) {
                    adsr.sustain = v as f32;
                }
                if let Some(v) = child.prop("releaseMs").and_then(VtVar::as_f64) {
                    adsr.release_ms = v as f32;
                }
                if let Some(v) = child.prop("curve").and_then(VtVar::as_f64) {
                    adsr.curve = v as f32;
                }
                trk.adsr = adsr.sanitized();
            }
            "Lfo" => {
                let mut lfo = LfoConfig::new();
                if let Some(v) = child.prop("shape").and_then(VtVar::as_i64) {
                    lfo.shape = LfoShape::from_u8(v.clamp(0, 7) as u8);
                }
                if let Some(v) = child.prop("mode").and_then(VtVar::as_i64) {
                    lfo.mode = LfoMode::from_u8(v.clamp(0, 3) as u8);
                }
                if let Some(b) = child.prop("sync").and_then(VtVar::as_bool) {
                    lfo.sync = b;
                }
                if let Some(v) = child.prop("rateHz").and_then(VtVar::as_f64) {
                    lfo.rate_hz = v as f32;
                }
                if let Some(v) = child.prop("syncDiv").and_then(VtVar::as_i64) {
                    lfo.sync_div = v.clamp(0, 15) as u8;
                }
                if let Some(v) = child.prop("depth").and_then(VtVar::as_f64) {
                    lfo.depth = v as f32;
                }
                if let Some(v) = child.prop("dest").and_then(VtVar::as_i64) {
                    lfo.dest = LfoDest::from_u8(v.clamp(0, 9) as u8);
                }
                if let Some(v) = child.prop("phaseDeg").and_then(VtVar::as_i64) {
                    lfo.phase_deg = v.clamp(0, 359) as u16;
                }
                trk.lfo = lfo.sanitized();
            }
            tag if tag.starts_with("PatternData") => {
                let rest = &tag["PatternData".len()..];
                let pat_idx = if rest.is_empty() {
                    child.prop("index").and_then(VtVar::as_i64).unwrap_or(-1)
                } else {
                    rest.parse::<i64>().unwrap_or(-1)
                };
                if (0..(PATTERN_COUNT as i64)).contains(&pat_idx) {
                    let has_explicit_length =
                        child.prop("length").is_some() || child.prop("Length").is_some();
                    let pat = parse_vt_pattern_node(child);
                    if (pat_idx as u8) == active_pattern
                        && (!pat.is_default_empty() || has_explicit_length)
                    {
                        trk.pattern_length = pat.length;
                    }
                    if !pat.is_default_empty() {
                        *trk.pattern_mut(pat_idx as u8) = pat;
                    }
                }
            }
            _ => {}
        }
    }

    Ok(())
}

fn parse_vt_pattern_node(node: &ValueTreeNode) -> TrackPatternData {
    let mut pat = TrackPatternData::new();
    if let Some(len) = node
        .prop("length")
        .or_else(|| node.prop("Length"))
        .and_then(VtVar::as_i64)
    {
        pat.length = len.clamp(i64::from(MIN_PATTERN_LENGTH), i64::from(MAX_PATTERN_LENGTH)) as u8;
    }
    if let Some(sw) = node.prop("swing").and_then(VtVar::as_i64) {
        pat.swing_pct = Some(sw.clamp(0, i64::from(MAX_SWING_PCT)) as u8);
    }

    for child in &node.children {
        if child.tag == "Step" || child.tag == "StepData" {
            let Some(idx_i64) = child.prop("index").and_then(VtVar::as_i64) else {
                continue;
            };
            if !(0..(STEPS_PER_PATTERN as i64)).contains(&idx_i64) {
                continue;
            }
            let mut st = StepData::empty();
            st.active = child
                .prop("active")
                .and_then(VtVar::as_bool)
                .unwrap_or(true);
            if let Some(k) = child.prop("kind").and_then(VtVar::as_i64) {
                st.kind = StepKind::from_u8(k.clamp(0, 4) as u8);
            }
            if let Some(v) = child.prop("velocity").and_then(VtVar::as_i64) {
                st.velocity = v.clamp(1, 127) as u8;
            }
            if let Some(v) = child.prop("probability").and_then(VtVar::as_i64) {
                st.probability = v.clamp(0, 100) as u8;
            }
            if let Some(v) = child.prop("microOffset").and_then(VtVar::as_i64) {
                st.micro_offset = v.clamp(-24, 24) as i8;
            }
            if let Some(v) = child.prop("ratchet").and_then(VtVar::as_i64) {
                st.ratchet = v.clamp(1, 8) as u8;
            }
            if let Some(v) = child.prop("pitch").and_then(VtVar::as_i64) {
                st.pitch = v.clamp(-24, 24) as i8;
            }
            if let Some(v) = child.prop("gateTicks").and_then(VtVar::as_i64) {
                st.gate_ticks = v.clamp(1, 3_840) as u16;
            }
            let ck = child
                .prop("condKind")
                .and_then(VtVar::as_i64)
                .unwrap_or(0)
                .clamp(0, 8) as u8;
            let cn = child
                .prop("condNum")
                .and_then(VtVar::as_i64)
                .unwrap_or(1)
                .clamp(1, 8) as u8;
            let cd = child
                .prop("condDen")
                .and_then(VtVar::as_i64)
                .unwrap_or(1)
                .clamp(1, 8) as u8;
            st.condition = TrigCondition::from_code(ck, cn, cd);

            if let Some(plocks) = child.child("ParamLocks") {
                for (pi, slot) in st.p_locks.iter_mut().enumerate() {
                    if let Some(val) = plocks.prop(&format!("p{pi}")).and_then(VtVar::as_f64) {
                        *slot = Some(finite_clamp(val as f32, 0.0, 1.0, DEFAULT_FX_PARAM));
                    }
                }
            }
            pat.steps[idx_i64 as usize] = st.sanitized();
        } else if child.tag == "MotionLane" {
            let Some(lane_i64) = child.prop("lane").and_then(VtVar::as_i64) else {
                continue;
            };
            if !(0..(MOTION_LANE_COUNT as i64)).contains(&lane_i64) {
                continue;
            }
            if let Some(bin) = child.prop("data").and_then(VtVar::as_binary) {
                let lane = lane_i64 as usize;
                let copy_len = bin.len().min(STEPS_PER_PATTERN);
                pat.motion_lanes[lane][..copy_len].copy_from_slice(&bin[..copy_len]);
                pat.motion_enabled[lane] = true;
            }
        }
    }

    pat
}

/// Encodes `model` into a real stock Pioneer TORAIZ SP-16 `"vltrgzip"` binary `.prj` container
/// (`b"vltrgzip"` + RFC 1950 zlib level-1 `0x78 0x01` + JUCE binary `ProjectData` `versionNo=3`)
/// plus its compatibility report.
pub fn encode_pioneer_binary_prj(model: &AppModel) -> Result<(Vec<u8>, PrjCompatReport), PrjError> {
    if model.pro_dj_link().stage_lock {
        return Err(PrjError::StageLockActive);
    }
    let report = build_compat_report(model);
    let tree = model_to_value_tree(model);
    let raw_vt = encode_value_tree(&tree)?;
    let compressed = zlib_compress_vltrgzip(&raw_vt);
    Ok((compressed, report))
}

/// Decodes a real stock Pioneer `"vltrgzip"` `.prj` (or raw RFC 1950 zlib / raw JUCE ValueTree)
/// strictly bounded by `max_inflate_bytes <= PRJ_MAX_INFLATE_BYTES`, forcing `LaunchMode::Exclusive`
/// and preserving the original raw `.prj` bytes on the returned `AppModel`.
pub fn decode_pioneer_binary_prj(
    bytes: &[u8],
    max_inflate_bytes: usize,
) -> Result<AppModel, PrjError> {
    let limit = max_inflate_bytes.min(PRJ_MAX_INFLATE_BYTES);
    if bytes.len() > limit {
        return Err(PrjError::InflateCapExceeded {
            limit,
            actual: bytes.len(),
        });
    }
    let mut remaining_inflate_budget = limit;
    decode_pioneer_binary_prj_with_budget(bytes, &mut remaining_inflate_budget, limit)
}

fn decode_pioneer_binary_prj_with_budget(
    bytes: &[u8],
    remaining_inflate_budget: &mut usize,
    total_limit: usize,
) -> Result<AppModel, PrjError> {
    let raw_vt = if bytes.starts_with(VLTRGZIP_MAGIC) {
        decompress_zlib_with_budget(bytes, true, remaining_inflate_budget, total_limit)?
    } else if looks_like_raw_zlib(bytes) {
        decompress_zlib_with_budget(bytes, false, remaining_inflate_budget, total_limit)?
    } else {
        bytes.to_vec()
    };
    let root = decode_value_tree(&raw_vt, ValueTreeLimits::default())?;
    let mut model = value_tree_to_model(&root, remaining_inflate_budget, total_limit)?;
    model.set_source_prj_bytes(Some(bytes.to_vec()));
    Ok(model)
}

/// Exports `model` as a single real stock Pioneer `"vltrgzip"` binary `.prj` file.
pub fn export_pioneer_binary_prj(
    model: &AppModel,
    out_file: &Path,
) -> Result<PrjCompatReport, PrjError> {
    if model.pro_dj_link().stage_lock {
        return Err(PrjError::StageLockActive);
    }
    validate_export_path(out_file)?;
    let (bytes, report) = encode_pioneer_binary_prj(model)?;
    if let Some(parent) = out_file.parent().filter(|p| !p.as_os_str().is_empty()) {
        if !parent.exists() {
            fs::create_dir_all(parent)?;
        }
    }
    write_regular_file_checked(out_file, &bytes)?;
    Ok(report)
}

fn is_audio_sample_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".wav")
        || lower.ends_with(".aif")
        || lower.ends_with(".aiff")
        || lower.ends_with(".flac")
}

fn bare_filename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn unique_bare_name(base: &str, used_lower: &mut BTreeSet<String>) -> String {
    if used_lower.insert(base.to_ascii_lowercase()) {
        return base.to_owned();
    }
    let (stem, ext) = match base.rfind('.') {
        Some(dot) => (&base[..dot], &base[dot..]),
        None => (base, ""),
    };
    for n in 1u32..=9_999 {
        let candidate = format!("{stem} ({n}){ext}");
        if used_lower.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    base.to_owned()
}

/// Exports `model` as a real stock Pioneer `.tpkg` (whole project, `scene_only == None`) or `.scn`
/// (single scene + `uid.spid` `ScenePackId`, `scene_only == Some(scene_idx)`) PKWARE ZIP package
/// with `"vltrgzip"` `<name>.prj`, flat bare sample filenames, and `$Int0/%Tmp/<file>` URLs.
pub fn export_pioneer_tpkg_zip(
    model: &AppModel,
    out_zip: &Path,
    samples_root: Option<&Path>,
    scene_only: Option<usize>,
) -> Result<PrjCompatReport, PrjError> {
    if model.pro_dj_link().stage_lock {
        return Err(PrjError::StageLockActive);
    }
    validate_export_path(out_zip)?;
    if let Some(idx) = scene_only {
        if idx >= RACK_COUNT {
            return Err(PrjError::InvalidHeader);
        }
    }

    let report = build_compat_report(model);
    let mut url_rewrite: BTreeMap<String, String> = BTreeMap::new();
    let mut used_lower: BTreeSet<String> = BTreeSet::new();
    let mut sample_entries: Vec<ZipEntry> = Vec::new();
    let mut total_sample_bytes: usize = 0;

    let scene_range: Vec<usize> = match scene_only {
        Some(idx) => vec![idx],
        None => (0..RACK_COUNT).collect(),
    };

    if let Some(root) = samples_root {
        validate_external_path(root)?;
        for &r_idx in &scene_range {
            for trk in &model.racks()[r_idx].tracks {
                let Some(ref rel) = trk.sample_id else {
                    continue;
                };
                if !is_safe_prj_rel_path(rel) || url_rewrite.contains_key(rel) {
                    continue;
                }
                validate_sample_rel_components_no_symlinks(root, rel)?;
                let src_path = root.join(rel);
                if let Ok(meta) = fs::symlink_metadata(&src_path) {
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        return Err(PrjError::PathTraversal);
                    }
                    let data = read_regular_bytes_bounded(
                        &src_path,
                        PRJ_MAX_INFLATE_BYTES,
                        &mut total_sample_bytes,
                    )?;
                    let bare = unique_bare_name(bare_filename(rel), &mut used_lower);
                    url_rewrite.insert(rel.clone(), format!("$Int0/%Tmp/{bare}"));
                    sample_entries.push(ZipEntry { name: bare, data });
                }
            }
        }
    }

    let tree = model_to_value_tree_with_options(
        model,
        scene_only,
        if url_rewrite.is_empty() {
            None
        } else {
            Some(&url_rewrite)
        },
    );
    let prj_bytes = zlib_compress_vltrgzip(&encode_value_tree(&tree)?);

    let safe_stem: String = model
        .project_name()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' '))
        .collect();
    let prj_entry_name = if safe_stem.trim().is_empty() {
        "project.prj".to_owned()
    } else {
        format!("{}.prj", safe_stem.trim())
    };

    let mut entries = Vec::with_capacity(2 + sample_entries.len());
    entries.push(ZipEntry {
        name: prj_entry_name,
        data: prj_bytes,
    });

    if let Some(s_idx) = scene_only {
        let mut spid = ValueTreeNode::new("ScenePackId");
        for (t_idx, trk) in model.racks()[s_idx].tracks.iter().enumerate() {
            let mut src_id = ValueTreeNode::new(format!("SourceId{t_idx}"));
            let orig_url = trk
                .sample_id
                .as_deref()
                .map(to_stock_audio_url)
                .unwrap_or_default();
            let sample_size = trk
                .sample_id
                .as_deref()
                .and_then(|rel| url_rewrite.get(rel))
                .and_then(|tmp| tmp.strip_prefix("$Int0/%Tmp/"))
                .and_then(|bare| sample_entries.iter().find(|e| e.name == bare))
                .map(|e| e.data.len() as i64)
                .unwrap_or(0);
            src_id.set_prop("sourceSize", VtVar::Int64(sample_size));
            src_id.set_prop("adjunctSize", VtVar::Int64(0));
            src_id.set_prop("sourceUrl", VtVar::String(orig_url));
            spid.add_child(src_id);
        }
        entries.push(ZipEntry {
            name: STOCK_SCENE_PACK_ID_ENTRY.to_owned(),
            data: zlib_compress_vltrgzip(&encode_value_tree(&spid)?),
        });
    }

    entries.extend(sample_entries);

    let zip_bytes = write_zip(&entries)?;
    if let Some(parent) = out_zip.parent().filter(|p| !p.as_os_str().is_empty()) {
        if !parent.exists() {
            fs::create_dir_all(parent)?;
        }
    }
    write_regular_file_checked(out_zip, &zip_bytes)?;
    Ok(report)
}

/// Exports `model` as a canonical `.sp16` PKWARE ZIP package containing `"vltrgzip"` `project.prj`,
/// `compat_report.txt`, and any referenced regular sample files found under `samples_root`.
pub fn export_pioneer_sp16_zip(
    model: &AppModel,
    out_zip: &Path,
    samples_root: Option<&Path>,
) -> Result<PrjCompatReport, PrjError> {
    if model.pro_dj_link().stage_lock {
        return Err(PrjError::StageLockActive);
    }
    validate_export_path(out_zip)?;
    let (prj_bytes, report) = encode_pioneer_binary_prj(model)?;

    let mut entries = vec![
        ZipEntry {
            name: "project.prj".to_owned(),
            data: prj_bytes,
        },
        ZipEntry {
            name: "compat_report.txt".to_owned(),
            data: report.format_text().into_bytes(),
        },
    ];

    if let Some(root) = samples_root {
        validate_external_path(root)?;
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut total_sample_bytes: usize = 0;
        for rack in model.racks() {
            for trk in &rack.tracks {
                let Some(ref rel) = trk.sample_id else {
                    continue;
                };
                if !is_safe_prj_rel_path(rel) {
                    continue;
                }
                let lower = rel.to_ascii_lowercase();
                if !seen.insert(lower) {
                    continue;
                }
                validate_sample_rel_components_no_symlinks(root, rel)?;
                let src_path = root.join(rel);
                if let Ok(meta) = fs::symlink_metadata(&src_path) {
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        return Err(PrjError::PathTraversal);
                    }
                    let data = read_regular_bytes_bounded(
                        &src_path,
                        PRJ_MAX_INFLATE_BYTES,
                        &mut total_sample_bytes,
                    )?;
                    entries.push(ZipEntry {
                        name: rel.clone(),
                        data,
                    });
                }
            }
        }
    }

    let zip_bytes = write_zip(&entries)?;
    if let Some(parent) = out_zip.parent().filter(|p| !p.as_os_str().is_empty()) {
        if !parent.exists() {
            fs::create_dir_all(parent)?;
        }
    }
    write_regular_file_checked(out_zip, &zip_bytes)?;
    Ok(report)
}

/// Decodes an in-memory Pioneer `.tpkg`, `.sp16`, or `.scn` PKWARE ZIP package strictly bounded
/// by `max_inflate_bytes <= 64 MiB`, validating optional `uid.spid` (`ScenePackId`) AND preserving
/// every extracted WAV/AIFF/FLAC sample and `.dat` sidecar in [`PioneerImportReport`].
pub fn decode_pioneer_package_bytes(
    raw_zip: &[u8],
    max_inflate_bytes: usize,
) -> Result<PioneerImportReport, PrjError> {
    let limit = max_inflate_bytes.min(PRJ_MAX_INFLATE_BYTES);
    let entries = read_zip(
        raw_zip,
        ZipLimits {
            max_entries: DEFAULT_MAX_ZIP_ENTRIES,
            max_total_uncompressed: limit,
        },
    )?;

    let prj_entry = entries
        .iter()
        .find(|e| e.name.eq_ignore_ascii_case("project.prj"))
        .or_else(|| {
            entries
                .iter()
                .find(|e| !e.name.contains('/') && e.name.to_ascii_lowercase().ends_with(".prj"))
        })
        .or_else(|| {
            entries
                .iter()
                .find(|e| e.name.to_ascii_lowercase().ends_with(".prj"))
        })
        .ok_or(PrjError::InvalidHeader)?;

    let mut remaining_inflate_budget = limit;
    for entry in &entries {
        let entry_len = entry.data.len();
        let consumed = limit.saturating_sub(remaining_inflate_budget);
        if entry_len > remaining_inflate_budget {
            return Err(PrjError::InflateCapExceeded {
                limit,
                actual: consumed.saturating_add(entry_len),
            });
        }
        remaining_inflate_budget -= entry_len;
    }

    let mut is_scene_package = false;
    let mut warnings = Vec::new();
    let mut extracted_samples: Vec<(String, Vec<u8>)> = Vec::new();
    let mut extracted_sidecars: Vec<(String, Vec<u8>)> = Vec::new();

    for entry in &entries {
        if entry.name.eq_ignore_ascii_case(STOCK_SCENE_PACK_ID_ENTRY) {
            let spid_raw = if entry.data.starts_with(VLTRGZIP_MAGIC) {
                decompress_zlib_with_budget(
                    &entry.data,
                    true,
                    &mut remaining_inflate_budget,
                    limit,
                )?
            } else if looks_like_raw_zlib(&entry.data) {
                decompress_zlib_with_budget(
                    &entry.data,
                    false,
                    &mut remaining_inflate_budget,
                    limit,
                )?
            } else {
                entry.data.clone()
            };
            let spid_node = decode_value_tree(&spid_raw, ValueTreeLimits::default())?;
            if spid_node.tag != "ScenePackId" {
                return Err(PrjError::InvalidValueTree(
                    "uid.spid root is not ScenePackId",
                ));
            }
            is_scene_package = true;
        } else if is_audio_sample_entry(&entry.name) {
            extracted_samples.push((entry.name.clone(), entry.data.clone()));
        } else if entry.name.to_ascii_lowercase().ends_with(".dat") {
            extracted_sidecars.push((entry.name.clone(), entry.data.clone()));
        }
    }

    let model = if looks_like_vltrgzip(&prj_entry.data) || looks_like_raw_zlib(&prj_entry.data) {
        decode_pioneer_binary_prj_with_budget(
            &prj_entry.data,
            &mut remaining_inflate_budget,
            limit,
        )?
    } else if prj_entry.data.starts_with(PRJ_HEADER_MAGIC.as_bytes()) {
        let text = core::str::from_utf8(&prj_entry.data).map_err(|_| PrjError::InvalidUtf8)?;
        let mut m = parse_legacy_prj_text_only(text)?;
        m.set_source_prj_bytes(Some(prj_entry.data.clone()));
        m
    } else {
        decode_pioneer_binary_prj_with_budget(
            &prj_entry.data,
            &mut remaining_inflate_budget,
            limit,
        )?
    };

    if is_scene_package {
        warnings
            .push("Imported stock .scn scene package (uid.spid ScenePackId verified)".to_owned());
    }

    Ok(PioneerImportReport {
        model,
        extracted_samples,
        extracted_sidecars,
        is_scene_package,
        project_entry_name: Some(prj_entry.name.clone()),
        warnings,
    })
}

/// Imports a `.tpkg`, `.sp16`, or `.scn` PKWARE ZIP package from disk strictly bounded by
/// `max_inflate_bytes <= 64 MiB`, returning the full [`PioneerImportReport`] with extracted samples.
pub fn import_pioneer_package(
    zip_path: &Path,
    max_inflate_bytes: usize,
) -> Result<PioneerImportReport, PrjError> {
    let limit = max_inflate_bytes.min(PRJ_MAX_INFLATE_BYTES);
    validate_external_path(zip_path)?;
    let mut total_read = 0usize;
    let raw_zip = read_regular_bytes_bounded(zip_path, limit, &mut total_read)?;
    decode_pioneer_package_bytes(&raw_zip, limit)
}

/// Imports a `.sp16` / `.tpkg` / `.scn` PKWARE ZIP package strictly bounded by `max_inflate_bytes <= 64 MiB`.
pub fn import_pioneer_sp16_zip(
    zip_path: &Path,
    max_inflate_bytes: usize,
) -> Result<AppModel, PrjError> {
    import_pioneer_package(zip_path, max_inflate_bytes).map(|r| r.model)
}

/// Decodes an in-memory `.sp16` / `.tpkg` / `.scn` PKWARE ZIP package strictly bounded by `max_inflate_bytes`.
pub fn decode_pioneer_sp16_zip_bytes(
    raw_zip: &[u8],
    max_inflate_bytes: usize,
) -> Result<AppModel, PrjError> {
    decode_pioneer_package_bytes(raw_zip, max_inflate_bytes).map(|r| r.model)
}

// ===========================================================================
// Auto-Detecting Public Import/Export Entry Points (100% Backwards-Compatible)
// ===========================================================================

/// Imports a Pioneer stock `.prj` (`"vltrgzip"` / raw zlib binary ValueTree OR legacy text
/// directory/file) or `.tpkg`/`.sp16`/`.scn` PKWARE ZIP package into a clean `AppModel` with
/// `LaunchMode::Exclusive` and strict `<= 64 MiB` cap enforcement.
pub fn import_pioneer_prj(dir_or_file: &Path) -> Result<AppModel, PrjError> {
    import_pioneer_prj_with_limit(dir_or_file, PRJ_MAX_INFLATE_BYTES)
}

/// Imports a Pioneer stock `.prj` / `.tpkg` / `.sp16` / `.scn` directly into an existing
/// `AppModel`, refusing with [`PrjError::StageLockActive`] when `stage_lock == true`.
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
        if fs::symlink_metadata(&candidate).is_ok() {
            (dir_or_file.to_path_buf(), candidate)
        } else {
            // Real SP-16 project folders store `<ProjectName>.prj` directly in the folder.
            let mut found: Option<PathBuf> = None;
            if let Ok(entries) = fs::read_dir(dir_or_file) {
                let mut prj_candidates: Vec<PathBuf> = Vec::new();
                for entry_res in entries {
                    let entry = entry_res?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.to_ascii_lowercase().ends_with(".prj") {
                        let p = entry.path();
                        let meta = fs::symlink_metadata(&p)?;
                        if meta.file_type().is_symlink() {
                            return Err(PrjError::PathTraversal);
                        }
                        if meta.is_file() {
                            prj_candidates.push(p);
                        }
                    }
                }
                prj_candidates.sort();
                found = prj_candidates.into_iter().next();
            }
            (dir_or_file.to_path_buf(), found.unwrap_or(candidate))
        }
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

    // 1. Read project.prj (or .tpkg / .sp16 / .scn) raw bytes strictly bounded by `limit`
    let prj_raw = read_regular_bytes_bounded(&prj_file, limit, &mut total_read)?;

    // Auto-detect PKWARE ZIP `.tpkg` / `.sp16` / `.scn` package
    if looks_like_zip(&prj_raw) {
        return decode_pioneer_sp16_zip_bytes(&prj_raw, limit);
    }

    // Auto-detect real stock `"vltrgzip"` or raw zlib-compressed JUCE ValueTree `.prj`
    if looks_like_vltrgzip(&prj_raw) || looks_like_zlib(&prj_raw) {
        return decode_pioneer_binary_prj(&prj_raw, limit);
    }

    // Otherwise parse as legacy `SP16PRJ1` text layout (preserves M3 tests & sp16-sim 100%)
    let prj_text = String::from_utf8(prj_raw).map_err(|_| PrjError::InvalidUtf8)?;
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

fn parse_legacy_prj_text_only(prj_text: &str) -> Result<AppModel, PrjError> {
    let mut lines = prj_text.lines();
    let Some(first) = lines.next().map(str::trim) else {
        return Err(PrjError::InvalidHeader);
    };
    if first != PRJ_HEADER_MAGIC {
        return Err(PrjError::InvalidHeader);
    }
    let mut project_name = DEFAULT_PROJECT_NAME.to_owned();
    let mut bpm_x100 = DEFAULT_BPM_X100;
    let mut swing_pct = DEFAULT_SWING_PCT;
    let mut master_volume = DEFAULT_VOLUME;
    for raw_line in lines {
        let line = raw_line.trim();
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "name" if !v.trim().is_empty() && v.trim().len() <= 128 => {
                project_name = v.trim().to_owned();
            }
            "bpm_x100" => {
                if let Ok(raw) = v.trim().parse::<u16>() {
                    bpm_x100 = raw.clamp(MIN_BPM_X100, MAX_BPM_X100);
                }
            }
            "swing_pct" => {
                if let Ok(raw) = v.trim().parse::<u8>() {
                    swing_pct = raw.min(MAX_SWING_PCT);
                }
            }
            "master_volume" => {
                if let Ok(f) = v.trim().parse::<f32>() {
                    master_volume = finite_clamp(f, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME);
                }
            }
            _ => {}
        }
    }
    let mut model = AppModel::new();
    let racks: Vec<RackModel> = (0..RACK_COUNT).map(RackModel::new).collect();
    model.set_imported_prj_state(
        project_name,
        bpm_x100,
        swing_pct,
        RackId::ZERO,
        TrackId::ZERO,
        master_volume,
        racks,
        LaunchMode::Exclusive,
    );
    Ok(model)
}

/// Exports `model` to a deterministic Pioneer stock `.prj` directory layout (`project.prj`,
/// `project.bin.prj` [canonical zlib JUCE ValueTree], `scene_01.scn..scene_16.scn`,
/// `pattern_01.pat..pattern_16.pat`, `compat_report.txt`), emitting explicit warnings for
/// every v3-only feature omitted or downgraded.
pub fn export_pioneer_prj(model: &AppModel, out_dir: &Path) -> Result<PrjCompatReport, PrjError> {
    if model.pro_dj_link().stage_lock {
        return Err(PrjError::StageLockActive);
    }
    validate_export_path(out_dir)?;

    if let Ok(meta) = fs::symlink_metadata(out_dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(PrjError::PathTraversal);
        }
    } else {
        fs::create_dir_all(out_dir)?;
    }

    let (bin_prj_bytes, report) = encode_pioneer_binary_prj(model)?;
    let buses = model.global_buses();

    // Write canonical binary ValueTree .prj alongside backwards-compatible text fixture files
    write_regular_file_checked(&out_dir.join("project.bin.prj"), &bin_prj_bytes)?;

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
        tempo_sync: false,
        tape_mode: desc == FxDescriptorId::STOCK_TAPE_DELAY,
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

    let mut scene_idx: Option<usize> = None;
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
                        scene_idx = Some(s - 1);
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

    let Some(scene_idx) = scene_idx else {
        return Ok(());
    };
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

    let mut prefix = PathBuf::new();
    let mut deepest_existing: Option<PathBuf> = None;
    for comp in path.components() {
        match comp {
            Component::ParentDir => return Err(PrjError::PathTraversal),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {
                prefix.push(comp.as_os_str());
            }
            Component::Normal(seg) => {
                prefix.push(seg);
                if let Ok(meta) = fs::symlink_metadata(&prefix) {
                    if meta.file_type().is_symlink() {
                        return Err(PrjError::PathTraversal);
                    }
                    deepest_existing = Some(prefix.clone());
                }
            }
        }
    }
    if let Some(ancestor) = deepest_existing {
        if let Ok(canon) = fs::canonicalize(&ancestor) {
            if canon.starts_with("/dev") || canon.starts_with("/sys") || canon.starts_with("/proc")
            {
                return Err(PrjError::PathTraversal);
            }
        }
    }
    Ok(())
}

fn is_forbidden_pioneer_segment(seg: &std::ffi::OsStr) -> bool {
    let lower = seg.to_string_lossy().to_ascii_lowercase();
    lower == "pioneer dj sampler" || lower.starts_with("pione~")
}

fn validate_export_path(path: &Path) -> Result<(), PrjError> {
    validate_external_path(path)?;

    let mut prefix = PathBuf::new();
    let mut deepest_existing: Option<PathBuf> = None;

    for comp in path.components() {
        match comp {
            Component::ParentDir => return Err(PrjError::PathTraversal),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {
                prefix.push(comp.as_os_str());
            }
            Component::Normal(seg) => {
                if is_forbidden_pioneer_segment(seg) {
                    return Err(PrjError::PathTraversal);
                }
                prefix.push(seg);
                if let Ok(meta) = fs::symlink_metadata(&prefix) {
                    if meta.file_type().is_symlink() {
                        return Err(PrjError::PathTraversal);
                    }
                    deepest_existing = Some(prefix.clone());
                }
            }
        }
    }

    if let Some(ancestor) = deepest_existing {
        if let Ok(canon) = fs::canonicalize(&ancestor) {
            if canon.starts_with("/dev") || canon.starts_with("/sys") || canon.starts_with("/proc")
            {
                return Err(PrjError::PathTraversal);
            }
            for comp in canon.components() {
                if let Component::Normal(seg) = comp {
                    if is_forbidden_pioneer_segment(seg) {
                        return Err(PrjError::PathTraversal);
                    }
                }
            }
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

fn validate_sample_rel_components_no_symlinks(root: &Path, rel: &str) -> Result<(), PrjError> {
    let mut current = root.to_path_buf();
    for seg in rel.split('/') {
        current.push(seg);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(PrjError::PathTraversal);
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(PrjError::from(err)),
        }
    }
    Ok(())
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

fn read_regular_bytes_bounded(
    path: &Path,
    limit: usize,
    total_read: &mut usize,
) -> Result<Vec<u8>, PrjError> {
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

    let mut file = open_prj_read_no_follow(path)?;
    if !file.metadata()?.is_file() {
        return Err(PrjError::PathTraversal);
    }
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
    Ok(bytes)
}

fn read_regular_utf8_bounded(
    path: &Path,
    limit: usize,
    total_read: &mut usize,
) -> Result<String, PrjError> {
    let bytes = read_regular_bytes_bounded(path, limit, total_read)?;
    String::from_utf8(bytes).map_err(|_| PrjError::InvalidUtf8)
}

#[cfg(unix)]
fn open_prj_read_no_follow(path: &Path) -> Result<File, PrjError> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(crate::O_NOFOLLOW_FLAG | crate::O_NONBLOCK_FLAG)
        .open(path)
        .map_err(|err| {
            if crate::is_symlink_loop_error(&err) {
                PrjError::PathTraversal
            } else {
                PrjError::from(err)
            }
        })
}

#[cfg(not(unix))]
fn open_prj_read_no_follow(path: &Path) -> Result<File, PrjError> {
    Ok(File::open(path)?)
}

#[cfg(unix)]
fn open_prj_write_no_follow(path: &Path) -> Result<File, PrjError> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .custom_flags(crate::O_NOFOLLOW_FLAG | crate::O_NONBLOCK_FLAG)
        .open(path)
        .map_err(|err| {
            if crate::is_symlink_loop_error(&err) {
                PrjError::PathTraversal
            } else {
                PrjError::from(err)
            }
        })
}

#[cfg(not(unix))]
fn open_prj_write_no_follow(path: &Path) -> Result<File, PrjError> {
    Ok(OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?)
}

fn write_regular_file_checked(path: &Path, bytes: &[u8]) -> Result<(), PrjError> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(PrjError::PathTraversal);
        }
    }
    let mut file = open_prj_write_no_follow(path)?;
    if !file.metadata()?.is_file() {
        return Err(PrjError::PathTraversal);
    }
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

    #[cfg(unix)]
    #[test]
    fn prj_read_write_no_follow_rejects_symlink_targets() {
        let dir = temp_prj_dir("no_follow");
        assert!(fs::create_dir_all(&dir).is_ok());
        let real = dir.join("real.prj");
        let payload = b"SP16PRJ1-test";
        assert!(write_regular_file_checked(&real, payload).is_ok());
        let mut total = 0usize;
        assert!(
            matches!(
                read_regular_bytes_bounded(&real, 1024, &mut total),
                Ok(bytes) if bytes.as_slice() == payload.as_slice()
            ),
            "regular read failed"
        );

        let victim = dir.join("victim.prj");
        assert!(fs::write(&victim, b"secret").is_ok());
        let link = dir.join("link.prj");
        assert!(std::os::unix::fs::symlink(&victim, &link).is_ok());

        let mut total_link = 0usize;
        assert!(matches!(
            read_regular_bytes_bounded(&link, 1024, &mut total_link),
            Err(PrjError::PathTraversal)
        ));
        assert!(matches!(
            open_prj_read_no_follow(&link),
            Err(PrjError::PathTraversal)
        ));
        assert!(matches!(
            open_prj_read_no_follow(&dir.join("missing.prj")),
            Err(PrjError::Io(ErrorKind::NotFound))
        ));
        assert!(matches!(
            write_regular_file_checked(&link, b"overwrite"),
            Err(PrjError::PathTraversal)
        ));
        assert!(matches!(
            open_prj_write_no_follow(&link),
            Err(PrjError::PathTraversal)
        ));
        assert!(
            matches!(fs::read_to_string(&victim), Ok(content) if content == "secret"),
            "victim read failed"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn binary_value_tree_and_sp16_zip_roundtrip_steps_plocks_slices_and_source_preservation() {
        let dir = temp_prj_dir("binary_sp16");
        assert!(fs::create_dir_all(&dir).is_ok());
        let mut model = AppModel::new();
        model.dispatch(Command::SetProjectName("BinaryClubSet".to_owned()));
        model.dispatch(Command::SetBpmX100(13_200));
        model.dispatch(Command::SetTrackSample {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            sample_id: Some("samples/kick.wav".to_owned()),
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                slot: 0,
            },
            descriptor: FxDescriptorId::STOCK_FILTER,
        });
        model.dispatch(Command::SetFxSlotParam {
            target: FxSlotTarget::Track {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                slot: 0,
            },
            param_idx: 1,
            value: 0.625,
        });
        model.dispatch(Command::ToggleStep {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            step: 0,
        });
        model.dispatch(Command::SetStepPLock {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            step: 0,
            param_idx: 2,
            value: Some(0.75),
        });
        model.dispatch(Command::SetTrackSlices {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            markers: vec![0, 4410, 8820],
        });
        model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
        model.dispatch(Command::Prophet6SetBypass(false));
        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerSetSectionBars {
            section: 0,
            bars: 8,
        });

        // 1. Export & auto-detect re-import real stock `"vltrgzip"` JUCE ValueTree .prj
        let bin_path = dir.join("live_set.prj");
        let rep = export_pioneer_binary_prj(&model, &bin_path);
        assert!(rep.is_ok(), "binary export failed: {rep:?}");
        let raw_disk = fs::read(&bin_path).unwrap_or_default();
        assert!(
            raw_disk.starts_with(b"vltrgzip"),
            "exported binary .prj must start with vltrgzip magic"
        );
        assert_eq!(&raw_disk[8..10], &[0x78, 0x01]);
        assert!(looks_like_vltrgzip(&raw_disk));

        // Verify raw stock ValueTree structure directly!
        let inflated_vt = zlib_decompress_vltrgzip(&raw_disk, PRJ_MAX_INFLATE_BYTES);
        assert!(inflated_vt.is_ok());
        if let Ok(vt_bytes) = inflated_vt {
            let tree = decode_value_tree(&vt_bytes, ValueTreeLimits::default());
            assert!(tree.is_ok());
            if let Ok(root) = tree {
                assert_eq!(root.tag, "ProjectData");
                assert_eq!(root.prop("versionNo"), Some(&VtVar::Int(3)));
                assert!(root.prop("projectBpm").is_some());
                assert!(root.prop("swingRate").is_some());
                assert!(matches!(root.prop("masterVolume"), Some(VtVar::Int(_))));
                assert_eq!(root.prop("bDaveSmithFilter"), Some(&VtVar::Bool(true)));
                assert_eq!(
                    root.prop("daveSmithRouteMode").and_then(VtVar::as_str),
                    Some("Master")
                );
                assert!(root.child("ArrangementData").is_some());
                assert!(root.child("RibbonData").is_some());
                assert!(root.child("MidiSettingData").is_some());
                let scene0 = root.child("SceneData0");
                assert!(scene0.is_some());
                if let Some(s0) = scene0 {
                    assert!(s0.child("PatternData0").is_some());
                    if let Some(p0) = s0.child("PatternData0") {
                        let steps_bin = p0.prop("Steps").and_then(VtVar::as_binary);
                        assert!(steps_bin.is_some());
                        if let Some(sb) = steps_bin {
                            let inflated_steps = zlib_decompress(sb, PRJ_MAX_INFLATE_BYTES);
                            assert_eq!(
                                inflated_steps.as_ref().map(Vec::len),
                                Ok(STOCK_STEPS_V3_BYTES)
                            );
                        }
                    }
                    let trk0 = s0.child("TrackData0");
                    assert!(trk0.is_some());
                    if let Some(t0) = trk0 {
                        assert!(t0.child("PlaybackData").is_some());
                        assert!(t0.child("AmpEnvelopeData").is_some());
                        assert!(t0.child("SequencerData").is_some());
                        assert!(t0.child("SliceData").is_some());
                        assert!(t0.child("InsertFx0").is_some());
                        assert!(t0.child("InsertFx1").is_some());
                        assert!(t0.child("SendData").is_some());
                        assert!(t0.child("LfoData").is_some());
                        assert!(t0.child("MidiTrackData").is_some());
                        assert!(t0.child("ScaleSetting").is_some());
                        assert_eq!(
                            t0.child("PlaybackData")
                                .and_then(|p| p.prop("audioSourceUrl"))
                                .and_then(VtVar::as_str),
                            Some("$Int0/%Smp/samples/kick.wav")
                        );
                        assert_eq!(
                            t0.child("InsertFx0")
                                .and_then(|fx| fx.prop("effectType"))
                                .and_then(VtVar::as_str),
                            Some("FxType_MultiModeFilter")
                        );
                    }
                }
            }
        }

        let imported = import_pioneer_prj(&bin_path);
        assert!(imported.is_ok(), "binary import failed: {imported:?}");
        if let Ok(m) = imported {
            assert_eq!(m.launch_mode(), LaunchMode::Exclusive);
            assert_eq!(m.project_name(), "BinaryClubSet");
            assert_eq!(m.bpm_x100(), 13_200);
            assert!(m.source_prj_bytes().is_some());
            assert_eq!(m.prophet6().owner, Prophet6Owner::Master);
            assert!(!m.prophet6().bypassed);
            assert_eq!(m.arranger().sections.len(), 1);
            assert_eq!(m.arranger().sections[0].bars, 8);
            let trk = m.track(RackId::ZERO, TrackId::ZERO);
            assert_eq!(trk.sample_id.as_deref(), Some("samples/kick.wav"));
            assert_eq!(trk.slice_markers, vec![0, 4410, 8820]);
            assert_eq!(
                trk.fx_slots[0].descriptor,
                Some(FxDescriptorId::STOCK_FILTER)
            );
            assert!((trk.fx_slots[0].params[1] - 0.625).abs() < 1e-4);
            let st0 = trk.pattern_or_default(0).steps[0];
            assert!(st0.active);
            assert!(st0.p_locks[2].is_some_and(|v| (v - 0.75).abs() < 1e-4));
        }

        // 2. Export & auto-detect re-import .sp16 PKWARE ZIP package
        let zip_path = dir.join("live_set.sp16");
        let zip_rep = export_pioneer_sp16_zip(&model, &zip_path, None);
        assert!(zip_rep.is_ok(), "sp16 zip export failed: {zip_rep:?}");

        let from_zip = import_pioneer_prj(&zip_path);
        assert!(from_zip.is_ok(), "sp16 zip import failed: {from_zip:?}");
        if let Ok(m) = from_zip {
            assert_eq!(m.launch_mode(), LaunchMode::Exclusive);
            assert_eq!(m.project_name(), "BinaryClubSet");
            assert!(m.source_prj_bytes().is_some());
            assert!(
                m.track(RackId::ZERO, TrackId::ZERO)
                    .pattern_or_default(0)
                    .steps[0]
                    .active
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn juce_compressed_int_honors_bit7_sign_bit_and_rejects_negative_counts() {
        let cases: &[i64] = &[
            0,
            1,
            -1,
            127,
            -127,
            128,
            -128,
            255,
            -255,
            256,
            -256,
            32_767,
            -32_768,
            65_535,
            -65_536,
            i32::MAX as i64,
            i32::MIN as i64,
        ];
        for &expected in cases {
            let mut buf = Vec::new();
            write_compressed_int(expected, &mut buf);
            if expected < 0 {
                assert_ne!(
                    buf[0] & 0x80,
                    0,
                    "negative {expected} must set bit 7 in header byte"
                );
            } else {
                assert_eq!(
                    buf[0] & 0x80,
                    0,
                    "non-negative {expected} must clear bit 7 in header byte"
                );
            }
            let mut dec = VtDecoder {
                data: &buf,
                pos: 0,
                limits: ValueTreeLimits::default(),
                total_nodes: 0,
                total_vars: 0,
            };
            assert_eq!(dec.read_compressed_int(), Ok(expected));
            assert_eq!(dec.pos, buf.len());
        }

        // Negative count in ValueTree header must be rejected cleanly.
        let mut bad = Vec::new();
        write_cstr("ProjectData", &mut bad);
        write_compressed_int(-5, &mut bad);
        assert!(matches!(
            decode_value_tree(&bad, ValueTreeLimits::default()),
            Err(PrjError::InvalidValueTree(_))
        ));
    }

    #[test]
    fn step_matrix_decodes_v1_112b_v2_184b_and_v3_152b_tolerantly() {
        let make_blob = |version_no: i32| -> Vec<u8> {
            let layout = StepLayout::for_version(version_no);
            let mut raw = vec![0u8; layout.blob_bytes()];
            // Initialize all 1024 records as empty
            for k in 0..(STOCK_TRACK_COUNT * STOCK_STEP_COUNT) {
                let base = k * layout.record_bytes;
                raw[base..base + 4].copy_from_slice(&STOCK_EMPTY_TRACK.to_le_bytes());
                raw[base + 4..base + 8].copy_from_slice(&STOCK_EMPTY_STEP.to_le_bytes());
                raw[base + 8..base + 12].copy_from_slice(&15i32.to_le_bytes());
                for s in 0..layout.main_words_in_file {
                    let w = StockLockWord::empty_for_slot(s.min(22)).pack();
                    let off = base + 12 + s * 4;
                    raw[off..off + 4].copy_from_slice(&w.to_le_bytes());
                }
                let fx_off = base + 12 + layout.main_words_in_file * 4;
                for f in 0..12 {
                    let w = StockLockWord::empty_for_slot(STOCK_FX_FIRST_SLOT + f).pack();
                    let off = fx_off + f * 4;
                    raw[off..off + 4].copy_from_slice(&w.to_le_bytes());
                }
            }
            // Program track 2, step 5 with pitch = -300 cents (-3 st), vel = 111, FX1 P1 = 0.5
            let k = 2 * STOCK_STEP_COUNT + 5;
            let base = k * layout.record_bytes;
            raw[base..base + 4].copy_from_slice(&2i32.to_le_bytes());
            raw[base + 4..base + 8].copy_from_slice(&5i32.to_le_bytes());
            raw[base + 8..base + 12].copy_from_slice(&11i32.to_le_bytes()); // Accent
            let w_pitch = StockLockWord::with_value(0, -300).pack();
            raw[base + 12..base + 16].copy_from_slice(&w_pitch.to_le_bytes());
            let w_vel = StockLockWord::with_value(4, 111).pack();
            raw[base + 12 + 4 * 4..base + 12 + 5 * 4].copy_from_slice(&w_vel.to_le_bytes());
            let fx_off = base + 12 + layout.main_words_in_file * 4;
            let w_fx = StockLockWord::with_value(STOCK_FX_FIRST_SLOT, 1_048_576).pack();
            raw[fx_off..fx_off + 4].copy_from_slice(&w_fx.to_le_bytes());
            zlib_compress(&raw)
        };

        for version_no in [1, 2, 3] {
            let blob = make_blob(version_no);
            let mut remaining = PRJ_MAX_INFLATE_BYTES;
            let decoded =
                decode_stock_steps_zlib(&blob, version_no, &mut remaining, PRJ_MAX_INFLATE_BYTES);
            assert!(decoded.is_ok(), "version {version_no} decode failed");
            if let Ok(recs) = decoded {
                let rec = &recs[2 * STOCK_STEP_COUNT + 5];
                assert_eq!(rec.trigger, 2);
                assert_eq!(rec.value2, 5);
                assert_eq!(rec.type_flags, 11);
                assert_eq!(rec.slots[0].value22, -300);
                assert_eq!(rec.slots[4].value22, 111);
                assert_eq!(rec.slots[STOCK_FX_FIRST_SLOT].value22, 1_048_576);
            }
        }
    }

    #[test]
    fn tpkg_and_scn_packages_verify_uid_spid_and_extract_wav_aiff_flac_samples() {
        let dir = temp_prj_dir("tpkg_scn_extract");
        assert!(fs::create_dir_all(dir.join("samples")).is_ok());

        let kick_wav = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00TESTKICK".to_vec();
        let hat_aiff = b"FORM\x00\x00\x00\x18AIFFTESTHAT".to_vec();
        let pad_flac = b"fLaC\x00\x00\x00\x22TESTPAD".to_vec();
        assert!(fs::write(dir.join("samples/kick.wav"), &kick_wav).is_ok());
        assert!(fs::write(dir.join("samples/hat.aiff"), &hat_aiff).is_ok());
        assert!(fs::write(dir.join("samples/pad.flac"), &pad_flac).is_ok());

        let mut model = AppModel::new();
        model.dispatch(Command::SetProjectName("ClubTour".to_owned()));
        model.dispatch(Command::SetTrackSample {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            sample_id: Some("samples/kick.wav".to_owned()),
        });
        model.dispatch(Command::SetTrackSample {
            rack: RackId::ZERO,
            track: TrackId::from_const(1),
            sample_id: Some("samples/hat.aiff".to_owned()),
        });
        model.dispatch(Command::SetTrackSample {
            rack: RackId::ZERO,
            track: TrackId::from_const(2),
            sample_id: Some("samples/pad.flac".to_owned()),
        });

        // 1. Export real stock `.scn` scene package (includes `uid.spid` + flat samples + `$Int0/%Tmp/` URLs)
        let scn_path = dir.join("Scene01.scn");
        let scn_rep = export_pioneer_tpkg_zip(&model, &scn_path, Some(&dir), Some(0));
        assert!(scn_rep.is_ok(), "export .scn failed: {scn_rep:?}");

        let imported = import_pioneer_package(&scn_path, PRJ_MAX_INFLATE_BYTES);
        assert!(imported.is_ok(), "import .scn failed: {imported:?}");
        if let Ok(rep) = imported {
            assert!(rep.is_scene_package, "uid.spid must mark is_scene_package");
            assert_eq!(rep.project_entry_name.as_deref(), Some("ClubTour.prj"));
            assert_eq!(rep.extracted_samples.len(), 3);
            assert!(rep
                .extracted_samples
                .iter()
                .any(|(n, b)| n == "kick.wav" && b == &kick_wav));
            assert!(rep
                .extracted_samples
                .iter()
                .any(|(n, b)| n == "hat.aiff" && b == &hat_aiff));
            assert!(rep
                .extracted_samples
                .iter()
                .any(|(n, b)| n == "pad.flac" && b == &pad_flac));
            // `$Int0/%Tmp/kick.wav` normalized cleanly to `"kick.wav"` matching flat ZIP entry!
            assert_eq!(
                rep.model
                    .track(RackId::ZERO, TrackId::ZERO)
                    .sample_id
                    .as_deref(),
                Some("kick.wav")
            );
        }

        // 2. Also verify `$/tmp/` URLs in external stock `.tpkg` ZIPs normalize cleanly.
        assert_eq!(
            normalize_stock_audio_url("$/tmp/snare_808.wav"),
            Ok(Some("snare_808.wav".to_owned()))
        );
        assert_eq!(
            normalize_stock_audio_url("$Int0/%Tmp/clap.aiff"),
            Ok(Some("clap.aiff".to_owned()))
        );
        assert_eq!(
            normalize_stock_audio_url("$Int0/%Smp/Factory/Kick.wav"),
            Ok(Some("Factory/Kick.wav".to_owned()))
        );
        assert_eq!(
            normalize_stock_audio_url("$Int0/%Tmp/../../etc/passwd"),
            Err(PrjError::PathTraversal)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn value_tree_decoder_blocks_plg_p0_16_node_bomb() {
        let mut root = ValueTreeNode::new("ProjectData");
        for i in 0..20 {
            root.add_child(ValueTreeNode::new(format!("Child{i}")));
        }
        let encoded = encode_value_tree(&root);
        assert!(encoded.is_ok());
        if let Ok(bytes) = encoded {
            let tight = ValueTreeLimits {
                max_total_nodes: 5,
                ..ValueTreeLimits::default()
            };
            assert!(matches!(
                decode_value_tree(&bytes, tight),
                Err(PrjError::InvalidValueTree(_))
            ));
        }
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
    fn empty_stock_scene_pattern_preserves_length_and_mirrors_track_pattern_length() {
        let mut node = ValueTreeNode::new("PatternData0");
        node.set_prop("Length", VtVar::Int(24));
        let records = vec![StockStepRecord::empty(); STOCK_TRACK_COUNT * STOCK_STEP_COUNT];
        node.set_prop("Steps", VtVar::Binary(encode_stock_steps_zlib(&records)));
        let mut rack = RackModel::new(0);
        let mut remaining = PRJ_MAX_INFLATE_BYTES;
        assert!(parse_stock_scene_pattern_node(
            &node,
            0,
            &mut rack,
            3,
            &mut remaining,
            PRJ_MAX_INFLATE_BYTES,
        )
        .is_ok());
        for trk in &rack.tracks {
            assert_eq!(trk.pattern_length, 24);
            let pat = trk.pattern(0);
            assert!(pat.is_some(), "empty pattern metadata must be preserved");
            if let Some(pat) = pat {
                assert_eq!(pat.length, 24);
                assert_eq!(pat.active_step_count(), 0);
            }
        }

        let mut track_node = ValueTreeNode::new("TrackData0");
        let mut pat_node = ValueTreeNode::new("PatternData0");
        pat_node.set_prop("length", VtVar::Int(24));
        track_node.add_child(pat_node);
        let mut trk = TrackModel::new(0);
        assert!(parse_vt_track_node(&track_node, &mut trk, 0).is_ok());
        assert_eq!(trk.pattern_length, 24);
        assert_eq!(trk.pattern(0).map(|p| p.length), Some(24));
    }

    #[test]
    fn default_empty_pattern_child_preserves_custom_track_pattern_length() {
        let mut trk = TrackModel::new(0);
        trk.pattern_length = 12;
        let mut track_node = ValueTreeNode::new("TrackData0");
        track_node.add_child(ValueTreeNode::new("PatternData0"));
        assert!(parse_vt_track_node(&track_node, &mut trk, 0).is_ok());
        assert_eq!(trk.pattern_length, 12);

        let mut explicit_node = ValueTreeNode::new("PatternData1");
        explicit_node.set_prop("Length", VtVar::Int(32));
        let mut track_node2 = ValueTreeNode::new("TrackData0");
        track_node2.add_child(explicit_node);
        assert!(parse_vt_track_node(&track_node2, &mut trk, 0).is_ok());
        assert_eq!(trk.pattern_length, 12);
        assert!(parse_vt_track_node(&track_node2, &mut trk, 1).is_ok());
        assert_eq!(trk.pattern_length, 32);
    }

    #[test]
    fn import_rejects_traversal_bad_header_bad_utf8_and_inflate_cap() {
        let dir = temp_prj_dir("security");
        assert!(fs::create_dir_all(&dir).is_ok());

        assert_eq!(
            import_pioneer_prj(Path::new("../escape.prj")).err(),
            Some(PrjError::PathTraversal)
        );
        assert_eq!(
            import_pioneer_prj(Path::new("/dev/mmcblk0")).err(),
            Some(PrjError::PathTraversal)
        );

        let prj = dir.join("project.prj");
        assert!(fs::write(&prj, b"NOT_A_PRJ\nname=bad\n").is_ok());
        assert_eq!(
            import_pioneer_prj(&dir).err(),
            Some(PrjError::InvalidHeader)
        );

        assert!(fs::write(&prj, [0xFFu8, 0xFE, 0x00, 0x80]).is_ok());
        assert_eq!(import_pioneer_prj(&dir).err(), Some(PrjError::InvalidUtf8));

        let payload = format!("{PRJ_HEADER_MAGIC}\nname={}\n", "A".repeat(2048));
        assert!(fs::write(&prj, payload.as_bytes()).is_ok());
        assert!(matches!(
            import_pioneer_prj_with_limit(&dir, 256),
            Err(PrjError::InflateCapExceeded { limit: 256, .. })
        ));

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

    #[cfg(unix)]
    #[test]
    fn export_rejects_intermediate_symlink_sample_directories() {
        let dir = temp_prj_dir("intermediate_symlink");
        assert!(fs::create_dir_all(dir.join("real")).is_ok());
        assert!(fs::write(dir.join("real/kick.wav"), b"RIFF-test").is_ok());
        let link = dir.join("link");
        assert!(std::os::unix::fs::symlink(dir.join("real"), &link).is_ok());
        let mut model = AppModel::new();
        model.dispatch(Command::SetTrackSample {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            sample_id: Some("link/kick.wav".to_owned()),
        });
        let tpkg_out = dir.join("out.tpkg");
        assert!(matches!(
            export_pioneer_tpkg_zip(&model, &tpkg_out, Some(&dir), None),
            Err(PrjError::PathTraversal)
        ));
        let sp16_out = dir.join("out.sp16");
        assert!(matches!(
            export_pioneer_sp16_zip(&model, &sp16_out, Some(&dir)),
            Err(PrjError::PathTraversal)
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn nested_step_and_section_blobs_share_cumulative_inflate_budget() {
        let mut remaining_steps = 10usize;
        let first_steps = [0u8; 6];
        assert!(decode_stock_steps_zlib(
            &first_steps,
            3,
            &mut remaining_steps,
            PRJ_MAX_INFLATE_BYTES
        )
        .is_ok());
        assert_eq!(remaining_steps, 4);
        let second_steps = [0u8; 5];
        assert!(matches!(
            decode_stock_steps_zlib(
                &second_steps,
                3,
                &mut remaining_steps,
                PRJ_MAX_INFLATE_BYTES
            ),
            Err(PrjError::InflateCapExceeded { .. })
        ));

        let mut remaining_sections = 12usize;
        let first_sections = [0u8; 8];
        assert!(decode_stock_sections_zlib(
            &first_sections,
            1,
            &mut remaining_sections,
            PRJ_MAX_INFLATE_BYTES
        )
        .is_ok());
        assert_eq!(remaining_sections, 4);
        let second_sections = [0u8; 8];
        assert!(matches!(
            decode_stock_sections_zlib(
                &second_sections,
                1,
                &mut remaining_sections,
                PRJ_MAX_INFLATE_BYTES
            ),
            Err(PrjError::InflateCapExceeded { .. })
        ));
    }

    #[test]
    fn package_decode_enforces_cumulative_budget_across_entries_spid_and_prj() {
        let dir = temp_prj_dir("cumulative_budget");
        assert!(fs::create_dir_all(&dir).is_ok());
        let mut model = AppModel::new();
        model.dispatch(Command::ToggleStep {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            step: 0,
        });
        let scn_path = dir.join("Scene01.scn");
        assert!(export_pioneer_tpkg_zip(&model, &scn_path, None, Some(0)).is_ok());
        let Ok(raw) = fs::read(&scn_path) else {
            return;
        };
        let Ok(entries) = read_zip(
            &raw,
            ZipLimits {
                max_entries: DEFAULT_MAX_ZIP_ENTRIES,
                max_total_uncompressed: PRJ_MAX_INFLATE_BYTES,
            },
        ) else {
            return;
        };
        let entry_total: usize = entries.iter().map(|e| e.data.len()).sum();
        let Some(spid) = entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(STOCK_SCENE_PACK_ID_ENTRY))
        else {
            return;
        };
        let Ok(spid_raw) = zlib_decompress_vltrgzip(&spid.data, PRJ_MAX_INFLATE_BYTES) else {
            return;
        };
        let limit = entry_total.saturating_add(spid_raw.len()).saturating_add(1);
        assert!(matches!(
            decode_pioneer_package_bytes(&raw, limit),
            Err(PrjError::InflateCapExceeded { .. })
        ));
        assert!(decode_pioneer_package_bytes(&raw, PRJ_MAX_INFLATE_BYTES).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}
