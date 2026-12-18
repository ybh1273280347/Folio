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

    pub(super) fn live_draft_text(&self) -> Option<&str> {
        (self.is_dirty() && !self.is_deleted()).then(|| self.text())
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

    /// Prepared replacements may include unsaved text, but never overwrite an unresolved
    /// conflict or apply to a draft whose text changed during preparation.
    pub(super) fn replacement_revision(&self, prepared_text: Option<&str>) -> Option<&str> {
        (!self.deleted && self.conflict.is_none() && prepared_text.is_none_or(|text| text == self.text))
            .then_some(self.saved.revision.as_str())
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
        if self.text != document.text {
            self.char_count = nonspace_char_count(&document.text);
            self.text.clone_from(&document.text);
        }
        self.saved = document;
        self.conflict = None;
        self.deleted = false;
        self.dirty = false;
    }

    /// Apply the result of an optimistic disk write. This is the only state
    /// transition used after a document save succeeds or loses its revision race.
    pub(super) fn apply_save(&mut self, outcome: SaveOutcome) -> bool {
        match outcome {
            SaveOutcome::Saved(document) => {
                self.replace_from_disk(document);
                true
            }
            SaveOutcome::Conflict(disk) => {
                self.conflict = Some(disk);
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
            self.conflict = Some(disk);
            return false;
        }
        self.replace_from_disk(disk);
        true
    }
}

#[cfg(test)]
mod char_count_tests;

#[cfg(test)]
mod behavior_tests;
