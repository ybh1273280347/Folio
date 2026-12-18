use crate::files::{DiskDocument, nonspace_char_count};

/// One open source shared by the editor and reading pane. Keep the last saved
/// revision across local edits and conflicts so writes can verify their base.
pub(crate) struct DocumentBuffer {
    text: String,
    saved: DiskDocument,
    conflict: Option<DiskDocument>,
    deleted: bool,
    dirty: bool,
    /// Cached for editor badges rendered each frame.
    char_count: usize,
}

pub(super) enum SaveOutcome {
    Saved(DiskDocument),
    Conflict(DiskDocument),
}

impl DocumentBuffer {
    pub fn from_disk(document: DiskDocument) -> Self {
        Self {
            char_count: nonspace_char_count(&document.text),
            text: document.text.clone(),
            saved: document,
            conflict: None,
            deleted: false,
            dirty: false,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn saved(&self) -> &DiskDocument {
        &self.saved
    }

    pub fn conflict(&self) -> Option<&DiskDocument> {
        self.conflict.as_ref()
    }

    pub fn is_deleted(&self) -> bool {
        self.deleted
    }

    pub fn char_count(&self) -> usize {
        self.char_count
    }

    pub(super) fn mark_dirty_pending(&mut self) {
        self.dirty = true;
    }

    /// Resolve the pending editor signal even when undo produced identical text.
    pub(super) fn set_text(&mut self, text: String) -> bool {
        self.dirty = text != self.saved.text;
        if self.text == text {
            return false;
        }
        self.char_count = nonspace_char_count(&text);
        self.text = text;
        true
    }

    pub(super) fn replace_from_disk(&mut self, document: DiskDocument) {
        self.char_count = nonspace_char_count(&document.text);
        self.text = document.text.clone();
        self.mark_saved(document);
    }

    /// Commit the file revision after writing the current draft.
    pub(super) fn mark_saved(&mut self, document: DiskDocument) {
        self.saved = document;
        self.conflict = None;
        self.deleted = false;
        self.dirty = false;
    }

    pub(super) fn mark_conflict(&mut self, disk: DiskDocument) {
        self.conflict = Some(disk);
    }

    /// Apply the result of an optimistic disk write. This is the only state
    /// transition used after a document save succeeds or loses its revision race.
    pub(super) fn apply_save(&mut self, outcome: SaveOutcome) -> bool {
        match outcome {
            SaveOutcome::Saved(document) => {
                self.mark_saved(document);
                true
            }
            SaveOutcome::Conflict(disk) => {
                self.mark_conflict(disk);
                false
            }
        }
    }

    /// Apply the file watcher's observation. The editors reload only when it
    /// replaced the buffer's text. A missing file keeps the draft available.
    pub(super) fn observe_disk(&mut self, disk: Option<DiskDocument>) -> bool {
        self.deleted = disk.is_none();
        let Some(disk) = disk else {
            return false;
        };
        if disk.revision == self.saved.revision {
            return false;
        }
        if self.is_dirty() {
            self.mark_conflict(disk);
            return false;
        }
        self.replace_from_disk(disk);
        true
    }
}

#[cfg(test)]
mod char_count_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_before_pending_text_is_published_clears_dirty() {
        let mut buffer = DocumentBuffer::from_disk(DiskDocument {
            text: "saved".to_owned(),
            revision: "original".to_owned(),
        });
        buffer.mark_dirty_pending();
        assert!(buffer.is_dirty());
        assert!(!buffer.set_text("saved".to_owned()));
        assert!(!buffer.is_dirty());
    }

    #[test]
    fn external_changes_and_deletion_preserve_the_unsaved_draft() {
        let mut buffer = DocumentBuffer::from_disk(DiskDocument {
            text: "saved".to_owned(),
            revision: "original".to_owned(),
        });
        buffer.set_text("local draft".to_owned());
        assert!(!buffer.observe_disk(Some(DiskDocument {
            text: "external edit".to_owned(),
            revision: "external".to_owned(),
        })));
        assert_eq!(buffer.conflict().unwrap().revision, "external");
        assert!(!buffer.observe_disk(None));
        assert!(buffer.is_deleted());
        assert!(buffer.is_dirty());
        assert_eq!(buffer.saved().revision, "original");
        assert_eq!(buffer.text(), "local draft");
    }

    #[test]
    fn save_outcome_updates_revision_or_conflict_atomically() {
        let mut buffer = DocumentBuffer::from_disk(DiskDocument {
            text: "draft".to_owned(),
            revision: "r1".to_owned(),
        });
        buffer.set_text("changed".to_owned());
        assert!(!buffer.apply_save(SaveOutcome::Conflict(DiskDocument {
            text: "external".to_owned(),
            revision: "r2".to_owned(),
        })));
        assert_eq!(buffer.conflict().map(|disk| disk.revision.as_str()), Some("r2"));
        assert!(buffer.apply_save(SaveOutcome::Saved(DiskDocument {
            text: "changed".to_owned(),
            revision: "r3".to_owned(),
        })));
        assert_eq!(buffer.saved().revision, "r3");
        assert!(buffer.conflict().is_none());
        assert!(!buffer.is_dirty());
    }
}
