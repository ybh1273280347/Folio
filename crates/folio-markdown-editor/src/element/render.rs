//! RenderOnce implementation for BlockEditor: culled block flow, overlays, handles, and drag ghosts.

use super::*;

impl RenderOnce for BlockEditor {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = gpui_kit::base::Theme::global(cx);
        let scrollbar_theme = self.state.read(cx).scrollbar_theme();
        let sticky = self.state.read(cx).scroll_handle().map(|scroll| {
            let sticky = window
                .use_keyed_state(
                    ("editor-sticky-viewport", self.state.entity_id()),
                    cx,
                    |_, _| StickyViewport::new(scroll.clone()),
                )
                .read(cx)
                .clone();
            sticky.clear_handles();
            sticky
        });
        let _sticky_guard = sticky.as_ref().map(|sticky| sticky.enter());
        // Links are followed by the editor itself (Cmd/Ctrl-click); the shared
        // renderer must never open a URL on its own.
        let mut render_cx = self.state.read(cx).render_context(cx);
        let opacity = self.content_background_opacity;
        if opacity != 1. {
            let style = render_cx.style();
            let code_fill = style.code_background();
            let fade_fill = |gpui::Fill::Color(color)| gpui::Fill::from(color.opacity(opacity));
            let mut block = style.code_block().clone();
            block.background = block.background.map(fade_fill);
            let mut table = style.table().clone();
            let table_fill = table.background.take()
                .unwrap_or_else(|| theme.tokens.colors.surface.into());
            let mut head = style.table_head().clone();
            let head_fill = head.background.take().unwrap_or_else(|| code_fill.into());
            // Inline code has its own pill fill and can also carry a highlight
            // background. Fade both after the editor resolves their defaults.
            let mut inline_box = style.inline_code_style().clone();
            inline_box.background = inline_box.background.map(fade_fill);
            let mut inline_mark = style.inline_code();
            inline_mark.background_color = inline_mark.background_color.map(|color| color.opacity(opacity));
            let style = style.clone()
                .with_code_background(code_fill.opacity(opacity))
                .with_inline_code(inline_mark)
                .with_inline_code_style(inline_box)
                .with_code_block(block)
                .with_table(table.bg(fade_fill(table_fill)))
                .with_table_head(head.bg(fade_fill(head_fill)));
            render_cx = render_cx.with_style(style);
        }
        let text_style = render_cx.style().clone();
        let mut style = self.state.read(cx).style.resolved(&theme.tokens);
        if style.selection_is_default() {
            style = style.with_selection(text_style.selection());
        }
        // Read the prior frame before request_layout can reset shared text
        // layouts. Manual scrolling must not become a reflow reveal request.
        let caret_was_visible = {
            let state = self.state.read(cx);
            state
                .scroll_handle
                .as_ref()
                .zip(state.model.caret())
                .is_some_and(|(handle, pos)| {
                    state
                        .frame
                        .borrow()
                        .caret_bounds(pos, style.caret_width())
                        .is_some_and(|caret| handle.bounds().contains(&caret.center()))
                })
        };
        let now = cx.background_executor().now();
        let reduce_motion = cx.reduce_motion();
        let (focus, _snapshot, backgrounds, extensions, keep, cull_needs_update, folds) =
            self.state.update(cx, |state, _| {
                let snapshot = state.snapshot();
                let mut scroll_target: Option<Pixels> = None;
                let folds: FoldProgress = state.fold_motion.iter().map(|(&id, motion)| {
                    let open = state.is_fold_open(id);
                    let progress = if reduce_motion {
                        None
                    } else {
                        motion.progress(open, now)
                    };
                    if let Some(anchor) = motion.scroll_anchor {
                        let p = progress.unwrap_or(if open { 1.0 } else { 0.0 });
                        let k = if anchor.start_progress > 0.001 {
                            ((anchor.start_progress - p) / anchor.start_progress).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        scroll_target = Some(anchor.start_y + (anchor.target_y - anchor.start_y) * k);
                    }
                    (id, progress)
                }).collect();
                state.fold_motion.retain(|id, _| folds[id].is_some());
                state.fold_scroll_anchor_active.set(scroll_target.is_some());
                if let Some(target_y) = scroll_target
                    && let Some(scroll) = state.scroll_handle()
                {
                    let mut offset = scroll.offset();
                    let max_y = scroll.max_offset().y.max(px(0.));
                    offset.y = target_y.clamp(-max_y, px(0.));
                    scroll.set_offset(offset);
                }
                let mut backgrounds = LeafBackgrounds::new();
                if let Some((block, _)) = &state.heading_highlight
                    && let Some(len) = state.model.doc.leaf_len(*block)
                {
                    backgrounds.entry(block.as_u64()).or_default().push((0..len, style.selection()));
                }
                if !state.model.is_block_selection() && !state.model.html_cells_selected() {
                    for (block, range) in state.selection_ranges() {
                        // Atoms paint whole (O(1) lookup, not a scan of the leaves).
                        let range = match state.model.doc.get(block).map(|e| &e.content) {
                            Some(super::document::BlockContent::Atom(_)) => {
                                0..state.model.doc.leaf_len(block).unwrap_or(range.end)
                            }
                            _ => range,
                        };
                        backgrounds
                            .entry(block.as_u64())
                            .or_default()
                            .push((range, style.selection()));
                    }
                }
                let cull_needs_update = !state.cull.borrow().index.is_current(state.model.frame_revision());
                (
                    state.focus_handle.clone(),
                    snapshot,
                    backgrounds,
                    state.model.doc.extensions.clone(),
                    state.pinned_blocks(),
                    cull_needs_update,
                    folds,
                )
            });
        if folds.values().any(Option::is_some) {
            window.request_animation_frame();
        }

        // Match the native root's effective inherited/instance typography
        // before deriving body-relative node metrics and culling geometry.
        let mut typography = window.text_style();
        typography.refine(&self.style.text);
        let (cull, frame_revision) = {
            let state = self.state.read(cx);
            (state.cull.clone(), state.model.frame_revision())
        };
        let now = std::time::Instant::now();
        let reduce_motion = cx.reduce_motion();
        let block_drag_pointer = self.state.update(cx, |st, _| {
            let block_follow = st.step_block_drag_follower(now, reduce_motion);
            let table_follow = st.step_table_line_drag_follower(now, reduce_motion);
            if block_follow.is_some_and(|(_, moving)| moving)
                || table_follow.is_some_and(|(_, moving)| moving)
            {
                window.request_animation_frame();
            }
            block_follow.map(|(pt, _)| pt)
        });
        if self.state.read(cx).step_block_ripple(now, reduce_motion) {
            window.request_animation_frame();
        }
        let active_drag = self
            .state
            .read(cx)
            .block_drag
            .as_ref()
            .filter(|drag| drag.active)
            .cloned();
        let dragged_blocks: Vec<BlockId> = active_drag
            .as_ref()
            .map(|drag| drag.blocks.clone())
            .unwrap_or_default();
        let (drag_lift, drag_lift_animating) = if active_drag.is_some() {
            self.state.read(cx).block_drag_lift(reduce_motion)
        } else {
            (1., false)
        };
        if drag_lift_animating {
            window.request_animation_frame();
        }
        let drag_source_opacity = 1. - (1. - DRAG_SOURCE_OPACITY) * drag_lift.clamp(0., 1.);

        // Drive smooth column-width equalize animation when active.
        {
            let reduce = cx.reduce_motion();
            let anim_info = self.state.read(cx).column_width_anim_progress(reduce);
            if let Some((cols_id, _)) = anim_info {
                window.request_animation_frame();
                let path = self.state.read(cx).model.doc.path(cols_id);
                self.state.update(cx, |st, _| st.invalidate_fold_height(&path));
            } else if self.state.read(cx).column_width_anim.is_some() {
                let entity = self.state.clone();
                window.defer(cx, move |_, cx| {
                    entity.update(cx, |st, _| {
                        if let Some(anim) = st.column_width_anim.take() {
                            let path = st.model.doc.path(anim.columns_id);
                            st.invalidate_fold_height(&path);
                        }
                    });
                });
            }
        }

        // Post-drop spring-in + landing glow (or spring-back on cancel).
        let settle_state = {
            let reduce = cx.reduce_motion();
            let settle = self.state.read(cx).block_drop_settle.clone();
            match settle {
                Some(s) => {
                    let elapsed_secs = s.started_at.elapsed().as_secs_f32();
                    let elapsed_ms = elapsed_secs * 1000.;
                    let (spring_p, spring_active) = folio_ui::spring_settle_progress(elapsed_secs);
                    let glow_active = s.moved && elapsed_ms < DRAG_SETTLE_GLOW_MS;
                    if reduce || (!spring_active && !glow_active) {
                        let entity = self.state.clone();
                        window.defer(cx, move |_, cx| {
                            entity.update(cx, |st, _| st.block_drop_settle = None);
                        });
                        None
                    } else {
                        window.request_animation_frame();
                        let remaining = if spring_active { 1. - spring_p } else { 0. };
                        let restore_opacity = if !s.moved && remaining.abs() > 0.001 {
                            Some(1. - (1. - DRAG_SOURCE_OPACITY) * remaining.clamp(0., 1.))
                        } else {
                            None
                        };
                        let glow_alpha = if glow_active {
                            let t_glow = (elapsed_ms / DRAG_SETTLE_GLOW_MS).clamp(0., 1.);
                            0.11 * (1. - t_glow).powi(2)
                        } else {
                            0.
                        };
                        Some((s, remaining, restore_opacity, glow_alpha))
                    }
                }
                None => None,
            }
        };
        let settle_group_origin = Rc::new(Cell::new(None));

        // Phase 1: Update cull units (only on frame_revision change) and
        // determine the exact visible/pinned `wanted` units BEFORE registering
        // per-block surfaces, keeping per-frame work O(visible) instead of O(doc).
        const MAX_UNMEASURED_OVERSCAN_PER_SIDE: usize = 12;
        let (wanted, visible_blocks) = {
            let mut cull_state = cull.borrow_mut();
            cull_state.measured.clear();
            cull_state.laid_out.clear();
            cull_state.content_layout_id = None;
            let scroll_metrics = self
                .state
                .read(cx)
                .scroll_handle
                .as_ref()
                .map(|h| (h.offset().y, h.bounds().size.height));
            let visible_now = cull_state.visible.map(|(prev_top, prev_bottom)| {
                match (scroll_metrics, cull_state.last_scroll_y) {
                    (Some((cur_scroll_y, handle_h)), Some(prev_scroll_y)) => {
                        let delta = cur_scroll_y - prev_scroll_y;
                        if delta.abs() > px(0.25) {
                            cull_state.last_scroll_delta_y = delta;
                        }
                        let vh = if handle_h > px(0.) {
                            handle_h
                        } else {
                            prev_bottom - prev_top
                        };
                        let top = (prev_top - delta).max(px(0.));
                        (top, top + vh)
                    }
                    _ => (prev_top, prev_bottom),
                }
            });
            let cull_state = &mut *cull_state;
            if cull_needs_update {
                let st = self.state.read(cx);
                let doc = &st.model.doc;
                let rem_size = window.rem_size();
                let font_size_px = f32::from(typography.font_size.to_pixels(rem_size));
                let line_height_px = f32::from(typography.line_height_in_pixels(rem_size));
                let paragraph_gap_px = f32::from(text_style.paragraph_gap().to_pixels(rem_size));
                let content_width_px = st
                    .frame
                    .borrow()
                    .content
                    .map(|b| f32::from(b.size.width))
                    .filter(|&w| w > 120.0)
                    .unwrap_or_else(|| {
                        f32::from(window.viewport_size().width).clamp(360.0, 768.0)
                    });
                let fold_open = |id| st.is_fold_open(id);

                // Fast O(1) incremental path for single-unit root insert/remove
                // (Enter split, Backspace merge, etc.).
                let mut applied_incremental = false;
                if let Some(prev_rev) = cull_state.index.revision()
                    && let Some(deltas) = doc.frame_deltas_since(prev_rev)
                {
                    let deltas: Vec<_> = deltas.collect();
                    let flow_for_index = |index: &super::cull::HeightIndex, ix: usize| {
                        let mut seen_visible = false;
                        let mut prev_heading: Option<u8> = None;
                        let mut prev_rule = false;
                        for prev_ix in (0..ix).rev() {
                            let kind = doc.kind(index.unit(prev_ix).block_id);
                            if !is_flow_skipped_kind(kind) {
                                seen_visible = true;
                                match kind {
                                    Some(BlockKindData::Heading { level }) => {
                                        prev_heading = Some(*level);
                                    }
                                    Some(BlockKindData::HorizontalRule) => {
                                        prev_rule = true;
                                    }
                                    _ => {}
                                }
                                break;
                            }
                        }
                        FlowPosition::from_prev(!seen_visible, false, prev_heading, prev_rule)
                    };
                    let mut ok = !deltas.is_empty();
                    for delta in deltas {
                        match delta {
                            super::document::FrameDelta::InsertRoot { id, after } => {
                                let insert_at = match after {
                                    None => Some(0),
                                    Some(prev_key) => {
                                        cull_state.index.unit_index(prev_key).map(|ix| ix + 1)
                                    }
                                };
                                let Some(insert_at) = insert_at else {
                                    ok = false;
                                    break;
                                };
                                let flow = flow_for_index(&cull_state.index, insert_at);
                                let est = cull_state.heights.get(&id).copied().unwrap_or_else(|| {
                                    estimate_unit_height(
                                        doc,
                                        id,
                                        None,
                                        &fold_open,
                                        font_size_px,
                                        line_height_px,
                                        content_width_px,
                                        paragraph_gap_px,
                                    )
                                });
                                cull_state.index.insert_unit(
                                    insert_at,
                                    super::cull::UnitDesc {
                                        id,
                                        block_id: id,
                                        node_ix: id.as_u64() as usize,
                                        items: None,
                                        flow,
                                    },
                                    est,
                                );
                                // Refresh flow on the next visible unit after `insert_at`.
                                let total = cull_state.index.len();
                                for next_ix in (insert_at + 1)..total {
                                    let next_kind = doc.kind(cull_state.index.unit(next_ix).block_id);
                                    let next_flow = flow_for_index(&cull_state.index, next_ix);
                                    cull_state.index.set_flow(next_ix, next_flow);
                                    if !is_flow_skipped_kind(next_kind) {
                                        break;
                                    }
                                }
                            }
                            super::document::FrameDelta::RemoveRoot { id } => {
                                let Some(rem_ix) = cull_state.index.unit_index(id) else {
                                    ok = false;
                                    break;
                                };
                                cull_state.index.remove_unit(rem_ix);
                                let total = cull_state.index.len();
                                for next_ix in rem_ix..total {
                                    let next_kind = doc.kind(cull_state.index.unit(next_ix).block_id);
                                    let next_flow = flow_for_index(&cull_state.index, next_ix);
                                    cull_state.index.set_flow(next_ix, next_flow);
                                    if !is_flow_skipped_kind(next_kind) {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    if ok {
                        cull_state.index.mark_revision(frame_revision);
                        cull_state.node_count = cull_state.index.len();
                        applied_incremental = true;
                    }
                }

                if !applied_incremental {
                    // Build cull units and flow positions directly from `EditorDocument`
                    // block kinds without projecting off-screen blocks into `BlockNode`s.
                    let root_children = doc.children(doc.root);
                    let mut units = Vec::with_capacity(root_children.len());
                    let mut seen_visible = false;
                    let mut prev_heading: Option<u8> = None;
                    let mut prev_rule = false;
                    for &block_id in root_children {
                        let kind = doc.kind(block_id);
                        if matches!(
                            kind,
                            None
                                | Some(
                                    BlockKindData::TableRow
                                        | BlockKindData::TableCell
                                        | BlockKindData::HtmlTableRow(_)
                                        | BlockKindData::HtmlTableCell(_)
                                )
                        ) {
                            continue;
                        }
                        let flow = FlowPosition::from_prev(!seen_visible, false, prev_heading, prev_rule);
                        let unit = |id: BlockId, items| super::cull::UnitDesc {
                            id,
                            block_id,
                            node_ix: id.as_u64() as usize,
                            items,
                            flow,
                        };
                        match kind {
                            Some(BlockKindData::List { .. }) if doc.children(block_id).len() > LIST_CHUNK => {
                                let ids = Rc::<[BlockId]>::from(doc.children(block_id));
                                for start in (0..ids.len()).step_by(LIST_CHUNK) {
                                    let range = start..(start + LIST_CHUNK).min(ids.len());
                                    units.push(unit(ids[start], Some((range, ids.clone()))));
                                }
                            }
                            _ => units.push(unit(block_id, None)),
                        }
                        if !is_flow_skipped_kind(kind) {
                            seen_visible = true;
                            match kind {
                                Some(BlockKindData::Heading { level }) => {
                                    prev_heading = Some(*level);
                                    prev_rule = false;
                                }
                                Some(BlockKindData::HorizontalRule) => {
                                    prev_heading = None;
                                    prev_rule = true;
                                }
                                _ => {
                                    prev_heading = None;
                                    prev_rule = false;
                                }
                            }
                        }
                    }
                    let measured_heights = &cull_state.heights;
                    cull_state.index.rebuild_units(
                        frame_revision,
                        units.into_iter().map(|u| {
                            // Skip expensive heuristic estimation for units that already have a measured height.
                            let est = measured_heights.get(&u.id).copied().unwrap_or_else(|| {
                                let items_slice = u
                                    .items
                                    .as_ref()
                                    .map(|(range, ids)| &ids[range.clone()]);
                                estimate_unit_height(
                                    doc,
                                    u.block_id,
                                    items_slice,
                                    &fold_open,
                                    font_size_px,
                                    line_height_px,
                                    content_width_px,
                                    paragraph_gap_px,
                                )
                            });
                            (u, est)
                        }),
                    );
                    cull_state.node_count = cull_state.index.len();
                }
            }
            let index = &cull_state.index;
            let heights = &cull_state.heights;
            let n = index.len();
            // Units to lay out: always cover the core visible viewport, then
            // expand directionally into overscan while capping newly unmeasured
            // blocks per frame to avoid cold-layout frame spikes.
            let (first, last) = match visible_now {
                // Before prepaint provides the real viewport, measure ~1.5 screens
                // using heuristic heights so the first uncached frame stays fast.
                None => (
                    0,
                    (index.find(window.viewport_size().height * 1.5) + 1).min(n),
                ),
                Some((vis_top, vis_bottom)) => {
                    let vh = (vis_bottom - vis_top).max(px(300.));
                    let (top_margin, bottom_margin) = if cull_state.last_scroll_delta_y < px(-0.5) {
                        ((vh * 0.5).max(px(280.)), (vh * 1.0).max(px(440.)))
                    } else if cull_state.last_scroll_delta_y > px(0.5) {
                        ((vh * 1.0).max(px(440.)), (vh * 0.5).max(px(280.)))
                    } else {
                        let m = (vh * 0.75).max(px(360.));
                        (m, m)
                    };
                    let core_first = index.find((vis_top - px(120.)).max(px(0.))).min(n);
                    let core_last = (index.find(vis_bottom + px(120.)) + 1).min(n).max(core_first);
                    let ov_first = index.find((vis_top - top_margin).max(px(0.))).min(core_first);
                    let ov_last = (index.find(vis_bottom + bottom_margin) + 1).min(n).max(core_last);

                    let mut first = core_first;
                    let mut unmeasured_up = 0usize;
                    while first > ov_first {
                        let prev = first - 1;
                        if !heights.contains_key(&index.unit(prev).id) {
                            if unmeasured_up >= MAX_UNMEASURED_OVERSCAN_PER_SIDE {
                                break;
                            }
                            unmeasured_up += 1;
                        }
                        first = prev;
                    }

                    let mut last = core_last;
                    let mut unmeasured_down = 0usize;
                    while last < ov_last {
                        if !heights.contains_key(&index.unit(last).id) {
                            if unmeasured_down >= MAX_UNMEASURED_OVERSCAN_PER_SIDE {
                                break;
                            }
                            unmeasured_down += 1;
                        }
                        last += 1;
                    }
                    (first, last)
                }
            };
            cull_state.first_viewport_unit = first;
            cull_state.last_viewport_unit = last;
            let mut wanted: Vec<usize> = keep
                .iter()
                .filter_map(|id| index.unit_index(*id))
                .filter(|ix| *ix < first || *ix >= last)
                .collect();
            wanted.extend(first..last);
            let state = self.state.read(cx);
            // Keep moving units and their final layout measurable even after scrolling
            // away. The last measured unit otherwise keeps the larger cached height.
            for &fold in folds.keys() {
                if let Some(ix) = state.model.doc.path(fold).iter().find_map(|id| index.unit_index(*id)) {
                    cull_state.heights.remove(&index.unit(ix).id);
                    wanted.push(ix);
                }
            }
            if let Some(target) = state.navigation_jump.get()
                && let Some(ix) = state.model.doc.path(target).iter().find_map(|id| index.unit_index(*id))
            {
                // Measure near the destination in the jump frame so the
                // caret's position includes the actual nearby block heights.
                let height = state.scroll_handle.as_ref().map_or(window.viewport_size().height, |handle| {
                    handle.bounds().size.height
                });
                let margin = (height * 2.).max(px(600.));
                let start = index.find((index.prefix(ix) - margin).max(px(0.)));
                let end = (index.find(index.prefix(ix + 1) + margin) + 1).min(n);
                wanted.extend(start..end);
            }
            wanted.sort_unstable();
            wanted.dedup();
            let doc = &state.model.doc;
            let mut visible_blocks = Vec::with_capacity(wanted.len() * 2);
            for &unit_ix in &wanted {
                let unit = index.unit(unit_ix);
                match &unit.items {
                    Some((range, ids)) => visible_blocks.extend_from_slice(&ids[range.clone()]),
                    None => visible_blocks.push(unit.id),
                }
            }
            // The list wrapper has no keyed surface. Its rendered items and the
            // other wanted units supply the exact roots for surface registration.
            let mut ix = 0;
            while let Some(&id) = visible_blocks.get(ix) {
                let children = doc.children(id);
                if matches!(doc.kind(id), Some(super::kind::BlockKindData::Fold { .. }))
                    && !fold_body_visible(state, id, &folds)
                {
                    visible_blocks.extend(children.first().copied());
                } else {
                    visible_blocks.extend_from_slice(children);
                }
                ix += 1;
            }
            (wanted, visible_blocks)
        };

        // Phase 2: Register interactive surfaces ONLY for visible/pinned blocks,
        // and skip cloning `MarkdownExtensions` completely when the current
        // viewport contains only plain prose/headings/lists.
        let atom_bounds: AtomBounds = Arc::default();
        let fold_bounds: AtomBounds = Arc::default();
        let fold_body_bounds: AtomBounds = Arc::default();
        let table_viewports: AtomBounds = Arc::default();
        let columns_bounds: AtomBounds = Arc::default();
        let column_bounds: AtomBounds = Arc::default();
        let html_tables: super::html_table::Layouts = Arc::default();
        let code_preview_bounds: BoundsMap = Arc::default();
        let surface_highlights: SurfaceHighlights = Arc::default();
        let (
            has_html_table,
            has_code,
            has_image_embed,
            has_table,
            has_atom,
            has_fold,
            has_alert,
            has_styled,
        ) = {
            let state = self.state.read(cx);
            let doc = &state.model.doc;
            let mut html = false;
            let mut code = false;
            let mut image_embed = false;
            let mut table = false;
            let mut atom = false;
            let mut fold = false;
            let mut alert = false;
            let mut styled = false;
            for &id in &visible_blocks {
                let Some(entry) = doc.get(id) else {
                    continue;
                };
                if !entry.style.is_empty() {
                    styled = true;
                }
                if matches!(entry.content, super::document::BlockContent::Atom(_)) {
                    atom = true;
                }
                match &entry.kind {
                    BlockKindData::HtmlTable(_) => html = true,
                    BlockKindData::CodeBlock { .. } | BlockKindData::FrontMatter { .. } => {
                        code = true;
                    }
                    BlockKindData::Paragraph if state.is_standalone_image_embed(id) => {
                        image_embed = true;
                    }
                    BlockKindData::Table { .. }
                        if state.content_folding && doc.children(id).len() > 1 =>
                    {
                        table = true;
                    }
                    BlockKindData::Fold { .. } => fold = true,
                    BlockKindData::Alert { .. } => alert = true,
                    _ => {}
                }
            }
            (html, code, image_embed, table, atom, fold, alert, styled)
        };
        let effective_extensions = if has_html_table
            || has_code
            || has_image_embed
            || has_table
            || has_atom
            || has_fold
            || has_alert
            || has_styled
        {
            let mut extensions = (*extensions).clone();
            if has_html_table {
                let measured_html = html_tables.clone();
                let state = self.state.read(cx);
                let reveal = state
                    .reveal
                    .get()
                    .then(|| state.model.caret().map(|position| position.block))
                    .flatten();
                extensions = extensions.block_renderer(super::html_table::NAME, move |node, window, cx| {
                    super::html_table::render_live(node, Some(&measured_html), reveal, window, cx)
                });
            }
            if has_code || has_table || has_fold {
                extensions = extensions.block_surface("editor-fold-natural-body", |_, _| {
                    div().w_full().flex_shrink_0()
                });
            }
            if has_code || has_image_embed {
                code_preview::register_renderer(&mut extensions);
            }
            if has_code {
                register_code_surfaces(
                    &mut extensions,
                    &self.state,
                    &render_cx,
                    Some(code_preview_bounds.clone()),
                    Some((&fold_body_bounds, &folds)),
                    &visible_blocks,
                    cx,
                );
            }
            if has_table {
                register_table_surfaces(
                    &mut extensions,
                    &self.state,
                    Some((&fold_body_bounds, &folds)),
                    &visible_blocks,
                    cx,
                );
            }
            if has_atom {
                let doc = &self.state.read(cx).model.doc;
                for &id in &visible_blocks {
                    if matches!(doc.get(id).map(|e| &e.content), Some(super::document::BlockContent::Atom(_))) {
                        let bounds = atom_bounds.clone();
                        extensions = extensions.block_surface(format!("editor-atom-{}", id.as_u64()), move |_, _| {
                            let bounds = bounds.clone();
                            div().relative().min_h(px(20.)).child(
                                canvas(move |area, _, _| { bounds.lock().expect("atom bounds").insert(id, area); }, |_, _, _, _| {})
                                    .absolute().top_0().left_0().size_full(),
                            )
                        });
                    }
                }
            }
            if has_fold {
                register_fold_surfaces(
                    &mut extensions,
                    self.state.read(cx),
                    Some((&fold_bounds, &fold_body_bounds, &folds)),
                    Some((&surface_highlights, &self.state)),
                    &theme,
                    text_style.paragraph_gap(),
                    visible_blocks.iter().copied(),
                );
            }
            if has_alert {
                register_alert_surfaces(
                    &mut extensions,
                    self.state.read(cx),
                    (&surface_highlights, &self.state),
                    &theme,
                    visible_blocks.iter().copied(),
                );
            }
            if has_styled {
                register_style_surfaces(
                    &mut extensions,
                    self.state.read(cx),
                    Some((&surface_highlights, &self.state)),
                    &theme,
                    visible_blocks.iter().copied(),
                );
            }
            Arc::new(extensions)
        } else {
            extensions
        };
        let live = LiveSurfaces { code_previews: &code_preview_bounds, folds: &folds };
        // The outer surface paints the shared header and code background.
        let code_body_style = text_style.code_block().clone()
            .bg(gpui::transparent_black())
            .border_0();
        let node_cx = render_cx.clone()
            .with_style(text_style.clone().with_code_block(code_body_style))
            .with_markdown_extensions(effective_extensions)
            .with_body_font_size(typography.font_size.to_pixels(window.rem_size()));

        // Phase 3: Render only the `wanted` units with spacers between gaps.
        let mut children: Vec<AnyElement> = Vec::new();
        {
            let mut cull_state = cull.borrow_mut();
            let cull_state = &mut *cull_state;
            let index = &cull_state.index;
            let n = index.len();
            let mut cursor = px(0.);
            let mut rendered = 0;
            let projection_keys: Vec<_> = wanted
                .iter()
                .map(|&unit_ix| {
                    let unit = index.unit(unit_ix);
                    (unit.block_id, unit.items.as_ref().map(|(range, _)| range.clone()))
                })
                .collect();
            let projected_wanted: Vec<Option<Rc<super::projection::ProjectedBlock>>> =
                self.state.update(cx, |state, _| {
                    let blocks: Vec<_> = projection_keys
                        .into_iter()
                        .map(|(id, range)| match range {
                            Some(range) => state.project_list_chunk(id, range),
                            None => state.project_block(id),
                        })
                        .collect();
                    state.trim_projection_cache();
                    blocks
                });
            for (unit_ix, projected) in wanted.into_iter().zip(projected_wanted) {
                let unit = index.unit(unit_ix);
                let Some(projected) = projected else {
                    continue;
                };
                let Some(node) = projected.nodes.first() else {
                    continue;
                };
                let node_ix = unit.node_ix;
                let top = index.prefix(unit_ix);
                if top > cursor {
                    children.push(div().h(top - cursor).into_any_element());
                }
                cursor = top + index.height(unit_ix);
                rendered += 1;
                let flow = unit.flow;
                let is_last_node = unit_ix + 1 == n;
                let block_id = unit.block_id;
                let is_footnote_section = self
                    .state
                    .read(cx)
                    .model
                    .doc
                    .kind(block_id)
                    == Some(&BlockKindData::FootnoteSection);
                let is_columns = self
                    .state
                    .read(cx)
                    .model
                    .doc
                    .kind(block_id)
                    == Some(&BlockKindData::Columns);
                let footnote_colors = theme.tokens.colors.clone();
                let live_node = if unit.items.is_none() {
                    with_live_surfaces(
                        node,
                        unit.id,
                        self.state.read(cx),
                        &self.state,
                        Some(&live),
                    )
                } else {
                    Cow::Borrowed(node)
                };
                let element = match (&unit.items, live_node.as_ref()) {
                    (None, BlockNode::Surface { children: col_nodes, .. }) if is_columns => {
                        let (col_ids, widths, content_w, readonly, resizing_pair, body_font) = {
                            let st = self.state.read(cx);
                            let ids = st.model.doc.children(block_id).to_vec();
                            let ws: Vec<u16> = ids
                                .iter()
                                .map(|&cid| st.effective_column_width(cid))
                                .collect();
                            let cw = st
                                .frame
                                .borrow()
                                .content
                                .map(|b| b.size.width)
                                .filter(|&w| w > px(0.))
                                .unwrap_or_else(|| window.viewport_size().width.min(px(720.)));
                            let pair = st
                                .column_resize
                                .as_ref()
                                .filter(|r| r.columns_id == block_id)
                                .map(|r| (r.left_col, r.right_col));
                            (
                                ids,
                                ws,
                                cw,
                                st.is_readonly(),
                                pair,
                                typography.font_size.to_pixels(window.rem_size()),
                            )
                        };
                        let gutter = px(super::state::COLUMN_GUTTER_PX);
                        let usable_w =
                            (content_w - gutter * (col_ids.len().saturating_sub(1) as f32))
                                .max(px(0.));
                        let col_px: Vec<Pixels> = widths
                            .iter()
                            .map(|&w| usable_w * (w as f32 / super::kind::COLUMN_WIDTH_TOTAL as f32))
                            .collect();
                        let stacked = f32::from(content_w) < super::state::NARROW_STACK_WIDTH_PX
                            || col_px
                                .iter()
                                .any(|&w| f32::from(w) < super::state::MIN_COLUMN_PX);
                        let mut row_items: Vec<AnyElement> = Vec::with_capacity(col_ids.len() * 2);
                        for (col_ix, (col_node, &col_id)) in
                            col_nodes.iter().zip(col_ids.iter()).enumerate()
                        {
                            let BlockNode::Surface { children: inner_nodes, .. } = col_node else {
                                continue;
                            };
                            let child_ids = self.state.read(cx).model.doc.children(col_id).to_vec();
                            let col_w = if stacked { content_w } else { col_px[col_ix] };
                            let inner_refs: Vec<&BlockNode> = inner_nodes.iter().collect();
                            let mut col_children = Vec::with_capacity(inner_nodes.len());
                            for (c_ix, (inner_node, &child_id)) in
                                inner_nodes.iter().zip(child_ids.iter()).enumerate()
                            {
                                let c_flow = FlowPosition::at(&inner_refs, c_ix, false)
                                    .last(c_ix + 1 == inner_refs.len());
                                let rendered_child = window.with_id(
                                    ("editor-col-child", child_id.as_u64() as usize),
                                    |window| match inner_node {
                                        BlockNode::CodeBlock(_) => {
                                            let code = inner_node.render(c_ix, c_flow, &node_cx, window, cx);
                                            super::code_ui::source_container(
                                                &render_cx, &self.state, child_id, None, window, cx,
                                            )
                                                .child(code)
                                                .into_any_element()
                                        }
                                        BlockNode::Custom { node, .. } if node.name() == super::html_table::NAME => {
                                            div().relative().w_full()
                                                .child(inner_node.render(c_ix, c_flow, &node_cx, window, cx))
                                                .children(super::table_ui::controls(&self.state, child_id, window, cx))
                                                .into_any_element()
                                        }
                                        BlockNode::Table(_) => {
                                            let foldable = {
                                                let st = self.state.read(cx);
                                                st.content_folding && st.model.doc.children(child_id).len() > 1
                                            };
                                            let c_is_last = c_ix + 1 == inner_refs.len();
                                            // Keep paragraph_gap outside the fold clip so collapsing
                                            // never eats the trailing gap or lets row 1 peek into it.
                                            let table_flow = if foldable { c_flow.last(true) } else { c_flow };
                                            let table = inner_node.render(c_ix, table_flow, &node_cx, window, cx);
                                            let table = wrap_table_fold_body(
                                                table,
                                                child_id,
                                                self.state.read(cx),
                                                &folds,
                                                &fold_body_bounds,
                                            );
                                            if let Some(sticky) = sticky.as_ref() {
                                                register_table_scroll(sticky, child_id, c_ix, window, cx);
                                            }
                                            let viewports = table_viewports.clone();
                                            let controls = super::table_ui::controls(
                                                &self.state,
                                                child_id,
                                                window,
                                                cx,
                                            );
                                            let (controls_above, controls_overlay) = if foldable {
                                                (controls, None)
                                            } else {
                                                (None, controls)
                                            };
                                            div()
                                                .relative()
                                                .w_full()
                                                .when(foldable && !c_is_last, |d| d.mb(text_style.paragraph_gap()))
                                                .children(controls_above)
                                                .child(table)
                                                .child(
                                                    canvas(
                                                        move |bounds, _, _| {
                                                            viewports
                                                                .lock()
                                                                .expect("table viewports")
                                                                .insert(child_id, bounds);
                                                        },
                                                        |_, _, _, _| {},
                                                    )
                                                    .absolute()
                                                    .inset_0(),
                                                )
                                                .children(controls_overlay)
                                                .into_any_element()
                                        }
                                        BlockNode::List {
                                            children: items,
                                            ordered,
                                            start,
                                            ..
                                        } => {
                                            let item_ids = self
                                                .state
                                                .read(cx)
                                                .model
                                                .doc
                                                .children(child_id)
                                                .to_vec();
                                            let has_item_motion = {
                                                let ripple =
                                                    self.state.read(cx).block_ripple.borrow();
                                                item_ids.iter().any(|id| {
                                                    dragged_blocks.contains(id)
                                                        || settle_state.as_ref().is_some_and(
                                                            |(s, _, _, _)| s.blocks.contains(id),
                                                        )
                                                        || ripple.offset(id).abs() > 0.05
                                                })
                                            };
                                            if !has_item_motion {
                                                inner_node.render(c_ix, c_flow, &node_cx, window, cx)
                                            } else {
                                                let c_is_last = c_ix + 1 == inner_refs.len();
                                                let mut rows = Vec::with_capacity(items.len());
                                                for (item_ix, (item_node, &item_id)) in
                                                    items.iter().zip(item_ids.iter()).enumerate()
                                                {
                                                    let single = BlockNode::List {
                                                        children: vec![item_node.clone()],
                                                        ordered: *ordered,
                                                        start: if *ordered {
                                                            Some(start.unwrap_or(1) + item_ix as u32)
                                                        } else {
                                                            *start
                                                        },
                                                        span: None,
                                                    };
                                                    let item_flow = if item_ix == 0 {
                                                        c_flow
                                                    } else {
                                                        c_flow.first(false)
                                                    };
                                                    let is_last_item = item_ix + 1 == items.len();
                                                    let rendered_item = single.render(
                                                        c_ix,
                                                        item_flow.last(!is_last_item || c_is_last),
                                                        &node_cx,
                                                        window,
                                                        cx,
                                                    );
                                                    let item_dragged =
                                                        dragged_blocks.contains(&item_id);
                                                    let item_settle = settle_state.as_ref().filter(
                                                        |(s, _, _, _)| s.blocks.contains(&item_id),
                                                    );
                                                    let item_restore_opacity =
                                                        item_settle.and_then(|(_, _, op, _)| *op);
                                                    let item_el = div()
                                                        .w_full()
                                                        .min_w_0()
                                                        .when(item_dragged, |d| {
                                                            d.opacity(drag_source_opacity)
                                                        })
                                                        .when_some(item_restore_opacity, |d, op| {
                                                            d.opacity(op)
                                                        })
                                                        .child(rendered_item)
                                                        .into_any_element();
                                                    let item_el = if let Some((
                                                        settle,
                                                        remaining,
                                                        _,
                                                        glow_alpha,
                                                    )) = item_settle
                                                        && (remaining.abs() > 0.002
                                                            || *glow_alpha > 0.002)
                                                    {
                                                        DragSettleShift {
                                                            child: item_el,
                                                            card_origin: settle.card_origin,
                                                            group_origin: settle_group_origin
                                                                .clone(),
                                                            remaining: *remaining,
                                                            landing_glow: (*glow_alpha > 0.002)
                                                                .then(|| {
                                                                    theme
                                                                        .tokens
                                                                        .colors
                                                                        .primary
                                                                        .opacity(*glow_alpha)
                                                                }),
                                                        }
                                                        .into_any_element()
                                                    } else {
                                                        let ripple_dy = if item_dragged {
                                                            0.0
                                                        } else {
                                                            self.state
                                                                .read(cx)
                                                                .block_ripple
                                                                .borrow()
                                                                .offset(&item_id)
                                                        };
                                                        if ripple_dy.abs() > 0.05 {
                                                            RippleOffsetShift {
                                                                child: item_el,
                                                                dy: px(ripple_dy),
                                                            }
                                                            .into_any_element()
                                                        } else {
                                                            item_el
                                                        }
                                                    };
                                                    rows.push(if item_ix > 0 {
                                                        div()
                                                            .w_full()
                                                            .min_w_0()
                                                            .pt(body_font * 0.25)
                                                            .child(item_el)
                                                            .into_any_element()
                                                    } else {
                                                        item_el
                                                    });
                                                }
                                                div()
                                                    .w_full()
                                                    .min_w_0()
                                                    .children(rows)
                                                    .into_any_element()
                                            }
                                        }
                                        _ => {
                                            let rendered =
                                                inner_node.render(c_ix, c_flow, &node_cx, window, cx);
                                            let caption = {
                                                let st = self.state.read(cx);
                                                if st.image_policy() != super::ImagePolicy::Placeholder
                                                    && !st.is_standalone_image_embed(child_id)
                                                    && let Some(image) = st.standalone_image_node(child_id)
                                                {
                                                    let title = image
                                                        .title
                                                        .filter(|t| !t.trim().is_empty());
                                                    let edit_input =
                                                        st.active_image_caption_edit(child_id);
                                                    if title.is_some() || edit_input.is_some() {
                                                        let frame = st.frame.borrow();
                                                        let atom_width = frame
                                                            .leaf(child_id)
                                                            .and_then(|leaf| leaf.atom_bounds(0))
                                                            .map(|atom| atom.size.width.min(col_w))
                                                            .filter(|&w| w > px(0.));
                                                        let override_width = st
                                                            .active_image_override()
                                                            .filter(|ov| {
                                                                ov.block == child_id && ov.offset == 0
                                                            })
                                                            .map(|ov| ov.width.min(col_w));
                                                        let image_width = override_width
                                                            .or(atom_width)
                                                            .or_else(|| {
                                                                image.width.map(|w| {
                                                                    w.to_pixels(
                                                                        col_w.into(),
                                                                        window.rem_size(),
                                                                    )
                                                                    .min(col_w)
                                                                })
                                                            })
                                                            .unwrap_or(col_w);
                                                        let interactive = (!st.is_readonly())
                                                            .then(|| (self.state.clone(), child_id));
                                                        render_standalone_image_caption(
                                                            title,
                                                            edit_input,
                                                            image_width,
                                                            col_w,
                                                            body_font,
                                                            theme.tokens.colors.muted_foreground,
                                                            theme.tokens.colors.primary,
                                                            interactive,
                                                        )
                                                    } else {
                                                        None
                                                    }
                                                } else {
                                                    None
                                                }
                                            };
                                            if let Some(caption) = caption {
                                                div()
                                                    .w_full()
                                                    .child(rendered)
                                                    .child(caption)
                                                    .into_any_element()
                                            } else {
                                                rendered
                                            }
                                        }
                                    },
                                );
                                let child_dragged = dragged_blocks.contains(&child_id);
                                let child_settle = settle_state
                                    .as_ref()
                                    .filter(|(s, _, _, _)| s.blocks.contains(&child_id));
                                let child_restore_opacity =
                                    child_settle.and_then(|(_, _, op, _)| *op);
                                let c_extra_gap = if is_invisible_node(inner_node) {
                                    px(0.)
                                } else if let Some(next_node) = inner_nodes[c_ix + 1..]
                                    .iter()
                                    .find(|n| !is_invisible_node(n))
                                {
                                    container_extra_gap(
                                        is_container_node(inner_node),
                                        matches!(inner_node, BlockNode::Heading { .. }),
                                        is_container_node(next_node),
                                        matches!(next_node, BlockNode::Heading { .. }),
                                    )
                                } else {
                                    px(0.)
                                };
                                let child_el = div()
                                    .w_full()
                                    .min_w_0()
                                    .when(child_dragged, |d| d.opacity(drag_source_opacity))
                                    .when_some(child_restore_opacity, |d, op| d.opacity(op))
                                    .child(rendered_child)
                                    .into_any_element();
                                let child_el = if let Some((settle, remaining, _, glow_alpha)) = child_settle
                                    && (remaining.abs() > 0.002 || *glow_alpha > 0.002)
                                {
                                    DragSettleShift {
                                        child: child_el,
                                        card_origin: settle.card_origin,
                                        group_origin: settle_group_origin.clone(),
                                        remaining: *remaining,
                                        landing_glow: (*glow_alpha > 0.002)
                                            .then(|| theme.tokens.colors.primary.opacity(*glow_alpha)),
                                    }
                                    .into_any_element()
                                } else {
                                    let ripple_dy = if child_dragged {
                                        0.0
                                    } else {
                                        self.state.read(cx).block_ripple.borrow().offset(&child_id)
                                    };
                                    if ripple_dy.abs() > 0.05 {
                                        RippleOffsetShift {
                                            child: child_el,
                                            dy: px(ripple_dy),
                                        }
                                        .into_any_element()
                                    } else {
                                        child_el
                                    }
                                };
                                col_children.push(if c_extra_gap > px(0.) {
                                    div().w_full().min_w_0().pb(c_extra_gap).child(child_el).into_any_element()
                                } else {
                                    child_el
                                });
                            }
                            let col_bounds_map = column_bounds.clone();
                            let col_el = div()
                                .id(("editor-col", col_id.as_u64() as usize))
                                .relative()
                                .min_w_0()
                                .when(stacked, |d| d.w_full())
                                .when(!stacked, |d| d.w(col_w).flex_shrink_0())
                                .flex()
                                .flex_col()
                                .children(col_children)
                                .child(
                                    canvas(
                                        move |area, _, _| {
                                            col_bounds_map
                                                .lock()
                                                .expect("column bounds")
                                                .insert(col_id, area);
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                                .into_any_element();
                            row_items.push(col_el);
                            if !stacked && col_ix + 1 < col_ids.len() {
                                let left_col = col_id;
                                let right_col = col_ids[col_ix + 1];
                                let active_divider = resizing_pair == Some((left_col, right_col));
                                let resize_state = self.state.clone();
                                let divider_color = if active_divider {
                                    theme.tokens.colors.primary
                                } else {
                                    theme.tokens.colors.border.opacity(0.0)
                                };
                                let hover_color = theme.tokens.colors.primary.opacity(0.55);
                                let divider = div()
                                    .id(("editor-col-divider", left_col.as_u64() as usize))
                                    .w(gutter)
                                    .self_stretch()
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_center()
                                    .py(px(2.))
                                    .when(!readonly, |d| {
                                        d.cursor(CursorStyle::ResizeLeftRight)
                                            .group("col-divider")
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                move |event, _, cx| {
                                                    cx.stop_propagation();
                                                    resize_state.update(cx, |state, cx| {
                                                        if event.click_count >= 2 {
                                                            state.equalize_columns(block_id, cx);
                                                        } else {
                                                            state.start_column_resize(
                                                                block_id,
                                                                left_col,
                                                                right_col,
                                                                event.position.x,
                                                                usable_w,
                                                                cx,
                                                            );
                                                        }
                                                    });
                                                },
                                            )
                                    })
                                    .child(
                                        div()
                                            .w(px(2.5))
                                            .h_full()
                                            .min_h(px(24.))
                                            .rounded(px(2.))
                                            .bg(divider_color)
                                            .when(!readonly && !active_divider, |bar| {
                                                bar.group_hover("col-divider", |s| {
                                                    s.bg(hover_color)
                                                })
                                            }),
                                    )
                                    .into_any_element();
                                row_items.push(divider);
                            }
                        }
                        let cols_bounds_map = columns_bounds.clone();
                        div()
                            .id(("editor-columns", block_id.as_u64() as usize))
                            .relative()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .when(stacked, |d| d.flex_col().gap(px(12.)))
                            .when(!stacked, |d| d.flex_row().items_stretch())
                            .children(row_items)
                            .child(
                                canvas(
                                    move |area, _, _| {
                                        cols_bounds_map
                                            .lock()
                                            .expect("columns bounds")
                                            .insert(block_id, area);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .into_any_element()
                    }
                    (
                        items_slice,
                        BlockNode::List {
                            children: items,
                            ..
                        },
                    ) if is_footnote_section => {
                        let body_font = typography.font_size.to_pixels(window.rem_size());
                        let footnote_font = body_font * 0.9;
                        let footnote_node_cx = node_cx.clone().with_body_font_size(footnote_font);
                        let indent = footnote_font * 1.4;
                        let (range_start, last_chunk, item_ids, needs_live) = match items_slice {
                            Some((range, ids)) => (
                                range.start,
                                range.end == ids.len(),
                                ids[range.clone()].to_vec(),
                                true,
                            ),
                            None => (
                                0,
                                true,
                                self.state.read(cx).model.doc.children(block_id).to_vec(),
                                false,
                            ),
                        };
                        let rows: Vec<AnyElement> = items
                            .iter()
                            .zip(item_ids.iter())
                            .enumerate()
                            .map(|(item_ix, (node, id))| {
                                let item = if needs_live {
                                    with_live_surfaces(
                                        node,
                                        *id,
                                        self.state.read(cx),
                                        &self.state,
                                        Some(&live),
                                    )
                                    .into_owned()
                                } else {
                                    node.clone()
                                };
                                let BlockNode::ListItem { children, .. } = item else {
                                    return div().into_any_element();
                                };
                                let model = &self.state.read(cx).model;
                                let Some(BlockKindData::Footnote { identifier }) = model.doc.kind(*id) else {
                                    return div().into_any_element();
                                };
                                let number = model.footnote_number(identifier);
                                let identifier = identifier.clone();
                                let editor = self.state.clone();
                                let label = div()
                                    .id(("footnote-id", id.as_u64() as usize))
                                    .flex_none()
                                    .max_w(gpui::relative(0.32))
                                    .mr(footnote_font * 0.4)
                                    .text_color(footnote_colors.primary)
                                    .cursor_pointer()
                                    .child(div().truncate().child(format!("{identifier}:")))
                                    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                                        cx.stop_propagation();
                                        editor.update(cx, |_, cx| {
                                            cx.emit(crate::BlockEditorEvent::EditFootnoteRequested {
                                                identifier: identifier.clone(),
                                                anchor_bounds: Bounds::new(event.position, size(px(0.), px(0.))),
                                            });
                                        });
                                    });
                                let body = BlockNode::Root {
                                    children,
                                    align: None,
                                    indent: false,
                                    span: None,
                                }
                                .render(
                                    node_ix,
                                    if range_start == 0 && item_ix == 0 {
                                        flow
                                    } else {
                                        flow.first(false)
                                    }
                                    .last(!(last_chunk && item_ix + 1 == items.len()) || is_last_node),
                                    &footnote_node_cx,
                                    window,
                                    cx,
                                );
                                let prefix = number.map_or_else(
                                    || div().w(indent).into_any_element(),
                                    |number| {
                                        div()
                                            .flex_none()
                                            .min_w(indent)
                                            .pr(indent * 0.3)
                                            .text_right()
                                            .text_color(footnote_colors.primary)
                                            .child(format!("{number}."))
                                            .into_any_element()
                                    },
                                );
                                div()
                                    .w_full()
                                    .flex()
                                    .items_start()
                                    .when(item_ix > 0, |row| row.pt(footnote_font * 0.45))
                                    .when(number.is_none(), |row| {
                                        row.text_color(footnote_colors.muted_foreground)
                                    })
                                    .child(prefix)
                                    .child(label)
                                    .child(div().flex_1().min_w_0().child(body))
                                    .into_any_element()
                            })
                            .collect();
                        div()
                            .w_full()
                            .text_size(footnote_font)
                            .children(rows)
                            .into_any_element()
                    }
                    (
                        items_slice,
                        BlockNode::List {
                            children: items,
                            ordered,
                            start,
                            ..
                        },
                    ) => {
                        let (range_start, last_chunk, chunk_ids, needs_item_live): (
                            usize,
                            bool,
                            Cow<'_, [BlockId]>,
                            bool,
                        ) = match items_slice {
                            Some((range, ids)) => (
                                range.start,
                                range.end == ids.len(),
                                Cow::Borrowed(&ids[range.clone()]),
                                true,
                            ),
                            None => (
                                0,
                                true,
                                Cow::Owned(self.state.read(cx).model.doc.children(block_id).to_vec()),
                                false,
                            ),
                        };
                        let has_item_motion = {
                            let ripple = self.state.read(cx).block_ripple.borrow();
                            chunk_ids.iter().any(|id| {
                                dragged_blocks.contains(id)
                                    || settle_state
                                        .as_ref()
                                        .is_some_and(|(s, _, _, _)| s.blocks.contains(id))
                                    || ripple.offset(id).abs() > 0.05
                            })
                        };
                        if !has_item_motion {
                            let flow = if range_start == 0 {
                                flow
                            } else {
                                flow.first(false)
                            };
                            let needs_live = needs_item_live && {
                                let st = self.state.read(cx);
                                chunk_ids
                                    .iter()
                                    .any(|&id| block_needs_live_surface(&st.model.doc, id, st, false))
                            };
                            if !needs_live {
                                // Fast zero-clone path: `list_chunk` already baked `start`,
                                // and unchunked lists already applied `with_live_surfaces`.
                                live_node.render(
                                    node_ix,
                                    flow.last(!last_chunk || is_last_node),
                                    &node_cx,
                                    window,
                                    cx,
                                )
                            } else {
                                let chunk = BlockNode::List {
                                    children: items
                                        .iter()
                                        .zip(chunk_ids.iter())
                                        .map(|(node, id)| {
                                            with_live_surfaces(
                                                node,
                                                *id,
                                                self.state.read(cx),
                                                &self.state,
                                                Some(&live),
                                            )
                                            .into_owned()
                                        })
                                        .collect(),
                                    ordered: *ordered,
                                    start: *start,
                                    span: None,
                                };
                                chunk.render(
                                    node_ix,
                                    // Inner chunks drop the list's bottom gap.
                                    flow.last(!last_chunk || is_last_node),
                                    &node_cx,
                                    window,
                                    cx,
                                )
                            }
                        } else {
                            let body_font = typography.font_size.to_pixels(window.rem_size());
                            let mut rows = Vec::with_capacity(items.len());
                            for (item_ix, (item_node, &item_id)) in
                                items.iter().zip(chunk_ids.iter()).enumerate()
                            {
                                let live_item = if needs_item_live {
                                    with_live_surfaces(
                                        item_node,
                                        item_id,
                                        self.state.read(cx),
                                        &self.state,
                                        Some(&live),
                                    )
                                    .into_owned()
                                } else {
                                    item_node.clone()
                                };
                                let single = BlockNode::List {
                                    children: vec![live_item],
                                    ordered: *ordered,
                                    start: if *ordered {
                                        Some(start.unwrap_or(1) + item_ix as u32)
                                    } else {
                                        *start
                                    },
                                    span: None,
                                };
                                let item_flow = if range_start + item_ix == 0 {
                                    flow
                                } else {
                                    flow.first(false)
                                };
                                let is_last_item = last_chunk && item_ix + 1 == items.len();
                                let rendered_item = single.render(
                                    node_ix,
                                    item_flow.last(!is_last_item || is_last_node),
                                    &node_cx,
                                    window,
                                    cx,
                                );
                                let item_dragged = dragged_blocks.contains(&item_id);
                                let item_settle = settle_state
                                    .as_ref()
                                    .filter(|(s, _, _, _)| s.blocks.contains(&item_id));
                                let item_restore_opacity =
                                    item_settle.and_then(|(_, _, op, _)| *op);
                                let item_el = div()
                                    .w_full()
                                    .min_w_0()
                                    .when(item_dragged, |d| d.opacity(drag_source_opacity))
                                    .when_some(item_restore_opacity, |d, op| d.opacity(op))
                                    .child(rendered_item)
                                    .into_any_element();
                                let item_el = if let Some((settle, remaining, _, glow_alpha)) =
                                    item_settle
                                    && (remaining.abs() > 0.002 || *glow_alpha > 0.002)
                                {
                                    DragSettleShift {
                                        child: item_el,
                                        card_origin: settle.card_origin,
                                        group_origin: settle_group_origin.clone(),
                                        remaining: *remaining,
                                        landing_glow: (*glow_alpha > 0.002)
                                            .then(|| theme.tokens.colors.primary.opacity(*glow_alpha)),
                                    }
                                    .into_any_element()
                                } else {
                                    let ripple_dy = if item_dragged {
                                        0.0
                                    } else {
                                        self.state.read(cx).block_ripple.borrow().offset(&item_id)
                                    };
                                    if ripple_dy.abs() > 0.05 {
                                        RippleOffsetShift {
                                            child: item_el,
                                            dy: px(ripple_dy),
                                        }
                                        .into_any_element()
                                    } else {
                                        item_el
                                    }
                                };
                                rows.push(if item_ix > 0 {
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .pt(body_font * 0.25)
                                        .child(item_el)
                                        .into_any_element()
                                } else {
                                    item_el
                                });
                            }
                            div().w_full().min_w_0().children(rows).into_any_element()
                        }
                    }
                    (_, BlockNode::CodeBlock(_)) => {
                        let code = node.render(node_ix, flow.last(is_last_node), &node_cx, window, cx);
                        super::code_ui::source_container(&render_cx, &self.state, unit.id, None, window, cx)
                            .child(code)
                            .into_any_element()
                    }
                    (_, BlockNode::Custom { node, .. }) if node.name() == super::html_table::NAME => {
                        div().relative().w_full()
                            .child(live_node.render(node_ix, flow, &node_cx, window, cx))
                            .children(super::table_ui::controls(&self.state, unit.id, window, cx))
                            .into_any_element()
                    }
                    (_, BlockNode::Table(_)) => {
                        let table_id = unit.id;
                        let foldable = {
                            let st = self.state.read(cx);
                            st.content_folding && st.model.doc.children(table_id).len() > 1
                        };
                        // Keep paragraph_gap outside the fold clip so collapsing
                        // never eats the trailing gap or lets row 1 peek into it.
                        let table_flow = flow.last(is_last_node || foldable);
                        let table = live_node.render(node_ix, table_flow, &node_cx, window, cx);
                        let table = wrap_table_fold_body(
                            table,
                            table_id,
                            self.state.read(cx),
                            &folds,
                            &fold_body_bounds,
                        );
                        if let Some(sticky) = sticky.as_ref() {
                            register_table_scroll(sticky, table_id, node_ix, window, cx);
                        }
                        let viewports = table_viewports.clone();
                        let controls = super::table_ui::controls(
                            &self.state,
                            unit.id,
                            window,
                            cx,
                        );
                        let (controls_above, controls_overlay) = if foldable {
                            (controls, None)
                        } else {
                            (None, controls)
                        };
                        div()
                            .relative()
                            .w_full()
                            .when(foldable && !is_last_node, |d| d.mb(text_style.paragraph_gap()))
                            .children(controls_above)
                            .child(table)
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        viewports
                                            .lock()
                                            .expect("table viewports")
                                            .insert(table_id, bounds);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .children(controls_overlay)
                            .into_any_element()
                    }
                    _ => {
                        let standalone_image = self
                            .state
                            .read(cx)
                            .is_standalone_image_block(unit.id);
                        let rendered = live_node.render(node_ix, flow.last(is_last_node), &node_cx, window, cx);
                        let rendered = if standalone_image {
                            div()
                                .w_full()
                                .flex()
                                .justify_center()
                                // Let the flow shrink below the image's intrinsic width.
                                .child(div().min_w_0().max_w_full().child(rendered))
                                .into_any_element()
                        } else {
                            rendered
                        };
                        let caption = {
                            let state = self.state.read(cx);
                            if state.image_policy() != super::ImagePolicy::Placeholder
                                && !state.is_standalone_image_embed(unit.id)
                                && let Some(image) = state.standalone_image_node(unit.id)
                            {
                                let title = image.title.filter(|t| !t.trim().is_empty());
                                let edit_input = state.active_image_caption_edit(unit.id);
                                if title.is_some() || edit_input.is_some() {
                                    let body_font = typography.font_size.to_pixels(window.rem_size());
                                    let frame = state.frame.borrow();
                                    let content_width = frame
                                        .content
                                        .map(|b| b.size.width)
                                        .filter(|&w| w > px(0.))
                                        .unwrap_or(px(680.));
                                    let atom_width = frame
                                        .leaf(unit.id)
                                        .and_then(|leaf| leaf.atom_bounds(0))
                                        .map(|atom| atom.size.width.min(content_width))
                                        .filter(|&w| w > px(0.));
                                    let override_width = state
                                        .active_image_override()
                                        .filter(|ov| ov.block == unit.id && ov.offset == 0)
                                        .map(|ov| ov.width.min(content_width));
                                    let image_width = override_width
                                        .or(atom_width)
                                        .or_else(|| {
                                            image.width.map(|w| {
                                                w.to_pixels(content_width.into(), window.rem_size())
                                                    .min(content_width)
                                            })
                                        })
                                        .unwrap_or(content_width);
                                    let interactive = (!state.is_readonly())
                                        .then(|| (self.state.clone(), unit.id));
                                    render_standalone_image_caption(
                                        title,
                                        edit_input,
                                        image_width,
                                        content_width,
                                        body_font,
                                        theme.tokens.colors.muted_foreground,
                                        theme.tokens.colors.primary,
                                        interactive,
                                    )
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        };
                        if let Some(caption) = caption {
                            div()
                                .w_full()
                                .child(rendered)
                                .child(caption)
                                .into_any_element()
                        } else {
                            rendered
                        }
                    }
                };
                let is_first_footnote_chunk = unit
                    .items
                    .as_ref()
                    .is_none_or(|(range, _)| range.start == 0);
                let element = if is_footnote_section && is_first_footnote_chunk {
                    div()
                        .w_full()
                        .mt(px(22.))
                        .pt(px(14.))
                        .border_t_1()
                        .border_color(footnote_colors.divider.opacity(0.32))
                        .child(element)
                        .into_any_element()
                } else {
                    element
                };
                let is_dragged_block = dragged_blocks.contains(&block_id);
                let is_settle_block = settle_state
                    .as_ref()
                    .is_some_and(|(s, _, _, _)| s.blocks.contains(&block_id));
                let settle_restore_opacity = settle_state
                    .as_ref()
                    .filter(|(s, _, _, _)| s.blocks.contains(&block_id))
                    .and_then(|(_, _, op, _)| *op);
                // Per-block accessibility node around the rendered block.
                let element = match block_role(node) {
                    Some((role, level)) => div()
                        .id(("block", unit.id.as_u64() as usize))
                        .relative()
                        .role(role)
                        .when_some(level, |this, level| this.aria_level(level))
                        // The projection ID is shared by every rendered chunk of a long list.
                        .when(is_dragged_block, |this| this.opacity(drag_source_opacity))
                        .when_some(settle_restore_opacity, |this, op| this.opacity(op))
                        .child(element)
                        .into_any_element(),
                    None => element,
                };
                let element = if is_settle_block
                    && let Some((settle, remaining, _, glow_alpha)) = &settle_state
                    && (remaining.abs() > 0.002 || *glow_alpha > 0.002)
                {
                    DragSettleShift {
                        child: element,
                        card_origin: settle.card_origin,
                        group_origin: settle_group_origin.clone(),
                        remaining: *remaining,
                        landing_glow: (*glow_alpha > 0.002)
                            .then(|| theme.tokens.colors.primary.opacity(*glow_alpha)),
                    }
                    .into_any_element()
                } else {
                    let ripple_dy = if is_dragged_block {
                        0.0
                    } else {
                        self.state.read(cx).block_ripple.borrow().offset(&block_id)
                    };
                    if ripple_dy.abs() > 0.05 {
                        RippleOffsetShift {
                            child: element,
                            dy: px(ripple_dy),
                        }
                        .into_any_element()
                    } else {
                        element
                    }
                };
                let element = {
                    let diff_style = self.state.read(cx).diff_overlay.as_ref().and_then(|overlay| {
                        let decor = overlay.blocks.get(&block_id)?;
                        let active = overlay.active_change == Some(decor.change_index);
                        Some((
                            decor.kind,
                            decor.change_index,
                            active,
                            overlay.palette(),
                            overlay.action.clone(),
                        ))
                    });
                    if let Some((kind, change_index, active, diff_palette, action)) = diff_style {
                        let (bg, border) = match (kind, active) {
                            (crate::diff::DiffBlockKind::Added, true) => {
                                (diff_palette.added_block_bg, diff_palette.active_border)
                            }
                            (crate::diff::DiffBlockKind::Added, false) => {
                                (diff_palette.added_block_bg, diff_palette.added_block_border)
                            }
                            (crate::diff::DiffBlockKind::Removed, true) => {
                                (diff_palette.removed_block_bg, diff_palette.active_border)
                            }
                            (crate::diff::DiffBlockKind::Removed, false) => {
                                (diff_palette.removed_block_bg, diff_palette.removed_block_border)
                            }
                            (crate::diff::DiffBlockKind::Modified, true) => {
                                (diff_palette.active_bg, diff_palette.active_border)
                            }
                            (crate::diff::DiffBlockKind::Modified, false) => (
                                gpui::transparent_black(),
                                diff_palette.modified_block_border,
                            ),
                        };
                        let muted_removed =
                            matches!(kind, crate::diff::DiffBlockKind::Removed) && !active;
                        let group_name: SharedString =
                            format!("diff-blk-{}", block_id.as_u64()).into();
                        let hover_action = action.map(|action| {
                            let colors = &theme.tokens.colors;
                            let surface = colors.surface;
                            let border_c = colors.border;
                            let fg = colors.surface_foreground;
                            let primary = colors.primary;
                            let hover_bg = primary.opacity(0.10);
                            let shadow = vec![
                                gpui::BoxShadow::new(
                                    px(0.),
                                    px(2.),
                                    gpui::hsla(0., 0., 0., 0.12),
                                )
                                .blur_radius(px(6.)),
                            ];
                            let on_click = action.on_click.clone();
                            div()
                                .id(("diff-blk-action", block_id.as_u64() as usize))
                                .absolute()
                                .top(px(5.))
                                .right(px(6.))
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .bg(surface)
                                .border_1()
                                .border_color(border_c)
                                .shadow(shadow)
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(fg)
                                .opacity(0.0)
                                .group_hover(group_name.clone(), |s| s.opacity(1.0))
                                .hover(move |s| {
                                    s.opacity(1.0)
                                        .bg(hover_bg)
                                        .border_color(primary.opacity(0.45))
                                        .text_color(primary)
                                })
                                .child(
                                    Icon::new(gpui_kit::assets::IconName::RotateCcw)
                                        .size(px(11.5)),
                                )
                                .child(action.label)
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_click(change_index, window, cx);
                                })
                        });
                        div()
                            .relative()
                            .group(group_name)
                            .w_full()
                            .mx(px(-10.))
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .border(px(1.5))
                            .border_color(border)
                            .bg(bg)
                            .child(
                                div()
                                    .w_full()
                                    .when(muted_removed, |d| d.opacity(0.86))
                                    .child(element),
                            )
                            .children(hover_action)
                            .into_any_element()
                    } else {
                        element
                    }
                };
                let is_inner_list_chunk = unit
                    .items
                    .as_ref()
                    .is_some_and(|(range, ids)| range.end < ids.len());
                let extra_gap = if is_inner_list_chunk || is_invisible_node(live_node.as_ref()) {
                    px(0.)
                } else {
                    let doc = &self.state.read(cx).model.doc;
                    if let Some(next_unit) = ((unit_ix + 1)..n)
                        .map(|ix| index.unit(ix))
                        .find(|u| !is_invisible_kind(doc.kind(u.block_id)))
                    {
                        let next_kind = doc.kind(next_unit.block_id);
                        container_extra_gap(
                            is_container_node(live_node.as_ref()),
                            matches!(live_node.as_ref(), BlockNode::Heading { .. }),
                            is_container_kind(next_kind),
                            is_heading_kind(next_kind),
                        )
                    } else {
                        px(0.)
                    }
                };
                let element = if extra_gap > px(0.) {
                    div().w_full().pb(extra_gap).child(element).into_any_element()
                } else {
                    element
                };
                children.push(
                    Measured {
                        id: unit.id,
                        index: unit_ix,
                        state: cull.clone(),
                        child: Some(element),
                    }
                    .into_any_element(),
                );
            }
            let total = index.prefix(n);
            if total > cursor {
                children.push(div().h(total - cursor).into_any_element());
            }
            cull_state.rendered = rendered;
        }

        let content_bounds = Rc::new(Cell::new(Bounds::default()));
        let measured_content = content_bounds.clone();
        let mut root_style = Style::default();
        root_style.refine(&self.style);
        let s = &self.state;
        let drag_preview = active_drag.as_ref().map(|drag| {
            let colors = &theme.tokens.colors;
            let preview_nodes: Vec<BlockNode> = s.update(cx, |state, _| {
                if drag.blocks.len() == 1
                    && matches!(
                        state.model.doc.kind(drag.blocks[0]),
                        Some(BlockKindData::ListItem { .. })
                    )
                {
                    find_list_item_preview_node(state, s, drag.blocks[0])
                        .into_iter()
                        .collect()
                } else {
                    let mut out = Vec::new();
                    for &bid in drag.blocks.iter().take(DRAG_CARD_MAX_BLOCKS) {
                        if let Some(block) = state.project_block(bid) {
                            for node in &block.nodes {
                                out.push(with_live_surfaces(node, bid, state, s, None).into_owned());
                            }
                        }
                    }
                    out
                }
            });
            let hidden_count = drag.blocks.len().saturating_sub(DRAG_CARD_MAX_BLOCKS);
            let lift_clamped = drag_lift.clamp(0., 1.);
            let preview_scale = 1.0 - (1.0 - folio_ui::VERTICAL_LIFT_SCALE) * lift_clamped;
            let card_content_w = drag.width.clamp(px(180.), px(820.)) * preview_scale;
            let pad_x = px(10. * preview_scale);
            let pad_y = px(8. * preview_scale);
            let follow_pointer = block_drag_pointer.unwrap_or(drag.current);
            let card_pos = block_drag_card_origin(follow_pointer, drag.grab_offset, drag_lift)
                - point(pad_x, pad_y);
            let mut body = div().flex().flex_col().w(card_content_w);
            let preview_len = preview_nodes.len();
            for (ix, pnode) in preview_nodes.iter().enumerate() {
                let is_last = ix + 1 == preview_len;
                let flow = FlowPosition::at(
                    &preview_nodes.iter().collect::<Vec<_>>(),
                    ix,
                    false,
                );
                let rendered = match pnode {
                    BlockNode::CodeBlock(_) => super::code_ui::container(&render_cx)
                        .child(pnode.render(ix, flow.last(is_last), &node_cx, window, cx))
                        .into_any_element(),
                    _ => pnode.render(ix, flow.last(is_last), &node_cx, window, cx),
                };
                body = body.child(rendered);
            }
            let shadows = vec![
                gpui::BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.10 * lift_clamped),
                    offset: point(px(0.), px(8. * lift_clamped)),
                    blur_radius: px(24. * lift_clamped),
                    spread_radius: px(-2.),
                    inset: false,
                },
                gpui::BoxShadow {
                    color: gpui::hsla(0., 0., 0., 0.06 * lift_clamped),
                    offset: point(px(0.), px(2. * lift_clamped)),
                    blur_radius: px(6. * lift_clamped),
                    spread_radius: px(0.),
                    inset: false,
                },
            ];
            deferred(WindowPositioned {
                origin: card_pos,
                child: div()
                    .relative()
                    .w(card_content_w + pad_x * 2.)
                    .max_h(px(DRAG_CARD_MAX_HEIGHT * preview_scale))
                    .overflow_hidden()
                    .px(pad_x)
                    .py(pad_y)
                    .rounded(px(8.))
                    .bg(colors.surface.opacity(0.68))
                    .border_1()
                    .border_color(colors.border.opacity(0.45 * lift_clamped))
                    .shadow(shadows)
                    .text_color(colors.surface_foreground)
                    .text_size(typography.font_size.to_pixels(window.rem_size()) * preview_scale)
                    .child(body)
                    .when(hidden_count > 0, |this| {
                        this.child(
                            div()
                                .absolute()
                                .right_2()
                                .bottom_2()
                                .px_2()
                                .py_0p5()
                                .rounded(px(4.))
                                .bg(colors.surface.opacity(0.95))
                                .border_1()
                                .border_color(colors.border.opacity(0.75))
                                .text_color(colors.muted_foreground)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .child(format!("+{hidden_count} 块")),
                        )
                    })
                    .into_any_element(),
            })
            .with_priority(2)
        });
        let table_drag_preview = {
            let reduce = cx.reduce_motion();
            let (card, animating, clear_settle) = {
                let st = s.read(cx);
                if let Some(active_card) = st.table_line_drag_card(reduce) {
                    let (_, anim) = st.table_line_drag_lift(reduce);
                    (Some(active_card), anim, false)
                } else if let Some(settle) = st.table_line_settle_card(reduce) {
                    match settle {
                        Some((settle_card, _, _)) => (Some(settle_card), true, false),
                        None => (None, false, true),
                    }
                } else {
                    (None, false, false)
                }
            };
            if animating {
                window.request_animation_frame();
            }
            if clear_settle {
                let entity = self.state.clone();
                window.defer(cx, move |_, cx| {
                    entity.update(cx, |st, _| st.table_line_drop_settle = None);
                });
            }
            card.map(|card| {
                let colors = &theme.tokens.colors;
                let lift = card.lift.clamp(0., 1.);
                let shadows = vec![
                    gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.10 * lift),
                        offset: point(px(0.), px(8. * lift)),
                        blur_radius: px(22. * lift),
                        spread_radius: px(-2.),
                        inset: false,
                    },
                    gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.06 * lift),
                        offset: point(px(0.), px(2. * lift)),
                        blur_radius: px(6. * lift),
                        spread_radius: px(0.),
                        inset: false,
                    },
                ];
                let font_scale = if card.is_row {
                    1.0 - (1.0 - folio_ui::VERTICAL_LIFT_SCALE) * lift
                } else {
                    0.94
                };
                let font_px = typography.font_size.to_pixels(window.rem_size()) * font_scale;
                let table_block = s.update(cx, |state, _| state.project_block(card.table));
                let html = table_block.as_ref().and_then(|b| b.nodes.iter().find_map(|n| match n {
                    BlockNode::Custom { node, .. } => node.data::<super::html_table::HtmlTable>(),
                    _ => None,
                }));
                let table_node = table_block.as_ref().and_then(|b| {
                    b.nodes.iter().find_map(|n| match n {
                        BlockNode::Table(tbl) => Some(tbl),
                        _ => None,
                    })
                });
                let render_cell = |ix: usize, r_ix: usize, c_ix: usize, window: &mut Window, cx: &mut App| -> AnyElement {
                    if let Some(tbl) = table_node
                        && let Some(cell) = tbl.rows().nth(r_ix).and_then(|mut row| row.nth(c_ix))
                    {
                        let pnode = BlockNode::Paragraph(cell.clone());
                        pnode.render(
                            ix,
                            FlowPosition::at(&[&pnode], 0, true),
                            &node_cx,
                            window,
                            cx,
                        )
                    } else if let Some(cell) = html.and_then(|table| table.cells.iter().find(|cell| {
                        cell.rows.start as usize == r_ix + 1 && cell.columns.start as usize == c_ix + 1
                    })) {
                        let nodes: Vec<_> = cell.blocks.iter().collect();
                        div().children(nodes.iter().enumerate().map(|(i, node)| {
                            node.render(i, FlowPosition::at(&nodes, i, i + 1 == nodes.len()), &node_cx, window, cx)
                        })).into_any_element()
                    } else {
                        div().into_any_element()
                    }
                };
                let inner = if card.is_row {
                    let mut row = div().flex().flex_row().items_center().size_full();
                    for (ix, (cw, r_ix, c_ix)) in card.cells.into_iter().enumerate() {
                        let cell_el = render_cell(ix, r_ix, c_ix, window, cx);
                        row = row.child(
                            div()
                                .w(cw)
                                .h_full()
                                .px_2()
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .when(ix > 0, |d| d.border_l_1().border_color(colors.divider.opacity(0.45)))
                                .when(card.is_header, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .child(div().min_w_0().w_full().child(cell_el)),
                        );
                    }
                    row
                } else {
                    let mut col = div().flex().flex_col().size_full();
                    for (ix, (ch, r_ix, c_ix)) in card.cells.into_iter().enumerate() {
                        let cell_el = render_cell(ix, r_ix, c_ix, window, cx);
                        col = col.child(
                            div()
                                .w_full()
                                .h(ch)
                                .px_2()
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .when(ix == 0, |d| {
                                    d.bg(colors.surface_foreground.opacity(0.04))
                                        .font_weight(FontWeight::SEMIBOLD)
                                })
                                .when(ix > 0, |d| d.border_t_1().border_color(colors.divider.opacity(0.45)))
                                .child(div().min_w_0().w_full().child(cell_el)),
                        );
                    }
                    col
                };
                deferred(
                    anchored()
                        .position(card.origin)
                        .position_mode(gpui::AnchoredPositionMode::Window)
                        .snap_to_window_with_margin(px(8.))
                        .child(
                            div()
                                .w(card.size.width)
                                .h(card.size.height)
                                .overflow_hidden()
                                .rounded(px(6.))
                                .bg(colors.surface.opacity(0.72))
                                .border_1()
                                .border_color(colors.border.opacity(0.58 * lift))
                                .shadow(shadows)
                                .text_color(colors.surface_foreground)
                                .text_size(font_px)
                                .child(inner),
                        ),
                )
                .with_priority(2)
            })
        };
        let external_text_gap = if cx.has_active_drag() {
            match s.read(cx).external_text_drop_target {
                Some(super::state::ExternalTextDropTarget::BlockGap(gap)) => Some(gap),
                _ => None,
            }
        } else {
            None
        };
        let external_drag = cx.has_active_drag() && s.read(cx).external_block_drag_over;
        let drop_indicator_overlay = {
            let state = self.state.clone();
            let show_overlay = active_drag.is_some()
                || external_drag
                || external_text_gap.is_some()
                || self.state.read(cx).block_drop_settle.is_some();
            show_overlay.then(|| {
                deferred(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, cx| {
                            let state = state.read(cx);
                            let line = if let Some(gap) = external_text_gap {
                                state.block_insertion_line(gap)
                            } else if external_drag {
                                state
                                    .block_insertion_gap_at(window.mouse_position())
                                    .and_then(|gap| state.block_insertion_line(gap))
                            } else {
                                state.drop_indicator()
                            };
                            let (sampled, animating) = state
                                .block_drop_indicator
                                .borrow_mut()
                                .sample(line, std::time::Instant::now(), cx.reduce_motion());
                            if animating {
                                window.request_animation_frame();
                            }
                            let preview_zone = if external_text_gap.is_none() && !external_drag {
                                state.drop_preview_zone()
                            } else {
                                None
                            };
                            if sampled.is_none() && preview_zone.is_none() {
                                return;
                            }
                            let theme = gpui_kit::base::Theme::global(cx);
                            let colors = &theme.tokens.colors;
                            let viewport = state
                                .scroll_handle
                                .as_ref()
                                .map(|handle| handle.bounds())
                                .filter(|bounds| !bounds.is_empty())
                                .map(|bounds| {
                                    Bounds::from_corners(
                                        point(bounds.left() - px(12.), bounds.top()),
                                        point(bounds.right() + px(12.), bounds.bottom()),
                                    )
                                });
                            window.with_content_mask(
                                viewport.map(|bounds| ContentMask { bounds }),
                                |window| {
                                    if let Some((zone, alpha, is_new_column)) = preview_zone {
                                        if is_new_column {
                                            window.paint_quad(gpui::quad(
                                                zone,
                                                px(6.),
                                                colors.primary.opacity(alpha),
                                                px(1.),
                                                colors.primary.opacity(0.38),
                                                gpui::BorderStyle::Dashed,
                                            ));
                                        } else {
                                            window.paint_quad(
                                                fill(zone, colors.primary.opacity(alpha))
                                                    .corner_radii(px(6.)),
                                            );
                                        }
                                    }
                                    if let Some(sampled) = sampled {
                                        folio_ui::paint_drop_indicator(
                                            sampled,
                                            colors.primary,
                                            window,
                                        );
                                    }
                                },
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .with_priority(3)
            })
        };
        let table_drop_indicator_overlay = {
            let show_table_overlay = self
                .state
                .read(cx)
                .table_line_drag
                .as_ref()
                .is_some_and(|d| d.active)
                || self.state.read(cx).table_line_drop_settle.is_some();
            show_table_overlay.then(|| {
                let state = self.state.clone();
                deferred(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, cx| {
                            let state = state.read(cx);
                            let target = state
                                .table_line_drag_visuals()
                                .and_then(|(_, line)| line);
                            let (sampled, animating) = state
                                .table_drop_indicator
                                .borrow_mut()
                                .sample(target, std::time::Instant::now(), cx.reduce_motion());
                            if animating {
                                window.request_animation_frame();
                            }
                            let Some(sampled) = sampled else {
                                return;
                            };
                            let theme = gpui_kit::base::Theme::global(cx);
                            folio_ui::paint_drop_indicator(
                                sampled,
                                theme.tokens.colors.primary,
                                window,
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .with_priority(3)
            })
        };
        let image_caption_chip = s.read(cx).active_image_for_caption_button().map(|(pos, bounds, has_caption)| {
            let editor = self.state.clone();
            let label = if has_caption { "编辑标题" } else { "标题" };
            deferred(
                anchored()
                    .position(point(bounds.left(), bounds.top() + px(8.)))
                    .position_mode(gpui::AnchoredPositionMode::Window)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .w(bounds.size.width.max(px(64.)))
                            .pr(px(8.))
                            .flex()
                            .justify_end()
                            .child(
                                div()
                                    .id(("image-caption-btn", pos.block.as_u64() as usize))
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(6.))
                                    .bg(gpui::rgba(0x18181bc8))
                                    .hover(|s| s.bg(gpui::rgba(0x18181be8)))
                                    .text_color(gpui::rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .cursor_pointer()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        editor.update(cx, |state, cx| {
                                            state.start_image_caption_edit(pos, window, cx);
                                        });
                                        cx.stop_propagation();
                                    })
                                    .child(label),
                            ),
                    ),
            )
            .with_priority(2)
        });
        let image_resize_chip = s.read(cx).active_image_resize_label().map(|(bounds, label)| {
            deferred(
                anchored()
                    .position(point(bounds.left(), bounds.top() + px(10.)))
                    .position_mode(gpui::AnchoredPositionMode::Window)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .w(bounds.size.width.max(px(64.)))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(gpui::rgba(0x18181bb8))
                                    .text_color(gpui::rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label),
                            ),
                    ),
            )
            .with_priority(2)
        });
        let column_resize_chip = s.read(cx).active_column_resize_label().map(|(anchor, label)| {
            deferred(
                anchored()
                    .position(point(anchor.x - px(52.), anchor.y + px(8.)))
                    .position_mode(gpui::AnchoredPositionMode::Window)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .w(px(104.))
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(gpui::rgba(0x18181bb8))
                                    .text_color(gpui::rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label),
                            ),
                    ),
            )
            .with_priority(3)
        });
        let marquee_active = self.state.read(cx).is_marquee_active();
        let column_resizing = self.state.read(cx).is_column_resizing();
        let editor_entity_id = self.state.entity_id();
        div()
            .id("block-editor")
            .relative()
            // D8: one multi-line text input over the document; the value is
            // built only while accessibility is active (cached per revision).
            .role(Role::MultilineTextInput)
            .when(window.is_a11y_active() || cfg!(test), |this| {
                this.aria_value(self.state.read(cx).accessible_value())
            })
            .key_context(self.state.read(cx).key_context())
            .track_focus(&focus)
            .cursor(if column_resizing {
                CursorStyle::ResizeLeftRight
            } else if !dragged_blocks.is_empty()
                || self.state.read(cx).table_line_drag.as_ref().is_some_and(|d| d.active)
            {
                folio_ui::REORDER_DRAG_CURSOR
            } else if marquee_active {
                CursorStyle::Arrow
            } else if self.state.read(cx).grip_hover {
                folio_ui::REORDER_HOVER_CURSOR
            } else if self.state.read(cx).pointer_hand {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .w_full()
            .on_action(window.listener_for(s, BlockEditorState::on_backspace))
            .on_action(window.listener_for(s, BlockEditorState::on_delete))
            .on_action(window.listener_for(s, BlockEditorState::on_delete_word_left))
            .on_action(window.listener_for(s, BlockEditorState::on_delete_word_right))
            .on_action(window.listener_for(s, BlockEditorState::on_delete_to_line_start))
            .on_action(window.listener_for(s, BlockEditorState::on_delete_to_line_end))
            .on_action(window.listener_for(s, BlockEditorState::on_move_paragraph_start))
            .on_action(window.listener_for(s, BlockEditorState::on_move_paragraph_end))
            .on_action(window.listener_for(s, BlockEditorState::on_select_paragraph_start))
            .on_action(window.listener_for(s, BlockEditorState::on_select_paragraph_end))
            .on_action(window.listener_for(s, BlockEditorState::on_enter))
            .on_action(window.listener_for(s, BlockEditorState::on_structural_enter))
            .on_action(window.listener_for(s, BlockEditorState::on_soft_break))
            .on_action(window.listener_for(s, BlockEditorState::on_exit_block))
            .on_action(window.listener_for(s, BlockEditorState::on_exit_code_block_source))
            .on_action(window.listener_for(s, BlockEditorState::on_move_left))
            .on_action(window.listener_for(s, BlockEditorState::on_move_right))
            .on_action(window.listener_for(s, BlockEditorState::on_move_up))
            .on_action(window.listener_for(s, BlockEditorState::on_move_down))
            .on_action(window.listener_for(s, BlockEditorState::on_move_home))
            .on_action(window.listener_for(s, BlockEditorState::on_move_end))
            .on_action(window.listener_for(s, BlockEditorState::on_select_left))
            .on_action(window.listener_for(s, BlockEditorState::on_move_word_left))
            .on_action(window.listener_for(s, BlockEditorState::on_move_word_right))
            .on_action(window.listener_for(s, BlockEditorState::on_select_word_left))
            .on_action(window.listener_for(s, BlockEditorState::on_select_word_right))
            .on_action(window.listener_for(s, BlockEditorState::on_select_right))
            .on_action(window.listener_for(s, BlockEditorState::on_select_up))
            .on_action(window.listener_for(s, BlockEditorState::on_select_down))
            .on_action(window.listener_for(s, BlockEditorState::on_select_home))
            .on_action(window.listener_for(s, BlockEditorState::on_select_end))
            .on_action(window.listener_for(s, BlockEditorState::on_move_doc_start))
            .on_action(window.listener_for(s, BlockEditorState::on_move_doc_end))
            .on_action(window.listener_for(s, BlockEditorState::on_select_doc_start))
            .on_action(window.listener_for(s, BlockEditorState::on_select_doc_end))
            .on_action(window.listener_for(s, BlockEditorState::on_select_all))
            .on_action(window.listener_for(s, BlockEditorState::on_expand_selection))
            .on_action(window.listener_for(s, BlockEditorState::on_shrink_selection))
            .on_action(window.listener_for(s, BlockEditorState::on_undo))
            .on_action(window.listener_for(s, BlockEditorState::on_redo))
            .on_action(window.listener_for(s, BlockEditorState::on_normal_text))
            .on_action(window.listener_for(s, BlockEditorState::on_table_insert_column_left))
            .on_action(window.listener_for(s, BlockEditorState::on_table_insert_column_right))
            .on_action(window.listener_for(s, BlockEditorState::on_table_insert_row_above))
            .on_action(window.listener_for(s, BlockEditorState::on_table_insert_row_below))
            .on_action(window.listener_for(s, BlockEditorState::on_table_delete_line))
            .on_action(window.listener_for(s, BlockEditorState::on_close_table_menu))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_bold))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_toolbar))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_italic))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_underline))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_strikethrough))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_highlight))
            .on_action(window.listener_for(s, BlockEditorState::on_edit_link))
            .on_action(window.listener_for(s, BlockEditorState::on_edit_image_caption))
            .on_action(window.listener_for(s, BlockEditorState::on_toggle_code))
            .on_action(window.listener_for(s, BlockEditorState::on_indent))
            .on_action(window.listener_for(s, BlockEditorState::on_outdent))
            .on_action(window.listener_for(s, BlockEditorState::on_copy))
            .on_action(window.listener_for(s, BlockEditorState::on_cut))
            .on_action(window.listener_for(s, BlockEditorState::on_paste))
            .on_action(window.listener_for(s, BlockEditorState::on_native_paste))
            .on_action(window.listener_for(s, BlockEditorState::on_paste_plain))
            .children(super::table_ui::render_menu(&self.state, cx))
            .children(super::table_ui::render_overlays(&self.state, window, cx))
            .children(drag_preview)
            .children(drop_indicator_overlay)
            .children(table_drag_preview)
            .children(table_drop_indicator_overlay)
            .children(image_caption_chip)
            .children(image_resize_chip)
            .children(column_resize_chip)
            .child(EditorRoot {
                state: self.state.clone(),
                child: Some(
                    div()
                        .w_full()
                        .refine_style(&self.style)
                        .child(ContentTracked {
                            state: cull.clone(),
                            bounds_out: measured_content,
                            child: Some(div().relative().w_full().children(children).into_any_element()),
                        })
                        .into_any_element(),
                ),
                content_bounds,
                atom_bounds,
                fold_bounds,
                fold_body_bounds,
                table_viewports,
                columns_bounds,
                column_bounds,
                html_tables,
                code_preview_bounds,
                surface_highlights,
                padding: root_style.padding,
                caret_bottom_margin: self.caret_bottom_margin,
                typography,
                caret_was_visible,
                backgrounds: Some(backgrounds),
                style,
                sticky: sticky.clone(),
            })
            .when_some(sticky, |root, sticky| {
                root.child(
                    FolioScrollbar::sticky_horizontal(&sticky)
                        .id(("editor-sticky-hscroll", editor_entity_id))
                        .when_some(scrollbar_theme, |bar, theme| bar.theme(theme)),
                )
            })
    }
}
