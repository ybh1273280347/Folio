//! Caret movement (character/word/line/paragraph/vertical/column) and word/line deletion targets.

use super::*;

impl BlockEditorState {
    pub(super) fn head_anchor(&self) -> Option<(BlockPosition, BlockPosition)> {
        match self.model.selection() {
            BlockSelection::Text { anchor, head } => Some((*anchor, *head)),
            BlockSelection::Blocks { .. } => None,
            BlockSelection::Cells { anchor, head } => {
                Some((BlockPosition::new(*anchor, 0), BlockPosition::new(*head, 0)))
            }
        }
    }

    pub(super) fn move_to(&mut self, head: BlockPosition, extend: bool, cx: &mut Context<Self>) {
        let anchor = match (extend, self.head_anchor()) {
            (true, Some((anchor, _))) => anchor,
            _ => head,
        };
        self.end_composition();
        // A drag or Shift+arrow from one cell into another of the same table
        // selects cells, not text.
        let doc = &self.model.doc;
        let selection = match (
            super::table::table_of(doc, anchor.block),
            super::table::table_of(doc, head.block),
        ) {
            (Some(a), Some(b)) if a == b && anchor.block != head.block => BlockSelection::Cells {
                anchor: anchor.block,
                head: head.block,
            },
            _ => BlockSelection::Text { anchor, head },
        };
        let _ = self.model.set_selection(selection);
        self.selection_changed(cx);
    }

    /// One grapheme left/right, crossing leaf boundaries in document order.
    pub(crate) fn step_horizontal(&self, pos: BlockPosition, forward: bool) -> BlockPosition {
        let doc = &self.model.doc;
        let len = doc.leaf_len(pos.block).unwrap_or(0);
        if let Some(code) = doc.plain(pos.block) {
            let next = if forward {
                code[pos.offset..]
                    .chars()
                    .next()
                    .map(|c| pos.offset + c.len_utf8())
            } else {
                code[..pos.offset]
                    .chars()
                    .next_back()
                    .map(|c| pos.offset - c.len_utf8())
            };
            if let Some(offset) = next {
                return BlockPosition::new(pos.block, offset);
            }
        } else if let Some(inline) = doc.inline(pos.block) {
            let next = if forward {
                inline.next_grapheme(pos.offset)
            } else {
                inline.prev_grapheme(pos.offset)
            };
            if let Some(offset) = next.filter(|o| *o != pos.offset) {
                return BlockPosition::new(pos.block, offset);
            }
        } else if forward && pos.offset == 0 {
            return BlockPosition::new(pos.block, 1);
        } else if !forward && pos.offset == 1 {
            return BlockPosition::new(pos.block, 0);
        }
        let leaves = doc.leaves();
        let Some(ix) = doc.order.rank(pos.block).map(|r| r as usize) else {
            return pos;
        };
        let neighbour = if forward {
            leaves.get(ix + 1)
        } else {
            ix.checked_sub(1).and_then(|i| leaves.get(i))
        };
        match neighbour {
            Some(id) if forward => BlockPosition::new(*id, 0),
            Some(id) => BlockPosition::new(*id, doc.leaf_len(*id).unwrap_or(0)),
            None => BlockPosition::new(pos.block, if forward { len } else { 0 }),
        }
    }

    /// The next word boundary from `pos` (skip spaces, then a word); at a
    /// leaf edge, one step into the neighbouring leaf.
    pub(super) fn step_word(&self, pos: BlockPosition, forward: bool) -> BlockPosition {
        let Some(text) = self.model.doc.leaf_text(pos.block) else {
            return self.step_horizontal(pos, forward);
        };
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let mut offset = pos.offset;
        if forward {
            let rest = &text[offset..];
            let mut it = rest.char_indices().peekable();
            while let Some((_, c)) = it.peek().copied()
                && !is_word(c)
            {
                it.next();
            }
            while let Some((_, c)) = it.peek().copied()
                && is_word(c)
            {
                it.next();
            }
            offset += it.peek().map(|(i, _)| *i).unwrap_or(rest.len());
        } else {
            let before = &text[..offset];
            let mut it = before.char_indices().rev().peekable();
            while let Some((_, c)) = it.peek().copied()
                && !is_word(c)
            {
                it.next();
            }
            let mut start = it.peek().map(|(i, c)| i + c.len_utf8()).unwrap_or(0);
            while let Some((i, c)) = it.peek().copied()
                && is_word(c)
            {
                start = i;
                it.next();
            }
            offset = if start < offset { start } else { 0 };
        }
        if offset == pos.offset {
            return self.step_horizontal(pos, forward);
        }
        self.model.doc.clamp(BlockPosition::new(pos.block, offset))
    }

    pub(super) fn word(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(forward, cx) {
            return;
        }
        let Some((_, head)) = self.head_anchor() else {
            return;
        };
        self.goal_x = None;
        let next = self.step_word(head, forward);
        self.move_to(next, extend, cx);
    }

    pub(crate) fn on_move_word_left(
        &mut self,
        _: &MoveWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.word(false, false, cx);
    }
    pub(crate) fn on_move_word_right(
        &mut self,
        _: &MoveWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.word(true, false, cx);
    }
    pub(crate) fn on_select_word_left(
        &mut self,
        _: &SelectWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.word(false, true, cx);
    }
    pub(crate) fn on_select_word_right(
        &mut self,
        _: &SelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.word(true, true, cx);
    }

    pub(super) fn horizontal(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(forward, cx) {
            return;
        }
        let Some((anchor, head)) = self.head_anchor() else {
            return;
        };
        self.goal_x = None;
        // Collapsing a range moves to its edge, like every text field.
        if !extend && anchor != head {
            let ord = self.model.doc.cmp_positions(anchor, head).ok();
            let pick_head = matches!(
                (forward, ord),
                (true, Some(std::cmp::Ordering::Less)) | (false, Some(std::cmp::Ordering::Greater))
            );
            let target = if pick_head { head } else { anchor };
            return self.move_to(target, false, cx);
        }
        if !extend
            && let Some(target) = self.column_edge_target(head, forward)
        {
            return self.move_to(target, false, cx);
        }
        let doc = &self.model.doc;
        if matches!(doc.kind(head.block), Some(super::kind::BlockKindData::HtmlTableCell(_)))
            && (if forward { doc.leaf_len(head.block) == Some(head.offset) } else { head.offset == 0 })
        {
            let table = self.model.table_of(head.block).expect("HTML cell parent table");
            let grid = super::html_table_model::Grid::new(doc, table);
            if let Some(cell) = grid.neighbour(head.block, false, forward) {
                let offset = if forward { 0 } else { doc.leaf_len(cell).expect("HTML cell length") };
                self.move_to(BlockPosition::new(cell, offset), extend, cx);
            }
            return;
        }
        let next = self.step_horizontal(head, forward);
        self.move_to(next, extend, cx);
    }

    pub(super) fn vertical(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(down, cx) {
            return;
        }
        let Some((_, head)) = self.head_anchor() else {
            return;
        };
        let leaves = self.model.doc.leaves();
        let Some(ix) = self.model.doc.order.rank(head.block).map(|r| r as usize) else {
            return;
        };
        // The model-adjacent caret leaf, which may be culled (no geometry).
        let adjacent = if down {
            leaves.get(ix + 1).copied()
        } else {
            ix.checked_sub(1).and_then(|i| leaves.get(i).copied())
        };
        let frame = self.frame.clone();
        let frame = frame.borrow();
        let laid_out = frame.caret_bounds(head, self.style.caret_width());
        let x = laid_out.map(|caret| *self.goal_x.get_or_insert(caret.origin.x));
        let visual = x.and_then(|x| frame.vertical(head, x, down));
        let current_table = super::table::table_of(&self.model.doc, head.block);
        if let Some(target) = self.column_vertical_target(head, down, visual, leaves, ix)
            && !extend
        {
            drop(frame);
            return self.move_to(target, false, cx);
        }
        if matches!(self.model.doc.kind(head.block), Some(super::kind::BlockKindData::HtmlTableCell(_)))
            && !visual.is_some_and(|position| position.block == head.block)
        {
            let table = current_table.expect("HTML cell parent table");
            let grid = super::html_table_model::Grid::new(&self.model.doc, table);
            if let Some(cell) = grid.neighbour(head.block, true, down) {
                let offset = frame.leaf(cell).zip(x).map_or(0, |(leaf, x)| {
                    let bounds = leaf.bounds();
                    let line = leaf.line_height() / 2.;
                    let y = if down { bounds.top() + line } else { bounds.bottom() - line };
                    leaf.offset_at(point(x, y))
                });
                drop(frame);
                self.move_to(BlockPosition::new(cell, offset), extend, cx);
                return;
            }
            // At the top or bottom edge of an HTML table: fall through to escape the table.
        }
        // When inside a table, the true model-adjacent leaf outside the table skips
        // sibling cells in the same table rather than jumping sideways to the previous/next cell.
        let outside_table = current_table.and_then(|table| {
            if down {
                leaves[ix + 1..]
                    .iter()
                    .copied()
                    .find(|&id| super::table::table_of(&self.model.doc, id) != Some(table))
            } else {
                leaves[..ix]
                    .iter()
                    .rev()
                    .copied()
                    .find(|&id| super::table::table_of(&self.model.doc, id) != Some(table))
            }
        });
        let head_is_atomic = matches!(
            self.model.doc.get(head.block).map(|e| &e.content),
            Some(super::document::BlockContent::Atom(_))
        );
        let target = match (visual, adjacent) {
            // Within the block, or into the laid-out adjacent leaf.
            (Some(t), _) if t.block == head.block => t,
            // Up/down inside the same table goes to the cell above/below.
            (Some(t), _)
                if current_table.is_some()
                    && super::table::table_of(&self.model.doc, t.block) == current_table =>
            {
                t
            }
            // Escaping past the top or bottom row of a table (Markdown or HTML).
            (vis, _) if current_table.is_some() => {
                if let Some(t) = vis
                    && outside_table.is_some_and(|o| o == t.block)
                {
                    t
                } else if let Some(o) = outside_table {
                    let offset = if down { 0 } else { self.model.doc.leaf_len(o).unwrap_or(0) };
                    BlockPosition::new(o, offset)
                } else if !extend {
                    drop(frame);
                    if down {
                        self.edit(
                            EditOrigin::Command("table_exit"),
                            |m| m.exit_table().map(|_| ()),
                            cx,
                        );
                    } else {
                        self.edit(
                            EditOrigin::Command("table_exit_above"),
                            |m| m.exit_table_above().map(|_| ()),
                            cx,
                        );
                    }
                    return;
                } else {
                    return;
                }
            }
            (Some(t), Some(next)) if t.block == next => t,
            // Into a culled (or not yet laid-out) leaf: model fallback.
            (_, Some(next)) => {
                let offset = if down { 0 } else { self.model.doc.leaf_len(next).unwrap_or(0) };
                BlockPosition::new(next, offset)
            }
            (_, None) if !extend && (head_is_atomic || self.model.doc.plain(head.block).is_some()) => {
                drop(frame);
                self.edit(
                    EditOrigin::Command("exit_block_edge"),
                    |m| m.exit_block_edge(down).map(|_| ()),
                    cx,
                );
                return;
            }
            (_, None) => {
                let doc = &self.model.doc;
                if down {
                    doc.last_caret()
                } else {
                    doc.first_caret()
                }
            }
        };
        drop(frame);
        let goal = self.goal_x;
        self.move_to(self.model.doc.clamp(target), extend, cx);
        self.goal_x = goal;
    }

    pub(super) fn column_edge_target(&self, pos: BlockPosition, forward: bool) -> Option<BlockPosition> {
        let (columns, column) = self.model.columns_of_block(pos.block)?;
        let columns_children = self.model.doc.children(columns);
        let column_index = columns_children.iter().position(|id| *id == column)?;
        let at_edge = if forward {
            pos.offset == self.model.doc.leaf_len(pos.block).unwrap_or(0)
                && column_index + 1 == columns_children.len()
        } else {
            pos.offset == 0 && column_index == 0
        };
        if !at_edge {
            return None;
        }
        let leaves = self.model.doc.leaves();
        let ix = self.model.doc.order.rank(pos.block)? as usize;
        let outside = if forward {
            leaves[ix + 1..]
                .iter()
                .find(|id| self.model.columns_of_block(**id).is_none_or(|(id, _)| id != columns))
        } else {
            leaves[..ix]
                .iter()
                .rev()
                .find(|id| self.model.columns_of_block(**id).is_none_or(|(id, _)| id != columns))
        }?;
        let offset = if forward {
            0
        } else {
            self.model.doc.leaf_len(*outside).unwrap_or(0)
        };
        Some(BlockPosition::new(*outside, offset))
    }

    pub(super) fn column_vertical_target(
        &self,
        pos: BlockPosition,
        down: bool,
        visual: Option<BlockPosition>,
        leaves: &[BlockId],
        ix: usize,
    ) -> Option<BlockPosition> {
        let (columns, _) = self.model.columns_of_block(pos.block)?;
        if visual.is_some_and(|target| self.model.columns_of_block(target.block).is_some_and(|(id, _)| id == columns)) {
            return None;
        }
        let outside = if down {
            leaves[ix + 1..]
                .iter()
                .copied()
                .find(|&id| self.model.columns_of_block(id).is_none_or(|(col, _)| col != columns))
        } else {
            leaves[..ix]
                .iter()
                .rev()
                .copied()
                .find(|&id| self.model.columns_of_block(id).is_none_or(|(col, _)| col != columns))
        }?;
        let offset = if down { 0 } else { self.model.doc.leaf_len(outside).unwrap_or(0) };
        Some(BlockPosition::new(outside, offset))
    }

    /// Home/End: the visual (soft-wrapped) line from the last frame, else
    /// the block edge.
    pub(super) fn line_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(end, cx) {
            return;
        }
        let Some((_, head)) = self.head_anchor() else {
            return;
        };
        let target = self.visual_line_edge(head, end);
        self.goal_x = None;
        self.move_to(target, extend, cx);
    }

    /// Start or end of the visual (soft-wrapped) line holding `head`; the
    /// leaf's edge when it has no geometry.
    pub(super) fn visual_line_edge(&self, head: BlockPosition, end: bool) -> BlockPosition {
        let target = self.frame.borrow().line_edge(head, end).unwrap_or_else(|| {
            let offset = if end {
                self.model.doc.leaf_len(head.block).unwrap_or(0)
            } else {
                0
            };
            BlockPosition::new(head.block, offset)
        });
        self.model.doc.clamp(target)
    }

    /// Where a D21 line delete stops: the visual line edge in text, the code
    /// line (between newlines) in a code block; always inside `head`'s leaf.
    pub(super) fn delete_line_target(&self, head: BlockPosition, end: bool) -> BlockPosition {
        if let Some(code) = self.model.doc.plain(head.block) {
            let offset = if end {
                code[head.offset..]
                    .find('\n')
                    .map_or(code.len(), |i| head.offset + i)
            } else {
                code[..head.offset].rfind('\n').map_or(0, |i| i + 1)
            };
            return BlockPosition::new(head.block, offset);
        }
        let target = self.visual_line_edge(head, end);
        if target.block == head.block {
            target
        } else {
            head
        }
    }

    /// Where a D21 word delete stops: the word motion's boundary, but never
    /// past an inline atom (an adjacent atom is deleted on its own), and
    /// never outside `head`'s leaf.
    pub(super) fn delete_word_target(&self, head: BlockPosition, forward: bool) -> BlockPosition {
        use super::inline::ATOM_CHAR;
        let Some(text) = self.model.doc.leaf_text(head.block) else {
            return head;
        };
        let adjacent = if forward {
            text[head.offset..].chars().next()
        } else {
            text[..head.offset].chars().next_back()
        };
        let atom = ATOM_CHAR.len_utf8();
        match adjacent {
            None => return head,
            Some(ATOM_CHAR) if forward => {
                return BlockPosition::new(head.block, head.offset + atom);
            }
            Some(ATOM_CHAR) => return BlockPosition::new(head.block, head.offset - atom),
            Some(_) => {}
        }
        let step = self.step_word(head, forward);
        if step.block != head.block {
            return head;
        }
        let offset = if forward {
            text[head.offset..step.offset]
                .find(ATOM_CHAR)
                .map_or(step.offset, |i| head.offset + i)
        } else {
            text[step.offset..head.offset]
                .rfind(ATOM_CHAR)
                .map_or(step.offset, |i| step.offset + i + atom)
        };
        self.model.doc.clamp(BlockPosition::new(head.block, offset))
    }

    /// D21: delete a word or to the line edge. A range (or block / cell
    /// selection) deletes just the selection; at the leaf's edge it is a
    /// plain Backspace / Delete, except in a table cell, where it does
    /// nothing.
    pub(super) fn delete_by(&mut self, line: bool, forward: bool, cx: &mut Context<Self>) {
        self.end_composition();
        if self.readonly {
            return;
        }
        if self.reveal_delete_neighbour(forward) {
            cx.notify();
            return;
        }
        let origin = if forward {
            EditOrigin::DeleteForward
        } else {
            EditOrigin::Backspace
        };
        let head = match self.model.selection() {
            BlockSelection::Text { anchor, head } if anchor == head => *head,
            _ => return self.edit(origin, |m| m.delete(forward), cx),
        };
        let target = if line {
            self.delete_line_target(head, forward)
        } else {
            self.delete_word_target(head, forward)
        };
        if line {
            self.model.break_coalescing();
        }
        if target == head {
            if super::table::table_of(&self.model.doc, head.block).is_none() {
                self.edit(origin, |m| m.delete(forward), cx);
            }
        } else {
            let origin = if forward {
                EditOrigin::WordDelete
            } else {
                EditOrigin::WordBackspace
            };
            self.edit(origin, |m| m.delete_span(target, head, forward), cx);
        }
        if line {
            self.model.break_coalescing();
        }
    }

    /// D21 Option+Up/Down: the start / end of the block, or of the previous
    /// / next one when already there.
    pub(super) fn paragraph_edge(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        if self.collapse_blocks(forward, cx) {
            return;
        }
        let Some((_, head)) = self.head_anchor() else {
            return;
        };
        let doc = &self.model.doc;
        let len = doc.leaf_len(head.block).unwrap_or(0);
        let mut pos = head;
        if (forward && pos.offset >= len) || (!forward && pos.offset == 0) {
            pos = self.step_horizontal(pos, forward);
        }
        let offset = if forward {
            doc.leaf_len(pos.block).unwrap_or(0)
        } else {
            0
        };
        let target = doc.clamp(BlockPosition::new(pos.block, offset));
        self.goal_x = None;
        self.move_to(target, extend, cx);
    }

    pub(crate) fn on_delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_by(false, false, cx);
    }
    pub(crate) fn on_delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_by(false, true, cx);
    }
    pub(crate) fn on_delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_by(true, false, cx);
    }
    pub(crate) fn on_delete_to_line_end(
        &mut self,
        _: &DeleteToLineEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_by(true, true, cx);
    }
    pub(crate) fn on_move_paragraph_start(
        &mut self,
        _: &MoveParagraphStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paragraph_edge(false, false, cx);
    }
    pub(crate) fn on_move_paragraph_end(
        &mut self,
        _: &MoveParagraphEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paragraph_edge(true, false, cx);
    }
    pub(crate) fn on_select_paragraph_start(
        &mut self,
        _: &SelectParagraphStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paragraph_edge(false, true, cx);
    }
    pub(crate) fn on_select_paragraph_end(
        &mut self,
        _: &SelectParagraphEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.paragraph_edge(true, true, cx);
    }

}