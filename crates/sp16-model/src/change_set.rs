//! ChangeSet & DirtyChunks for structural project edits (`PRD §5.3`).

/// The kind of project change recorded in a [`ChangeSet`].
#[derive(Copy, Clone, Default, Eq, PartialEq, Hash, Debug)]
pub enum ChangeKind {
    #[default]
    Param,
    Scene,
    Rack,
    Track,
    Pattern,
    Steps,
    Locks,
    Name,
    Sample,
    Effect,
    Afs,
    Lfo,
    Motion,
    Arranger,
    Ribbon,
    Midi,
}

/// Holds per-project dirty flags for structural changes.
#[derive(Clone, Debug, Default)]
pub struct DirtyChunks {
    pub project: bool,
    pub scene_mask: u16,
}

impl DirtyChunks {
    #[inline]
    pub fn mark_project(&mut self) {
        self.project = true;
    }

    #[inline]
    pub fn mark_scene(&mut self, idx: u16) {
        self.scene_mask |= 1 << idx;
    }

    #[inline]
    pub fn merge(&mut self, other: &mut Self) {
        if other.project {
            self.project = true;
        }
        self.scene_mask |= other.scene_mask;
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        !self.project && self.scene_mask == 0
    }
}

/// A recorded change set containing parameter and structural edits.
#[derive(Clone, Debug)]
pub struct ChangeSet {
    pub kind: ChangeKind,
    pub dirty_chunks: DirtyChunks,
}

impl ChangeSet {
    #[inline]
    pub fn record_param(&mut self) {
        self.kind = ChangeKind::Param;
        self.dirty_chunks.mark_project();
    }

    #[inline]
    pub fn record_structural(&mut self, kind: ChangeKind) {
        self.kind = kind;
        self.dirty_chunks.mark_project();
    }

    #[inline]
    pub fn merge(&mut self, other: &mut Self) {
        self.kind = other.kind;
        self.dirty_chunks.merge(&mut other.dirty_chunks);
    }

    #[inline]
    pub fn dirty_chunks(&self) -> DirtyChunks {
        self.dirty_chunks.clone()
    }
}

impl Default for ChangeSet {
    fn default() -> Self {
        Self {
            kind: ChangeKind::Param,
            dirty_chunks: DirtyChunks::default(),
        }
    }
}

#[cfg(test)]
mod change_set_tests {
    use super::*;

    #[test]
    fn dirty_chunks_default_is_empty() {
        let dc = DirtyChunks::default();
        assert!(dc.is_empty());
    }

    #[test]
    fn dirty_chunks_mark_project() {
        let mut dc = DirtyChunks::default();
        dc.mark_project();
        assert!(dc.project);
        assert_eq!(dc.scene_mask, 0);
    }

    #[test]
    fn dirty_chunks_mark_scene() {
        let mut dc = DirtyChunks::default();
        dc.mark_scene(0);
        assert!(!dc.project);
        assert_eq!(dc.scene_mask, 1);
    }

    #[test]
    fn dirty_chunks_merge() {
        let mut dc1 = DirtyChunks::default();
        dc1.mark_project();
        dc1.mark_scene(1);

        let mut dc2 = DirtyChunks::default();
        dc2.mark_scene(2);

        dc1.merge(&mut dc2);
        assert!(dc1.project);
        assert_eq!(dc1.scene_mask, (1 << 1) | (1 << 2));
    }

    #[test]
    fn change_set_record_param() {
        let mut cs = ChangeSet::default();
        cs.record_param();
        assert_eq!(cs.kind, ChangeKind::Param);
        assert!(cs.dirty_chunks.project);
    }

    #[test]
    fn change_set_record_structural() {
        let mut cs = ChangeSet::default();
        cs.record_structural(ChangeKind::Scene);
        assert_eq!(cs.kind, ChangeKind::Scene);
        assert!(cs.dirty_chunks.project);
    }

    #[test]
    fn change_set_merge() {
        let mut cs1 = ChangeSet::default();
        cs1.record_param();

        let mut cs2 = ChangeSet::default();
        cs2.record_structural(ChangeKind::Scene);

        cs1.merge(&mut cs2);
        assert_eq!(cs1.kind, ChangeKind::Scene);
    }

    #[test]
    fn change_set_dirty_chunks() {
        let cs = ChangeSet::default();
        let dc = cs.dirty_chunks();
        assert!(dc.is_empty());
    }
}
