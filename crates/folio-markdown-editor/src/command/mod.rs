//! Document-level editing commands on [BlockEditorModel].

mod blocks;
mod columns_move;
mod delete_split;
mod text_marks;

pub(crate) use blocks::{actionable_block_for_leaf_in_doc, block_turn_target_in_doc};
use blocks::*;
use delete_split::*;
use crate::{document, html_table, import, inline, kind, math, table};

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
    /// Insert a table that supports merged cells from creation.
    InsertHtmlTable { rows: usize, cols: usize },
    MergeHtmlCells,
    SplitHtmlCell,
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
    TablePasteMismatch,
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
            EditorCommand::InsertTable { rows, cols } => self.insert_table(rows, cols, false),
            EditorCommand::InsertHtmlTable { rows, cols } => self.insert_table(rows, cols, true),
            EditorCommand::MergeHtmlCells => self.merge_html_cells(),
            EditorCommand::SplitHtmlCell => self.split_html_cell(),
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
}
