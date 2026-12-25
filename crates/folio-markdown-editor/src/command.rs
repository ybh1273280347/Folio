use super::{
    document::{BlockContent, EditorDocument},
    editor::BlockEditorModel,
    footnote::REFERENCE_URL_PREFIX,
    id::BlockId,
    inline::InlineText,
    kind::{BlockKind, BlockKindData, FoldSyntax},
    marks::{MarkChange, MarkKind, MarkState},
    position::{BlockPosition, PositionError},
    selection::{BlockSelection, ResolvedSelection, SelectionError},
    step::{DetachedBlock, DetachedContent, StepError},
    transaction::{EditOrigin, TransactionBuilder},
};
use gpui::SharedString;
use std::collections::HashSet;

use gpui_kit::base::text::editor_host::TextMark;

/// Target gap for reordering blocks, list items, or creating/updating columns.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlockDropTarget {
    /// Gap between top-level blocks under `doc.root` (`0..=len`).
    TopGap(usize),
    /// Gap between items inside `list` (`0..=len`).
    ListGap { list: BlockId, index: usize },
    /// Gap between blocks inside a `Column` (`0..=len`).
    ColumnGap { column: BlockId, index: usize },
    /// Left (`after == false`) or right (`after == true`) edge of a top-level
    /// block, wrapping both into a 2-column `Columns` row.
    BesideBlock { block: BlockId, after: bool },
    /// Insert a new `Column` into an existing `Columns` row at `index` (`0..=cols.len()`).
    ColumnSplit { columns: BlockId, index: usize },
}

/// Unified target block type for [`EditorCommand::TurnInto`].
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlockTurnTarget {
    Paragraph,
    Heading { level: u8 },
    BulletList,
    OrderedList,
    TaskList,
    Blockquote,
    CodeBlock,
}

#[non_exhaustive]
#[derive(Clone, PartialEq, Debug)]
pub enum EditorCommand {
    ToggleMark(MarkKind),
    ApplyMark(MarkChange),
    SetBlockKind(BlockKind),
    /// Losslessly convert the current block, list item, or block selection into `BlockTurnTarget`.
    TurnInto(BlockTurnTarget),
    ToggleList {
        ordered: bool,
    },
    ToggleTask,
    /// Make the caret's list item a task item, checked or not (D14).
    SetTaskChecked(bool),
    Indent,
    Outdent,
    MoveBlocks {
        down: bool,
    },
    InsertBlock(BlockKind),
    /// Make the caret's paragraph a code block (its text becomes the code),
    /// or set the language of the code block holding the caret.
    SetCodeBlock {
        lang: Option<String>,
    },
    /// Insert an empty table (`rows` includes the header row) after the
    /// caret's block, replacing it when it is an empty paragraph.
    InsertTable {
        rows: usize,
        cols: usize,
    },
    /// Add or remove a row or column at the caret's cell.
    EditTable(super::table::TableEdit),
    SelectAll,
    DeleteSelection,
    /// Wrap the caret's paragraph, heading or code block in a blockquote,
    /// or, when the caret is already in one, unwrap the nearest quote
    /// (its blocks move out in place; nothing is lost).
    ToggleBlockquote,
}

#[non_exhaustive]
#[derive(Clone, PartialEq, Debug)]
pub enum CommandError {
    Position(PositionError),
    Selection(SelectionError),
    /// The caret is in a block the spike cannot edit in place (code block,
    /// atom); Phase 4.
    NotEditable(BlockId),
    Unsupported(&'static str),
    /// A step failed; the transaction was rolled back.
    Internal(String),
}

impl From<StepError> for CommandError {
    fn from(error: StepError) -> Self {
        Self::Internal(format!("{error:?}"))
    }
}

impl From<SelectionError> for CommandError {
    fn from(error: SelectionError) -> Self {
        Self::Selection(error)
    }
}

impl From<PositionError> for CommandError {
    fn from(error: PositionError) -> Self {
        Self::Position(error)
    }
}

/// A position plus its path from the root, which commands walk to find
/// their target ("the nearest `ListItem`") at any nesting depth (R7).
pub(crate) struct ResolvedPosition {
    pub(crate) pos: BlockPosition,
    pub(crate) path: Vec<BlockId>,
}

impl ResolvedPosition {
    pub(crate) fn resolve(doc: &EditorDocument, pos: BlockPosition) -> Result<Self, PositionError> {
        let pos = doc.validate(pos)?;
        Ok(Self {
            pos,
            path: doc.path(pos.block),
        })
    }

    /// Nearest ancestor-or-self matching `pred`, innermost first.
    pub(crate) fn nearest(
        &self,
        doc: &EditorDocument,
        pred: impl Fn(&BlockKindData) -> bool,
    ) -> Option<BlockId> {
        self.path
            .iter()
            .rev()
            .copied()
            .find(|id| doc.kind(*id).is_some_and(&pred))
    }
}

fn is_list_item(kind: &BlockKindData) -> bool {
    matches!(kind, BlockKindData::ListItem { .. })
}

fn is_reorderable_item(kind: &BlockKindData) -> bool {
    matches!(kind, BlockKindData::ListItem { .. })
}

fn footnote_section_for(doc: &EditorDocument, block: BlockId) -> Option<BlockId> {
    doc.parent(block)
        .filter(|parent| doc.kind(*parent) == Some(&BlockKindData::FootnoteSection))
}

fn footnote_item_for_leaf(doc: &EditorDocument, leaf: BlockId) -> Option<BlockId> {
    let mut current = leaf;
    loop {
        if matches!(doc.kind(current), Some(BlockKindData::Footnote { .. })) {
            return Some(current);
        }
        current = doc.parent(current)?;
    }
}

fn crosses_footnote_boundary(doc: &EditorDocument, a: BlockId, b: BlockId) -> bool {
    let a_item = footnote_item_for_leaf(doc, a);
    let b_item = footnote_item_for_leaf(doc, b);
    a_item != b_item && (a_item.is_some() || b_item.is_some())
}

fn remove_footnote_items_in_tx(
    tx: &mut TransactionBuilder<'_>,
    items: &[BlockId],
) -> Result<(), CommandError> {
    let identifiers: HashSet<String> = items
        .iter()
        .filter_map(|id| match tx.doc.kind(*id) {
            Some(BlockKindData::Footnote { identifier }) => Some(identifier.to_lowercase()),
            _ => None,
        })
        .collect();
    let mut references = Vec::new();
    if !identifiers.is_empty() {
        for leaf in tx.doc.walk_leaves() {
            if footnote_item_for_leaf(&tx.doc, leaf).is_some() {
                continue;
            }
            let Some(inline) = tx.doc.inline(leaf) else {
                continue;
            };
            for (range, mark, _) in inline.pieces() {
                let Some(link) = &mark.link else {
                    continue;
                };
                let Some(identifier) = &link.identifier else {
                    continue;
                };
                if link.url.starts_with(REFERENCE_URL_PREFIX)
                    && identifiers.contains(&identifier.to_lowercase())
                {
                    references.push((leaf, range));
                }
            }
        }
    }
    for (leaf, range) in references.into_iter().rev() {
        tx.replace_text(leaf, range, InlineText::new())?;
    }
    let mut sections = Vec::new();
    for item in items.iter().rev().copied() {
        let Some(parent) = tx.doc.parent(item) else {
            continue;
        };
        if tx.doc.kind(parent) == Some(&BlockKindData::FootnoteSection) {
            sections.push(parent);
        }
        if tx.doc.get(item).is_some() {
            tx.remove_block(item)?;
        }
    }
    sections.sort_unstable();
    sections.dedup();
    for section in sections {
        if tx.doc.get(section).is_some() && tx.doc.children(section).is_empty() {
            tx.remove_block(section)?;
        }
    }
    Ok(())
}

fn caret(pos: BlockPosition) -> Option<BlockSelection> {
    Some(BlockSelection::caret(pos))
}

use super::math::math_range_at;

/// Delete a resolved range and return where the caret goes. Atoms and code
/// blocks between (or at fully covered ends of) the range are removed.
fn delete_range(
    tx: &mut TransactionBuilder<'_>,
    range: ResolvedSelection,
) -> Result<BlockPosition, CommandError> {
    let (start, end) = (range.start, range.end);
    let doc = &*tx.doc;
    if start.block == end.block {
        if doc.inline(start.block).is_some() {
            tx.replace_text(start.block, start.offset..end.offset, InlineText::new())?;
        } else if doc.plain(start.block).is_some() {
            tx.replace_plain(start.block, start.offset..end.offset, "")?;
        } else if start.offset == 0 && end.offset == 1 {
            tx.remove_block(start.block)?;
        }
        return Ok(start);
    }
    // Select-all followed by an edit starts a fresh document (R2 repro):
    // every leaf is fully covered, including the code block.
    if start == doc.first_caret()
        && end.block == doc.last_caret().block
        && end.offset == doc.last_caret().offset
    {
        let root = doc.root;
        let len = doc.children(root).len();
        tx.remove(root, 0..len)?;
        let paragraph = DetachedBlock::paragraph(InlineText::new());
        let id = paragraph.id;
        tx.insert(root, 0, vec![paragraph])?;
        return Ok(BlockPosition::new(id, 0));
    }
    let leaves = doc.walk_leaves();
    let (Some(si), Some(ei)) = (
        leaves.iter().position(|id| *id == start.block),
        leaves.iter().position(|id| *id == end.block),
    ) else {
        return Err(CommandError::Position(PositionError::UnknownBlock(
            start.block,
        )));
    };
    let is_cell =
        |doc: &EditorDocument, id: BlockId| doc.kind(id).is_some_and(BlockKindData::is_table_cell);
    let is_fold_title = |doc: &EditorDocument, id: BlockId| {
        doc.index_in_parent(id).is_some_and(|(parent, index)| {
            index == 0 && matches!(doc.kind(parent), Some(BlockKindData::Fold { .. }))
        })
    };

    // Start leaf.
    let start_code = doc.plain(start.block).map(str::len);
    let start_kept = if let Some(inline) = doc.inline(start.block) {
        let len = inline.len();
        tx.replace_text(start.block, start.offset..len, InlineText::new())?;
        true
    } else if let Some(len) = start_code {
        // Code keeps its head; it never joins with text.
        tx.replace_plain(start.block, start.offset..len, "")?;
        true
    } else if start.offset == 0 {
        tx.remove_block(start.block)?;
        false
    } else {
        false
    };
    let start_inline = start_kept && start_code.is_none();
    // Leaves in between.
    for id in &leaves[si + 1..ei] {
        if is_fold_title(tx.doc, *id)
            && let Some((fold, _)) = tx.doc.index_in_parent(*id)
            && leaves.iter().position(|leaf| *leaf == tx.doc.last_leaf_in(fold).block).is_some_and(|last| last < ei)
        {
            tx.remove_block(fold)?;
            continue;
        }
        if is_cell(tx.doc, *id) || is_fold_title(tx.doc, *id) {
            let len = tx.doc.leaf_len(*id).unwrap_or(0);
            tx.replace_text(*id, 0..len, InlineText::new())?;
        } else if tx.doc.get(*id).is_some() {
            tx.remove_block(*id)?;
        }
    }
    // End leaf.
    if let Some(inline) = tx.doc.inline(end.block) {
        let tail = inline.slice(end.offset..inline.len());
        let joinable = start_inline && !is_cell(tx.doc, end.block) && !is_cell(tx.doc, start.block)
            && !is_fold_title(tx.doc, end.block);
        if joinable {
            tx.remove_block(end.block)?;
            tx.replace_text(start.block, start.offset..start.offset, tail)?;
        } else {
            tx.replace_text(end.block, 0..end.offset, InlineText::new())?;
            if !start_kept {
                return Ok(BlockPosition::new(end.block, 0));
            }
        }
    } else if tx.doc.plain(end.block).is_some() {
        tx.replace_plain(end.block, 0..end.offset, "")?;
    } else if end.offset == 1 {
        tx.remove_block(end.block)?;
    }
    if start_kept {
        Ok(start)
    } else {
        Ok(tx.doc.first_caret())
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
        let before = inline.mark_before(pos.offset);
        let after = inline.mark_after(pos.offset);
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

    fn resolved(&self) -> Result<ResolvedSelection, CommandError> {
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

    /// Replace a `BlockSelection::Blocks` by one empty paragraph holding
    /// the caret (like Select All + typing).
    fn replace_blocks_with_paragraph(&mut self, origin: EditOrigin) -> Result<bool, CommandError> {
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

    fn apply_multiline_math_rule(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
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
        let first = siblings[..index]
            .iter()
            .rposition(|id| !is_prose(*id))
            .map_or(0, |ix| ix + 1);
        let last = (index + 1..siblings.len())
            .find(|ix| !is_prose(siblings[*ix]))
            .unwrap_or(siblings.len());
        if last - first == 1 {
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
    fn inline_from_markdown(&self, line: &str) -> InlineText {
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
    pub fn delete(&mut self, forward: bool) -> Result<(), CommandError> {
        self.delete_as(forward, false)
    }

    /// [`Self::delete`]; `word` records it as a word delete (D21), which
    /// coalesces only with other word deletes.
    pub(crate) fn delete_as(&mut self, forward: bool, word: bool) -> Result<(), CommandError> {
        if self.selected_cells().is_some() {
            return self
                .clear_cells(EditOrigin::Command("clear_cells"))
                .map(|_| ());
        }
        if self.is_block_selection() {
            return self.delete_blocks().map(|_| ());
        }
        let range = self.resolved()?;
        if !range.is_collapsed()
            && crosses_footnote_boundary(&self.doc, range.start.block, range.end.block)
        {
            return Ok(());
        }
        if !forward && range.is_collapsed() && range.start.offset == 0
            && let Some((fold, 0)) = self.doc.index_in_parent(range.start.block)
            && matches!(self.doc.kind(fold), Some(BlockKindData::Fold { .. }))
        {
            self.set_selection(BlockSelection::Blocks { anchor: fold, head: fold })?;
            return Ok(());
        }
        // Backspace at the start of a heading: back to a paragraph, keeping
        // the text and marks, wherever the heading sits.
        if !forward
            && range.is_collapsed()
            && range.start.offset == 0
            && matches!(
                self.doc.kind(range.start.block),
                Some(BlockKindData::Heading { .. })
            )
        {
            return self.heading_to_paragraph(range.start.block, "heading_backspace");
        }
        if range.is_collapsed() && self.select_adjacent_object(range.start, forward)? {
            return Ok(());
        }
        // Backspace at the start of a quote's first paragraph, a list item's
        // first paragraph, or a list item's trailing empty paragraph: strip the
        // marker / lift it out (one undo step) instead of merging.
        if !forward
            && range.is_collapsed()
            && range.start.offset == 0
            && (self.lift_first_in_quote(range.start)?
                || self.lift_first_in_list_item(range.start)?
                || self.lift_item_trailing(range.start, false)?
                || self.backspace_empty_first_fold_body(range.start)?
                || self.backspace_in_column(range.start)?)
        {
            return Ok(());
        }
        // Backspace at the start (Delete at the end) of a non-empty code
        // block: never merge text into or out of code; step the caret to the
        // neighbouring leaf instead.
        if range.is_collapsed()
            && let Some(code) = self.doc.plain(range.start.block)
            && !code.is_empty()
            && ((!forward && range.start.offset == 0)
                || (forward && range.start.offset == code.len()))
        {
            let leaves = self.doc.walk_leaves();
            let ix = leaves.iter().position(|id| *id == range.start.block);
            let target = ix.and_then(|ix| {
                if forward {
                    leaves.get(ix + 1).map(|id| (*id, 0))
                } else {
                    ix.checked_sub(1)
                        .and_then(|i| leaves.get(i))
                        .map(|id| (*id, self.doc.leaf_len(*id).unwrap_or(0)))
                }
            });
            if let Some((block, offset)) = target {
                self.set_selection(BlockSelection::caret(BlockPosition::new(block, offset)))?;
            }
            return Ok(());
        }
        let origin = match (forward, word) {
            (true, true) => EditOrigin::WordDelete,
            (false, true) => EditOrigin::WordBackspace,
            (true, false) => EditOrigin::DeleteForward,
            (false, false) => EditOrigin::Backspace,
        };
        self.transact(origin, |tx| {
            if !range.is_collapsed() {
                let pos = delete_range(tx, range)?;
                drop_empty_heading(tx, pos.block)?;
                return Ok(caret(pos));
            }
            let pos = range.start;
            let doc = &*tx.doc;
            if let Some(code) = doc.plain(pos.block) {
                let prev = code[..pos.offset].chars().next_back().map(char::len_utf8);
                let next = code[pos.offset..].chars().next().map(char::len_utf8);
                match (forward, prev, next) {
                    (false, Some(n), _) => {
                        tx.replace_plain(pos.block, pos.offset - n..pos.offset, "")?;
                        return Ok(caret(BlockPosition::new(pos.block, pos.offset - n)));
                    }
                    (true, _, Some(n)) => {
                        tx.replace_plain(pos.block, pos.offset..pos.offset + n, "")?;
                        return Ok(caret(pos));
                    }
                    // Backspace at the start of an empty code block: back to
                    // a paragraph.
                    (false, None, None) => {
                        let (parent, index) = doc
                            .index_in_parent(pos.block)
                            .ok_or(PositionError::UnknownBlock(pos.block))?;
                        tx.remove_block(pos.block)?;
                        let paragraph = DetachedBlock::paragraph(InlineText::new());
                        let id = paragraph.id;
                        tx.insert(parent, index, vec![paragraph])?;
                        return Ok(caret(BlockPosition::new(id, 0)));
                    }
                    _ => return Ok(None),
                }
            }
            let Some(inline) = doc.inline(pos.block) else {
                // Caret on an atom block: remove it cleanly and keep the caret on an
                // immediate neighbour so deleting a formula never jumps to the top.
                let leaves = doc.walk_leaves();
                let ix = leaves.iter().position(|id| *id == pos.block);
                let prev_leaf = ix.and_then(|i| i.checked_sub(1).and_then(|p| leaves.get(p).copied()));
                let next_leaf = ix.and_then(|i| leaves.get(i + 1).copied());
                tx.remove_block(pos.block)?;
                tx.normalize()?;
                let target = if forward {
                    next_leaf
                        .filter(|id| tx.doc.get(*id).is_some())
                        .map(|id| BlockPosition::new(id, 0))
                        .or_else(|| {
                            prev_leaf
                                .filter(|id| tx.doc.get(*id).is_some())
                                .map(|id| BlockPosition::new(id, tx.doc.leaf_len(id).unwrap_or(0)))
                        })
                } else {
                    prev_leaf
                        .filter(|id| tx.doc.get(*id).is_some())
                        .map(|id| BlockPosition::new(id, tx.doc.leaf_len(id).unwrap_or(0)))
                        .or_else(|| {
                            next_leaf
                                .filter(|id| tx.doc.get(*id).is_some())
                                .map(|id| BlockPosition::new(id, 0))
                        })
                }
                .unwrap_or_else(|| tx.doc.first_leaf_in(tx.doc.root));
                return Ok(caret(target));
            };
            if !forward && pos.offset > 0 {
                let prev = inline.prev_grapheme(pos.offset).unwrap_or(0);
                tx.replace_text(pos.block, prev..pos.offset, InlineText::new())?;
                drop_empty_heading(tx, pos.block)?;
                return Ok(caret(BlockPosition::new(pos.block, prev)));
            }
            if forward && pos.offset < inline.len() {
                let next = inline.next_grapheme(pos.offset).unwrap_or(inline.len());
                tx.replace_text(pos.block, pos.offset..next, InlineText::new())?;
                drop_empty_heading(tx, pos.block)?;
                return Ok(caret(pos));
            }
            if doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell) {
                return Ok(None);
            }
            // At a block edge: join with the neighbouring leaf.
            let leaves = doc.walk_leaves();
            let Some(ix) = leaves.iter().position(|id| *id == pos.block) else {
                return Ok(None);
            };
            let (first, second) = if forward {
                match leaves.get(ix + 1) {
                    Some(next) => (pos.block, *next),
                    None => return Ok(None),
                }
            } else {
                match ix.checked_sub(1).and_then(|i| leaves.get(i)) {
                    Some(prev) => (*prev, pos.block),
                    None => return Ok(None),
                }
            };
            if crosses_footnote_boundary(doc, first, second) {
                return Ok(None);
            }
            if doc.kind(first).is_some_and(BlockKindData::is_table_cell)
                || doc.kind(second).is_some_and(BlockKindData::is_table_cell)
            {
                return Ok(None);
            }
            if [first, second].iter().any(|id| {
                doc.index_in_parent(*id).is_some_and(|(parent, index)| {
                    index == 0 && matches!(doc.kind(parent), Some(BlockKindData::Fold { .. }))
                })
            }) {
                return Ok(None);
            }
            match (doc.inline(first), doc.inline(second)) {
                (Some(a), Some(b)) => {
                    let at = a.len();
                    let moved = b.clone();
                    tx.remove_block(second)?;
                    tx.replace_text(first, at..at, moved)?;
                    Ok(caret(BlockPosition::new(first, at)))
                }
                // A code block next door: step into it, never delete it.
                (None, Some(_)) if doc.plain(first).is_some() => {
                    let len = doc.leaf_len(first).unwrap_or(0);
                    Ok(caret(BlockPosition::new(first, len)))
                }
                (Some(_), None) if doc.plain(second).is_some() => {
                    Ok(caret(BlockPosition::new(second, 0)))
                }
                // Never delete a display formula / custom block from an adjacent line's
                // edge: step onto the custom block instead so deletion stays explicit.
                (None, Some(_)) if matches!(doc.kind(first), Some(BlockKindData::Custom)) => {
                    let len = doc.leaf_len(first).unwrap_or(0);
                    Ok(caret(BlockPosition::new(first, len)))
                }
                (Some(_), None) if matches!(doc.kind(second), Some(BlockKindData::Custom)) => {
                    Ok(caret(BlockPosition::new(second, 0)))
                }
                // The neighbour is another atom (e.g. horizontal rule): remove it.
                _ => {
                    let other = if forward { second } else { first };
                    tx.remove_block(other)?;
                    Ok(caret(pos))
                }
            }
        })?;
        Ok(())
    }

    /// Enter: split the text block (in a list, a new item; in an empty item, exit or outdent).
    pub fn split_block(&mut self) -> Result<(), CommandError> {
        let range = self.resolved()?;
        if range.is_collapsed() && matches!(self.doc.get(range.start.block).map(|entry| &entry.content), Some(BlockContent::Atom(_))) {
            // Atomic blocks have two caret sides; Enter opens a paragraph on that
            // side rather than trying to split a rule or a rendered formula as text.
            return self.transact(EditOrigin::Command("split_block"), |tx| {
                let (parent, index) = tx.doc.index_in_parent(range.start.block)
                    .ok_or(PositionError::UnknownBlock(range.start.block))?;
                let paragraph = DetachedBlock::paragraph(InlineText::new());
                let id = paragraph.id;
                tx.insert(parent, index + usize::from(range.start.offset > 0), vec![paragraph])?;
                Ok(caret(BlockPosition::new(id, 0)))
            }).map(|_| ());
        }
        if range.is_collapsed()
            && let Some((quote, 0)) = self.doc.index_in_parent(range.start.block)
            && self.doc.kind(quote) == Some(&BlockKindData::Blockquote)
            && let Some(inline) = self.doc.inline(range.start.block)
            && range.start.offset == inline.len()
            && let Some(rest) = inline.text().strip_prefix("[!")
            && inline.pieces().all(|(_, mark, atom)| !mark.code && atom.is_none())
            && let Some(end) = rest.find(']')
            && end > 0
            && let Some(sign) = rest.as_bytes().get(end + 1)
            && (*sign == b'+' || *sign == b'-')
            && rest[end + 2..].chars().next().is_none_or(|ch| ch == ' ' || ch == '\t')
        {
            let name = SharedString::from(rest[..end].to_ascii_lowercase());
            let initially_open = *sign == b'+';
            let start = 2 + end + 2;
            let title_start = start + inline.text()[start..].len() - inline.text()[start..].trim_start_matches([' ', '\t']).len();
            let title_len = inline.len().saturating_sub(title_start);
            let block = range.start.block;
            self.transact(EditOrigin::InputRule("fold"), |tx| {
                tx.replace_text(block, 0..title_start, InlineText::new())?;
                tx.set_kind(quote, BlockKindData::Fold { syntax: FoldSyntax::Alert { name }, initially_open })?;
                let body = DetachedBlock::paragraph(InlineText::new());
                let body_id = body.id;
                tx.insert(quote, 1, vec![body])?;
                let target = if initially_open {
                    BlockPosition::new(body_id, 0)
                } else {
                    BlockPosition::new(block, title_len)
                };
                Ok(caret(target))
            })?;
            return Ok(());
        }
        if range.is_collapsed()
            && let Some((quote, 0)) = self.doc.index_in_parent(range.start.block)
            && self.doc.kind(quote) == Some(&BlockKindData::Blockquote)
            && self.doc.parent(quote) == Some(self.doc.root)
            && let Some(inline) = self.doc.inline(range.start.block)
            && range.start.offset == inline.len()
            && let Some(name) = inline.text().strip_prefix("[!").and_then(|s| s.strip_suffix(']'))
            && self.callout_names.iter().any(|kind| name.eq_ignore_ascii_case(kind.as_str()))
        {
            let name = name.to_ascii_lowercase().into();
            let len = inline.len();
            let block = range.start.block;
            self.transact(EditOrigin::InputRule("alert"), |tx| {
                tx.replace_text(block, 0..len, InlineText::new())?;
                tx.set_kind(quote, BlockKindData::Alert { name })?;
                Ok(caret(BlockPosition::new(block, 0)))
            })?;
            return Ok(());
        }
        // Enter in an empty heading: a paragraph, not another heading.
        if range.is_collapsed()
            && matches!(
                self.doc.kind(range.start.block),
                Some(BlockKindData::Heading { .. })
            )
            && self.doc.leaf_len(range.start.block) == Some(0)
        {
            return self.heading_to_paragraph(range.start.block, "heading_enter");
        }
        if range.is_collapsed()
            && self.empty_paragraph_at(range.start)
            && let Some((fold, index)) = self.doc.index_in_parent(range.start.block)
            && index > 0 && index + 1 == self.doc.children(fold).len()
            && matches!(self.doc.kind(fold), Some(BlockKindData::Fold { .. }))
            && let Some((outer, fold_index)) = self.doc.index_in_parent(fold)
        {
            let leaf = range.start.block;
            self.transact(EditOrigin::Command("exit_fold"), |tx| {
                let paragraph = tx.remove_block(leaf)?;
                tx.insert(outer, fold_index + 1, vec![paragraph])?;
                Ok(caret(BlockPosition::new(leaf, 0)))
            })?;
            return Ok(());
        }
        if range.is_collapsed()
            && self.empty_paragraph_at(range.start)
            && let Some((column, _)) = self.doc.index_in_parent(range.start.block)
            && matches!(self.doc.kind(column), Some(BlockKindData::Column { .. }))
            && let Some((columns, _)) = self.doc.index_in_parent(column)
            && matches!(self.doc.kind(columns), Some(BlockKindData::Columns))
            && let Some((root, columns_index)) = self.doc.index_in_parent(columns)
        {
            let leaf = range.start.block;
            self.transact(EditOrigin::Command("exit_column"), |tx| {
                let paragraph = tx.remove_block(leaf)?;
                tx.insert(root, columns_index + 1, vec![paragraph])?;
                Ok(caret(BlockPosition::new(leaf, 0)))
            })?;
            return Ok(());
        }
        if range.is_collapsed() && self.exit_empty_item(range.start)? {
            return Ok(());
        }
        if range.is_collapsed() && self.lift_empty_trailing(range.start)? {
            return Ok(());
        }
        if self.doc.plain(range.start.block).is_some() {
            return self.code_enter(range).map(|_| ());
        }
        self.transact(EditOrigin::Command("split_block"), |tx| {
            let pos = if range.is_collapsed() {
                range.start
            } else {
                delete_range(tx, range)?
            };
            Ok(caret(split_at(tx, pos)?))
        })?;
        Ok(())
    }
    pub(crate) fn insert_after_fold(&mut self, fold: BlockId) -> Result<(), CommandError> {
        self.transact(EditOrigin::Command("exit_fold"), |tx| {
            Ok(caret(exit_below(tx, fold)?))
        }).map(|_| ())
    }


    /// A heading becomes a paragraph in one transaction; text, marks and
    /// the caret stay.
    fn heading_to_paragraph(
        &mut self,
        block: BlockId,
        name: &'static str,
    ) -> Result<(), CommandError> {
        self.transact(EditOrigin::Command(name), |tx| {
            tx.set_kind(block, BlockKindData::Paragraph)?;
            Ok(None)
        })
        .map(|_| ())
    }

    /// Enter in a code block inserts a newline; Enter on a trailing empty
    /// line (caret at the end, text ending in a newline) leaves the block:
    /// the newline goes and an empty paragraph follows.
    fn code_enter(&mut self, range: ResolvedSelection) -> Result<bool, CommandError> {
        self.transact(EditOrigin::Command("code_enter"), |tx| {
            let pos = if range.is_collapsed() {
                range.start
            } else {
                delete_range(tx, range)?
            };
            let Some(code) = tx.doc.plain(pos.block) else {
                return Err(CommandError::NotEditable(pos.block));
            };
            if pos.offset == code.len() && code.ends_with('\n') {
                tx.replace_plain(pos.block, pos.offset - 1..pos.offset, "")?;
                return Ok(caret(exit_below(tx, pos.block)?));
            }
            tx.replace_plain(pos.block, pos.offset..pos.offset, "\n")?;
            Ok(caret(BlockPosition::new(pos.block, pos.offset + 1)))
        })
    }

    /// Let arrows leave a code or atomic block at either document edge.
    /// Create a real editable paragraph only when navigation reaches that edge.
    pub(crate) fn exit_block_edge(&mut self, after: bool) -> Result<bool, CommandError> {
        let Some(pos) = self.caret() else {
            return Ok(false);
        };
        if !matches!(self.doc.get(pos.block).map(|entry| &entry.content), Some(BlockContent::Plain(_) | BlockContent::Atom(_))) {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("exit_block_edge"), |tx| {
            if after {
                return Ok(caret(exit_below(tx, pos.block)?));
            }
            let (parent, index) = tx.doc.index_in_parent(pos.block)
                .ok_or(PositionError::UnknownBlock(pos.block))?;
            let paragraph = DetachedBlock::paragraph(InlineText::new());
            let id = paragraph.id;
            tx.insert(parent, index, vec![paragraph])?;
            Ok(caret(BlockPosition::new(id, 0)))
        })
    }

    /// Turn the caret's paragraph into a code block holding its text (or
    /// insert an empty code block when the caret is elsewhere).
    fn set_code_block(&mut self, lang: Option<String>) -> Result<bool, CommandError> {
        self.set_code_block_info(lang, None)
    }
    pub(crate) fn set_code_block_info(
        &mut self,
        lang: Option<String>,
        meta: Option<String>,
    ) -> Result<bool, CommandError> {
        let pos = self
            .caret()
            .ok_or(CommandError::Unsupported("block selection"))?;
        let lang = lang.filter(|l| !l.is_empty()).map(SharedString::from);
        let meta = meta.filter(|m| !m.is_empty()).map(SharedString::from);
        self.transact(EditOrigin::Command("code_block"), |tx| {
            let doc = &*tx.doc;
            let (parent, index) = doc
                .index_in_parent(pos.block)
                .ok_or(PositionError::UnknownBlock(pos.block))?;
            let (text, at) = match doc.kind(pos.block) {
                Some(BlockKindData::Paragraph | BlockKindData::Heading { .. }) => {
                    let text = doc
                        .inline(pos.block)
                        .map(|i| i.text().replace(super::inline::ATOM_CHAR, ""))
                        .unwrap_or_default();
                    tx.remove_block(pos.block)?;
                    (text, index)
                }
                Some(BlockKindData::CodeBlock { meta: old_meta, .. }) => {
                    let meta = meta.or_else(|| old_meta.clone());
                    tx.set_kind(pos.block, BlockKindData::CodeBlock { lang, meta })?;
                    return Ok(caret(pos));
                }
                _ => (String::new(), index + 1),
            };
            let offset = pos.offset.min(text.len());
            let code = DetachedBlock::leaf(
                BlockKindData::CodeBlock { lang, meta },
                BlockContent::Plain(text),
            );
            let id = code.id;
            tx.insert(parent, at, vec![code])?;
            Ok(caret(BlockPosition::new(id, offset)))
        })
    }

    /// Tab / Shift+Tab in a code block: indent or outdent the caret's line by
    /// four spaces.
    fn code_indent(&mut self, pos: BlockPosition, outdent: bool) -> Result<bool, CommandError> {
        let Some(code) = self.doc.plain(pos.block) else {
            return Ok(false);
        };
        let line_start = code[..pos.offset].rfind('\n').map_or(0, |i| i + 1);
        if !outdent {
            return self.transact(EditOrigin::Command("indent"), |tx| {
                tx.replace_plain(pos.block, pos.offset..pos.offset, "    ")?;
                Ok(caret(BlockPosition::new(pos.block, pos.offset + 4)))
            });
        }
        let spaces = code[line_start..]
            .bytes()
            .take(4)
            .take_while(|b| *b == b' ')
            .count();
        if spaces == 0 {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("outdent"), |tx| {
            tx.replace_plain(pos.block, line_start..line_start + spaces, "")?;
            let offset = pos.offset.saturating_sub(spaces).max(line_start);
            Ok(caret(BlockPosition::new(pos.block, offset)))
        })
    }

    /// Enter in an empty list item whose only child is the caret's empty
    /// paragraph: a nested item outdents one level, a top-level item becomes
    /// a paragraph after the list (splitting it when mid-list). One
    /// transaction, so one undo step. Returns `false` when it does not apply.
    /// Enter on an empty paragraph that is a trailing child of a list item
    /// or any child of a blockquote (D16): lift it out, like an empty item.
    fn lift_empty_trailing(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        if self.lift_item_trailing(pos, true)? {
            return Ok(true);
        }
        self.exit_quote(pos)
    }

    fn empty_paragraph_at(&self, pos: BlockPosition) -> bool {
        self.doc.kind(pos.block) == Some(&BlockKindData::Paragraph)
            && self.doc.inline(pos.block).is_some_and(|i| i.is_empty())
    }

    /// An (empty, when `empty`) paragraph that is the last, not the first,
    /// child of a list item becomes an empty item of its own after that
    /// item. From there Enter / Shift+Tab outdent and leave the list as
    /// for any empty item.
    fn lift_item_trailing(
        &mut self,
        pos: BlockPosition,
        empty: bool,
    ) -> Result<bool, CommandError> {
        let doc = &self.doc;
        if doc.kind(pos.block) != Some(&BlockKindData::Paragraph)
            || (empty && !self.empty_paragraph_at(pos))
        {
            return Ok(false);
        }
        let Some((item, index)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if index == 0
            || !doc.kind(item).is_some_and(is_list_item)
            || index + 1 != doc.children(item).len()
            || !self.empty_paragraph_at(pos)
        {
            return Ok(false);
        }
        let Some((list, item_index)) = doc.index_in_parent(item) else {
            return Ok(false);
        };
        let checked = match doc.kind(item) {
            Some(BlockKindData::ListItem { checked, .. }) => checked.map(|_| false),
            _ => None,
        };
        let leaf = pos.block;
        self.transact(EditOrigin::Command("lift_paragraph"), |tx| {
            let para = tx.remove_block(leaf)?;
            // The item was loose only because of the trailing paragraph.
            if tx.doc.children(item).len() == 1
                && let Some(BlockKindData::ListItem { checked, .. }) = tx.doc.kind(item).cloned()
            {
                tx.set_kind(
                    item,
                    BlockKindData::ListItem {
                        checked,
                        spread: false,
                    },
                )?;
            }
            let new_item = DetachedBlock::container(
                BlockKindData::ListItem {
                    checked,
                    spread: false,
                },
                vec![para],
            );
            tx.insert(list, item_index + 1, vec![new_item])?;
            Ok(caret(BlockPosition::new(leaf, 0)))
        })?;
        Ok(true)
    }

    /// Enter on an empty paragraph in a blockquote: the last child moves
    /// after the quote; one in the middle splits the quote around it.
    fn exit_quote(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        if !self.empty_paragraph_at(pos) {
            return Ok(false);
        }
        let doc = &self.doc;
        let Some((quote, index)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !matches!(doc.kind(quote), Some(BlockKindData::Blockquote | BlockKindData::Alert { .. })) {
            return Ok(false);
        }
        let Some((outer, quote_index)) = doc.index_in_parent(quote) else {
            return Ok(false);
        };
        let count = doc.children(quote).len();
        let quote_kind = doc.kind(quote).unwrap().clone();
        let leaf = pos.block;
        self.transact(EditOrigin::Command("exit_quote"), |tx| {
            let rest = tx.remove(quote, index + 1..count)?;
            let para = tx.remove_block(leaf)?;
            let mut at = quote_index + 1;
            if index == 0 {
                tx.remove(outer, quote_index..quote_index + 1)?;
                at = quote_index;
            }
            tx.insert(outer, at, vec![para])?;
            if !rest.is_empty() {
                let tail = DetachedBlock::container(quote_kind, rest);
                tx.insert(outer, at + 1, vec![tail])?;
            }
            Ok(caret(BlockPosition::new(leaf, 0)))
        })?;
        Ok(true)
    }

    /// Backspace at the start of a blockquote's first paragraph: move it
    /// out before the quote (the quote goes when it empties).
    fn lift_first_in_quote(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        let doc = &self.doc;
        if doc.kind(pos.block) != Some(&BlockKindData::Paragraph) {
            return Ok(false);
        }
        let Some((quote, 0)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !matches!(doc.kind(quote), Some(BlockKindData::Blockquote | BlockKindData::Alert { .. })) {
            return Ok(false);
        }
        let Some((outer, quote_index)) = doc.index_in_parent(quote) else {
            return Ok(false);
        };
        let only = doc.children(quote).len() == 1;
        let leaf = pos.block;
        self.transact(EditOrigin::Command("lift_quote"), |tx| {
            let para = tx.remove_block(leaf)?;
            if only {
                tx.remove(outer, quote_index..quote_index + 1)?;
            }
            tx.insert(outer, quote_index, vec![para])?;
            Ok(caret(BlockPosition::new(leaf, 0)))
        })?;
        Ok(true)
    }

    /// Backspace at the start of a list item's first paragraph: outdent a
    /// nested item, or unwrap a top-level item into a plain paragraph while
    /// keeping its text and any following children/sublists intact.
    fn lift_first_in_list_item(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        let doc = &self.doc;
        if doc.kind(pos.block) != Some(&BlockKindData::Paragraph) {
            return Ok(false);
        }
        let Some((item, 0)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !doc.kind(item).is_some_and(is_list_item) {
            return Ok(false);
        }
        let leaf = pos.block;
        self.transact(EditOrigin::Command("lift_list_item"), |tx| {
            lift_list_item_one_level_in_tx(tx, item)?;
            Ok(caret(BlockPosition::new(leaf, 0)))
        })
    }

    fn backspace_empty_first_fold_body(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        if !self.empty_paragraph_at(pos) {
            return Ok(false);
        }
        let Some((fold, 1)) = self.doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !matches!(self.doc.kind(fold), Some(BlockKindData::Fold { .. })) {
            return Ok(false);
        }
        let Some(title) = self.doc.children(fold).first().copied() else {
            return Ok(false);
        };
        let title_len = self.doc.leaf_len(title).unwrap_or(0);
        let leaf = pos.block;
        self.transact(EditOrigin::Command("fold_backspace"), |tx| {
            tx.remove_block(leaf)?;
            Ok(caret(BlockPosition::new(title, title_len)))
        })?;
        Ok(true)
    }

    fn backspace_in_column(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        let Some((col, 0)) = self.doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !matches!(self.doc.kind(col), Some(BlockKindData::Column { .. })) {
            return Ok(false);
        }
        let col_children = self.doc.children(col);
        if col_children.len() == 1 && self.empty_paragraph_at(pos) {
            // Backspace on the sole empty paragraph in a column removes that column
            // (and normalization unwraps the row if only one column remains).
            let leaves = self.doc.walk_leaves();
            let ix = leaves.iter().position(|id| *id == pos.block);
            let fallback_caret = ix
                .and_then(|i| {
                    i.checked_sub(1)
                        .and_then(|p| leaves.get(p))
                        .map(|id| BlockPosition::new(*id, self.doc.leaf_len(*id).unwrap_or(0)))
                        .or_else(|| leaves.get(i + 1).map(|id| BlockPosition::new(*id, 0)))
                });
            self.transact(EditOrigin::Backspace, |tx| {
                tx.remove_block(col)?;
                tx.normalize()?;
                let next = fallback_caret
                    .filter(|p| tx.doc.get(p.block).is_some())
                    .unwrap_or_else(|| tx.doc.first_caret());
                Ok(caret(next))
            })?;
            return Ok(true);
        }
        if col_children.len() > 1 && self.empty_paragraph_at(pos) {
            let next_block = col_children[1];
            let next_caret = self.doc.first_leaf_in(next_block);
            let leaf = pos.block;
            self.transact(EditOrigin::Backspace, |tx| {
                tx.remove_block(leaf)?;
                Ok(caret(next_caret))
            })?;
            return Ok(true);
        }
        // Non-empty first block of a column: do not merge text backwards across columns.
        Ok(true)
    }

    /// Check or uncheck the task item whose first leaf is `leaf`, keeping
    /// the selection. One undo step.
    pub(crate) fn set_item_checked(
        &mut self,
        leaf: BlockId,
        on: bool,
    ) -> Result<bool, CommandError> {
        let Some((item, _)) = self.doc.index_in_parent(leaf) else {
            return Ok(false);
        };
        let Some(BlockKindData::ListItem { spread, .. }) = self.doc.kind(item).cloned() else {
            return Ok(false);
        };
        self.transact(EditOrigin::Command("set_task_checked"), |tx| {
            tx.set_kind(
                item,
                BlockKindData::ListItem {
                    checked: Some(on),
                    spread,
                },
            )?;
            Ok(None)
        })
    }

    fn exit_empty_item(&mut self, pos: BlockPosition) -> Result<bool, CommandError> {
        let doc = &self.doc;
        if doc.kind(pos.block) != Some(&BlockKindData::Paragraph)
            || doc
                .inline(pos.block)
                .is_none_or(|inline| !inline.is_empty())
        {
            return Ok(false);
        }
        let Some((item, 0)) = doc.index_in_parent(pos.block) else {
            return Ok(false);
        };
        if !doc.kind(item).is_some_and(is_list_item) || doc.children(item).len() != 1 {
            return Ok(false);
        }
        let Some((list, index)) = doc.index_in_parent(item) else {
            return Ok(false);
        };
        let Some(BlockKindData::List { ordered, .. }) = doc.kind(list).cloned() else {
            return Ok(false);
        };
        let Some((outer, list_index)) = doc.index_in_parent(list) else {
            return Ok(false);
        };
        if doc.kind(outer).is_some_and(is_list_item) {
            self.outdent()?;
            return Ok(true);
        }
        let leaf = pos.block;
        self.transact(EditOrigin::Command("exit_list"), |tx| {
            let count = tx.doc.children(list).len();
            let mut removed = tx.remove(list, index..count)?;
            let rest: Vec<_> = removed.drain(1..).collect();
            let item = removed.pop().ok_or(StepError::OutOfRange)?;
            let DetachedContent::Children(content) = item.content else {
                return Err(StepError::KindMismatch.into());
            };
            let mut at = list_index + 1;
            if index == 0 {
                tx.remove(outer, list_index..list_index + 1)?;
                at = list_index;
            }
            let inserted = content.len();
            tx.insert(outer, at, content)?;
            if !rest.is_empty() {
                let tail = DetachedBlock::container(
                    BlockKindData::List {
                        ordered,
                        start: None,
                    },
                    rest,
                );
                tx.insert(outer, at + inserted, vec![tail])?;
            }
            Ok(caret(BlockPosition::new(leaf, 0)))
        })?;
        Ok(true)
    }

    /// Paste Markdown as blocks, as one undo step. Text without a line
    /// break, or that parses to a single paragraph, is left to plain
    /// insertion (`insert_text`). Otherwise the text is parsed: a
    /// leading paragraph merges into the text before the caret, a trailing
    /// one into the text after it, and the blocks between are inserted
    /// between the two halves. Returns whether it applied (`false` for
    /// single-line text or when the caret is not in an editable text block;
    /// the caller then inserts plain text).
    pub fn paste_blocks(&mut self, text: &str) -> Result<bool, CommandError> {
        self.paste_block_markdown(text, false)
    }

    /// Paste the editor's own block copy: always parsed as blocks, even a
    /// single line (`# Title`).
    pub(crate) fn paste_blocks_markdown(&mut self, text: &str) -> Result<bool, CommandError> {
        self.paste_block_markdown(text, true)
    }

    fn paste_block_markdown(&mut self, text: &str, own: bool) -> Result<bool, CommandError> {
        // Single-line text is normally plain. Let the importer recognize
        // inline atoms and raw HTML blocks such as tables on one line.
        if !own
            && !text.trim_end_matches('\n').contains('\n')
            && !text.contains("![")
            && !text.contains('`')
            && !text.contains('$')
            && !text.contains("\\(")
            && !text.contains("\\[")
            && !text.to_ascii_lowercase().contains("<details")
            && !super::html_table::starts_with_html_block(text)
        {
            return Ok(false);
        }
        let normalized = super::math::normalize_math(text);
        let Ok(blocks) = super::import::import_markdown_blocks(&normalized, self.doc.extensions.clone()) else {
            return Ok(false);
        };
        // Nothing structural (one paragraph, soft line breaks only): plain
        // text, where each line becomes a block as typed.
        let has_atoms = |block: &DetachedBlock| {
            matches!(
                &block.content,
                DetachedContent::Leaf(BlockContent::Inline(inline))
                    if inline.text().contains(super::inline::ATOM_CHAR)
                        || inline.pieces().any(|(_, mark, _)| mark.code)
            )
        };
        if blocks.is_empty()
            || (blocks.len() == 1
                && blocks[0].kind == BlockKindData::Paragraph
                && !has_atoms(&blocks[0]))
        {
            return Ok(false);
        }
        let ends_with_custom_block = matches!(
            blocks.last().map(|block| &block.content),
            Some(DetachedContent::Leaf(BlockContent::Atom(super::document::AtomData::Custom(_))))
        );
        if self.is_block_selection() {
            if let Some((parent, range)) = self.selected_blocks() {
                self.transact(EditOrigin::Paste, |tx| {
                    let start = range.start;
                    let last = blocks.last().expect("parsed paste has blocks").id;
                    tx.remove(parent, range)?;
                    tx.insert(parent, start, blocks)?;
                    if ends_with_custom_block {
                        let (_, index) = tx.doc.index_in_parent(last).expect("inserted block has parent");
                        let next = tx.doc.children(parent).get(index + 1).copied();
                        if let Some(next) = next.filter(|id| tx.doc.inline(*id).is_some()) {
                            return Ok(caret(BlockPosition::new(next, 0)));
                        }
                        // A formula is atomic; give the caret an editable place even
                        // when the following block is another formula or the document ends.
                        let paragraph = DetachedBlock::paragraph(InlineText::new());
                        let id = paragraph.id;
                        tx.insert(parent, index + 1, vec![paragraph])?;
                        return Ok(caret(BlockPosition::new(id, 0)));
                    }
                    Ok(caret(tx.doc.last_leaf_in(last)))
                })?;
                return Ok(true);
            }
            if let Some(targets) = self.selected_block_targets()
                && !targets.is_empty()
            {
                self.transact(EditOrigin::Paste, |tx| {
                    let first_root_ix = targets
                        .first()
                        .and_then(|id| tx.doc.path(*id).get(1).copied())
                        .and_then(|top| tx.doc.index_in_parent(top).map(|(_, ix)| ix))
                        .unwrap_or(0);
                    let last = blocks.last().expect("parsed paste has blocks").id;
                    remove_block_targets_in_tx(tx, &targets)?;
                    tx.normalize()?;
                    let root = tx.doc.root;
                    let insert_at = first_root_ix.min(tx.doc.children(root).len());
                    tx.insert(root, insert_at, blocks)?;
                    if ends_with_custom_block {
                        let (_, index) = tx.doc.index_in_parent(last).expect("inserted block has parent");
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
                return Ok(true);
            }
        }
        let range = self.resolved()?;
        let editable = |doc: &EditorDocument, pos: BlockPosition| {
            doc.inline(pos.block).is_some()
                && !doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell)
        };
        if !editable(&self.doc, range.start) || !editable(&self.doc, range.end) {
            return Ok(false);
        }
        let paragraph_inline = |block: &DetachedBlock| match (&block.kind, &block.content) {
            (BlockKindData::Paragraph, DetachedContent::Leaf(BlockContent::Inline(inline))) => {
                Some(inline.clone())
            }
            _ => None,
        };
        self.transact(EditOrigin::Paste, |tx| {
            let pos = if range.is_collapsed() {
                range.start
            } else {
                delete_range(tx, range)?
            };
            let mut blocks = blocks;
            let head = blocks.first().and_then(paragraph_inline);
            if head.is_some() {
                blocks.remove(0);
            }
            let tail = if blocks.is_empty() {
                None
            } else {
                blocks.last().and_then(paragraph_inline)
            };
            if tail.is_some() {
                blocks.pop();
            }
            // Only one paragraph: plain inline insertion with its marks.
            if blocks.is_empty() && tail.is_none() {
                let inline = head.unwrap_or_default();
                let len = inline.len();
                tx.replace_text(pos.block, pos.offset..pos.offset, inline)?;
                return Ok(caret(BlockPosition::new(pos.block, pos.offset + len)));
            }
            let at_doc_end = pos == tx.doc.last_caret();
            let left = pos.block;
            let right = split_at(tx, pos)?.block;
            let merged_head = head.is_some();
            if let Some(head) = head {
                let at = tx.doc.leaf_len(left).unwrap_or(0);
                tx.replace_text(left, at..at, head)?;
            }
            let mut caret_at = BlockPosition::new(right, 0);
            if let Some(tail) = tail.clone() {
                caret_at.offset = tail.len();
                tx.replace_text(right, 0..0, tail)?;
            }
            let (parent, index) = tx
                .doc
                .index_in_parent(left)
                .ok_or(PositionError::UnknownBlock(left))?;
            let last = blocks.last().map(|b| b.id);
            tx.insert(parent, index + 1, blocks)?;
            // Halves that stayed empty go away unless needed for typing on.
            if !merged_head && tx.doc.leaf_len(left) == Some(0) {
                tx.remove_block(left)?;
            }
            // An atomic custom block needs the empty right paragraph for further typing.
            if tail.is_none()
                && !ends_with_custom_block
                && tx.doc.leaf_len(right) == Some(0)
                && let Some(last) = last
            {
                if at_doc_end && tx.doc.kind(last).is_some_and(BlockKindData::is_container) {
                    let root = tx.doc.root;
                    if parent != root {
                        tx.move_block(right, root, tx.doc.children(root).len())?;
                    }
                } else {
                    tx.remove_block(right)?;
                    caret_at = tx.doc.last_leaf_in(last);
                }
            }
            Ok(caret(caret_at))
        })?;
        Ok(true)
    }

    /// Whether the current selection is a `BlockSelection::Blocks` (same-parent or cross-parent).
    pub(crate) fn is_block_selection(&self) -> bool {
        matches!(self.selection, BlockSelection::Blocks { .. })
    }

    /// A same-parent `BlockSelection::Blocks` as its parent and child index range.
    pub(crate) fn selected_blocks(&self) -> Option<(BlockId, std::ops::Range<usize>)> {
        let BlockSelection::Blocks { anchor, head } = &self.selection else {
            return None;
        };
        let (parent_a, a) = self.doc.index_in_parent(*anchor)?;
        let (parent_b, b) = self.doc.index_in_parent(*head)?;
        if parent_a != parent_b {
            return None;
        }
        Some((parent_a, a.min(b)..a.max(b) + 1))
    }

    /// Every actionable block covered by a `BlockSelection::Blocks` (supports both
    /// same-parent sibling ranges and cross-parent ranges mixing top-level blocks and `ListItem`s).
    pub fn selected_block_targets(&self) -> Option<Vec<BlockId>> {
        if let Some((parent, range)) = self.selected_blocks() {
            return Some(self.doc.children(parent)[range].to_vec());
        }
        let BlockSelection::Blocks { anchor, head } = &self.selection else {
            return None;
        };
        let units = walk_actionable_targets(&self.doc);
        let locate = |id: BlockId, pick_last: bool| -> Option<usize> {
            if let Some(ix) = units.iter().position(|&u| u == id) {
                return Some(ix);
            }
            let leaf = if pick_last {
                self.doc.last_leaf_in(id).block
            } else {
                self.doc.first_leaf_in(id).block
            };
            let mapped = actionable_block_for_leaf_in_doc(&self.doc, leaf)?;
            units.iter().position(|&u| u == mapped)
        };
        let a_first = locate(*anchor, false)?;
        let a_last = locate(*anchor, true).unwrap_or(a_first);
        let b_first = locate(*head, false)?;
        let b_last = locate(*head, true).unwrap_or(b_first);
        let lo = a_first.min(b_first);
        let hi = a_last.max(b_last);
        Some(units[lo..=hi].to_vec())
    }

    /// Remove the selected blocks; the caret goes to the block that took
    /// their place (an empty paragraph when nothing is left).
    fn delete_blocks(&mut self) -> Result<bool, CommandError> {
        if let Some((parent, range)) = self.selected_blocks() {
            if self.doc.kind(parent) == Some(&BlockKindData::FootnoteSection) {
                let selected = self.doc.children(parent)[range].to_vec();
                let leaves = self.doc.walk_leaves();
                let removed = |leaf: &BlockId| self.doc.path(*leaf).iter().any(|id| selected.contains(id));
                let first_removed = leaves.iter().position(removed);
                let last_removed = leaves.iter().rposition(removed);
                let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
                let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));
                return self.transact(EditOrigin::Command("delete_blocks"), |tx| {
                    remove_footnote_items_in_tx(tx, &selected)?;
                    tx.normalize()?;
                    let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                        BlockPosition::new(leaf, 0)
                    } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                        BlockPosition::new(leaf, tx.doc.leaf_len(leaf).unwrap_or(0))
                    } else {
                        tx.doc.first_body_caret()
                    };
                    Ok(caret(pos))
                });
            }
            if self.doc.children(parent)[range.clone()]
                .iter()
                .any(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
            {
                return Ok(false);
            }
            return self.transact(EditOrigin::Command("delete_blocks"), |tx| {
                let start = range.start;
                let leaves = tx.doc.walk_leaves();
                let removed_ids = tx.doc.children(parent)[range.clone()].to_vec();
                let first_removed = leaves.iter().position(|leaf| {
                    let path = tx.doc.path(*leaf);
                    removed_ids.iter().any(|id| *id == *leaf || path.contains(id))
                });
                let last_removed = leaves.iter().rposition(|leaf| {
                    let path = tx.doc.path(*leaf);
                    removed_ids.iter().any(|id| *id == *leaf || path.contains(id))
                });
                let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
                let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));

                tx.remove(parent, range)?;
                if parent == tx.doc.root {
                    let children = tx.doc.children(parent).to_vec();
                    let pos = if let Some(next) = children.get(start) {
                        tx.doc.first_leaf_in(*next)
                    } else if let Some(prev) = start.checked_sub(1).and_then(|i| children.get(i)) {
                        tx.doc.last_leaf_in(*prev)
                    } else {
                        let paragraph = DetachedBlock::paragraph(InlineText::new());
                        let id = paragraph.id;
                        tx.insert(parent, start, vec![paragraph])?;
                        BlockPosition::new(id, 0)
                    };
                    return Ok(caret(pos));
                }
                tx.normalize()?;
                let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                    BlockPosition::new(leaf, 0)
                } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                    let len = tx.doc.leaf_len(leaf).unwrap_or(0);
                    BlockPosition::new(leaf, len)
                } else {
                    tx.doc.first_leaf_in(tx.doc.root)
                };
                Ok(caret(pos))
            });
        }
        let Some(targets) = self.selected_block_targets() else {
            return Ok(false);
        };
        if targets.is_empty() {
            return Ok(false);
        }
        if targets
            .iter()
            .any(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
        {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("delete_blocks"), |tx| {
            let leaves = tx.doc.walk_leaves();
            let leaf_is_removed = |doc: &EditorDocument, leaf: BlockId| {
                if let Some(unit) = actionable_block_for_leaf_in_doc(doc, leaf)
                    && targets.contains(&unit)
                {
                    return true;
                }
                let path = doc.path(leaf);
                targets.iter().any(|&id| {
                    !matches!(doc.kind(id), Some(BlockKindData::ListItem { .. }))
                        && (id == leaf || path.contains(&id))
                })
            };
            let first_removed = leaves.iter().position(|&leaf| leaf_is_removed(&tx.doc, leaf));
            let last_removed = leaves.iter().rposition(|&leaf| leaf_is_removed(&tx.doc, leaf));
            let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
            let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));

            remove_block_targets_in_tx(tx, &targets)?;
            tx.normalize()?;
            let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                BlockPosition::new(leaf, 0)
            } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                let len = tx.doc.leaf_len(leaf).unwrap_or(0);
                BlockPosition::new(leaf, len)
            } else {
                tx.doc.first_leaf_in(tx.doc.root)
            };
            Ok(caret(pos))
        })
    }

    /// At a text boundary, select the adjacent table or code block as an object.
    /// A second delete removes it; navigation keys remain available for entering it.
    fn select_adjacent_object(
        &mut self,
        pos: BlockPosition,
        forward: bool,
    ) -> Result<bool, CommandError> {
        let Some(len) = self.doc.leaf_len(pos.block) else {
            return Ok(false);
        };
        if self.doc.kind(pos.block).is_some_and(BlockKindData::is_table_cell)
            || (forward && pos.offset < len)
            || (!forward && pos.offset > 0)
        {
            return Ok(false);
        }
        let leaves = self.doc.walk_leaves();
        let Some(ix) = leaves.iter().position(|id| *id == pos.block) else {
            return Ok(false);
        };
        let neighbour = if forward {
            leaves.get(ix + 1)
        } else {
            ix.checked_sub(1).and_then(|i| leaves.get(i))
        };
        let Some(&next) = neighbour else {
            return Ok(false);
        };
        let Some(block) = self.table_of(next).or_else(|| self.doc.plain(next).map(|_| next)) else {
            return Ok(false);
        };
        self.set_selection(BlockSelection::Blocks {
            anchor: block,
            head: block,
        })?;
        Ok(true)
    }

    /// The table containing a cell.
    pub(crate) fn table_of(&self, cell: BlockId) -> Option<BlockId> {
        super::table::table_of(&self.doc, cell)
    }

    /// Run an [`EditorCommand`]; returns whether the document or selection changed.
    pub fn run(&mut self, command: EditorCommand) -> Result<bool, CommandError> {
        match command {
            EditorCommand::SelectAll => {
                let selection = BlockSelection::Text {
                    anchor: self.doc.first_caret(),
                    head: self.doc.last_caret(),
                };
                self.set_selection(selection)?;
                Ok(true)
            }
            EditorCommand::DeleteSelection => {
                if self.selected_cells().is_some() {
                    return self.clear_cells(EditOrigin::Command("clear_cells"));
                }
                if self.is_block_selection() {
                    return self.delete_blocks();
                }
                let range = self.resolved()?;
                if range.is_collapsed() {
                    return Ok(false);
                }
                self.transact(EditOrigin::Command("delete_selection"), |tx| {
                    Ok(caret(delete_range(tx, range)?))
                })
            }
            EditorCommand::ToggleMark(kind) => {
                if kind == MarkKind::Link {
                    return Err(CommandError::Unsupported("toggle link: use ApplyMark"));
                }
                let change = if self.mark_state(kind) == MarkState::On {
                    MarkChange::new().clear(kind)
                } else {
                    MarkChange::new().set(kind)
                };
                self.apply_mark(change)
            }
            EditorCommand::ApplyMark(change) => self.apply_mark(change),
            EditorCommand::SetBlockKind(kind) => self.set_block_kind(kind),
            EditorCommand::TurnInto(target) => self.turn_into(target),
            EditorCommand::ToggleList { ordered } => self.toggle_list(ordered),
            EditorCommand::ToggleTask => {
                // On a paragraph the Task button makes it a task item (a
                // bullet list item with an empty checkbox), like Bullets.
                let in_item = {
                    let resolved = self.caret_resolved()?;
                    resolved.nearest(&self.doc, is_list_item).is_some()
                };
                if !in_item && !self.toggle_list(false)? {
                    return Ok(false);
                }
                self.toggle_task_item()
            }
            EditorCommand::SetTaskChecked(on) => self.with_item("set_task_checked", |tx, item| {
                if let Some(BlockKindData::ListItem { spread, .. }) = tx.doc.kind(item).cloned() {
                    tx.set_kind(
                        item,
                        BlockKindData::ListItem {
                            checked: Some(on),
                            spread,
                        },
                    )?;
                }
                Ok(())
            }),
            EditorCommand::Indent | EditorCommand::Outdent
                if self
                    .caret()
                    .is_some_and(|c| self.doc.plain(c.block).is_some()) =>
            {
                let pos = self.caret().unwrap_or_else(|| self.doc.first_caret());
                self.code_indent(pos, command == EditorCommand::Outdent)
            }
            EditorCommand::Indent | EditorCommand::Outdent if self.current_cell().is_some() => {
                self.tab_cell(command == EditorCommand::Outdent)
            }
            EditorCommand::InsertTable { rows, cols } => self.insert_table(rows, cols),
            EditorCommand::EditTable(edit) => self.edit_table(edit),
            EditorCommand::Indent => self.indent(),
            EditorCommand::Outdent => self.outdent(),
            EditorCommand::SetCodeBlock { lang } => self.set_code_block(lang),
            EditorCommand::ToggleBlockquote => self.toggle_blockquote(),
            EditorCommand::MoveBlocks { down } => self.move_blocks(down),
            EditorCommand::InsertBlock(BlockKind::HorizontalRule) => {
                let pos = self
                    .caret()
                    .ok_or(CommandError::Unsupported("block selection"))?;
                self.transact(EditOrigin::Command("insert_block"), |tx| {
                    let (parent, index) = tx
                        .doc
                        .index_in_parent(pos.block)
                        .ok_or(PositionError::UnknownBlock(pos.block))?;
                    let rule = DetachedBlock::leaf(
                        BlockKindData::HorizontalRule,
                        BlockContent::Atom(super::document::AtomData::None),
                    );
                    tx.insert(parent, index + 1, vec![rule])?;
                    Ok(None)
                })
            }
            EditorCommand::InsertBlock(_) => Err(CommandError::Unsupported("insert_block kind")),
        }
    }

    fn apply_mark(&mut self, change: MarkChange) -> Result<bool, CommandError> {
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

    fn apply_mark_ranges(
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

    fn set_block_kind(&mut self, kind: BlockKind) -> Result<bool, CommandError> {
        let data = match kind {
            BlockKind::Paragraph => BlockKindData::Paragraph,
            BlockKind::Heading { level } if (1..=6).contains(&level) => {
                BlockKindData::Heading { level }
            }
            _ => return Err(CommandError::Unsupported("set_block_kind target")),
        };
        if let Some(pos) = self.caret()
            && matches!(
                self.doc.kind(pos.block),
                Some(BlockKindData::CodeBlock { .. })
            )
        {
            return self.code_block_to_text(pos, data);
        }
        let range = self.resolved()?;
        let blocks: Vec<BlockId> = self
            .text_ranges(range)
            .into_iter()
            .map(|(id, _, _)| id)
            .filter(|id| {
                matches!(
                    self.doc.kind(*id),
                    Some(BlockKindData::Paragraph | BlockKindData::Heading { .. })
                )
            })
            .collect();
        self.transact(EditOrigin::Command("set_block_kind"), |tx| {
            for id in blocks {
                tx.set_kind(id, data.clone())?;
            }
            Ok(None)
        })
    }

    /// Turn the caret's code block back into text blocks of `data`'s kind,
    /// one per code line, so no content is lost; the caret keeps its line
    /// and column. The text stays literal (no Markdown re-parse).
    fn code_block_to_text(
        &mut self,
        pos: BlockPosition,
        data: BlockKindData,
    ) -> Result<bool, CommandError> {
        let code = self.doc.plain(pos.block).unwrap_or_default().to_string();
        self.transact(EditOrigin::Command("set_block_kind"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(pos.block)
                .ok_or(PositionError::UnknownBlock(pos.block))?;
            tx.remove_block(pos.block)?;
            let mut start = 0;
            let mut after = None;
            let blocks: Vec<DetachedBlock> = code
                .split('\n')
                .map(|line| {
                    let block = DetachedBlock::leaf(
                        data.clone(),
                        BlockContent::Inline(InlineText::plain(line, TextMark::default())),
                    );
                    let end = start + line.len();
                    if after.is_none() && pos.offset <= end {
                        after = Some(BlockPosition::new(block.id, pos.offset - start));
                    }
                    start = end + 1;
                    block
                })
                .collect();
            tx.insert(parent, index, blocks)?;
            Ok(after.map(BlockSelection::caret))
        })
    }

    fn caret_resolved(&self) -> Result<ResolvedPosition, CommandError> {
        let pos = self
            .caret()
            .ok_or(CommandError::Unsupported("block selection"))?;
        Ok(ResolvedPosition::resolve(&self.doc, pos)?)
    }

    fn with_item(
        &mut self,
        name: &'static str,
        f: impl FnOnce(&mut TransactionBuilder<'_>, BlockId) -> Result<(), CommandError>,
    ) -> Result<bool, CommandError> {
        let resolved = self.caret_resolved()?;
        let Some(item) = resolved.nearest(&self.doc, is_list_item) else {
            return Ok(false);
        };
        self.transact(EditOrigin::Command(name), |tx| {
            f(tx, item)?;
            Ok(None)
        })
    }

    fn toggle_task_item(&mut self) -> Result<bool, CommandError> {
        self.with_item("toggle_task", |tx, item| {
            if let Some(BlockKindData::ListItem { checked, spread }) = tx.doc.kind(item).cloned() {
                let checked = if checked.is_some() { None } else { Some(false) };
                tx.set_kind(item, BlockKindData::ListItem { checked, spread })?;
            }
            Ok(())
        })
    }

    fn toggle_list(&mut self, ordered: bool) -> Result<bool, CommandError> {
        let resolved = self.caret_resolved()?;
        let leaf = resolved.pos.block;
        let item = resolved.nearest(&self.doc, is_list_item);
        self.transact(EditOrigin::Command("toggle_list"), |tx| {
            match item {
                Some(item) => {
                    let (list, index) = tx
                        .doc
                        .index_in_parent(item)
                        .ok_or(StepError::UnknownBlock(item))?;
                    let Some(BlockKindData::List {
                        ordered: was,
                        start,
                    }) = tx.doc.kind(list).cloned()
                    else {
                        return Ok(None);
                    };
                    if was != ordered {
                        tx.set_kind(list, BlockKindData::List { ordered, start })?;
                        return Ok(None);
                    }
                    // Lift the item out of its list, splitting the list.
                    let (outer, list_index) = tx
                        .doc
                        .index_in_parent(list)
                        .ok_or(StepError::UnknownBlock(list))?;
                    let count = tx.doc.children(list).len();
                    let after = tx.remove(list, index + 1..count)?;
                    if !after.is_empty() {
                        let rest = DetachedBlock::container(
                            BlockKindData::List {
                                ordered,
                                start: None,
                            },
                            after,
                        );
                        tx.insert(outer, list_index + 1, vec![rest])?;
                    }
                    let content_len = tx.doc.children(item).len();
                    let content = tx.remove(item, 0..content_len)?;
                    tx.insert(outer, list_index + 1, content)?;
                }
                None => {
                    let (parent, index) = tx
                        .doc
                        .index_in_parent(leaf)
                        .ok_or(StepError::UnknownBlock(leaf))?;
                    let block = tx.remove_block(leaf)?;
                    let list = DetachedBlock::container(
                        BlockKindData::List {
                            ordered,
                            start: None,
                        },
                        vec![DetachedBlock::container(
                            BlockKindData::ListItem {
                                checked: None,
                                spread: false,
                            },
                            vec![block],
                        )],
                    );
                    tx.insert(parent, index, vec![list])?;
                }
            }
            Ok(None)
        })
    }

    /// The `---` input rule at the very start of the document: the caret's
    /// paragraph becomes a `FrontMatter` block (plus a trailing paragraph if
    /// it was the only block), holding the caret at offset 0.
    pub(crate) fn paragraph_to_frontmatter(&mut self) -> Result<BlockId, CommandError> {
        let leaf = self.caret_resolved()?.pos.block;
        let mut created = None;
        self.transact(EditOrigin::Command("frontmatter"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(leaf)
                .ok_or(StepError::UnknownBlock(leaf))?;
            let only_block = tx.doc.children(parent).len() == 1;
            let fm = DetachedBlock::leaf(
                BlockKindData::FrontMatter {
                    opening: "---\n".into(),
                    yaml_ending: "".into(),
                    closing: "---\n\n".into(),
                },
                BlockContent::Plain(String::new()),
            );
            let fm_id = fm.id;
            created = Some(fm_id);
            tx.remove_block(leaf)?;
            let mut inserted = vec![fm];
            if only_block {
                inserted.push(DetachedBlock::paragraph(InlineText::new()));
            }
            tx.insert(parent, index, inserted)?;
            Ok(caret(BlockPosition::new(fm_id, 0)))
        })?;
        Ok(created.expect("frontmatter block created"))
    }

    pub(crate) fn replace_plain_block(
        &mut self,
        block: BlockId,
        next: &str,
    ) -> Result<bool, CommandError> {
        let len = self
            .doc
            .leaf_len(block)
            .ok_or(PositionError::UnknownBlock(block))?;
        self.transact(EditOrigin::Command("frontmatter_edit"), |tx| {
            tx.replace_plain(block, 0..len, next)?;
            Ok(None)
        })
    }

    pub(crate) fn remove_block_cleanly(&mut self, block: BlockId) -> Result<bool, CommandError> {
        self.transact(EditOrigin::Command("remove_frontmatter"), |tx| {
            let _ = tx.remove_block(block)?;
            tx.normalize()?;
            let first = tx.doc.first_leaf_in(tx.doc.root);
            Ok(caret(first))
        })
    }

    /// The `---` input rule: the caret's (empty) paragraph becomes a
    /// horizontal rule followed by an empty paragraph holding the caret.
    pub(crate) fn paragraph_to_rule(&mut self) -> Result<bool, CommandError> {
        let leaf = self.caret_resolved()?.pos.block;
        self.transact(EditOrigin::Command("horizontal_rule"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(leaf)
                .ok_or(StepError::UnknownBlock(leaf))?;
            let rule = DetachedBlock::leaf(
                BlockKindData::HorizontalRule,
                BlockContent::Atom(super::document::AtomData::None),
            );
            let para = DetachedBlock::paragraph(InlineText::new());
            let id = para.id;
            tx.remove_block(leaf)?;
            tx.insert(parent, index, vec![rule, para])?;
            Ok(caret(BlockPosition::new(id, 0)))
        })
    }

    /// Wrap the caret's leaf in a blockquote (the `> ` input rule).
    pub(crate) fn wrap_in_blockquote(&mut self) -> Result<bool, CommandError> {
        let leaf = self.caret_resolved()?.pos.block;
        self.transact(EditOrigin::Command("blockquote"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(leaf)
                .ok_or(StepError::UnknownBlock(leaf))?;
            let block = tx.remove_block(leaf)?;
            let quote = DetachedBlock::container(BlockKindData::Blockquote, vec![block]);
            tx.insert(parent, index, vec![quote])?;
            Ok(None)
        })
    }

    /// Whether the caret is inside a blockquote.
    pub fn in_blockquote(&self) -> bool {
        self.caret_resolved()
            .ok()
            .and_then(|r| r.nearest(&self.doc, |k| matches!(k, BlockKindData::Blockquote | BlockKindData::Alert { .. })))
            .is_some()
    }

    /// Whether [`EditorCommand::Indent`] would nest the caret's list item
    /// (it needs a previous sibling item to nest under).
    pub fn can_indent(&self) -> bool {
        let Ok(resolved) = self.caret_resolved() else {
            return false;
        };
        resolved
            .nearest(&self.doc, is_list_item)
            .is_some_and(|item| self.can_indent_list_item(item))
    }

    pub(crate) fn can_indent_list_item(&self, item: BlockId) -> bool {
        self.doc.index_in_parent(item).is_some_and(|(_, index)| index > 0)
    }

    /// Whether [`EditorCommand::Outdent`] would lift the caret's list item
    /// one level (nested items step out a level; top-level items unwrap to prose).
    pub fn can_outdent(&self) -> bool {
        let Ok(resolved) = self.caret_resolved() else {
            return false;
        };
        resolved.nearest(&self.doc, is_list_item).is_some()
    }

    fn toggle_blockquote(&mut self) -> Result<bool, CommandError> {
        let resolved = self.caret_resolved()?;
        let pos = resolved.pos;
        if let Some(quote) = resolved.nearest(&self.doc, |k| {
            matches!(k, BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. })
        }) {
            let (outer, index) = self
                .doc
                .index_in_parent(quote)
                .ok_or(PositionError::UnknownBlock(quote))?;
            let count = self.doc.children(quote).len();
            return self.transact(EditOrigin::Command("unquote"), |tx| {
                let blocks = tx.remove(quote, 0..count)?;
                tx.remove(outer, index..index + 1)?;
                tx.insert(outer, index, blocks)?;
                Ok(caret(pos))
            });
        }
        if !matches!(
            self.doc.kind(pos.block),
            Some(
                BlockKindData::Paragraph
                    | BlockKindData::Heading { .. }
                    | BlockKindData::CodeBlock { .. }
            )
        ) {
            return Err(CommandError::Unsupported("blockquote here"));
        }
        self.wrap_in_blockquote()?;
        let _ = self.set_selection(BlockSelection::caret(pos));
        Ok(true)
    }

    fn indent(&mut self) -> Result<bool, CommandError> {
        let resolved = self.caret_resolved()?;
        let Some(item) = resolved.nearest(&self.doc, is_list_item) else {
            return Ok(false);
        };
        self.indent_list_item(item)
    }

    pub(crate) fn indent_list_item(&mut self, item: BlockId) -> Result<bool, CommandError> {
        let Some((list, index)) = self.doc.index_in_parent(item) else {
            return Ok(false);
        };
        if index == 0 {
            return Ok(false);
        }
        let prev = self.doc.children(list)[index - 1];
        let ordered = matches!(
            self.doc.kind(list),
            Some(BlockKindData::List { ordered: true, .. })
        );
        self.transact(EditOrigin::Command("indent"), |tx| {
            let nested = tx
                .doc
                .children(prev)
                .last()
                .copied()
                .filter(|id| matches!(tx.doc.kind(*id), Some(BlockKindData::List { .. })));
            let block = tx.remove_block(item)?;
            match nested {
                Some(nested) => {
                    let len = tx.doc.children(nested).len();
                    tx.insert(nested, len, vec![block])?;
                }
                None => {
                    let len = tx.doc.children(prev).len();
                    let list = DetachedBlock::container(
                        BlockKindData::List {
                            ordered,
                            start: None,
                        },
                        vec![block],
                    );
                    tx.insert(prev, len, vec![list])?;
                }
            }
            Ok(None)
        })
    }

    fn outdent(&mut self) -> Result<bool, CommandError> {
        // Shift+Tab on a list item's trailing empty paragraph lifts it.
        if let Ok(range) = self.resolved()
            && range.is_collapsed()
            && self.lift_item_trailing(range.start, true)?
        {
            return Ok(true);
        }
        let resolved = self.caret_resolved()?;
        let Some(item) = resolved.nearest(&self.doc, is_list_item) else {
            return Ok(false);
        };
        self.outdent_list_item(item, caret(resolved.pos))
    }

    pub(crate) fn outdent_list_item(
        &mut self,
        item: BlockId,
        selection_after: Option<BlockSelection>,
    ) -> Result<bool, CommandError> {
        self.transact(EditOrigin::Command("outdent"), |tx| {
            lift_list_item_one_level_in_tx(tx, item)?;
            Ok(selection_after)
        })
    }

    /// Move the top-level `block` to the gap `to` between the document's
    /// top-level blocks (0 = before the first, `len` = after the last),
    /// counted before the move (drag to reorder, D22). Nested blocks are
    /// refused with `Unsupported`; a move onto its own position is a no-op.
    #[cfg(test)]
    pub(crate) fn move_block_to(
        &mut self,
        block: BlockId,
        to: usize,
    ) -> Result<bool, CommandError> {
        self.move_blocks_to(&[block], to)
    }

    /// Move a contiguous slice of top-level `blocks` (in document order) to the
    /// gap `to` between the document's top-level blocks (0..=len, counted before
    /// the move) in one undoable transaction.
    pub(crate) fn move_blocks_to(
        &mut self,
        blocks: &[BlockId],
        to: usize,
    ) -> Result<bool, CommandError> {
        let Some(&first) = blocks.first() else {
            return Ok(false);
        };
        let Some(&last) = blocks.last() else {
            return Ok(false);
        };
        let root = self.doc.root;
        let Some((parent, start)) = self.doc.index_in_parent(first) else {
            return Err(CommandError::Position(PositionError::UnknownBlock(first)));
        };
        if parent != root {
            return Err(CommandError::Unsupported("move a nested block"));
        }
        if matches!(self.doc.kind(first), Some(BlockKindData::FootnoteSection)) {
            return Ok(false);
        }
        let children = self.doc.children(root);
        let len = children.len();
        let end = start + blocks.len();
        if end > len || children[start..end] != *blocks {
            return Err(CommandError::Unsupported("move non-contiguous blocks"));
        }
        if to > len {
            return Err(CommandError::Unsupported("gap out of range"));
        }
        if let Some(section) = children
            .iter()
            .position(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
            && to > section
        {
            return Ok(false);
        }
        if (start..=end).contains(&to) {
            return Ok(false);
        }
        // Moving either side across the first slot would turn metadata into prose on reload.
        if (start == 0 || to == 0)
            && matches!(self.doc.kind(children[0]), Some(BlockKindData::FrontMatter { .. }))
        {
            return Ok(false);
        }
        let selection = BlockSelection::Blocks {
            anchor: first,
            head: last,
        };
        self.transact(EditOrigin::Command("move_block_to"), |tx| {
            if to < start {
                for (offset, &block) in blocks.iter().enumerate() {
                    tx.move_block(block, root, to + offset)?;
                }
            } else {
                for &block in blocks {
                    tx.move_block(block, root, to - 1)?;
                }
            }
            Ok(Some(selection))
        })
    }

    fn move_blocks(&mut self, down: bool) -> Result<bool, CommandError> {
        if let Some((parent, range)) = self.selected_blocks()
            && !range.is_empty()
        {
            if self.doc.kind(parent) == Some(&BlockKindData::FootnoteSection)
                || self.doc.children(parent)[range.clone()]
                    .iter()
                    .any(|id| matches!(self.doc.kind(*id), Some(BlockKindData::Footnote { .. })))
            {
                return Ok(false);
            }
            let children = self.doc.children(parent);
            let len = children.len();
            if parent == self.doc.root
                && children[range.clone()]
                    .iter()
                    .any(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
            {
                return Ok(false);
            }
            if parent == self.doc.root
                && (range.start == 0 || (!down && range.start == 1))
                && matches!(self.doc.kind(children[0]), Some(BlockKindData::FrontMatter { .. }))
            {
                return Ok(false);
            }
            if down {
                if range.end >= len {
                    return Ok(false);
                }
            } else if range.start == 0 {
                return Ok(false);
            }
            let moving: Vec<BlockId> = children[range.clone()].to_vec();
            let selection = self.selection.clone();
            return self.transact(EditOrigin::Command("move_blocks"), |tx| {
                if down {
                    for &block in &moving {
                        tx.move_block(block, parent, range.end)?;
                    }
                } else {
                    for (offset, &block) in moving.iter().enumerate() {
                        tx.move_block(block, parent, range.start - 1 + offset)?;
                    }
                }
                Ok(Some(selection))
            });
        }
        let resolved = self.caret_resolved()?;
        if footnote_item_for_leaf(&self.doc, resolved.pos.block).is_some() {
            return Ok(false);
        }
        let target = resolved
            .nearest(&self.doc, is_list_item)
            .unwrap_or(resolved.pos.block);
        let Some((parent, index)) = self.doc.index_in_parent(target) else {
            return Ok(false);
        };
        let len = self.doc.children(parent).len();
        let new_index = if down {
            if index + 1 >= len {
                return Ok(false);
            }
            index + 1
        } else {
            if index == 0 {
                return Ok(false);
            }
            index - 1
        };
        if parent == self.doc.root
            && (index == 0 || new_index == 0)
            && matches!(self.doc.kind(self.doc.children(parent)[0]), Some(BlockKindData::FrontMatter { .. }))
        {
            return Ok(false);
        }
        let selection = self.selection.clone();
        self.transact(EditOrigin::Command("move_blocks"), |tx| {
            tx.move_block(target, parent, new_index)?;
            Ok(Some(selection))
        })
    }
}

/// Split the text block at `pos`; returns the caret at the start of the new
/// block. In a list item's first paragraph this creates a new list item.
fn split_at(
    tx: &mut TransactionBuilder<'_>,
    pos: BlockPosition,
) -> Result<BlockPosition, CommandError> {
    let doc = &*tx.doc;
    let Some(inline) = doc.inline(pos.block) else {
        return Err(CommandError::NotEditable(pos.block));
    };
    let kind = doc.kind(pos.block).cloned();
    if kind.as_ref().is_some_and(BlockKindData::is_table_cell) {
        return Err(CommandError::NotEditable(pos.block));
    }
    let tail = inline.slice(pos.offset..inline.len());
    let len = inline.len();
    let (parent, index) = doc
        .index_in_parent(pos.block)
        .ok_or(PositionError::UnknownBlock(pos.block))?;
    let new_kind = match kind {
        Some(BlockKindData::Heading { level }) if pos.offset < len => {
            BlockKindData::Heading { level }
        }
        _ => BlockKindData::Paragraph,
    };
    let parent_kind = doc.kind(parent).cloned();
    tx.replace_text(pos.block, pos.offset..len, InlineText::new())?;
    let block = DetachedBlock::leaf(new_kind, BlockContent::Inline(tail));
    let id = block.id;
    match parent_kind {
        Some(BlockKindData::ListItem { checked, spread }) if index == 0 => {
            let item = DetachedBlock::container(
                BlockKindData::ListItem {
                    checked: checked.map(|_| false),
                    spread,
                },
                vec![block],
            );
            let (list, item_index) = tx
                .doc
                .index_in_parent(parent)
                .ok_or(StepError::UnknownBlock(parent))?;
            tx.insert(list, item_index + 1, vec![item])?;
        }
        _ => tx.insert(parent, index + 1, vec![block])?,
    }
    Ok(BlockPosition::new(id, 0))
}

/// Insert an empty paragraph right after `block` and return its caret.
fn exit_below(
    tx: &mut TransactionBuilder<'_>,
    block: BlockId,
) -> Result<BlockPosition, CommandError> {
    let (parent, index) = tx
        .doc
        .index_in_parent(block)
        .ok_or(PositionError::UnknownBlock(block))?;
    let paragraph = DetachedBlock::paragraph(InlineText::new());
    let id = paragraph.id;
    tx.insert(parent, index + 1, vec![paragraph])?;
    Ok(BlockPosition::new(id, 0))
}

/// A heading that a delete has emptied becomes a paragraph, in the same
/// transaction (one undo step restores both text and level).
fn drop_empty_heading(tx: &mut TransactionBuilder<'_>, block: BlockId) -> Result<(), CommandError> {
    if matches!(tx.doc.kind(block), Some(BlockKindData::Heading { .. }))
        && tx.doc.leaf_len(block) == Some(0)
    {
        tx.set_kind(block, BlockKindData::Paragraph)?;
    }
    Ok(())
}

/// Nearest actionable block owning `leaf`: innermost `ListItem` if inside a list,
/// else the top-level document block (excluding `FrontMatter`).
pub(crate) fn actionable_block_for_leaf_in_doc(
    doc: &EditorDocument,
    leaf: BlockId,
) -> Option<BlockId> {
    let mut current = leaf;
    let mut top = leaf;
    while let Some(parent) = doc.parent(current) {
        if matches!(
            doc.kind(current),
            Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
        ) {
            return Some(current);
        }
        if parent == doc.root || matches!(doc.kind(parent), Some(BlockKindData::Column { .. })) {
            top = current;
            break;
        }
        current = parent;
    }
    if matches!(
        doc.kind(top),
        Some(BlockKindData::FrontMatter { .. } | BlockKindData::Columns | BlockKindData::Column { .. })
    ) {
        return None;
    }
    Some(top)
}

/// Every actionable block (`ListItem` or non-list top-level block) in document order.
pub(crate) fn walk_actionable_targets(doc: &EditorDocument) -> Vec<BlockId> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for leaf in doc.walk_leaves() {
        if let Some(block) = actionable_block_for_leaf_in_doc(doc, leaf)
            && seen.insert(block)
        {
            out.push(block);
        }
    }
    out
}

fn remove_block_targets_in_tx(
    tx: &mut TransactionBuilder<'_>,
    targets: &[BlockId],
) -> Result<(), CommandError> {
    let footnote_targets: Vec<BlockId> = targets
        .iter()
        .copied()
        .filter(|id| matches!(tx.doc.kind(*id), Some(BlockKindData::Footnote { .. })))
        .collect();
    remove_footnote_items_in_tx(tx, &footnote_targets)?;
    for &id in targets.iter().rev() {
        if tx.doc.get(id).is_none() {
            continue;
        }
        if matches!(tx.doc.kind(id), Some(BlockKindData::FootnoteSection)) {
            continue;
        }
        let Some((parent, ix)) = tx.doc.index_in_parent(id) else {
            continue;
        };
        if matches!(tx.doc.kind(id), Some(BlockKindData::Footnote { .. }))
            && tx.doc.kind(parent) == Some(&BlockKindData::FootnoteSection)
        {
            continue;
        }
        if matches!(tx.doc.kind(id), Some(BlockKindData::ListItem { .. })) {
            let nested_lists: Vec<BlockId> = tx
                .doc
                .children(id)
                .iter()
                .copied()
                .filter(|child| matches!(tx.doc.kind(*child), Some(BlockKindData::List { .. })))
                .collect();
            let mut insert_at = ix + 1;
            for nested_list in nested_lists {
                let nested_items = tx.doc.children(nested_list).to_vec();
                for item in nested_items {
                    tx.move_block(item, parent, insert_at)?;
                    insert_at += 1;
                }
            }
        }
        if let Some((parent, ix)) = tx.doc.index_in_parent(id) {
            tx.remove(parent, ix..ix + 1)?;
        }
    }
    Ok(())
}

impl BlockEditorModel {
    /// The unified [`BlockTurnTarget`] represented by `block` (a `ListItem` or top-level block).
    pub fn block_turn_target(&self, block: BlockId) -> Option<BlockTurnTarget> {
        block_turn_target_in_doc(&self.doc, block)
    }

    /// Convert the active block / list item / block selection into `to` in one undoable transaction.
    pub fn turn_into(&mut self, to: BlockTurnTarget) -> Result<bool, CommandError> {
        if let Some(selected) = self.selected_block_targets() {
            let targets: Vec<BlockId> = selected
                .into_iter()
                .filter(|id| {
                    !matches!(
                        self.doc.kind(*id),
                        Some(
                            BlockKindData::FrontMatter { .. }
                                | BlockKindData::FootnoteSection
                                | BlockKindData::Footnote { .. }
                        )
                    )
                })
                .collect();
            if targets.is_empty() {
                return Ok(false);
            }
            return self.transact(EditOrigin::Command("turn_into"), |tx| {
                let mut first_result = None;
                let mut last_result = None;
                for id in targets {
                    let expanded: Vec<BlockId> =
                        if matches!(tx.doc.kind(id), Some(BlockKindData::List { .. })) {
                            tx.doc.children(id).to_vec()
                        } else {
                            vec![id]
                        };
                    for item in expanded {
                        if tx.doc.get(item).is_none() {
                            continue;
                        }
                        if let Some(res) = turn_into_block_in_tx(tx, item, to)? {
                            if first_result.is_none() {
                                first_result = Some(res);
                            }
                            last_result = Some(res);
                        }
                    }
                }
                if let Some(first) = first_result {
                    let _ = last_result;
                    let pos = tx.doc.first_leaf_in(first);
                    Ok(caret(pos))
                } else {
                    Ok(None)
                }
            });
        }
        let resolved = self.caret_resolved()?;
        let target = resolve_actionable_target(&self.doc, &resolved);
        self.turn_block_into(target, to)
    }

    /// Convert a specific `block` (a `ListItem` or top-level block) into `to` in one undoable transaction.
    pub fn turn_block_into(
        &mut self,
        block: BlockId,
        to: BlockTurnTarget,
    ) -> Result<bool, CommandError> {
        if self.doc.get(block).is_none() {
            return Ok(false);
        }
        let prev_caret = self.caret();
        self.transact(EditOrigin::Command("turn_into"), |tx| {
            let Some(result_block) = turn_into_block_in_tx(tx, block, to)? else {
                return Ok(None);
            };
            // Preserve the caret if its leaf survived and still lives under result_block;
            // otherwise land at the start of the converted block's first leaf.
            if let Some(pos) = prev_caret
                && tx.doc.get(pos.block).is_some()
                && tx.doc.path(pos.block).contains(&result_block)
            {
                let clamped = pos.offset.min(tx.doc.leaf_len(pos.block).unwrap_or(0));
                return Ok(caret(BlockPosition::new(pos.block, clamped)));
            }
            let pos = tx.doc.first_leaf_in(result_block);
            Ok(caret(pos))
        })
    }

    /// Duplicate a specific `block` (a `ListItem` or top-level block) immediately below it.
    pub fn duplicate_block(&mut self, block: BlockId) -> Result<bool, CommandError> {
        if self.doc.get(block).is_none()
            || matches!(self.doc.kind(block), Some(BlockKindData::FrontMatter { .. }))
            || footnote_section_for(&self.doc, block).is_some()
        {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("duplicate_block"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(block)
                .ok_or(StepError::UnknownBlock(block))?;
            let copy = clone_subtree_fresh(tx.doc, block)?;
            let copy_id = copy.id;
            tx.insert(parent, index + 1, vec![copy])?;
            Ok(caret(tx.doc.first_leaf_in(copy_id)))
        })
    }

    /// Delete a specific `block` (a `ListItem` or top-level block) cleanly,
    /// removing empty parent containers and placing the caret on a neighbour.
    pub fn delete_block_target(&mut self, block: BlockId) -> Result<bool, CommandError> {
        if self.doc.get(block).is_none()
            || matches!(
                self.doc.kind(block),
                Some(BlockKindData::FrontMatter { .. } | BlockKindData::FootnoteSection)
            )
        {
            return Ok(false);
        }
        self.transact(EditOrigin::Command("delete_block"), |tx| {
            if footnote_section_for(&tx.doc, block).is_some() {
                let leaves = tx.doc.walk_leaves();
                let first_removed = leaves
                    .iter()
                    .position(|leaf| tx.doc.path(*leaf).contains(&block));
                let last_removed = leaves
                    .iter()
                    .rposition(|leaf| tx.doc.path(*leaf).contains(&block));
                let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
                let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));
                remove_footnote_items_in_tx(tx, &[block])?;
                tx.normalize()?;
                let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                    BlockPosition::new(leaf, 0)
                } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                    BlockPosition::new(leaf, tx.doc.leaf_len(leaf).unwrap_or(0))
                } else {
                    tx.doc.first_body_caret()
                };
                return Ok(caret(pos));
            }
            let leaves = tx.doc.walk_leaves();
            let first_removed = leaves
                .iter()
                .position(|leaf| tx.doc.path(*leaf).contains(&block));
            let last_removed = leaves
                .iter()
                .rposition(|leaf| tx.doc.path(*leaf).contains(&block));
            let next_leaf = last_removed.and_then(|ix| leaves.get(ix + 1).copied());
            let prev_leaf = first_removed.and_then(|ix| ix.checked_sub(1).and_then(|p| leaves.get(p).copied()));

            tx.remove_block(block)?;
            tx.normalize()?;

            let pos = if let Some(leaf) = next_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                BlockPosition::new(leaf, 0)
            } else if let Some(leaf) = prev_leaf.filter(|id| tx.doc.get(*id).is_some()) {
                let len = tx.doc.leaf_len(leaf).unwrap_or(0);
                BlockPosition::new(leaf, len)
            } else {
                tx.doc.first_leaf_in(tx.doc.root)
            };
            Ok(caret(pos))
        })
    }

    /// Move a single `ListItem` to a list gap (same or different list) or out to
    /// a top-level document gap in one undoable transaction.
    pub fn move_list_item_to(
        &mut self,
        item: BlockId,
        target: BlockDropTarget,
    ) -> Result<bool, CommandError> {
        if !self.doc.kind(item).is_some_and(is_reorderable_item) {
            return Ok(false);
        }
        let Some((orig_list, orig_index)) = self.doc.index_in_parent(item) else {
            return Ok(false);
        };
        let Some(orig_list_kind) = self.doc.kind(orig_list).cloned() else {
            return Ok(false);
        };
        let source_is_footnote = self.doc.kind(orig_list)
            == Some(&BlockKindData::FootnoteSection);
        let orig_ordered = matches!(orig_list_kind, BlockKindData::List { ordered: true, .. });

        match target {
            BlockDropTarget::ListGap {
                list: target_list,
                index: target_index,
            } => {
                if !matches!(
                    self.doc.kind(target_list),
                    Some(BlockKindData::List { .. } | BlockKindData::FootnoteSection)
                ) {
                    return Ok(false);
                }
                // Never drop an item into a sublist inside itself.
                if self.doc.path(target_list).contains(&item) {
                    return Ok(false);
                }
                let target_is_footnote = self.doc.kind(target_list)
                    == Some(&BlockKindData::FootnoteSection);
                if source_is_footnote != target_is_footnote {
                    return Ok(false);
                }
                if orig_list == target_list
                    && (target_index == orig_index || target_index == orig_index + 1)
                {
                    return Ok(false);
                }
                let target_ordered = matches!(
                    self.doc.kind(target_list),
                    Some(BlockKindData::List { ordered: true, .. })
                );
                let target_len = self.doc.children(target_list).len();
                let clamped = target_index.min(target_len);
                self.transact(EditOrigin::Command("move_list_item"), |tx| {
                    if target_ordered
                        && let Some(BlockKindData::ListItem {
                            checked: Some(_),
                            spread,
                        }) = tx.doc.kind(item).cloned()
                    {
                        tx.set_kind(
                            item,
                            BlockKindData::ListItem {
                                checked: None,
                                spread,
                            },
                        )?;
                    }
                    let adjusted = if orig_list == target_list && clamped > orig_index {
                        clamped - 1
                    } else {
                        clamped
                    };
                    let detached = tx.remove_block(item)?;
                    tx.insert(target_list, adjusted, vec![detached])?;
                    Ok(Some(BlockSelection::Blocks {
                        anchor: item,
                        head: item,
                    }))
                })
            }
            BlockDropTarget::TopGap(top_gap) => {
                if self.doc.kind(orig_list) == Some(&BlockKindData::FootnoteSection) {
                    return Ok(false);
                }
                let root = self.doc.root;
                let root_children = self.doc.children(root);
                if root_children
                    .iter()
                    .position(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
                    .is_some_and(|section| top_gap > section)
                {
                    return Ok(false);
                }
                let has_header = root_children
                    .first()
                    .and_then(|id| self.doc.kind(*id))
                    .is_some_and(|k| matches!(k, BlockKindData::FrontMatter { .. }));
                let clamped = top_gap.clamp(usize::from(has_header), root_children.len());
                let orig_is_sole_top_list = self.doc.parent(orig_list) == Some(root)
                    && self.doc.children(orig_list).len() == 1;
                if orig_is_sole_top_list
                    && let Some((_, root_ix)) = self.doc.index_in_parent(orig_list)
                    && (root_ix..=root_ix + 1).contains(&clamped)
                {
                    return Ok(false);
                }
                let anchor_after = root_children.get(clamped).copied().and_then(|id| {
                    if id == orig_list && orig_is_sole_top_list {
                        root_children.get(clamped + 1).copied()
                    } else {
                        Some(id)
                    }
                });
                self.transact(EditOrigin::Command("move_list_item"), |tx| {
                    let detached = tx.remove_block(item)?;
                    tx.normalize()?;
                    let wrapped = DetachedBlock::container(
                        BlockKindData::List {
                            ordered: orig_ordered,
                            start: None,
                        },
                        vec![detached],
                    );
                    let insert_at = anchor_after
                        .and_then(|id| tx.doc.index_in_parent(id).map(|(_, ix)| ix))
                        .unwrap_or_else(|| tx.doc.children(tx.doc.root).len());
                    tx.insert(tx.doc.root, insert_at, vec![wrapped])?;
                    Ok(Some(BlockSelection::Blocks {
                        anchor: item,
                        head: item,
                    }))
                })
            }
            BlockDropTarget::ColumnGap { .. }
            | BlockDropTarget::BesideBlock { .. }
            | BlockDropTarget::ColumnSplit { .. } => {
                self.move_list_item_to_column_target(item, orig_ordered, target)
            }
        }
    }
}

pub(crate) fn block_turn_target_in_doc(
    doc: &EditorDocument,
    block: BlockId,
) -> Option<BlockTurnTarget> {
    match doc.kind(block)? {
        BlockKindData::Paragraph => Some(BlockTurnTarget::Paragraph),
        BlockKindData::Heading { level } if (1..=6).contains(level) => {
            Some(BlockTurnTarget::Heading { level: *level })
        }
        BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. } => {
            Some(BlockTurnTarget::Blockquote)
        }
        BlockKindData::CodeBlock { .. } => Some(BlockTurnTarget::CodeBlock),
        BlockKindData::ListItem { checked, .. } => {
            if checked.is_some() {
                Some(BlockTurnTarget::TaskList)
            } else if let Some(parent) = doc.parent(block)
                && let Some(BlockKindData::List { ordered, .. }) = doc.kind(parent)
            {
                Some(if *ordered {
                    BlockTurnTarget::OrderedList
                } else {
                    BlockTurnTarget::BulletList
                })
            } else {
                Some(BlockTurnTarget::BulletList)
            }
        }
        BlockKindData::List { ordered, .. } => {
            if !*ordered
                && let Some(&first_item) = doc.children(block).first()
                && matches!(
                    doc.kind(first_item),
                    Some(BlockKindData::ListItem {
                        checked: Some(_),
                        ..
                    })
                )
            {
                Some(BlockTurnTarget::TaskList)
            } else if *ordered {
                Some(BlockTurnTarget::OrderedList)
            } else {
                Some(BlockTurnTarget::BulletList)
            }
        }
        _ => None,
    }
}

fn resolve_actionable_target(doc: &EditorDocument, resolved: &ResolvedPosition) -> BlockId {
    if let Some(item) = resolved.nearest(doc, is_list_item) {
        return item;
    }
    if let Some(quote) = resolved.nearest(doc, |k| {
        matches!(
            k,
            BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. }
        )
    }) {
        return quote;
    }
    resolved.pos.block
}

/// Lift `item` up one level: nested items outdent into their outer list;
/// top-level (or quote-level) items unwrap into their parent container,
/// splitting the list around them and preserving all children/sublists.
fn lift_list_item_one_level_in_tx(
    tx: &mut TransactionBuilder<'_>,
    item: BlockId,
) -> Result<BlockId, StepError> {
    let (list, index) = tx
        .doc
        .index_in_parent(item)
        .ok_or(StepError::UnknownBlock(item))?;
    let list_kind = tx
        .doc
        .kind(list)
        .cloned()
        .ok_or(StepError::UnknownBlock(list))?;
    let (outer, list_index) = tx
        .doc
        .index_in_parent(list)
        .ok_or(StepError::UnknownBlock(list))?;
    if tx.doc.kind(outer).is_some_and(is_list_item) {
        let (outer_list, outer_index) = tx
            .doc
            .index_in_parent(outer)
            .ok_or(StepError::UnknownBlock(outer))?;
        let count = tx.doc.children(list).len();
        let following = tx.remove(list, index + 1..count)?;
        let mut block = tx.remove_block(item)?;
        if !following.is_empty()
            && let DetachedContent::Children(children) = &mut block.content
        {
            children.push(DetachedBlock::container(list_kind, following));
        }
        tx.insert(outer_list, outer_index + 1, vec![block])?;
        return Ok(item);
    }

    let count = tx.doc.children(list).len();
    let after = tx.remove(list, index + 1..count)?;
    let content_len = tx.doc.children(item).len();
    let content = tx.remove(item, 0..content_len)?;
    let first_id = content.first().map(|b| b.id).unwrap_or(outer);
    tx.remove_block(item)?;
    let insert_at = if index == 0 {
        tx.remove(outer, list_index..list_index + 1)?;
        list_index
    } else {
        list_index + 1
    };
    let inserted_len = content.len();
    tx.insert(outer, insert_at, content)?;
    if !after.is_empty() {
        tx.insert(
            outer,
            insert_at + inserted_len,
            vec![DetachedBlock::container(list_kind, after)],
        )?;
    }
    Ok(first_id)
}

/// Repeatedly lift `item` until it is no longer inside any `ListItem`, returning
/// the first unwrapped child block (and all unwrapped sibling ids in order).
fn unwrap_list_item_fully_in_tx(
    tx: &mut TransactionBuilder<'_>,
    item: BlockId,
) -> Result<Vec<BlockId>, StepError> {
    while let Some(parent) = tx.doc.parent(item)
        && let Some(grandparent) = tx.doc.parent(parent)
        && tx.doc.kind(grandparent).is_some_and(is_list_item)
    {
        lift_list_item_one_level_in_tx(tx, item)?;
    }
    let child_ids = tx.doc.children(item).to_vec();
    lift_list_item_one_level_in_tx(tx, item)?;
    Ok(child_ids)
}

fn collect_plain_lines(doc: &EditorDocument, id: BlockId, out: &mut Vec<String>) {
    if let Some(inline) = doc.inline(id) {
        out.push(inline.text().to_string());
    } else if let Some(plain) = doc.plain(id) {
        out.push(plain.to_string());
    } else {
        for &child in doc.children(id) {
            collect_plain_lines(doc, child, out);
        }
    }
}

fn clone_subtree_fresh(doc: &EditorDocument, id: BlockId) -> Result<DetachedBlock, StepError> {
    let entry = doc.get(id).ok_or(StepError::UnknownBlock(id))?;
    match &entry.content {
        BlockContent::Children(children) => {
            let mut cloned = Vec::with_capacity(children.len());
            for &child in children {
                cloned.push(clone_subtree_fresh(doc, child)?);
            }
            Ok(DetachedBlock::container(entry.kind.clone(), cloned))
        }
        other => Ok(DetachedBlock::leaf(entry.kind.clone(), other.clone())),
    }
}

fn plain_to_text_blocks(code: &str, kind: BlockKindData) -> Vec<DetachedBlock> {
    code.split('\n')
        .map(|line| {
            DetachedBlock::leaf(
                kind.clone(),
                BlockContent::Inline(InlineText::plain(line, TextMark::default())),
            )
        })
        .collect()
}

fn turn_into_block_in_tx(
    tx: &mut TransactionBuilder<'_>,
    target: BlockId,
    to: BlockTurnTarget,
) -> Result<Option<BlockId>, CommandError> {
    if block_turn_target_in_doc(tx.doc, target) == Some(to) {
        return Ok(None);
    }
    let Some(current_kind) = tx.doc.kind(target).cloned() else {
        return Ok(None);
    };
    let convertible = matches!(
        current_kind,
        BlockKindData::Paragraph
            | BlockKindData::Heading { .. }
            | BlockKindData::ListItem { .. }
            | BlockKindData::Blockquote
            | BlockKindData::Alert { .. }
            | BlockKindData::Fold { .. }
            | BlockKindData::CodeBlock { .. }
    );
    if !convertible {
        return Ok(None);
    }

    match to {
        BlockTurnTarget::BulletList | BlockTurnTarget::OrderedList | BlockTurnTarget::TaskList => {
            let want_ordered = matches!(to, BlockTurnTarget::OrderedList);
            let want_checked = matches!(to, BlockTurnTarget::TaskList).then_some(false);
            if let BlockKindData::ListItem { spread, .. } = current_kind {
                let (list, index) = tx
                    .doc
                    .index_in_parent(target)
                    .ok_or(StepError::UnknownBlock(target))?;
                let list_kind = tx
                    .doc
                    .kind(list)
                    .cloned()
                    .ok_or(StepError::UnknownBlock(list))?;
                let was_ordered = matches!(list_kind, BlockKindData::List { ordered: true, .. });
                if was_ordered == want_ordered {
                    tx.set_kind(
                        target,
                        BlockKindData::ListItem {
                            checked: want_checked,
                            spread,
                        },
                    )?;
                    return Ok(Some(target));
                }
                let (outer, list_index) = tx
                    .doc
                    .index_in_parent(list)
                    .ok_or(StepError::UnknownBlock(list))?;
                let count = tx.doc.children(list).len();
                let after = tx.remove(list, index + 1..count)?;
                tx.set_kind(
                    target,
                    BlockKindData::ListItem {
                        checked: want_checked,
                        spread,
                    },
                )?;
                let detached = tx.remove_block(target)?;
                let insert_at = if index == 0 {
                    tx.remove(outer, list_index..list_index + 1)?;
                    list_index
                } else {
                    list_index + 1
                };
                let new_list = DetachedBlock::container(
                    BlockKindData::List {
                        ordered: want_ordered,
                        start: None,
                    },
                    vec![detached],
                );
                tx.insert(outer, insert_at, vec![new_list])?;
                if !after.is_empty() {
                    tx.insert(
                        outer,
                        insert_at + 1,
                        vec![DetachedBlock::container(list_kind, after)],
                    )?;
                }
                return Ok(Some(target));
            }

            let (parent, index) = tx
                .doc
                .index_in_parent(target)
                .ok_or(StepError::UnknownBlock(target))?;
            let inner_blocks: Vec<DetachedBlock> = match current_kind {
                BlockKindData::CodeBlock { .. } => {
                    let code = tx.doc.plain(target).unwrap_or_default().to_string();
                    tx.remove_block(target)?;
                    plain_to_text_blocks(&code, BlockKindData::Paragraph)
                }
                BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. } => {
                    let count = tx.doc.children(target).len();
                    let children = tx.remove(target, 0..count)?;
                    tx.remove_block(target)?;
                    children
                }
                BlockKindData::Heading { .. } => {
                    tx.set_kind(target, BlockKindData::Paragraph)?;
                    vec![tx.remove_block(target)?]
                }
                _ => vec![tx.remove_block(target)?],
            };
            let item = DetachedBlock::container(
                BlockKindData::ListItem {
                    checked: want_checked,
                    spread: false,
                },
                inner_blocks,
            );
            let item_id = item.id;
            let list = DetachedBlock::container(
                BlockKindData::List {
                    ordered: want_ordered,
                    start: None,
                },
                vec![item],
            );
            tx.insert(parent, index, vec![list])?;
            Ok(Some(item_id))
        }
        BlockTurnTarget::Paragraph | BlockTurnTarget::Heading { .. } => {
            let leaf_kind = match to {
                BlockTurnTarget::Paragraph => BlockKindData::Paragraph,
                BlockTurnTarget::Heading { level } => BlockKindData::Heading {
                    level: level.clamp(1, 6),
                },
                _ => unreachable!(),
            };
            match current_kind {
                BlockKindData::ListItem { .. } => {
                    let unwrapped = unwrap_list_item_fully_in_tx(tx, target)?;
                    let Some(&first) = unwrapped.first() else {
                        return Ok(None);
                    };
                    if matches!(
                        tx.doc.kind(first),
                        Some(BlockKindData::Paragraph | BlockKindData::Heading { .. })
                    ) {
                        tx.set_kind(first, leaf_kind)?;
                        Ok(Some(first))
                    } else if matches!(tx.doc.kind(first), Some(BlockKindData::CodeBlock { .. })) {
                        let (parent, index) = tx
                            .doc
                            .index_in_parent(first)
                            .ok_or(StepError::UnknownBlock(first))?;
                        let code = tx.doc.plain(first).unwrap_or_default().to_string();
                        tx.remove_block(first)?;
                        let blocks = plain_to_text_blocks(&code, leaf_kind);
                        let first_id = blocks.first().map(|b| b.id);
                        tx.insert(parent, index, blocks)?;
                        Ok(first_id)
                    } else {
                        Ok(Some(first))
                    }
                }
                BlockKindData::Blockquote | BlockKindData::Alert { .. } | BlockKindData::Fold { .. } => {
                    let (outer, index) = tx
                        .doc
                        .index_in_parent(target)
                        .ok_or(StepError::UnknownBlock(target))?;
                    let count = tx.doc.children(target).len();
                    let children = tx.remove(target, 0..count)?;
                    let first_id = children.first().map(|b| b.id);
                    tx.remove_block(target)?;
                    tx.insert(outer, index, children)?;
                    if let Some(first) = first_id
                        && matches!(
                            tx.doc.kind(first),
                            Some(BlockKindData::Paragraph | BlockKindData::Heading { .. })
                        )
                    {
                        tx.set_kind(first, leaf_kind)?;
                    }
                    Ok(first_id)
                }
                BlockKindData::CodeBlock { .. } => {
                    let (parent, index) = tx
                        .doc
                        .index_in_parent(target)
                        .ok_or(StepError::UnknownBlock(target))?;
                    let code = tx.doc.plain(target).unwrap_or_default().to_string();
                    tx.remove_block(target)?;
                    let blocks = plain_to_text_blocks(&code, leaf_kind);
                    let first_id = blocks.first().map(|b| b.id);
                    tx.insert(parent, index, blocks)?;
                    Ok(first_id)
                }
                BlockKindData::Paragraph | BlockKindData::Heading { .. } => {
                    tx.set_kind(target, leaf_kind)?;
                    Ok(Some(target))
                }
                _ => Ok(None),
            }
        }
        BlockTurnTarget::Blockquote => match current_kind {
            BlockKindData::ListItem { .. } => {
                let unwrapped = unwrap_list_item_fully_in_tx(tx, target)?;
                let Some(&first) = unwrapped.first() else {
                    return Ok(None);
                };
                let (outer, index) = tx
                    .doc
                    .index_in_parent(first)
                    .ok_or(StepError::UnknownBlock(first))?;
                let mut detached = Vec::with_capacity(unwrapped.len());
                for id in unwrapped {
                    if tx.doc.get(id).is_some() {
                        detached.push(tx.remove_block(id)?);
                    }
                }
                let quote = DetachedBlock::container(BlockKindData::Blockquote, detached);
                let quote_id = quote.id;
                tx.insert(outer, index, vec![quote])?;
                Ok(Some(quote_id))
            }
            BlockKindData::Alert { .. } | BlockKindData::Fold { .. } => {
                tx.set_kind(target, BlockKindData::Blockquote)?;
                Ok(Some(target))
            }
            BlockKindData::Paragraph | BlockKindData::Heading { .. } | BlockKindData::CodeBlock { .. } => {
                let (parent, index) = tx
                    .doc
                    .index_in_parent(target)
                    .ok_or(StepError::UnknownBlock(target))?;
                let detached = tx.remove_block(target)?;
                let quote = DetachedBlock::container(BlockKindData::Blockquote, vec![detached]);
                let quote_id = quote.id;
                tx.insert(parent, index, vec![quote])?;
                Ok(Some(quote_id))
            }
            _ => Ok(None),
        },
        BlockTurnTarget::CodeBlock => {
            let mut lines = Vec::new();
            collect_plain_lines(tx.doc, target, &mut lines);
            let code = lines.join("\n");
            let code_block = DetachedBlock::leaf(
                BlockKindData::CodeBlock {
                    lang: None,
                    meta: None,
                },
                BlockContent::Plain(code),
            );
            let code_id = code_block.id;
            if matches!(current_kind, BlockKindData::ListItem { .. }) {
                let unwrapped = unwrap_list_item_fully_in_tx(tx, target)?;
                let Some(&first) = unwrapped.first() else {
                    return Ok(None);
                };
                let (outer, index) = tx
                    .doc
                    .index_in_parent(first)
                    .ok_or(StepError::UnknownBlock(first))?;
                for id in unwrapped {
                    if tx.doc.get(id).is_some() {
                        tx.remove_block(id)?;
                    }
                }
                tx.insert(outer, index, vec![code_block])?;
                Ok(Some(code_id))
            } else {
                let (parent, index) = tx
                    .doc
                    .index_in_parent(target)
                    .ok_or(StepError::UnknownBlock(target))?;
                tx.remove_block(target)?;
                tx.insert(parent, index, vec![code_block])?;
                Ok(Some(code_id))
            }
        }
    }
}

impl BlockEditorModel {
    /// Returns `(columns_id, column_id)` if `block` is inside a multi-column layout.
    pub fn columns_of_block(&self, block: BlockId) -> Option<(BlockId, BlockId)> {
        let mut cur = block;
        while let Some(parent) = self.doc.parent(cur) {
            if matches!(self.doc.kind(parent), Some(BlockKindData::Column { .. })) {
                let cols = self.doc.parent(parent)?;
                if matches!(self.doc.kind(cols), Some(BlockKindData::Columns)) {
                    return Some((cols, parent));
                }
            }
            cur = parent;
        }
        None
    }

    /// Update column widths for `columns_id` in one undoable transaction.
    pub fn set_column_widths(
        &mut self,
        columns_id: BlockId,
        updates: &[(BlockId, u16)],
    ) -> Result<bool, CommandError> {
        if !matches!(self.doc.kind(columns_id), Some(BlockKindData::Columns)) {
            return Ok(false);
        }
        let cols: Vec<BlockId> = self.doc.children(columns_id).to_vec();
        let mut raw: Vec<u16> = cols
            .iter()
            .map(|c| {
                updates
                    .iter()
                    .find(|(id, _)| id == c)
                    .map(|(_, w)| *w)
                    .unwrap_or_else(|| match self.doc.kind(*c) {
                        Some(BlockKindData::Column { width }) => *width,
                        _ => 0,
                    })
            })
            .collect();
        raw = super::kind::normalize_column_widths(&raw);
        let unchanged = cols.iter().zip(&raw).all(|(c, w)| {
            matches!(self.doc.kind(*c), Some(BlockKindData::Column { width }) if width == w)
        });
        if unchanged {
            return Ok(false);
        }
        let sel = self.selection.clone();
        self.transact(EditOrigin::Command("resize_columns"), |tx| {
            for (col_id, width) in cols.into_iter().zip(raw) {
                tx.set_kind(col_id, BlockKindData::Column { width })?;
            }
            Ok(Some(sel))
        })
    }

    /// Reset all columns in `columns_id` to equal widths in one undoable transaction.
    pub fn equalize_columns(&mut self, columns_id: BlockId) -> Result<bool, CommandError> {
        if !matches!(self.doc.kind(columns_id), Some(BlockKindData::Columns)) {
            return Ok(false);
        }
        let cols: Vec<BlockId> = self.doc.children(columns_id).to_vec();
        let equal = super::kind::equal_column_widths(cols.len());
        let updates: Vec<(BlockId, u16)> = cols.into_iter().zip(equal).collect();
        self.set_column_widths(columns_id, &updates)
    }

    /// Insert a new multi-column layout (`2..=MAX_COLUMNS`) at the current caret.
    /// Replaces an empty top-level paragraph in place, or inserts right after the
    /// current top-level block (never nesting inside an existing column).
    pub fn insert_columns(&mut self, count: usize) -> Result<bool, CommandError> {
        let count = count.clamp(2, super::kind::MAX_COLUMNS);
        let resolved = self.caret_resolved()?;
        let root = self.doc.root;
        let top = self
            .doc
            .top_level_ancestor(resolved.pos.block)
            .unwrap_or(resolved.pos.block);
        let (_, top_ix) = self
            .doc
            .index_in_parent(top)
            .ok_or(CommandError::Position(PositionError::UnknownBlock(top)))?;
        let replace_empty = self.doc.parent(resolved.pos.block) == Some(root)
            && self.empty_paragraph_at(resolved.pos);
        let widths = super::kind::equal_column_widths(count);
        let mut first_leaf_id = None;
        let col_blocks: Vec<DetachedBlock> = widths
            .into_iter()
            .map(|width| {
                let para = DetachedBlock::paragraph(InlineText::new());
                if first_leaf_id.is_none() {
                    first_leaf_id = Some(para.id);
                }
                DetachedBlock::container(BlockKindData::Column { width }, vec![para])
            })
            .collect();
        let columns_block = DetachedBlock::container(BlockKindData::Columns, col_blocks);
        let target_leaf = first_leaf_id.unwrap();
        let footnote_pos = self
            .doc
            .children(root)
            .iter()
            .position(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection));
        let insert_at = if replace_empty {
            top_ix
        } else {
            let mut at = top_ix + 1;
            if let Some(sec) = footnote_pos {
                at = at.min(sec);
            }
            at
        };
        self.transact(EditOrigin::Command("insert_columns"), |tx| {
            if replace_empty {
                tx.remove_block(top)?;
            }
            tx.insert(root, insert_at, vec![columns_block])?;
            Ok(caret(BlockPosition::new(target_leaf, 0)))
        })
    }

    /// Dissolve `columns_id`, splicing every column's children back into the
    /// top-level document flow in left-to-right order (one undoable transaction).
    pub fn unwrap_columns(&mut self, columns_id: BlockId) -> Result<bool, CommandError> {
        if !matches!(self.doc.kind(columns_id), Some(BlockKindData::Columns)) {
            return Ok(false);
        }
        let Some((root, index)) = self.doc.index_in_parent(columns_id) else {
            return Ok(false);
        };
        let first_leaf = self.doc.first_leaf_in(columns_id);
        self.transact(EditOrigin::Command("unwrap_columns"), |tx| {
            let cols: Vec<BlockId> = tx.doc.children(columns_id).to_vec();
            let mut all_children = Vec::new();
            for col in cols {
                let count = tx.doc.children(col).len();
                all_children.extend(tx.remove(col, 0..count)?);
            }
            tx.remove_block(columns_id)?;
            if !all_children.is_empty() {
                tx.insert(root, index, all_children)?;
            }
            Ok(caret(first_leaf))
        })
    }

    /// Move `block` out of its column to directly after the owning `Columns` row.
    pub fn move_block_out_of_column(&mut self, block: BlockId) -> Result<bool, CommandError> {
        let Some((cols_id, _)) = self.columns_of_block(block) else {
            return Ok(false);
        };
        let Some((_, cols_ix)) = self.doc.index_in_parent(cols_id) else {
            return Ok(false);
        };
        self.move_blocks_to_target(&[block], BlockDropTarget::TopGap(cols_ix + 1))
    }

    /// Unified block drag-and-drop handler supporting top-level gaps, column gaps,
    /// side-by-side column creation (`BesideBlock`), and inserting a new column
    /// into an existing row (`ColumnSplit`).
    pub(crate) fn move_blocks_to_target(
        &mut self,
        blocks: &[BlockId],
        target: BlockDropTarget,
    ) -> Result<bool, CommandError> {
        let Some(&first) = blocks.first() else {
            return Ok(false);
        };
        let Some(&last) = blocks.last() else {
            return Ok(false);
        };
        let Some((src_parent, src_start)) = self.doc.index_in_parent(first) else {
            return Err(CommandError::Position(PositionError::UnknownBlock(first)));
        };
        let src_children = self.doc.children(src_parent);
        let src_end = src_start + blocks.len();
        if src_end > src_children.len() || src_children[src_start..src_end] != *blocks {
            return Err(CommandError::Unsupported("move non-contiguous blocks"));
        }
        let is_invalid_payload = blocks.iter().any(|id| {
            matches!(
                self.doc.kind(*id),
                Some(BlockKindData::FrontMatter { .. } | BlockKindData::FootnoteSection)
            )
        });
        if is_invalid_payload {
            return Ok(false);
        }
        let contains_columns = blocks
            .iter()
            .any(|id| matches!(self.doc.kind(*id), Some(BlockKindData::Columns)));

        match target {
            BlockDropTarget::TopGap(to) => {
                if src_parent == self.doc.root {
                    return self.move_blocks_to(blocks, to);
                }
                if !matches!(self.doc.kind(src_parent), Some(BlockKindData::Column { .. })) {
                    return Ok(false);
                }
                let root = self.doc.root;
                let root_children = self.doc.children(root);
                if to > root_children.len() {
                    return Ok(false);
                }
                if root_children
                    .iter()
                    .position(|id| self.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
                    .is_some_and(|sec| to > sec)
                {
                    return Ok(false);
                }
                if to == 0
                    && root_children
                        .first()
                        .and_then(|id| self.doc.kind(*id))
                        .is_some_and(|k| matches!(k, BlockKindData::FrontMatter { .. }))
                {
                    return Ok(false);
                }
                // Find a stable anchor block after `to` in `root` that survives normalization.
                let src_cols = self.doc.parent(src_parent);
                let src_col_empties = blocks.len() == src_children.len();
                let anchor_after = root_children.get(to).copied().and_then(|id| {
                    if Some(id) == src_cols && src_col_empties && self.doc.children(id).len() == 2 {
                        let remaining_col = self
                            .doc
                            .children(id)
                            .iter()
                            .copied()
                            .find(|&c| c != src_parent)?;
                        self.doc.children(remaining_col).first().copied()
                    } else {
                        Some(id)
                    }
                });
                let selection = BlockSelection::Blocks { anchor: first, head: last };
                self.transact(EditOrigin::Command("move_block_to"), |tx| {
                    let detached = tx.remove(src_parent, src_start..src_end)?;
                    tx.normalize()?;
                    let insert_at = anchor_after
                        .and_then(|id| tx.doc.index_in_parent(id).map(|(_, ix)| ix))
                        .unwrap_or_else(|| {
                            tx.doc
                                .children(root)
                                .iter()
                                .position(|id| tx.doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
                                .unwrap_or_else(|| tx.doc.children(root).len())
                        });
                    tx.insert(root, insert_at, detached)?;
                    Ok(Some(selection))
                })
            }
            BlockDropTarget::ColumnGap { column, index } => {
                if contains_columns
                    || !matches!(self.doc.kind(column), Some(BlockKindData::Column { .. }))
                {
                    return Ok(false);
                }
                let col_children = self.doc.children(column);
                if index > col_children.len() {
                    return Ok(false);
                }
                if src_parent == column && (src_start..=src_end).contains(&index) {
                    return Ok(false);
                }
                let anchor_after = col_children.get(index).copied();
                let selection = BlockSelection::Blocks { anchor: first, head: last };
                self.transact(EditOrigin::Command("move_to_column"), |tx| {
                    let detached = tx.remove(src_parent, src_start..src_end)?;
                    if tx.doc.get(column).is_some() {
                        let insert_at = anchor_after
                            .and_then(|id| {
                                tx.doc
                                    .index_in_parent(id)
                                    .filter(|(p, _)| *p == column)
                                    .map(|(_, ix)| ix)
                            })
                            .unwrap_or_else(|| tx.doc.children(column).len());
                        tx.insert(column, insert_at, detached)?;
                    }
                    Ok(Some(selection))
                })
            }
            BlockDropTarget::BesideBlock { block: target_block, after } => {
                if contains_columns || blocks.contains(&target_block) {
                    return Ok(false);
                }
                if self.doc.parent(target_block) != Some(self.doc.root) {
                    return Ok(false);
                }
                if matches!(
                    self.doc.kind(target_block),
                    Some(
                        BlockKindData::Columns
                            | BlockKindData::FrontMatter { .. }
                            | BlockKindData::FootnoteSection
                    )
                ) {
                    return Ok(false);
                }
                let root = self.doc.root;
                let selection = BlockSelection::Blocks { anchor: first, head: last };
                self.transact(EditOrigin::Command("create_columns"), |tx| {
                    let detached = tx.remove(src_parent, src_start..src_end)?;
                    tx.normalize()?;
                    let Some((p, target_ix)) = tx.doc.index_in_parent(target_block) else {
                        return Ok(None);
                    };
                    if p != root {
                        return Ok(None);
                    }
                    let target_detached = tx.remove_block(target_block)?;
                    let (left_children, right_children) = if after {
                        (vec![target_detached], detached)
                    } else {
                        (detached, vec![target_detached])
                    };
                    let left_col = DetachedBlock::container(
                        BlockKindData::Column { width: 500 },
                        left_children,
                    );
                    let right_col = DetachedBlock::container(
                        BlockKindData::Column { width: 500 },
                        right_children,
                    );
                    let cols = DetachedBlock::container(
                        BlockKindData::Columns,
                        vec![left_col, right_col],
                    );
                    tx.insert(root, target_ix, vec![cols])?;
                    Ok(Some(selection))
                })
            }
            BlockDropTarget::ColumnSplit { columns, index } => {
                if contains_columns
                    || !matches!(self.doc.kind(columns), Some(BlockKindData::Columns))
                {
                    return Ok(false);
                }
                let cols_children = self.doc.children(columns);
                if index > cols_children.len() {
                    return Ok(false);
                }
                let src_in_same_cols = self.doc.parent(src_parent) == Some(columns);
                let src_empties = blocks.len() == src_children.len();
                // Moving the sole content of a column to its own left/right edge is a no-op.
                if src_in_same_cols && src_empties {
                    if let Some((_, col_ix)) = self.doc.index_in_parent(src_parent)
                        && (col_ix..=col_ix + 1).contains(&index)
                    {
                        return Ok(false);
                    }
                } else if cols_children.len() >= super::kind::MAX_COLUMNS {
                    return Ok(false);
                }
                let anchor_col = cols_children.get(index).copied().filter(|&c| {
                    !(src_in_same_cols && src_empties && c == src_parent)
                });
                let new_count = if src_in_same_cols && src_empties {
                    cols_children.len()
                } else {
                    cols_children.len() + 1
                };
                let new_col_width = super::kind::COLUMN_WIDTH_TOTAL / new_count as u16;
                let selection = BlockSelection::Blocks { anchor: first, head: last };
                self.transact(EditOrigin::Command("split_column"), |tx| {
                    let detached = tx.remove(src_parent, src_start..src_end)?;
                    if src_in_same_cols && src_empties {
                        tx.remove_block(src_parent)?;
                    } else if !src_in_same_cols {
                        tx.normalize()?;
                    }
                    let insert_at = anchor_col
                        .and_then(|c| {
                            tx.doc
                                .index_in_parent(c)
                                .filter(|(p, _)| *p == columns)
                                .map(|(_, ix)| ix)
                        })
                        .unwrap_or_else(|| tx.doc.children(columns).len());
                    let new_col = DetachedBlock::container(
                        BlockKindData::Column {
                            width: new_col_width,
                        },
                        detached,
                    );
                    tx.insert(columns, insert_at, vec![new_col])?;
                    Ok(Some(selection))
                })
            }
            BlockDropTarget::ListGap { .. } => Ok(false),
        }
    }

    fn move_list_item_to_column_target(
        &mut self,
        item: BlockId,
        orig_ordered: bool,
        target: BlockDropTarget,
    ) -> Result<bool, CommandError> {
        let Some((orig_list, _)) = self.doc.index_in_parent(item) else {
            return Ok(false);
        };
        if self.doc.kind(orig_list) == Some(&BlockKindData::FootnoteSection) {
            return Ok(false);
        }
        let root = self.doc.root;
        match target {
            BlockDropTarget::ColumnGap { column, index } => {
                if !matches!(self.doc.kind(column), Some(BlockKindData::Column { .. })) {
                    return Ok(false);
                }
                let anchor_after = self.doc.children(column).get(index).copied();
                self.transact(EditOrigin::Command("move_list_item"), |tx| {
                    let detached = tx.remove_block(item)?;
                    let wrapped = DetachedBlock::container(
                        BlockKindData::List {
                            ordered: orig_ordered,
                            start: None,
                        },
                        vec![detached],
                    );
                    let insert_at = anchor_after
                        .and_then(|id| {
                            tx.doc
                                .index_in_parent(id)
                                .filter(|(p, _)| *p == column)
                                .map(|(_, ix)| ix)
                        })
                        .unwrap_or_else(|| tx.doc.children(column).len());
                    tx.insert(column, insert_at, vec![wrapped])?;
                    Ok(Some(BlockSelection::Blocks { anchor: item, head: item }))
                })
            }
            BlockDropTarget::BesideBlock { block: target_block, after } => {
                if self.doc.parent(target_block) != Some(root)
                    || matches!(
                        self.doc.kind(target_block),
                        Some(
                            BlockKindData::Columns
                                | BlockKindData::FrontMatter { .. }
                                | BlockKindData::FootnoteSection
                        )
                    )
                {
                    return Ok(false);
                }
                // Cannot wrap a single-item list beside itself.
                if target_block == orig_list && self.doc.children(orig_list).len() == 1 {
                    return Ok(false);
                }
                self.transact(EditOrigin::Command("create_columns"), |tx| {
                    let detached = tx.remove_block(item)?;
                    tx.normalize()?;
                    let Some((p, target_ix)) = tx.doc.index_in_parent(target_block) else {
                        return Ok(None);
                    };
                    if p != root {
                        return Ok(None);
                    }
                    let target_detached = tx.remove_block(target_block)?;
                    let wrapped = DetachedBlock::container(
                        BlockKindData::List {
                            ordered: orig_ordered,
                            start: None,
                        },
                        vec![detached],
                    );
                    let (left, right) = if after {
                        (vec![target_detached], vec![wrapped])
                    } else {
                        (vec![wrapped], vec![target_detached])
                    };
                    let cols = DetachedBlock::container(
                        BlockKindData::Columns,
                        vec![
                            DetachedBlock::container(BlockKindData::Column { width: 500 }, left),
                            DetachedBlock::container(BlockKindData::Column { width: 500 }, right),
                        ],
                    );
                    tx.insert(root, target_ix, vec![cols])?;
                    Ok(Some(BlockSelection::Blocks { anchor: item, head: item }))
                })
            }
            BlockDropTarget::ColumnSplit { columns, index } => {
                if !matches!(self.doc.kind(columns), Some(BlockKindData::Columns)) {
                    return Ok(false);
                }
                let cols_children = self.doc.children(columns);
                if index > cols_children.len() || cols_children.len() >= super::kind::MAX_COLUMNS {
                    return Ok(false);
                }
                let anchor_col = cols_children.get(index).copied();
                let new_col_width =
                    super::kind::COLUMN_WIDTH_TOTAL / (cols_children.len() + 1) as u16;
                self.transact(EditOrigin::Command("split_column"), |tx| {
                    let detached = tx.remove_block(item)?;
                    let wrapped = DetachedBlock::container(
                        BlockKindData::List {
                            ordered: orig_ordered,
                            start: None,
                        },
                        vec![detached],
                    );
                    let insert_at = anchor_col
                        .and_then(|c| {
                            tx.doc
                                .index_in_parent(c)
                                .filter(|(p, _)| *p == columns)
                                .map(|(_, ix)| ix)
                        })
                        .unwrap_or_else(|| tx.doc.children(columns).len());
                    let new_col = DetachedBlock::container(
                        BlockKindData::Column {
                            width: new_col_width,
                        },
                        vec![wrapped],
                    );
                    tx.insert(columns, insert_at, vec![new_col])?;
                    Ok(Some(BlockSelection::Blocks { anchor: item, head: item }))
                })
            }
            _ => Ok(false),
        }
    }
}
