//! Multi-column container commands and cross-container block/list-item drag moves.

use super::*;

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

    pub(super) fn move_list_item_to_column_target(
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