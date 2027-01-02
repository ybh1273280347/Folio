//! Link & footnote hover/navigation/editing, task checkboxes, standalone image resize & captions.

use super::*;

impl BlockEditorState {
    /// The link drawn under the window point `at`: its leaf, byte range
    /// and url.
    pub fn link_at(&self, at: Point<Pixels>) -> Option<(BlockId, Range<usize>, SharedString)> {
        let pos = {
            let frame = self.frame.borrow();
            let pos = frame.hit_test(at)?;
            if !frame.leaf(pos.block)?.bounds().contains(&at) {
                return None;
            }
            pos
        };
        let inline = self.model.doc.inline(pos.block)?;
        let url = inline.mark_after(pos.offset)?.link.as_ref()?.url.clone();
        let range = link_extent(inline, pos.offset, &url)?;
        Some((pos.block, range, url))
    }

    /// Window-space bounds covering an inline byte range inside `block`.
    pub fn link_span_window_bounds(
        &self,
        block: BlockId,
        range: Range<usize>,
    ) -> Option<Bounds<Pixels>> {
        let frame = self.frame.borrow();
        let width = self.style.caret_width();
        let start = frame.caret_bounds(BlockPosition::new(block, range.start), width)?;
        let end = frame.caret_bounds(BlockPosition::new(block, range.end), width)?;
        Some(start.union(&end))
    }

    /// The url of the link under the mouse, if any (D14 hover).
    pub fn hovered_link(&self) -> Option<&SharedString> {
        self.hovered_link.as_ref()
    }

    /// Detailed geometry, span, text, and URL for the currently hovered link.
    pub fn hovered_link_info(&self) -> Option<HoveredLinkInfo> {
        let url = self.hovered_link.clone()?;
        let (block, range) = self.hovered_link_span.clone()?;
        let inline = self.model.doc.inline(block)?;
        if range.end > inline.text().len() {
            return None;
        }
        let (text, _, _) = BlockEditorModel::expand_inline_plain(&inline.slice(range.clone()));
        let bounds = self.link_span_window_bounds(block, range.clone())?;
        Some(HoveredLinkInfo {
            block,
            range,
            text: SharedString::from(text),
            url,
            bounds,
        })
    }

    /// Detailed geometry, span, text, and URL for the link at the current caret.
    pub fn link_span_at_caret(&self) -> Option<HoveredLinkInfo> {
        let (block, range, url) = self.link_range_at_caret()?;
        let inline = self.model.doc.inline(block)?;
        let (text, _, _) = BlockEditorModel::expand_inline_plain(&inline.slice(range.clone()));
        let bounds = self.link_span_window_bounds(block, range.clone())?;
        Some(HoveredLinkInfo {
            block,
            range,
            text: SharedString::from(text),
            url,
            bounds,
        })
    }

    /// Single-block non-empty text selection span, plain text, and window bounds.
    pub fn selection_text_span(&self) -> Option<(BlockId, Range<usize>, SharedString, Bounds<Pixels>)> {
        let BlockSelection::Text { anchor, head } = self.model.selection else {
            return None;
        };
        if anchor.block != head.block || anchor.offset == head.offset {
            return None;
        }
        let lo = anchor.offset.min(head.offset);
        let hi = anchor.offset.max(head.offset);
        let range = lo..hi;
        let inline = self.model.doc.inline(anchor.block)?;
        let (text, _, _) = BlockEditorModel::expand_inline_plain(&inline.slice(range.clone()));
        let bounds = self.link_span_window_bounds(anchor.block, range.clone())?;
        Some((anchor.block, range, SharedString::from(text), bounds))
    }

    pub(crate) fn hover_at(&mut self, at: Point<Pixels>, secondary: bool, cx: &mut Context<Self>) {
        self.hover_table(at, cx);
        let next_image = if self.readonly || self.image_policy == super::ImagePolicy::Placeholder {
            None
        } else {
            self.image_at(at).map(|(pos, _)| pos)
        };
        let next_image_grip = self
            .image_resize_grip_hit_with_hover(at, next_image)
            .map(|(_, side, _, _)| side);
        if next_image != self.hovered_image || next_image_grip != self.hovered_image_grip {
            self.hovered_image = next_image;
            self.hovered_image_grip = next_image_grip;
            cx.notify();
        }
        let link = self.link_at(at);
        let url = link.as_ref().map(|(_, _, url)| url.clone());
        let span = link.map(|(block, range, _)| (block, range));
        let footnote_link = url.as_ref().is_some_and(|url| {
            url.starts_with(REFERENCE_URL_PREFIX) || url.starts_with(BACKREF_URL_PREFIX)
        });
        let hand = self.task_checkbox_at(at).is_some() || footnote_link || (secondary && url.is_some());
        if hand != self.pointer_hand {
            self.pointer_hand = hand;
            cx.notify();
        }
        if url != self.hovered_link || span != self.hovered_link_span {
            self.hovered_link = url.clone();
            self.hovered_link_span = span;
            cx.emit(BlockEditorEvent::LinkHovered { url });
            cx.notify();
        }
    }

    pub(crate) fn clear_inline_hover(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if self.hovered_image.take().is_some() || self.hovered_image_grip.take().is_some() {
            changed = true;
        }
        if self.pointer_hand {
            self.pointer_hand = false;
            changed = true;
        }
        if self.hovered_link.take().is_some() || self.hovered_link_span.take().is_some() {
            cx.emit(BlockEditorEvent::LinkHovered { url: None });
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn clear_hover(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if !self.table_hover.is_empty()
            || self.grip_hover
            || !self.table_add_visible.is_empty()
            || self.table_add_hover.is_some()
        {
            self.table_hover.clear();
            self.grip_hover = false;
            self.table_add_visible.clear();
            self.table_add_hover = None;
            changed = true;
        }
        if self.hovered_image.take().is_some() || self.hovered_image_grip.take().is_some() {
            changed = true;
        }
        if self.pointer_hand {
            self.pointer_hand = false;
            changed = true;
        }
        if self.hovered_link.take().is_some() || self.hovered_link_span.take().is_some() {
            cx.emit(BlockEditorEvent::LinkHovered { url: None });
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    /// Cmd/Ctrl+click: emit [`BlockEditorEvent::LinkClicked`] for the link
    /// under `at`. Returns whether there was one.
    pub(crate) fn follow_link_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        match self.link_at(at) {
            Some((_, _, url)) if !url.starts_with(REFERENCE_URL_PREFIX) => {
                cx.emit(BlockEditorEvent::LinkClicked { url });
                true
            }
            Some(_) => false,
            None => false,
        }
    }

    pub(crate) fn footnote_link_at(&self, at: Point<Pixels>) -> bool {
        self.link_at(at).is_some_and(|(_, _, url)| {
            url.starts_with(REFERENCE_URL_PREFIX) || url.starts_with(BACKREF_URL_PREFIX)
        })
    }

    /// Move to a footnote definition or to one specific body reference.
    pub fn navigate_to_footnote(
        &mut self,
        identifier: &str,
        occurrence: Option<usize>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(selection) = self.model.footnote_selection(identifier, occurrence) else {
            return false;
        };
        self.navigate_to_selection(selection, cx).is_ok()
    }

    /// The url of the link at the caret (or the selection start).
    pub fn link_at_caret(&self) -> Option<SharedString> {
        self.link_range_at_caret().map(|(_, _, url)| url)
    }

    /// If the caret is inside a highlight, return the span and its saved quote identity.
    pub fn highlight_at_caret(&self) -> Option<(BlockId, Range<usize>, String, usize)> {
        let (block, range) = self.highlight_span_at_caret()?;
        let (quote, occurrence) = self.quote_and_occurrence_in_span(block, range.clone())?;
        Some((block, range, quote, occurrence))
    }

    pub fn highlight_span_at_caret(&self) -> Option<(BlockId, Range<usize>)> {
        let head = match &self.model.selection {
            BlockSelection::Text { anchor, head } if anchor == head => *head,
            _ => return None,
        };
        let inline = self.model.doc.inline(head.block)?;
        // Single-pass zero-allocation scan: merge contiguous highlighted pieces
        // on the fly and return the span covering `head.offset` if any.
        let mut active: Option<Range<usize>> = None;
        for (range, marks, _) in inline.pieces() {
            if marks.highlight.is_some() {
                match &mut active {
                    Some(span) => span.end = range.end,
                    None => active = Some(range),
                }
            } else if let Some(span) = active.take() {
                if span.start <= head.offset && head.offset <= span.end {
                    return Some((head.block, span));
                }
                if span.start > head.offset {
                    return None;
                }
            } else if range.start > head.offset {
                return None;
            }
        }
        active
            .filter(|span| span.start <= head.offset && head.offset <= span.end)
            .map(|span| (head.block, span))
    }

    fn link_range_at_caret(&self) -> Option<(BlockId, Range<usize>, SharedString)> {
        let head = match &self.model.selection {
            BlockSelection::Text { anchor, head } => {
                if anchor.block == head.block && anchor.offset < head.offset {
                    *anchor
                } else {
                    *head
                }
            }
            _ => return None,
        };
        let inline = self.model.doc.inline(head.block)?;
        let mark = inline
            .mark_after(head.offset)
            .filter(|m| m.link.is_some())
            .or_else(|| inline.mark_before(head.offset))?;
        let url = mark.link.as_ref()?.url.clone();
        let probe = if inline
            .mark_after(head.offset)
            .is_some_and(|m| m.link.is_some())
        {
            head.offset
        } else {
            head.offset.checked_sub(1)?
        };
        let range = link_extent(inline, probe, &url)?;
        Some((head.block, range, url))
    }

    /// Cmd/Ctrl+K: ask the host for its link popover.
    pub fn request_link_edit(&mut self, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let url = self.link_at_caret();
        cx.emit(BlockEditorEvent::EditLinkRequested { url });
    }

    pub(crate) fn on_edit_link(&mut self, _: &EditLink, _: &mut Window, cx: &mut Context<Self>) {
        self.request_link_edit(cx);
    }

    /// Add, change (`Some(url)`) or remove (`None`) the link on the
    /// selection, or on the whole link at a collapsed caret. One undo step.
    pub fn set_link(&mut self, url: Option<&str>, cx: &mut Context<Self>) {
        if self.readonly {
            return;
        }
        let collapsed = matches!(
            &self.model.selection,
            BlockSelection::Text { anchor, head } if anchor == head
        );
        if collapsed && let Some((block, range, _)) = self.link_range_at_caret() {
            let _ = self.model.set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(block, range.start),
                head: BlockPosition::new(block, range.end),
            });
        } else if collapsed {
            return;
        }
        let change = match url.map(str::trim).filter(|u| !u.is_empty()) {
            Some(url) => super::marks::MarkChange::new().with_link(url.to_string(), None),
            None => super::marks::MarkChange::new().clear(MarkKind::Link),
        };
        self.model.break_coalescing();
        let _ = self.run(EditorCommand::ApplyMark(change), cx);
        self.model.break_coalescing();
    }

    /// The task checkbox drawn left of a task item's first line under
    /// `at`: the item's text leaf and whether it is checked.
    /// Mouse-down on a task checkbox: toggle it while preserving the selection
    /// and viewport, even when the caret is offscreen. Returns whether it was one.
    pub(crate) fn click_checkbox(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        match self.task_checkbox_at(at) {
            Some((leaf, checked)) if !self.readonly => {
                self.end_composition();
                self.dragging = false;
                self.set_task_checked(leaf, !checked, cx);
                self.reveal.set(false);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn task_checkbox_at(&self, at: Point<Pixels>) -> Option<(BlockId, bool)> {
        use super::kind::BlockKindData;
        use gpui::px;
        let frame = self.frame.borrow();
        frame.leaves.iter().find_map(|leaf| {
            let b = leaf.bounds();
            let line = px(28.).min(b.size.height);
            if !(at.y >= b.top()
                && at.y < b.top() + line
                && at.x < b.left()
                && at.x >= b.left() - px(28.))
            {
                return None;
            }
            let block = leaf.info.block;
            let (item, index) = self.model.doc.index_in_parent(block)?;
            match self.model.doc.kind(item) {
                Some(BlockKindData::ListItem {
                    checked: Some(c), ..
                }) if index == 0 => Some((block, *c)),
                _ => None,
            }
        })
    }

    /// An exact image-atom selection owns the resize handle.
    pub(super) fn selected_image(&self) -> Option<(BlockPosition, &ImageNode, &TextMark)> {
        let BlockSelection::Text { anchor, head } = *self.model.selection() else {
            return None;
        };
        if anchor.block != head.block || anchor.offset.abs_diff(head.offset) != ATOM_LEN {
            return None;
        }
        let start = anchor.offset.min(head.offset);
        self.model
            .doc
            .inline(anchor.block)?
            .pieces()
            .find_map(|(range, marks, atom)| match atom {
                Some(InlineAtom::Image(image)) if range.start == start => {
                    Some((BlockPosition::new(anchor.block, start), image, marks))
                }
                _ => None,
            })
    }

    pub(super) fn image_at(&self, at: Point<Pixels>) -> Option<(BlockPosition, Bounds<Pixels>)> {
        let frame = self.frame.borrow();
        for leaf in &frame.leaves {
            let lb = leaf.bounds();
            if at.y < lb.top() - px(4.)
                || at.y > lb.bottom() + px(4.)
                || at.x < lb.left() - px(14.)
                || at.x > lb.right() + px(14.)
            {
                continue;
            }
            let Some(inline) = self.model.doc.inline(leaf.info.block) else {
                continue;
            };
            for (range, _, atom) in inline.pieces() {
                if matches!(atom, Some(InlineAtom::Image(_)))
                    && let Some(bounds) = leaf.atom_bounds(range.start)
                {
                    let reach = Bounds::new(
                        point(bounds.left() - px(10.), bounds.top() - px(2.)),
                        size(bounds.size.width + px(20.), bounds.size.height + px(4.)),
                    );
                    if reach.contains(&at) {
                        return Some((BlockPosition::new(leaf.info.block, range.start), bounds));
                    }
                }
            }
        }
        None
    }

    pub(super) fn exact_image_at(&self, at: Point<Pixels>) -> Option<(BlockPosition, ImageNode)> {
        let frame = self.frame.borrow();
        for leaf in &frame.leaves {
            let lb = leaf.bounds();
            if at.y < lb.top() - px(4.)
                || at.y > lb.bottom() + px(4.)
                || at.x < lb.left() - px(4.)
                || at.x > lb.right() + px(4.)
            {
                continue;
            }
            if let Some(viewport) = frame.table_viewport_for_block(leaf.info.block)
                && !viewport.contains(&at)
            {
                continue;
            }
            let Some(inline) = self.model.doc.inline(leaf.info.block) else {
                continue;
            };
            for (range, _, atom) in inline.pieces() {
                if let Some(InlineAtom::Image(image)) = atom
                    && let Some(bounds) = leaf.atom_bounds(range.start)
                    && bounds.contains(&at)
                {
                    return Some((
                        BlockPosition::new(leaf.info.block, range.start),
                        image.clone(),
                    ));
                }
            }
        }
        None
    }

    /// Image under a context-menu pointer, without changing the selection.
    pub fn image_url_at(&self, at: Point<Pixels>) -> Option<String> {
        if self.image_policy == super::ImagePolicy::Placeholder {
            return None;
        }
        let (_, image) = self.exact_image_at(at)?;
        Some(image.url.to_string()).filter(|url| !url.trim().is_empty())
    }

    pub(crate) fn activate_image_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        if self.image_policy == super::ImagePolicy::Placeholder {
            return false;
        }
        let Some((pos, image)) = self.exact_image_at(at) else {
            return false;
        };
        let url = image.url.to_string();
        if url.trim().is_empty() {
            return false;
        }
        self.goal_x = None;
        self.dragging = false;
        self.block_drag = None;
        self.end_composition();
        let _ = self.model.set_selection(BlockSelection::Text {
            anchor: pos,
            head: BlockPosition::new(pos.block, pos.offset + ATOM_LEN),
        });
        self.selection_changed(cx);
        cx.emit(BlockEditorEvent::ImageActivated {
            url: url.into(),
            alt: image.alt.clone(),
            title: image.title.clone(),
        });
        true
    }

    pub(super) fn is_standalone_image(&self, pos: BlockPosition) -> bool {
        !self.is_standalone_image_embed(pos.block)
            && self
                .model
                .doc
                .inline(pos.block)
                .is_some_and(|inline| inline.len() == ATOM_LEN && pos.offset == 0)
    }

    pub(crate) fn active_image_override(&self) -> Option<super::direct::ImageResizeOverride> {
        let drag = self.image_resize?;
        Some(super::direct::ImageResizeOverride {
            block: drag.pos.block,
            offset: drag.pos.offset,
            width: drag.preview_size.width,
            height: drag.preview_size.height,
        })
    }

    pub(crate) fn is_image_resizing(&self) -> bool {
        self.image_resize.is_some()
    }

    pub(crate) fn active_image_resize_label(&self) -> Option<(Bounds<Pixels>, String)> {
        let drag = self.image_resize?;
        let bounds = self
            .frame
            .borrow()
            .leaf(drag.pos.block)?
            .atom_bounds(drag.pos.offset)?;
        Some((bounds, drag.label()))
    }

    /// Returns `(pos, bounds, both_sides, selected_or_dragging)` for the image
    /// that currently shows resize grips (dragging > selected > hovered).
    pub(crate) fn active_image_for_grips(&self) -> Option<(BlockPosition, Bounds<Pixels>, bool, bool)> {
        self.active_image_for_grips_with_hover(self.hovered_image)
    }

    fn active_image_for_grips_with_hover(
        &self,
        hovered: Option<BlockPosition>,
    ) -> Option<(BlockPosition, Bounds<Pixels>, bool, bool)> {
        if self.readonly || self.image_policy == super::ImagePolicy::Placeholder {
            return None;
        }
        let (pos, active_ring) = if let Some(drag) = self.image_resize {
            (drag.pos, true)
        } else if let Some((pos, _, _)) = self.selected_image() {
            (pos, true)
        } else if let Some(pos) = hovered {
            (pos, false)
        } else {
            return None;
        };
        let bounds = self.frame.borrow().leaf(pos.block)?.atom_bounds(pos.offset)?;
        if bounds.size.width <= Pixels::ZERO || bounds.size.height <= Pixels::ZERO {
            return None;
        }
        Some((pos, bounds, self.is_standalone_image(pos), active_ring))
    }

    pub(crate) fn image_resize_grips(bounds: Bounds<Pixels>, both: bool) -> Vec<(f32, Bounds<Pixels>)> {
        let pill_w = px(6.);
        let inset = px(8.);
        let pill_h = px(36.).min(bounds.size.height * 0.42);
        let (w, h, inset) = if pill_h < px(12.) || bounds.size.width < px(28.) {
            (px(5.), bounds.size.height.min(px(16.)), px(3.))
        } else {
            (pill_w, pill_h, inset)
        };
        let top = bounds.top() + (bounds.size.height - h) / 2.;
        let mut out = Vec::with_capacity(if both { 2 } else { 1 });
        if both {
            out.push((
                -1.0,
                Bounds::new(point(bounds.left() + inset, top), size(w, h)),
            ));
        }
        out.push((
            1.0,
            Bounds::new(point(bounds.right() - inset - w, top), size(w, h)),
        ));
        out
    }

    pub(crate) fn image_resize_grip_active(&self, side: f32) -> bool {
        self.image_resize.is_some_and(|d| d.side == side)
            || self.hovered_image_grip == Some(side)
    }

    fn image_resize_grip_hit_with_hover(
        &self,
        at: Point<Pixels>,
        hovered: Option<BlockPosition>,
    ) -> Option<(BlockPosition, f32, Bounds<Pixels>, bool)> {
        let (pos, bounds, both, _) = self.active_image_for_grips_with_hover(hovered)?;
        for (side, grip) in Self::image_resize_grips(bounds, both) {
            if grip.dilate(px(6.)).contains(&at) {
                return Some((pos, side, bounds, both));
            }
        }
        None
    }

    pub(crate) fn start_image_resize(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some((pos, side, bounds, both)) =
            self.image_resize_grip_hit_with_hover(at, self.hovered_image)
        else {
            return false;
        };
        self.end_composition();
        self.image_caption_edit = None;
        // Avoid painting a text-selection wash over the image while resizing.
        if self.selected_image().is_some() {
            let _ = self.model.set_selection(BlockSelection::caret(pos));
        }
        let max_width = {
            let frame = self.frame.borrow();
            frame
                .column_bounds_for_block(pos.block)
                .or(frame.content)
                .map_or(bounds.size.width, |c| c.size.width.max(bounds.size.width))
        };
        self.image_resize = Some(ImageResize {
            pos,
            side,
            both,
            start_x: at.x,
            original_size: bounds.size,
            max_width,
            preview_size: bounds.size,
        });
        cx.notify();
        true
    }

    pub(crate) fn move_image_resize(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.image_resize.as_mut() else {
            return false;
        };
        let next = drag.size_at(at);
        if (next.width - drag.preview_size.width).abs() < px(0.5) {
            return true;
        }
        drag.preview_size = next;
        let block = drag.pos.block;
        let path = self.model.doc.path(block);
        self.invalidate_fold_height(&path);
        cx.notify();
        true
    }

    pub(crate) fn cancel_image_resize(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.image_resize.take() else {
            return false;
        };
        let path = self.model.doc.path(drag.pos.block);
        self.invalidate_fold_height(&path);
        cx.notify();
        true
    }

    pub(crate) fn finish_image_resize(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.image_resize.take() else {
            return;
        };
        let dimensions = drag.size_at(at);
        let path = self.model.doc.path(drag.pos.block);
        self.invalidate_fold_height(&path);
        cx.notify();
        if (dimensions.width - drag.original_size.width).abs() < px(1.) {
            return;
        }
        let pos = drag.pos;
        let Some((image, marks)) = self
            .model
            .doc
            .inline(pos.block)
            .and_then(|inline| {
                inline.pieces().find_map(|(range, marks, atom)| match atom {
                    Some(InlineAtom::Image(image)) if range.start == pos.offset => {
                        Some((image.clone(), marks.clone()))
                    }
                    _ => None,
                })
            })
        else {
            return;
        };
        let mut image = image;
        image.width = Some(dimensions.width.into());
        image.height = Some(dimensions.height.into());
        let replacement = InlineText::atom(InlineAtom::Image(image), marks);
        let origin = EditOrigin::Command("resize_image");
        self.edit(
            origin,
            |model| {
                model.transact(origin, |tx| {
                    tx.replace_text(pos.block, pos.offset..pos.offset + ATOM_LEN, replacement)?;
                    Ok(None)
                })?;
                Ok(())
            },
            cx,
        );
    }

    pub fn is_standalone_image_block(&self, block: BlockId) -> bool {
        self.standalone_image_node(block).is_some() && !self.is_standalone_image_embed(block)
    }

    pub(crate) fn standalone_image_node(
        &self,
        block: BlockId,
    ) -> Option<gpui_kit::base::text::editor_host::ImageNode> {
        let inline = self.model.doc.inline(block)?;
        if inline.len() != ATOM_LEN {
            return None;
        }
        inline.pieces().find_map(|(range, _, atom)| match atom {
            Some(InlineAtom::Image(image)) if range.start == 0 => Some(image.clone()),
            _ => None,
        })
    }

    pub fn image_caption(&self, pos: BlockPosition) -> Option<SharedString> {
        let inline = self.model.doc.inline(pos.block)?;
        inline.pieces().find_map(|(range, _, atom)| match atom {
            Some(InlineAtom::Image(image)) if range.start == pos.offset => image.title.clone(),
            _ => None,
        })
    }

    pub fn set_image_caption(
        &mut self,
        pos: BlockPosition,
        caption: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.readonly {
            return false;
        }
        let Some((mut image, marks)) = self.model.doc.inline(pos.block).and_then(|inline| {
            inline.pieces().find_map(|(range, marks, atom)| match atom {
                Some(InlineAtom::Image(image)) if range.start == pos.offset => {
                    Some((image.clone(), marks.clone()))
                }
                _ => None,
            })
        }) else {
            return false;
        };
        let next_title = normalize_image_caption(caption);
        if image.title == next_title {
            return false;
        }
        image.title = next_title;
        let replacement = InlineText::atom(InlineAtom::Image(image), marks);
        let path = self.model.doc.path(pos.block);
        self.invalidate_fold_height(&path);
        let origin = EditOrigin::Command("set_image_caption");
        self.edit(
            origin,
            |model| {
                model.transact(origin, |tx| {
                    tx.replace_text(pos.block, pos.offset..pos.offset + ATOM_LEN, replacement)?;
                    Ok(None)
                })?;
                Ok(())
            },
            cx,
        );
        true
    }

    pub fn start_image_caption_edit(
        &mut self,
        pos: BlockPosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.readonly || self.image_policy == super::ImagePolicy::Placeholder {
            return false;
        }
        if !self.is_standalone_image(pos) {
            return false;
        }
        let Some(current) = self.model.doc.inline(pos.block).and_then(|inline| {
            inline.pieces().find_map(|(range, _, atom)| match atom {
                Some(InlineAtom::Image(image)) if range.start == pos.offset => {
                    Some(image.title.clone().unwrap_or_default())
                }
                _ => None,
            })
        }) else {
            return false;
        };
        self.end_composition();
        self.image_resize = None;
        let input = cx.new(|cx| {
            gpui_kit::component::input::InputState::new(window, cx)
                .placeholder("添加图片标题…")
                .default_value(current)
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &gpui_kit::component::input::InputEvent, window, cx| match event {
                gpui_kit::component::input::InputEvent::PressEnter { .. } => {
                    this.commit_image_caption_edit(true, window, cx);
                }
                gpui_kit::component::input::InputEvent::Blur => {
                    this.commit_image_caption_edit(false, window, cx);
                }
                _ => {}
            },
        );
        input.update(cx, |state, cx| {
            state.focus(window, cx);
        });
        self.image_caption_edit = Some(ImageCaptionEdit {
            pos,
            input,
            _subscription: sub,
        });
        cx.notify();
        true
    }

    pub fn edit_image_caption_for_block(
        &mut self,
        block: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.is_standalone_image_block(block) {
            return false;
        }
        self.start_image_caption_edit(BlockPosition::new(block, 0), window, cx)
    }

    pub(crate) fn commit_image_caption_edit(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.image_caption_edit.take() else {
            return;
        };
        let value = edit.input.read(cx).value().to_string();
        self.set_image_caption(edit.pos, Some(&value), cx);
        if restore_focus {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(crate) fn cancel_image_caption_edit(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.image_caption_edit.take().is_none() {
            return;
        }
        if restore_focus {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(crate) fn on_edit_image_caption(
        &mut self,
        _: &EditImageCaption,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.readonly {
            return;
        }
        let target = self
            .selected_image()
            .map(|(pos, _, _)| pos)
            .filter(|&pos| self.is_standalone_image(pos))
            .or_else(|| {
                let block = match self.model.selection() {
                    BlockSelection::Text { head, .. } => head.block,
                    BlockSelection::Blocks { head, .. } | BlockSelection::Cells { head, .. } => {
                        *head
                    }
                };
                self.is_standalone_image_block(block)
                    .then_some(BlockPosition::new(block, 0))
            })
            .or_else(|| {
                self.hovered_image
                    .filter(|&pos| self.is_standalone_image(pos))
            });
        if let Some(pos) = target {
            self.start_image_caption_edit(pos, window, cx);
        }
    }

    pub(crate) fn active_image_caption_edit(
        &self,
        block: BlockId,
    ) -> Option<Entity<gpui_kit::component::input::InputState>> {
        self.image_caption_edit
            .as_ref()
            .filter(|edit| edit.pos == BlockPosition::new(block, 0))
            .map(|edit| edit.input.clone())
    }

    pub(crate) fn active_image_for_caption_button(
        &self,
    ) -> Option<(BlockPosition, Bounds<Pixels>, bool)> {
        if self.readonly
            || self.image_policy == super::ImagePolicy::Placeholder
            || self.image_resize.is_some()
            || self.image_caption_edit.is_some()
        {
            return None;
        }
        let (pos, bounds, both, _) = self.active_image_for_grips()?;
        if !both || bounds.size.width < px(72.) {
            return None;
        }
        let has_caption = self
            .image_caption(pos)
            .is_some_and(|title| !title.trim().is_empty());
        Some((pos, bounds, has_caption))
    }
}
