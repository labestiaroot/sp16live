use sp16_core::{RackId, TrackId, RACK_COUNT};

/// Target scope for quantized Pattern Launch (`WF-10`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum PatternLaunchScope {
    All,
    Rack(RackId),
    Track(RackId, TrackId),
}

/// Quantization boundary mode for Pattern Launch and Arm Mute Latch commits.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum LaunchQuantize {
    #[default]
    Bar,
    Beat,
    Immediate,
    Exclusive,
}

/// Atomic commit summary emitted when an `ArmMuteLatch` commits on a quantized boundary.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct CommitReport {
    pub racks_toggled: u16,
    pub tracks_toggled: [u16; RACK_COUNT],
    pub committed_at_tick: u64,
}

impl CommitReport {
    #[inline]
    pub const fn empty(committed_at_tick: u64) -> Self {
        Self {
            racks_toggled: 0,
            tracks_toggled: [0; RACK_COUNT],
            committed_at_tick,
        }
    }

    #[inline]
    pub const fn any_changed(&self) -> bool {
        if self.racks_toggled != 0 {
            return true;
        }
        let mut r = 0usize;
        while r < RACK_COUNT {
            if self.tracks_toggled[r] != 0 {
                return true;
            }
            r += 1;
        }
        false
    }
}

/// Arm Mute Latch state machine (`INV-V3-14`, `WF-11`).
///
/// Stages Rack and Track mute toggles without altering live audio until the
/// quantized Bar/Beat boundary (or manual commit), where all staged mutes
/// flip atomically inside the exact same audio block.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ArmMuteLatch {
    pub armed: bool,
    pub staged_rack_mute_mask: u16,
    pub staged_track_mute_mask: [u16; RACK_COUNT],
    pub commit_quantize: LaunchQuantize,
}

impl ArmMuteLatch {
    #[inline]
    pub const fn new() -> Self {
        Self {
            armed: false,
            staged_rack_mute_mask: 0,
            staged_track_mute_mask: [0; RACK_COUNT],
            commit_quantize: LaunchQuantize::Bar,
        }
    }

    #[inline]
    pub const fn arm(&mut self) {
        self.armed = true;
    }

    #[inline]
    pub const fn arm_with_quantize(&mut self, quantize: LaunchQuantize) {
        self.commit_quantize = quantize;
        self.armed = true;
    }

    #[inline]
    pub const fn cancel(&mut self) {
        self.armed = false;
        self.staged_rack_mute_mask = 0;
        self.staged_track_mute_mask = [0; RACK_COUNT];
    }

    #[inline]
    pub const fn set_commit_quantize(&mut self, quantize: LaunchQuantize) {
        self.commit_quantize = quantize;
    }

    #[inline]
    pub const fn stage_rack_toggle(&mut self, rack: RackId) {
        if self.armed {
            self.staged_rack_mute_mask ^= 1u16 << rack.index();
        }
    }

    #[inline]
    pub const fn stage_track_toggle(&mut self, rack: RackId, track: TrackId) {
        if self.armed {
            self.staged_track_mute_mask[rack.index()] ^= 1u16 << track.index();
        }
    }

    #[inline]
    pub const fn is_rack_staged(&self, rack: RackId) -> bool {
        ((self.staged_rack_mute_mask >> rack.index()) & 1) != 0
    }

    #[inline]
    pub const fn is_track_staged(&self, rack: RackId, track: TrackId) -> bool {
        ((self.staged_track_mute_mask[rack.index()] >> track.index()) & 1) != 0
    }

    #[inline]
    pub const fn has_staged_changes(&self) -> bool {
        if self.staged_rack_mute_mask != 0 {
            return true;
        }
        let mut r = 0usize;
        while r < RACK_COUNT {
            if self.staged_track_mute_mask[r] != 0 {
                return true;
            }
            r += 1;
        }
        false
    }

    #[inline]
    pub(crate) const fn take_commit(&mut self, committed_at_tick: u64) -> CommitReport {
        let report = CommitReport {
            racks_toggled: self.staged_rack_mute_mask,
            tracks_toggled: self.staged_track_mute_mask,
            committed_at_tick,
        };
        self.cancel();
        report
    }
}

impl Default for ArmMuteLatch {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}
