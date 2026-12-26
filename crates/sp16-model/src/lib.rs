#![forbid(unsafe_code)]

use std::collections::VecDeque;

use sp16_core::{
    FocusContext, PadMode, RackId, RackLayer, ScreenId, TrackId, RACK_COUNT, TRACK_COUNT,
};

pub const MAX_UNDO_GROUPS: usize = 256;
pub const MIN_BPM_X100: u16 = 2_000;
pub const MAX_BPM_X100: u16 = 30_000;
pub const DEFAULT_BPM_X100: u16 = 12_000;
pub const DEFAULT_TRACK_GAIN_MILLI: u16 = 1_000;
pub const MAX_TRACK_GAIN_MILLI: u16 = 2_000;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Command {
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
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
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
    BpmX100 {
        before: u16,
        after: u16,
    },
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum UndoError {
    TransactionAlreadyOpen,
    NoActiveTransaction,
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct UndoGroup {
    pub tx_id: u64,
    pub label_id: u16,
    pub ops: Vec<ReversibleOp>,
}

#[derive(Clone, Debug)]
pub struct UndoLog {
    past: VecDeque<UndoGroup>,
    future: Vec<UndoGroup>,
    active_tx: Option<UndoGroup>,
    max_groups: usize,
    next_tx_id: u64,
}

impl UndoLog {
    pub fn new() -> Self {
        Self::with_capacity(MAX_UNDO_GROUPS)
    }

    pub fn with_capacity(max_groups: usize) -> Self {
        let cap = max_groups.max(1);
        Self {
            past: VecDeque::with_capacity(cap.min(MAX_UNDO_GROUPS)),
            future: Vec::new(),
            active_tx: None,
            max_groups: cap,
            next_tx_id: 1,
        }
    }

    pub fn begin_tx(&mut self, label_id: u16) -> Result<u64, UndoError> {
        if self.active_tx.is_some() {
            return Err(UndoError::TransactionAlreadyOpen);
        }
        let tx_id = self.next_tx_id;
        self.next_tx_id = self.next_tx_id.wrapping_add(1).max(1);
        self.active_tx = Some(UndoGroup {
            tx_id,
            label_id,
            ops: Vec::new(),
        });
        Ok(tx_id)
    }

    pub fn record(&mut self, op: ReversibleOp) -> Result<(), UndoError> {
        match self.active_tx.as_mut() {
            Some(group) => {
                group.ops.push(op);
                Ok(())
            }
            None => Err(UndoError::NoActiveTransaction),
        }
    }

    pub fn commit_tx(&mut self) -> Result<Option<u64>, UndoError> {
        let Some(group) = self.active_tx.take() else {
            return Err(UndoError::NoActiveTransaction);
        };
        if group.ops.is_empty() {
            return Ok(None);
        }
        let tx_id = group.tx_id;
        self.future.clear();
        if self.past.len() >= self.max_groups {
            let _ = self.past.pop_front();
        }
        self.past.push_back(group);
        Ok(Some(tx_id))
    }

    pub fn rollback_tx(&mut self) -> Result<Vec<ReversibleOp>, UndoError> {
        let Some(mut group) = self.active_tx.take() else {
            return Err(UndoError::NoActiveTransaction);
        };
        group.ops.reverse();
        Ok(group.ops)
    }

    pub fn undo(&mut self) -> Option<Vec<ReversibleOp>> {
        if self.active_tx.is_some() {
            return None;
        }
        let group = self.past.pop_back()?;
        let mut inverse_order = group.ops.clone();
        inverse_order.reverse();
        self.future.push(group);
        Some(inverse_order)
    }

    pub fn redo(&mut self) -> Option<Vec<ReversibleOp>> {
        if self.active_tx.is_some() {
            return None;
        }
        let group = self.future.pop()?;
        let forward_order = group.ops.clone();
        if self.past.len() >= self.max_groups {
            let _ = self.past.pop_front();
        }
        self.past.push_back(group);
        Some(forward_order)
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

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct AppSnapshot {
    pub revision: u64,
    pub focus: FocusContext,
    pub active_screen: ScreenId,
    pub playing: bool,
    pub bpm_x100: u16,
    pub selected_track_gain_milli: u16,
    pub selected_track_muted: bool,
    pub undo_depth: usize,
    pub redo_depth: usize,
}

#[derive(Clone, Debug)]
pub struct AppModel {
    focus: FocusContext,
    active_screen: ScreenId,
    playing: bool,
    bpm_x100: u16,
    track_gain_milli: [[u16; TRACK_COUNT]; RACK_COUNT],
    track_muted: [[bool; TRACK_COUNT]; RACK_COUNT],
    revision: u64,
    undo_log: UndoLog,
}

impl AppModel {
    pub fn new() -> Self {
        Self {
            focus: FocusContext::default(),
            active_screen: ScreenId::Home,
            playing: false,
            bpm_x100: DEFAULT_BPM_X100,
            track_gain_milli: [[DEFAULT_TRACK_GAIN_MILLI; TRACK_COUNT]; RACK_COUNT],
            track_muted: [[false; TRACK_COUNT]; RACK_COUNT],
            revision: 0,
            undo_log: UndoLog::new(),
        }
    }

    #[inline]
    pub fn focus(&self) -> &FocusContext {
        &self.focus
    }

    #[inline]
    pub fn bpm_x100(&self) -> u16 {
        self.bpm_x100
    }

    #[inline]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    #[inline]
    pub fn track_gain_milli(&self, rack: RackId, track: TrackId) -> u16 {
        self.track_gain_milli[rack.index()][track.index()]
    }

    #[inline]
    pub fn track_muted(&self, rack: RackId, track: TrackId) -> bool {
        self.track_muted[rack.index()][track.index()]
    }

    #[inline]
    pub fn undo_log(&self) -> &UndoLog {
        &self.undo_log
    }

    pub fn begin_tx(&mut self, label_id: u16) -> Result<u64, UndoError> {
        self.undo_log.begin_tx(label_id)
    }

    pub fn commit_tx(&mut self) -> Result<Option<u64>, UndoError> {
        self.undo_log.commit_tx()
    }

    pub fn rollback_tx(&mut self) -> Result<(), UndoError> {
        let ops = self.undo_log.rollback_tx()?;
        if !ops.is_empty() {
            for op in ops {
                self.apply_op_before(op);
            }
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn dispatch(&mut self, cmd: Command) {
        match cmd {
            Command::Undo => {
                if let Some(ops) = self.undo_log.undo() {
                    for op in ops {
                        self.apply_op_before(op);
                    }
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::Redo => {
                if let Some(ops) = self.undo_log.redo() {
                    for op in ops {
                        self.apply_op_after(op);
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
            reversible => {
                if let Some(op) = self.build_reversible_op(reversible) {
                    self.apply_op_after(op);
                    self.record_op(op);
                    self.revision = self.revision.wrapping_add(1);
                }
            }
        }
    }

    pub fn snapshot(&self) -> AppSnapshot {
        let r = self.focus.focused_rack.index();
        let t = self.focus.selected_track.index();
        AppSnapshot {
            revision: self.revision,
            focus: self.focus,
            active_screen: self.active_screen,
            playing: self.playing,
            bpm_x100: self.bpm_x100,
            selected_track_gain_milli: self.track_gain_milli[r][t],
            selected_track_muted: self.track_muted[r][t],
            undo_depth: self.undo_log.undo_len(),
            redo_depth: self.undo_log.redo_len(),
        }
    }

    fn build_reversible_op(&self, cmd: Command) -> Option<ReversibleOp> {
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
                let before = self.track_gain_milli[rack.index()][track.index()];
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
            Command::SetTrackMute { rack, track, muted } => {
                let before = self.track_muted[rack.index()][track.index()];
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
            Command::TogglePlay | Command::Stop | Command::Undo | Command::Redo => None,
        }
    }

    fn record_op(&mut self, op: ReversibleOp) {
        if self.undo_log.has_active_tx() {
            let _ = self.undo_log.record(op);
        } else if self.undo_log.begin_tx(0).is_ok() {
            let _ = self.undo_log.record(op);
            let _ = self.undo_log.commit_tx();
        }
    }

    fn apply_op_after(&mut self, op: ReversibleOp) {
        match op {
            ReversibleOp::Focus { after, .. } => self.focus = after,
            ReversibleOp::Screen { after, .. } => self.active_screen = after,
            ReversibleOp::TrackGainMilli {
                rack, track, after, ..
            } => {
                self.track_gain_milli[rack.index()][track.index()] = after;
            }
            ReversibleOp::TrackMute {
                rack, track, after, ..
            } => {
                self.track_muted[rack.index()][track.index()] = after;
            }
            ReversibleOp::BpmX100 { after, .. } => self.bpm_x100 = after,
        }
    }

    fn apply_op_before(&mut self, op: ReversibleOp) {
        match op {
            ReversibleOp::Focus { before, .. } => self.focus = before,
            ReversibleOp::Screen { before, .. } => self.active_screen = before,
            ReversibleOp::TrackGainMilli {
                rack,
                track,
                before,
                ..
            } => {
                self.track_gain_milli[rack.index()][track.index()] = before;
            }
            ReversibleOp::TrackMute {
                rack,
                track,
                before,
                ..
            } => {
                self.track_muted[rack.index()][track.index()] = before;
            }
            ReversibleOp::BpmX100 { before, .. } => self.bpm_x100 = before,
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
}
