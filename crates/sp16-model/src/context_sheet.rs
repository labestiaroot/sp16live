//! 1-hand Context Action Sheet (`SHIFT + SelectorPush`, `PRD §5`, `WF-15` / `WF-17`).

use crate::project::TrackModel;

/// Deterministic 1-hand context actions surfaced by `SHIFT + SelectorPush`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ContextAction {
    CopyTrack,
    PasteTrack,
    ClearTrack,
    DuplicateRack,
    ClearPattern,
    AssignProphet6,
}

impl ContextAction {
    pub const ALL: [Self; 6] = [
        Self::CopyTrack,
        Self::PasteTrack,
        Self::ClearTrack,
        Self::DuplicateRack,
        Self::ClearPattern,
        Self::AssignProphet6,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::CopyTrack => "COPY TRACK",
            Self::PasteTrack => "PASTE TRACK",
            Self::ClearTrack => "CLEAR TRACK",
            Self::DuplicateRack => "DUPLICATE RACK",
            Self::ClearPattern => "CLEAR PATTERN",
            Self::AssignProphet6 => "ASSIGN PROPHET-6",
        }
    }

    #[inline]
    pub const fn is_destructive(self) -> bool {
        matches!(
            self,
            Self::ClearTrack | Self::DuplicateRack | Self::ClearPattern
        )
    }
}

/// Authoritative state of the 1-hand Context Action Sheet modal.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ContextSheetState {
    pub open: bool,
    pub selected: usize,
    pub clipboard_track: Option<TrackModel>,
}

impl ContextSheetState {
    pub const fn new() -> Self {
        Self {
            open: false,
            selected: 0,
            clipboard_track: None,
        }
    }

    #[inline]
    pub fn selected_action(&self) -> ContextAction {
        ContextAction::ALL
            .get(self.selected)
            .copied()
            .unwrap_or(ContextAction::CopyTrack)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_sheet_state_defaults_closed_with_empty_clipboard() {
        let state = ContextSheetState::new();
        assert!(!state.open);
        assert_eq!(state.selected, 0);
        assert!(state.clipboard_track.is_none());
        assert_eq!(state.selected_action(), ContextAction::CopyTrack);
    }
}
