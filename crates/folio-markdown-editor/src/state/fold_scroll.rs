//! Content folding, fold animations & scroll anchors, and smooth wheel/glide scrolling.

use super::*;

impl BlockEditorState {
    pub(crate) fn is_fold_open(&self, id: BlockId) -> bool {
        match self.model.doc.kind(id) {
            Some(super::kind::BlockKindData::Fold { initially_open, .. }) => {
                self.fold_open.get(&id).copied().unwrap_or(*initially_open)
            }
            Some(super::kind::BlockKindData::CodeBlock { .. } | super::kind::BlockKindData::Table { .. })
                if self.content_folding => {
                self.fold_open.get(&id).copied().unwrap_or(true)
            }
            _ => true,
        }
    }

    fn reveal_fold_ancestors(&mut self, block: BlockId) -> bool {
        let path = self.model.doc.path(block);
        let mut changed = false;
        for pair in path.windows(2) {
            let fold = pair[0];
            if matches!(self.model.doc.kind(fold), Some(super::kind::BlockKindData::Fold { .. }))
                && self.model.doc.children(fold).first() != Some(&pair[1])
                && !self.is_fold_open(fold)
            {
                self.fold_open.insert(fold, true);
                // Explicit navigation needs body geometry in the very next frame.
                self.fold_motion.remove(&fold);
                changed = true;
            }
        }
        if changed {
            self.invalidate_fold_height(&path);
        }
        changed
    }

    pub(crate) fn invalidate_fold_height(&self, path: &[BlockId]) {
        let mut cull = self.cull.borrow_mut();
        // A top-level block or long-list chunk owns all nested fold heights.
        if let Some(index) = path.iter().find_map(|id| cull.index.unit_index(*id)) {
            let unit = cull.index.unit(index).id;
            // Keep the indexed height until prepaint measures the new layout.
            // Drop the cached measurement so a shorter block can replace it.
            cull.heights.remove(&unit);
        }
    }

    pub(crate) fn toggle_fold(&mut self, fold: BlockId, cx: &mut Context<Self>) {
        let open = self.is_fold_open(fold);
        if open {
            let doc = &self.model.doc;
            let selected = doc.resolve_selection(self.model.selection()).ok();
            let body = &doc.children(fold)[1..];
            let intersects = selected.is_some_and(|range| body.iter().any(|id| {
                let start = doc.first_leaf_in(*id);
                let end = doc.last_leaf_in(*id);
                doc.cmp_positions(range.start, end).is_ok_and(|o| o.is_le())
                    && doc.cmp_positions(range.end, start).is_ok_and(|o| o.is_ge())
            }));
            if intersects {
                let title = doc.children(fold)[0];
                let pos = BlockPosition::new(title, doc.leaf_len(title).unwrap_or(0));
                self.end_composition();
                self.model.set_selection(BlockSelection::caret(pos)).expect("fold title is editable");
                self.selection_changed(cx);
                // The clicked header already provides the viewport position.
                self.reveal.set(false);
            }
        }
        if self.model.doc.children(fold).len() > 1 {
            self.start_fold_motion(fold, open, None, cx);
        } else {
            self.fold_motion.remove(&fold);
        }
        self.fold_open.insert(fold, !open);
        self.invalidate_fold_height(&self.model.doc.path(fold));
        cx.notify();
    }

    fn start_fold_motion(
        &mut self,
        block: BlockId,
        was_open: bool,
        scroll_anchor: Option<FoldScrollAnchor>,
        cx: &App,
    ) {
        if !cx.reduce_motion() {
            let now = cx.background_executor().now();
            let from = self.fold_motion.get(&block)
                .and_then(|motion| motion.progress(was_open, now))
                .unwrap_or(if was_open { 1.0 } else { 0.0 });
            let scroll_anchor = scroll_anchor.map(|mut anchor| {
                anchor.start_progress = from;
                anchor
            });
            let duration = if scroll_anchor.is_some() {
                FoldMotion::SCROLL_ANCHOR_DURATION
            } else {
                FoldMotion::DURATION
            };
            self.fold_motion.insert(
                block,
                FoldMotion {
                    from,
                    started_at: now,
                    duration,
                    scroll_anchor,
                },
            );
        } else {
            self.fold_motion.remove(&block);
        }
    }

    fn clear_fold_scroll_anchors(&mut self) {
        for motion in self.fold_motion.values_mut() {
            motion.scroll_anchor = None;
        }
        self.fold_scroll_anchor_active.set(false);
    }

    pub(crate) fn toggle_content_fold(&mut self, block: BlockId, cx: &mut Context<Self>) {
        self.toggle_content_fold_with_anchor(block, None, cx);
    }

    pub(crate) fn collapse_code_from_bottom(
        &mut self,
        block: BlockId,
        measured_top: Pixels,
        cx: &mut Context<Self>,
    ) {
        if !self.is_fold_open(block) {
            return;
        }
        let mut scroll_anchor = None;
        if let Some(scroll) = self.scroll_handle()
            && measured_top < scroll.bounds().top()
        {
            self.scroll_glide.borrow_mut().cancel();
            self.reveal.set(false);
            self.navigation_jump.set(None);
            let offset = scroll.offset();
            let delta = scroll.bounds().top() - measured_top;
            let target_y = (offset.y + delta).min(px(0.));
            if cx.reduce_motion() {
                scroll.set_offset(point(offset.x, target_y));
            } else if (target_y - offset.y).abs() > px(0.5) {
                scroll_anchor = Some(FoldScrollAnchor {
                    start_y: offset.y,
                    target_y,
                    start_progress: 1.0,
                });
            }
        }
        self.toggle_content_fold_with_anchor(block, scroll_anchor, cx);
    }

    fn toggle_content_fold_with_anchor(
        &mut self,
        block: BlockId,
        scroll_anchor: Option<FoldScrollAnchor>,
        cx: &mut Context<Self>,
    ) {
        let open = self.is_fold_open(block);
        if open && self.head_anchor().is_some_and(|(anchor, head)| {
            self.content_fold_for_leaf(anchor.block) == Some(block)
                || self.content_fold_for_leaf(head.block) == Some(block)
        })
        {
            self.end_composition();
            self.model.set_selection(BlockSelection::Blocks { anchor: block, head: block })
                .expect("a folded block can be selected as a whole");
            self.selection_changed(cx);
            // The header remains visible, so collapsing needs no caret scroll.
            self.reveal.set(false);
        }
        if open && self.table_menu.as_ref().is_some_and(|menu| menu.table == block) {
            self.table_menu = None;
        }
        let animate_kind = match self.model.doc.kind(block) {
            Some(super::kind::BlockKindData::CodeBlock { .. }) => true,
            Some(super::kind::BlockKindData::Table { .. }) => {
                if open
                    && let Some(grid) = self.frame.borrow().grids.iter().find(|g| g.table == block)
                    && let Some(&(_, row0_bottom)) = grid.rows.first()
                {
                    let removed_h = (grid.bounds.bottom() - row0_bottom).max(px(0.));
                    let natural_h = self
                        .fold_body_heights
                        .lock()
                        .expect("fold body heights")
                        .get(&block)
                        .copied();
                    let header_h = natural_h
                        .map(|natural| (natural - removed_h).max(px(1.)))
                        .unwrap_or_else(|| (row0_bottom - grid.bounds.top() + px(1.)).max(px(1.)));
                    self.fold_collapsed_heights
                        .lock()
                        .expect("fold collapsed heights")
                        .insert(block, header_h);
                }
                self.model.doc.children(block).len() > 1
            }
            _ => false,
        };
        if animate_kind {
            self.start_fold_motion(block, open, scroll_anchor, cx);
        } else {
            self.fold_motion.remove(&block);
        }
        self.fold_open.insert(block, !open);
        self.invalidate_fold_height(&self.model.doc.path(block));
        cx.notify();
    }

    /// Return the fold whose hidden content contains this caret leaf.
    fn content_fold_for_leaf(&self, leaf: BlockId) -> Option<BlockId> {
        let doc = &self.model.doc;
        match doc.kind(leaf)? {
            super::kind::BlockKindData::CodeBlock { .. } => Some(leaf),
            super::kind::BlockKindData::TableCell | super::kind::BlockKindData::HtmlTableCell(_) => {
                let (row, _) = doc.index_in_parent(leaf).expect("table cell has a row");
                let (table, row_index) = doc.index_in_parent(row).expect("table row has a table");
                (row_index > 0).then_some(table)
            }
            _ => None,
        }
    }

    fn reveal_content_fold(&mut self, leaf: BlockId) -> bool {
        let Some(block) = self.content_fold_for_leaf(leaf).filter(|id| !self.is_fold_open(*id)) else {
            return false;
        };
        self.fold_open.insert(block, true);
        self.fold_motion.remove(&block);
        self.invalidate_fold_height(&self.model.doc.path(block));
        true
    }

    pub(super) fn reveal_selection_folds(&mut self) {
        let blocks: Vec<_> = self.selection_ranges().into_iter().map(|(id, _)| id)
            .chain(self.head_anchor().into_iter().flat_map(|(a, h)| [a.block, h.block]))
            .collect();
        for block in blocks {
            self.reveal_fold_ancestors(block);
        }
        // Only endpoints need visible geometry. Copying across a folded block
        // can still include its full contents without expanding it.
        if self.content_folding && let Some((anchor, head)) = self.head_anchor() {
            self.reveal_content_fold(anchor.block);
            self.reveal_content_fold(head.block);
        }
    }

    pub(super) fn reveal_delete_neighbour(&mut self, forward: bool) -> bool {
        let Some(pos) = self.model.caret() else { return false; };
        let len = self.model.doc.leaf_len(pos.block).unwrap_or(0);
        if (forward && pos.offset != len) || (!forward && pos.offset != 0) {
            return false;
        }
        let leaves = self.model.doc.leaves();
        let Some(ix) = self.model.doc.order.rank(pos.block).map(|r| r as usize) else { return false; };
        let next = if forward { leaves.get(ix + 1) } else { ix.checked_sub(1).and_then(|i| leaves.get(i)) };
        next.copied().is_some_and(|id| self.reveal_fold_ancestors(id) | self.reveal_content_fold(id))
    }

    /// Blocks that are always laid out: the selection ends, the IME
    /// composition, and their ancestors.
    pub(crate) fn pinned_blocks(&self) -> Vec<BlockId> {
        let doc = &self.model.doc;
        let mut ids = match self.model.selection() {
            BlockSelection::Text { anchor, head } => vec![anchor.block, head.block],
            BlockSelection::Blocks { anchor, head } | BlockSelection::Cells { anchor, head } => {
                vec![*anchor, *head]
            }
        };
        if let Some((block, _)) = self.marked_range() {
            ids.push(block);
        }
        // Every ancestor, so a chunk of a long list holding the caret's item
        // is pinned too.
        ids.into_iter().flat_map(|id| doc.path(id)).collect()
    }

    /// Per-leaf selected byte ranges, for painting.
    pub(crate) fn selection_ranges(&self) -> Vec<(BlockId, Range<usize>)> {
        if let Some(cells) = self.model.selected_cells() {
            return cells
                .into_iter()
                .flatten()
                .map(|c| (c, 0..self.model.doc.leaf_len(c).unwrap_or(0)))
                .collect();
        }
        let Ok(range) = self.model.doc.resolve_selection(self.model.selection()) else {
            return Vec::new();
        };
        if range.is_collapsed() {
            return Vec::new();
        }
        self.model
            .text_ranges(range)
            .into_iter()
            .map(|(id, lo, hi)| (id, lo..hi))
            .collect()
    }

    pub(crate) fn marked_range(&self) -> Option<(BlockId, Range<usize>)> {
        self.marked.as_ref().map(|m| (m.block, m.range.clone()))
    }

    /// Advance any active smooth scroll glide before layout so the scroll
    /// container paints the updated offset in the current frame (0-frame lag).
    /// Returns whether the glide still has remaining animation frames.
    pub fn advance_scroll_glide(&self, animate: bool) -> bool {
        let Some(handle) = self.scroll_handle.as_ref() else {
            self.scroll_glide.borrow_mut().cancel();
            return false;
        };
        if !self.scroll_glide.borrow().is_moving() {
            return false;
        }
        let offset = handle.offset();
        let current_y = f32::from(offset.y);
        let max_y = f32::from(handle.max_offset().y).max(0.0);
        // A drag between frames must also release the pending caret reveal,
        // otherwise prepaint immediately starts the same jump again.
        if self.scroll_glide.borrow_mut().sync_external(current_y, -max_y, 0.) {
            self.reveal.set(false);
            self.navigation_jump.set(None);
            return false;
        }
        let (next_y, moving) = self.scroll_glide.borrow_mut().step(
            current_y,
            -max_y,
            0.0,
            std::time::Instant::now(),
            animate,
        );
        if (next_y - current_y).abs() > 0.05 {
            handle.set_offset(point(offset.x, px(next_y)));
        }
        self.glide_stepped_this_frame.set(true);
        moving
    }

    /// Immediately apply mouse-wheel scrolling with zero animation lag.
    /// Cancels any active navigation/follow glide so wheel input takes over
    /// instantaneously on the current frame.
    pub fn instant_wheel_scroll(&mut self, delta_y: Pixels, cx: &mut Context<Self>) -> bool {
        let Some(handle) = self.scroll_handle.clone() else {
            return false;
        };
        let max_y = f32::from(handle.max_offset().y).max(0.0);
        if max_y <= 0.5 || delta_y.abs() <= px(0.01) {
            return false;
        }
        let offset = handle.offset();
        let current_y = f32::from(offset.y);
        let next_y = (current_y + f32::from(delta_y)).clamp(-max_y, 0.0);
        self.scroll_glide.borrow_mut().cancel();
        self.clear_fold_scroll_anchors();
        self.reveal.set(false);
        self.navigation_jump.set(None);
        if (next_y - current_y).abs() <= 0.05 {
            return false;
        }
        handle.set_offset(point(offset.x, px(next_y)));
        cx.notify();
        true
    }

    /// Smoothly glide discrete mouse-wheel notches along the vertical scroll handle.
    pub fn smooth_wheel_scroll(&mut self, delta_y: Pixels, cx: &mut Context<Self>) -> bool {
        let Some(handle) = self.scroll_handle.as_ref() else {
            return false;
        };
        let max_y = f32::from(handle.max_offset().y).max(0.0);
        if max_y <= 0.5 || delta_y.abs() <= px(0.01) {
            return false;
        }
        let current_y = f32::from(handle.offset().y);
        self.clear_fold_scroll_anchors();
        self.reveal.set(false);
        self.navigation_jump.set(None);
        self.scroll_glide.borrow_mut().wheel(
            current_y,
            f32::from(delta_y),
            -max_y,
            0.0,
            std::time::Instant::now(),
        );
        // Apply the initial step immediately so Frame 1 renders the new scroll
        // offset without waiting for post-prepaint deferral.
        self.advance_scroll_glide(!cx.reduce_motion());
        cx.notify();
        true
    }

    /// Whether the pointer is currently held in a text selection drag.
    pub fn is_pointer_dragging(&self) -> bool {
        self.dragging
    }

    /// Whether the most recent selection change originated from pointer input.
    pub fn selection_from_pointer(&self) -> bool {
        self.selection_by_pointer
    }

    /// Cancel any active smooth scroll glide (e.g., when precision touchpad or scrollbar takes over).
    pub fn cancel_smooth_scroll(&mut self) {
        self.scroll_glide.borrow_mut().cancel();
        self.reveal.set(false);
        self.navigation_jump.set(None);
        self.clear_fold_scroll_anchors();
    }

    pub(crate) fn show_caret(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.is_focused(window) && self.blink_cursor.read(cx).visible()
    }

}
