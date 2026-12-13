//! Host edits use editor-native positions, never canonical-Markdown offsets.
use std::collections::HashMap;
use gpui::SharedString;

use super::{BlockEditorModel, BlockId, BlockPosition, BlockSelection, CommandError, EditOrigin};
use super::kind::BlockKindData;

/// Per-top-level-block serialized Markdown cache keyed by `(structure_revision, block_revision)`.
/// On non-structural edits (typing), only the dirty top-level block is re-serialized and
/// spliced directly into the assembled document buffer without scanning other blocks.
#[derive(Default)]
pub(super) struct BlockSourceCache {
    structure_revision: Option<u64>,
    last_revision: Option<u64>,
    /// Document-ordered top-level blocks: `(BlockId, block_revision, serialized_text)`.
    ordered: Vec<(BlockId, u64, String)>,
    /// Maps top-level `BlockId` -> index in `ordered`.
    index: HashMap<BlockId, usize>,
    /// Byte span `(start, end)` of each top-level block inside `assembled`.
    spans: Vec<(usize, usize)>,
    /// Assembled full canonical Markdown text matching `last_revision`.
    assembled: String,
}

impl BlockSourceCache {
    pub(super) fn clear(&mut self) {
        self.structure_revision = None;
        self.last_revision = None;
        self.ordered.clear();
        self.index.clear();
        self.spans.clear();
        self.assembled.clear();
    }

    fn serialize_doc(&mut self, doc: &super::document::EditorDocument) -> SharedString {
        // Fast path: same structure_revision and we know the exact edited leaves since last_revision.
        if let Some(prev_rev) = self.last_revision
            && self.structure_revision == Some(doc.structure_revision)
            && let Some(edited) = doc.edited_leaves_since(prev_rev)
        {
            let mut dirty_indices: Vec<usize> = Vec::new();
            for leaf_id in edited {
                if let Some(top_id) = doc.top_level_ancestor(leaf_id)
                    && let Some(&ix) = self.index.get(&top_id)
                    && !dirty_indices.contains(&ix)
                {
                    dirty_indices.push(ix);
                }
            }
            if dirty_indices.len() == 1 {
                let ix = dirty_indices[0];
                let (id, cached_rev, _) = &self.ordered[ix];
                let id = *id;
                let rev = doc.block_revision(id);
                if *cached_rev != rev {
                    let new_text = super::serialize::block(doc, id);
                    let (start, end) = self.spans[ix];
                    let old_len = end - start;
                    let new_len = new_text.len();
                    self.assembled.replace_range(start..end, &new_text);
                    self.ordered[ix].1 = rev;
                    self.ordered[ix].2 = new_text;
                    let delta = new_len as isize - old_len as isize;
                    if delta != 0 {
                        self.spans[ix].1 = (end as isize + delta) as usize;
                        for (s, e) in &mut self.spans[ix + 1..] {
                            *s = (*s as isize + delta) as usize;
                            *e = (*e as isize + delta) as usize;
                        }
                    }
                }
            } else if !dirty_indices.is_empty() {
                for ix in dirty_indices {
                    let id = self.ordered[ix].0;
                    let rev = doc.block_revision(id);
                    if self.ordered[ix].1 != rev {
                        self.ordered[ix].1 = rev;
                        self.ordered[ix].2 = super::serialize::block(doc, id);
                    }
                }
                self.rebuild_assembled(doc);
            }
            self.last_revision = Some(doc.revision);
            return SharedString::from(self.assembled.clone());
        }

        // Full structural rebuild: still reuse unchanged top-level blocks by (BlockId, block_revision).
        let top = doc.children(doc.root);
        let prev_ordered = std::mem::take(&mut self.ordered);
        let prev_index = std::mem::take(&mut self.index);
        let mut prev_slots: Vec<Option<(u64, String)>> = prev_ordered
            .into_iter()
            .map(|(_, rev, text)| Some((rev, text)))
            .collect();

        let mut next_ordered = Vec::with_capacity(top.len());
        let mut next_index = HashMap::with_capacity(top.len());
        for (ix, &id) in top.iter().enumerate() {
            let rev = doc.block_revision(id);
            let text = if let Some(&old_ix) = prev_index.get(&id)
                && let Some((old_rev, _)) = prev_slots[old_ix].as_ref()
                && *old_rev == rev
            {
                prev_slots[old_ix].take().unwrap().1
            } else {
                super::serialize::block(doc, id)
            };
            next_index.insert(id, ix);
            next_ordered.push((id, rev, text));
        }

        self.ordered = next_ordered;
        self.index = next_index;
        self.structure_revision = Some(doc.structure_revision);
        self.last_revision = Some(doc.revision);
        self.rebuild_assembled(doc);
        SharedString::from(self.assembled.clone())
    }

    fn rebuild_assembled(&mut self, doc: &super::document::EditorDocument) {
        self.spans.clear();
        self.assembled.clear();
        if self.ordered.is_empty() {
            return;
        }
        let frontmatter_sep = if let Some((first_id, _, _)) = self.ordered.first()
            && let Some(BlockKindData::FrontMatter { closing, .. }) = doc.kind(*first_id)
        {
            let sep = if self.ordered.len() <= 1 {
                ""
            } else {
                super::serialize::frontmatter_body_separator(closing)
            };
            Some(sep)
        } else {
            None
        };

        let body_start_ix = usize::from(frontmatter_sep.is_some());
        let mut total_len = 0usize;
        if let Some(sep) = frontmatter_sep {
            total_len += self.ordered[0].2.len() + sep.len();
        }
        let body_count = self.ordered.len() - body_start_ix;
        if body_count > 0 {
            total_len += (body_count - 1) * 2;
            for (_, _, text) in &self.ordered[body_start_ix..] {
                total_len += text.len();
            }
        }
        if !doc.unreferenced_footnotes.is_empty() {
            if total_len > 0 {
                total_len += 2;
            }
            total_len += doc
                .unreferenced_footnotes
                .iter()
                .map(String::len)
                .sum::<usize>();
            total_len += doc.unreferenced_footnotes.len().saturating_sub(1) * 2;
        }
        self.assembled.reserve(total_len);
        self.spans.reserve(self.ordered.len());

        if let Some(sep) = frontmatter_sep {
            let start = self.assembled.len();
            self.assembled.push_str(&self.ordered[0].2);
            let end = self.assembled.len();
            self.spans.push((start, end));
            self.assembled.push_str(sep);
        }
        for (ix, (_, _, text)) in self.ordered[body_start_ix..].iter().enumerate() {
            if ix > 0 {
                self.assembled.push_str("\n\n");
            }
            let start = self.assembled.len();
            self.assembled.push_str(text);
            let end = self.assembled.len();
            self.spans.push((start, end));
        }
        for (ix, raw) in doc.unreferenced_footnotes.iter().enumerate() {
            if !self.assembled.is_empty() || ix > 0 {
                self.assembled.push_str("\n\n");
            }
            self.assembled.push_str(raw);
        }
    }
}

/// Immutable canonical source derived once per document revision. Cloning this
/// value shares the text; it is not another writable document owner.
#[derive(Clone, Debug)]
pub struct SourceSnapshot {
    revision: u64,
    text: SharedString,
}
impl SourceSnapshot {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn text(&self) -> &SharedString {
        &self.text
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
        let serialized = self.block_source_cache.borrow_mut().serialize_doc(&self.doc);
        let snapshot = SourceSnapshot {
            revision,
            text: serialized,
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
