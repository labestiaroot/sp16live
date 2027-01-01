use sp16_core::{RackId, TrackId};

use crate::grid::clamp_bpm_x100;
use crate::pattern::{clamp_choke_group, PPQ};

/// Maximum number of simultaneously pending sample-accurate note-offs (`#![no_std]`, zero alloc).
pub const MAX_PENDING_NOTE_OFFS: usize = 256;

/// Converts a sequencer gate duration in PPQ ticks into exact audio sample frames.
///
/// Returns `0` when `gate_ticks == 0` or `sample_rate == 0`; otherwise clamps to `>= 1` sample
/// so non-zero gate lengths always schedule a valid future note-off.
#[inline]
pub const fn gate_ticks_to_samples(gate_ticks: u16, bpm_x100: u32, sample_rate: u32) -> u64 {
    if gate_ticks == 0 || sample_rate == 0 {
        return 0;
    }
    let bpm = clamp_bpm_x100(bpm_x100) as u128;
    let num = (gate_ticks as u128) * 6_000u128 * (sample_rate as u128);
    let den = bpm * (PPQ as u128);
    let samples = (num / den) as u64;
    if samples == 0 {
        1
    } else {
        samples
    }
}

/// Sample-accurate scheduled Note-Off record keyed by `due_sample`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct NoteOffEvent {
    pub due_sample: u64,
    pub rack: RackId,
    pub track: TrackId,
    pub note: u8,
    pub voice_tag: u32,
    pub choke_group: u8,
}

impl NoteOffEvent {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            due_sample: u64::MAX,
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            note: 0,
            voice_tag: 0,
            choke_group: 0,
        }
    }

    #[inline]
    pub const fn new(
        due_sample: u64,
        rack: RackId,
        track: TrackId,
        note: u8,
        voice_tag: u32,
    ) -> Self {
        Self {
            due_sample,
            rack,
            track,
            note: if note > 127 { 127 } else { note },
            voice_tag,
            choke_group: 0,
        }
    }

    #[inline]
    pub const fn with_choke_group(mut self, choke_group: u8) -> Self {
        self.choke_group = clamp_choke_group(choke_group);
        self
    }

    #[inline]
    const fn order_lt(&self, other: &Self) -> bool {
        if self.due_sample != other.due_sample {
            return self.due_sample < other.due_sample;
        }
        if self.rack.get() != other.rack.get() {
            return self.rack.get() < other.rack.get();
        }
        if self.track.get() != other.track.get() {
            return self.track.get() < other.track.get();
        }
        if self.note != other.note {
            return self.note < other.note;
        }
        self.voice_tag < other.voice_tag
    }
}

impl Default for NoteOffEvent {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

/// Fixed-capacity `#![no_std]` binary min-heap for sample-accurate gated Note-Off scheduling.
///
/// Supports O(1) peek, O(log N) schedule/pop, forced-earliest eviction on overflow (preventing
/// stuck MIDI notes), and clean choke-group / track / rack / transport-stop cancellation.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct NoteOffScheduler {
    heap: [NoteOffEvent; MAX_PENDING_NOTE_OFFS],
    len: usize,
}

impl NoteOffScheduler {
    #[inline]
    pub const fn new() -> Self {
        Self {
            heap: [NoteOffEvent::empty(); MAX_PENDING_NOTE_OFFS],
            len: 0,
        }
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub const fn is_full(&self) -> bool {
        self.len >= MAX_PENDING_NOTE_OFFS
    }

    #[inline]
    pub const fn capacity(&self) -> usize {
        MAX_PENDING_NOTE_OFFS
    }

    #[inline]
    pub fn peek(&self) -> Option<&NoteOffEvent> {
        if self.len == 0 {
            None
        } else {
            Some(&self.heap[0])
        }
    }

    /// Schedules a Note-Off event in O(log N).
    ///
    /// If the heap is already at `MAX_PENDING_NOTE_OFFS`, the earliest due Note-Off is popped
    /// and returned as `Some(evicted)` so the caller can release it immediately (zero stuck notes).
    pub fn schedule(&mut self, event: NoteOffEvent) -> Option<NoteOffEvent> {
        let evicted = if self.len >= MAX_PENDING_NOTE_OFFS {
            self.pop_earliest()
        } else {
            None
        };
        let idx = self.len;
        self.heap[idx] = event;
        self.len += 1;
        self.sift_up(idx);
        evicted
    }

    /// Updates an existing pending Note-Off matching `(rack, track, voice_tag)` if present,
    /// otherwise inserts a new entry. Returns any evicted Note-Off if the heap was full.
    pub fn schedule_or_replace_voice(&mut self, event: NoteOffEvent) -> Option<NoteOffEvent> {
        let mut i = 0usize;
        while i < self.len {
            let cur = &self.heap[i];
            if cur.rack == event.rack
                && cur.track == event.track
                && cur.voice_tag == event.voice_tag
            {
                let old = self.heap[i];
                self.heap[i] = event;
                if event.order_lt(&old) {
                    self.sift_up(i);
                } else {
                    self.sift_down(i);
                }
                return None;
            }
            i += 1;
        }
        self.schedule(event)
    }

    /// Pops and returns the earliest scheduled Note-Off in O(log N).
    pub fn pop_earliest(&mut self) -> Option<NoteOffEvent> {
        if self.len == 0 {
            return None;
        }
        let top = self.heap[0];
        self.len -= 1;
        if self.len > 0 {
            self.heap[0] = self.heap[self.len];
            self.heap[self.len] = NoteOffEvent::empty();
            self.sift_down(0);
        } else {
            self.heap[0] = NoteOffEvent::empty();
        }
        Some(top)
    }

    /// Pops all Note-Offs with `due_sample < up_to_sample_excl` in ascending `due_sample` order.
    pub fn pop_due(&mut self, up_to_sample_excl: u64, out: &mut [NoteOffEvent]) -> usize {
        let mut written = 0usize;
        while written < out.len() && self.len > 0 && self.heap[0].due_sample < up_to_sample_excl {
            if let Some(ev) = self.pop_earliest() {
                out[written] = ev;
                written += 1;
            } else {
                break;
            }
        }
        written
    }

    /// Pops all Note-Offs with `due_sample <= up_to_sample_incl` in ascending `due_sample` order.
    pub fn pop_due_inclusive(&mut self, up_to_sample_incl: u64, out: &mut [NoteOffEvent]) -> usize {
        let mut written = 0usize;
        while written < out.len() && self.len > 0 && self.heap[0].due_sample <= up_to_sample_incl {
            if let Some(ev) = self.pop_earliest() {
                out[written] = ev;
                written += 1;
            } else {
                break;
            }
        }
        written
    }

    /// Cancels a single pending voice matching `(rack, track, voice_tag)`.
    pub fn cancel_voice(
        &mut self,
        rack: RackId,
        track: TrackId,
        voice_tag: u32,
    ) -> Option<NoteOffEvent> {
        let mut i = 0usize;
        while i < self.len {
            let cur = self.heap[i];
            if cur.rack == rack && cur.track == track && cur.voice_tag == voice_tag {
                self.remove_at(i);
                return Some(cur);
            }
            i += 1;
        }
        None
    }

    /// Extends any pending Note-Offs for `(rack, track)` so their `due_sample` is at least
    /// `min_due_sample` (used by `StepKind::Tie` to sustain a held note across tie steps).
    ///
    /// Returns the number of updated entries.
    pub fn extend_track_due(&mut self, rack: RackId, track: TrackId, min_due_sample: u64) -> usize {
        let mut changed = 0usize;
        let mut i = 0usize;
        while i < self.len {
            let ev = &mut self.heap[i];
            if ev.rack == rack && ev.track == track && ev.due_sample < min_due_sample {
                ev.due_sample = min_due_sample;
                changed += 1;
            }
            i += 1;
        }
        if changed > 0 {
            self.heapify();
        }
        changed
    }

    /// Cancels all pending Note-Offs for `(rack, track)` and writes them into `out_cancelled`.
    pub fn cancel_track(
        &mut self,
        rack: RackId,
        track: TrackId,
        out_cancelled: &mut [NoteOffEvent],
    ) -> usize {
        self.cancel_where(|ev| ev.rack == rack && ev.track == track, out_cancelled)
    }

    /// Cancels all pending Note-Offs for an entire Rack and writes them into `out_cancelled`.
    pub fn cancel_rack(&mut self, rack: RackId, out_cancelled: &mut [NoteOffEvent]) -> usize {
        self.cancel_where(|ev| ev.rack == rack, out_cancelled)
    }

    /// Cancels all pending Note-Offs belonging to peer tracks in `rack` matching `peer_track_mask`
    /// (designed to pair directly with `SequencerGrid::choke_peers_in_rack`).
    pub fn cancel_choke_peers(
        &mut self,
        rack: RackId,
        peer_track_mask: u16,
        out_cancelled: &mut [NoteOffEvent],
    ) -> usize {
        if peer_track_mask == 0 {
            return 0;
        }
        self.cancel_where(
            |ev| ev.rack == rack && ((peer_track_mask >> ev.track.index()) & 1) != 0,
            out_cancelled,
        )
    }

    /// Cancels all pending Note-Offs in `rack` belonging to `choke_group` (`1..=8`), excluding `source_track`.
    pub fn cancel_choke_group(
        &mut self,
        rack: RackId,
        source_track: TrackId,
        choke_group: u8,
        out_cancelled: &mut [NoteOffEvent],
    ) -> usize {
        let group = clamp_choke_group(choke_group);
        if group == 0 {
            return 0;
        }
        self.cancel_where(
            |ev| ev.rack == rack && ev.track != source_track && ev.choke_group == group,
            out_cancelled,
        )
    }

    /// Drains pending Note-Offs in chronological order up to `out_cancelled.len()` entries.
    /// Entries that do not fit remain queued for a subsequent drain.
    pub fn drain_all(&mut self, out_cancelled: &mut [NoteOffEvent]) -> usize {
        let mut written = 0usize;
        while written < out_cancelled.len() {
            if let Some(ev) = self.pop_earliest() {
                out_cancelled[written] = ev;
                written += 1;
            } else {
                break;
            }
        }
        written
    }

    /// Immediately clears all pending Note-Offs without emitting them.
    pub fn clear(&mut self) {
        let mut i = 0usize;
        while i < self.len {
            self.heap[i] = NoteOffEvent::empty();
            i += 1;
        }
        self.len = 0;
    }

    fn cancel_where<P>(&mut self, mut predicate: P, out_cancelled: &mut [NoteOffEvent]) -> usize
    where
        P: FnMut(&NoteOffEvent) -> bool,
    {
        let mut cancelled = 0usize;
        let mut write = 0usize;
        let old_len = self.len;
        let mut read = 0usize;

        while read < old_len {
            let ev = self.heap[read];
            if cancelled < out_cancelled.len() && predicate(&ev) {
                out_cancelled[cancelled] = ev;
                cancelled += 1;
            } else {
                self.heap[write] = ev;
                write += 1;
            }
            read += 1;
        }

        let mut clear_idx = write;
        while clear_idx < old_len {
            self.heap[clear_idx] = NoteOffEvent::empty();
            clear_idx += 1;
        }
        self.len = write;
        self.heapify();
        cancelled
    }

    fn remove_at(&mut self, idx: usize) {
        if idx >= self.len {
            return;
        }
        self.len -= 1;
        if idx == self.len {
            self.heap[idx] = NoteOffEvent::empty();
            return;
        }
        let removed = self.heap[idx];
        let moved = self.heap[self.len];
        self.heap[idx] = moved;
        self.heap[self.len] = NoteOffEvent::empty();
        if moved.order_lt(&removed) {
            self.sift_up(idx);
        } else {
            self.sift_down(idx);
        }
    }

    fn heapify(&mut self) {
        if self.len <= 1 {
            return;
        }
        let mut idx = self.len / 2;
        while idx > 0 {
            idx -= 1;
            self.sift_down(idx);
        }
    }

    fn sift_up(&mut self, mut idx: usize) {
        while idx > 0 {
            let parent = (idx - 1) / 2;
            if self.heap[idx].order_lt(&self.heap[parent]) {
                self.heap.swap(idx, parent);
                idx = parent;
            } else {
                break;
            }
        }
    }

    fn sift_down(&mut self, mut idx: usize) {
        loop {
            let left = idx * 2 + 1;
            if left >= self.len {
                break;
            }
            let right = left + 1;
            let smallest = if right < self.len && self.heap[right].order_lt(&self.heap[left]) {
                right
            } else {
                left
            };
            if self.heap[smallest].order_lt(&self.heap[idx]) {
                self.heap.swap(idx, smallest);
                idx = smallest;
            } else {
                break;
            }
        }
    }
}

impl Default for NoteOffScheduler {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod convergence_c38_note_off_tests {
    use super::*;

    #[test]
    fn drain_all_preserves_overflow_when_output_buffer_is_small() {
        let mut sched = NoteOffScheduler::new();
        let rack = RackId::from_const(0);
        let track = TrackId::from_const(0);
        let _ = sched.schedule(NoteOffEvent::new(10, rack, track, 60, 1));
        let _ = sched.schedule(NoteOffEvent::new(20, rack, track, 61, 2));
        let _ = sched.schedule(NoteOffEvent::new(30, rack, track, 62, 3));

        let mut out = [NoteOffEvent::empty(); 2];
        assert_eq!(sched.drain_all(&mut out), 2);
        assert_eq!(out[0].due_sample, 10);
        assert_eq!(out[1].due_sample, 20);
        assert_eq!(sched.len(), 1);
        assert_eq!(sched.peek().map(|ev| ev.due_sample), Some(30));

        let mut rest = [NoteOffEvent::empty(); 2];
        assert_eq!(sched.drain_all(&mut rest), 1);
        assert_eq!(rest[0].due_sample, 30);
        assert!(sched.is_empty());
    }

    #[test]
    fn cancel_where_preserves_overflow_entries() {
        let mut sched = NoteOffScheduler::new();
        let rack = RackId::from_const(1);
        let track = TrackId::from_const(2);
        let _ = sched.schedule(NoteOffEvent::new(10, rack, track, 60, 1));
        let _ = sched.schedule(NoteOffEvent::new(20, rack, track, 61, 2));
        let _ = sched.schedule(NoteOffEvent::new(30, rack, track, 62, 3));

        let mut out = [NoteOffEvent::empty(); 1];
        assert_eq!(sched.cancel_track(rack, track, &mut out), 1);
        assert_eq!(sched.len(), 2);

        let mut rest = [NoteOffEvent::empty(); 2];
        assert_eq!(sched.cancel_track(rack, track, &mut rest), 2);
        assert!(sched.is_empty());
    }
}
