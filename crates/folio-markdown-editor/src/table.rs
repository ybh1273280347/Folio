//! Table cell editing (Phase 4c): cell navigation, `BlockSelection::Cells`,
//! and row/column commands. Cells are ordinary inline leaves; a table is
//! `Table > TableRow > TableCell`, the first row being the header.

use super::{
    command::CommandError,
    document::{BlockContent, EditorDocument},
    editor::BlockEditorModel,
    id::BlockId,
    inline::InlineText,
    kind::BlockKindData,
    position::{BlockPosition, PositionError},
    selection::BlockSelection,
    step::DetachedBlock,
    transaction::EditOrigin,
};
use gpui_kit::base::text::editor_host::ColumnAlign;

/// A table's cells as rows.
pub(crate) fn grid(doc: &EditorDocument, table: BlockId) -> Vec<Vec<BlockId>> {
    doc.children(table)
        .iter()
        .map(|row| doc.children(*row).to_vec())
        .collect()
}

pub(crate) fn table_of(doc: &EditorDocument, cell: BlockId) -> Option<BlockId> {
    if !doc.kind(cell).is_some_and(BlockKindData::is_table_cell) {
        return None;
    }
    doc.path(cell)
        .into_iter()
        .rev()
        .find(|id| doc.kind(*id).is_some_and(BlockKindData::is_table))
}

/// `(row, column)` of a cell in its table's grid.
pub(crate) fn cell_coords(
    doc: &EditorDocument,
    table: BlockId,
    cell: BlockId,
) -> Option<(usize, usize)> {
    if matches!(doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
        return super::html_table_model::Grid::new(doc, table).cells.iter().find(|entry| entry.id == cell)
            .map(|entry| (entry.rows.start, entry.columns.start));
    }
    grid(doc, table)
        .iter()
        .enumerate()
        .find_map(|(r, row)| row.iter().position(|c| *c == cell).map(|c| (r, c)))
}

fn empty_cell() -> DetachedBlock {
    DetachedBlock::leaf(
        BlockKindData::TableCell,
        BlockContent::Inline(InlineText::new()),
    )
}

fn empty_row(cols: usize) -> DetachedBlock {
    DetachedBlock::container(
        BlockKindData::TableRow,
        (0..cols).map(|_| empty_cell()).collect(),
    )
}

fn aligns(doc: &EditorDocument, table: BlockId) -> Vec<ColumnAlign> {
    match doc.kind(table) {
        Some(BlockKindData::Table { aligns }) => aligns.clone(),
        _ => Vec::new(),
    }
}

/// Which table edit to make at the caret's cell, or across the rows and
/// columns of a cell selection (D20).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TableEdit {
    /// Insert an empty row above the topmost selected row.
    AddRowAbove,
    /// Insert an empty row below the bottommost selected row.
    AddRowBelow,
    /// Remove the selected row(s); removing every row removes the table.
    RemoveRow,
    /// Insert an empty column left of the leftmost selected column.
    AddColumnLeft,
    /// Insert an empty column right of the rightmost selected column.
    AddColumnRight,
    /// Remove the selected column(s); removing every column removes the table.
    RemoveColumn,
    /// Set the alignment of the selected column(s).
    SetColumnAlign(ColumnAlign),
}

/// A table row or column, as a grip names it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TableLine {
    Row(usize),
    Column(usize),
}

impl BlockEditorModel {
    /// The cell holding the caret / selection head, and its table.
    pub(crate) fn current_cell(&self) -> Option<(BlockId, BlockId)> {
        let cell = match self.selection() {
            BlockSelection::Text { head, .. } => head.block,
            BlockSelection::Cells { head, .. } => *head,
            BlockSelection::Blocks { .. } => return None,
        };
        Some((table_of(&self.doc, cell)?, cell))
    }

    pub(crate) fn html_cells_selected(&self) -> bool {
        matches!(self.selection(), BlockSelection::Cells { head, .. }
            if matches!(self.doc.kind(*head), Some(BlockKindData::HtmlTableCell(_))))
    }

    /// The cells of a `BlockSelection::Cells` rectangle, row by row.
    pub fn selected_cells(&self) -> Option<Vec<Vec<BlockId>>> {
        let BlockSelection::Cells { anchor, head } = self.selection() else {
            return None;
        };
        let table = table_of(&self.doc, *anchor)?;
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            let grid = super::html_table_model::Grid::new(&self.doc, table);
            let (rows, cols) = grid.rectangle(*anchor, *head)?;
            let mut selected = vec![Vec::new(); rows.len()];
            for cell in grid.cells {
                if rows.contains(&cell.rows.start) && cols.contains(&cell.columns.start) {
                    selected[cell.rows.start - rows.start].push(cell.id);
                }
            }
            return Some(selected);
        }
        let (ar, ac) = cell_coords(&self.doc, table, *anchor)?;
        let (hr, hc) = cell_coords(&self.doc, table, *head)?;
        let grid = grid(&self.doc, table);
        Some(
            (ar.min(hr)..=ar.max(hr))
                .map(|r| {
                    (ac.min(hc)..=ac.max(hc))
                        .filter_map(|c| grid[r].get(c).copied())
                        .collect()
                })
                .collect(),
        )
    }

    /// Clear the contents of the selected cells (one undo step); the caret
    /// goes to the first of them.
    pub(crate) fn clear_cells(&mut self, origin: EditOrigin) -> Result<bool, CommandError> {
        let Some(cells) = self.selected_cells() else {
            return Ok(false);
        };
        let first = cells.first().and_then(|r| r.first()).copied();
        self.transact(origin, |tx| {
            for cell in cells.iter().flatten() {
                let len = tx.doc.leaf_len(*cell).unwrap_or(0);
                if len > 0 {
                    tx.replace_text(*cell, 0..len, InlineText::new())?;
                }
            }
            Ok(first.map(|c| BlockSelection::caret(BlockPosition::new(c, 0))))
        })?;
        if let Some(first) = first {
            // A no-op transaction leaves the selection: collapse it anyway.
            let _ = self.set_selection(BlockSelection::caret(BlockPosition::new(first, 0)));
        }
        Ok(true)
    }

    /// Preserve the source format and the merged cells of a copied region.
    pub(crate) fn cells_markdown(&self) -> Option<String> {
        let cells = self.selected_cells()?;
        let (table, _) = self.current_cell()?;
        if let Some(BlockKindData::HtmlTable(source)) = self.doc.kind(table) {
            let (_, rows, cols) = self.table_span()?;
            if rows.clone().count() == self.doc.children(table).len()
                && cols.count() == super::html_table_model::Grid::new(&self.doc, table).columns
            {
                return Some(super::html_table_model::write(&self.doc, table, source));
            }
            return Some(super::html_table_model::write_region(&self.doc, table, source, Some((*rows.start(), &cells))));
        }
        let cell_text = |id: &BlockId| {
            let inline = self.doc.inline(*id).cloned().unwrap_or_default();
            super::serialize::inline_markdown(&inline)
        };
        let mut out = String::new();
        for (r, row) in cells.iter().enumerate() {
            let line: Vec<String> = row.iter().map(cell_text).collect();
            out.push_str(&format!("| {} |\n", line.join(" | ")));
            if r == 0 {
                let sep: Vec<&str> = row.iter().map(|_| "---").collect();
                out.push_str(&format!("| {} |\n", sep.join(" | ")));
            }
        }
        Some(out.trim_end().to_string())
    }

    /// Tab / Shift+Tab in a cell: move to the next / previous cell (all of
    /// its text selected, like spreadsheets do). Tab in the last cell adds
    /// a row. Returns `false` when the caret is not in a cell.
    pub(crate) fn tab_cell(&mut self, back: bool) -> Result<bool, CommandError> {
        let Some((table, cell)) = self.current_cell() else {
            return Ok(false);
        };
        let cells: Vec<BlockId> = grid(&self.doc, table).into_iter().flatten().collect();
        let Some(ix) = cells.iter().position(|c| *c == cell) else {
            return Ok(false);
        };
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            if !back && ix + 1 == cells.len() {
                let last = self.doc.children(table).len() - 1;
                return self.edit_html_table(table, TableLine::Row(last), TableEdit::AddRowBelow);
            }
            if back && ix == 0 {
                let leaves = self.doc.walk_leaves();
                if let Some(previous) = leaves.iter().position(|id| *id == cell).and_then(|at| at.checked_sub(1)) {
                    let previous = leaves[previous];
                    let len = self.doc.leaf_len(previous).expect("previous leaf");
                    self.set_selection(BlockSelection::caret(BlockPosition::new(previous, len)))?;
                } else {
                    let (parent, index) = self.doc.index_in_parent(table).expect("HTML table parent");
                    let paragraph = empty_paragraph();
                    let id = paragraph.id;
                    self.transact(EditOrigin::Command("html_table_exit"), |tx| {
                        tx.insert(parent, index, vec![paragraph])?;
                        Ok(Some(BlockSelection::caret(BlockPosition::new(id, 0))))
                    })?;
                }
                return Ok(true);
            }
        }
        let target = if back {
            match ix.checked_sub(1) {
                Some(i) => cells[i],
                None => return Ok(true),
            }
        } else if let Some(next) = cells.get(ix + 1) {
            *next
        } else {
            let cols = self
                .doc
                .children(*self.doc.children(table).last().unwrap_or(&table))
                .len();
            let row = empty_row(cols.max(1));
            let first = match &row.content {
                super::step::DetachedContent::Children(c) => c[0].id,
                _ => unreachable!(),
            };
            let rows = self.doc.children(table).len();
            self.transact(EditOrigin::Command("table_add_row"), |tx| {
                tx.insert(table, rows, vec![row])?;
                Ok(Some(BlockSelection::caret(BlockPosition::new(first, 0))))
            })?;
            return Ok(true);
        };
        let len = self.doc.leaf_len(target).unwrap_or(0);
        self.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(target, 0),
            head: BlockPosition::new(target, len),
        })?;
        Ok(true)
    }

    /// Insert an empty `rows` × `cols` table (header row included) after the
    /// caret's top-level-sibling block, with the caret in its first cell.
    pub(crate) fn insert_table(&mut self, rows: usize, cols: usize, html: bool) -> Result<bool, CommandError> {
        let pos = self
            .caret()
            .ok_or(CommandError::Unsupported("block selection"))?;
        if table_of(&self.doc, pos.block).is_some() {
            return Err(CommandError::Unsupported("table inside a table"));
        }
        let (rows, cols) = (rows.max(1), cols.max(1));
        let table = if html {
            let header = "<th></th>".repeat(cols);
            let body = format!("<tr>{}</tr>", "<td></td>".repeat(cols)).repeat(rows - 1);
            let source = format!("<table><tr>{header}</tr>{body}</table>");
            super::import::import_markdown_blocks(&source, self.doc.extensions.clone())
                .expect("generated HTML table")
                .remove(0)
        } else {
            DetachedBlock::container(
                BlockKindData::Table {
                    aligns: vec![ColumnAlign::default(); cols],
                },
                (0..rows).map(|_| empty_row(cols)).collect(),
            )
        };
        let mut ids = Vec::new();
        table.ids(&mut ids);
        let first = ids[2];
        let empty = self.doc.leaf_len(pos.block) == Some(0)
            && self.doc.kind(pos.block) == Some(&BlockKindData::Paragraph);
        self.transact(EditOrigin::Command("insert_table"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(pos.block)
                .ok_or(PositionError::UnknownBlock(pos.block))?;
            tx.insert(parent, index + 1, vec![table])?;
            // An empty paragraph is replaced by the table.
            if empty {
                tx.remove_block(pos.block)?;
            }
            Ok(Some(BlockSelection::caret(BlockPosition::new(first, 0))))
        })?;
        Ok(true)
    }

    /// The table and the rows / columns the selection spans: the cell
    /// rectangle of a cell selection, or the caret's cell.
    pub(crate) fn table_span(
        &self,
    ) -> Option<(
        BlockId,
        std::ops::RangeInclusive<usize>,
        std::ops::RangeInclusive<usize>,
    )> {
        let (table, head) = self.current_cell()?;
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            let grid = super::html_table_model::Grid::new(&self.doc, table);
            let anchor = match self.selection() {
                BlockSelection::Cells { anchor, .. } => *anchor,
                _ => head,
            };
            let (rows, cols) = grid.rectangle(anchor, head)?;
            return Some((table, rows.start..=rows.end - 1, cols.start..=cols.end - 1));
        }
        let (hr, hc) = cell_coords(&self.doc, table, head)?;
        let (ar, ac) = match self.selection() {
            BlockSelection::Cells { anchor, .. } => cell_coords(&self.doc, table, *anchor)?,
            BlockSelection::Text { anchor, .. } if anchor.block == head => (hr, hc),
            BlockSelection::Text { anchor, .. } => {
                cell_coords(&self.doc, table, anchor.block).unwrap_or((hr, hc))
            }
            BlockSelection::Blocks { .. } => return None,
        };
        Some((table, ar.min(hr)..=ar.max(hr), ac.min(hc)..=ac.max(hc)))
    }

    /// Whether the selection is whole column(s): a cell selection over
    /// every row of its table.
    pub fn whole_columns_selected(&self) -> bool {
        matches!(self.selection(), BlockSelection::Cells { .. })
            && self.table_span().is_some_and(|(table, rows, _)| {
                *rows.start() == 0 && *rows.end() + 1 == self.doc.children(table).len()
            })
    }

    /// The alignment of the column holding the selection head.
    pub fn column_align_at_caret(&self) -> Option<ColumnAlign> {
        let (table, _, cols) = self.table_span()?;
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            return self.html_column_align(table, *cols.start());
        }
        Some(
            aligns(&self.doc, table)
                .get(*cols.start())
                .copied()
                .unwrap_or_default(),
        )
    }

    /// Select a whole row or column of `table` as `BlockSelection::Cells`.
    pub fn select_table_line(
        &mut self,
        table: BlockId,
        line: TableLine,
    ) -> Result<bool, CommandError> {
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            let grid = super::html_table_model::Grid::new(&self.doc, table);
            let mut selected = grid.cells.iter().filter(|cell| match line {
                TableLine::Row(r) => cell.rows.contains(&r),
                TableLine::Column(c) => cell.columns.contains(&c),
            });
            let Some(first) = selected.next() else { return Ok(false) };
            let last = selected.next_back().unwrap_or(first);
            self.set_selection(BlockSelection::Cells { anchor: first.id, head: last.id })?;
            return Ok(true);
        }
        let grid = grid(&self.doc, table);
        let (anchor, head) = match line {
            TableLine::Row(r) => {
                let Some(row) = grid.get(r) else {
                    return Ok(false);
                };
                match (row.first(), row.last()) {
                    (Some(a), Some(h)) => (*a, *h),
                    _ => return Ok(false),
                }
            }
            TableLine::Column(c) => {
                let (Some(a), Some(h)) = (
                    grid.first().and_then(|r| r.get(c)),
                    grid.last().and_then(|r| r.get(c)),
                ) else {
                    return Ok(false);
                };
                (*a, *h)
            }
        };
        self.set_selection(BlockSelection::Cells { anchor, head })?;
        Ok(true)
    }

    /// Add or remove rows or columns, or align columns, at the caret's cell
    /// or across the cell selection (one undo step). Removing every row or
    /// every column removes the table.
    pub(crate) fn edit_table(&mut self, edit: TableEdit) -> Result<bool, CommandError> {
        let Some((table, rsel, csel)) = self.table_span() else {
            return Err(CommandError::Unsupported("caret is not in a table"));
        };
        let (r0, r1, c0, c1) = (*rsel.start(), *rsel.end(), *csel.start(), *csel.end());
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            let line = match edit {
                TableEdit::AddRowAbove | TableEdit::RemoveRow => TableLine::Row(r0),
                TableEdit::AddRowBelow => TableLine::Row(r1),
                TableEdit::AddColumnLeft | TableEdit::RemoveColumn => TableLine::Column(c0),
                TableEdit::AddColumnRight => TableLine::Column(c1),
                TableEdit::SetColumnAlign(align) => return self.align_html_columns(table, c0..c1 + 1, align),
            };
            let count = match (self.selection(), edit) {
                (BlockSelection::Cells { .. }, TableEdit::RemoveRow) => rsel.count(),
                (BlockSelection::Cells { .. }, TableEdit::RemoveColumn) => csel.count(),
                _ => 1,
            };
            return self.edit_html_lines(table, line, edit, count);
        }
        let grid = grid(&self.doc, table);
        let rows = grid.len();
        let cols = grid.iter().map(Vec::len).max().unwrap_or(0);
        let row_ids = self.doc.children(table).to_vec();
        let mut aligns = aligns(&self.doc, table);
        aligns.resize(cols, ColumnAlign::default());
        let remove_table = matches!(edit, TableEdit::RemoveRow if r0 == 0 && r1 + 1 >= rows)
            || matches!(edit, TableEdit::RemoveColumn if c0 == 0 && c1 + 1 >= cols);
        if remove_table {
            self.set_selection(BlockSelection::Blocks {
                anchor: table,
                head: table,
            })?;
            return self.run(super::command::EditorCommand::DeleteSelection);
        }
        let r = r0;
        let c = c0;
        let cell_at = |row: usize, col: usize| -> BlockId {
            let row = &grid[row.min(rows - 1)];
            row[col.min(row.len().saturating_sub(1))]
        };
        self.transact(EditOrigin::Command("table_edit"), |tx| {
            let caret_cell = match edit {
                TableEdit::AddRowAbove | TableEdit::AddRowBelow => {
                    let at = if edit == TableEdit::AddRowBelow {
                        r1 + 1
                    } else {
                        r0
                    };
                    let row = empty_row(cols);
                    let mut ids = Vec::new();
                    row.ids(&mut ids);
                    tx.insert(table, at, vec![row])?;
                    ids[1 + c.min(cols - 1)]
                }
                TableEdit::RemoveRow => {
                    tx.remove(table, r0..r1 + 1)?;
                    if r1 + 1 < rows {
                        cell_at(r1 + 1, c)
                    } else {
                        cell_at(r0 - 1, c)
                    }
                }
                TableEdit::AddColumnLeft | TableEdit::AddColumnRight => {
                    let at = if edit == TableEdit::AddColumnRight {
                        c1 + 1
                    } else {
                        c0
                    };
                    let mut caret_cell = cell_at(r, c);
                    for (ri, row) in row_ids.iter().enumerate() {
                        let new = empty_cell();
                        if ri == r {
                            caret_cell = new.id;
                        }
                        let at = at.min(tx.doc.children(*row).len());
                        tx.insert(*row, at, vec![new])?;
                    }
                    aligns.insert(at.min(aligns.len()), ColumnAlign::default());
                    tx.set_kind(
                        table,
                        BlockKindData::Table {
                            aligns: aligns.clone(),
                        },
                    )?;
                    caret_cell
                }
                TableEdit::RemoveColumn => {
                    for row in &row_ids {
                        let len = tx.doc.children(*row).len();
                        if c0 < len {
                            tx.remove(*row, c0..(c1 + 1).min(len))?;
                        }
                    }
                    aligns.drain(c0..(c1 + 1).min(aligns.len()));
                    tx.set_kind(
                        table,
                        BlockKindData::Table {
                            aligns: aligns.clone(),
                        },
                    )?;
                    if c1 + 1 < cols {
                        cell_at(r, c1 + 1)
                    } else {
                        cell_at(r, c0 - 1)
                    }
                }
                TableEdit::SetColumnAlign(align) => {
                    for a in &mut aligns[c0..=c1.min(cols - 1)] {
                        *a = align;
                    }
                    tx.set_kind(
                        table,
                        BlockKindData::Table {
                            aligns: aligns.clone(),
                        },
                    )?;
                    // Keep the selection (a column stays selected).
                    return Ok(None);
                }
            };
            Ok(Some(BlockSelection::caret(BlockPosition::new(
                caret_cell, 0,
            ))))
        })?;
        Ok(true)
    }

    /// Insert an empty row at `at` (`0..=rows`) in `table` in one undo step.
    pub fn insert_table_row_at(
        &mut self,
        table: BlockId,
        at: usize,
    ) -> Result<bool, CommandError> {
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            let rows = self.doc.children(table).len();
            if rows == 0 {
                return Ok(false);
            }
            let (line, edit) = if at >= rows {
                (TableLine::Row(rows - 1), TableEdit::AddRowBelow)
            } else {
                (TableLine::Row(at), TableEdit::AddRowAbove)
            };
            return self.edit_html_table(table, line, edit);
        }
        let grid = grid(&self.doc, table);
        let rows = grid.len();
        let cols = grid.iter().map(Vec::len).max().unwrap_or(0);
        if rows == 0 || cols == 0 {
            return Ok(false);
        }
        let at = at.min(rows);
        self.transact(EditOrigin::Command("table_insert_row"), |tx| {
            let row = empty_row(cols);
            let mut ids = Vec::new();
            row.ids(&mut ids);
            tx.insert(table, at, vec![row])?;
            let caret_cell = ids[1];
            Ok(Some(BlockSelection::caret(BlockPosition::new(caret_cell, 0))))
        })?;
        Ok(true)
    }

    /// Insert an empty column at `at` (`0..=cols`) in `table` in one undo step.
    pub fn insert_table_column_at(
        &mut self,
        table: BlockId,
        at: usize,
    ) -> Result<bool, CommandError> {
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            let cols = grid(&self.doc, table).iter().map(Vec::len).max().unwrap_or(0);
            if cols == 0 {
                return Ok(false);
            }
            let (line, edit) = if at >= cols {
                (TableLine::Column(cols - 1), TableEdit::AddColumnRight)
            } else {
                (TableLine::Column(at), TableEdit::AddColumnLeft)
            };
            return self.edit_html_table(table, line, edit);
        }
        let grid = grid(&self.doc, table);
        let cols = grid.iter().map(Vec::len).max().unwrap_or(0);
        let row_ids = self.doc.children(table).to_vec();
        if row_ids.is_empty() || cols == 0 {
            return Ok(false);
        }
        let at = at.min(cols);
        let mut aligns = aligns(&self.doc, table);
        aligns.resize(cols, ColumnAlign::default());
        self.transact(EditOrigin::Command("table_insert_column"), |tx| {
            let mut caret_cell = None;
            for (ri, row) in row_ids.iter().enumerate() {
                let new = empty_cell();
                if ri == 0 {
                    caret_cell = Some(new.id);
                }
                let idx = at.min(tx.doc.children(*row).len());
                tx.insert(*row, idx, vec![new])?;
            }
            aligns.insert(at.min(aligns.len()), ColumnAlign::default());
            tx.set_kind(table, BlockKindData::Table { aligns: aligns.clone() })?;
            Ok(caret_cell.map(|c| BlockSelection::caret(BlockPosition::new(c, 0))))
        })?;
        Ok(true)
    }

    /// Move row `from` to drop boundary `slot` (`0..=rows`) in one undo step.
    pub fn move_table_row(
        &mut self,
        table: BlockId,
        from: usize,
        slot: usize,
    ) -> Result<bool, CommandError> {
        if !self.doc.kind(table).is_some_and(BlockKindData::is_table) {
            return Ok(false);
        }
        let row_ids = self.doc.children(table).to_vec();
        let rows = row_ids.len();
        if from >= rows || slot > rows {
            return Ok(false);
        }
        let target = if slot > from { slot - 1 } else { slot };
        if target == from || target >= rows {
            return Ok(false);
        }
        let moved_row = row_ids[from];
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_)))
            && !self.html_row_movable(table, from, slot)
        {
            return Ok(false);
        }
        let caret_in_table = self
            .current_cell()
            .is_some_and(|(t, _)| t == table);
        let first_cell = self.doc.children(moved_row).first().copied();
        self.transact(EditOrigin::Command("table_move_row"), |tx| {
            tx.move_block(moved_row, table, target)?;
            if caret_in_table && let Some(cell) = first_cell {
                Ok(Some(BlockSelection::caret(BlockPosition::new(cell, 0))))
            } else {
                Ok(None)
            }
        })?;
        Ok(true)
    }

    /// Move column `from` to drop boundary `slot` (`0..=cols`) in one undo step.
    pub fn move_table_column(
        &mut self,
        table: BlockId,
        from: usize,
        slot: usize,
    ) -> Result<bool, CommandError> {
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            return self.move_html_column(table, from, slot);
        }
        if !matches!(self.doc.kind(table), Some(BlockKindData::Table { .. })) {
            return Ok(false);
        }
        let g = grid(&self.doc, table);
        let cols = g.iter().map(Vec::len).max().unwrap_or(0);
        let row_ids = self.doc.children(table).to_vec();
        if from >= cols || slot > cols || row_ids.is_empty() {
            return Ok(false);
        }
        let target = if slot > from { slot - 1 } else { slot };
        if target == from || target >= cols {
            return Ok(false);
        }
        let mut aligns = aligns(&self.doc, table);
        aligns.resize(cols, ColumnAlign::default());
        let caret_in_table = self
            .current_cell()
            .is_some_and(|(t, _)| t == table);
        let first_cell = g.first().and_then(|r| r.get(from).copied());
        self.transact(EditOrigin::Command("table_move_column"), |tx| {
            for row in &row_ids {
                let children = tx.doc.children(*row);
                if from < children.len() {
                    let cell_id = children[from];
                    let clamped_target = target.min(children.len() - 1);
                    tx.move_block(cell_id, *row, clamped_target)?;
                }
            }
            let moved_align = aligns.remove(from);
            aligns.insert(target.min(aligns.len()), moved_align);
            tx.set_kind(table, BlockKindData::Table { aligns: aligns.clone() })?;
            if caret_in_table && let Some(cell) = first_cell {
                Ok(Some(BlockSelection::caret(BlockPosition::new(cell, 0))))
            } else {
                Ok(None)
            }
        })?;
        Ok(true)
    }

    /// Delete body row `row` (`row > 0`) directly without selecting text.
    pub fn remove_table_row(
        &mut self,
        table: BlockId,
        row: usize,
    ) -> Result<bool, CommandError> {
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            return self.edit_html_table(table, TableLine::Row(row), TableEdit::RemoveRow);
        }
        if !matches!(self.doc.kind(table), Some(BlockKindData::Table { .. })) {
            return Ok(false);
        }
        let g = grid(&self.doc, table);
        let rows = g.len();
        if row == 0 || row >= rows {
            return Ok(false);
        }
        let fallback_cell = if row + 1 < rows {
            g[row + 1].first().copied()
        } else {
            g[row - 1].first().copied()
        };
        let removed_cells = &g[row];
        let selection_in_removed = self
            .current_cell()
            .is_some_and(|(_, cell)| removed_cells.contains(&cell));
        self.transact(EditOrigin::Command("table_remove_row"), |tx| {
            tx.remove(table, row..row + 1)?;
            if selection_in_removed && let Some(cell) = fallback_cell {
                Ok(Some(BlockSelection::caret(BlockPosition::new(cell, 0))))
            } else {
                Ok(None)
            }
        })?;
        Ok(true)
    }

    /// Delete column `col` directly without selecting text. Deleting the last
    /// remaining column removes the table cleanly.
    pub fn remove_table_column(
        &mut self,
        table: BlockId,
        col: usize,
    ) -> Result<bool, CommandError> {
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            return self.edit_html_table(table, TableLine::Column(col), TableEdit::RemoveColumn);
        }
        if !matches!(self.doc.kind(table), Some(BlockKindData::Table { .. })) {
            return Ok(false);
        }
        let g = grid(&self.doc, table);
        let cols = g.iter().map(Vec::len).max().unwrap_or(0);
        let row_ids = self.doc.children(table).to_vec();
        if cols == 0 || col >= cols {
            return Ok(false);
        }
        if cols == 1 {
            self.set_selection(BlockSelection::Blocks {
                anchor: table,
                head: table,
            })?;
            return self.run(super::command::EditorCommand::DeleteSelection);
        }
        let mut aligns = aligns(&self.doc, table);
        aligns.resize(cols, ColumnAlign::default());
        let selection_in_removed = self
            .current_cell()
            .is_some_and(|(t, cell)| {
                t == table && g.iter().any(|r| r.get(col) == Some(&cell))
            });
        let fallback_cell = g
            .first()
            .and_then(|r| {
                if col + 1 < r.len() {
                    r.get(col + 1).copied()
                } else {
                    r.get(col.saturating_sub(1)).copied()
                }
            });
        self.transact(EditOrigin::Command("table_remove_column"), |tx| {
            for row in &row_ids {
                let len = tx.doc.children(*row).len();
                if col < len {
                    tx.remove(*row, col..col + 1)?;
                }
            }
            if col < aligns.len() {
                aligns.remove(col);
            }
            tx.set_kind(table, BlockKindData::Table { aligns: aligns.clone() })?;
            if selection_in_removed && let Some(cell) = fallback_cell {
                Ok(Some(BlockSelection::caret(BlockPosition::new(cell, 0))))
            } else {
                Ok(None)
            }
        })?;
        Ok(true)
    }

    /// Set column `col`'s alignment directly without changing caret or selection.
    pub fn set_table_column_align(
        &mut self,
        table: BlockId,
        col: usize,
        align: ColumnAlign,
    ) -> Result<bool, CommandError> {
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            return self.align_html_columns(table, col..col + 1, align);
        }
        if !matches!(self.doc.kind(table), Some(BlockKindData::Table { .. })) {
            return Ok(false);
        }
        let cols = grid(&self.doc, table)
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0);
        if col >= cols {
            return Ok(false);
        }
        let mut aligns = aligns(&self.doc, table);
        aligns.resize(cols, ColumnAlign::default());
        if aligns[col] == align {
            return Ok(false);
        }
        aligns[col] = align;
        self.transact(EditOrigin::Command("table_align_column"), |tx| {
            tx.set_kind(table, BlockKindData::Table { aligns: aligns.clone() })?;
            Ok(None)
        })?;
        Ok(true)
    }

    /// Enter in a cell (D13). Returns `false` when the caret is not in a
    /// cell. Each branch is one undo step:
    /// - a body row whose cells are all empty: remove it and leave the
    ///   table to a new paragraph after it;
    /// - the last row: append an empty row, caret in its first cell;
    /// - any other row: the same column of the next row.
    pub(crate) fn table_enter(&mut self) -> Result<bool, CommandError> {
        let Some((table, cell)) = self.current_cell() else {
            return Ok(false);
        };
        if matches!(self.doc.kind(table), Some(BlockKindData::HtmlTable(_))) {
            let grid = super::html_table_model::Grid::new(&self.doc, table);
            if let Some(next) = grid.neighbour(cell, true, true) {
                self.set_selection(BlockSelection::caret(BlockPosition::new(next, 0)))?;
                return Ok(true);
            }
            return self.edit_html_table(table, TableLine::Row(grid.rows.len() - 1), TableEdit::AddRowBelow);
        }
        let Some((r, c)) = cell_coords(&self.doc, table, cell) else {
            return Ok(false);
        };
        let grid = grid(&self.doc, table);
        let row_empty = grid[r]
            .iter()
            .all(|id| self.doc.leaf_len(*id).unwrap_or(0) == 0);
        if r > 0 && row_empty {
            let para = empty_paragraph();
            let target = para.id;
            self.transact(EditOrigin::Command("table_exit_row"), |tx| {
                tx.remove(table, r..r + 1)?;
                let (parent, index) = tx
                    .doc
                    .index_in_parent(table)
                    .ok_or(PositionError::UnknownBlock(table))?;
                tx.insert(parent, index + 1, vec![para])?;
                Ok(Some(BlockSelection::caret(BlockPosition::new(target, 0))))
            })?;
            return Ok(true);
        }
        if r + 1 == grid.len() {
            let cols = grid.iter().map(Vec::len).max().unwrap_or(1).max(1);
            let row = empty_row(cols);
            let mut ids = Vec::new();
            row.ids(&mut ids);
            let first = ids[1];
            let rows = grid.len();
            self.transact(EditOrigin::Command("table_add_row"), |tx| {
                tx.insert(table, rows, vec![row])?;
                Ok(Some(BlockSelection::caret(BlockPosition::new(first, 0))))
            })?;
            return Ok(true);
        }
        let next = &grid[r + 1];
        let target = next[c.min(next.len().saturating_sub(1))];
        self.set_selection(BlockSelection::caret(BlockPosition::new(target, 0)))?;
        Ok(true)
    }

    /// Shift+Enter in a cell: a soft line break (`<br>` in Markdown).
    pub(crate) fn cell_soft_break(&mut self) -> Result<bool, CommandError> {
        let Some((_, cell)) = self.current_cell() else {
            return Ok(false);
        };
        let BlockSelection::Text { anchor, head } = self.selection().clone() else {
            return Ok(false);
        };
        if anchor.block != cell || head.block != cell {
            return Ok(false);
        }
        let (lo, hi) = (
            anchor.offset.min(head.offset),
            anchor.offset.max(head.offset),
        );
        let marks = self
            .doc
            .inline(cell)
            .and_then(|i| i.mark_before(lo).cloned())
            .unwrap_or_default();
        self.transact(EditOrigin::Command("cell_soft_break"), |tx| {
            tx.replace_text(cell, lo..hi, InlineText::plain("\n", marks))?;
            Ok(Some(BlockSelection::caret(BlockPosition::new(
                cell,
                lo + 1,
            ))))
        })?;
        Ok(true)
    }

    /// Down past the last row or Cmd/Ctrl+Enter: the caret goes to the
    /// text block after the table, creating an empty paragraph (one undo
    /// step) when there is none. Returns `false` outside a table.
    pub(crate) fn exit_table(&mut self) -> Result<bool, CommandError> {
        let Some((table, _)) = self.current_cell() else {
            return Ok(false);
        };
        let Some((parent, index)) = self.doc.index_in_parent(table) else {
            return Ok(false);
        };
        if let Some(next) = self.doc.children(parent).get(index + 1).copied()
            && self.doc.inline(next).is_some()
        {
            self.set_selection(BlockSelection::caret(BlockPosition::new(next, 0)))?;
            return Ok(true);
        }
        let para = empty_paragraph();
        let target = para.id;
        self.transact(EditOrigin::Command("table_exit"), |tx| {
            tx.insert(parent, index + 1, vec![para])?;
            Ok(Some(BlockSelection::caret(BlockPosition::new(target, 0))))
        })?;
        Ok(true)
    }

    /// Up past the first row of a table: move to the end of the text leaf
    /// before the table, creating an empty paragraph (one undo step) when
    /// the table is the first child of its parent.
    pub(crate) fn exit_table_above(&mut self) -> Result<bool, CommandError> {
        let Some((table, _)) = self.current_cell() else {
            return Ok(false);
        };
        let Some((parent, index)) = self.doc.index_in_parent(table) else {
            return Ok(false);
        };
        if index > 0 {
            let prev = self.doc.children(parent)[index - 1];
            let leaves = self.doc.walk_leaves();
            if let Some(&last_leaf) = leaves
                .iter()
                .rev()
                .find(|&&id| id == prev || self.doc.path(id).contains(&prev))
            {
                let end = self.doc.leaf_len(last_leaf).unwrap_or(0);
                self.set_selection(BlockSelection::caret(BlockPosition::new(last_leaf, end)))?;
                return Ok(true);
            }
        }
        let para = empty_paragraph();
        let target = para.id;
        self.transact(EditOrigin::Command("table_exit_above"), |tx| {
            tx.insert(parent, index, vec![para])?;
            Ok(Some(BlockSelection::caret(BlockPosition::new(target, 0))))
        })?;
        Ok(true)
    }

    /// The table input rule (D13): a paragraph `| a | b |` becomes a table
    /// with those cells as the header row and one empty body row, caret in
    /// its first cell; no alignment. One undo step. Returns `false` when
    /// `block` is not such a paragraph.
    pub(crate) fn paragraph_to_table(&mut self, block: BlockId) -> Result<bool, CommandError> {
        if self.doc.kind(block) != Some(&BlockKindData::Paragraph)
            || table_of(&self.doc, block).is_some()
        {
            return Ok(false);
        }
        let Some(inline) = self.doc.inline(block).cloned() else {
            return Ok(false);
        };
        let Some(ranges) = table_row_cells(inline.text()) else {
            return Ok(false);
        };
        let cols = ranges.len();
        let header = DetachedBlock::container(
            BlockKindData::TableRow,
            ranges
                .into_iter()
                .map(|r| {
                    DetachedBlock::leaf(
                        BlockKindData::TableCell,
                        BlockContent::Inline(inline.slice(r)),
                    )
                })
                .collect(),
        );
        let body = empty_row(cols);
        let mut ids = Vec::new();
        body.ids(&mut ids);
        let first = ids[1];
        let table = DetachedBlock::container(
            BlockKindData::Table {
                aligns: vec![ColumnAlign::None; cols],
            },
            vec![header, body],
        );
        self.transact(EditOrigin::InputRule("table"), |tx| {
            let (parent, index) = tx
                .doc
                .index_in_parent(block)
                .ok_or(PositionError::UnknownBlock(block))?;
            tx.remove_block(block)?;
            tx.insert(parent, index, vec![table])?;
            Ok(Some(BlockSelection::caret(BlockPosition::new(first, 0))))
        })?;
        Ok(true)
    }
}

fn empty_paragraph() -> DetachedBlock {
    DetachedBlock::leaf(
        BlockKindData::Paragraph,
        BlockContent::Inline(InlineText::new()),
    )
}

/// The trimmed byte ranges of the cells of a `| a | b |` line, if it is one
/// (starts and ends with `|`, at least one cell; `\|` does not split).
pub(crate) fn table_row_cells(text: &str) -> Option<Vec<std::ops::Range<usize>>> {
    let start = text.len() - text.trim_start().len();
    let end = text.trim_end().len();
    let line = &text[start..end];
    if line.len() < 2 || !line.starts_with('|') || !line.ends_with('|') || line.contains('\n') {
        return None;
    }
    let mut bars = Vec::new();
    let bytes = text.as_bytes();
    for i in start..end {
        if bytes[i] == b'|' && (i == 0 || bytes[i - 1] != b'\\') {
            bars.push(i);
        }
    }
    if bars.len() < 2 {
        return None;
    }
    Some(
        bars.windows(2)
            .map(|w| {
                let (a, b) = (w[0] + 1, w[1]);
                let cell = &text[a..b];
                let lead = cell.len() - cell.trim_start().len();
                a + lead..a + cell.trim_end().len()
            })
            .map(|r| if r.start > r.end { r.start..r.start } else { r })
            .collect(),
    )
}
