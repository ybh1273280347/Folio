//! Host edits use editor-native positions, never canonical-Markdown offsets.
use std::sync::{Arc, OnceLock};

use gpui::SharedString;
use ropey::Rope;

use super::{BlockEditorModel, BlockId, BlockPosition, BlockSelection, CommandError, EditOrigin};

/// Immutable snapshot of the authoritative Markdown at one revision.
///
/// Backed by a persistent copy-on-write [`Rope`] so publishing a snapshot on
/// every keystroke is O(1) without flattening the full document to a contiguous
/// `String`. Callers that need a `&SharedString` materialize it lazily once and
/// share it across clones of this snapshot.
#[derive(Clone, Debug)]
pub struct SourceSnapshot {
    revision: u64,
    rope: Rope,
    materialized: Arc<OnceLock<SharedString>>,
    nonspace_chars: usize,
}
impl SourceSnapshot {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn text(&self) -> &SharedString {
        self.materialized
            .get_or_init(|| SharedString::from(self.rope.to_string()))
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    pub fn nonspace_chars(&self) -> usize {
        self.nonspace_chars
    }

    /// Exact UTF-8 byte equality against a contiguous string without allocating
    /// or materializing the snapshot. Rejects in O(1) whenever byte lengths differ.
    pub fn eq_str(&self, other: &str) -> bool {
        if self.rope.len_bytes() != other.len() {
            return false;
        }
        if let Some(text) = self.materialized.get() {
            return text.as_str() == other;
        }
        let mut rest = other.as_bytes();
        for chunk in self.rope.chunks() {
            let bytes = chunk.as_bytes();
            if !rest.starts_with(bytes) {
                return false;
            }
            rest = &rest[bytes.len()..];
        }
        rest.is_empty()
    }

    /// Exact UTF-8 byte equality against another snapshot without materializing
    /// either side. Fast-paths shared snapshots and mismatched byte/char counts.
    pub fn eq_snapshot(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.materialized, &other.materialized) {
            return true;
        }
        if self.rope.len_bytes() != other.rope.len_bytes()
            || self.nonspace_chars != other.nonspace_chars
        {
            return false;
        }
        if let (Some(a), Some(b)) = (self.materialized.get(), other.materialized.get()) {
            return a == b;
        }
        let mut left = self.rope.chunks();
        let mut right = other.rope.chunks();
        let mut a: &[u8] = &[];
        let mut b: &[u8] = &[];
        loop {
            while a.is_empty() {
                match left.next() {
                    Some(chunk) => a = chunk.as_bytes(),
                    None => break,
                }
            }
            while b.is_empty() {
                match right.next() {
                    Some(chunk) => b = chunk.as_bytes(),
                    None => break,
                }
            }
            if a.is_empty() && b.is_empty() {
                return true;
            }
            if a.is_empty() || b.is_empty() {
                return false;
            }
            let n = a.len().min(b.len());
            if a[..n] != b[..n] {
                return false;
            }
            a = &a[n..];
            b = &b[n..];
        }
    }

    /// Extract the YAML Front Matter body without flattening the document body.
    /// Returns `None` in O(1) when the document does not start with `---`.
    pub fn frontmatter_yaml(&self) -> Option<String> {
        if let Some(text) = self.materialized.get() {
            return crate::import::split_frontmatter(text).map(|header| header.yaml.to_owned());
        }
        let first_line = self.rope.line(0);
        let mut prefix = String::new();
        for chunk in first_line.chunks() {
            prefix.push_str(chunk);
        }
        let rest = prefix.strip_prefix('\u{feff}').unwrap_or(&prefix);
        if !rest.starts_with("---") || !rest.contains('\n') {
            return None;
        }
        let first_trimmed = rest
            .strip_suffix("\r\n")
            .or_else(|| rest.strip_suffix('\n'))
            .unwrap_or(rest)
            .trim_end_matches([' ', '\t']);
        if first_trimmed != "---" {
            return None;
        }
        let total_lines = self.rope.len_lines();
        for line_ix in 1..total_lines {
            let line = self.rope.line(line_ix);
            let start = prefix.len();
            for chunk in line.chunks() {
                prefix.push_str(chunk);
            }
            let line_str = &prefix[start..];
            let trimmed = line_str
                .strip_suffix("\r\n")
                .or_else(|| line_str.strip_suffix('\n'))
                .unwrap_or(line_str)
                .trim_end_matches([' ', '\t']);
            if trimmed == "---" || trimmed == "..." {
                return crate::import::split_frontmatter(&prefix)
                    .map(|header| header.yaml.to_owned());
            }
        }
        None
    }
}

/// A read cache, never an editable source owner.
pub(super) struct PrefixSnapshot {
    pub(super) revision: u64,
    pub(super) selection_epoch: u64,
    pub(super) text: Option<SharedString>,
}

/// An opaque range tied to one editor, revision and navigation epoch. Successful
/// replacement advances the capture to cover just the inserted text. Any other
/// edit, load, undo/redo or navigation invalidates it, even if text is unchanged.
#[derive(Clone, Debug)]
pub struct CapturedRange {
    owner: u64,
    revision: u64,
    selection_epoch: u64,
    range: BlockSelection,
    expected_selection: BlockSelection,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CapturedRangeError {
    Stale,
    NotText,
    InvalidRange,
    Edit(CommandError),
}

impl BlockEditorModel {
    pub fn source_snapshot(&self) -> SourceSnapshot {
        let revision = self.revision();
        if let Some(snapshot) = &*self.source_cache.borrow()
            && snapshot.revision == revision
        {
            return snapshot.clone();
        }
        let snapshot = SourceSnapshot {
            revision,
            rope: self.source.rope(),
            materialized: Arc::new(OnceLock::new()),
            nonspace_chars: self.source.nonspace_chars,
        };
        *self.source_cache.borrow_mut() = Some(snapshot.clone());
        snapshot
    }

    pub(super) fn capture(&self, range: BlockSelection) -> CapturedRange {
        CapturedRange {
            owner: self.owner,
            revision: self.revision(),
            selection_epoch: self.selection_epoch,
            range,
            expected_selection: self.selection.clone(),
        }
    }

    /// Capture the head/caret, inserting there even when text is selected.
    pub fn capture_caret(&self) -> Result<CapturedRange, CapturedRangeError> {
        let caret = self.caret().ok_or(CapturedRangeError::NotText)?;
        Ok(self.capture(BlockSelection::caret(caret)))
    }

    /// Capture the current text selection for one atomic replacement.
    pub fn capture_selection(&self) -> Result<CapturedRange, CapturedRangeError> {
        if !matches!(self.selection, BlockSelection::Text { .. }) {
            return Err(CapturedRangeError::NotText);
        }
        Ok(self.capture(self.selection.clone()))
    }

    /// Text before the caret in its editable leaf. Completion engines inspect
    /// this plain text, not escaped or reformatted canonical source.
    /// Revision/selection-keyed shared native prefix. Repeated query/render
    /// reads do not clone a large caret leaf's bytes.
    pub fn caret_prefix_snapshot(&self) -> Option<SharedString> {
        let mut cache = self.prefix_cache.borrow_mut();
        if cache.as_ref().is_none_or(|cached| {
            cached.revision != self.revision() || cached.selection_epoch != self.selection_epoch
        }) {
            *cache = Some(PrefixSnapshot {
                revision: self.revision(),
                selection_epoch: self.selection_epoch,
                text: self
                    .caret_prefix()
                    .map(|text| SharedString::from(text.to_owned())),
            });
        }
        cache.as_ref().and_then(|cached| cached.text.clone())
    }

    pub fn caret_prefix(&self) -> Option<&str> {
        let caret = self.caret()?;
        self.doc.leaf_text(caret.block)?.get(..caret.offset)
    }

    /// Capture a UTF-8 suffix of the caret's leaf for completion acceptance.
    pub fn capture_suffix(&self, len: usize) -> Result<CapturedRange, CapturedRangeError> {
        let head = self.caret().ok_or(CapturedRangeError::NotText)?;
        let offset = head
            .offset
            .checked_sub(len)
            .ok_or(CapturedRangeError::InvalidRange)?;
        let anchor = BlockPosition::new(head.block, offset);
        self.doc
            .validate(anchor)
            .map_err(|_| CapturedRangeError::InvalidRange)?;
        Ok(self.capture(BlockSelection::Text { anchor, head }))
    }

    /// Capture an exact UTF-8 range in the caret's editing leaf. This range is
    /// measured in plain leaf text, never canonical Markdown. Useful when a
    /// completion token ends before trailing text/newlines in that same leaf.
    pub fn capture_leaf_range(
        &self,
        range: std::ops::Range<usize>,
    ) -> Result<CapturedRange, CapturedRangeError> {
        let caret = self.caret().ok_or(CapturedRangeError::NotText)?;
        if range.start > range.end {
            return Err(CapturedRangeError::InvalidRange);
        }
        let anchor = BlockPosition::new(caret.block, range.start);
        let head = BlockPosition::new(caret.block, range.end);
        self.doc
            .validate(anchor)
            .map_err(|_| CapturedRangeError::InvalidRange)?;
        self.doc
            .validate(head)
            .map_err(|_| CapturedRangeError::InvalidRange)?;
        Ok(self.capture(BlockSelection::Text { anchor, head }))
    }

    pub fn is_capture_current(&self, capture: &CapturedRange) -> bool {
        capture.owner == self.owner
            && capture.revision == self.revision()
            && capture.selection_epoch == self.selection_epoch
            && capture.expected_selection == self.selection
    }

    /// Replace only a captured range with plain text. One undoable transaction
    /// per replacement; does not reparse, apply input rules or submit. Errors
    /// leave both the document and capture intact. The caller retains domain
    /// ownership (session/window/request) and rejects its own stale callbacks.
    pub fn replace_captured(
        &mut self,
        capture: &mut CapturedRange,
        text: &str,
    ) -> Result<(), CapturedRangeError> {
        if !self.is_capture_current(capture) {
            return Err(CapturedRangeError::Stale);
        }
        let range = self
            .doc
            .resolve_selection(&capture.range)
            .map_err(|_| CapturedRangeError::InvalidRange)?;
        let before = self.selection.clone();
        self.selection = capture.range.clone();
        if let Err(error) = self.insert_text(text, EditOrigin::Api) {
            self.selection = before;
            return Err(CapturedRangeError::Edit(error));
        }
        let head = self.caret().ok_or(CapturedRangeError::NotText)?;
        *capture = self.capture(BlockSelection::Text {
            anchor: range.start,
            head,
        });
        Ok(())
    }

    /// Replaces a captured range with a linked inline text span in one undoable
    /// transaction, leaving the caret collapsed after the link with link mark cleared.
    pub fn replace_captured_with_link(
        &mut self,
        capture: &mut CapturedRange,
        text: &str,
        url: &str,
    ) -> Result<(), CapturedRangeError> {
        if !self.is_capture_current(capture) {
            return Err(CapturedRangeError::Stale);
        }
        let range = self
            .doc
            .resolve_selection(&capture.range)
            .map_err(|_| CapturedRangeError::InvalidRange)?;
        let before = self.selection.clone();
        self.break_coalescing();
        self.history.begin_transaction();
        self.selection = capture.range.clone();
        if let Err(error) = self.insert_text(text, EditOrigin::Api) {
            self.selection = before;
            self.history.commit_transaction();
            return Err(CapturedRangeError::Edit(error));
        }
        let head = match self.caret() {
            Some(head) => head,
            None => {
                self.history.commit_transaction();
                return Err(CapturedRangeError::NotText);
            }
        };
        let url_trimmed = url.trim();
        if !url_trimmed.is_empty() && range.start != head {
            self.selection = BlockSelection::Text {
                anchor: range.start,
                head,
            };
            let change = super::marks::MarkChange::new().with_link(url_trimmed.to_owned(), None);
            if let Err(error) = self.run(super::EditorCommand::ApplyMark(change)) {
                self.history.commit_transaction();
                return Err(CapturedRangeError::Edit(error));
            }
        }
        self.selection = BlockSelection::caret(head);
        let next_marks = super::marks::MarkChange::new()
            .clear(super::marks::MarkKind::Link)
            .apply(&self.active_marks().0);
        self.stored_marks = Some(next_marks);
        self.history.commit_transaction();
        self.break_coalescing();
        *capture = self.capture(BlockSelection::Text {
            anchor: range.start,
            head,
        });
        Ok(())
    }

    /// Replaces a captured range with parsed Markdown blocks (such as an image
    /// block from `![alt](url)`) in one undoable transaction, falling back to
    /// plain text insertion in contexts that do not accept block-level Markdown.
    pub fn replace_captured_with_markdown(
        &mut self,
        capture: &mut CapturedRange,
        markdown: &str,
    ) -> Result<(), CapturedRangeError> {
        if !self.is_capture_current(capture) {
            return Err(CapturedRangeError::Stale);
        }
        self.doc
            .resolve_selection(&capture.range)
            .map_err(|_| CapturedRangeError::InvalidRange)?;
        let before = self.selection.clone();
        self.break_coalescing();
        self.history.begin_transaction();
        self.selection = capture.range.clone();
        if let Err(error) = self.insert_text("", EditOrigin::Api) {
            self.selection = before;
            self.history.commit_transaction();
            return Err(CapturedRangeError::Edit(error));
        }
        let inserted = match self.paste_blocks_markdown(markdown) {
            Ok(inserted) => inserted,
            Err(error) => {
                self.history.commit_transaction();
                return Err(CapturedRangeError::Edit(error));
            }
        };
        if !inserted && let Err(error) = self.insert_text(markdown, EditOrigin::Api) {
            self.history.commit_transaction();
            return Err(CapturedRangeError::Edit(error));
        }
        self.history.commit_transaction();
        self.break_coalescing();
        *capture = self.capture(self.selection.clone());
        Ok(())
    }

    /// Updates a link span's text and/or URL (or clears the link mark when `url` is `None`/empty)
    /// in a single undoable transaction.
    pub fn edit_link_span(
        &mut self,
        block: BlockId,
        range: std::ops::Range<usize>,
        text: Option<&str>,
        url: Option<&str>,
    ) -> bool {
        let Some(inline) = self.doc.inline(block) else {
            return false;
        };
        if range.start > range.end
            || range.end > inline.text().len()
            || !inline.text().is_char_boundary(range.start)
            || !inline.text().is_char_boundary(range.end)
        {
            return false;
        }
        let (current_plain, _, _) = Self::expand_inline_plain(&inline.slice(range.clone()));
        let start = BlockPosition::new(block, range.start);
        let before = self.selection.clone();
        self.break_coalescing();
        self.history.begin_transaction();
        self.selection = BlockSelection::Text {
            anchor: start,
            head: BlockPosition::new(block, range.end),
        };
        let end = match text.filter(|t| !t.is_empty() && *t != current_plain) {
            Some(new_text) => {
                if self.insert_text(new_text, EditOrigin::Api).is_err() {
                    self.selection = before;
                    self.history.commit_transaction();
                    return false;
                }
                match self.caret() {
                    Some(head) if head.block == block => head,
                    _ => {
                        self.selection = before;
                        self.history.commit_transaction();
                        return false;
                    }
                }
            }
            None => BlockPosition::new(block, range.end),
        };
        if start != end {
            self.selection = BlockSelection::Text {
                anchor: start,
                head: end,
            };
            let change = match url.map(str::trim).filter(|u| !u.is_empty()) {
                Some(u) => super::marks::MarkChange::new().with_link(u.to_owned(), None),
                None => super::marks::MarkChange::new().clear(super::marks::MarkKind::Link),
            };
            let _ = self.run(super::EditorCommand::ApplyMark(change));
        }
        self.selection = BlockSelection::caret(end);
        let next_marks = super::marks::MarkChange::new()
            .clear(super::marks::MarkKind::Link)
            .apply(&self.active_marks().0);
        self.stored_marks = Some(next_marks);
        self.history.commit_transaction();
        self.break_coalescing();
        true
    }

    /// Invalidate outstanding host captures without changing document/source.
    /// Hosts call this when the external owner (session/window/request) changes.
    pub fn invalidate_captures(&mut self) {
        self.selection_epoch += 1;
    }

    pub fn select_end(&mut self) -> Result<(), super::SelectionError> {
        let block = *self.doc.leaves().last().unwrap();
        let offset = self.doc.leaf_len(block).unwrap_or(0);
        self.set_selection(BlockSelection::caret(BlockPosition::new(block, offset)))
    }

    /// Update or clear (`None`/blank) an image atom's `title` caption in one undoable transaction.
    pub fn set_image_caption(&mut self, pos: BlockPosition, caption: Option<&str>) -> bool {
        let Some((mut image, marks)) = self.doc.inline(pos.block).and_then(|inline| {
            inline.pieces().find_map(|(range, marks, atom)| match atom {
                Some(super::inline::InlineAtom::Image(image)) if range.start == pos.offset => {
                    Some((image.clone(), marks.clone()))
                }
                _ => None,
            })
        }) else {
            return false;
        };
        let next_title = super::state::normalize_image_caption(caption);
        if image.title == next_title {
            return false;
        }
        image.title = next_title;
        let replacement = super::inline::InlineText::atom(
            super::inline::InlineAtom::Image(image),
            marks,
        );
        let origin = EditOrigin::Command("set_image_caption");
        self.transact(origin, |tx| {
            tx.replace_text(
                pos.block,
                pos.offset..pos.offset + super::inline::ATOM_LEN,
                replacement,
            )?;
            Ok(None)
        })
        .is_ok()
    }
}
