//! Block handle hit-testing, multi-column layout/resize, turn-into, duplicate, and delete operations.

use super::*;

impl BlockEditorState {
    pub fn block_handle_at_or_active(
        &self,
        mouse: Option<Point<Pixels>>,
        locked: Option<BlockId>,
    ) -> Option<BlockHandleTarget> {
        use gpui::px;
        let frame = self.frame.borrow();
        self.ensure_handle_targets(&frame);
        let targets_ref = frame.handle_targets_cache.borrow();
        let targets = targets_ref.as_deref().unwrap_or(&[]);
        if let Some(locked_id) = locked {
            if let Some(found) = targets.iter().find(|t| t.block == locked_id) {
                return Some(*found);
            }
        }
        let content = frame.content;
        let hovered = mouse.and_then(|at| {
            let x_ok_target = |t: &BlockHandleTarget| {
                if let Some(col_b) = t.column_bounds {
                    let left_reach = if content.is_some_and(|c| (col_b.left() - c.left()).abs() < px(8.)) {
                        px(96.)
                    } else {
                        px(COLUMN_GUTTER_PX)
                    };
                    at.x >= col_b.left() - left_reach && at.x <= col_b.right() + px(6.)
                } else {
                    let (min_x, max_x) = match content {
                        Some(c) => (
                            c.left().min(t.bounds.left()) - px(96.),
                            c.right().max(t.bounds.right()) + px(24.),
                        ),
                        None => (t.bounds.left() - px(96.), t.bounds.right() + px(24.)),
                    };
                    at.x >= min_x && at.x <= max_x
                }
            };
            // First check exact vertical leaf containment (and column X bounds) so
            // side-by-side columns and nested list items never bleed into one another.
            for leaf in &frame.leaves {
                let b = leaf.bounds();
                if at.y >= b.top() && at.y <= b.bottom()
                    && let Some(block) =
                        super::command::actionable_block_for_leaf_in_doc(&self.model.doc, leaf.info.block)
                    && let Some(found) = targets.iter().find(|t| t.block == block)
                    && x_ok_target(found)
                {
                    return Some(*found);
                }
            }
            // In an inter-block vertical gap, pick the nearest target within 6px.
            targets
                .iter()
                .filter(|t| x_ok_target(t))
                .filter_map(|t| {
                    let dy = if at.y < t.bounds.top() {
                        t.bounds.top() - at.y
                    } else if at.y > t.bounds.bottom() {
                        at.y - t.bounds.bottom()
                    } else {
                        px(0.)
                    };
                    (dy <= px(6.)).then_some((dy, *t))
                })
                .min_by(|(a, _), (b, _)| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(_, t)| t)
        });
        if mouse.is_some()
            && let Some(found) = hovered
        {
            return Some(found);
        }
        if let Some(caret) = self.model.caret() {
            let active_id =
                super::command::actionable_block_for_leaf_in_doc(&self.model.doc, caret.block)?;
            return targets.iter().find(|t| t.block == active_id).copied();
        }
        if let Some(first_selected) = self
            .model
            .selected_block_targets()
            .and_then(|ids| ids.into_iter().next())
        {
            if let Some(found) = targets.iter().find(|t| t.block == first_selected) {
                return Some(*found);
            }
            let leaf = self.model.doc.first_leaf_in(first_selected).block;
            let mapped = super::command::actionable_block_for_leaf_in_doc(&self.model.doc, leaf)?;
            return targets.iter().find(|t| t.block == mapped).copied();
        }
        None
    }

    fn ensure_handle_targets(&self, frame: &FrameLayout) {
        if frame.handle_targets_cache.borrow().is_some() {
            return;
        }
        let doc = &self.model.doc;
        let mut out: Vec<BlockHandleTarget> = Vec::with_capacity(frame.leaves.len());
        let mut index_by_block: std::collections::HashMap<BlockId, usize> =
            std::collections::HashMap::with_capacity(frame.leaves.len());
        for leaf in &frame.leaves {
            let Some(block) = super::command::actionable_block_for_leaf_in_doc(doc, leaf.info.block)
            else {
                continue;
            };
            let b = leaf.bounds();
            if let Some(&ix) = index_by_block.get(&block) {
                out[ix].bounds = out[ix].bounds.union(&b);
            } else {
                let kind = doc
                    .kind(block)
                    .map(super::kind::BlockKindData::public)
                    .unwrap_or(BlockKind::Paragraph);
                let turn_kind = block_turn_target_in_doc(doc, block);
                let is_footnote = matches!(doc.kind(block), Some(BlockKindData::Footnote { .. }));
                let col_id = self.model.columns_of_block(block).map(|(_, col)| col);
                let column_bounds = col_id.and_then(|c| frame.column_boxes.get(&c).copied());
                index_by_block.insert(block, out.len());
                out.push(BlockHandleTarget {
                    block,
                    turn_kind,
                    kind,
                    is_footnote,
                    in_column: col_id.is_some(),
                    column_bounds,
                    bounds: b,
                    first_line_bounds: b,
                });
            }
        }
        *frame.handle_targets_cache.borrow_mut() = Some(out);
    }

    /// Returns the layout width of `block`'s immediate container (its `Column`
    /// width if inside multi-column, else the editor's content width). Used by
    /// adaptive cards such as web bookmarks to collapse side covers in narrow columns.
    pub fn block_container_width(&self, block: BlockId) -> Option<Pixels> {
        let frame = self.frame.borrow();
        if let Some((cols_id, col_id)) = self.model.columns_of_block(block) {
            if let Some(col_b) = frame.column_boxes.get(&col_id) {
                return Some(col_b.size.width);
            }
            if let Some(content) = frame.content {
                let cols = self.model.doc.children(cols_id);
                let n = cols.len().max(1);
                let gutters = px(COLUMN_GUTTER_PX) * (n.saturating_sub(1) as f32);
                let usable = (content.size.width - gutters).max(px(0.));
                let ratio = self.effective_column_width(col_id) as f32
                    / super::kind::COLUMN_WIDTH_TOTAL as f32;
                return Some(usable * ratio);
            }
        }
        frame.content.map(|c| c.size.width)
    }

    pub fn columns_of_block(&self, block: BlockId) -> Option<(BlockId, BlockId)> {
        self.model.columns_of_block(block)
    }

    pub fn insert_columns(&mut self, count: usize, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.edit(
            EditOrigin::Command("insert_columns"),
            |m| m.insert_columns(count).map(|_| ()),
            cx,
        );
    }

    pub fn unwrap_columns(&mut self, columns_id: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.edit(
            EditOrigin::Command("unwrap_columns"),
            |m| m.unwrap_columns(columns_id).map(|_| ()),
            cx,
        );
        self.reveal.set(false);
        self.scroll_glide.borrow_mut().cancel();
    }

    pub fn move_block_out_of_column(&mut self, block: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.edit(
            EditOrigin::Command("move_block_out_of_column"),
            |m| m.move_block_out_of_column(block).map(|_| ()),
            cx,
        );
        self.reveal.set(false);
        self.scroll_glide.borrow_mut().cancel();
    }

    pub fn equalize_columns(&mut self, columns_id: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let cols: Vec<BlockId> = self.model.doc.children(columns_id).to_vec();
        if cols.len() < 2 {
            return;
        }
        let from: Vec<(BlockId, u16)> = cols
            .iter()
            .map(|&c| (c, self.effective_column_width(c)))
            .collect();
        let equal = super::kind::equal_column_widths(cols.len());
        let to: Vec<(BlockId, u16)> = cols.into_iter().zip(equal).collect();
        if from == to {
            return;
        }
        self.column_width_anim = Some(ColumnWidthAnim {
            columns_id,
            from,
            to,
            started_at: std::time::Instant::now(),
        });
        self.edit(
            EditOrigin::Command("equalize_columns"),
            |m| m.equalize_columns(columns_id).map(|_| ()),
            cx,
        );
        self.reveal.set(false);
        self.scroll_glide.borrow_mut().cancel();
    }

    pub(crate) fn column_width_anim_progress(&self, reduce_motion: bool) -> Option<(BlockId, f32)> {
        let anim = self.column_width_anim.as_ref()?;
        if reduce_motion {
            return None;
        }
        let elapsed = anim.started_at.elapsed().as_secs_f32() * 1000.0;
        if elapsed >= COLUMN_WIDTH_ANIM_MS {
            return None;
        }
        let t = (elapsed / COLUMN_WIDTH_ANIM_MS).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        Some((anim.columns_id, eased))
    }

    pub(crate) fn effective_column_width(&self, col_id: BlockId) -> u16 {
        if let Some(drag) = &self.column_resize {
            if drag.left_col == col_id {
                return drag.preview_left;
            }
            if drag.right_col == col_id {
                return drag.preview_right;
            }
        }
        if let Some(anim) = &self.column_width_anim {
            let elapsed = anim.started_at.elapsed().as_secs_f32() * 1000.0;
            if elapsed < COLUMN_WIDTH_ANIM_MS {
                let t = (elapsed / COLUMN_WIDTH_ANIM_MS).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                if let (Some((_, a)), Some((_, b))) = (
                    anim.from.iter().find(|(id, _)| *id == col_id),
                    anim.to.iter().find(|(id, _)| *id == col_id),
                ) {
                    return ((*a as f32) + ((*b as f32) - (*a as f32)) * eased).round() as u16;
                }
            }
        }
        match self.model.doc.kind(col_id) {
            Some(BlockKindData::Column { width }) => *width,
            _ => 500,
        }
    }

    pub(crate) fn active_column_resize_label(&self) -> Option<(Point<Pixels>, SharedString)> {
        let drag = self.column_resize.as_ref()?;
        let frame = self.frame.borrow();
        let left_b = frame.column_boxes.get(&drag.left_col)?;
        let right_b = frame.column_boxes.get(&drag.right_col)?;
        let mid_x = (left_b.right() + right_b.left()) / 2.;
        let top_y = left_b.top().min(right_b.top());
        let fmt = |w: u16| -> String {
            if w % 10 == 0 {
                format!("{}%", w / 10)
            } else {
                format!("{}.{}%", w / 10, w % 10)
            }
        };
        Some((
            point(mid_x, top_y),
            format!("{} · {}", fmt(drag.preview_left), fmt(drag.preview_right)).into(),
        ))
    }

    pub fn is_column_resizing(&self) -> bool {
        self.column_resize.is_some()
    }

    pub(crate) fn start_column_resize(
        &mut self,
        columns_id: BlockId,
        left_col: BlockId,
        right_col: BlockId,
        start_x: Pixels,
        usable_width: Pixels,
        cx: &mut Context<Self>,
    ) {
        if self.readonly || usable_width <= px(0.) {
            return;
        }
        self.column_width_anim = None;
        let initial_left = self.effective_column_width(left_col);
        let initial_right = self.effective_column_width(right_col);
        self.end_composition();
        self.dragging = false;
        self.marquee = None;
        self.block_drag = None;
        self.column_resize = Some(ColumnResize {
            columns_id,
            left_col,
            right_col,
            start_x,
            usable_width,
            initial_left,
            initial_right,
            preview_left: initial_left,
            preview_right: initial_right,
        });
        cx.notify();
    }

    pub(crate) fn move_column_resize(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.column_resize.as_mut() else {
            return false;
        };
        let total = drag.initial_left + drag.initial_right;
        let usable_f = f32::from(drag.usable_width).max(1.0);
        let px_min_units = ((MIN_COLUMN_PX / usable_f) * super::kind::COLUMN_WIDTH_TOTAL as f32)
            .ceil() as u16;
        let min_units = super::kind::MIN_COLUMN_WIDTH_UNITS
            .max(px_min_units)
            .min(total / 2);
        let dx = f32::from(at.x - drag.start_x);
        let delta_units = ((dx / usable_f) * super::kind::COLUMN_WIDTH_TOTAL as f32).round() as i32;
        let next_left = (drag.initial_left as i32 + delta_units)
            .clamp(min_units as i32, (total - min_units) as i32) as u16;
        let next_right = total - next_left;
        if next_left == drag.preview_left && next_right == drag.preview_right {
            return true;
        }
        drag.preview_left = next_left;
        drag.preview_right = next_right;
        let path = self.model.doc.path(drag.columns_id);
        self.invalidate_fold_height(&path);
        cx.notify();
        true
    }

    pub(crate) fn finish_column_resize(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.column_resize.take() else {
            return;
        };
        let path = self.model.doc.path(drag.columns_id);
        self.invalidate_fold_height(&path);
        if drag.preview_left == drag.initial_left && drag.preview_right == drag.initial_right {
            cx.notify();
            return;
        }
        self.edit(
            EditOrigin::Command("resize_columns"),
            |m| {
                m.set_column_widths(
                    drag.columns_id,
                    &[
                        (drag.left_col, drag.preview_left),
                        (drag.right_col, drag.preview_right),
                    ],
                )
                .map(|_| ())
            },
            cx,
        );
        // Keep the viewport anchored where the user adjusted the columns.
        self.reveal.set(false);
        self.scroll_glide.borrow_mut().cancel();
    }

    pub(crate) fn cancel_column_resize(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.column_resize.take() else {
            return false;
        };
        let path = self.model.doc.path(drag.columns_id);
        self.invalidate_fold_height(&path);
        cx.notify();
        true
    }

    /// Viewport-local actionable block targets in document order: each visible
    /// list item or footnote is its own target, while other blocks map to their
    /// top-level block.
    pub(crate) fn handle_targets(&self) -> Vec<BlockHandleTarget> {
        let frame = self.frame.borrow();
        self.ensure_handle_targets(&frame);
        frame
            .handle_targets_cache
            .borrow()
            .clone()
            .unwrap_or_default()
    }

    /// Convert `block` (a `ListItem` or top-level block) to `to`.
    /// When `block` belongs to an active multi-block selection, converts the whole selection.
    pub fn turn_block_into(
        &mut self,
        block: BlockId,
        to: BlockTurnTarget,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        let in_block_selection = self.model.selected_block_targets().is_some_and(|slice| {
            slice.contains(&block)
                || self
                    .model
                    .doc
                    .path(block)
                    .iter()
                    .any(|ancestor| slice.contains(ancestor))
        });
        if in_block_selection {
            let _ = self.run(EditorCommand::TurnInto(to), cx);
        } else {
            self.edit(
                EditOrigin::Command("turn_into"),
                |m| m.turn_block_into(block, to).map(|_| ()),
                cx,
            );
        }
    }

    /// Read the block-level color style of `block`.
    pub fn block_style(&self, block: BlockId) -> crate::style::BlockStyle {
        self.model.block_style(block)
    }

    /// Return the actionable block target at the current caret (for shortcuts like `Ctrl+Shift+H`).
    pub fn active_block_target(&self) -> Option<BlockId> {
        self.model.active_block_target()
    }

    /// Set the block-level color style on `block` (or the whole active multi-block selection if `block` is part of it).
    pub fn set_block_style(
        &mut self,
        block: BlockId,
        style: crate::style::BlockStyle,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        let targets: Vec<BlockId> = if let Some(slice) = self.model.selected_block_targets()
            && (slice.contains(&block)
                || self
                    .model
                    .doc
                    .path(block)
                    .iter()
                    .any(|ancestor| slice.contains(ancestor)))
        {
            slice
        } else {
            vec![block]
        };
        self.edit(
            EditOrigin::Command("block_color"),
            |m| m.set_blocks_style(&targets, style.clone()).map(|_| ()),
            cx,
        );
    }

    /// Whether the handle's list item has a previous sibling to nest under.
    pub fn can_indent_list_item(&self, item: BlockId) -> bool {
        self.model.can_indent_list_item(item)
    }

    /// Adjust the handle's whole list item. Tab and Shift+Tab may instead edit
    /// a code line or lift a trailing paragraph according to the caret.
    pub fn change_list_item_indent(&mut self, item: BlockId, outdent: bool, cx: &mut Context<Self>) {
        if self.readonly || !matches!(self.model.doc.kind(item), Some(BlockKindData::ListItem { .. }))
        {
            return;
        }
        self.end_composition();
        let origin = EditOrigin::Command(if outdent { "outdent" } else { "indent" });
        let revision = self.model.revision();
        let motion = self.list_indent_motion_from(self.model.doc.first_leaf_in(item).block, cx);
        self.edit(
            origin,
            |model| {
                if outdent {
                    model.outdent_list_item(item, None)
                } else {
                    model.indent_list_item(item)
                }
                .map(|_| ())
            },
            cx,
        );
        if self.model.revision() != revision {
            self.list_indent_motion = motion;
        }
    }

    /// Sample the last painted column before the structural edit.
    pub(super) fn list_indent_motion_from(&self, leaf: BlockId, cx: &App) -> Option<ListIndentMotion> {
        if cx.reduce_motion() {
            return None;
        }
        let frame = self.frame.borrow();
        Some(ListIndentMotion {
            leaf,
            from: frame.leaf(leaf)?.bounds().left() - frame.content?.left(),
            started_at: cx.background_executor().now(),
        })
    }

    /// Duplicate `block` (a `ListItem` or top-level block) immediately below itself.
    pub fn duplicate_block(&mut self, block: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        self.edit(
            EditOrigin::Command("duplicate_block"),
            |m| m.duplicate_block(block).map(|_| ()),
            cx,
        );
    }

    /// Delete `block` (a `ListItem` or top-level block), or the active block selection if it contains `block`.
    pub fn delete_block_target(&mut self, block: BlockId, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let in_block_selection = self
            .model
            .selected_block_targets()
            .is_some_and(|slice| slice.contains(&block));
        if in_block_selection {
            let _ = self.run(EditorCommand::DeleteSelection, cx);
        } else {
            self.edit(
                EditOrigin::Command("delete_block"),
                |m| m.delete_block_target(block).map(|_| ()),
                cx,
            );
        }
    }

    /// Returns `(top_block_id, representative_kind, window_bounds)` for the hovered or active top-level block.
    pub fn top_block_at_or_active(
        &self,
        mouse: Option<Point<Pixels>>,
    ) -> Option<(BlockId, BlockKind, Bounds<Pixels>)> {
        use gpui::px;
        let blocks = self.top_level_bounds();
        let hovered = mouse.and_then(|at| {
            let ix = blocks.partition_point(|(_, _, bounds)| bounds.bottom() + px(4.) < at.y);
            blocks.get(ix).filter(|(_, _, b)| {
                at.y >= b.top() - px(4.)
                    && at.y <= b.bottom() + px(4.)
                    && at.x >= b.left() - px(88.)
                    && at.x <= b.right() + px(16.)
            })
        });
        let chosen = if mouse.is_some()
            && let Some((_, id, b)) = hovered
        {
            Some((*id, *b))
        } else if let Some(caret) = self.model.caret() {
            let top = self.model.doc.path(caret.block).get(1).copied()?;
            blocks
                .iter()
                .find(|(_, id, _)| *id == top)
                .map(|(_, id, b)| (*id, *b))
        } else {
            None
        }?;
        let kind = self
            .model
            .doc
            .kind(chosen.0)
            .map(super::kind::BlockKindData::public)
            .unwrap_or(BlockKind::Paragraph);
        Some((chosen.0, kind, chosen.1))
    }

    /// Places the caret in the first leaf of `top_block` and executes `command`.
    pub fn run_on_top_block(
        &mut self,
        top_block: BlockId,
        command: EditorCommand,
        cx: &mut Context<Self>,
    ) {
        let leaf_id = self
            .model
            .document()
            .leaves()
            .find(|l| self.model.doc.path(l.id()).contains(&top_block))
            .map(|l| l.id());
        if let Some(leaf_id) = leaf_id {
            let _ = self
                .model
                .set_selection(BlockSelection::caret(BlockPosition::new(leaf_id, 0)));
            self.selection_changed(cx);
        }
        let _ = self.run(command, cx);
    }

    /// Deletes the given top-level block.
    pub fn delete_top_block(&mut self, top_block: BlockId, cx: &mut Context<Self>) {
        let _ = self.model.set_selection(BlockSelection::Blocks {
            anchor: top_block,
            head: top_block,
        });
        let _ = self.run(EditorCommand::DeleteSelection, cx);
    }
}
