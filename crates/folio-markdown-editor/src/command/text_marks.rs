//! Text insertion, inline Markdown paste, math input rules, and inline mark operations.

use super::*;

fn inherited_marks_in_inline(inline: &InlineText, offset: usize) -> TextMark {
    let before = inline.mark_before(offset);
    let after = inline.mark_after(offset);
    match (before, after) {
        (Some(b), Some(a)) if b == a => b.clone(),
        (Some(b), _) => {
            let mut mark = b.clone();
            for kind in [MarkKind::Link, MarkKind::Code] {
                if !kind.extends_at_boundary() {
                    mark = MarkChange::new().clear(kind).apply(&mark);
                }
            }
            mark
        }
        _ => TextMark::default(),
    }
}

impl BlockEditorModel {
    /// Marks for text typed at `pos` (D6): bold/italic/strike/underline/
    /// highlight extend at their trailing edge; link and code only apply
    /// strictly inside.
    pub(crate) fn inherited_marks(&self, pos: BlockPosition) -> TextMark {
        let Some(inline) = self.doc.inline(pos.block) else {
            return TextMark::default();
        };
        inherited_marks_in_inline(inline, pos.offset)
    }

    /// Per-leaf `(block, start, end)` covered by a text range.
    pub(crate) fn text_ranges(&self, range: ResolvedSelection) -> Vec<(BlockId, usize, usize)> {
        // O(1) leaf lookups through the order index (Phase 5: painting a
        // selection costs O(selected leaves), not O(document)).
        let leaves = self.doc.leaves();
        let (Some(si), Some(ei)) = (
            self.doc.order.rank(range.start.block).map(|r| r as usize),
            self.doc.order.rank(range.end.block).map(|r| r as usize),
        ) else {
            return Vec::new();
        };
        leaves[si..=ei]
            .iter()
            .map(|id| {
                let len = self.doc.leaf_len(*id).unwrap_or(0);
                let lo = if *id == range.start.block {
                    range.start.offset
                } else {
                    0
                };
                let hi = if *id == range.end.block {
                    range.end.offset
                } else {
                    len
                };
                (*id, lo, hi)
            })
            .collect()
    }

    pub(super) fn resolved(&self) -> Result<ResolvedSelection, CommandError> {
        Ok(self.doc.resolve_selection(&self.selection)?)
    }

    /// Insert plain text at the selection (replacing it); `\n` splits blocks.
    pub fn insert_text(&mut self, text: &str, origin: EditOrigin) -> Result<(), CommandError> {
        // Typing over a node or cell selection first replaces it; the
        // replacement and the typing are one undo step.
        if self.selected_cells().is_some() || self.is_block_selection() {
            self.history.begin_transaction();
            let result = (|| {
                if self.selected_cells().is_some() {
                    self.clear_cells(origin)?;
                } else {
                    self.replace_blocks_with_paragraph(origin)?;
                }
                self.insert_text_at_selection(text, origin)
            })();
            self.history.commit_transaction();
            return result;
        }
        self.insert_text_at_selection(text, origin)
    }

    /// Replace a batch of `(block, start, end, replacement)` text ranges in a
    /// single transaction when all replacements are single-line (e.g. Replace All).
    /// Callers pass ranges in document order; they are applied in reverse order so
    /// earlier offsets within each leaf stay valid.
    pub(crate) fn replace_text_ranges(
        &mut self,
        edits: Vec<(BlockId, usize, usize, String)>,
        origin: EditOrigin,
    ) -> Result<(), CommandError> {
        if edits.is_empty() {
            return Ok(());
        }
        if edits.iter().all(|(_, _, _, resolved)| !resolved.contains('\n')) {
            self.transact(origin, |tx| {
                let mut last_caret = None;
                for (block, start, end, resolved) in edits.into_iter().rev() {
                    if tx.doc.plain(block).is_some() {
                        let clean = resolved.replace('\r', "");
                        tx.replace_plain(block, start..end, &clean)?;
                        last_caret = Some(BlockPosition::new(block, start + clean.len()));
                    } else if let Some(inline) = tx.doc.inline(block) {
                        let marks = inherited_marks_in_inline(inline, start);
                        let insert = InlineText::plain(&resolved, marks);
                        let len = insert.len();
                        tx.replace_text(block, start..end, insert)?;
                        last_caret = Some(BlockPosition::new(block, start + len));
                    } else {
                        return Err(CommandError::NotEditable(block));
                    }
                }
                Ok(last_caret.map(BlockSelection::caret))
            })?;
            return Ok(());
        }
        self.history.begin_transaction();
        let mut result: Result<(), CommandError> = Ok(());
        for (block, start, end, resolved) in edits.into_iter().rev() {
            if let Err(err) = self
                .set_selection(BlockSelection::Text {
                    anchor: BlockPosition::new(block, start),
                    head: BlockPosition::new(block, end),
                })
                .map_err(CommandError::from)
                .and_then(|_| self.insert_text(&resolved, origin))
            {
                result = Err(err);
                break;
            }
        }
        self.history.commit_transaction();
        result
    }

    /// Replace a `BlockSelection::Blocks` by one empty paragraph holding
    /// the caret (like Select All + typing).
    pub(super) fn replace_blocks_with_paragraph(&mut self, origin: EditOrigin) -> Result<bool, CommandError> {
        if let Some((parent, range)) = self.selected_blocks() {
            if self.doc.kind(parent) == Some(&BlockKindData::FootnoteSection) {
                let selected = self.doc.children(parent)[range].to_vec();
                return self.transact(origin, |tx| {
                    remove_footnote_items_in_tx(tx, &selected)?;
                    tx.normalize()?;
                    Ok(caret(tx.doc.first_body_caret()))
                });
            }
            if self.doc.children(parent)[range.clone()]
                .iter()
                .any(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
            {
                return Ok(false);
            }
            return self.transact(origin, |tx| {
                let start = range.start;
                tx.remove(parent, range)?;
                let paragraph = DetachedBlock::paragraph(InlineText::new());
                let id = paragraph.id;
                tx.insert(parent, start, vec![paragraph])?;
                Ok(caret(BlockPosition::new(id, 0)))
            });
        }
        let Some(targets) = self.selected_block_targets() else {
            return Ok(false);
        };
        if targets.is_empty() {
            return Ok(false);
        }
        self.transact(origin, |tx| {
            let first_root_ix = targets
                .first()
                .and_then(|id| tx.doc.path(*id).get(1).copied())
                .and_then(|top| tx.doc.index_in_parent(top).map(|(_, ix)| ix))
                .unwrap_or(0);
            remove_block_targets_in_tx(tx, &targets)?;
            tx.normalize()?;
            let root = tx.doc.root;
            let insert_at = first_root_ix.min(tx.doc.children(root).len());
            let paragraph = DetachedBlock::paragraph(InlineText::new());
            let id = paragraph.id;
            tx.insert(root, insert_at, vec![paragraph])?;
            Ok(caret(BlockPosition::new(id, 0)))
        })
    }

    fn insert_text_at_selection(
        &mut self,
        text: &str,
        origin: EditOrigin,
    ) -> Result<(), CommandError> {
        let range = self.resolved()?;
        let stored = self.stored_marks.clone();
        let marks = match &stored {
            Some(marks) => marks.clone(),
            None => self.inherited_marks(range.start),
        };
        self.transact(origin, |tx| {
            let mut pos = if range.is_collapsed() {
                range.start
            } else {
                delete_range(tx, range)?
            };
            if tx.doc.plain(pos.block).is_some() {
                // Code: raw text, newlines included; marks do not apply.
                let text = text.replace('\r', "");
                tx.replace_plain(pos.block, pos.offset..pos.offset, &text)?;
                pos.offset += text.len();
                return Ok(caret(pos));
            }
            for (ix, line) in text.split('\n').enumerate() {
                if ix > 0 {
                    pos = split_at(tx, pos)?;
                }
                let Some(inline) = tx.doc.inline(pos.block) else {
                    return Err(CommandError::NotEditable(pos.block));
                };
                let _ = inline;
                let insert = InlineText::plain(line, marks.clone());
                let len = insert.len();
                tx.replace_text(pos.block, pos.offset..pos.offset, insert)?;
                pos.offset += len;
            }
            Ok(caret(pos))
        })?;
        Ok(())
    }

    /// Parse `text` as Markdown blocks and insert them at top-level `gap`,
    /// replacing a sole empty body paragraph in a blank document. Returns the
    /// inserted top-level block IDs for post-drop settle animation.
    pub fn insert_markdown_blocks_at_gap(
        &mut self,
        gap: usize,
        text: &str,
        convert_footnotes: bool,
        origin: EditOrigin,
    ) -> Result<Vec<BlockId>, CommandError> {
        let normalized = super::math::normalize_math(text);
        let mut blocks =
            super::import::import_markdown_blocks(&normalized, self.doc.extensions.clone())
                .unwrap_or_default();
        blocks.retain(|b| !matches!(b.kind, BlockKindData::FrontMatter { .. }));
        if blocks.is_empty() {
            blocks.push(DetachedBlock::paragraph(InlineText::plain(
                text,
                TextMark::default(),
            )));
        }
        let ids: Vec<_> = blocks.iter().map(|b| b.id).collect();
        let last = *ids.last().expect("drop contains blocks");
        let ends_with_custom_block = matches!(
            blocks.last().map(|b| &b.content),
            Some(DetachedContent::Leaf(BlockContent::Atom(
                super::document::AtomData::Custom(_)
            )))
        );
        let convert_footnotes = convert_footnotes && text.contains("[^") && text.contains(']');
        let before_leaves: Option<HashSet<BlockId>> =
            convert_footnotes.then(|| self.doc.walk_leaves().into_iter().collect());

        self.history.begin_transaction();
        let result = (|| -> Result<(), CommandError> {
            self.transact(origin, |tx| {
                let root = tx.doc.root;
                let children = tx.doc.children(root);
                let gap = match children {
                    [only]
                        if matches!(tx.doc.kind(*only), Some(BlockKindData::Paragraph))
                            && tx.doc.leaf_len(*only) == Some(0) =>
                    {
                        tx.remove(root, 0..1)?;
                        0
                    }
                    [first, second]
                        if matches!(
                            tx.doc.kind(*first),
                            Some(BlockKindData::FrontMatter { .. })
                        ) && matches!(tx.doc.kind(*second), Some(BlockKindData::Paragraph))
                            && tx.doc.leaf_len(*second) == Some(0) =>
                    {
                        tx.remove(root, 1..2)?;
                        1
                    }
                    _ => gap.min(children.len()),
                };
                tx.insert(root, gap, blocks)?;
                if ends_with_custom_block {
                    let (_, index) = tx
                        .doc
                        .index_in_parent(last)
                        .expect("inserted block has parent");
                    let next = tx.doc.children(root).get(index + 1).copied();
                    if let Some(next) = next.filter(|id| tx.doc.inline(*id).is_some()) {
                        return Ok(caret(BlockPosition::new(next, 0)));
                    }
                    let paragraph = DetachedBlock::paragraph(InlineText::new());
                    let id = paragraph.id;
                    tx.insert(root, index + 1, vec![paragraph])?;
                    return Ok(caret(BlockPosition::new(id, 0)));
                }
                Ok(caret(tx.doc.last_leaf_in(last)))
            })?;
            if let Some(before) = &before_leaves {
                let touched: Vec<BlockId> = self
                    .doc
                    .walk_leaves()
                    .into_iter()
                    .filter(|id| !before.contains(id))
                    .collect();
                self.apply_footnote_rules_in_blocks(&touched, origin)?;
            }
            Ok(())
        })();
        self.history.commit_transaction();
        result?;
        Ok(ids)
    }

    /// Paste the editor's own inline Markdown copy (D17): each line is
    /// parsed as inline Markdown (marks survive), lines become blocks as
    /// typed. Edge whitespace stays literal. One undo step. In a code block
    /// the marks are dropped (the text is inserted raw); `Ok(false)` when
    /// the target cannot take it (a table cell with several lines).
    pub fn paste_inline_markdown(&mut self, text: &str) -> Result<bool, CommandError> {
        let lines: Vec<InlineText> = text
            .split('\n')
            .map(|l| self.inline_from_markdown(l))
            .collect();
        let cell = |m: &Self| m.current_cell().is_some();
        if lines.len() > 1 && cell(self) {
            return Ok(false);
        }
        self.history.begin_transaction();
        let result = (|| {
            if self.selected_cells().is_some() {
                self.clear_cells(EditOrigin::Paste)?;
            } else if self.is_block_selection() {
                self.replace_blocks_with_paragraph(EditOrigin::Paste)?;
            }
            let range = self.resolved()?;
            self.transact(EditOrigin::Paste, |tx| {
                let mut pos = if range.is_collapsed() {
                    range.start
                } else {
                    delete_range(tx, range)?
                };
                if tx.doc.plain(pos.block).is_some() {
                    let raw = lines
                        .iter()
                        .map(InlineText::text)
                        .collect::<Vec<_>>()
                        .join("\n");
                    tx.replace_plain(pos.block, pos.offset..pos.offset, &raw)?;
                    pos.offset += raw.len();
                    return Ok(caret(pos));
                }
                for (ix, line) in lines.iter().enumerate() {
                    if ix > 0 {
                        pos = split_at(tx, pos)?;
                    }
                    if tx.doc.inline(pos.block).is_none() {
                        return Err(CommandError::NotEditable(pos.block));
                    }
                    let len = line.len();
                    tx.replace_text(pos.block, pos.offset..pos.offset, line.clone())?;
                    pos.offset += len;
                }
                Ok(caret(pos))
            })
        })();
        self.history.commit_transaction();
        result.map(|_| true)
    }

    /// Convert the completed formula under the caret without reparsing the whole
    /// document, preserving surrounding text and the editor's transaction history.
    pub(crate) fn apply_math_rule(&mut self) -> Result<(), CommandError> {
        let Some(pos) = self.caret().filter(|_| self.selection.is_collapsed()) else {
            return Ok(());
        };
        if self.apply_multiline_math_rule(pos)? {
            return Ok(());
        }
        let Some(inline) = self.doc.inline(pos.block) else {
            return Ok(());
        };
        let text = inline.text();
        if !text.contains('$') && !text.contains("\\(") && !text.contains("\\[") {
            return Ok(());
        }
        let Some((start, formula_end, latex, display)) = math_range_at(text, pos.offset) else {
            return Ok(());
        };
        // The host plugin decides whether this is math. Code marks and existing
        // atoms must never be interpreted as Markdown syntax a second time.
        if inline.pieces().any(|(range, mark, atom)| {
            range.start < formula_end && range.end > start && (mark.code || atom.is_some())
        }) {
            return Ok(());
        }
        let marks = inline.mark_after(start).cloned().unwrap_or_default();
        if display {
            self.set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(pos.block, start),
                head: BlockPosition::new(pos.block, formula_end),
            })?;
            // Flow math requires its fence on separate lines; this also keeps
            // `$$a$$` from being classified as an inline formula by markdown-rs.
            self.paste_blocks_markdown(&format!("$$\n{latex}\n$$"))?;
            return Ok(());
        }
        let source = &text[start..formula_end];
        let parsed = super::math::parse_markdown(source, self.doc.extensions.clone())
            .map_err(|error| CommandError::Internal(error.to_string()))?;
        let mut blocks = Vec::new();
        for node in parsed.iter() {
            super::import::import_block(node, &super::import::Defs::new(), &mut blocks);
        }
        let [block] = blocks.as_slice() else {
            return Ok(());
        };
        let atom = match &block.content {
            DetachedContent::Leaf(BlockContent::Inline(value)) => {
                let mut pieces = value.pieces();
                match (pieces.next(), pieces.next()) {
                    (Some((_, _, Some(atom @ super::inline::InlineAtom::Custom(_)))), None) => {
                        atom.clone()
                    }
                    _ => return Ok(()),
                }
            }
            DetachedContent::Leaf(BlockContent::Atom(super::document::AtomData::Custom(node))) => {
                super::inline::InlineAtom::Custom(node.clone())
            }
            _ => return Ok(()),
        };
        let insert = InlineText::atom(atom, marks);
        let new_caret = start + insert.len();
        self.break_coalescing();
        self.transact(EditOrigin::InputRule("math"), |tx| {
            tx.replace_text(pos.block, start..formula_end, insert)?;
            Ok(caret(BlockPosition::new(pos.block, new_caret)))
        })?;
        self.break_coalescing();
        Ok(())
    }

    pub(super) fn apply_multiline_math_rule(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        const MAX_MULTILINE_MATH_SIBLINGS: usize = 64;
        let is_prose = |id: BlockId| {
            self.doc.kind(id) == Some(&BlockKindData::Paragraph)
                && self.doc.inline(id).is_some_and(|inline| {
                    !inline
                        .pieces()
                        .any(|(_, mark, atom)| mark.code || atom.is_some())
                })
        };
        if !is_prose(pos.block) {
            return Ok(false);
        }
        let Some((parent, index)) = self.doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        let siblings = self.doc.children(parent);
        let min_first = index.saturating_sub(MAX_MULTILINE_MATH_SIBLINGS);
        let max_last = (index + 1 + MAX_MULTILINE_MATH_SIBLINGS).min(siblings.len());
        let curr_text = self.doc.inline(pos.block).expect("prose leaf").text();
        let curr_has_open = curr_text.contains("$$") || curr_text.contains("\\[");
        let curr_has_close = curr_text.contains("$$") || curr_text.contains("\\]");
        let mut prev_open = None;
        for ix in (min_first..index).rev() {
            let id = siblings[ix];
            if !is_prose(id) {
                break;
            }
            let text = self.doc.inline(id).expect("prose leaf").text();
            if text.contains("$$") || text.contains("\\[") {
                prev_open = Some(ix);
                break;
            }
        }
        if prev_open.is_none() && !curr_has_open {
            return Ok(false);
        }
        let mut next_close = None;
        for ix in index + 1..max_last {
            let id = siblings[ix];
            if !is_prose(id) {
                break;
            }
            let text = self.doc.inline(id).expect("prose leaf").text();
            if text.contains("$$") || text.contains("\\]") {
                next_close = Some(ix);
                break;
            }
        }
        if next_close.is_none() && !curr_has_close {
            return Ok(false);
        }
        let first = prev_open.unwrap_or(index);
        let last = next_close.map_or(index + 1, |ix| ix + 1);
        if last - first <= 1 {
            return Ok(false);
        }
        // Typed Enter creates sibling paragraphs. Recognize the complete display
        // formula across those leaves, including edits inside existing fences.
        let mut source = String::new();
        let mut offsets = Vec::with_capacity(last - first);
        let mut caret_offset = 0;
        for block in &siblings[first..last] {
            if !source.is_empty() {
                source.push('\n');
            }
            offsets.push((*block, source.len()));
            if *block == pos.block {
                caret_offset = source.len() + pos.offset;
            }
            source.push_str(self.doc.inline(*block).expect("prose leaf").text());
        }
        let Some((start, end, latex, true)) = math_range_at(&source, caret_offset) else {
            return Ok(false);
        };
        let position = |offset| {
            let (block, start) = offsets
                .iter()
                .rev()
                .find(|(_, start)| *start <= offset)
                .expect("formula is in prose");
            BlockPosition::new(*block, offset - start)
        };
        self.set_selection(BlockSelection::Text {
            anchor: position(start),
            head: position(end),
        })?;
        self.paste_blocks_markdown(&format!("$$\n{latex}\n$$"))?;
        Ok(true)
    }

    /// One line of inline Markdown as marked text. Leading and trailing
    /// whitespace stays literal (a Markdown paragraph would drop it); a line
    /// that does not parse to exactly one paragraph is kept as plain text.
    pub(super) fn inline_from_markdown(&self, line: &str) -> InlineText {
        let core = line.trim();
        if core.is_empty() {
            return InlineText::plain(line, TextMark::default());
        }
        let start = line.len() - line.trim_start().len();
        let parsed = super::math::parse_markdown(core, self.doc.extensions.clone())
            .ok()
            .and_then(|parsed| {
                let mut defs = super::import::Defs::new();
                super::import::collect_definitions(&parsed, &mut defs);
                let mut blocks = Vec::new();
                for node in parsed.iter() {
                    super::import::import_block(node, &defs, &mut blocks);
                }
                match (blocks.len(), blocks.pop()) {
                    (1, Some(block)) if block.kind == BlockKindData::Paragraph => {
                        match block.content {
                            DetachedContent::Leaf(BlockContent::Inline(inline)) => Some(inline),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            });
        let Some(inline) = parsed else {
            return InlineText::plain(line, TextMark::default());
        };
        let mut out = InlineText::plain(&line[..start], TextMark::default());
        out.push(inline);
        out.push(InlineText::plain(
            &line[start + core.len()..],
            TextMark::default(),
        ));
        out
    }

    /// Backspace (`forward == false`) or Delete: a grapheme, the selection, a join with the neighbouring block, or (next to a table) select the table.

    pub(super) fn apply_mark(&mut self, change: MarkChange) -> Result<bool, CommandError> {
        let range = self.resolved()?;
        if range.is_collapsed() {
            let current = self.active_marks().0;
            self.stored_marks = Some(change.apply(&current));
            return Ok(false);
        }
        let ranges = match self.selected_cells() {
            Some(cells) => cells
                .into_iter()
                .flatten()
                .map(|c| (c, 0, self.doc.leaf_len(c).unwrap_or(0)))
                .collect(),
            None => self.text_ranges(range),
        };
        self.apply_mark_ranges(ranges, change)
    }

    /// Clear the mark at its saved ordinal without changing the active selection.
    /// `None` means the saved quote no longer resolves in this document.
    pub fn clear_saved_highlight(
        &mut self,
        quote: &str,
        occurrence: usize,
    ) -> Result<Option<bool>, CommandError> {
        let Some(selection) = self.quote_selection(quote, occurrence, false) else {
            return Ok(None);
        };
        let range = self.doc.resolve_selection(&selection)?;
        self.apply_mark_ranges(self.text_ranges(range), MarkChange::new().clear(MarkKind::Highlight))
            .map(Some)
    }

    pub(super) fn apply_mark_ranges(
        &mut self,
        ranges: Vec<(BlockId, usize, usize)>,
        change: MarkChange,
    ) -> Result<bool, CommandError> {
        let selection = self.selection.clone();
        self.transact(EditOrigin::Command("toggle_mark"), |tx| {
            for (block, lo, hi) in ranges {
                let Some(inline) = tx.doc.inline(block) else {
                    continue;
                };
                if lo >= hi {
                    continue;
                }
                let mut marked = inline.slice(lo..hi);
                let len = marked.len();
                marked.map_marks(0..len, |mark| change.apply(mark));
                if marked != inline.slice(lo..hi) {
                    tx.replace_text(block, lo..hi, marked)?;
                }
            }
            Ok(Some(selection))
        })
    }
}