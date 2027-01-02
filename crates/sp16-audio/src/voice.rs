//! Fixed-size 64-voice `GlobalVoicePool` (`PRD §3.2`, `INV-V3-12`, `INV-V3-13`) with:
//! - Block-level ARMv7 NEON `Hermite4` & 16-tap Kaiser `Sinc16` resampling (`sp16_dsp::HermiteSamplerVoice`)
//! - 64-slice `trigger_region(start, end, loop_start, mode, pitch, vel)` + `OneShot`/`Loop`/`Reverse`/`ReverseLoop`/`PingPong`
//! - Real-time `StretchMode::{Off, Wsola, Pvoc}` backed by pre-allocated `WsolaStretcher`/`PvocStretcher` pools (0 RT allocs)
//! - Persistent `MemoryBudget` retention (`SampleBuffer::with_budget_guard` / `try_with_budget` / `try_with_arc_budget`)
//! - Precomputed `WaveformPeak` overview peaks for UI rendering
//! - Per-Rack isolated `ChokeGroup` (`1..=8`) and 4-tier anti-click voice stealing with `fade_out_16` dying tails.

use std::sync::Arc;

use sp16_core::{BudgetError, BudgetGuard, BudgetPool, MemoryBudget, RackId, TrackId};
use sp16_dsp::{
    compute_overview_peaks, scrub_f32, scrub_stereo_block, AhdsrEnvelope, AhdsrParams, AhdsrStage,
    HermiteSamplerVoice, PlaybackMode, PvocStretcher, SamplerQuality, SvfFilter, SvfMode,
    WaveformPeak, WsolaStretcher, BLOCK_FRAMES, SAMPLE_RATE_F32,
};

use crate::rack_cell::{OwnedBudgetGuard, RackCell};

/// Global polyphony ceiling across all `16x16` Racks x Tracks.
pub const GLOBAL_VOICE_COUNT: usize = 64;

/// Fixed pool of 16-sample anti-click dying tails for stolen voices (zero heap).
pub const DYING_TAIL_COUNT: usize = 16;

/// Maximum pre-loaded sample buffers addressable by `sample_slot` (`0..=255` track slots
/// plus dedicated `256` preview-audition slot so preview never collides with Rack 16 Track 16).
pub const MAX_SAMPLE_SLOTS: usize = 257;

/// Maximum valid per-rack choke group (`0` = disabled, `1..=8` = isolated per rack).
pub const MAX_CHOKE_GROUP: u8 = 8;

/// Pre-allocated simultaneous WSOLA / Phase-Vocoder time-stretch voices (0 RT heap allocs).
pub const MAX_STRETCH_VOICES: usize = 8;

/// Default number of overview waveform bins computed when `with_overview_peaks` is invoked.
pub const DEFAULT_OVERVIEW_BINS: usize = 256;

/// Real-time sample time-stretch mode per Track/Voice.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum StretchMode {
    /// Standard varispeed playback (`Hermite4` or `Sinc16` block NEON resampling).
    #[default]
    Off = 0,
    /// Waveform-Similarity Overlap-Add stereo time-stretcher (`0.25x..4.0x`).
    Wsola = 1,
    /// 1024-pt Identity-Phase-Locking Phase Vocoder for Master Tempo / polyphonic loops.
    Pvoc = 2,
    /// Pitch-preserving tempo lock (Master Tempo) via WSOLA/PVoc.
    MasterTempo = 3,
}

impl StretchMode {
    #[inline]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Wsola,
            2 => Self::Pvoc,
            3 => Self::MasterTempo,
            _ => Self::Off,
        }
    }
}

/// Slice / sample playback region bounds (`[start_frame, end_frame)` + independent `loop_start`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct SliceRegion {
    pub start_frame: usize,
    pub end_frame: usize,
    pub loop_start: usize,
}

impl SliceRegion {
    /// Full-sample default region (clamped against actual `sample_len` at trigger time).
    pub const FULL: Self = Self {
        start_frame: 0,
        end_frame: usize::MAX,
        loop_start: 0,
    };

    #[inline]
    pub const fn new(start_frame: usize, end_frame: usize, loop_start: usize) -> Self {
        Self {
            start_frame,
            end_frame,
            loop_start,
        }
    }

    /// Resolve `[start, end)` and `loop_start` clamped against `sample_len`.
    #[inline]
    pub fn clamp_to_len(self, sample_len: usize) -> Option<(usize, usize, usize)> {
        if sample_len == 0 {
            return None;
        }
        let end = self.end_frame.min(sample_len);
        if end == 0 {
            return None;
        }
        let start = self.start_frame.min(end.saturating_sub(1));
        if start >= end {
            return None;
        }
        let ls = self.loop_start.clamp(start, end - 1);
        Some((start, end, ls))
    }
}

impl Default for SliceRegion {
    fn default() -> Self {
        Self::FULL
    }
}

#[derive(Debug)]
enum SampleBudgetHold {
    Static(BudgetGuard<'static>),
    Owned(OwnedBudgetGuard),
}

impl SampleBudgetHold {
    #[inline]
    fn bytes(&self) -> usize {
        match self {
            Self::Static(g) => g.bytes(),
            Self::Owned(g) => g.bytes(),
        }
    }

    #[inline]
    fn pool(&self) -> BudgetPool {
        match self {
            Self::Static(g) => g.pool(),
            Self::Owned(g) => g.pool(),
        }
    }
}

/// Immutable pre-loaded stereo sample asset (allocated strictly off-RT) with optional
/// persistent `MemoryBudget` guard retention, precomputed `WaveformPeak` overview,
/// and optional Core 1 [`crate::disk_streamer::DiskStreamer`] for `>= 60 s` streaming past the RAM head.
#[derive(Clone, Debug)]
pub struct SampleBuffer {
    left: Box<[f32]>,
    right: Box<[f32]>,
    total_frames: usize,
    overview_peaks: Arc<[WaveformPeak]>,
    budget_guard: Option<Arc<SampleBudgetHold>>,
    disk_streamer: Option<Arc<crate::disk_streamer::DiskStreamer>>,
}

impl SampleBuffer {
    /// Create a mono sample asset duplicated cleanly to L/R slices (off-RT).
    pub fn from_mono(samples: &[f32]) -> Self {
        let mut clean = Vec::with_capacity(samples.len());
        for &s in samples {
            clean.push(scrub_f32(s));
        }
        let len = clean.len();
        let left = clean.clone().into_boxed_slice();
        let right = clean.into_boxed_slice();
        Self {
            left,
            right,
            total_frames: len,
            overview_peaks: Arc::from([]),
            budget_guard: None,
            disk_streamer: None,
        }
    }

    /// Create a stereo sample asset truncated to the shorter channel length (off-RT).
    pub fn from_stereo(left_src: &[f32], right_src: &[f32]) -> Self {
        let len = left_src.len().min(right_src.len());
        let mut left = Vec::with_capacity(len);
        let mut right = Vec::with_capacity(len);
        for i in 0..len {
            left.push(scrub_f32(left_src[i]));
            right.push(scrub_f32(right_src[i]));
        }
        Self {
            left: left.into_boxed_slice(),
            right: right.into_boxed_slice(),
            total_frames: len,
            overview_peaks: Arc::from([]),
            budget_guard: None,
            disk_streamer: None,
        }
    }

    /// Attach a Core 1 [`crate::disk_streamer::DiskStreamer`] so playback seamlessly continues
    /// from `StreamRing` past this buffer's zero-latency RAM pre-roll head (`>= 60 s` assets).
    pub fn with_disk_streamer(mut self, streamer: Arc<crate::disk_streamer::DiskStreamer>) -> Self {
        self.total_frames = streamer.total_frames().max(self.left.len());
        self.disk_streamer = Some(streamer);
        self
    }

    /// Returns `true` when this sample streams beyond its RAM pre-roll head via `DiskStreamer`.
    #[inline]
    pub fn is_disk_streamed(&self) -> bool {
        self.disk_streamer.is_some()
    }

    /// Attached Core 1 `DiskStreamer`, if any.
    #[inline]
    pub fn disk_streamer(&self) -> Option<&Arc<crate::disk_streamer::DiskStreamer>> {
        self.disk_streamer.as_ref()
    }

    /// Number of stereo frames resident in the zero-latency RAM pre-roll head.
    #[inline]
    pub fn head_len(&self) -> usize {
        self.left.len()
    }

    /// Total logical length in stereo frames (full streamed file length if disk-streamed).
    #[inline]
    pub const fn total_frames(&self) -> usize {
        self.total_frames
    }

    /// Exact resident PCM byte footprint of this stereo `f32` sample buffer (RAM head only).
    #[inline]
    pub fn resident_bytes(&self) -> usize {
        (self.left.len().saturating_add(self.right.len()))
            .saturating_mul(core::mem::size_of::<f32>())
    }

    /// Attach a persistent `sp16_core::BudgetGuard<'static>` so `MemoryBudget` tracks
    /// real resident sample bytes until the final reference to this `SampleBuffer` drops.
    pub fn with_budget_guard(mut self, guard: BudgetGuard<'static>) -> Self {
        self.budget_guard = Some(Arc::new(SampleBudgetHold::Static(guard)));
        self
    }

    /// Reserve `self.resident_bytes()` in `BudgetPool::SamplePool` against a `'static`
    /// `MemoryBudget` and retain the resulting `BudgetGuard` inside this `SampleBuffer`.
    pub fn try_with_budget(self, budget: &'static MemoryBudget) -> Result<Self, BudgetError> {
        let bytes = self.resident_bytes();
        let guard = budget.try_reserve(BudgetPool::SamplePool, bytes)?;
        Ok(self.with_budget_guard(guard))
    }

    /// Reserve `self.resident_bytes()` in `BudgetPool::SamplePool` against an `Arc<MemoryBudget>`
    /// and retain an [`OwnedBudgetGuard`] that releases automatically when this buffer drops.
    pub fn try_with_arc_budget(mut self, budget: Arc<MemoryBudget>) -> Result<Self, BudgetError> {
        let bytes = self.resident_bytes();
        let guard = OwnedBudgetGuard::try_reserve(budget, BudgetPool::SamplePool, bytes)?;
        self.budget_guard = Some(Arc::new(SampleBudgetHold::Owned(guard)));
        Ok(self)
    }

    /// Number of bytes currently retained against `MemoryBudget` (`0` if unbudgeted).
    #[inline]
    pub fn budgeted_bytes(&self) -> usize {
        self.budget_guard.as_ref().map_or(0, |g| g.bytes())
    }

    /// Pool against which this buffer is currently charged, if any.
    #[inline]
    pub fn budget_pool(&self) -> Option<BudgetPool> {
        self.budget_guard.as_ref().map(|g| g.pool())
    }

    /// Precompute waveform overview min/max peaks via `sp16_dsp::compute_overview_peaks` (off-RT).
    pub fn with_overview_peaks(mut self, num_bins: usize) -> Self {
        let bins = num_bins.clamp(1, 2048);
        let mut peaks = vec![WaveformPeak::default(); bins];
        let written = compute_overview_peaks(&self.left, &mut peaks);
        peaks.truncate(written);
        self.overview_peaks = Arc::from(peaks.into_boxed_slice());
        self
    }

    /// Precomputed waveform overview peaks (empty unless `with_overview_peaks` was called).
    #[inline]
    pub fn overview_peaks(&self) -> &[WaveformPeak] {
        &self.overview_peaks
    }

    /// Logical sample length in frames (full streamed file length when disk-streamed).
    #[inline]
    pub const fn len(&self) -> usize {
        self.total_frames
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.total_frames == 0
    }

    #[inline]
    pub fn left(&self) -> &[f32] {
        &self.left
    }

    #[inline]
    pub fn right(&self) -> &[f32] {
        &self.right
    }
}

/// Fixed 257-slot sample library read lock-free by `GlobalVoicePool`.
#[derive(Clone, Debug)]
pub struct SampleBank {
    slots: Box<[Option<SampleBuffer>]>,
}

impl SampleBank {
    pub fn new() -> Self {
        let mut slots = Vec::with_capacity(MAX_SAMPLE_SLOTS);
        for _ in 0..MAX_SAMPLE_SLOTS {
            slots.push(None);
        }
        Self {
            slots: slots.into_boxed_slice(),
        }
    }

    /// Register or replace a pre-loaded sample buffer at `slot` (off-RT).
    pub fn insert(&mut self, slot: u16, sample: SampleBuffer) -> bool {
        let idx = usize::from(slot);
        if idx < self.slots.len() {
            self.slots[idx] = Some(sample);
            true
        } else {
            false
        }
    }

    /// Replace a sample buffer at `slot`, returning any previous `SampleBuffer` without
    /// dropping it inline (enables zero-drop RT retirement on Core 3!).
    pub fn replace(
        &mut self,
        slot: u16,
        sample: SampleBuffer,
    ) -> Result<Option<SampleBuffer>, SampleBuffer> {
        let idx = usize::from(slot);
        if idx < self.slots.len() {
            Ok(self.slots[idx].replace(sample))
        } else {
            Err(sample)
        }
    }

    /// Remove and return the sample buffer at `slot` without dropping it inline.
    pub fn take(&mut self, slot: u16) -> Option<SampleBuffer> {
        let idx = usize::from(slot);
        if idx < self.slots.len() {
            self.slots[idx].take()
        } else {
            None
        }
    }

    /// Remove a sample buffer at `slot` (off-RT), releasing any attached `BudgetGuard`.
    pub fn remove(&mut self, slot: u16) {
        let idx = usize::from(slot);
        if idx < self.slots.len() {
            self.slots[idx] = None;
        }
    }

    /// Total resident sample bytes across all loaded slots.
    pub fn total_resident_bytes(&self) -> usize {
        self.slots
            .iter()
            .filter_map(Option::as_ref)
            .map(SampleBuffer::resident_bytes)
            .sum()
    }

    /// Total bytes tracked via persistent `BudgetGuard`s across all loaded slots.
    pub fn total_budgeted_bytes(&self) -> usize {
        self.slots
            .iter()
            .filter_map(Option::as_ref)
            .map(SampleBuffer::budgeted_bytes)
            .sum()
    }

    #[inline]
    pub fn get(&self, slot: u16) -> Option<&SampleBuffer> {
        self.slots.get(usize::from(slot)).and_then(Option::as_ref)
    }
}

impl Default for SampleBank {
    fn default() -> Self {
        Self::new()
    }
}

/// Dedicated non-sentinel code reserved for `(voice 63, seq 0)` — impossible for any live
/// voice because `GlobalVoicePool` never emits a trigger sequence whose low 26 bits are zero.
/// `pack_voice_tag` maps the sole `u32::MAX` packing collision `(63, 0x03FF_FFFF)` here, and
/// `unpack_voice_tag` restores that exact pair from this code.
const VOICE_TAG_EDGE_MAX: u32 = 0x0000_003F;

/// Pack `(voice_index: 0..64, trigger_seq: 26-bit)` into `NoteOffEvent::voice_tag` (`u32`),
/// reserving `u32::MAX` as sentinel for "no specific voice".
#[inline]
pub const fn pack_voice_tag(voice_index: usize, trigger_seq: u64) -> u32 {
    let seq_26 = (trigger_seq as u32) & 0x03FF_FFFF;
    let packed = (seq_26 << 6) | ((voice_index as u32) & 0x3F);
    if packed == u32::MAX {
        VOICE_TAG_EDGE_MAX
    } else {
        packed
    }
}

/// Unpack `(voice_index: 0..64, expected_seq_26)` from `NoteOffEvent::voice_tag` (`u32`).
#[inline]
pub const fn unpack_voice_tag(voice_tag: u32) -> Option<(usize, u32)> {
    if voice_tag == u32::MAX {
        None
    } else if voice_tag == VOICE_TAG_EDGE_MAX {
        Some((63, 0x03FF_FFFF))
    } else {
        Some(((voice_tag & 0x3F) as usize, (voice_tag >> 6) & 0x03FF_FFFF))
    }
}

/// Deterministic voice allocation/stealing tier recorded on every trigger.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum StealTier {
    /// Tier 1: Free/idle slot acquired with zero stealing.
    Idle = 1,
    /// Tier 2: Releasing (or fading-out) voice with lowest amplitude stolen.
    ReleasingLowest = 2,
    /// Tier 3: Oldest voice belonging to a muted rack or muted track stolen.
    MutedOldest = 3,
    /// Tier 4: Active voice with lowest envelope (oldest tie-breaker) stolen.
    ActiveLowestOldest = 4,
}

/// Parameters required to trigger a voice in [`GlobalVoicePool`] (100% M1-compatible).
#[derive(Copy, Clone, Debug)]
pub struct VoiceTriggerParams {
    pub rack: RackId,
    pub track: TrackId,
    pub sample_slot: u16,
    pub sample_len: usize,
    pub playback_mode: PlaybackMode,
    pub velocity: f32,
    pub pitch_semitones: f32,
    pub fine_cents: f32,
    pub choke_group: u8,
    pub env_params: AhdsrParams,
    pub filter_mode: SvfMode,
    pub filter_cutoff_hz: f32,
    pub filter_resonance: f32,
    pub sample_offset: u16,
}

/// Extended trigger parameters adding 64-slice [`SliceRegion`], [`SamplerQuality`] (`Hermite4`/`Sinc16`),
/// [`StretchMode`] (`Off`/`Wsola`/`Pvoc`), `time_stretch_ratio`, and optional MIDI note tag.
#[derive(Copy, Clone, Debug)]
pub struct VoiceRegionTriggerParams {
    pub base: VoiceTriggerParams,
    pub region: SliceRegion,
    pub quality: SamplerQuality,
    pub stretch_mode: StretchMode,
    pub time_stretch_ratio: f32,
    pub midi_note: u8,
}

impl From<VoiceTriggerParams> for VoiceRegionTriggerParams {
    #[inline]
    fn from(base: VoiceTriggerParams) -> Self {
        Self {
            base,
            region: SliceRegion::FULL,
            quality: SamplerQuality::Hermite4,
            stretch_mode: StretchMode::Off,
            time_stretch_ratio: 1.0,
            midi_note: 60,
        }
    }
}

/// Outcome returned by [`GlobalVoicePool::trigger_voice`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct VoiceAllocation {
    pub voice_index: usize,
    pub tier: StealTier,
    pub choked_count: usize,
}

/// Single fixed voice combining block NEON Hermite4/Sinc16 sampler, AHDSR envelope,
/// stereo ZDF SVF, optional bound real-time WSOLA/PVoc stretcher lane, and seamless
/// Core 1 `DiskStreamer` continuation past the RAM pre-roll head.
#[derive(Copy, Clone, Debug)]
pub struct VoiceSlot {
    pub sampler: HermiteSamplerVoice,
    pub env: AhdsrEnvelope,
    pub filter_l: SvfFilter,
    pub filter_r: SvfFilter,
    pub rack: RackId,
    pub track: TrackId,
    pub choke_group: u8,
    pub sample_slot: u16,
    pub trigger_seq: u64,
    pub start_delay_samples: u16,
    pub stretch_mode: StretchMode,
    pub stretch_slot: Option<u8>,
    pub midi_note: u8,
    pub active: bool,
    pub streaming_from_disk: bool,
    pub disk_stream_loop: bool,
    pub stream_frame_pos: usize,
    pub stream_end_frame: usize,
    pub streamer_id: u64,
    pub last_out_l: f32,
    pub last_out_r: f32,
    /// Remaining samples of the real 16-sample fast fade-out amp ramp (0 = inactive).
    pub fade_out_16_rem: u8,
}

impl VoiceSlot {
    pub fn new() -> Self {
        Self {
            sampler: HermiteSamplerVoice::new(),
            env: AhdsrEnvelope::new(AhdsrParams::default()),
            filter_l: SvfFilter::new(SAMPLE_RATE_F32),
            filter_r: SvfFilter::new(SAMPLE_RATE_F32),
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            choke_group: 0,
            sample_slot: 0,
            trigger_seq: 0,
            start_delay_samples: 0,
            stretch_mode: StretchMode::Off,
            stretch_slot: None,
            midi_note: 60,
            active: false,
            streaming_from_disk: false,
            disk_stream_loop: false,
            stream_frame_pos: 0,
            stream_end_frame: 0,
            streamer_id: 0u64,
            last_out_l: 0.0,
            last_out_r: 0.0,
            fade_out_16_rem: 0,
        }
    }

    /// Arm the real 16-sample anti-click fade-out amp ramp on this voice (applies across
    /// varispeed, stretched, and disk-streamed playback modes).
    #[inline]
    pub fn fade_out_16(&mut self) {
        if self.active {
            self.fade_out_16_rem = 16;
        }
    }

    /// Advance the voice-level 16-sample fade ramp by one rendered sample.
    /// Returns `(gain, finished)` where `finished` is true on the final (silent) sample.
    #[inline]
    fn next_fade_gain(&mut self) -> (f32, bool) {
        if self.fade_out_16_rem == 0 {
            return (1.0, false);
        }
        let gain = f32::from(self.fade_out_16_rem - 1) * (1.0 / 16.0);
        self.fade_out_16_rem -= 1;
        (gain, self.fade_out_16_rem == 0)
    }

    #[inline]
    pub fn is_idle(&self) -> bool {
        if !self.active || self.env.is_idle() {
            return true;
        }
        self.stretch_mode == StretchMode::Off
            && !self.streaming_from_disk
            && !self.sampler.is_active()
    }

    #[inline]
    pub fn is_releasing(&self) -> bool {
        self.active
            && (self.env.stage() == AhdsrStage::Release
                || self.sampler.is_fading_out()
                || self.fade_out_16_rem > 0)
    }

    /// Effective current amplitude estimate for stealing priority ordering.
    #[inline]
    pub fn current_amplitude(&self) -> f32 {
        if self.is_idle() {
            0.0
        } else {
            let g = if self.stretch_mode == StretchMode::Off && !self.streaming_from_disk {
                self.sampler.gain()
            } else {
                1.0
            };
            let fade = if self.fade_out_16_rem > 0 {
                f32::from(self.fade_out_16_rem) * (1.0 / 16.0)
            } else {
                1.0
            };
            scrub_f32(self.env.current_level() * g * fade)
        }
    }
}

impl Default for VoiceSlot {
    fn default() -> Self {
        Self::new()
    }
}

/// Lightweight 16-sample anti-click fade-out tail holding a stolen voice's sampler
/// (or a linear 16-sample DC-free ramp for stolen stretched / disk-streamed voices)
/// so its release ramp finishes cleanly without occupying a primary voice slot.
#[derive(Copy, Clone, Debug)]
pub(crate) struct DyingVoiceTail {
    pub(crate) sampler: HermiteSamplerVoice,
    pub(crate) rack: RackId,
    pub(crate) track: TrackId,
    pub(crate) sample_slot: u16,
    pub(crate) amp_scale: f32,
    pub(crate) ramp_only: bool,
    pub(crate) ramp_l: f32,
    pub(crate) ramp_r: f32,
    pub(crate) ramp_rem: u8,
    pub(crate) active: bool,
}

impl DyingVoiceTail {
    pub(crate) const fn empty() -> Self {
        Self {
            sampler: HermiteSamplerVoice::new(),
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            sample_slot: 0,
            amp_scale: 0.0,
            ramp_only: false,
            ramp_l: 0.0,
            ramp_r: 0.0,
            ramp_rem: 0,
            active: false,
        }
    }
}

/// Pre-allocated lock-free pool of real-time `WsolaStretcher` and `PvocStretcher` engines.
pub(crate) struct StretchEnginePool {
    wsola: Box<[RackCell<WsolaStretcher>]>,
    pvoc: Box<[RackCell<PvocStretcher>]>,
    wsola_owner_voice: [std::sync::atomic::AtomicU8; MAX_STRETCH_VOICES],
    pvoc_owner_voice: [std::sync::atomic::AtomicU8; MAX_STRETCH_VOICES],
    wsola_steal_cursor: std::sync::atomic::AtomicUsize,
    pvoc_steal_cursor: std::sync::atomic::AtomicUsize,
}

const STRETCH_OWNER_NONE: u8 = 0xFF;

impl StretchEnginePool {
    fn new() -> Self {
        let mut wsola = Vec::with_capacity(MAX_STRETCH_VOICES);
        let mut pvoc = Vec::with_capacity(MAX_STRETCH_VOICES);
        for _ in 0..MAX_STRETCH_VOICES {
            wsola.push(RackCell::new(WsolaStretcher::new()));
            pvoc.push(RackCell::new(PvocStretcher::new()));
        }
        Self {
            wsola: wsola.into_boxed_slice(),
            pvoc: pvoc.into_boxed_slice(),
            wsola_owner_voice: core::array::from_fn(|_| {
                std::sync::atomic::AtomicU8::new(STRETCH_OWNER_NONE)
            }),
            pvoc_owner_voice: core::array::from_fn(|_| {
                std::sync::atomic::AtomicU8::new(STRETCH_OWNER_NONE)
            }),
            wsola_steal_cursor: std::sync::atomic::AtomicUsize::new(0),
            pvoc_steal_cursor: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Acquire a WSOLA slot for `voice_idx`, returning `(slot_idx, displaced_voice_idx)` so
    /// the caller immediately detaches any displaced voice before returning!
    fn acquire_wsola(&self, voice_idx: usize) -> (u8, Option<usize>) {
        use std::sync::atomic::Ordering;
        let v = voice_idx as u8;
        for (i, owner) in self.wsola_owner_voice.iter().enumerate() {
            let cur = owner.load(Ordering::Acquire);
            if cur == v || cur == STRETCH_OWNER_NONE {
                owner.store(v, Ordering::Release);
                return (i as u8, None);
            }
        }
        let victim = self.wsola_steal_cursor.fetch_add(1, Ordering::Relaxed) % MAX_STRETCH_VOICES;
        let prev = self.wsola_owner_voice[victim].swap(v, Ordering::AcqRel);
        let displaced = if prev != STRETCH_OWNER_NONE && prev != v {
            Some(usize::from(prev))
        } else {
            None
        };
        (victim as u8, displaced)
    }

    /// Acquire a PVoc slot for `voice_idx`, returning `(slot_idx, displaced_voice_idx)` so
    /// the caller immediately detaches any displaced voice before returning!
    fn acquire_pvoc(&self, voice_idx: usize) -> (u8, Option<usize>) {
        use std::sync::atomic::Ordering;
        let v = voice_idx as u8;
        for (i, owner) in self.pvoc_owner_voice.iter().enumerate() {
            let cur = owner.load(Ordering::Acquire);
            if cur == v || cur == STRETCH_OWNER_NONE {
                owner.store(v, Ordering::Release);
                return (i as u8, None);
            }
        }
        let victim = self.pvoc_steal_cursor.fetch_add(1, Ordering::Relaxed) % MAX_STRETCH_VOICES;
        let prev = self.pvoc_owner_voice[victim].swap(v, Ordering::AcqRel);
        let displaced = if prev != STRETCH_OWNER_NONE && prev != v {
            Some(usize::from(prev))
        } else {
            None
        };
        (victim as u8, displaced)
    }

    /// Lock-free release of a specific stretch slot when its owning voice finishes naturally
    /// (zero slot leaks across voice rotation!).
    pub(crate) fn release_slot(&self, mode: StretchMode, slot: u8, voice_idx: usize) {
        use std::sync::atomic::Ordering;
        let idx = usize::from(slot);
        let v = voice_idx as u8;
        match mode {
            StretchMode::Wsola | StretchMode::MasterTempo if idx < MAX_STRETCH_VOICES => {
                if self.wsola_owner_voice[idx]
                    .compare_exchange(v, STRETCH_OWNER_NONE, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    if let Some(mut st) = self.wsola[idx].borrow_mut_lockfree() {
                        st.reset();
                    }
                }
            }
            StretchMode::Pvoc
                if idx < MAX_STRETCH_VOICES
                    && self.pvoc_owner_voice[idx]
                        .compare_exchange(
                            v,
                            STRETCH_OWNER_NONE,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok() =>
            {
                if let Some(mut st) = self.pvoc[idx].borrow_mut_lockfree() {
                    st.reset();
                }
            }
            _ => {}
        }
    }

    pub(crate) fn release_voice(&self, voice_idx: usize) {
        use std::sync::atomic::Ordering;
        let v = voice_idx as u8;
        for (i, owner) in self.wsola_owner_voice.iter().enumerate() {
            if owner
                .compare_exchange(v, STRETCH_OWNER_NONE, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                if let Some(mut st) = self.wsola[i].borrow_mut_lockfree() {
                    st.reset();
                }
            }
        }
        for (i, owner) in self.pvoc_owner_voice.iter().enumerate() {
            if owner
                .compare_exchange(v, STRETCH_OWNER_NONE, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                if let Some(mut st) = self.pvoc[i].borrow_mut_lockfree() {
                    st.reset();
                }
            }
        }
    }

    pub(crate) fn active_wsola_count(&self) -> usize {
        use std::sync::atomic::Ordering;
        self.wsola_owner_voice
            .iter()
            .filter(|o| o.load(Ordering::Acquire) != STRETCH_OWNER_NONE)
            .count()
    }

    pub(crate) fn active_pvoc_count(&self) -> usize {
        use std::sync::atomic::Ordering;
        self.pvoc_owner_voice
            .iter()
            .filter(|o| o.load(Ordering::Acquire) != STRETCH_OWNER_NONE)
            .count()
    }

    pub(crate) fn set_slot_pitch(&self, mode: StretchMode, slot: u8, pitch_st: f32) {
        let idx = usize::from(slot);
        match mode {
            StretchMode::Wsola | StretchMode::MasterTempo if idx < self.wsola.len() => {
                if let Some(mut st) = self.wsola[idx].borrow_mut_lockfree() {
                    st.set_pitch_semitones(pitch_st);
                }
            }
            StretchMode::Pvoc if idx < self.pvoc.len() => {
                if let Some(mut st) = self.pvoc[idx].borrow_mut_lockfree() {
                    st.set_pitch_semitones(pitch_st);
                }
            }
            _ => {}
        }
    }

    fn configure_wsola(
        &self,
        slot: u8,
        time_stretch: f32,
        pitch_st: f32,
        start_f: usize,
        end_f: usize,
        is_loop: bool,
    ) {
        if let Some(mut ws) = self.wsola[usize::from(slot)].borrow_mut_lockfree() {
            ws.set_time_stretch(time_stretch);
            ws.set_pitch_semitones(pitch_st);
            ws.trigger(start_f, end_f, is_loop);
        }
    }

    fn configure_pvoc(
        &self,
        slot: u8,
        time_stretch: f32,
        pitch_st: f32,
        start_f: usize,
        end_f: usize,
        is_loop: bool,
    ) {
        if let Some(mut pv) = self.pvoc[usize::from(slot)].borrow_mut_lockfree() {
            pv.set_time_stretch(time_stretch);
            pv.set_pitch_semitones(pitch_st);
            pv.trigger(start_f, end_f, is_loop);
        }
    }

    #[inline]
    pub(crate) fn process_wsola_lockfree(
        &self,
        slot: u8,
        src_l: &[f32],
        src_r: &[f32],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) -> usize {
        let idx = usize::from(slot);
        if idx >= self.wsola.len() {
            return 0;
        }
        let Some(mut st) = self.wsola[idx].borrow_mut_lockfree() else {
            return 0;
        };
        st.process_block(src_l, src_r, out_l, out_r)
    }

    #[inline]
    pub(crate) fn process_pvoc_lockfree(
        &self,
        slot: u8,
        src_l: &[f32],
        src_r: &[f32],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) -> usize {
        let idx = usize::from(slot);
        if idx >= self.pvoc.len() {
            return 0;
        }
        let Some(mut st) = self.pvoc[idx].borrow_mut_lockfree() else {
            return 0;
        };
        st.process_block(src_l, src_r, out_l, out_r)
    }
}

/// Fixed 64-voice zero-allocation global voice pool shared across all `16x16` cells.
pub struct GlobalVoicePool {
    voices: [VoiceSlot; GLOBAL_VOICE_COUNT],
    dying_tails: [DyingVoiceTail; DYING_TAIL_COUNT],
    stretchers: Arc<StretchEnginePool>,
    next_seq: u64,
    steal_count: u64,
    choke_events: u64,
    last_steal_tier: Option<StealTier>,
}

impl Clone for GlobalVoicePool {
    fn clone(&self) -> Self {
        Self {
            voices: self.voices,
            dying_tails: self.dying_tails,
            stretchers: Arc::new(StretchEnginePool::new()),
            next_seq: self.next_seq,
            steal_count: self.steal_count,
            choke_events: self.choke_events,
            last_steal_tier: self.last_steal_tier,
        }
    }
}

impl core::fmt::Debug for GlobalVoicePool {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("GlobalVoicePool")
            .field("active_voices", &self.active_voice_count())
            .field("steal_count", &self.steal_count)
            .field("choke_events", &self.choke_events)
            .finish()
    }
}

#[allow(clippy::too_many_arguments)]
fn render_stream_tail_into(
    v: &mut VoiceSlot,
    streamer: &crate::disk_streamer::DiskStreamer,
    start_i: usize,
    out_l: &mut [f32; BLOCK_FRAMES],
    out_r: &mut [f32; BLOCK_FRAMES],
    gl: f32,
    gr: f32,
) -> bool {
    v.streaming_from_disk = true;
    let rem = BLOCK_FRAMES.saturating_sub(start_i);
    if rem == 0 {
        return false;
    }
    let mut tail_l = [0.0f32; BLOCK_FRAMES];
    let mut tail_r = [0.0f32; BLOCK_FRAMES];
    let got = streamer.read_stereo_block(&mut tail_l[..rem], &mut tail_r[..rem]);
    let mut rendered_any = false;
    for k in 0..got {
        if v.env.is_idle() || (!v.disk_stream_loop && v.stream_frame_pos >= v.stream_end_frame) {
            v.active = false;
            v.streaming_from_disk = false;
            break;
        }
        let i = start_i + k;
        let (fade_g, fade_done) = v.next_fade_gain();
        let env_v = v.env.next_sample();
        let fl = v.filter_l.process_sample(tail_l[k]) * env_v * fade_g;
        let fr = v.filter_r.process_sample(tail_r[k]) * env_v * fade_g;
        v.last_out_l = fl;
        v.last_out_r = fr;
        out_l[i] = scrub_f32(out_l[i] + fl * gl);
        out_r[i] = scrub_f32(out_r[i] + fr * gr);
        v.stream_frame_pos = v.stream_frame_pos.saturating_add(1);
        rendered_any = true;
        if fade_done {
            v.active = false;
            v.streaming_from_disk = false;
            break;
        }
    }
    rendered_any
}

/// Render a single [`VoiceSlot`] into `(out_l, out_r)` with `(gl, gr)` stereo gains using
/// ARMv7 NEON block `Hermite4`/`Sinc16`, real-time `WsolaStretcher`/`PvocStretcher`, or
/// seamless Core 1 `DiskStreamer` continuation past the RAM pre-roll head.
///
/// Standalone function so `AudioEngine`'s parallel `ForkJoin` workers can execute disjoint
/// staged rack voices concurrently on Core 3 and Core 1 with zero locks and zero allocs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_voice_slot_into(
    v: &mut VoiceSlot,
    voice_orig_idx: usize,
    samples: &SampleBank,
    stretchers: &StretchEnginePool,
    out_l: &mut [f32; BLOCK_FRAMES],
    out_r: &mut [f32; BLOCK_FRAMES],
    gl: f32,
    gr: f32,
) -> bool {
    if !v.active {
        return false;
    }
    let Some(buf) = samples.get(v.sample_slot) else {
        if let Some(st_slot) = v.stretch_slot.take() {
            stretchers.release_slot(v.stretch_mode, st_slot, voice_orig_idx);
        }
        v.active = false;
        v.streaming_from_disk = false;
        v.sampler.stop();
        v.env.reset();
        return false;
    };
    if buf.is_empty() {
        if let Some(st_slot) = v.stretch_slot.take() {
            stretchers.release_slot(v.stretch_mode, st_slot, voice_orig_idx);
        }
        v.active = false;
        v.streaming_from_disk = false;
        v.sampler.stop();
        v.env.reset();
        return false;
    }

    let start_i = usize::from(v.start_delay_samples).min(BLOCK_FRAMES);

    // Seamless Core 1 `DiskStreamer` path once playback passes the zero-latency RAM head!
    if v.streaming_from_disk {
        let Some(streamer) = buf.disk_streamer() else {
            v.active = false;
            v.streaming_from_disk = false;
            return false;
        };
        if v.streamer_id == 0 || streamer.instance_id() != v.streamer_id {
            v.active = false;
            v.streaming_from_disk = false;
            return false;
        }
        let mut raw_l = [0.0f32; BLOCK_FRAMES];
        let mut raw_r = [0.0f32; BLOCK_FRAMES];
        let want = BLOCK_FRAMES.saturating_sub(start_i);
        let n = if want > 0 {
            streamer.read_stereo_block(&mut raw_l[..want], &mut raw_r[..want])
        } else {
            0
        };
        if n == 0 {
            if streamer.is_eof() {
                v.active = false;
                v.streaming_from_disk = false;
            }
            return false;
        }
        v.start_delay_samples = 0;
        let mut rendered_any = false;
        for k in 0..n {
            if v.env.is_idle() {
                v.active = false;
                v.streaming_from_disk = false;
                break;
            }
            if !v.disk_stream_loop && v.stream_frame_pos >= v.stream_end_frame {
                v.active = false;
                v.streaming_from_disk = false;
                break;
            }
            let i = start_i + k;
            let (fade_g, fade_done) = v.next_fade_gain();
            let env_v = v.env.next_sample();
            let fl = v.filter_l.process_sample(raw_l[k]) * env_v * fade_g;
            let fr = v.filter_r.process_sample(raw_r[k]) * env_v * fade_g;
            v.last_out_l = fl;
            v.last_out_r = fr;
            out_l[i] = scrub_f32(out_l[i] + fl * gl);
            out_r[i] = scrub_f32(out_r[i] + fr * gr);
            v.stream_frame_pos = v.stream_frame_pos.saturating_add(1);
            rendered_any = true;
            if fade_done {
                v.active = false;
                v.streaming_from_disk = false;
                break;
            }
        }
        if !v.active
            || v.env.is_idle()
            || (!v.disk_stream_loop
                && (v.stream_frame_pos >= v.stream_end_frame || (n < want && streamer.is_eof())))
        {
            v.active = false;
            v.streaming_from_disk = false;
        }
        return rendered_any;
    }

    v.start_delay_samples = 0;
    let src_l = buf.left();
    let src_r = buf.right();

    // Time-stretched playback path (WSOLA / Phase Vocoder).
    if v.stretch_mode != StretchMode::Off {
        if let Some(st_slot) = v.stretch_slot {
            let mut raw_l = [0.0f32; BLOCK_FRAMES];
            let mut raw_r = [0.0f32; BLOCK_FRAMES];
            let produced =
                match v.stretch_mode {
                    StretchMode::Wsola | StretchMode::MasterTempo => stretchers
                        .process_wsola_lockfree(st_slot, src_l, src_r, &mut raw_l, &mut raw_r),
                    StretchMode::Pvoc => stretchers
                        .process_pvoc_lockfree(st_slot, src_l, src_r, &mut raw_l, &mut raw_r),
                    StretchMode::Off => 0,
                };
            if produced == 0 {
                // Release stretcher slot immediately on natural completion (zero slot leaks!).
                stretchers.release_slot(v.stretch_mode, st_slot, voice_orig_idx);
                v.stretch_slot = None;
                v.active = false;
                return false;
            }
            let mut rendered_any = false;
            let usable = produced.min(BLOCK_FRAMES.saturating_sub(start_i));
            for k in 0..usable {
                if v.env.is_idle() {
                    stretchers.release_slot(v.stretch_mode, st_slot, voice_orig_idx);
                    v.stretch_slot = None;
                    v.active = false;
                    break;
                }
                let i = start_i + k;
                let (fade_g, fade_done) = v.next_fade_gain();
                let env_v = v.env.next_sample();
                // Preserve attack frames starting at `raw_l[0]` when `start_i > 0`!
                let fl = v.filter_l.process_sample(raw_l[k]) * env_v * fade_g;
                let fr = v.filter_r.process_sample(raw_r[k]) * env_v * fade_g;
                v.last_out_l = fl;
                v.last_out_r = fr;
                out_l[i] = scrub_f32(out_l[i] + fl * gl);
                out_r[i] = scrub_f32(out_r[i] + fr * gr);
                rendered_any = true;
                if fade_done {
                    stretchers.release_slot(v.stretch_mode, st_slot, voice_orig_idx);
                    v.stretch_slot = None;
                    v.active = false;
                    break;
                }
            }
            if !v.active || v.env.is_idle() {
                if let Some(slot_rem) = v.stretch_slot.take() {
                    stretchers.release_slot(v.stretch_mode, slot_rem, voice_orig_idx);
                }
                v.active = false;
            }
            return rendered_any;
        }
    }

    // Fast block path (`start_i == 0`): delegates directly to `HermiteSamplerVoice::render_block_stereo_add`
    // which invokes Wave 1's unity fast-copy or ARMv7 NEON block Hermite4 / Sinc16 + 64-frame seam xfade!
    if start_i == 0 {
        let mut raw_l = [0.0f32; BLOCK_FRAMES];
        let mut raw_r = [0.0f32; BLOCK_FRAMES];
        let rendered = v
            .sampler
            .render_block_stereo_add(src_l, src_r, &mut raw_l, &mut raw_r, 1.0, 1.0);
        if rendered == 0 {
            if buf.is_disk_streamed() && v.stream_frame_pos < v.stream_end_frame && !v.env.is_idle()
            {
                if let Some(streamer) = buf.disk_streamer() {
                    if v.streamer_id != 0 && streamer.instance_id() == v.streamer_id {
                        v.streaming_from_disk = true;
                        return render_voice_slot_into(
                            v,
                            voice_orig_idx,
                            samples,
                            stretchers,
                            out_l,
                            out_r,
                            gl,
                            gr,
                        );
                    }
                }
                v.active = false;
                v.streaming_from_disk = false;
                return false;
            }
            v.active = false;
            return false;
        }
        let mut rendered_any = false;
        for i in 0..rendered {
            if v.env.is_idle() {
                v.active = false;
                break;
            }
            let (fade_g, fade_done) = v.next_fade_gain();
            let env_v = v.env.next_sample();
            let fl = v.filter_l.process_sample(raw_l[i]) * env_v * fade_g;
            let fr = v.filter_r.process_sample(raw_r[i]) * env_v * fade_g;
            v.last_out_l = fl;
            v.last_out_r = fr;
            out_l[i] = scrub_f32(out_l[i] + fl * gl);
            out_r[i] = scrub_f32(out_r[i] + fr * gr);
            rendered_any = true;
            if fade_done {
                v.active = false;
                break;
            }
        }
        if !v.active || v.env.is_idle() {
            v.active = false;
        } else if !v.sampler.is_active() {
            if buf.is_disk_streamed() && v.stream_frame_pos < v.stream_end_frame {
                if let Some(streamer) = buf.disk_streamer() {
                    if v.streamer_id != 0 && streamer.instance_id() == v.streamer_id {
                        v.streaming_from_disk = true;
                        let rem = BLOCK_FRAMES.saturating_sub(rendered);
                        if rem > 0 {
                            let mut tail_l = [0.0f32; BLOCK_FRAMES];
                            let mut tail_r = [0.0f32; BLOCK_FRAMES];
                            let got =
                                streamer.read_stereo_block(&mut tail_l[..rem], &mut tail_r[..rem]);
                            for k in 0..got {
                                if v.env.is_idle()
                                    || (!v.disk_stream_loop
                                        && v.stream_frame_pos >= v.stream_end_frame)
                                {
                                    v.active = false;
                                    v.streaming_from_disk = false;
                                    break;
                                }
                                let i = rendered + k;
                                let (fade_g, fade_done) = v.next_fade_gain();
                                let env_v = v.env.next_sample();
                                let fl = v.filter_l.process_sample(tail_l[k]) * env_v * fade_g;
                                let fr = v.filter_r.process_sample(tail_r[k]) * env_v * fade_g;
                                v.last_out_l = fl;
                                v.last_out_r = fr;
                                out_l[i] = scrub_f32(out_l[i] + fl * gl);
                                out_r[i] = scrub_f32(out_r[i] + fr * gr);
                                v.stream_frame_pos = v.stream_frame_pos.saturating_add(1);
                                if fade_done {
                                    v.active = false;
                                    v.streaming_from_disk = false;
                                    break;
                                }
                            }
                        }
                    } else {
                        v.active = false;
                        v.streaming_from_disk = false;
                    }
                } else {
                    v.active = false;
                    v.streaming_from_disk = false;
                }
            } else {
                v.active = false;
            }
        }
        return rendered_any;
    }

    // Sub-block sample-accurate trigger delay path (`1 <= start_i < 64`).
    let mut rendered_any = false;
    for i in start_i..BLOCK_FRAMES {
        if !v.sampler.is_active() || v.env.is_idle() {
            if !v.env.is_idle() && buf.is_disk_streamed() && v.stream_frame_pos < v.stream_end_frame
            {
                if let Some(streamer) = buf.disk_streamer() {
                    if v.streamer_id != 0 && streamer.instance_id() == v.streamer_id {
                        if render_stream_tail_into(v, streamer.as_ref(), i, out_l, out_r, gl, gr) {
                            rendered_any = true;
                        }
                    } else {
                        v.active = false;
                        v.streaming_from_disk = false;
                    }
                } else {
                    v.active = false;
                    v.streaming_from_disk = false;
                }
            } else {
                v.active = false;
            }
            break;
        }
        let mut right_probe = v.sampler;
        let Some(sl) = v.sampler.next_sample(src_l) else {
            if !v.env.is_idle() && buf.is_disk_streamed() && v.stream_frame_pos < v.stream_end_frame
            {
                if let Some(streamer) = buf.disk_streamer() {
                    if v.streamer_id != 0 && streamer.instance_id() == v.streamer_id {
                        if render_stream_tail_into(v, streamer.as_ref(), i, out_l, out_r, gl, gr) {
                            rendered_any = true;
                        }
                    } else {
                        v.active = false;
                        v.streaming_from_disk = false;
                    }
                } else {
                    v.active = false;
                    v.streaming_from_disk = false;
                }
            } else {
                v.active = false;
            }
            break;
        };
        let sr = right_probe.next_sample(src_r).unwrap_or(0.0);

        let (fade_g, fade_done) = v.next_fade_gain();
        let env_v = v.env.next_sample();
        let fl = v.filter_l.process_sample(sl) * env_v * fade_g;
        let fr = v.filter_r.process_sample(sr) * env_v * fade_g;
        v.last_out_l = fl;
        v.last_out_r = fr;

        out_l[i] = scrub_f32(out_l[i] + fl * gl);
        out_r[i] = scrub_f32(out_r[i] + fr * gr);
        rendered_any = true;
        if fade_done {
            v.active = false;
            break;
        }
    }
    if !v.active || v.env.is_idle() || (!v.sampler.is_active() && !v.streaming_from_disk) {
        if v.active
            && !v.env.is_idle()
            && buf.is_disk_streamed()
            && v.stream_frame_pos < v.stream_end_frame
        {
            v.streaming_from_disk = true;
        } else {
            v.active = false;
        }
    }
    rendered_any
}

pub(crate) fn render_dying_tail_into(
    tail: &mut DyingVoiceTail,
    samples: &SampleBank,
    out_l: &mut [f32; BLOCK_FRAMES],
    out_r: &mut [f32; BLOCK_FRAMES],
    gl: f32,
    gr: f32,
) -> bool {
    if !tail.active {
        return false;
    }
    if tail.ramp_only {
        if tail.ramp_rem == 0 {
            tail.active = false;
            return false;
        }
        let steps = usize::from(tail.ramp_rem).min(BLOCK_FRAMES);
        for i in 0..steps {
            let frac = f32::from(tail.ramp_rem.saturating_sub(1)) * (1.0 / 16.0);
            out_l[i] = scrub_f32(out_l[i] + tail.ramp_l * frac * gl);
            out_r[i] = scrub_f32(out_r[i] + tail.ramp_r * frac * gr);
            tail.ramp_rem = tail.ramp_rem.saturating_sub(1);
        }
        if tail.ramp_rem == 0 {
            tail.active = false;
        }
        return steps > 0;
    }
    let Some(buf) = samples.get(tail.sample_slot) else {
        tail.active = false;
        return false;
    };
    if buf.is_empty() {
        tail.active = false;
        return false;
    }
    let n = tail.sampler.render_block_stereo_add(
        buf.left(),
        buf.right(),
        out_l,
        out_r,
        gl * tail.amp_scale,
        gr * tail.amp_scale,
    );
    if !tail.sampler.is_active() {
        tail.active = false;
    }
    n > 0
}

impl GlobalVoicePool {
    pub fn new() -> Self {
        Self {
            voices: core::array::from_fn(|_| VoiceSlot::new()),
            dying_tails: [DyingVoiceTail::empty(); DYING_TAIL_COUNT],
            stretchers: Arc::new(StretchEnginePool::new()),
            next_seq: 1,
            steal_count: 0,
            choke_events: 0,
            last_steal_tier: None,
        }
    }

    #[inline]
    pub(crate) fn stretchers_arc(&self) -> Arc<StretchEnginePool> {
        Arc::clone(&self.stretchers)
    }

    /// Number of currently owned WSOLA + PVoc stretch slots (`0..=16`).
    #[inline]
    pub fn active_stretch_slot_count(&self) -> usize {
        self.stretchers.active_wsola_count() + self.stretchers.active_pvoc_count()
    }

    #[inline]
    pub(crate) fn dying_tails(&self) -> &[DyingVoiceTail; DYING_TAIL_COUNT] {
        &self.dying_tails
    }

    #[inline]
    pub(crate) fn dying_tails_mut(&mut self) -> &mut [DyingVoiceTail; DYING_TAIL_COUNT] {
        &mut self.dying_tails
    }

    #[inline]
    pub fn voices(&self) -> &[VoiceSlot; GLOBAL_VOICE_COUNT] {
        &self.voices
    }

    #[inline]
    pub fn voices_mut(&mut self) -> &mut [VoiceSlot; GLOBAL_VOICE_COUNT] {
        &mut self.voices
    }

    #[inline]
    pub fn voice(&self, index: usize) -> Option<&VoiceSlot> {
        self.voices.get(index)
    }

    #[inline]
    pub fn voice_mut(&mut self, index: usize) -> Option<&mut VoiceSlot> {
        self.voices.get_mut(index)
    }

    #[inline]
    pub fn active_voice_count(&self) -> usize {
        self.voices.iter().filter(|v| !v.is_idle()).count()
    }

    #[inline]
    pub fn active_dying_tail_count(&self) -> usize {
        self.dying_tails
            .iter()
            .filter(|t| t.active && (t.ramp_only || t.sampler.is_active()))
            .count()
    }

    #[inline]
    pub const fn steal_count(&self) -> u64 {
        self.steal_count
    }

    #[inline]
    pub const fn choke_events(&self) -> u64 {
        self.choke_events
    }

    #[inline]
    pub const fn last_steal_tier(&self) -> Option<StealTier> {
        self.last_steal_tier
    }

    /// Maximum live AHDSR envelope level among active voices on `(rack, track)` (`ModSource::Ahdsr`).
    #[inline]
    pub fn track_envelope_level(&self, rack: RackId, track: TrackId) -> f32 {
        let mut max_env = 0.0f32;
        for v in &self.voices {
            if v.active && v.rack == rack && v.track == track {
                let lvl = scrub_f32(v.env.current_level());
                if lvl > max_env {
                    max_env = lvl;
                }
            }
        }
        max_env
    }

    #[inline]
    pub fn has_active_voice_for_rack(&self, rack: RackId) -> bool {
        self.voices.iter().any(|v| !v.is_idle() && v.rack == rack)
            || self
                .dying_tails
                .iter()
                .any(|t| t.active && (t.ramp_only || t.sampler.is_active()) && t.rack == rack)
    }

    #[inline]
    pub fn has_active_voice_for_track(&self, rack: RackId, track: TrackId) -> bool {
        self.voices
            .iter()
            .any(|v| !v.is_idle() && v.rack == rack && v.track == track)
            || self.dying_tails.iter().any(|t| {
                t.active
                    && (t.ramp_only || t.sampler.is_active())
                    && t.rack == rack
                    && t.track == track
            })
    }

    fn alloc_dying_tail_index(&self) -> usize {
        let mut target_idx = 0usize;
        let mut best_amp = f32::MAX;
        for (i, tail) in self.dying_tails.iter().enumerate() {
            if !tail.active || (!tail.ramp_only && !tail.sampler.is_active()) {
                return i;
            }
            if tail.amp_scale < best_amp {
                best_amp = tail.amp_scale;
                target_idx = i;
            }
        }
        target_idx
    }

    /// Cut any other active voice currently owning the same `Arc<DiskStreamer>` so two voices
    /// can never concurrently split/consume a single SPSC `StreamRing`. The earlier voice is
    /// parked as a clickless 16-sample ramp tail and fully stopped before the new rearm.
    fn cut_shared_streamer_voices(&mut self, keep_idx: usize, streamer_id: u64) {
        for i in 0..GLOBAL_VOICE_COUNT {
            if i == keep_idx {
                continue;
            }
            let referenced = self.voices[i].streamer_id == streamer_id && self.voices[i].active;
            if !referenced {
                continue;
            }
            let displaced = self.voices[i];
            self.park_stolen_voice(&displaced);
            self.voices[i].streaming_from_disk = false;
            self.voices[i].streamer_id = 0u64;
            self.voices[i].active = false;
            self.voices[i].sampler.stop();
            self.voices[i].env.reset();
            self.voices[i].fade_out_16_rem = 0;
        }
    }

    #[inline]
    fn park_stolen_voice(&mut self, slot: &VoiceSlot) {
        if slot.is_idle() {
            return;
        }
        // For stretched or disk-streamed voices, park a clickless 16-sample linear ramp tail
        // starting from the voice's exact last rendered stereo sample (`last_out_l/r`).
        if slot.stretch_mode != StretchMode::Off || slot.streaming_from_disk {
            let amp = slot.last_out_l.abs().max(slot.last_out_r.abs());
            if amp <= 1e-6 {
                return;
            }
            let target_idx = self.alloc_dying_tail_index();
            self.dying_tails[target_idx] = DyingVoiceTail {
                sampler: HermiteSamplerVoice::new(),
                rack: slot.rack,
                track: slot.track,
                sample_slot: slot.sample_slot,
                amp_scale: amp,
                ramp_only: true,
                ramp_l: scrub_f32(slot.last_out_l),
                ramp_r: scrub_f32(slot.last_out_r),
                ramp_rem: 16,
                active: true,
            };
            return;
        }
        let mut fading_sampler = slot.sampler;
        fading_sampler.fade_out_16();
        if !fading_sampler.is_active() {
            return;
        }
        let amp_scale = scrub_f32(slot.env.current_level());
        if amp_scale <= 1e-6 {
            return;
        }

        let target_idx = self.alloc_dying_tail_index();
        self.dying_tails[target_idx] = DyingVoiceTail {
            sampler: fading_sampler,
            rack: slot.rack,
            track: slot.track,
            sample_slot: slot.sample_slot,
            amp_scale,
            ramp_only: false,
            ramp_l: 0.0,
            ramp_r: 0.0,
            ramp_rem: 0,
            active: true,
        };
    }

    /// Select a voice slot using the canonical 4-tier deterministic stealing hierarchy.
    fn select_slot<F>(&self, is_muted: F) -> (usize, StealTier)
    where
        F: Fn(RackId, TrackId) -> bool,
    {
        // Tier 1: First idle voice.
        for (i, v) in self.voices.iter().enumerate() {
            if v.is_idle() {
                return (i, StealTier::Idle);
            }
        }

        // Tier 2: Releasing voice with lowest amplitude (oldest tie-breaker).
        let mut best_rel: Option<(usize, f32, u64)> = None;
        for (i, v) in self.voices.iter().enumerate() {
            if v.is_releasing() {
                let amp = v.current_amplitude();
                let seq = v.trigger_seq;
                let better = match best_rel {
                    None => true,
                    Some((_, b_amp, b_seq)) => {
                        amp + 1e-6 < b_amp || ((amp - b_amp).abs() <= 1e-6 && seq < b_seq)
                    }
                };
                if better {
                    best_rel = Some((i, amp, seq));
                }
            }
        }
        if let Some((idx, _, _)) = best_rel {
            return (idx, StealTier::ReleasingLowest);
        }

        // Tier 3: Oldest voice on a muted rack or muted track.
        let mut best_muted: Option<(usize, u64)> = None;
        for (i, v) in self.voices.iter().enumerate() {
            if is_muted(v.rack, v.track) {
                let seq = v.trigger_seq;
                if best_muted.is_none() || matches!(best_muted, Some((_, b_seq)) if seq < b_seq) {
                    best_muted = Some((i, seq));
                }
            }
        }
        if let Some((idx, _)) = best_muted {
            return (idx, StealTier::MutedOldest);
        }

        // Tier 4: Oldest active voice with lowest envelope level.
        let mut best_active = (0usize, f32::MAX, u64::MAX);
        for (i, v) in self.voices.iter().enumerate() {
            let level = scrub_f32(v.env.current_level());
            let seq = v.trigger_seq;
            if level + 1e-6 < best_active.1
                || ((level - best_active.1).abs() <= 1e-6 && seq < best_active.2)
            {
                best_active = (i, level, seq);
            }
        }
        (best_active.0, StealTier::ActiveLowestOldest)
    }

    /// Fade out and release all non-idle voices in `rack` matching `choke_group`
    /// (`0` is a no-op; groups are clamped to `MAX_CHOKE_GROUP`).
    pub fn choke_group_in_rack(&mut self, rack: RackId, choke_group: u8) -> usize {
        let choke = choke_group.min(MAX_CHOKE_GROUP);
        if choke == 0 {
            return 0;
        }
        let mut choked_count = 0usize;
        for v in &mut self.voices {
            if !v.is_idle() && v.rack == rack && v.choke_group == choke {
                v.fade_out_16();
                v.env.release();
                choked_count += 1;
            }
        }
        if choked_count > 0 {
            self.choke_events = self.choke_events.saturating_add(choked_count as u64);
        }
        choked_count
    }

    /// Trigger a full-sample voice in the 64-voice pool (100% M1-compatible API).
    pub fn trigger_voice<F>(&mut self, params: VoiceTriggerParams, is_muted: F) -> VoiceAllocation
    where
        F: Fn(RackId, TrackId) -> bool,
    {
        self.trigger_voice_region(VoiceRegionTriggerParams::from(params), is_muted)
    }

    /// Trigger a 64-slice / region voice with full `SamplerQuality`, `PlaybackMode`,
    /// `StretchMode::{Off, Wsola, Pvoc}`, per-rack `ChokeGroup`, and 4-tier anti-click stealing.
    pub fn trigger_voice_region<F>(
        &mut self,
        ext: VoiceRegionTriggerParams,
        is_muted: F,
    ) -> VoiceAllocation
    where
        F: Fn(RackId, TrackId) -> bool,
    {
        self.trigger_voice_internal(ext, None, is_muted)
    }

    /// Trigger a voice backed by `sample`, seamlessly arming Core 1 `DiskStreamer` when
    /// `sample.is_disk_streamed()` so `>= 60 s` samples stream continuously past their RAM head!
    pub fn trigger_voice_with_sample<F>(
        &mut self,
        ext: VoiceRegionTriggerParams,
        sample: &SampleBuffer,
        is_muted: F,
    ) -> VoiceAllocation
    where
        F: Fn(RackId, TrackId) -> bool,
    {
        self.trigger_voice_internal(ext, Some(sample), is_muted)
    }

    fn trigger_voice_internal<F>(
        &mut self,
        ext: VoiceRegionTriggerParams,
        sample_opt: Option<&SampleBuffer>,
        is_muted: F,
    ) -> VoiceAllocation
    where
        F: Fn(RackId, TrackId) -> bool,
    {
        let params = ext.base;
        let choke = params.choke_group.min(MAX_CHOKE_GROUP);
        let mut choked_count = 0usize;

        // Per-Rack isolated ChokeGroup (INV-V3-12): choke ONLY same rack & same non-zero group!
        if choke > 0 {
            for v in &mut self.voices {
                if !v.is_idle() && v.rack == params.rack && v.choke_group == choke {
                    v.fade_out_16();
                    v.env.release();
                    choked_count += 1;
                }
            }
            if choked_count > 0 {
                self.choke_events = self.choke_events.saturating_add(choked_count as u64);
            }
        }

        let (idx, tier) = self.select_slot(is_muted);
        if tier != StealTier::Idle {
            let displaced = self.voices[idx];
            self.park_stolen_voice(&displaced);
            self.steal_count = self.steal_count.saturating_add(1);
        }
        self.last_steal_tier = Some(tier);

        // Release any previous stretcher bound to this voice slot cleanly.
        self.stretchers.release_voice(idx);

        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        if (self.next_seq & 0x03FF_FFFF) == 0 {
            self.next_seq = self.next_seq.saturating_add(1);
        }

        let vel = scrub_f32(params.velocity).clamp(0.0, 1.0);
        let (start_f, end_f, loop_start_f) = ext
            .region
            .clamp_to_len(params.sample_len)
            .unwrap_or((0, params.sample_len, 0));

        let is_loop = matches!(
            params.playback_mode,
            PlaybackMode::Loop | PlaybackMode::ReverseLoop | PlaybackMode::PingPong
        );

        // Configure DiskStreamer continuation when sample streams beyond its RAM pre-roll head.
        let (head_len, disk_streamer) = match sample_opt {
            Some(buf) => (buf.head_len(), buf.disk_streamer()),
            None => (params.sample_len, None),
        };
        let mut streaming_from_disk = false;
        let mut stream_frame_pos = end_f;
        let mut stream_end_frame = end_f;
        let mut disk_stream_loop = false;
        let mut streamer_id = 0u64;

        if let Some(streamer) = disk_streamer {
            if end_f > head_len || start_f >= head_len {
                streamer_id = streamer.instance_id();
                self.cut_shared_streamer_voices(idx, streamer_id);
                disk_stream_loop = is_loop;
                stream_end_frame = end_f;
                if start_f >= head_len {
                    streaming_from_disk = true;
                    stream_frame_pos = start_f;
                    streamer.rearm_for_voice_rt_region(start_f, is_loop, loop_start_f, end_f);
                } else {
                    // Play RAM head `start_f..head_len` with 0 ms latency while Core 1 prefills
                    // `head_len..end_f` into the consumer-acked StreamRing!
                    stream_frame_pos = head_len;
                    streamer.rearm_for_voice_rt_region(head_len, is_loop, loop_start_f, end_f);
                }
            }
        }

        // Bind a pre-allocated WSOLA or PVoc stretcher if requested (0 RT heap allocs),
        // detaching any displaced previous owner voice cleanly (zero concurrent slot corruption!).
        let mut stretch_mode = if disk_streamer.is_some() {
            StretchMode::Off
        } else {
            ext.stretch_mode
        };
        let mut stretch_slot = None;
        if stretch_mode != StretchMode::Off && end_f > start_f {
            let pitch_st = params.pitch_semitones + params.fine_cents * 0.01;
            let (s, displaced_owner) = match stretch_mode {
                StretchMode::Wsola | StretchMode::MasterTempo => {
                    let (s, disp) = self.stretchers.acquire_wsola(idx);
                    self.stretchers.configure_wsola(
                        s,
                        ext.time_stretch_ratio,
                        pitch_st,
                        start_f,
                        end_f,
                        is_loop,
                    );
                    (Some(s), disp)
                }
                StretchMode::Pvoc => {
                    let (s, disp) = self.stretchers.acquire_pvoc(idx);
                    self.stretchers.configure_pvoc(
                        s,
                        ext.time_stretch_ratio,
                        pitch_st,
                        start_f,
                        end_f,
                        is_loop,
                    );
                    (Some(s), disp)
                }
                StretchMode::Off => (None, None),
            };
            if let Some(old_v) = displaced_owner {
                if old_v < GLOBAL_VOICE_COUNT && old_v != idx {
                    let displaced = self.voices[old_v];
                    self.park_stolen_voice(&displaced);
                    self.voices[old_v].stretch_slot = None;
                    self.voices[old_v].stretch_mode = StretchMode::Off;
                    self.voices[old_v].active = false;
                    self.voices[old_v].env.reset();
                }
            }
            stretch_slot = s;
            if stretch_slot.is_none() {
                stretch_mode = StretchMode::Off;
            }
        }

        let slot = &mut self.voices[idx];
        slot.rack = params.rack;
        slot.track = params.track;
        slot.choke_group = choke;
        slot.sample_slot = params.sample_slot;
        slot.trigger_seq = seq;
        slot.start_delay_samples = params.sample_offset.min((BLOCK_FRAMES - 1) as u16);
        slot.stretch_mode = stretch_mode;
        slot.stretch_slot = stretch_slot;
        slot.midi_note = ext.midi_note;
        slot.streaming_from_disk = streaming_from_disk;
        slot.disk_stream_loop = disk_stream_loop;
        slot.stream_frame_pos = stream_frame_pos;
        slot.stream_end_frame = stream_end_frame;
        slot.streamer_id = streamer_id;
        slot.last_out_l = 0.0;
        slot.last_out_r = 0.0;
        slot.fade_out_16_rem = 0;

        slot.sampler.set_owner(params.rack, params.track);
        slot.sampler.set_quality(ext.quality);
        if streaming_from_disk {
            slot.sampler.stop();
        } else {
            let ram_end = end_f.min(head_len);
            let ram_mode = if disk_streamer.is_some() && end_f > head_len {
                PlaybackMode::OneShot
            } else {
                params.playback_mode
            };
            if start_f == 0 && ram_end == head_len && loop_start_f == 0 {
                slot.sampler
                    .set_pitch(params.pitch_semitones, params.fine_cents);
                slot.sampler.trigger(head_len, ram_mode, 1.0);
            } else if ram_end > start_f {
                slot.sampler.trigger_region(
                    start_f,
                    ram_end,
                    loop_start_f.min(ram_end.saturating_sub(1)),
                    ram_mode,
                    params.pitch_semitones,
                    1.0,
                );
                slot.sampler
                    .set_pitch(params.pitch_semitones, params.fine_cents);
            } else {
                slot.sampler.stop();
            }
        }

        slot.env.reset();
        slot.env.set_params(params.env_params);
        slot.env.trigger(vel);

        slot.filter_l.reset();
        slot.filter_r.reset();
        slot.filter_l.set_params(
            params.filter_mode,
            params.filter_cutoff_hz,
            params.filter_resonance,
        );
        slot.filter_r.set_params(
            params.filter_mode,
            params.filter_cutoff_hz,
            params.filter_resonance,
        );

        slot.active =
            (streaming_from_disk || stretch_mode != StretchMode::Off || slot.sampler.is_active())
                && !slot.env.is_idle();

        VoiceAllocation {
            voice_index: idx,
            tier,
            choked_count,
        }
    }

    /// Release a single voice by index (legacy direct helper).
    #[inline]
    pub fn release_voice_index(&mut self, voice_index: usize) {
        if let Some(v) = self.voices.get_mut(voice_index) {
            if v.active {
                v.env.release();
            }
        }
    }

    /// Generation- and owner-verified Note-Off release: ONLY releases `voice_index` when
    /// `rack`, `track`, AND the 26-bit `trigger_seq` match, preventing a stale Note-Off
    /// from killing a stolen voice now playing on a different rack or track!
    #[inline]
    pub fn release_voice_checked(
        &mut self,
        voice_index: usize,
        rack: RackId,
        track: TrackId,
        expected_seq_26: u32,
    ) -> bool {
        if let Some(v) = self.voices.get_mut(voice_index) {
            let cur_seq_26 = (v.trigger_seq as u32) & 0x03FF_FFFF;
            if v.active && v.rack == rack && v.track == track && cur_seq_26 == expected_seq_26 {
                v.env.release();
                return true;
            }
        }
        false
    }

    /// Update live filter settings immediately on all sounding voices belonging to `(rack, track)`.
    pub fn update_track_filter(
        &mut self,
        rack: RackId,
        track: TrackId,
        mode: SvfMode,
        cutoff_hz: f32,
        resonance: f32,
    ) {
        for v in &mut self.voices {
            if v.active && v.rack == rack && v.track == track {
                v.filter_l.set_params(mode, cutoff_hz, resonance);
                v.filter_r.set_params(mode, cutoff_hz, resonance);
            }
        }
    }

    /// Update live pitch immediately on all sounding voices (varispeed AND stretched) on `(rack, track)`.
    pub fn update_track_pitch(
        &mut self,
        rack: RackId,
        track: TrackId,
        semitones: f32,
        fine_cents: f32,
    ) {
        let total_st = scrub_f32(semitones + fine_cents * 0.01);
        for v in &mut self.voices {
            if v.active && v.rack == rack && v.track == track {
                v.sampler.set_pitch(semitones, fine_cents);
                if v.stretch_mode != StretchMode::Off {
                    if let Some(st_slot) = v.stretch_slot {
                        self.stretchers
                            .set_slot_pitch(v.stretch_mode, st_slot, total_st);
                    }
                }
            }
        }
    }

    /// Move all active voices belonging to `(rack, track)` into their envelope Release stage.
    pub fn release_track(&mut self, rack: RackId, track: TrackId) {
        for v in &mut self.voices {
            if v.active && v.rack == rack && v.track == track {
                v.env.release();
            }
        }
    }

    /// Move active voices on `(rack, track)` matching `midi_note` into envelope Release.
    pub fn release_track_note(&mut self, rack: RackId, track: TrackId, midi_note: u8) {
        for v in &mut self.voices {
            if v.active && v.rack == rack && v.track == track && v.midi_note == midi_note {
                v.env.release();
            }
        }
    }

    /// Clicklessly ramp down all voices owned by `rack` over 16 samples (`fade_out_16`).
    pub fn fade_out_rack(&mut self, rack: RackId) {
        for v in &mut self.voices {
            if v.active && v.rack == rack {
                v.fade_out_16();
                v.env.release();
            }
        }
    }

    /// Clicklessly ramp down all voices owned by `(rack, track)` over 16 samples.
    pub fn fade_out_track(&mut self, rack: RackId, track: TrackId) {
        for v in &mut self.voices {
            if v.active && v.rack == rack && v.track == track {
                v.fade_out_16();
                v.env.release();
            }
        }
    }

    /// Deterministically silence and reset all voices, stretcher bindings, and dying tails
    /// (used between offline stem render passes; zero heap allocations).
    pub fn reset_all_voices(&mut self) {
        for (i, v) in self.voices.iter_mut().enumerate() {
            self.stretchers.release_voice(i);
            v.sampler.stop();
            v.env.reset();
            v.active = false;
            v.streaming_from_disk = false;
            v.stretch_mode = StretchMode::Off;
            v.stretch_slot = None;
            v.fade_out_16_rem = 0;
            v.last_out_l = 0.0;
            v.last_out_r = 0.0;
        }
        for t in &mut self.dying_tails {
            *t = DyingVoiceTail::empty();
        }
    }

    /// Immediate Panic fade (`SHIFT + STOP`): 16-sample anti-click fade on all voices.
    pub fn panic_fade_all(&mut self) {
        for v in &mut self.voices {
            if v.active {
                v.fade_out_16();
                v.env.release();
            }
        }
        for t in &mut self.dying_tails {
            if t.active {
                if t.ramp_only {
                    t.active = false;
                } else {
                    t.sampler.fade_out_16();
                }
            }
        }
    }

    /// Apply real-time `ModMatrixGrid` bipolar modulation deltas (`[-1.0, 1.0]`) to active
    /// voices owned by `(rack, track)` without allocating (including stretched voice pitch!).
    #[allow(clippy::too_many_arguments)]
    pub fn apply_track_modulation(
        &mut self,
        rack: RackId,
        track: TrackId,
        filter_mode: SvfMode,
        base_cutoff_hz: f32,
        base_resonance: f32,
        base_pitch_semitones: f32,
        fine_cents: f32,
        cutoff_delta: f32,
        res_delta: f32,
        pitch_delta: f32,
    ) {
        let mod_cutoff = (scrub_f32(base_cutoff_hz)
            * 2.0_f32.powf(scrub_f32(cutoff_delta).clamp(-1.0, 1.0) * 4.0))
        .clamp(20.0, 20_000.0);
        let mod_res = (scrub_f32(base_resonance) + scrub_f32(res_delta) * 0.5).clamp(0.0, 0.98);
        let mod_pitch =
            (scrub_f32(base_pitch_semitones) + scrub_f32(pitch_delta) * 12.0).clamp(-48.0, 48.0);
        let mod_pitch_total = scrub_f32(mod_pitch + fine_cents * 0.01);

        for v in &mut self.voices {
            if !v.active || v.rack != rack || v.track != track {
                continue;
            }
            v.filter_l.set_params(filter_mode, mod_cutoff, mod_res);
            v.filter_r.set_params(filter_mode, mod_cutoff, mod_res);
            v.sampler.set_pitch(mod_pitch, fine_cents);
            if v.stretch_mode != StretchMode::Off {
                if let Some(st_slot) = v.stretch_slot {
                    self.stretchers
                        .set_slot_pitch(v.stretch_mode, st_slot, mod_pitch_total);
                }
            }
        }
    }

    /// Gracefully shed one lowest-priority voice (`DspBudgetGovernor` `Guard` shedding).
    pub fn shed_lowest_priority_voice(&mut self) -> bool {
        let mut candidate: Option<(usize, bool, f32, u64)> = None;
        for (i, v) in self.voices.iter().enumerate() {
            if v.is_idle() || v.sampler.is_fading_out() || v.fade_out_16_rem > 0 {
                continue;
            }
            let is_rel = v.env.stage() == AhdsrStage::Release;
            let level = v.current_amplitude();
            let seq = v.trigger_seq;
            let better = match candidate {
                None => true,
                Some((_, b_rel, b_lvl, b_seq)) => {
                    (is_rel && !b_rel)
                        || (is_rel == b_rel
                            && (level + 1e-6 < b_lvl
                                || ((level - b_lvl).abs() <= 1e-6 && seq < b_seq)))
                }
            };
            if better {
                candidate = Some((i, is_rel, level, seq));
            }
        }

        if let Some((idx, _, _, _)) = candidate {
            self.voices[idx].fade_out_16();
            self.voices[idx].env.release();
            true
        } else {
            false
        }
    }

    /// Render all active voices and dying 16-sample steal tails for `(rack, track)`
    /// into `out = (out_l, out_r)` with track `gains = (gain_l, gain_r)`.
    ///
    /// Uses Wave 1's block ARMv7 NEON `Hermite4`/`Sinc16` resampler, WSOLA/PVoc stretchers,
    /// and seamless Core 1 `DiskStreamer` continuation past the RAM pre-roll head.
    pub fn render_track_voices(
        &mut self,
        rack: RackId,
        track: TrackId,
        samples: &SampleBank,
        out: (&mut [f32; BLOCK_FRAMES], &mut [f32; BLOCK_FRAMES]),
        gains: (f32, f32),
    ) -> usize {
        let (out_l, out_r) = out;
        let (gain_l, gain_r) = gains;
        let gl = scrub_f32(gain_l).clamp(0.0, 4.0);
        let gr = scrub_f32(gain_r).clamp(0.0, 4.0);
        let mut mixed_count = 0usize;

        for (vi, v) in self.voices.iter_mut().enumerate() {
            if !v.active || v.rack != rack || v.track != track {
                continue;
            }
            if render_voice_slot_into(v, vi, samples, &self.stretchers, out_l, out_r, gl, gr) {
                mixed_count += 1;
            }
        }

        for tail in &mut self.dying_tails {
            if !tail.active || tail.rack != rack || tail.track != track {
                continue;
            }
            if render_dying_tail_into(tail, samples, out_l, out_r, gl, gr) {
                mixed_count += 1;
            }
        }

        let _ = scrub_stereo_block(out_l, out_r);
        mixed_count
    }
}

impl Default for GlobalVoicePool {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod wave3_audit_tests {
    use super::*;

    #[test]
    fn voice_slot_fade_out_16_uses_single_voice_level_ramp() {
        let mut slot = VoiceSlot::new();
        slot.active = true;
        slot.fade_out_16();
        assert_eq!(slot.fade_out_16_rem, 16);
        assert!(!slot.sampler.is_fading_out());
        let (gain, done) = slot.next_fade_gain();
        assert!((gain - 15.0 / 16.0).abs() < 1e-6);
        assert!(!done);
        for _ in 0..14 {
            let (_, done) = slot.next_fade_gain();
            assert!(!done);
        }
        let (gain, done) = slot.next_fade_gain();
        assert!(gain.abs() < 1e-6);
        assert!(done);
    }
}

#[cfg(test)]
mod convergence_c19_voice_tests {
    use super::*;
    use crate::disk_streamer::{DiskStreamSource, DiskStreamer};
    use sp16_dsp::{AhdsrParams, PlaybackMode, SamplerQuality, SvfMode};

    fn make_region_params(
        track: TrackId,
        sample_len: usize,
        mode: PlaybackMode,
        region: SliceRegion,
    ) -> VoiceRegionTriggerParams {
        VoiceRegionTriggerParams {
            base: VoiceTriggerParams {
                rack: RackId::ZERO,
                track,
                sample_slot: 0,
                sample_len,
                playback_mode: mode,
                velocity: 1.0,
                pitch_semitones: 0.0,
                fine_cents: 0.0,
                choke_group: 0,
                env_params: AhdsrParams::new(0, 0, 0, 1.0, 4096),
                filter_mode: SvfMode::LowPass,
                filter_cutoff_hz: 20_000.0,
                filter_resonance: 0.0,
                sample_offset: 0,
            },
            region,
            quality: SamplerQuality::Hermite4,
            stretch_mode: StretchMode::Off,
            time_stretch_ratio: 1.0,
            midi_note: 60,
        }
    }

    #[test]
    fn shared_disk_streamer_cuts_earlier_active_voice_before_rearm() -> Result<(), String> {
        let total = 2048usize;
        let head = vec![0.25f32; 128];
        let left: Arc<[f32]> = vec![0.3f32; total].into();
        let right: Arc<[f32]> = vec![-0.3f32; total].into();
        let streamer = Arc::new(
            DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 512)
                .map_err(|e| format!("spawn streamer: {e:?}"))?,
        );
        let sample = SampleBuffer::from_mono(&head).with_disk_streamer(Arc::clone(&streamer));
        let mut bank = SampleBank::new();
        assert!(bank.insert(0, sample.clone()));

        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);
        let mut pool = GlobalVoicePool::new();

        let a = pool.trigger_voice_with_sample(
            make_region_params(t0, total, PlaybackMode::Loop, SliceRegion::new(0, total, 0)),
            &sample,
            |_, _| false,
        );
        assert!(pool.voice(a.voice_index).is_some_and(|v| v.active));
        let key = streamer.instance_id();
        assert_eq!(pool.voice(a.voice_index).map(|v| v.streamer_id), Some(key));

        let b = pool.trigger_voice_with_sample(
            make_region_params(
                t1,
                total,
                PlaybackMode::Loop,
                SliceRegion::new(256, total, 256),
            ),
            &sample,
            |_, _| false,
        );
        assert!(pool
            .voice(a.voice_index)
            .is_some_and(|v| !v.active && !v.streaming_from_disk && v.streamer_id == 0));
        assert!(pool
            .voice(b.voice_index)
            .is_some_and(|v| v.active && v.streaming_from_disk && v.streamer_id == key));

        // A second, distinct DiskStreamer does not cut voice B.
        let left2: Arc<[f32]> = vec![0.1f32; total].into();
        let right2: Arc<[f32]> = vec![-0.1f32; total].into();
        let streamer2 = DiskStreamer::spawn(
            DiskStreamSource::MemoryStereo {
                left: left2,
                right: right2,
            },
            512,
        )
        .map_err(|e| format!("spawn second streamer: {e:?}"))?;
        let sample2 = SampleBuffer::from_mono(&head).with_disk_streamer(Arc::new(streamer2));
        assert!(bank.insert(1, sample2.clone()));
        let mut params_c = make_region_params(
            TrackId::from_const(2),
            total,
            PlaybackMode::Loop,
            SliceRegion::new(128, total, 128),
        );
        params_c.base.sample_slot = 1;
        let c = pool.trigger_voice_with_sample(params_c, &sample2, |_, _| false);
        assert!(pool.voice(b.voice_index).is_some_and(|v| v.active));
        assert!(pool
            .voice(c.voice_index)
            .is_some_and(|v| v.active && v.streaming_from_disk));

        streamer.stop();
        if let Some(s2) = bank.get(1).and_then(SampleBuffer::disk_streamer) {
            s2.stop();
        }
        Ok(())
    }

    #[test]
    fn fade_out_16_applies_across_ram_to_disk_seam_transition() -> Result<(), String> {
        let total = 512usize;
        let head_len = 16usize;
        let head = vec![1.0f32; head_len];
        let left: Arc<[f32]> = vec![1.0f32; total].into();
        let right: Arc<[f32]> = vec![1.0f32; total].into();
        let streamer = Arc::new(
            DiskStreamer::spawn(
                DiskStreamSource::MemoryStereo {
                    left: Arc::clone(&left),
                    right: Arc::clone(&right),
                },
                256,
            )
            .map_err(|e| format!("spawn streamer: {e:?}"))?,
        );
        let sample = SampleBuffer::from_mono(&head).with_disk_streamer(Arc::clone(&streamer));
        let mut bank = SampleBank::new();
        assert!(bank.insert(0, sample.clone()));

        let mut pool = GlobalVoicePool::new();
        let alloc = pool.trigger_voice_with_sample(
            make_region_params(
                TrackId::from_const(0),
                total,
                PlaybackMode::OneShot,
                SliceRegion::new(0, total, 0),
            ),
            &sample,
            |_, _| false,
        );

        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let mut out_r = [0.0f32; BLOCK_FRAMES];

        // Start near RAM-head end so the seam tail executes in this same block.
        if let Some(v) = pool.voice_mut(alloc.voice_index) {
            v.sampler.trigger_region(
                head_len - 4,
                total,
                head_len - 4,
                PlaybackMode::OneShot,
                0.0,
                1.0,
            );
            v.stream_frame_pos = head_len - 4;
            v.fade_out_16_rem = 16;
        }

        // Ensure Core 1 has prefetched enough streamed frames for the seam tail.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while streamer.available_frames() < 32 {
            if std::time::Instant::now() >= deadline {
                streamer.stop();
                return Err("disk streamer did not prefetch seam frames in time".to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        let _ = pool.render_track_voices(
            RackId::ZERO,
            TrackId::from_const(0),
            &bank,
            (&mut out_l, &mut out_r),
            (1.0, 1.0),
        );

        // 4 RAM samples + up to 16 faded streamed samples => silence by index 20 onward.
        let tail = &out_l[20..48];
        let tail_peak = tail.iter().fold(0.0f32, |acc, &s| acc.max(s.abs()));
        assert!(tail_peak < 1e-5, "tail_peak={tail_peak}");

        // Ensure seam produced audible faded samples (not immediate hard cut).
        let seam_peak = out_l[4..20].iter().fold(0.0f32, |acc, &s| acc.max(s.abs()));
        assert!(seam_peak > 1e-4, "seam_peak={seam_peak}");

        // Fade must have completed and deactivated the voice.
        assert!(pool.voice(alloc.voice_index).is_some_and(|v| !v.active));
        streamer.stop();
        Ok(())
    }

    #[test]
    fn stale_streaming_voice_stops_when_sample_slot_replaced() -> Result<(), String> {
        let total = 4096usize;
        let head = vec![0.0f32; 64];
        let left_a: Arc<[f32]> = vec![0.25f32; total].into();
        let right_a: Arc<[f32]> = vec![0.25f32; total].into();
        let left_b: Arc<[f32]> = vec![-0.75f32; total].into();
        let right_b: Arc<[f32]> = vec![-0.75f32; total].into();
        let streamer_a = Arc::new(
            DiskStreamer::spawn(
                DiskStreamSource::MemoryStereo {
                    left: left_a,
                    right: right_a,
                },
                512,
            )
            .map_err(|e| format!("spawn streamer a: {e:?}"))?,
        );
        let streamer_b = Arc::new(
            DiskStreamer::spawn(
                DiskStreamSource::MemoryStereo {
                    left: left_b,
                    right: right_b,
                },
                512,
            )
            .map_err(|e| format!("spawn streamer b: {e:?}"))?,
        );
        let sample_a = SampleBuffer::from_mono(&head).with_disk_streamer(Arc::clone(&streamer_a));
        let sample_b = SampleBuffer::from_mono(&head).with_disk_streamer(Arc::clone(&streamer_b));

        let mut bank = SampleBank::new();
        if !bank.insert(0, sample_a.clone()) {
            streamer_a.stop();
            streamer_b.stop();
            return Err("insert sample_a failed".to_string());
        }

        let mut pool = GlobalVoicePool::new();
        let alloc = pool.trigger_voice_with_sample(
            make_region_params(
                TrackId::from_const(0),
                total,
                PlaybackMode::Loop,
                SliceRegion::new(256, total, 256),
            ),
            &sample_a,
            |_, _| false,
        );

        let Some(v) = pool.voice(alloc.voice_index) else {
            streamer_a.stop();
            streamer_b.stop();
            return Err("missing voice after trigger".to_string());
        };
        if !v.active || !v.streaming_from_disk {
            streamer_a.stop();
            streamer_b.stop();
            return Err("voice did not enter disk streaming".to_string());
        }
        let old_streamer_id = v.streamer_id;

        if !bank.insert(0, sample_b) {
            streamer_a.stop();
            streamer_b.stop();
            return Err("replace sample slot failed".to_string());
        }

        streamer_b.start(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while streamer_b.available_frames() < BLOCK_FRAMES {
            if std::time::Instant::now() >= deadline {
                streamer_a.stop();
                streamer_b.stop();
                return Err("replacement streamer did not prefetch".to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let mut out_r = [0.0f32; BLOCK_FRAMES];
        let _ = pool.render_track_voices(
            RackId::ZERO,
            TrackId::from_const(0),
            &bank,
            (&mut out_l, &mut out_r),
            (1.0, 1.0),
        );

        let Some(v_after) = pool.voice(alloc.voice_index) else {
            streamer_a.stop();
            streamer_b.stop();
            return Err("missing voice after render".to_string());
        };
        let stopped_cleanly = !v_after.active && !v_after.streaming_from_disk;
        let no_new_streamer_read =
            out_l.iter().all(|s| s.abs() < 1e-4) && out_r.iter().all(|s| s.abs() < 1e-4);
        let id_changed = streamer_b.instance_id() != old_streamer_id;

        streamer_a.stop();
        streamer_b.stop();

        if !id_changed || !stopped_cleanly || !no_new_streamer_read {
            return Err(
                "stale streaming voice was not stopped cleanly on slot replacement".to_string(),
            );
        }
        Ok(())
    }

    #[test]
    fn shed_lowest_priority_voice_skips_voices_already_in_16_sample_fade() -> Result<(), String> {
        let mut pool = GlobalVoicePool::new();
        let mut p0 = make_region_params(
            TrackId::from_const(0),
            512,
            PlaybackMode::Loop,
            SliceRegion::FULL,
        );
        p0.base.velocity = 0.6;
        let mut p1 = make_region_params(
            TrackId::from_const(1),
            512,
            PlaybackMode::Loop,
            SliceRegion::FULL,
        );
        p1.base.velocity = 0.8;

        let a = pool.trigger_voice_region(p0, |_, _| false);
        let b = pool.trigger_voice_region(p1, |_, _| false);
        if a.voice_index == b.voice_index {
            return Err("expected two distinct active voice slots".to_string());
        }
        if !pool.shed_lowest_priority_voice() {
            return Err("first shed_lowest_priority_voice returned false".to_string());
        }
        let a_faded = pool
            .voice(a.voice_index)
            .is_some_and(|v| v.fade_out_16_rem > 0);
        let b_faded = pool
            .voice(b.voice_index)
            .is_some_and(|v| v.fade_out_16_rem > 0);
        if a_faded == b_faded {
            return Err(format!(
                "expected exactly one shed voice in fade; a_faded={a_faded} b_faded={b_faded}"
            ));
        }
        let (first_idx, second_idx) = if a_faded {
            (a.voice_index, b.voice_index)
        } else {
            (b.voice_index, a.voice_index)
        };
        if !pool.shed_lowest_priority_voice() {
            return Err(
                "second shed_lowest_priority_voice must shed the other voice before fade drain"
                    .to_string(),
            );
        }
        let first_still_fading = pool.voice(first_idx).is_some_and(|v| v.fade_out_16_rem > 0);
        let second_now_fading = pool
            .voice(second_idx)
            .is_some_and(|v| v.fade_out_16_rem > 0);
        if !first_still_fading || !second_now_fading {
            return Err(format!(
                "expected two distinct voices shed; first={first_still_fading} second={second_now_fading}"
            ));
        }
        Ok(())
    }

    #[test]
    fn panic_fade_all_keeps_stretched_voice_active_for_16_sample_fade() -> Result<(), String> {
        let mut bank = SampleBank::new();
        let source = vec![0.6f32; 512];
        if !bank.insert(0, SampleBuffer::from_mono(&source)) {
            return Err("insert sample failed".to_string());
        }
        let mut pool = GlobalVoicePool::new();
        let mut params = make_region_params(
            TrackId::from_const(0),
            512,
            PlaybackMode::Loop,
            SliceRegion::FULL,
        );
        params.stretch_mode = StretchMode::Wsola;
        let alloc = pool.trigger_voice_region(params, |_, _| false);
        if !pool
            .voice(alloc.voice_index)
            .is_some_and(|v| v.active && v.stretch_slot.is_some())
        {
            return Err("expected active stretched voice".to_string());
        }
        pool.panic_fade_all();
        if !pool
            .voice(alloc.voice_index)
            .is_some_and(|v| v.active && v.fade_out_16_rem == 16 && v.stretch_slot.is_some())
        {
            return Err("panic_fade_all hard-cut stretched voice instead of fading".to_string());
        }
        let mut completed = false;
        for _ in 0..8 {
            let mut out_l = [0.0f32; BLOCK_FRAMES];
            let mut out_r = [0.0f32; BLOCK_FRAMES];
            let _ = pool.render_track_voices(
                RackId::ZERO,
                TrackId::from_const(0),
                &bank,
                (&mut out_l, &mut out_r),
                (1.0, 1.0),
            );
            if pool.voice(alloc.voice_index).is_some_and(|v| !v.active) {
                completed = true;
                break;
            }
        }
        if !completed || pool.active_stretch_slot_count() != 0 {
            return Err(format!(
                "stretched voice did not finish fade: completed={completed} slots={}",
                pool.active_stretch_slot_count()
            ));
        }
        Ok(())
    }

    #[test]
    fn streaming_underrun_preserves_start_delay_until_frames_arrive() -> Result<(), String> {
        let total = 512usize;
        let head = vec![0.5f32; 64];
        let left: Arc<[f32]> = vec![0.5f32; total].into();
        let right: Arc<[f32]> = vec![-0.5f32; total].into();
        let streamer = Arc::new(
            DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 256)
                .map_err(|e| format!("spawn streamer: {e:?}"))?,
        );
        streamer.stop();
        let sample = SampleBuffer::from_mono(&head).with_disk_streamer(Arc::clone(&streamer));
        let mut bank = SampleBank::new();
        if !bank.insert(0, sample) {
            streamer.stop();
            return Err("insert sample failed".to_string());
        }
        let mut pool = GlobalVoicePool::new();
        let Some(v) = pool.voice_mut(0) else {
            streamer.stop();
            return Err("missing voice slot".to_string());
        };
        v.active = true;
        v.rack = RackId::ZERO;
        v.track = TrackId::from_const(0);
        v.sample_slot = 0;
        v.streaming_from_disk = true;
        v.disk_stream_loop = false;
        v.streamer_id = streamer.instance_id();
        v.stream_frame_pos = 0;
        v.stream_end_frame = total;
        v.start_delay_samples = 7;
        v.env.set_params(AhdsrParams::new(0, 0, 0, 1.0, 4096));
        v.env.trigger(1.0);

        let stretchers = StretchEnginePool::new();
        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let mut out_r = [0.0f32; BLOCK_FRAMES];
        let rendered =
            render_voice_slot_into(v, 0, &bank, &stretchers, &mut out_l, &mut out_r, 1.0, 1.0);
        if rendered || v.start_delay_samples != 7 {
            let delay = v.start_delay_samples;
            streamer.stop();
            return Err(format!(
                "underrun consumed delay: rendered={rendered} delay={delay}"
            ));
        }

        streamer.start(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while streamer.available_frames() < BLOCK_FRAMES {
            if std::time::Instant::now() >= deadline {
                streamer.stop();
                return Err("streamer did not prefetch frames".to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        out_l.fill(0.0);
        out_r.fill(0.0);
        let rendered =
            render_voice_slot_into(v, 0, &bank, &stretchers, &mut out_l, &mut out_r, 1.0, 1.0);
        let delay_after = v.start_delay_samples;
        let prefix_silent = out_l[..7].iter().all(|s| s.abs() < 1e-6);
        let delayed_audio = out_l[7].abs() > 1e-4;
        streamer.stop();
        if !rendered || delay_after != 0 || !prefix_silent || !delayed_audio {
            return Err(format!(
                "delay after frames invalid: rendered={rendered} delay={delay_after} prefix_silent={prefix_silent} delayed_audio={delayed_audio} out7={}",
                out_l[7]
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod convergence_c35_voice_tag_tests {
    use super::*;

    #[test]
    fn pack_voice_tag_voice62_max_roundtrips_without_edge_collision() {
        let edge = pack_voice_tag(63, 0x03FF_FFFF);
        let tag62 = pack_voice_tag(62, 0x03FF_FFFF);
        let tag_0303 = pack_voice_tag(63, 0x0303_0303);
        assert_ne!(edge, u32::MAX);
        assert_ne!(tag62, u32::MAX);
        assert_ne!(tag62, edge);
        assert_ne!(tag_0303, u32::MAX);
        assert_ne!(tag_0303, edge);
        assert_ne!(tag_0303, tag62);
        assert_ne!(tag62, VOICE_TAG_EDGE_MAX);
        assert_eq!(edge, VOICE_TAG_EDGE_MAX);
        assert_eq!(unpack_voice_tag(edge), Some((63, 0x03FF_FFFF)));
        assert_eq!(unpack_voice_tag(tag62), Some((62, 0x03FF_FFFF)));
        assert_eq!(unpack_voice_tag(tag_0303), Some((63, 0x0303_0303)));
        for voice in 0..GLOBAL_VOICE_COUNT {
            for seq in [1u64, 2, 3, 0x03FF_FFFF] {
                let tag = pack_voice_tag(voice, seq);
                assert_ne!(tag, u32::MAX);
                assert_eq!(unpack_voice_tag(tag), Some((voice, seq as u32)));
            }
        }
    }

    #[test]
    fn live_trigger_seq_skips_zero_low_26_bits_boundary() {
        let mut pool = GlobalVoicePool::new();
        pool.next_seq = 0x03FF_FFFF;
        let params = VoiceTriggerParams {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            sample_slot: 0,
            sample_len: 64,
            playback_mode: PlaybackMode::OneShot,
            velocity: 1.0,
            pitch_semitones: 0.0,
            fine_cents: 0.0,
            choke_group: 0,
            env_params: AhdsrParams::new(0, 0, 0, 1.0, 4096),
            filter_mode: SvfMode::LowPass,
            filter_cutoff_hz: 20_000.0,
            filter_resonance: 0.0,
            sample_offset: 0,
        };
        let first = pool.trigger_voice(params, |_, _| false);
        assert_eq!(
            pool.voice(first.voice_index).map(|v| v.trigger_seq),
            Some(0x03FF_FFFF)
        );
        assert_eq!(pool.next_seq, 0x0400_0001);
        let second = pool.trigger_voice(params, |_, _| false);
        let seq = pool.voice(second.voice_index).map(|v| v.trigger_seq);
        assert_eq!(seq, Some(0x0400_0001));
        assert!(seq.is_some_and(|s| (s & 0x03FF_FFFF) != 0));
    }
}
