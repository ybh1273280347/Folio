//! Pointer placement, block drag-and-drop with sibling ripples, external drop, and marquee selection.

use super::*;

impl BlockEditorState {
    pub(crate) fn mouse_at(&mut self, at: Point<Pixels>, extend: bool, cx: &mut Context<Self>) {
        // Non-text blocks are selectable objects across their whole visible box;
        // code keeps text editing in its body and node selection at its handle.
        let atom = self.frame.borrow().leaves.iter()
            .find(|leaf| leaf.info.atomic && leaf.bounds().contains(&at))
            .map(|leaf| leaf.info.block);
        if !extend && let Some(block) = atom.or_else(|| self.block_handle_at(at)) {
            self.goal_x = None;
            self.end_composition();
            let _ = self.model.set_selection(BlockSelection::Blocks {
                anchor: block,
                head: block,
            });
            self.dragging = false;
            self.selection_changed(cx);
            return;
        }
        let hit = self.frame.borrow().hit_test(at);
        // A click on an inline atom selects the whole atom (#3113).
        if !extend && let Some(pos) = hit.and_then(|pos| self.atom_under(pos, at)) {
            self.goal_x = None;
            self.end_composition();
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: pos,
                head: BlockPosition::new(
                    pos.block,
                    pos.offset + super::inline::ATOM_CHAR.len_utf8(),
                ),
            });
            self.selection_changed(cx);
            return;
        }
        if let Some(pos) = hit {
            self.goal_x = None;
            let pos = self.model.doc.clamp(pos);
            self.move_to(pos, extend, cx);
        }
    }

    /// Double-click: the word at the caret; triple-click: the whole block.
    pub(crate) fn select_unit(&mut self, block: bool, cx: &mut Context<Self>) {
        let Some(caret) = self.model.caret() else {
            return;
        };
        let Some(text) = self.model.doc.leaf_text(caret.block) else {
            return;
        };
        let range = if block {
            0..text.len()
        } else {
            match crate::support::word_range_at(text, caret.offset) {
                Some(r) => r,
                None => return,
            }
        };
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(caret.block, range.start),
            head: BlockPosition::new(caret.block, range.end),
        });
        self.dragging = false;
        self.selection_changed(cx);
    }

    /// Top-level blocks with laid-out geometry, in document order, with the
    /// union of their leaves' bounds (D22).
    pub(crate) fn top_level_bounds(&self) -> Vec<(usize, BlockId, Bounds<Pixels>)> {
        let doc = &self.model.doc;
        let frame = self.frame.borrow();
        let children = doc.children(doc.root);
        let mut out: Vec<(usize, BlockId, Bounds<Pixels>)> = Vec::new();
        let mut child_ix = 0;
        for leaf in &frame.leaves {
            let mut top = leaf.info.block;
            while let Some(parent) = doc.parent(top) {
                if parent == doc.root {
                    break;
                }
                top = parent;
            }
            while child_ix < children.len() && children[child_ix] != top {
                child_ix += 1;
            }
            let Some(&top) = children.get(child_ix) else {
                continue;
            };
            let b = leaf.bounds();
            match out.last_mut() {
                Some((last_ix, _, bounds)) if *last_ix == child_ix => *bounds = bounds.union(&b),
                _ => out.push((child_ix, top, b)),
            }
        }
        for (_, id, bounds) in &mut out {
            if let Some(&cols_b) = frame.columns_boxes.get(id) {
                *bounds = bounds.union(&cols_b);
            }
        }
        out
    }

    fn column_child_bounds(&self, column: BlockId) -> Vec<(usize, BlockId, Bounds<Pixels>)> {
        let doc = &self.model.doc;
        let frame = self.frame.borrow();
        let children = doc.children(column);
        let mut out: Vec<(usize, BlockId, Bounds<Pixels>)> = Vec::new();
        let mut child_ix = 0;
        for leaf in &frame.leaves {
            if frame.leaf_column.get(&leaf.info.block) != Some(&column) {
                continue;
            }
            let mut cur = leaf.info.block;
            while let Some(parent) = doc.parent(cur) {
                if parent == column {
                    break;
                }
                cur = parent;
            }
            while child_ix < children.len() && children[child_ix] != cur {
                child_ix += 1;
            }
            let Some(&child_id) = children.get(child_ix) else {
                continue;
            };
            let b = leaf.bounds();
            match out.last_mut() {
                Some((last_ix, _, bounds)) if *last_ix == child_ix => *bounds = bounds.union(&b),
                _ => out.push((child_ix, child_id, b)),
            }
        }
        out
    }

    /// D22: the top-level table or code block whose edge handle
    /// (`block_handle_at`) is under `at`; only those can be dragged.
    pub(crate) fn drag_handle_at(&self, at: Point<Pixels>) -> Option<BlockId> {
        if self.readonly {
            return None;
        }
        let block = self.block_handle_at(at)?;
        let doc = &self.model.doc;
        // A code block's handle is its leaf; tables report the table.
        let top = doc.path(block).get(1).copied()?;
        (top == block || matches!(doc.kind(block), Some(BlockKindData::Footnote { .. })))
            .then_some(block)
    }

    /// D22: the gap between top-level blocks nearest the pointer in the editor viewport.
    pub fn block_insertion_gap_at(&self, at: Point<Pixels>) -> Option<usize> {
        if self.readonly {
            return None;
        }
        // An untracked scroll handle has empty bounds, as in a standalone editor.
        if let Some(handle) = &self.scroll_handle {
            let viewport = handle.bounds();
            if !viewport.is_empty() && !viewport.contains(&at) {
                return None;
            }
        }
        let blocks = self.top_level_bounds();
        let len = self.model.doc.children(self.model.doc.root).len();
        if blocks.is_empty() {
            return None;
        }
        let gap = blocks
            .iter()
            .find(|(_, _, b)| at.y < b.center().y)
            .map_or_else(
                || blocks.last().map_or(len, |(ix, _, _)| ix + 1),
                |(ix, _, _)| *ix,
            );
        let doc = &self.model.doc;
        let has_header = matches!(doc.kind(doc.children(doc.root)[0]), Some(BlockKindData::FrontMatter { .. }));
        Some(gap.max(usize::from(has_header)))
    }

    /// Show the block insertion mark for an external drag accepted by the host.
    pub fn set_external_block_drag_over(&mut self, over: bool, cx: &mut Context<Self>) {
        if self.external_block_drag_over != over {
            self.external_block_drag_over = over;
            cx.notify();
        }
    }

    /// Update the two-way external text drop target (inline caret vs inter-block gap).
    pub fn set_external_text_drag_over(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let next = at.and_then(|pt| self.text_drop_target_at(pt));
        if self.external_text_drop_target != next {
            self.external_text_drop_target = next;
            cx.notify();
        }
    }

    pub(crate) fn text_drop_target_at(&self, at: Point<Pixels>) -> Option<ExternalTextDropTarget> {
        if self.readonly {
            return None;
        }
        if let Some(handle) = &self.scroll_handle {
            let viewport = handle.bounds();
            if !viewport.is_empty() && !viewport.contains(&at) {
                return None;
            }
        }
        let frame = self.frame.borrow();
        if let Some(content) = frame.content
            && at.y < content.top() - px(12.)
        {
            return None;
        }
        if let Some((cell, _)) = frame.cell_boxes.iter().find(|(_, b)| b.contains(&at))
            && let Some(leaf) = frame.leaf(*cell)
            && (self.model.doc.inline(*cell).is_some() || self.model.doc.plain(*cell).is_some())
        {
            return Some(ExternalTextDropTarget::Inline(BlockPosition::new(
                *cell,
                leaf.offset_at(at),
            )));
        }

        for leaf in &frame.leaves {
            if self
                .model
                .doc
                .kind(leaf.info.block)
                .is_some_and(BlockKindData::is_table_cell)
            {
                continue;
            }
            let in_frontmatter = self
                .model
                .doc
                .path(leaf.info.block)
                .get(1)
                .and_then(|top| self.model.doc.kind(*top))
                .is_some_and(|k| matches!(k, BlockKindData::FrontMatter { .. }));
            if in_frontmatter {
                continue;
            }
            let b = leaf.bounds();
            if at.y < b.top() || at.y > b.bottom() {
                continue;
            }
            if leaf.info.atomic {
                if b.contains(&at) {
                    break;
                }
                continue;
            }
            if at.x < b.left() - px(4.) || at.x > b.right() + px(24.) {
                continue;
            }
            let is_code = matches!(
                self.model.doc.kind(leaf.info.block),
                Some(BlockKindData::CodeBlock { .. })
            );
            if !is_code {
                let is_top_empty_para =
                    self.model.doc.kind(leaf.info.block) == Some(&BlockKindData::Paragraph)
                        && leaf.info.len == 0
                        && !self
                            .model
                            .doc
                            .path(leaf.info.block)
                            .iter()
                            .any(|id| self.model.doc.kind(*id).is_some_and(BlockKindData::is_table_cell));
                if is_top_empty_para {
                    break;
                }
                if b.size.height >= px(16.)
                    && (at.y < b.top() + px(2.) || at.y > b.bottom() - px(2.))
                {
                    break;
                }
            }
            return Some(ExternalTextDropTarget::Inline(BlockPosition::new(
                leaf.info.block,
                leaf.offset_at(at),
            )));
        }
        drop(frame);
        self.block_insertion_gap_at(at)
            .map(ExternalTextDropTarget::BlockGap)
    }

    /// Drop external plain text using the two-way rule:
    /// - Inside/tail of an existing editable block: insert as literal plain text.
    /// - Between blocks (or in blank/empty space): parse as Markdown blocks with settle glide.
    pub fn drop_external_text(
        &mut self,
        at: Point<Pixels>,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<bool, CommandError> {
        let target = self
            .external_text_drop_target
            .take()
            .or_else(|| self.text_drop_target_at(at));
        if self.readonly || text.is_empty() {
            cx.notify();
            return Ok(false);
        }
        let Some(target) = target else {
            cx.notify();
            return Ok(false);
        };

        match target {
            ExternalTextDropTarget::Inline(pos) => {
                let is_cell = self
                    .model
                    .doc
                    .kind(pos.block)
                    .is_some_and(BlockKindData::is_table_cell);
                let plain = if is_cell && text.contains(['\r', '\n']) {
                    std::borrow::Cow::Owned(text.replace("\r\n", " ").replace(['\r', '\n'], " "))
                } else {
                    std::borrow::Cow::Borrowed(text)
                };
                self.end_composition();
                self.model.set_selection(BlockSelection::caret(pos))?;
                self.model.insert_text(&plain, EditOrigin::Paste)?;
                self.after_edit(EditOrigin::Paste, cx);
                self.reveal.set(true);
                Ok(true)
            }
            ExternalTextDropTarget::BlockGap(gap) => {
                let origin = EditOrigin::Paste;
                self.end_composition();
                let ids = self.model.insert_markdown_blocks_at_gap(
                    gap,
                    text,
                    self.rule_on(RuleKind::Footnote),
                    origin,
                )?;
                self.after_edit(origin, cx);
                self.reveal.set(false);
                self.block_drop_settle = Some(BlockDropSettle {
                    blocks: ids,
                    card_origin: block_drag_card_origin(at, DEFAULT_BLOCK_GRAB_OFFSET, 1.),
                    moved: true,
                    started_at: Instant::now(),
                });
                Ok(true)
            }
        }
    }

    /// Insert standalone image blocks at a gap from the current layout, in
    /// one undo step. The drop leaves the viewport anchored at the gap.
    pub fn drop_image_blocks(
        &mut self,
        gap: usize,
        release: Point<Pixels>,
        images: Vec<ImageNode>,
        cx: &mut Context<Self>,
    ) -> Result<(), CommandError> {
        use super::step::DetachedBlock;

        if self.readonly || images.is_empty() {
            return Ok(());
        }
        let blocks: Vec<_> = images
            .into_iter()
            .map(|image| DetachedBlock::paragraph(InlineText::atom(InlineAtom::Image(image), TextMark::default())))
            .collect();
        let ids: Vec<_> = blocks.iter().map(|block| block.id).collect();
        let last = *ids.last().expect("drop contains images");
        let origin = EditOrigin::Command("drop_image_blocks");
        self.end_composition();
        self.model.transact(origin, |tx| {
            let root = tx.doc.root;
            let children = tx.doc.children(root);
            // Replace the sole empty editing paragraph in a blank document.
            let gap = if let [only] = children
                && matches!(tx.doc.kind(*only), Some(BlockKindData::Paragraph))
                && tx.doc.leaf_len(*only) == Some(0)
            {
                tx.remove(root, 0..1)?;
                0
            } else {
                gap
            };
            tx.insert(root, gap, blocks)?;
            let caret = tx.doc.last_leaf_in(last);
            Ok(Some(BlockSelection::Text { anchor: caret, head: caret }))
        })?;
        self.after_edit(origin, cx);
        self.reveal.set(false);
        self.block_drop_settle = Some(BlockDropSettle {
            blocks: ids,
            // A file drag has no measured source block, just like an unmeasured block drag.
            card_origin: block_drag_card_origin(release, DEFAULT_BLOCK_GRAB_OFFSET, 1.),
            moved: true,
            started_at: Instant::now(),
        });
        Ok(())
    }

    /// D22: mouse-down on a handle arms a drag (the click itself is handled
    /// as before).
    pub(crate) fn arm_block_drag(&mut self, at: Point<Pixels>) {
        self.block_drag = None;
        if let Some(block) = self.drag_handle_at(at) {
            self.arm_block_target_drag(block, at);
        }
    }

    /// Arm reordering from a host-provided handle for either a single list item
    /// or a top-level document block (respecting active multi-block selection).
    pub fn arm_block_target_drag(&mut self, block: BlockId, at: Point<Pixels>) {
        let doc = &self.model.doc;
        if self.readonly
            || matches!(
                doc.kind(block),
                Some(BlockKindData::FrontMatter { .. } | BlockKindData::FootnoteSection)
            )
        {
            self.block_drag = None;
            return;
        }
        if matches!(doc.kind(block), Some(BlockKindData::Footnote { .. })) {
            self.block_drag = None;
            return;
        }
        if doc.parent(block) == Some(doc.root) {
            self.arm_top_block_drag(block, at);
            return;
        }
        if let Some(parent) = doc.parent(block)
            && matches!(doc.kind(parent), Some(BlockKindData::Column { .. }))
        {
            if let Some((sel_parent, range)) = self.model.selected_blocks()
                && sel_parent == parent
                && range.len() > 1
            {
                let slice: Vec<BlockId> = doc
                    .children(parent)
                    .get(range)
                    .unwrap_or_default()
                    .to_vec();
                if slice.contains(&block) {
                    self.block_drag = Some(self.new_block_drag(slice, at));
                    return;
                }
            }
            self.block_drag = Some(self.new_block_drag(vec![block], at));
            return;
        }
        if matches!(
            doc.kind(block),
            Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
        ) {
            if let Some((parent, range)) = self.model.selected_blocks()
                && parent == doc.root
                && range.len() > 1
            {
                let slice: Vec<BlockId> = doc
                    .children(parent)
                    .get(range)
                    .unwrap_or_default()
                    .iter()
                    .copied()
                    .filter(|id| !matches!(doc.kind(*id), Some(BlockKindData::FrontMatter { .. })))
                    .collect();
                if doc.path(block).iter().any(|ancestor| slice.contains(ancestor)) {
                    self.block_drag = Some(self.new_block_drag(slice, at));
                    return;
                }
            }
            self.block_drag = Some(self.new_block_drag(vec![block], at));
            return;
        }
        self.block_drag = None;
    }

    pub(super) fn drag_group_bounds(&self, blocks: &[BlockId]) -> Option<Bounds<Pixels>> {
        if let Some(item) = self.is_single_reorderable_item_drag(blocks) {
            if let Some(target) = self.handle_targets().into_iter().find(|t| t.block == item) {
                return Some(target.bounds);
            }
        }
        let top = self.top_level_bounds();
        let targets = self.handle_targets();
        let mut union: Option<Bounds<Pixels>> = None;
        for id in blocks {
            let found = top
                .iter()
                .find(|(_, bid, _)| bid == id)
                .map(|(_, _, b)| *b)
                .or_else(|| targets.iter().find(|t| t.block == *id).map(|t| t.bounds));
            if let Some(b) = found {
                union = Some(match union {
                    Some(acc) => acc.union(&b),
                    None => b,
                });
            }
        }
        union
    }

    pub(super) fn new_block_drag(&self, blocks: Vec<BlockId>, at: Point<Pixels>) -> BlockDrag {
        let content = self.frame.borrow().content;
        let group = self.drag_group_bounds(&blocks);
        let fallback_width = content.map(|c| c.size.width).unwrap_or(px(560.));
        let (grab_offset, width) = match group {
            Some(b) => {
                let raw = at - b.origin;
                // Keep card anchored near its real position while preventing extreme vertical drift
                // when grabbing a very tall block near the bottom.
                let clamped_y = raw.y.clamp(px(-16.), px(280.));
                let clamped_x = raw.x.clamp(px(-48.), b.size.width.max(px(48.)));
                let w = if b.size.width > px(40.) { b.size.width } else { fallback_width };
                (gpui::point(clamped_x, clamped_y), w)
            }
            None => (DEFAULT_BLOCK_GRAB_OFFSET, fallback_width),
        };
        BlockDrag {
            blocks,
            start: at,
            current: at,
            follower: folio_ui::PointerFollower::new(at, std::time::Instant::now()),
            grab_offset,
            width,
            started_at: None,
            active: false,
        }
    }

    pub(super) fn is_single_reorderable_item_drag(&self, blocks: &[BlockId]) -> Option<BlockId> {
        let &[item] = blocks else {
            return None;
        };
        matches!(
            self.model.doc.kind(item),
            Some(BlockKindData::ListItem { .. })
        )
        .then_some(item)
    }

    pub(super) fn column_drop_target_at(&self, at: Point<Pixels>, blocks: &[BlockId]) -> Option<BlockDropTarget> {
        let doc = &self.model.doc;
        if blocks.iter().any(|id| {
            matches!(
                doc.kind(*id),
                Some(
                    BlockKindData::Columns
                        | BlockKindData::FrontMatter { .. }
                        | BlockKindData::FootnoteSection
                        | BlockKindData::Footnote { .. }
                )
            )
        }) {
            return None;
        }
        if let Some(handle) = &self.scroll_handle {
            let viewport = handle.bounds();
            if !viewport.is_empty()
                && (at.y < viewport.top()
                    || at.y > viewport.bottom()
                    || at.x < viewport.left() - DRAG_VIEWPORT_H_SLACK
                    || at.x > viewport.right() + DRAG_VIEWPORT_H_SLACK)
            {
                return None;
            }
        }
        let content = self.frame.borrow().content?;
        let top_bounds = self.top_level_bounds();
        let dragged_item = self.is_single_reorderable_item_drag(blocks);
        let dragged_sole_list = dragged_item.and_then(|item| {
            let (list, _) = doc.index_in_parent(item)?;
            (doc.children(list).len() == 1).then_some(list)
        });
        let first_drag = *blocks.first()?;
        let src_parent = doc.parent(first_drag);
        let src_empties = src_parent.is_some_and(|p| doc.children(p).len() == blocks.len());

        for &(_, top_id, top_b) in &top_bounds {
            if at.y < top_b.top() || at.y > top_b.bottom() {
                continue;
            }
            if matches!(doc.kind(top_id), Some(BlockKindData::Columns)) {
                let cols = doc.children(top_id);
                let frame = self.frame.borrow();
                let col_rects: Vec<(usize, BlockId, Bounds<Pixels>)> = cols
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, &cid)| frame.column_boxes.get(&cid).map(|&b| (ix, cid, b)))
                    .collect();
                drop(frame);
                if col_rects.is_empty() {
                    continue;
                }
                let side_by_side = col_rects.len() >= 2
                    && (col_rects[1].2.left() - col_rects[0].2.left()).abs() >= px(4.);
                let same_cols_reordering = src_empties
                    && src_parent.is_some_and(|p| doc.parent(p) == Some(top_id));
                let can_add_col = cols.len() < super::kind::MAX_COLUMNS
                    && f32::from(content.size.width) >= (cols.len() + 1) as f32 * MIN_COLUMN_PX
                        + cols.len() as f32 * COLUMN_GUTTER_PX;
                if side_by_side && (can_add_col || same_cols_reordering) {
                    let first_col = col_rects.first().unwrap().2;
                    let last_col = col_rects.last().unwrap().2;
                    if at.x >= content.left() - DRAG_CARD_EDGE_OUTER_SLACK
                        && at.x <= first_col.left() + px(26.)
                    {
                        return Some(BlockDropTarget::ColumnSplit {
                            columns: top_id,
                            index: 0,
                        });
                    }
                    if at.x >= last_col.right() - px(26.)
                        && at.x <= content.right() + DRAG_CARD_EDGE_OUTER_SLACK
                    {
                        return Some(BlockDropTarget::ColumnSplit {
                            columns: top_id,
                            index: cols.len(),
                        });
                    }
                    for pair in col_rects.windows(2) {
                        let (_, _, left_b) = pair[0];
                        let (right_ix, _, right_b) = pair[1];
                        if at.x >= left_b.right() - px(12.) && at.x <= right_b.left() + px(12.) {
                            return Some(BlockDropTarget::ColumnSplit {
                                columns: top_id,
                                index: right_ix,
                            });
                        }
                    }
                }
                // Let the very top/bottom 6px border of the whole Columns row fall through to TopGap.
                if at.y < top_b.top() + px(6.) || at.y > top_b.bottom() - px(6.) {
                    return None;
                }
                // Pick the column under or nearest to `at`.
                let (_, col_id, _) = col_rects
                    .iter()
                    .min_by(|(_, _, a), (_, _, b)| {
                        let dx = |r: Bounds<Pixels>| {
                            if at.x < r.left() { r.left() - at.x }
                            else if at.x > r.right() { at.x - r.right() }
                            else { px(0.) }
                        };
                        let dy = |r: Bounds<Pixels>| {
                            if at.y < r.top() { r.top() - at.y }
                            else if at.y > r.bottom() { at.y - r.bottom() }
                            else { px(0.) }
                        };
                        if side_by_side {
                            dx(*a).partial_cmp(&dx(*b)).unwrap_or(std::cmp::Ordering::Equal)
                        } else {
                            dy(*a).partial_cmp(&dy(*b)).unwrap_or(std::cmp::Ordering::Equal)
                        }
                    })
                    .copied()?;
                let child_bounds = self.column_child_bounds(col_id);
                let col_children_len = doc.children(col_id).len();
                let slot = child_bounds
                    .iter()
                    .find(|(_, _, b)| at.y < b.center().y)
                    .map(|(ix, _, _)| *ix)
                    .unwrap_or(col_children_len);
                return Some(BlockDropTarget::ColumnGap {
                    column: col_id,
                    index: slot,
                });
            }

            // Regular top-level block: check left/right edge vertical blue bar to create 2 columns.
            if matches!(
                doc.kind(top_id),
                Some(BlockKindData::FrontMatter { .. } | BlockKindData::FootnoteSection)
            ) || blocks.contains(&top_id)
                || dragged_sole_list == Some(top_id)
                || f32::from(content.size.width) < NARROW_STACK_WIDTH_PX
            {
                continue;
            }
            let inset_y = if top_b.size.height >= px(32.) { px(4.) } else { px(0.) };
            if at.y < top_b.top() + inset_y || at.y > top_b.bottom() - inset_y {
                continue;
            }
            let edge_w = (content.size.width * 0.16).clamp(px(36.), px(64.));
            if at.x >= content.left() - DRAG_CARD_EDGE_OUTER_SLACK
                && at.x <= content.left() + edge_w
            {
                return Some(BlockDropTarget::BesideBlock {
                    block: top_id,
                    after: false,
                });
            }
            if at.x >= content.right() - edge_w
                && at.x <= content.right() + DRAG_CARD_EDGE_OUTER_SLACK
            {
                return Some(BlockDropTarget::BesideBlock {
                    block: top_id,
                    after: true,
                });
            }
        }
        None
    }

    pub(super) fn drop_target_at(&self, at: Point<Pixels>, blocks: &[BlockId]) -> Option<BlockDropTarget> {
        if let Some(col_target) = self.column_drop_target_at(at, blocks) {
            return Some(col_target);
        }
        let Some(dragged_item) = self.is_single_reorderable_item_drag(blocks) else {
            if self
                .top_level_bounds()
                .iter()
                .any(|(_, id, bounds)| {
                    self.model.doc.kind(*id) == Some(&BlockKindData::FootnoteSection)
                        && bounds.contains(&at)
                })
            {
                return None;
            }
            return self.block_insertion_gap_at(at).map(BlockDropTarget::TopGap);
        };
        let dragged_from_footnotes = self
            .model
            .doc
            .parent(dragged_item)
            .is_some_and(|parent| {
                matches!(self.model.doc.kind(parent), Some(BlockKindData::FootnoteSection))
            });
        if let Some(handle) = &self.scroll_handle {
            let viewport = handle.bounds();
            if !viewport.is_empty() && !viewport.contains(&at) {
                return None;
            }
        }
        let doc = &self.model.doc;
        let targets = self.handle_targets();
        if targets.is_empty() {
            return None;
        }
        let has_header = doc
            .children(doc.root)
            .first()
            .and_then(|id| doc.kind(*id))
            .is_some_and(|k| matches!(k, BlockKindData::FrontMatter { .. }));

        let gap_ix = targets
            .iter()
            .position(|t| at.y < t.bounds.center().y)
            .unwrap_or(targets.len());
        let prev = gap_ix.checked_sub(1).and_then(|i| targets.get(i));
        let next = targets.get(gap_ix);

        let list_gap_for = |item_id: BlockId, after: bool| -> Option<BlockDropTarget> {
            if !matches!(
                doc.kind(item_id),
                Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
            ) {
                return None;
            }
            let (list, ix) = doc.index_in_parent(item_id)?;
            let target_is_footnote = doc.kind(list)
                == Some(&BlockKindData::FootnoteSection);
            if dragged_from_footnotes != target_is_footnote {
                return None;
            }
            if doc.path(list).contains(&dragged_item) {
                return None;
            }
            Some(BlockDropTarget::ListGap {
                list,
                index: if after { ix + 1 } else { ix },
            })
        };

        if let (Some(p), Some(n)) = (prev, next) {
            let next_is_footnote = doc
                .path(n.block)
                .get(1)
                .and_then(|top| doc.kind(*top))
                == Some(&BlockKindData::FootnoteSection);
            if next_is_footnote {
                return list_gap_for(n.block, false);
            }
            if let (Some((p_list, _)), Some((n_list, n_ix))) = (
                matches!(
                    doc.kind(p.block),
                    Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
                )
                    .then(|| doc.index_in_parent(p.block))
                    .flatten(),
                matches!(
                    doc.kind(n.block),
                    Some(BlockKindData::ListItem { .. } | BlockKindData::Footnote { .. })
                )
                    .then(|| doc.index_in_parent(n.block))
                    .flatten(),
            ) {
                if p_list == n_list
                    && (doc.kind(p_list) == Some(&BlockKindData::FootnoteSection))
                        == dragged_from_footnotes
                    && !doc.path(n_list).contains(&dragged_item)
                {
                    return Some(BlockDropTarget::ListGap {
                        list: n_list,
                        index: n_ix,
                    });
                }
                if let Some(gap) = list_gap_for(p.block, true) {
                    return Some(gap);
                }
                if let Some(gap) = list_gap_for(n.block, false) {
                    return Some(gap);
                }
            }
            let top_block = doc.path(n.block).get(1).copied()?;
            let (_, root_ix) = doc.index_in_parent(top_block)?;
            return (!dragged_from_footnotes)
                .then_some(BlockDropTarget::TopGap(root_ix.max(usize::from(has_header))));
        }

        if let Some(n) = next {
            if let Some(gap) = list_gap_for(n.block, false) {
                return Some(gap);
            }
            if !dragged_from_footnotes
                && doc
                    .path(n.block)
                    .get(1)
                    .and_then(|top| doc.kind(*top))
                    == Some(&BlockKindData::FootnoteSection)
            {
                return None;
            }
            let top_block = doc.path(n.block).get(1).copied()?;
            let (_, root_ix) = doc.index_in_parent(top_block)?;
            return (!dragged_from_footnotes)
                .then_some(BlockDropTarget::TopGap(root_ix.max(usize::from(has_header))));
        }

        if let Some(p) = prev {
            if let Some(gap) = list_gap_for(p.block, true) {
                return Some(gap);
            }
            let top_block = doc.path(p.block).get(1).copied()?;
            let (_, root_ix) = doc.index_in_parent(top_block)?;
            return (!dragged_from_footnotes).then_some(BlockDropTarget::TopGap(root_ix + 1));
        }

        None
    }

    /// Arm reordering from a host-provided handle for a top-level document block.
    /// When `block` belongs to an active top-level multi-block selection, drags the whole group.
    pub fn arm_top_block_drag(&mut self, block: BlockId, at: Point<Pixels>) {
        let doc = &self.model.doc;
        if self.readonly
            || doc.parent(block) != Some(doc.root)
            || matches!(
                doc.kind(block),
                Some(BlockKindData::FrontMatter { .. } | BlockKindData::FootnoteSection)
            )
        {
            self.block_drag = None;
            return;
        }
        let blocks = match self.model.selected_blocks() {
            Some((parent, range)) if parent == doc.root => {
                let slice: Vec<BlockId> = doc
                    .children(parent)
                    .get(range)
                    .unwrap_or_default()
                    .iter()
                    .copied()
                    .filter(|id| !matches!(doc.kind(*id), Some(BlockKindData::FrontMatter { .. })))
                    .collect();
                if slice
                    .iter()
                    .any(|id| doc.kind(*id) == Some(&BlockKindData::FootnoteSection))
                {
                    self.block_drag = None;
                    return;
                }
                if slice.contains(&block) {
                    slice
                } else {
                    vec![block]
                }
            }
            _ => vec![block],
        };
        self.block_drag = Some(self.new_block_drag(blocks, at));
    }

    /// Whether the armed press has crossed the drag threshold and owns the gesture.
    pub fn is_block_dragging(&self) -> bool {
        self.block_drag.as_ref().is_some_and(|drag| drag.active)
    }

    /// Current lift-in progress for an active block drag (light snappy pop curve).
    pub(crate) fn block_drag_lift(&self, reduce_motion: bool) -> (f32, bool) {
        let Some(started) = self.block_drag.as_ref().filter(|d| d.active).and_then(|d| d.started_at) else {
            return (1., false);
        };
        if reduce_motion {
            return (1., false);
        }
        folio_ui::lift_pop_curve(started.elapsed().as_secs_f32())
    }

    /// Steps the human-hand smoothed pointer follower for an active block drag.
    pub(crate) fn step_block_drag_follower(
        &mut self,
        now: std::time::Instant,
        reduce_motion: bool,
    ) -> Option<(Point<Pixels>, bool)> {
        let drag = self.block_drag.as_mut().filter(|d| d.active)?;
        Some(drag.follower.step(now, reduce_motion))
    }

    /// Updates and advances staggered ripple avoidance around the active block drop gap.
    pub(crate) fn step_block_ripple(
        &self,
        now: std::time::Instant,
        reduce_motion: bool,
    ) -> bool {
        let mut ripple = self.block_ripple.borrow_mut();
        let active_target = self
            .block_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|drag| {
                // Hide ripple when hovering original slot or outside valid drop targets.
                self.drop_indicator()?;
                self.drop_target_at(drag.current, &drag.blocks)
                    .map(|target| (drag, target))
            });

        match active_target {
            Some((drag, BlockDropTarget::TopGap(to))) => {
                let doc = &self.model.doc;
                let children = doc.children(doc.root);
                let mut before = Vec::new();
                let mut after = Vec::new();
                for (ix, &id) in children.iter().enumerate() {
                    if drag.blocks.contains(&id)
                        || matches!(
                            doc.kind(id),
                            Some(
                                BlockKindData::FrontMatter { .. }
                                    | BlockKindData::FootnoteSection
                            )
                        )
                    {
                        continue;
                    }
                    if ix < to {
                        before.push(id);
                    } else {
                        after.push(id);
                    }
                }
                let mut neighbors = Vec::with_capacity(14);
                for (n, &id) in before.iter().rev().take(7).enumerate() {
                    neighbors.push((id, -1.0_f32, n));
                }
                for (n, &id) in after.iter().take(7).enumerate() {
                    neighbors.push((id, 1.0_f32, n));
                }
                let gap_id = (1u64 << 60) ^ (to as u64);
                ripple.set_gap(gap_id, neighbors, now);
            }
            Some((drag, BlockDropTarget::ColumnGap { column, index })) => {
                let doc = &self.model.doc;
                let children = doc.children(column);
                let mut before = Vec::new();
                let mut after = Vec::new();
                for (ix, &id) in children.iter().enumerate() {
                    if drag.blocks.contains(&id) {
                        continue;
                    }
                    if ix < index {
                        before.push(id);
                    } else {
                        after.push(id);
                    }
                }
                let mut neighbors = Vec::with_capacity(14);
                for (n, &id) in before.iter().rev().take(7).enumerate() {
                    neighbors.push((id, -1.0_f32, n));
                }
                for (n, &id) in after.iter().take(7).enumerate() {
                    neighbors.push((id, 1.0_f32, n));
                }
                let gap_id = (2u64 << 60) ^ (column.as_u64().rotate_left(16)) ^ (index as u64);
                ripple.set_gap(gap_id, neighbors, now);
            }
            Some((drag, BlockDropTarget::ListGap { list, index })) => {
                let doc = &self.model.doc;
                let children = doc.children(list);
                let mut before = Vec::new();
                let mut after = Vec::new();
                for (ix, &id) in children.iter().enumerate() {
                    if drag.blocks.contains(&id) {
                        continue;
                    }
                    if ix < index {
                        before.push(id);
                    } else {
                        after.push(id);
                    }
                }
                let mut neighbors = Vec::with_capacity(14);
                for (n, &id) in before.iter().rev().take(7).enumerate() {
                    neighbors.push((id, -1.0_f32, n));
                }
                for (n, &id) in after.iter().take(7).enumerate() {
                    neighbors.push((id, 1.0_f32, n));
                }
                let gap_id = (3u64 << 60) ^ (list.as_u64().rotate_left(16)) ^ (index as u64);
                ripple.set_gap(gap_id, neighbors, now);
            }
            _ => {
                ripple.clear_gap(now);
            }
        }
        ripple.advance(now, reduce_motion)
    }

    /// Cancel an active block drag (e.g. Escape) and smoothly snap back to original place.
    pub(crate) fn cancel_block_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.block_drag.take() else {
            return false;
        };
        let now = std::time::Instant::now();
        self.block_ripple.borrow_mut().clear_gap(now);
        if drag.active {
            let lift = drag
                .started_at
                .map(|t0| folio_ui::lift_pop_curve(t0.elapsed().as_secs_f32()).0)
                .unwrap_or(1.);
            let card_origin = block_drag_card_origin(drag.follower.current(), drag.grab_offset, lift);
            self.block_drop_settle = Some(BlockDropSettle {
                blocks: drag.blocks,
                card_origin,
                moved: false,
                started_at: now,
            });
            cx.emit(BlockEditorEvent::BlockDragEnded);
            cx.notify();
            return true;
        }
        false
    }

    /// D22: pointer moved with the button down. Returns whether a block
    /// drag owns the move (no text selection then).
    pub(crate) fn block_drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        use gpui::px;
        let Some(mut drag) = self.block_drag.clone() else {
            return false;
        };
        let now = std::time::Instant::now();
        if !drag.active {
            let d = at - drag.start;
            if d.x.abs().max(d.y.abs()) < px(6.) {
                return false;
            }
            drag.active = true;
            drag.started_at = Some(now);
            drag.follower = folio_ui::PointerFollower::new(at, now);
            self.block_drop_settle = None;
            self.block_drop_indicator.borrow_mut().reset();
            self.dragging = false;
            self.marquee = None;
            self.end_composition();
            if let (Some(&anchor), Some(&head)) = (drag.blocks.first(), drag.blocks.last()) {
                let _ = self.model.set_selection(BlockSelection::Blocks { anchor, head });
                self.selection_changed(cx);
            }
        }
        drag.current = at;
        drag.follower.set_target(at);
        self.block_drag = Some(drag);
        cx.notify();
        true
    }

    /// D22: button released. Drops an active drag (one undo step).
    pub(crate) fn finish_block_drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.block_drag.take() else {
            return;
        };
        let now = std::time::Instant::now();
        self.block_ripple.borrow_mut().clear_gap(now);
        if drag.active {
            let lift = drag
                .started_at
                .map(|t0| folio_ui::lift_pop_curve(t0.elapsed().as_secs_f32()).0)
                .unwrap_or(1.);
            let card_origin = block_drag_card_origin(drag.follower.current(), drag.grab_offset, lift);
            let mut moved = false;
            // Resolve against the current layout and release position, including any scroll.
            if let Some(target) = self.drop_target_at(at, &drag.blocks) {
                let before_rev = self.model.structure_revision();
                self.model.break_coalescing();
                if let Some(item) = self.is_single_reorderable_item_drag(&drag.blocks) {
                    self.edit(
                        EditOrigin::Command("move_list_item"),
                        |m| m.move_list_item_to(item, target).map(|_| ()),
                        cx,
                    );
                } else {
                    self.edit(
                        EditOrigin::Command("move_block_to"),
                        |m| m.move_blocks_to_target(&drag.blocks, target).map(|_| ()),
                        cx,
                    );
                }
                self.model.break_coalescing();
                // Keep the viewport anchored where the user dropped the block(s).
                self.reveal.set(false);
                self.scroll_glide.borrow_mut().cancel();
                moved = self.model.structure_revision() != before_rev;
            }
            self.block_drop_settle = Some(BlockDropSettle {
                blocks: drag.blocks,
                card_origin,
                moved,
                started_at: now,
            });
            cx.emit(BlockEditorEvent::BlockDragEnded);
            cx.notify();
        }
    }

    /// D22: where to paint the drop indicator of an active drag: a line in
    /// a valid reorder gap, spanning the editor's content column (or list indent).
    pub(crate) fn drop_indicator(&self) -> Option<Bounds<Pixels>> {
        use gpui::{point, px, size};
        let drag = self.block_drag.as_ref().filter(|d| d.active)?;
        // Scrolling changes the hit geometry even while the pointer stays still.
        let target = self.drop_target_at(drag.current, &drag.blocks)?;
        let content = self.frame.borrow().content?;
        let doc = &self.model.doc;

        match target {
            BlockDropTarget::TopGap(to) => {
                if let Some(item) = self.is_single_reorderable_item_drag(&drag.blocks) {
                    if let Some((orig_list, _)) = doc.index_in_parent(item)
                        && doc.parent(orig_list) == Some(doc.root)
                        && doc.children(orig_list).len() == 1
                        && let Some((_, root_ix)) = doc.index_in_parent(orig_list)
                        && (root_ix..=root_ix + 1).contains(&to)
                    {
                        return None;
                    }
                } else {
                    let first = *drag.blocks.first()?;
                    let (parent, start) = doc.index_in_parent(first)?;
                    let end = start + drag.blocks.len();
                    if parent == doc.root && (start..=end).contains(&to) {
                        return None;
                    }
                }
                self.block_insertion_line(to)
            }
            BlockDropTarget::ListGap { list, index } => {
                let dragged_item = self.is_single_reorderable_item_drag(&drag.blocks)?;
                if let Some((orig_list, orig_ix)) = doc.index_in_parent(dragged_item)
                    && orig_list == list
                    && (index == orig_ix || index == orig_ix + 1)
                {
                    return None;
                }
                let list_children = doc.children(list);
                let targets = self.handle_targets();
                let prev_bounds = index
                    .checked_sub(1)
                    .and_then(|i| list_children.get(i))
                    .and_then(|id| targets.iter().find(|t| t.block == *id))
                    .map(|t| t.bounds);
                let next_bounds = list_children
                    .get(index)
                    .and_then(|id| targets.iter().find(|t| t.block == *id))
                    .map(|t| t.bounds);
                let (y, left) = match (prev_bounds, next_bounds) {
                    (Some(a), Some(b)) => ((a.bottom() + b.top()) / 2., a.left().min(b.left())),
                    (None, Some(b)) => (b.top() - px(3.), b.left()),
                    (Some(a), None) => (a.bottom() + px(3.), a.left()),
                    (None, None) => return None,
                };
                let right_bound = self
                    .frame
                    .borrow()
                    .column_bounds_for_block(list)
                    .map(|c| c.right())
                    .unwrap_or_else(|| content.right());
                let line_left = left.max(content.left());
                let line_width = (right_bound - line_left).max(px(24.));
                Some(gpui::Bounds::new(
                    point(line_left, y - px(1.)),
                    size(line_width, px(2.)),
                ))
            }
            BlockDropTarget::ColumnGap { column, index } => {
                let first = *drag.blocks.first()?;
                if let Some((parent, start)) = doc.index_in_parent(first)
                    && parent == column
                    && (start..=start + drag.blocks.len()).contains(&index)
                {
                    return None;
                }
                let col_b = *self.frame.borrow().column_boxes.get(&column)?;
                let child_bounds = self.column_child_bounds(column);
                let prev = child_bounds.iter().rev().find(|(ix, _, _)| *ix < index);
                let next = child_bounds.iter().find(|(ix, _, _)| *ix >= index);
                let y = match (prev, next) {
                    (Some((_, _, a)), Some((_, _, b))) => (a.bottom() + b.top()) / 2.,
                    (None, Some((_, _, b))) => b.top() - px(3.),
                    (Some((_, _, a)), None) => a.bottom() + px(3.),
                    (None, None) => col_b.top() + px(2.),
                };
                Some(Bounds::new(
                    point(col_b.left(), y - px(1.)),
                    size(col_b.size.width.max(px(24.)), px(2.5)),
                ))
            }
            BlockDropTarget::BesideBlock { block, after } => {
                let (_, _, b) = self
                    .top_level_bounds()
                    .into_iter()
                    .find(|(_, id, _)| *id == block)?;
                let x = if after {
                    content.right() + px(3.)
                } else {
                    content.left() - px(6.5)
                };
                Some(Bounds::new(
                    point(x, b.top()),
                    size(px(3.5), b.size.height.max(px(24.))),
                ))
            }
            BlockDropTarget::ColumnSplit { columns, index } => {
                let frame = self.frame.borrow();
                let cols_b = *frame.columns_boxes.get(&columns)?;
                let cols = doc.children(columns);
                let x = if index == 0 {
                    content.left() - px(6.5)
                } else if index >= cols.len() {
                    content.right() + px(3.)
                } else {
                    let left_b = frame.column_boxes.get(&cols[index - 1])?;
                    let right_b = frame.column_boxes.get(&cols[index])?;
                    (left_b.right() + right_b.left()) / 2. - px(1.75)
                };
                Some(Bounds::new(
                    point(x, cols_b.top()),
                    size(px(3.5), cols_b.size.height.max(px(28.))),
                ))
            }
        }
    }

    /// Subtle preview highlight zone during active block drag into/beside columns.
    /// Returns `(bounds, fill_alpha, is_new_column)`.
    pub(crate) fn drop_preview_zone(&self) -> Option<(Bounds<Pixels>, f32, bool)> {
        use gpui::{point, px, size};
        let drag = self.block_drag.as_ref().filter(|d| d.active)?;
        let target = self.drop_target_at(drag.current, &drag.blocks)?;
        let content = self.frame.borrow().content?;
        let doc = &self.model.doc;
        match target {
            BlockDropTarget::BesideBlock { block, after } => {
                let (_, _, b) = self
                    .top_level_bounds()
                    .into_iter()
                    .find(|(_, id, _)| *id == block)?;
                let band_w = (content.size.width * 0.34).clamp(px(96.), px(220.));
                let x = if after {
                    content.right() - band_w
                } else {
                    content.left()
                };
                Some((
                    Bounds::new(point(x, b.top() - px(2.)), size(band_w, (b.size.height + px(4.)).max(px(28.)))),
                    0.095,
                    true,
                ))
            }
            BlockDropTarget::ColumnSplit { columns, index } => {
                let frame = self.frame.borrow();
                let cols_b = *frame.columns_boxes.get(&columns)?;
                let cols = doc.children(columns);
                let band_w = px(44.);
                let x = if index == 0 {
                    content.left() - px(4.)
                } else if index >= cols.len() {
                    content.right() - band_w + px(4.)
                } else {
                    let left_b = frame.column_boxes.get(&cols[index - 1])?;
                    let right_b = frame.column_boxes.get(&cols[index])?;
                    (left_b.right() + right_b.left()) / 2. - band_w / 2.
                };
                Some((
                    Bounds::new(point(x, cols_b.top() - px(2.)), size(band_w, (cols_b.size.height + px(4.)).max(px(32.)))),
                    0.095,
                    true,
                ))
            }
            BlockDropTarget::ColumnGap { column, .. } => {
                let col_b = *self.frame.borrow().column_boxes.get(&column)?;
                Some((
                    Bounds::from_corners(
                        point(col_b.left() - px(5.), col_b.top() - px(4.)),
                        point(col_b.right() + px(5.), col_b.bottom() + px(4.)),
                    ),
                    0.04,
                    false,
                ))
            }
            _ => None,
        }
    }

    pub(crate) fn block_insertion_line(&self, gap: usize) -> Option<Bounds<Pixels>> {
        let content = self.frame.borrow().content?;
        let blocks = self.top_level_bounds();
        let prev = blocks.iter().rev().find(|(ix, _, _)| *ix < gap);
        let next = blocks.iter().find(|(ix, _, _)| *ix >= gap);
        let y = match (prev, next) {
            (Some((_, _, a)), Some((_, _, b))) => (a.bottom() + b.top()) / 2.,
            (None, Some((_, _, b))) => b.top() - px(3.),
            (Some((_, _, a)), None) => a.bottom() + px(3.),
            (None, None) => return None,
        };
        Some(Bounds::new(
            point(content.left(), y - px(1.)),
            size(content.size.width, px(2.)),
        ))
    }

    fn current_scroll_offset(&self) -> Point<Pixels> {
        self.scroll_handle
            .as_ref()
            .map_or_else(Point::default, |scroll| scroll.offset())
    }

    /// Whether `at` falls in blank space (outer margins, inter-block gaps, or
    /// empty whitespace to the right of a short text line) rather than on text,
    /// a table cell, a code block body, or an atomic block.
    pub(crate) fn is_blank_at(&self, at: Point<Pixels>) -> bool {
        use gpui::px;
        let frame = self.frame.borrow();
        if frame.grids.iter().any(|g| g.bounds.contains(&at))
            || frame.cell_boxes.values().any(|b| b.contains(&at))
            || frame.table_viewports.values().any(|b| b.contains(&at))
        {
            return false;
        }
        if frame.content.is_some_and(|c| !c.contains(&at)) {
            return true;
        }
        for leaf in &frame.leaves {
            let b = leaf.bounds();
            if at.y < b.top() || at.y > b.bottom() {
                continue;
            }
            if leaf.info.atomic {
                if b.contains(&at) {
                    return false;
                }
                continue;
            }
            if matches!(
                self.model.doc.kind(leaf.info.block),
                Some(BlockKindData::CodeBlock { .. })
            ) {
                if b.contains(&at) {
                    return false;
                }
                continue;
            }
            if at.x < b.left() - px(4.) {
                continue;
            }
            let offset = leaf.offset_at(at);
            let caret_x = leaf.caret_point(offset).x;
            let slack = (leaf.line_height() * 0.6).max(px(16.));
            if (at.x - caret_x).abs() <= slack {
                return false;
            }
        }
        true
    }

    /// Arm a marquee block selection from the host's outer blank area (margins
    /// or trailing space outside the editor column). Returns `true` if armed.
    pub fn begin_outer_marquee(&mut self, at: Point<Pixels>) -> bool {
        if self.dragging
            || self.marquee.is_some()
            || self.block_drag.is_some()
            || self.image_resize.is_some()
            || self.is_table_interacting()
            || !self.is_blank_at(at)
        {
            return false;
        }
        self.marquee = Some(MarqueeSelection {
            start_window: at,
            start_scroll: self.current_scroll_offset(),
            current: at,
            active: false,
            anchor_block: None,
            from_outer_blank: true,
        });
        true
    }

    /// Arm a marquee block selection from blank space inside the editor column.
    pub(crate) fn arm_inner_marquee(&mut self, at: Point<Pixels>) {
        self.marquee = Some(MarqueeSelection {
            start_window: at,
            start_scroll: self.current_scroll_offset(),
            current: at,
            active: false,
            anchor_block: None,
            from_outer_blank: false,
        });
    }

    pub fn is_marquee_active(&self) -> bool {
        self.marquee.as_ref().is_some_and(|m| m.active)
    }

    pub(crate) fn has_marquee(&self) -> bool {
        self.marquee.is_some()
    }

    /// Active marquee rectangle in current window coordinates, compensated for
    /// any scroll that occurred since the drag began.
    pub(crate) fn marquee_rect(&self) -> Option<Bounds<Pixels>> {
        let m = self.marquee.as_ref().filter(|m| m.active)?;
        let start = m.start_window + (self.current_scroll_offset() - m.start_scroll);
        let end = m.current;
        Some(Bounds::from_corners(
            gpui::point(start.x.min(end.x), start.y.min(end.y)),
            gpui::point(start.x.max(end.x), start.y.max(end.y)),
        ))
    }

    pub(super) fn apply_marquee_selection(&mut self, cx: &mut Context<Self>) {
        let Some(rect) = self.marquee_rect() else {
            return;
        };
        let content = self.frame.borrow().content;
        let overlaps_content_x =
            content.is_none_or(|c| c.left() < rect.right() && c.right() > rect.left());
        if !overlaps_content_x {
            if let Some(m) = self.marquee.as_mut() {
                m.anchor_block = None;
            }
            if self.model.is_block_selection() {
                self.collapse_blocks(false, cx);
            }
            return;
        }
        let targets = self.handle_targets();
        let mut hit_first: Option<BlockId> = None;
        let mut hit_last: Option<BlockId> = None;
        for target in &targets {
            let b = target.bounds;
            let row = if let Some(c) = content {
                Bounds::from_corners(
                    gpui::point(c.left().min(b.left()), b.top()),
                    gpui::point(c.right().max(b.right()), b.bottom()),
                )
            } else {
                b
            };
            let intersects = row.left() < rect.right()
                && row.right() > rect.left()
                && row.top() < rect.bottom()
                && row.bottom() > rect.top();
            if intersects {
                if hit_first.is_none() {
                    hit_first = Some(target.block);
                }
                hit_last = Some(target.block);
            }
        }
        if let (Some(lo), Some(hi)) = (hit_first, hit_last) {
            let start_y = self.marquee.as_ref().map_or(rect.top(), |m| {
                (m.start_window + (self.current_scroll_offset() - m.start_scroll)).y
            });
            let current_y = self.marquee.as_ref().map_or(rect.bottom(), |m| m.current.y);
            let anchor_block = {
                let m = self.marquee.as_mut().expect("active marquee");
                *m.anchor_block
                    .get_or_insert(if start_y <= current_y { lo } else { hi })
            };
            let doc = &self.model.doc;
            let rank_of = |block: BlockId| doc.order.rank(doc.first_leaf_in(block).block);
            let (final_first, final_last) = if doc.get(anchor_block).is_some() {
                let active_edge = if start_y <= current_y { hi } else { lo };
                if rank_of(anchor_block) <= rank_of(active_edge) {
                    (anchor_block, active_edge)
                } else {
                    (active_edge, anchor_block)
                }
            } else {
                (lo, hi)
            };
            let next = BlockSelection::Blocks {
                anchor: final_first,
                head: final_last,
            };
            if *self.model.selection() != next {
                let _ = self.model.set_selection(next);
                self.selection_changed(cx);
            }
        } else {
            if let Some(m) = self.marquee.as_mut() {
                m.anchor_block = None;
            }
            if self.model.is_block_selection() {
                self.collapse_blocks(false, cx);
            }
        }
    }

    /// Update an armed or active marquee on pointer move. Returns `true` when
    /// the marquee owns the drag (suppressing text drag selection).
    pub(crate) fn update_marquee(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        use gpui::px;
        let Some(m) = self.marquee.as_mut() else {
            return false;
        };
        m.current = at;
        if !m.active {
            let d = at - m.start_window;
            if d.x.abs().max(d.y.abs()) < px(4.) {
                return true;
            }
            m.active = true;
            self.dragging = false;
            self.end_composition();
        }
        self.apply_marquee_selection(cx);
        cx.notify();
        true
    }

    /// Finish the marquee gesture on mouse-up. An unactivated press in the outer
    /// blank area behaves like a normal click (places the caret nearest `at`).
    pub(crate) fn finish_marquee(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(m) = self.marquee.take() else {
            return;
        };
        if m.active {
            cx.notify();
        } else if m.from_outer_blank {
            self.mouse_at(at, false, cx);
        }
    }

    /// Desired per-frame vertical scroll delta for an active drag at a viewport edge.
    fn drag_autoscroll_delta(&self) -> Option<Pixels> {
        use gpui::px;
        let scroll = self.scroll_handle.as_ref()?;
        let viewport = scroll.bounds();
        if viewport.is_empty() {
            return None;
        }
        let y = if let Some(drag) = self.block_drag.as_ref().filter(|drag| drag.active) {
            if drag.current.x < viewport.left() || drag.current.x > viewport.right() {
                return None;
            }
            drag.current.y
        } else {
            self.marquee.as_ref().filter(|m| m.active)?.current.y
        };
        let edge = px(44.).min(viewport.size.height / 2.);
        let delta = if y < viewport.top() + edge {
            px(10. * f32::from((viewport.top() + edge - y) / edge).clamp(0.15, 2.0))
        } else if y > viewport.bottom() - edge {
            px(-10. * f32::from((y - (viewport.bottom() - edge)) / edge).clamp(0.15, 2.0))
        } else {
            return None;
        };
        let cur = scroll.offset();
        let max = scroll.max_offset();
        let next_y = (cur.y + delta).clamp(-max.y, px(0.));
        ((next_y - cur.y).abs() >= px(0.5)).then_some(next_y - cur.y)
    }

    pub(crate) fn drag_needs_autoscroll(&self) -> bool {
        self.drag_autoscroll_delta().is_some()
    }

    pub(crate) fn step_drag_autoscroll(&mut self, cx: &mut Context<Self>) {
        // The gesture may have ended since the frame was requested.
        let Some(delta_y) = self.drag_autoscroll_delta() else {
            return;
        };
        if let Some(scroll) = &self.scroll_handle {
            let cur = scroll.offset();
            scroll.set_offset(gpui::point(cur.x, cur.y + delta_y));
        }
        self.apply_marquee_selection(cx);
        cx.notify();
    }

    /// The code block (by the strip left of its text, inside the block's padding)
    /// whose handle is under `at`. Whole-table selection/drag is handled by the
    /// host's unified six-dot block handle instead of a separate corner square.
    pub(crate) fn block_handle_at(&self, at: Point<Pixels>) -> Option<BlockId> {
        use gpui::px;
        let in_edge = |b: &Bounds<Pixels>| {
            at.y >= b.top() && at.y < b.bottom() && at.x < b.left() && at.x >= b.left() - px(24.)
        };
        let frame = self.frame.borrow();
        frame
            .leaves
            .iter()
            .find(|leaf| self.model.doc.plain(leaf.info.block).is_some() && in_edge(&leaf.bounds()))
            .map(|leaf| leaf.info.block)
    }

    /// The start of the inline atom drawn under the window point `at` in
    /// the leaf a hit test found.
    fn atom_under(&self, pos: BlockPosition, at: Point<Pixels>) -> Option<BlockPosition> {
        let frame = self.frame.borrow();
        let range = frame.leaf(pos.block)?.atom_at(at)?;
        Some(BlockPosition::new(pos.block, range.start))
    }

}