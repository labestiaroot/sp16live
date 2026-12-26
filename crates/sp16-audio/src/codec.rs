//! Triple-SSI ALSA `CodecGroup` enforcing **`RED-09` slave-first `Drop` order**
//! and unlinked card-name-only stream management (all 5 PCM streams stay unlinked).
//!
//! Mandatory teardown order (enforced structurally by Rust field drop order):
//! 1. `hw:ak4452audio,1c` (SSI3 slave capture — FilterReturn)
//! 2. `hw:ak4452audio,1p` (SSI3 slave playback — FilterSend)
//! 3. `hw:ak4452audio,0c` (SSI2 master capture — Line In)
//! 4. `hw:ak4452audio,0p` (SSI2 master playback — Phones)
//! 5. `hw:ak4458audio,0p` (SSI1 16ch TDM256 playback — Main / Out 3-8)

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use sp16_hal_sys::alsa_teardown_order;

/// Canonical Triple-SSI ALSA stream names (opened strictly by ALSA card name, never numeric index).
pub const STREAM_AK4458_0_PLAYBACK: &str = "hw:ak4458audio,0p";
pub const STREAM_AK4452_0_PLAYBACK: &str = "hw:ak4452audio,0p";
pub const STREAM_AK4452_0_CAPTURE: &str = "hw:ak4452audio,0c";
pub const STREAM_AK4452_1_PLAYBACK: &str = "hw:ak4452audio,1p";
pub const STREAM_AK4452_1_CAPTURE: &str = "hw:ak4452audio,1c";

/// Canonical master-first open sequence (SSI2 master always opened before SSI3 slave, unlinked).
pub const TRIPLE_SSI_OPEN_ORDER: [&str; 5] = [
    STREAM_AK4458_0_PLAYBACK,
    STREAM_AK4452_0_PLAYBACK,
    STREAM_AK4452_0_CAPTURE,
    STREAM_AK4452_1_PLAYBACK,
    STREAM_AK4452_1_CAPTURE,
];

/// Canonical `RED-09` slave-first teardown sequence.
pub const RED_09_TEARDOWN_ORDER: [&str; 5] = [
    STREAM_AK4452_1_CAPTURE,
    STREAM_AK4452_1_PLAYBACK,
    STREAM_AK4452_0_CAPTURE,
    STREAM_AK4452_0_PLAYBACK,
    STREAM_AK4458_0_PLAYBACK,
];

/// Direction of a Triple-SSI ALSA PCM stream.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum StreamDirection {
    Playback,
    Capture,
}

/// Verified hardware stream specification for each of the 5 unlinked Triple-SSI PCM streams.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct AlsaStreamSpec {
    pub stream_id: &'static str,
    pub card_device: &'static str,
    pub direction: StreamDirection,
    pub channels: u16,
    pub sample_rate_hz: u32,
    pub period_frames: u32,
    pub periods: u32,
}

/// Error returned if a Triple-SSI backend fails to open a stream or violates `RED-09`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum CodecError {
    InvalidCardName(&'static str),
    OpenFailed(&'static str),
    HalOrderMismatch,
}

/// Backend interface for opening and closing unlinked Triple-SSI ALSA streams.
///
/// Notice there is intentionally **NO stream-linking method**: Triple-SSI PCM
/// streams are architecturally guaranteed to remain unlinked.
pub trait CodecBackend {
    fn open_stream(&self, spec: AlsaStreamSpec) -> Result<(), CodecError>;
    fn close_stream(&self, stream_id: &'static str);
}

/// Validate that a stream device name uses a symbolic ALSA card name (never numeric `hw:0,0`).
pub fn is_valid_symbolic_alsa_device(device: &str) -> bool {
    let Some(rest) = device.strip_prefix("hw:") else {
        return false;
    };
    let Some(first_byte) = rest.as_bytes().first() else {
        return false;
    };
    first_byte.is_ascii_alphabetic()
}

/// Lock-free atomic recorder backend for deterministic `RED-09` drop-order verification.
#[derive(Debug)]
pub struct RecordingCodecBackend {
    opened_len: AtomicUsize,
    opened: [AtomicUsize; 8],
    closed_len: AtomicUsize,
    closed: [AtomicUsize; 8],
    fail_on_stream: Option<&'static str>,
}

const STREAM_TABLE: [&str; 5] = [
    STREAM_AK4458_0_PLAYBACK,
    STREAM_AK4452_0_PLAYBACK,
    STREAM_AK4452_0_CAPTURE,
    STREAM_AK4452_1_PLAYBACK,
    STREAM_AK4452_1_CAPTURE,
];

fn encode_stream_code(stream_id: &'static str) -> usize {
    for (idx, &name) in STREAM_TABLE.iter().enumerate() {
        if name == stream_id {
            return idx + 1;
        }
    }
    0
}

fn decode_stream_code(code: usize) -> Option<&'static str> {
    if code == 0 || code > STREAM_TABLE.len() {
        None
    } else {
        Some(STREAM_TABLE[code - 1])
    }
}

impl RecordingCodecBackend {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            opened_len: AtomicUsize::new(0),
            opened: core::array::from_fn(|_| AtomicUsize::new(0)),
            closed_len: AtomicUsize::new(0),
            closed: core::array::from_fn(|_| AtomicUsize::new(0)),
            fail_on_stream: None,
        })
    }

    pub fn failing_on(stream_id: &'static str) -> Arc<Self> {
        Arc::new(Self {
            opened_len: AtomicUsize::new(0),
            opened: core::array::from_fn(|_| AtomicUsize::new(0)),
            closed_len: AtomicUsize::new(0),
            closed: core::array::from_fn(|_| AtomicUsize::new(0)),
            fail_on_stream: Some(stream_id),
        })
    }

    pub fn opened_sequence(&self) -> Vec<&'static str> {
        let len = self
            .opened_len
            .load(Ordering::Acquire)
            .min(self.opened.len());
        let mut out = Vec::with_capacity(len);
        for slot in self.opened.iter().take(len) {
            if let Some(name) = decode_stream_code(slot.load(Ordering::Acquire)) {
                out.push(name);
            }
        }
        out
    }

    pub fn closed_sequence(&self) -> Vec<&'static str> {
        let len = self
            .closed_len
            .load(Ordering::Acquire)
            .min(self.closed.len());
        let mut out = Vec::with_capacity(len);
        for slot in self.closed.iter().take(len) {
            if let Some(name) = decode_stream_code(slot.load(Ordering::Acquire)) {
                out.push(name);
            }
        }
        out
    }
}

impl CodecBackend for Arc<RecordingCodecBackend> {
    fn open_stream(&self, spec: AlsaStreamSpec) -> Result<(), CodecError> {
        if !is_valid_symbolic_alsa_device(spec.card_device) {
            return Err(CodecError::InvalidCardName(spec.card_device));
        }
        if self.fail_on_stream == Some(spec.stream_id) {
            return Err(CodecError::OpenFailed(spec.stream_id));
        }
        let idx = self.opened_len.fetch_add(1, Ordering::AcqRel);
        if idx < self.opened.len() {
            self.opened[idx].store(encode_stream_code(spec.stream_id), Ordering::Release);
        }
        Ok(())
    }

    fn close_stream(&self, stream_id: &'static str) {
        let idx = self.closed_len.fetch_add(1, Ordering::AcqRel);
        if idx < self.closed.len() {
            self.closed[idx].store(encode_stream_code(stream_id), Ordering::Release);
        }
    }
}

/// Owned handle to a single open Triple-SSI stream that closes automatically on `Drop`.
#[derive(Debug)]
struct CodecStreamHandle<B: CodecBackend> {
    stream_id: &'static str,
    spec: AlsaStreamSpec,
    backend: B,
}

impl<B: CodecBackend> CodecStreamHandle<B> {
    fn open(backend: B, spec: AlsaStreamSpec) -> Result<Self, CodecError> {
        if !is_valid_symbolic_alsa_device(spec.card_device) {
            return Err(CodecError::InvalidCardName(spec.card_device));
        }
        backend.open_stream(spec)?;
        Ok(Self {
            stream_id: spec.stream_id,
            spec,
            backend,
        })
    }
}

impl<B: CodecBackend> Drop for CodecStreamHandle<B> {
    fn drop(&mut self) {
        self.backend.close_stream(self.stream_id);
    }
}

/// Owner of all 5 unlinked Triple-SSI ALSA streams.
///
/// Field declaration order structurally guarantees **`RED-09` slave-first `Drop` order**:
/// `ak4452,1c -> ak4452,1p -> ak4452,0c -> ak4452,0p -> ak4458,0p`.
#[derive(Debug)]
pub struct CodecGroup<B: CodecBackend> {
    // DO NOT REORDER FIELDS: Rust drops struct fields strictly top-to-bottom (`RED-09`).
    ak4452_1_capture: CodecStreamHandle<B>,
    ak4452_1_playback: CodecStreamHandle<B>,
    ak4452_0_capture: CodecStreamHandle<B>,
    ak4452_0_playback: CodecStreamHandle<B>,
    ak4458_0_playback: CodecStreamHandle<B>,
}

impl<B: CodecBackend + Clone> CodecGroup<B> {
    /// Open all 5 Triple-SSI ALSA streams unlinked in master-first order (`SSI1`, `SSI2`, `SSI3`).
    ///
    /// If any later open fails, Rust drops already-opened locals in reverse LIFO order,
    /// which is ALSO slave-first (`RED-09` safe on partial-open failure!).
    pub fn open(backend: B, period_frames: u32) -> Result<Self, CodecError> {
        if alsa_teardown_order() != RED_09_TEARDOWN_ORDER {
            return Err(CodecError::HalOrderMismatch);
        }

        let period = period_frames.clamp(32, 2048);

        let ak4458_0_playback = CodecStreamHandle::open(
            backend.clone(),
            AlsaStreamSpec {
                stream_id: STREAM_AK4458_0_PLAYBACK,
                card_device: "hw:ak4458audio,0",
                direction: StreamDirection::Playback,
                channels: 16,
                sample_rate_hz: 44_100,
                period_frames: period,
                periods: 2,
            },
        )?;

        let ak4452_0_playback = CodecStreamHandle::open(
            backend.clone(),
            AlsaStreamSpec {
                stream_id: STREAM_AK4452_0_PLAYBACK,
                card_device: "hw:ak4452audio,0",
                direction: StreamDirection::Playback,
                channels: 2,
                sample_rate_hz: 44_100,
                period_frames: period,
                periods: 4,
            },
        )?;

        let ak4452_0_capture = CodecStreamHandle::open(
            backend.clone(),
            AlsaStreamSpec {
                stream_id: STREAM_AK4452_0_CAPTURE,
                card_device: "hw:ak4452audio,0",
                direction: StreamDirection::Capture,
                channels: 2,
                sample_rate_hz: 44_100,
                period_frames: period,
                periods: 4,
            },
        )?;

        let ak4452_1_playback = CodecStreamHandle::open(
            backend.clone(),
            AlsaStreamSpec {
                stream_id: STREAM_AK4452_1_PLAYBACK,
                card_device: "hw:ak4452audio,1",
                direction: StreamDirection::Playback,
                channels: 2,
                sample_rate_hz: 44_100,
                period_frames: period,
                periods: 4,
            },
        )?;

        let ak4452_1_capture = CodecStreamHandle::open(
            backend,
            AlsaStreamSpec {
                stream_id: STREAM_AK4452_1_CAPTURE,
                card_device: "hw:ak4452audio,1",
                direction: StreamDirection::Capture,
                channels: 2,
                sample_rate_hz: 44_100,
                period_frames: period,
                periods: 4,
            },
        )?;

        Ok(Self {
            ak4452_1_capture,
            ak4452_1_playback,
            ak4452_0_capture,
            ak4452_0_playback,
            ak4458_0_playback,
        })
    }
}

impl<B: CodecBackend> CodecGroup<B> {
    /// Return the 5 stream specs in mandatory `RED-09` slave-first teardown order.
    pub fn specs_in_teardown_order(&self) -> [AlsaStreamSpec; 5] {
        [
            self.ak4452_1_capture.spec,
            self.ak4452_1_playback.spec,
            self.ak4452_0_capture.spec,
            self.ak4452_0_playback.spec,
            self.ak4458_0_playback.spec,
        ]
    }
}
