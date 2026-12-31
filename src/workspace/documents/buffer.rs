use std::borrow::Cow;
use std::sync::Arc;
use crate::canvas::CanvasDraft;

use crate::files::{DiskDocument, nonspace_char_count};
use gpui_kit::SharedString;
use markdown_editor::SourceSnapshot;

enum BufferContent {
    Shared(SharedString),
    Snapshot(SourceSnapshot),
    Canvas(Box<CanvasContent>),
}

struct CanvasContent {
    current: Arc<CanvasDraft>,
    saved: Arc<CanvasDraft>,
    prepare: Option<gpui_kit::Task<()>>,
}

impl BufferContent {
    fn as_str(&self) -> &str {
        match self {
            Self::Shared(text) => text.as_str(),
            Self::Snapshot(snapshot) => snapshot.text().as_str(),
            Self::Canvas(canvas) => canvas.current.text(),
        }
    }

    fn eq_str(&self, other: &str) -> bool {
        match self {
            Self::Shared(text) => text.as_str() == other,
            Self::Snapshot(snapshot) => snapshot.eq_str(other),
            Self::Canvas(canvas) => canvas.current.text() == other,
        }
    }

    fn eq_snapshot(&self, other: &SourceSnapshot) -> bool {
        match self {
            Self::Shared(text) => other.eq_str(text.as_str()),
            Self::Snapshot(snapshot) => snapshot.eq_snapshot(other),
            Self::Canvas(canvas) => other.eq_str(canvas.current.text()),
        }
    }

    fn frontmatter_yaml(&self) -> Option<Cow<'_, str>> {
        match self {
            Self::Shared(text) => {
                markdown_editor::split_frontmatter(text.as_str()).map(|h| Cow::Borrowed(h.yaml))
            }
            Self::Snapshot(snapshot) => snapshot.frontmatter_yaml().map(Cow::Owned),
            Self::Canvas(_) => None,
        }
    }
}

/// One open source shared by the editor and reading pane. Keep the last saved
/// revision across local edits and conflicts so writes can verify their base.
pub(crate) struct DocumentBuffer {
    pub(super) history_group: Option<String>,
    pub(super) unused: Option<crate::files::NewFileStamp>,
    content: BufferContent,
    saved: DiskDocument,
    conflict: Option<DiskDocument>,
    deleted: bool,
    dirty: bool,
    draft: Option<folio_history::Activity>,
    draft_lease: Option<folio_history::Lease>,
    /// Only plain text panes use this badge. Markdown counts edits in its source transaction.
    char_count: std::sync::OnceLock<usize>,
}

pub(super) enum SaveOutcome {
    Saved(DiskDocument),
    Conflict(DiskDocument),
}

impl DocumentBuffer {
    pub fn from_disk(document: DiskDocument) -> Self {
        Self {
            char_count: Default::default(),
            history_group: None,
            unused: None,
            content: BufferContent::Shared(document.text.clone().into()),
            saved: document,
            conflict: None,
            deleted: false,
            dirty: false,
            draft: None,
            draft_lease: None,
        }
    }

    pub(super) fn bind_history_path(&mut self, path: &std::path::Path) {
        self.draft = crate::files::supports_history(path).then(|| folio_history::Activity::draft(path));
        self.draft_lease = self.draft.as_ref().filter(|_| self.dirty)
            .map(|draft| draft.hold().expect("register moved Folio draft"));
    }

    fn set_dirty(&mut self, dirty: bool) {
        if self.dirty != dirty {
            self.draft_lease = self.draft.as_ref().filter(|_| dirty)
                .map(|draft| draft.hold().expect("register Folio draft"));
            self.dirty = dirty;
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn text(&self) -> &str {
        self.content.as_str()
    }

    pub(super) fn canvas(&self) -> Option<&Arc<CanvasDraft>> {
        match &self.content {
            BufferContent::Canvas(canvas) => Some(&canvas.current),
            _ => None,
        }
    }

    pub(super) fn canvas_draft(&mut self) -> Arc<CanvasDraft> {
        if let Some(draft) = self.canvas() {
            return draft.clone();
        }
        let current = CanvasDraft::parse(self.text());
        let saved = if self.dirty { CanvasDraft::parse(&self.saved.text) } else { current.clone() };
        self.content = BufferContent::Canvas(Box::new(CanvasContent {
            current: current.clone(), saved, prepare: None,
        }));
        current
    }

    pub(super) fn saved_canvas(&self) -> Arc<CanvasDraft> {
        let BufferContent::Canvas(canvas) = &self.content else { unreachable!() };
        canvas.saved.clone()
    }

    pub(super) fn set_canvas(&mut self, next: Arc<CanvasDraft>, prepare: gpui_kit::Task<()>) {
        let BufferContent::Canvas(canvas) = &mut self.content else { unreachable!() };
        // Original v2 files can have noncanonical whitespace. Only an undo to the
        // saved structure needs a byte comparison.
        self.dirty = !next.matches_saved(&canvas.saved, &self.saved.text);
        canvas.current = next;
        canvas.prepare = Some(prepare);
        self.unused = None;
        self.char_count.take();
    }

    pub(super) fn frontmatter_yaml(&self) -> Option<Cow<'_, str>> {
        self.content.frontmatter_yaml()
    }

    pub(in crate::workspace) fn live_draft_text(&self) -> Option<&str> {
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
        *self.char_count.get_or_init(|| nonspace_char_count(self.text()))
    }

    /// Prepared replacements may include unsaved text, but never overwrite an unresolved
    /// conflict or apply to a draft whose text changed during preparation.
    pub(super) fn replacement_revision(&self, prepared_text: Option<&str>) -> Option<&str> {
        (!self.deleted
            && self.conflict.is_none()
            && prepared_text.is_none_or(|text| self.content.eq_str(text)))
            .then_some(self.saved.revision.as_str())
    }

    pub(super) fn set_text(&mut self, text: SharedString) -> bool {
        self.set_dirty(text.as_str() != self.saved.text);
        if self.content.eq_str(text.as_str()) {
            return false;
        }
        self.char_count.take();
        self.unused = None;
        self.content = BufferContent::Shared(text);
        true
    }

    /// Publish an immutable Rope-backed Markdown snapshot in O(1) without
    /// flattening the Rope into a contiguous `String` on every keystroke.
    pub(super) fn set_snapshot(&mut self, snapshot: SourceSnapshot) -> bool {
        self.set_dirty(!snapshot.eq_str(&self.saved.text));
        if self.content.eq_snapshot(&snapshot) {
            return false;
        }
        self.unused = None;
        let count = snapshot.nonspace_chars();
        self.char_count = std::sync::OnceLock::from(count);
        self.content = BufferContent::Snapshot(snapshot);
        true
    }

    pub(super) fn replace_from_disk(&mut self, document: DiskDocument) {
        self.unused = None;
        if !self.content.eq_str(&document.text) {
            self.char_count.take();
            self.content = BufferContent::Shared(document.text.clone().into());
        } else if let BufferContent::Canvas(canvas) = &mut self.content {
            canvas.saved = canvas.current.clone();
            canvas.prepare = None;
        }
        self.saved = document;
        self.conflict = None;
        self.deleted = false;
        self.set_dirty(false);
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
                self.history_group = None;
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
            self.history_group = None;
            self.unused = None;
            return false;
        };
        if disk.revision == self.saved.revision {
            self.conflict = None;
            return false;
        }
        self.history_group = None;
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
