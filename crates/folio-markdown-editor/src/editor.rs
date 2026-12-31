use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT_EDITOR_OWNER: AtomicU64 = AtomicU64::new(1);

use gpui::SharedString;

use super::{
    command::CommandError,
    document::{DocumentRef, EditorDocument},
    footnote::REFERENCE_URL_PREFIX,
    inline::InlineText,
    id::BlockId,
    import::parse_document,
    kind::BlockKind,
    marks::{MarkKind, MarkSet, MarkState},
    position::BlockPosition,
    selection::{BlockSelection, SelectionError},
    step::{DetachedBlock, DetachedContent, Step},
    transaction::{EditOrigin, Transaction, TransactionBuilder},
    undo::BlockUndoManager,
};
use gpui_kit::base::text::{MarkdownExtensions, editor_host::{LinkMark, TextMark, TextScript}};

/// Headless editor facade (spike name). Phase 3 wraps this in the
/// `BlockEditorState` entity.
pub struct BlockEditorModel {
    pub(crate) doc: EditorDocument,
    pub(super) owner: u64,
    pub(super) selection_epoch: u64,
    pub(super) source_cache: RefCell<Option<super::SourceSnapshot>>,
    pub(super) source: super::source::SourceDocument,
    pub(super) prefix_cache: RefCell<Option<super::host::PrefixSnapshot>>,
    pub(crate) selection: BlockSelection,
    /// Toolbar marks at a collapsed caret; cleared when the caret moves.
    pub(crate) stored_marks: Option<TextMark>,
    pub(crate) history: BlockUndoManager,
    pub(crate) callout_names: Vec<SharedString>,
}

impl BlockEditorModel {
    /// Parse Markdown into a model.
    pub fn from_markdown(
        source: &str,
        extensions: MarkdownExtensions,
    ) -> Result<Self, SharedString> {
        let extensions = super::import::preserve_source_extensions(extensions);
        let (doc, source) = parse_document(source, Arc::new(extensions))?;
        let selection = BlockSelection::caret(doc.first_body_caret());
        Ok(Self {
            doc,
            owner: NEXT_EDITOR_OWNER.fetch_add(1, Ordering::Relaxed),
            selection_epoch: 0,
            source_cache: RefCell::default(),
            source,
            prefix_cache: RefCell::default(),
            selection,
            stored_marks: None,
            history: BlockUndoManager::default(),
            callout_names: ["note", "tip", "important", "warning", "caution"]
                .into_iter()
                .map(SharedString::from)
                .collect(),
        })
    }

    /// Replace the content. Fresh ids (old positions fail with
    /// `UnknownBlock`), history cleared.
    pub fn set_source(&mut self, source: &str) -> Result<(), SharedString> {
        let revision = self.doc.revision;
        let structure_revision = self.doc.structure_revision;
        let frame_revision = self.doc.frame_revision;
        (self.doc, self.source) = parse_document(source, self.doc.extensions.clone())?;
        self.doc.revision = revision + 1;
        self.doc.structure_revision = structure_revision + 1;
        self.doc.frame_revision = frame_revision + 1;
        self.source_cache.borrow_mut().take();
        self.prefix_cache.borrow_mut().take();
        self.selection = BlockSelection::caret(self.doc.first_body_caret());
        self.stored_marks = None;
        self.history.clear();
        Ok(())
    }

    /// Replace the underlying document tree directly (used for read-only diff projections).
    pub(crate) fn replace_document(&mut self, mut doc: EditorDocument) {
        doc.revision = self.doc.revision + 1;
        doc.structure_revision = self.doc.structure_revision + 1;
        doc.frame_revision = self.doc.frame_revision + 1;
        self.doc = doc;
        self.source = super::source::SourceDocument::empty();
        self.source_cache.borrow_mut().take();
        self.prefix_cache.borrow_mut().take();
        self.selection = BlockSelection::caret(self.doc.first_body_caret());
        self.stored_marks = None;
        self.history.clear();
    }

    /// Current Markdown, including the original spelling of untouched syntax.
    pub fn source(&self) -> String {
        self.source_snapshot().text().to_string()
    }

    /// Convert a just-completed `[^identifier]` around the caret into a semantic
    /// reference and ensure its editable definition exists in the footnote section.
    pub fn apply_typed_footnote(&mut self) -> Result<bool, CommandError> {
        let BlockSelection::Text { anchor, head } = &self.selection else {
            return Ok(false);
        };
        if anchor != head {
            return Ok(false);
        }
        let caret = *head;
        if is_footnote_leaf(&self.doc, caret.block) {
            return Ok(false);
        }
        let Some(inline) = self.doc.inline(caret.block) else {
            return Ok(false);
        };
        let text = inline.text().to_owned();
        let Some((start, end, identifier)) = footnote_range_at(&text, caret.offset) else {
            return Ok(false);
        };
        if inline.pieces().any(|(range, mark, atom)| {
            range.start < end && range.end > start && (mark.code || mark.link.is_some() || atom.is_some())
        }) {
            return Ok(false);
        }
        let mut mark = inline.mark_after(start).cloned().unwrap_or_default();
        mark.script = Some(TextScript::Super);
        mark.link = Some(LinkMark {
            url: crate::footnote::FootnoteContext::reference_url(&identifier),
            identifier: Some(identifier.into()),
            title: None,
        });
        self.transact(EditOrigin::InputRule("footnote"), |tx| {
            tx.replace_text(
                caret.block,
                start..end,
                InlineText::plain("1", mark),
            )?;
            normalize_footnote_numbers(tx)?;
            let next_offset = tx
                .doc
                .inline(caret.block)
                .and_then(|inline| {
                    inline.pieces().find_map(|(range, _, _)| {
                        (range.start == start).then_some(range.end)
                    })
                })
                .unwrap_or(start + 1);
            Ok(Some(BlockSelection::caret(BlockPosition::new(
                caret.block,
                next_offset,
            ))))
        })
    }

    /// Convert all valid `[^identifier]` references inside `blocks` (plain text
    /// or `editor-source-inline` atoms) into semantic footnote references.
    pub fn apply_footnote_rules_in_blocks(
        &mut self,
        blocks: &[BlockId],
        origin: EditOrigin,
    ) -> Result<bool, CommandError> {
        let mut matches: Vec<(BlockId, std::ops::Range<usize>, String, TextMark)> = Vec::new();
        for &block in blocks {
            if is_footnote_leaf(&self.doc, block) {
                continue;
            }
            let Some(inline) = self.doc.inline(block) else {
                continue;
            };
            // 1. Custom `editor-source-inline` atoms from multi-line Markdown paste.
            for (range, mark, atom) in inline.pieces() {
                if let Some(crate::inline::InlineAtom::Custom(custom)) = atom
                    && custom.name() == "editor-source-inline"
                    && let Some(identifier) = crate::footnote::reference_identifier(custom.as_text())
                {
                    let mut next_mark = mark.clone();
                    next_mark.script = Some(TextScript::Super);
                    next_mark.link = Some(LinkMark {
                        url: crate::footnote::FootnoteContext::reference_url(&identifier),
                        identifier: Some(identifier.clone().into()),
                        title: None,
                    });
                    matches.push((block, range, identifier, next_mark));
                }
            }
            // 2. Plain text `[^identifier]` occurrences outside code/links/atoms.
            let text = inline.text();
            for (start, end, identifier) in find_footnote_ranges(text) {
                if inline.pieces().any(|(range, mark, atom)| {
                    range.start < end
                        && range.end > start
                        && (mark.code || mark.link.is_some() || atom.is_some())
                }) {
                    continue;
                }
                let mut next_mark = inline.mark_after(start).cloned().unwrap_or_default();
                next_mark.script = Some(TextScript::Super);
                next_mark.link = Some(LinkMark {
                    url: crate::footnote::FootnoteContext::reference_url(&identifier),
                    identifier: Some(identifier.clone().into()),
                    title: None,
                });
                matches.push((block, start..end, identifier, next_mark));
            }
        }
        if matches.is_empty() {
            return Ok(false);
        }
        matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.start.cmp(&a.1.start)));
        self.transact(origin, |tx| {
            for (block, range, _, mark) in matches {
                tx.replace_text(block, range, InlineText::plain("1", mark))?;
            }
            Ok(None)
        })
    }

    /// Create a footnote from a single-block text selection. The selected text
    /// becomes the numbered reference, while `body` becomes the editable item.
    pub(crate) fn create_footnote_from_selection(
        &mut self,
        identifier: &str,
        body: &str,
    ) -> Result<bool, CommandError> {
        self.create_footnote_at_selection(self.selection.clone(), identifier, body)
    }

    pub(crate) fn create_footnote_at_selection(
        &mut self,
        selection: BlockSelection,
        identifier: &str,
        body: &str,
    ) -> Result<bool, CommandError> {
        let BlockSelection::Text { anchor, head } = selection else {
            return Ok(false);
        };
        if anchor.block != head.block || anchor.offset == head.offset {
            return Ok(false);
        }
        let lo = anchor.offset.min(head.offset);
        let hi = anchor.offset.max(head.offset);
        let key = identifier.trim().to_lowercase();
        if key.is_empty() || identifier.contains(['[', ']', '\n', '\r']) {
            return Ok(false);
        }
        let mut numbers = std::collections::HashMap::new();
        for block in self.doc.walk_leaves() {
            if is_footnote_leaf(&self.doc, block) {
                continue;
            }
            if let Some(inline) = self.doc.inline(block) {
                for (_, mark, _) in inline.pieces() {
                    if let Some(link) = &mark.link
                        && link.url.starts_with(REFERENCE_URL_PREFIX)
                        && let Some(id) = &link.identifier
                    {
                        let id = id.to_lowercase();
                        if !numbers.contains_key(&id) {
                            let number = numbers.len() + 1;
                            numbers.insert(id, number);
                        }
                    }
                }
            }
        }
        let number = numbers.get(&key).copied().unwrap_or(numbers.len() + 1);
        let mut mark = TextMark::default();
        mark.script = Some(TextScript::Super);
        mark.link = Some(LinkMark {
            url: crate::footnote::FootnoteContext::reference_url(identifier),
            identifier: Some(identifier.into()),
            title: None,
        });
        self.transact(EditOrigin::Api, |tx| {
            tx.replace_text(
                anchor.block,
                lo..hi,
                InlineText::plain(&number.to_string(), mark),
            )?;
            let body = if body.is_empty() {
                vec![DetachedBlock::paragraph(InlineText::new())]
            } else {
                body.split('\n')
                    .map(|line| DetachedBlock::paragraph(InlineText::plain(line, TextMark::default())))
                    .collect()
            };
            let item = DetachedBlock::container(
                crate::kind::BlockKindData::Footnote {
                    identifier: identifier.into(),
                },
                body,
            );
            if let Some(section) = tx.doc.children(tx.doc.root).iter().copied().find(|id| {
                matches!(tx.doc.kind(*id), Some(crate::kind::BlockKindData::FootnoteSection))
            }) {
                tx.insert(section, tx.doc.children(section).len(), vec![item])?;
            } else {
                tx.insert(
                    tx.doc.root,
                    tx.doc.children(tx.doc.root).len(),
                    vec![DetachedBlock::container(
                        crate::kind::BlockKindData::FootnoteSection,
                        vec![item],
                    )],
                )?;
            }
            Ok(Some(BlockSelection::caret(BlockPosition::new(
                anchor.block,
                lo + number.to_string().len(),
            ))))
        })
    }

    /// Document revision; bumped by every committed transaction.
    pub fn revision(&self) -> u64 {
        self.doc.revision
    }

    /// Structural revision; bumped only when blocks are inserted, removed, or
    /// change kind. Plain text edits leave this unchanged.
    pub fn structure_revision(&self) -> u64 {
        self.doc.structure_revision
    }

    /// Top-level frame revision; nested structure changes may leave it stable.
    pub fn frame_revision(&self) -> u64 {
        self.doc.frame_revision
    }

    /// Read-only view of the block tree.
    pub fn document(&self) -> DocumentRef<'_> {
        DocumentRef { doc: &self.doc }
    }

    /// Resolve a rendered footnote reference or return marker to a live caret.
    pub fn footnote_selection(
        &self,
        identifier: &str,
        occurrence: Option<usize>,
    ) -> Option<BlockSelection> {
        let identifier = identifier.to_lowercase();
        if let Some(occurrence) = occurrence {
            let mut seen = 0;
            for block in self.doc.leaves() {
                let Some(inline) = self.doc.inline(*block) else {
                    continue;
                };
                for (range, mark, _) in inline.pieces() {
                    let Some(link) = &mark.link else {
                        continue;
                    };
                    if !link.url.starts_with(REFERENCE_URL_PREFIX)
                        || link.identifier.as_deref().map(str::to_lowercase).as_deref()
                            != Some(identifier.as_str())
                    {
                        continue;
                    }
                    if seen == occurrence {
                        return Some(BlockSelection::caret(BlockPosition::new(
                            *block,
                            range.start,
                        )));
                    }
                    seen += 1;
                }
            }
            return None;
        }

        let mut stack = vec![self.doc.root];
        while let Some(id) = stack.pop() {
            if let Some(crate::kind::BlockKindData::Footnote { identifier: target }) = self.doc.kind(id)
                && target.to_lowercase() == identifier
            {
                return Some(BlockSelection::caret(self.doc.first_leaf_in(id)));
            }
            stack.extend(self.doc.children(id).iter().copied());
        }
        None
    }

    /// A short excerpt around one rendered reference for the hover preview.
    pub fn footnote_reference_preview(
        &self,
        block: BlockId,
        range: std::ops::Range<usize>,
    ) -> Option<String> {
        let inline = self.doc.inline(block)?;
        let (plain, starts, ends) = Self::expand_inline_plain(inline);
        let start = starts.get(range.start).copied().unwrap_or_default();
        let end = ends
            .get(range.end.saturating_sub(1))
            .copied()
            .unwrap_or(start);
        let lo = plain[..start.min(plain.len())]
            .char_indices()
            .rev()
            .nth(42)
            .map_or(0, |(ix, _)| ix);
        let hi = plain[end.min(plain.len())..]
            .char_indices()
            .nth(42)
            .map_or(plain.len(), |(ix, _)| end + ix);
        let excerpt = plain[lo..hi].trim().to_owned();
        (!excerpt.is_empty()).then_some(excerpt)
    }

    pub fn footnote_occurrence_preview(
        &self,
        identifier: &str,
        occurrence: usize,
    ) -> Option<String> {
        let identifier = identifier.to_lowercase();
        let mut seen = 0;
        for block in self.doc.leaves() {
            let Some(inline) = self.doc.inline(*block) else {
                continue;
            };
            for (range, mark, _) in inline.pieces() {
                let Some(link) = &mark.link else {
                    continue;
                };
                if !link.url.starts_with(REFERENCE_URL_PREFIX)
                    || link.identifier.as_deref().map(str::to_lowercase).as_deref()
                        != Some(identifier.as_str())
                {
                    continue;
                }
                if seen == occurrence {
                    return self.footnote_reference_preview(*block, range);
                }
                seen += 1;
            }
        }
        None
    }

    pub fn footnote_body_preview(&self, identifier: &str) -> Option<String> {
        let identifier = identifier.to_lowercase();
        let mut stack = vec![self.doc.root];
        while let Some(id) = stack.pop() {
            if let Some(crate::kind::BlockKindData::Footnote { identifier: target }) = self.doc.kind(id)
                && target.to_lowercase() == identifier
            {
                let body = self
                    .doc
                    .leaves()
                    .iter()
                    .filter(|leaf| self.doc.path(**leaf).contains(&id))
                    .filter_map(|leaf| self.doc.leaf_text(*leaf))
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                return Some(body);
            }
            stack.extend(self.doc.children(id).iter().copied());
        }
        None
    }

    pub fn footnote_number(&self, identifier: &str) -> Option<usize> {
        if !self.doc.has_footnotes {
            return None;
        }
        let key = identifier.to_lowercase();
        if let Some(numbers) = self.doc.footnote_numbers.borrow().as_ref() {
            return numbers.get(&key).copied();
        }
        let mut numbers = HashMap::new();
        for block in self.doc.walk_leaves() {
            if is_footnote_leaf(&self.doc, block) {
                continue;
            }
            let Some(inline) = self.doc.inline(block) else {
                continue;
            };
            for (_, mark, _) in inline.pieces() {
                let Some(link) = &mark.link else {
                    continue;
                };
                if !link.url.starts_with(REFERENCE_URL_PREFIX) {
                    continue;
                }
                let Some(target) = &link.identifier else {
                    continue;
                };
                let target_key = target.to_lowercase();
                if !numbers.contains_key(&target_key) {
                    let number = numbers.len() + 1;
                    numbers.insert(target_key, number);
                }
            }
        }
        let result = numbers.get(&key).copied();
        *self.doc.footnote_numbers.borrow_mut() = Some(numbers);
        result
    }

    /// Return the Markdown body of a defined footnote for a rich hover preview
    /// and the host's footnote editor.
    pub fn footnote_body_markdown(&self, identifier: &str) -> Option<String> {
        let id = self.footnote_id(identifier)?;
        let snapshot = self.source_snapshot();
        let raw = &snapshot.text()[self.source.range(id)];
        crate::footnote::definition_source(&raw.replace("\r\n", "\n")).map(|definition| definition.body)
    }

    fn footnote_id(&self, name: &str) -> Option<BlockId> {
        use crate::kind::BlockKindData;
        let key = crate::footnote::normalize_identifier(name);
        let section = self.doc.children(self.doc.root).iter()
            .find(|id| matches!(self.doc.kind(**id), Some(BlockKindData::FootnoteSection)))?;
        self.doc.children(*section).iter().copied().find(|id| {
            matches!(self.doc.kind(*id), Some(BlockKindData::Footnote { identifier })
                if crate::footnote::normalize_identifier(identifier) == key)
        })
    }

    /// Commit the definition and its references as one undoable source edit.
    pub fn edit_footnote(&mut self, old: &str, new: &str, body: &str) -> Result<bool, CommandError> {
        use crate::{kind::BlockKindData, source::{SourceDocument, SourceEdit}};
        let Some(note) = self.footnote_id(old) else { return Ok(false) };
        if self.footnote_id(new).is_some_and(|id| id != note) {
            return Err(CommandError::Unsupported("duplicate footnote identifier"));
        }
        let snapshot = self.source_snapshot();
        let source = snapshot.text().as_str();
        let range = self.source.range(note);
        let raw = &source[range.clone()];
        let body_changed = self.footnote_body_markdown(old).as_deref() != Some(body);
        if !body_changed && old == new { return Ok(false); }
        let ending = if raw.contains("\r\n") || source.lines().next().is_some_and(|line| source[line.len()..].starts_with("\r\n")) {
            "\r\n"
        } else { "\n" };
        let value = if body_changed {
            let mut text = format!("[^{new}]:");
            if !body.is_empty() {
                text.push(' ');
                text.push_str(&body.replace("\r\n", "\n").replace('\n', &format!("{ending}    ")));
            }
            text
        } else {
            raw.replacen(&format!("[^{old}]:"), &format!("[^{new}]:"), 1)
        };
        let mut edits = vec![SourceEdit { unit: note, range, value }];
        let mut references = Vec::new();
        if old != new {
            let mut units = HashSet::new();
            for &leaf in self.doc.leaves() {
                let Some(inline) = self.doc.inline(leaf) else { continue };
                for (span, mark, _) in inline.pieces() {
                    let Some(link) = &mark.link else { continue };
                    if !link.url.starts_with(REFERENCE_URL_PREFIX)
                        || !link.identifier.as_ref().is_some_and(|name| name.eq_ignore_ascii_case(old)) {
                        continue;
                    }
                    let mut mark = mark.clone();
                    let link = mark.link.as_mut().unwrap();
                    link.identifier = Some(new.to_owned().into());
                    link.url = crate::footnote::FootnoteContext::reference_url(new);
                    let replacement = InlineText::plain(&inline.text()[span.clone()], mark);
                    references.push((leaf, span, replacement));
                    units.insert(SourceDocument::unit(&self.doc, leaf).unwrap());
                }
            }
            let mut positions = Vec::new();
            crate::footnote::reference_ranges(source, old, &mut positions);
            for unit in units {
                let bounds = self.source.range(unit);
                edits.extend(positions.iter().filter(|pos| bounds.contains(&pos.start)).map(|pos| {
                    SourceEdit { unit, range: pos.clone(), value: format!("[^{new}]") }
                }));
            }
            if edits.len() != references.len() + 1 {
                return Err(CommandError::Unsupported("footnote reference source mismatch"));
            }
        }
        edits.sort_by_key(|edit| edit.range.start);
        let mut children = if body_changed {
            crate::import::import_markdown_blocks(body, self.doc.extensions.clone())
                .map_err(|e| CommandError::Internal(e.to_string()))?
        } else { Vec::new() };
        if body_changed && children.is_empty() {
            children.push(DetachedBlock::paragraph(InlineText::new()));
        }
        self.transact(EditOrigin::Api, |tx| {
            tx.source_edits = edits;
            for (leaf, span, replacement) in references {
                tx.replace_text(leaf, span, replacement)?;
            }
            tx.set_kind(note, BlockKindData::Footnote { identifier: new.to_owned().into() })?;
            if body_changed {
                tx.remove(note, 0..tx.doc.children(note).len())?;
                tx.insert(note, 0, children)?;
            }
            Ok(None)
        })
    }

    /// The current selection.
    pub fn selection(&self) -> &BlockSelection {
        &self.selection
    }

    /// Set the selection after validating it against the document.
    pub fn set_selection(&mut self, selection: BlockSelection) -> Result<(), SelectionError> {
        self.doc.validate_selection(&selection)?;
        if selection != self.selection {
            self.selection_epoch += 1;
            self.stored_marks = None;
            self.history.break_coalescing();
        }
        self.selection = selection;
        Ok(())
    }

    /// Delete `anchor..head` in one leaf (D21 word / line deletes) without
    /// an undo boundary, so a run of word deletes coalesces like Backspace.
    pub(crate) fn delete_span(
        &mut self,
        anchor: BlockPosition,
        head: BlockPosition,
        forward: bool,
    ) -> Result<(), super::command::CommandError> {
        let selection = BlockSelection::Text { anchor, head };
        self.doc
            .validate_selection(&selection)
            .map_err(super::command::CommandError::Selection)?;
        self.selection_epoch += 1;
        self.stored_marks = None;
        self.selection = selection;
        self.delete_as(forward, true)
    }

    /// The caret (head of a text selection); `None` for a block selection.
    pub fn caret(&self) -> Option<BlockPosition> {
        match &self.selection {
            BlockSelection::Text { head, .. } => Some(*head),
            BlockSelection::Blocks { .. } | BlockSelection::Cells { .. } => None,
        }
    }

    /// Marks the next typed text gets (stored marks, else inherited at the caret).
    pub fn active_marks(&self) -> MarkSet {
        if let Some(stored) = &self.stored_marks {
            return MarkSet(stored.clone());
        }
        let Some(caret) = self.caret() else {
            return MarkSet::default();
        };
        MarkSet(self.inherited_marks(caret))
    }

    /// Whether `kind` is on, off or mixed over the selection.
    pub fn mark_state(&self, kind: MarkKind) -> MarkState {
        let Ok(range) = self.doc.resolve_selection(&self.selection) else {
            return MarkState::Off;
        };
        if range.is_collapsed() {
            return if self.active_marks().has(kind) {
                MarkState::On
            } else {
                MarkState::Off
            };
        }
        let (mut on, mut off) = (false, false);
        for (block, lo, hi) in self.text_ranges(range) {
            if let Some(inline) = self.doc.inline(block) {
                for (piece, marks, _) in inline.pieces() {
                    if piece.start < hi && piece.end > lo {
                        if kind.is_set(marks) {
                            on = true
                        } else {
                            off = true
                        }
                    }
                }
            }
        }
        match (on, off) {
            (true, false) => MarkState::On,
            (true, true) => MarkState::Mixed,
            _ => MarkState::Off,
        }
    }

    /// Kind of the text block holding the caret, if any.
    pub fn block_kind_at_caret(&self) -> Option<BlockKind> {
        let caret = self.caret()?;
        self.doc.kind(caret.block).map(|kind| kind.public())
    }

    /// End the current typing group, so the next edit is its own undo step.
    pub fn break_coalescing(&mut self) {
        self.history.break_coalescing();
    }

    /// Whether there is something to undo.
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Whether there is something to redo.
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Compute the next strictly larger semantic selection rung (word -> pair ->
    /// inline format -> sentence -> leaf -> ancestor container -> document).
    pub fn next_expanded_selection(&self) -> Option<BlockSelection> {
        crate::state::next_expanded_selection(&self.doc, &self.selection)
    }

    /// Undo one group; returns whether anything changed.
    pub fn undo(&mut self) -> bool {
        self.undo_with_spans().is_some()
    }

    /// Undo one group and return the affected `(BlockId, byte_range)` spans in the
    /// resulting document together with whether the undone steps touched a table structure.
    pub(crate) fn undo_with_spans(
        &mut self,
    ) -> Option<(Vec<(BlockId, std::ops::Range<usize>)>, bool)> {
        let entry = self.history.pop_undo()?;
        if Transaction::replay_rev(&entry.inverse_rev, &mut self.doc).is_err() {
            return None;
        }
        let touches_table = step_touches_table(&entry.inverse_rev, &self.doc);
        self.source = entry.source_before.clone();
        let spans = extract_step_spans(entry.inverse_rev.iter().rev(), &self.doc);
        self.selection = self.valid_or_start(entry.selection_before.clone());
        self.stored_marks = None;
        self.history.push_redo(entry);
        Some((spans, touches_table))
    }

    /// Redo one group; returns whether anything changed.
    pub fn redo(&mut self) -> bool {
        self.redo_with_spans().is_some()
    }

    /// Redo one group and return the affected `(BlockId, byte_range)` spans in the
    /// resulting document together with whether the redone steps touched a table structure.
    pub(crate) fn redo_with_spans(
        &mut self,
    ) -> Option<(Vec<(BlockId, std::ops::Range<usize>)>, bool)> {
        let entry = self.history.pop_redo()?;
        if Transaction::replay(&entry.steps, &mut self.doc).is_err() {
            return None;
        }
        let touches_table = step_touches_table(&entry.steps, &self.doc);
        self.source = entry.source_after.clone();
        let spans = extract_step_spans(entry.steps.iter(), &self.doc);
        self.selection = self.valid_or_start(entry.selection_after.clone());
        self.stored_marks = None;
        self.history.push_undo(entry);
        Some((spans, touches_table))
    }

    fn valid_or_start(&self, selection: BlockSelection) -> BlockSelection {
        match self.doc.validate_selection(&selection) {
            Ok(()) => selection,
            Err(_) => match selection {
                BlockSelection::Text { head, .. } => BlockSelection::caret(self.doc.clamp(head)),
                BlockSelection::Cells { head, .. } if self.doc.get(head).is_some() => {
                    BlockSelection::caret(BlockPosition::new(head, 0))
                }
                BlockSelection::Blocks { .. } | BlockSelection::Cells { .. } => {
                    BlockSelection::caret(self.doc.first_caret())
                }
            },
        }
    }

    /// Run `build` as one transaction: normalize, commit, record history.
    /// `build` returns the caret to leave behind. On error nothing changes.
    pub(crate) fn transact(
        &mut self,
        origin: EditOrigin,
        build: impl FnOnce(&mut TransactionBuilder<'_>) -> Result<Option<BlockSelection>, CommandError>,
    ) -> Result<bool, CommandError> {
        let before = self.selection.clone();
        let mut tx = TransactionBuilder::new(&mut self.doc);
        let after = match build(&mut tx) {
            Ok(after) => after,
            Err(err) => {
                tx.rollback();
                return Err(err);
            }
        };
        normalize_footnote_numbers(&mut tx)?;
        let tx = tx
            .finish(origin, before.clone(), before.clone())
            .map_err(CommandError::from)?;
        let changed = !tx.is_empty();
        // Without an explicit caret, map the old selection through the steps.
        let after = after
            .or_else(|| tx.map_selection(&before))
            .unwrap_or(before);
        let after = self.valid_or_start(after);
        let mut tx = tx;
        tx.selection_after = after.clone();
        self.selection = after;
        if changed {
            let source_before = if self.history.will_coalesce(origin) {
                self.history.release_coalesced_after(origin);
                None
            } else {
                Some(self.source.clone())
            };
            self.source.commit(&self.doc, &tx);
            self.history.record(tx, source_before, self.source.clone());
        } else {
            self.history.record(tx, None, self.source.clone());
        }
        Ok(changed)
    }

    #[cfg(test)]
    pub(crate) fn doc(&self) -> &EditorDocument {
        &self.doc
    }
}

fn normalize_footnote_numbers(
    tx: &mut TransactionBuilder<'_>,
) -> Result<(), CommandError> {
    if !tx.doc.footnotes_dirty {
        return Ok(());
    }
    tx.doc.footnotes_dirty = false;
    let mut numbers = std::collections::HashMap::new();
    let mut ordered_identifiers: Vec<(String, SharedString)> = Vec::new();
    let mut replacements = Vec::new();
    for block in tx.doc.walk_leaves() {
        if is_footnote_leaf(&tx.doc, block) {
            continue;
        }
        let Some(inline) = tx.doc.inline(block) else {
            continue;
        };
        for (range, mark, _) in inline.pieces() {
            let Some(link) = &mark.link else {
                continue;
            };
            if !link.url.starts_with(REFERENCE_URL_PREFIX) {
                continue;
            }
            let Some(identifier) = &link.identifier else {
                continue;
            };
            let key = identifier.to_lowercase();
            let number = if let Some(number) = numbers.get(&key) {
                *number
            } else {
                let number = numbers.len() + 1;
                numbers.insert(key.clone(), number);
                ordered_identifiers.push((key, identifier.clone()));
                number
            };
            let display = number.to_string();
            if inline.text().get(range.clone()) != Some(display.as_str()) {
                replacements.push((block, range, InlineText::plain(&display, mark.clone())));
            }
        }
    }

    let mut definitions = HashSet::new();
    let mut section = None;
    for id in tx.doc.children(tx.doc.root).iter().copied() {
        if tx.doc.kind(id) == Some(&crate::kind::BlockKindData::FootnoteSection) {
            section = Some(id);
            break;
        }
    }
    if let Some(section_id) = section {
        for id in tx.doc.children(section_id).iter().copied() {
            if let Some(crate::kind::BlockKindData::Footnote { identifier }) = tx.doc.kind(id) {
                definitions.insert(identifier.to_lowercase());
            }
        }
    }
    let missing: Vec<SharedString> = ordered_identifiers
        .into_iter()
        .filter(|(key, _)| !definitions.contains(key))
        .map(|(_, identifier)| identifier)
        .collect();
    if !missing.is_empty() {
        let section_id = if let Some(section_id) = section {
            section_id
        } else {
            let section = DetachedBlock::container(
                crate::kind::BlockKindData::FootnoteSection,
                Vec::new(),
            );
            let section_id = section.id;
            tx.insert(
                tx.doc.root,
                tx.doc.children(tx.doc.root).len(),
                vec![section],
            )?;
            section_id
        };
        for identifier in missing {
            let item = DetachedBlock::container(
                crate::kind::BlockKindData::Footnote { identifier },
                vec![DetachedBlock::paragraph(InlineText::new())],
            );
            let index = tx.doc.children(section_id).len();
            tx.insert(section_id, index, vec![item])?;
        }
    }

    if let Some(section_id) = section.or_else(|| {
        tx.doc.children(tx.doc.root).iter().copied().find(|id| {
            tx.doc.kind(*id) == Some(&crate::kind::BlockKindData::FootnoteSection)
        })
    }) {
        let mut ordered = tx.doc.children(section_id).to_vec();
        ordered.sort_by_key(|id| {
            tx.doc
                .kind(*id)
                .and_then(|kind| match kind {
                    crate::kind::BlockKindData::Footnote { identifier } => {
                        Some(numbers.get(&identifier.to_lowercase()).copied().unwrap_or(usize::MAX))
                    }
                    _ => None,
                })
                .unwrap_or(usize::MAX)
        });
        for (index, id) in ordered.into_iter().enumerate() {
            let Some((_, current)) = tx.doc.index_in_parent(id) else {
                continue;
            };
            if current != index {
                tx.move_block(id, section_id, index)?;
            }
        }
    }

    for (block, range, insert) in replacements.into_iter().rev() {
        tx.replace_text(block, range, insert)
            .map_err(CommandError::from)?;
    }
    tx.doc.has_footnotes = !numbers.is_empty()
        || section.is_some()
        || tx.doc
            .children(tx.doc.root)
            .iter()
            .any(|id| tx.doc.kind(*id) == Some(&crate::kind::BlockKindData::FootnoteSection));
    *tx.doc.footnote_numbers.borrow_mut() = Some(numbers);
    tx.doc.footnotes_dirty = false;
    Ok(())
}

fn is_footnote_leaf(doc: &EditorDocument, leaf: BlockId) -> bool {
    doc.path(leaf).into_iter().any(|id| {
        matches!(
            doc.kind(id),
            Some(crate::kind::BlockKindData::Footnote { .. })
        )
    })
}

fn valid_footnote_identifier(raw: &str) -> Option<String> {
    let identifier = raw.trim();
    if identifier.is_empty() || identifier.contains(['[', ']', '\n', '\r']) {
        return None;
    }
    Some(identifier.to_owned())
}

/// Find a `[^identifier]` span completed at `caret` whether the user closed it
/// with `]`, prefixed `^id]` with `[`, or inserted `^` into `[id]`.
fn footnote_range_at(text: &str, caret: usize) -> Option<(usize, usize, String)> {
    let prefix = text.get(..caret)?;
    let suffix = text.get(caret..)?;
    // Case 1: caret right after `]` (e.g. `[^id]|`).
    if prefix.ends_with(']') {
        let start = prefix.rfind("[^")?;
        let raw = prefix.get(start + 2..prefix.len() - 1)?;
        let identifier = valid_footnote_identifier(raw)?;
        return Some((start, caret, identifier));
    }
    // Case 2: caret right after `[` before `^id]` (e.g. `[|^id]`).
    if prefix.ends_with('[') && suffix.starts_with('^') {
        let start = caret - 1;
        let close_rel = suffix[1..].find(']')?;
        let end = caret + 1 + close_rel + 1;
        let raw = suffix.get(1..1 + close_rel)?;
        let identifier = valid_footnote_identifier(raw)?;
        return Some((start, end, identifier));
    }
    // Case 3: caret right after `[^` before `id]` (e.g. `[^|id]`).
    if prefix.ends_with("[^") {
        let start = caret - 2;
        let close_rel = suffix.find(']')?;
        let end = caret + close_rel + 1;
        let raw = suffix.get(..close_rel)?;
        let identifier = valid_footnote_identifier(raw)?;
        return Some((start, end, identifier));
    }
    None
}

/// Scan `text` left-to-right for all non-overlapping `[^identifier]` spans.
fn find_footnote_ranges(text: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(rel_start) = text[cursor..].find("[^") {
        let start = cursor + rel_start;
        let body_start = start + 2;
        let Some(rel_end) = text[body_start..].find(']') else {
            break;
        };
        let end = body_start + rel_end + 1;
        let raw = &text[body_start..body_start + rel_end];
        if let Some(identifier) = valid_footnote_identifier(raw) {
            out.push((start, end, identifier));
            cursor = end;
        } else {
            cursor = body_start;
        }
    }
    out
}

fn step_touches_table(steps: &[Step], doc: &EditorDocument) -> bool {
    steps.iter().any(|step| {
        let id = match step {
            Step::InsertBlocks { parent, .. } | Step::RemoveBlocks { parent, .. } => *parent,
            Step::SetKind { block, .. }
            | Step::SetStyle { block, .. }
            | Step::ReplaceText { block, .. }
            | Step::ReplacePlain { block, .. } => *block,
        };
        matches!(
            doc.kind(id),
            Some(
                super::kind::BlockKindData::Table { .. }
                    | super::kind::BlockKindData::TableRow
                    | super::kind::BlockKindData::HtmlTable(_)
                    | super::kind::BlockKindData::HtmlTableRow(_)
            )
        )
    })
}

/// Collect post-replay `(BlockId, byte_range)` spans touched by `steps` for
/// directional pulse feedback. Pure deletion spans fall back to the surviving
/// adjacent character so the user still sees where text disappeared.
fn extract_step_spans<'a>(
    steps: impl IntoIterator<Item = &'a Step>,
    doc: &EditorDocument,
) -> Vec<(BlockId, std::ops::Range<usize>)> {
    let mut out: Vec<(BlockId, std::ops::Range<usize>)> = Vec::new();
    let mut by_block: super::id::FastMap<BlockId, Vec<usize>> = super::id::FastMap::default();
    let mut push_merged =
        |out: &mut Vec<(BlockId, std::ops::Range<usize>)>,
         block: BlockId,
         range: std::ops::Range<usize>| {
            if let Some(indices) = by_block.get(&block) {
                for &ix in indices {
                    let existing = &mut out[ix].1;
                    if range.start <= existing.end && existing.start <= range.end {
                        existing.start = existing.start.min(range.start);
                        existing.end = existing.end.max(range.end);
                        return;
                    }
                }
            }
            let ix = out.len();
            out.push((block, range));
            by_block.entry(block).or_default().push(ix);
        };
    let collect_leaves = |block: BlockId,
                          doc: &EditorDocument,
                          out: &mut Vec<(BlockId, std::ops::Range<usize>)>,
                          push: &mut dyn FnMut(
        &mut Vec<(BlockId, std::ops::Range<usize>)>,
        BlockId,
        std::ops::Range<usize>,
    )| {
        let mut stack = vec![block];
        while let Some(id) = stack.pop() {
            if let Some(text) = doc.leaf_text(id) {
                push(out, id, 0..text.len());
            } else {
                for &child in doc.children(id).iter().rev() {
                    stack.push(child);
                }
            }
        }
    };
    let collect_detached_leaves = |blocks: &[DetachedBlock],
                                   doc: &EditorDocument,
                                   out: &mut Vec<(BlockId, std::ops::Range<usize>)>,
                                   push: &mut dyn FnMut(
        &mut Vec<(BlockId, std::ops::Range<usize>)>,
        BlockId,
        std::ops::Range<usize>,
    )| {
        let mut stack: Vec<&DetachedBlock> = blocks.iter().rev().collect();
        while let Some(b) = stack.pop() {
            match &b.content {
                DetachedContent::Leaf(_) => {
                    if let Some(text) = doc.leaf_text(b.id) {
                        push(out, b.id, 0..text.len());
                    }
                }
                DetachedContent::Children(children) => {
                    for child in children.iter().rev() {
                        stack.push(child);
                    }
                }
            }
        }
    };
    let clamp_or_neighbor = |text: &str, start: usize, end: usize| -> std::ops::Range<usize> {
        let len = text.len();
        let mut s = start.min(len);
        while s > 0 && !text.is_char_boundary(s) {
            s -= 1;
        }
        let mut e = end.min(len);
        while e < len && !text.is_char_boundary(e) {
            e += 1;
        }
        if s < e {
            return s..e;
        }
        if s > 0
            && let Some((prev, _)) = text[..s].char_indices().next_back()
        {
            return prev..s;
        }
        if s < len
            && let Some(ch) = text[s..].chars().next()
        {
            return s..s + ch.len_utf8();
        }
        0..0
    };

    for step in steps {
        match step {
            Step::ReplaceText { block, range, insert } => {
                if let Some(text) = doc.leaf_text(*block) {
                    let span = clamp_or_neighbor(text, range.start, range.start + insert.len());
                    push_merged(&mut out, *block, span);
                }
            }
            Step::ReplacePlain { block, range, insert } => {
                if let Some(text) = doc.leaf_text(*block) {
                    let span = clamp_or_neighbor(text, range.start, range.start + insert.len());
                    push_merged(&mut out, *block, span);
                }
            }
            Step::InsertBlocks { blocks, .. } => {
                collect_detached_leaves(blocks, doc, &mut out, &mut push_merged);
            }
            Step::SetKind { block, .. } | Step::SetStyle { block, .. } => {
                collect_leaves(*block, doc, &mut out, &mut push_merged);
            }
            Step::RemoveBlocks { parent, range } => {
                let children = doc.children(*parent);
                if let Some(&neighbor) = children
                    .get(range.start)
                    .or_else(|| range.start.checked_sub(1).and_then(|i| children.get(i)))
                {
                    let mut first_leaf = None;
                    let mut stack = vec![neighbor];
                    while let Some(id) = stack.pop() {
                        if doc.leaf_text(id).is_some() {
                            first_leaf = Some(id);
                            break;
                        }
                        for &child in doc.children(id).iter().rev() {
                            stack.push(child);
                        }
                    }
                    if let Some(leaf_id) = first_leaf
                        && let Some(text) = doc.leaf_text(leaf_id)
                    {
                        let span = clamp_or_neighbor(text, 0, 0);
                        push_merged(&mut out, leaf_id, span);
                    }
                }
            }
        }
    }
    out
}
