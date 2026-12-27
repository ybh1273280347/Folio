//! EditorRoot custom GPUI Element: caret reveal, prepaint geometry collection, and caret/selection painting.

use super::*;

pub(super) type LeafBackgrounds = HashMap<u64, Vec<(Range<usize>, Hsla)>>;

pub(super) struct EditorRoot {
    pub(super) state: Entity<BlockEditorState>,
    pub(super) child: Option<AnyElement>,
    pub(super) backgrounds: Option<LeafBackgrounds>,
    pub(super) sticky: Option<StickyViewport>,
    pub(super) atom_bounds: AtomBounds,
    pub(super) fold_bounds: AtomBounds,
    pub(super) fold_body_bounds: AtomBounds,
    pub(super) table_viewports: AtomBounds,
    pub(super) columns_bounds: AtomBounds,
    pub(super) column_bounds: AtomBounds,
    pub(super) html_tables: super::html_table::Layouts,
    pub(super) code_preview_bounds: BoundsMap,
    pub(super) surface_highlights: SurfaceHighlights,
    pub(super) style: BlockEditorStyle,
    pub(super) content_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) padding: Edges<DefiniteLength>,
    pub(super) caret_bottom_margin: Pixels,
    pub(super) typography: TextStyle,
    pub(super) caret_was_visible: bool,
}

pub(crate) struct Prepaint {
    hitbox: Hitbox,
    grip_hitbox: Hitbox,
    image_handles: Vec<Hitbox>,
    table_add_handles: Vec<Hitbox>,
}

impl EditorRoot {
    /// Scroll the caret into view in the owner's scroll container, or advance
    /// any active smooth scroll glide (wheel notch / lens-focus jump).
    fn reveal_caret(&self, bounds: Bounds<Pixels>, window: &Window, cx: &App) -> (Pixels, bool) {
        let state = self.state.read(cx);
        let Some(handle) = state.scroll_handle.clone() else {
            state.reveal.set(false);
            state.navigation_jump.set(None);
            state.scroll_glide.borrow_mut().cancel();
            return (px(0.), false);
        };
        let animate = !cx.reduce_motion();
        let now = std::time::Instant::now();
        let offset = handle.offset();
        let current_y = f32::from(offset.y);
        let max_y = f32::from(handle.max_offset().y).max(0.0);

        let already_stepped = state.glide_stepped_this_frame.replace(false);
        let mut started_reveal = false;

        if state.scroll_glide.borrow_mut().sync_external(current_y, -max_y, 0.) {
            state.reveal.set(false);
            state.navigation_jump.set(None);
        }

        if state.reveal.get() {
            if let Some(pos) = state.model.caret() {
                if let Some(caret) = state
                    .frame
                    .borrow()
                    .caret_bounds(pos, self.style.caret_width())
                {
                    // The scroll owner stays at the region edge; text and the revealed
                    // caret stay inside the root's presentation inset at either scroll end.
                    let padding = self
                        .padding
                        .to_pixels(bounds.size.map(Into::into), window.rem_size());
                    let mut view = handle.bounds();
                    view.origin.y += padding.top;
                    view.size.height =
                        (view.size.height - padding.top - padding.bottom).max(Pixels::ZERO);
                    // Keep the entire caret visible even in a shallow split. Explicit jumps
                    // still position the target relative to the full visible viewport.
                    let caret_bottom_limit = view.bottom()
                        - self
                            .caret_bottom_margin
                            .min((view.size.height - caret.size.height).max(Pixels::ZERO));
                    let is_jump = state.navigation_jump.get() == Some(pos.block);
                    let correction = if is_jump {
                        view.top() + view.size.height * 0.25 - caret.top()
                    } else if caret.top() < view.top() {
                        view.top() - caret.top()
                    } else if caret.bottom() > caret_bottom_limit {
                        caret_bottom_limit - caret.bottom()
                    } else {
                        px(0.)
                    };
                    let target_y = (current_y + f32::from(correction)).clamp(-max_y, 0.0);
                    if (target_y - current_y).abs() <= 0.5 {
                        state.reveal.set(false);
                        state.navigation_jump.set(None);
                    } else if animate {
                        let already_gliding = state.scroll_glide.borrow().is_moving();
                        let duration = if is_jump {
                            crate::support::ViewportGlide::JUMP_DURATION
                        } else {
                            crate::support::ViewportGlide::FOLLOW_DURATION
                        };
                        if !is_jump || !already_gliding {
                            state
                                .scroll_glide
                                .borrow_mut()
                                .to(current_y, target_y, now, duration);
                            started_reveal = true;
                        } else if (state.scroll_glide.borrow().target() - target_y).abs() > 2.0 {
                            state
                                .scroll_glide
                                .borrow_mut()
                                .retarget_target_only(target_y);
                        }
                        if !is_jump {
                            state.reveal.set(false);
                        }
                    } else {
                        state.scroll_glide.borrow_mut().cancel();
                        handle.set_offset(point(offset.x, px(target_y)));
                        return (px(target_y - current_y), true);
                    }
                }
            } else {
                state.reveal.set(false);
                state.navigation_jump.set(None);
            }
        }

        if already_stepped && !started_reveal {
            let moving = state.scroll_glide.borrow().is_moving();
            if !moving && state.navigation_jump.get().is_some() {
                state.reveal.set(false);
                state.navigation_jump.set(None);
            }
            return (px(0.), moving);
        }

        let (next_y, moving) = state
            .scroll_glide
            .borrow_mut()
            .step(current_y, -max_y, 0.0, now, animate);
        if !moving && state.navigation_jump.get().is_some() {
            state.reveal.set(false);
            state.navigation_jump.set(None);
        }
        let delta = px(next_y - current_y);
        if delta.abs() > px(0.05) {
            handle.set_offset(point(offset.x, px(next_y)));
        }
        (delta, moving)
    }
}

impl Element for EditorRoot {
    type RequestLayoutState = AnyElement;
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let mut child = self
            .child
            .take()
            .unwrap_or_else(|| div().into_any_element());
        let layout_id = child.request_layout(window, cx);
        (layout_id, child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        mut bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        if let Some(backgrounds) = self.backgrounds.take() {
            let (doc_revision, cull) = {
                let state = self.state.read(cx);
                (state.model.revision(), state.cull.clone())
            };
            let pre_width = cull
                .borrow()
                .content_layout_id
                .map(|id| window.layout_bounds(id).size.width)
                .filter(|&w| w > px(0.))
                .unwrap_or(bounds.size.width);
            let geometry_changed = cull.borrow_mut().set_geometry(
                pre_width,
                window.rem_size(),
                &self.typography,
            );
            // Zero-frame-flash scroll anchoring: when an unmeasured block or
            // async content (math/Mermaid/image) above the current viewport
            // anchor changes height in Taffy layout, compensate the scroll
            // offset AND element offset BEFORE prepainting children so the
            // visible line stays pinned on this exact frame.
            let anchor_shift = if !geometry_changed {
                let state = self.state.read(cx);
                if state.navigation_jump.get().is_none()
                    && !state.reveal.get()
                    && !state.fold_scroll_anchor_active.get()
                    && let Some(handle) = state.scroll_handle.as_ref()
                {
                    let offset = handle.offset();
                    if offset.y < px(-0.5) {
                        let delta_above = cull.borrow().compute_anchor_delta(window, doc_revision);
                        if delta_above.abs() > px(0.5) {
                            let max_y = handle.max_offset().y.max(px(0.));
                            let target_y = (offset.y - delta_above).clamp(-max_y, px(0.));
                            let shift = target_y - offset.y;
                            if shift.abs() > px(0.5) {
                                handle.set_offset(point(offset.x, target_y));
                                state.scroll_glide.borrow_mut().shift(f32::from(shift));
                                shift
                            } else {
                                px(0.)
                            }
                        } else {
                            px(0.)
                        }
                    } else {
                        px(0.)
                    }
                } else {
                    px(0.)
                }
            } else {
                px(0.)
            };
            bounds.origin.y += anchor_shift;
            // Insert the editor hitboxes before prepainting children so child controls
            // that block mouse events sit in front of the editor surface.
            let grip_bounds = Bounds::from_corners(
                point(bounds.left() - px(32.), bounds.top() - px(30.)),
                point(bounds.right() + px(32.), bounds.bottom() + px(32.)),
            );
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            let grip_hitbox = window.insert_hitbox(grip_bounds, HitboxBehavior::Normal);
            if let Some(sticky) = self.sticky.as_ref() {
                sticky.begin_frame();
            }
            let (_, mut geometries) = collect_leaf_geometry(backgrounds, || {
                window.with_element_offset(point(px(0.), anchor_shift), |window| {
                    child.prepaint(window, cx)
                })
            });
            if let Some(sticky) = self.sticky.as_ref() {
                {
                    let editor_state = self.state.read(cx);
                    let mouse = window.mouse_position();
                    for area in editor_state.table_add_areas_at(mouse) {
                        sticky.exclude(area.bounds.dilate(px(super::table_ui::TABLE_ADD_HIT_DILATE)));
                    }
                    for (_, _, grip) in editor_state.table_grips_at(mouse) {
                        sticky.exclude(grip.dilate(px(4.)));
                    }
                    if let Some((_, bounds, both, _)) = editor_state.active_image_for_grips() {
                        for (_, grip) in BlockEditorState::image_resize_grips(bounds, both) {
                            sticky.exclude(grip.dilate(px(6.)));
                        }
                    }
                }
                let table_viewports = self.table_viewports.clone();
                let html_tables = self.html_tables.clone();
                sticky.finish_frame(|id| {
                    let raw = id.0;
                    if let Some(bounds) = table_viewports
                        .lock()
                        .expect("table viewports")
                        .iter()
                        .find(|(bid, _)| bid.as_u64() == raw)
                        .map(|(_, bounds)| *bounds)
                    {
                        return Some(bounds);
                    }
                    html_tables
                        .lock()
                        .expect("HTML table geometry")
                        .iter()
                        .find(|(bid, _)| bid.as_u64() == raw)
                        .map(|(_, geometry)| geometry.viewport)
                });
            }
            {
                let moving_bodies = self.fold_body_bounds.lock().expect("moving fold bounds");
                if !moving_bodies.is_empty() {
                    let doc = &self.state.read(cx).model.doc;
                    let in_moving_body = |mut child| {
                        if moving_bodies.contains_key(&child)
                            && matches!(doc.kind(child), Some(BlockKindData::CodeBlock { .. }))
                        {
                            return true;
                        }
                        while let Some(parent) = doc.parent(child) {
                            if moving_bodies.contains_key(&parent) && doc.children(parent)[0] != child {
                                return true;
                            }
                            child = parent;
                        }
                        false
                    };
                    // Editor geometry bypasses GPUI hitboxes. A moving body is paint-only
                    // until it settles, including nested controls and out-of-clip leaves.
                    geometries.retain(|key, _| {
                        BlockId::from_raw(*key).is_some_and(|id| !in_moving_body(id))
                    });
                    self.atom_bounds.lock().expect("atom bounds").retain(|id, _| !in_moving_body(*id));
                    self.fold_bounds.lock().expect("fold bounds").retain(|id, _| !in_moving_body(*id));
                    self.code_preview_bounds.lock().expect("code preview bounds").retain(|id, _| !in_moving_body(*id));
                    self.table_viewports.lock().expect("table viewports").retain(|id, _| !in_moving_body(*id));
                    self.html_tables.lock().expect("HTML table geometry").retain(|id, _| !in_moving_body(*id));
                }
            }
            // Swap in the complete frame; handlers read it until the next one.
            let mut frame = super::frame::into_frame(
                geometries,
                &self.atom_bounds.lock().expect("atom bounds"),
                &self.code_preview_bounds.lock().expect("code preview bounds"),
                &self.state.read(cx).model.doc,
            );
            // The measured content spans the editor column, even when the selected image is narrow.
            let content = self.content_bounds.get();
            frame.content = Some(content);
            {
                if !frame.tables.is_empty() {
                    let state = self.state.read(cx);
                    let doc = &state.model.doc;
                    let moving_bodies = self.fold_body_bounds.lock().expect("moving fold bounds");
                    let shapes: Vec<super::frame::TableShape> = frame
                        .tables
                        .iter()
                        .map(|(table, _)| super::frame::TableShape {
                            table: *table,
                            // Hidden rows have no hitboxes and must not suppress the header grid.
                            grid: {
                                let mut grid = super::table::grid(doc, *table);
                                if !state.is_fold_open(*table) || moving_bodies.contains_key(table) {
                                    grid.truncate(1);
                                }
                                grid
                            },
                            aligns: match doc.kind(*table) {
                                Some(super::kind::BlockKindData::Table { aligns }) => aligns.clone(),
                                _ => Vec::new(),
                            },
                        })
                        .collect();
                    // gpui-kit's cell padding is `px_3`: 0.75rem.
                    let pad = window.rem_size() * 0.75;
                    let right = frame.content.map(|c| c.right());
                    let viewports = self.table_viewports.lock().expect("table viewports");
                    frame.layout_tables(&shapes, pad, right, &viewports);
                }
                let html_tables = self.html_tables.lock().expect("HTML table geometry");
                if !html_tables.is_empty() {
                    frame.layout_html_tables(&html_tables);
                }
                let cols_bounds = self.columns_bounds.lock().expect("columns bounds");
                let col_bounds = self.column_bounds.lock().expect("column bounds");
                if !cols_bounds.is_empty() || !col_bounds.is_empty() {
                    let state = self.state.read(cx);
                    frame.layout_columns(&state.model.doc, &cols_bounds, &col_bounds);
                }
            }
            let state = self.state.read(cx);
            *state.frame.borrow_mut() = frame;
            let mut mask = window.content_mask().bounds;
            // Retain a visible caret or an existing reveal request, but do not
            // interrupt manual scrolling. Wait for fresh spacer positions.
            let (scroll_delta, scroll_moving) = if geometry_changed {
                self.state.read(cx).scroll_glide.borrow_mut().cancel();
                if self.caret_was_visible {
                    self.state.read(cx).reveal.set(true);
                }
                (px(0.), false)
            } else {
                self.reveal_caret(bounds, window, cx)
            };
            // Translate the viewport into this frame's coordinates. The
            // measured blocks still use the pre-scroll content origin.
            mask.origin.y -= scroll_delta;
            let current_scroll_y = self
                .state
                .read(cx)
                .scroll_handle
                .as_ref()
                .map(|h| h.offset().y);
            let viewport_uncovered = cull.borrow_mut().finish_frame(
                content,
                mask,
                geometry_changed,
                current_scroll_y,
                doc_revision,
            );
            if geometry_changed || viewport_uncovered || scroll_delta != px(0.) || scroll_moving {
                // ScrollHandle changes made during prepaint take effect in the next layout.
                let state = self.state.clone();
                window.on_next_frame(move |_, cx| state.update(cx, |_, cx| cx.notify()));
            }
            let mouse = window.mouse_position();
            let (image_handles, table_add_handles) = {
                let state = self.state.read(cx);
                let image_handles: Vec<Hitbox> = state
                    .active_image_for_grips()
                    .map(|(_, bounds, both, _)| {
                        BlockEditorState::image_resize_grips(bounds, both)
                            .into_iter()
                            .map(|(_, grip)| {
                                window.insert_hitbox(grip.dilate(px(6.)), HitboxBehavior::Normal)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let table_add_handles: Vec<Hitbox> = state
                    .table_add_areas_at(mouse)
                    .into_iter()
                    .map(|area| {
                        window.insert_hitbox(
                            area.bounds.dilate(px(super::table_ui::TABLE_ADD_HIT_DILATE)),
                            HitboxBehavior::Normal,
                        )
                    })
                    .collect();
                (image_handles, table_add_handles)
            };
            return Prepaint {
                hitbox,
                grip_hitbox,
                image_handles,
                table_add_handles,
            };
        }
        // Fallback path when backgrounds were already taken.
        let grip_bounds = Bounds::from_corners(
            point(bounds.left() - px(32.), bounds.top() - px(30.)),
            point(bounds.right() + px(32.), bounds.bottom() + px(32.)),
        );
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let grip_hitbox = window.insert_hitbox(grip_bounds, HitboxBehavior::Normal);
        if let Some(sticky) = self.sticky.as_ref() {
            sticky.begin_frame();
        }
        child.prepaint(window, cx);
        if let Some(sticky) = self.sticky.as_ref() {
            {
                let editor_state = self.state.read(cx);
                let mouse = window.mouse_position();
                for area in editor_state.table_add_areas_at(mouse) {
                    sticky.exclude(area.bounds.dilate(px(super::table_ui::TABLE_ADD_HIT_DILATE)));
                }
                for (_, _, grip) in editor_state.table_grips_at(mouse) {
                    sticky.exclude(grip.dilate(px(4.)));
                }
                if let Some((_, bounds, both, _)) = editor_state.active_image_for_grips() {
                    for (_, grip) in BlockEditorState::image_resize_grips(bounds, both) {
                        sticky.exclude(grip.dilate(px(6.)));
                    }
                }
            }
            let table_viewports = self.table_viewports.clone();
            let html_tables = self.html_tables.clone();
            sticky.finish_frame(|id| {
                let raw = id.0;
                if let Some(bounds) = table_viewports
                    .lock()
                    .expect("table viewports")
                    .iter()
                    .find(|(bid, _)| bid.as_u64() == raw)
                    .map(|(_, bounds)| *bounds)
                {
                    return Some(bounds);
                }
                html_tables
                    .lock()
                    .expect("HTML table geometry")
                    .iter()
                    .find(|(bid, _)| bid.as_u64() == raw)
                    .map(|(_, geometry)| geometry.viewport)
            });
        }
        let mouse = window.mouse_position();
        let (image_handles, table_add_handles) = {
            let state = self.state.read(cx);
            let image_handles: Vec<Hitbox> = state
                .active_image_for_grips()
                .map(|(_, bounds, both, _)| {
                    BlockEditorState::image_resize_grips(bounds, both)
                        .into_iter()
                        .map(|(_, grip)| {
                            window.insert_hitbox(grip.dilate(px(6.)), HitboxBehavior::Normal)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let table_add_handles: Vec<Hitbox> = state
                .table_add_areas_at(mouse)
                .into_iter()
                .map(|area| {
                    window.insert_hitbox(
                        area.bounds.dilate(px(super::table_ui::TABLE_ADD_HIT_DILATE)),
                        HitboxBehavior::Normal,
                    )
                })
                .collect();
            (image_handles, table_add_handles)
        };
        Prepaint {
            hitbox,
            grip_hitbox,
            image_handles,
            table_add_handles,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        child: &mut AnyElement,
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let state = self.state.read(cx);
        let dragging_block = state.is_block_dragging();
        let focus = state.focus_handle.clone();
        let selection_ranges = state.selection_ranges();
        let collapsed = selection_ranges.is_empty();
        let html_selection = if state.model.html_cells_selected() {
            let frame = state.frame.borrow();
            selection_ranges.iter().filter_map(|(id, _)| frame.cell_boxes.get(id).copied()).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let marked = state.marked_range();
        let caret = state.model.caret();
        let selected_atoms: Vec<_> = selection_ranges.into_iter()
            .filter(|(_, range)| !range.is_empty())
            .filter_map(|(id, _)| {
                let frame = state.frame.borrow();
                let leaf = frame.leaf(id)?;
                leaf.info.atomic.then(|| leaf.bounds())
            }).collect();
        let show_caret = state.show_caret(window, cx) && collapsed && !state.is_marquee_active();
        let marquee_rect = state.marquee_rect();
        let drag_needs_autoscroll = state.drag_needs_autoscroll();
        let frame = state.frame.clone();
        let menu_line = state.table_menu.as_ref().map(|m| (m.table, m.line));
        let grips = state.table_grips_at(window.mouse_position());
        // Node selection (a table, code block, or marquee-selected blocks): the blocks' laid-out area.
        let selected_area = state.model.selected_block_targets().and_then(|ids| {
            let doc = &state.model.doc;
            let frame = frame.borrow();
            let area = frame
                .leaves
                .iter()
                .filter(|leaf| {
                    if let Some(unit) =
                        super::command::actionable_block_for_leaf_in_doc(doc, leaf.info.block)
                        && ids.contains(&unit)
                    {
                        return true;
                    }
                    let path = doc.path(leaf.info.block);
                    ids.iter().any(|id| {
                        !matches!(doc.kind(*id), Some(BlockKindData::ListItem { .. }))
                            && (*id == leaf.info.block || path.contains(id))
                    })
                })
                .map(|leaf| leaf.bounds())
                .reduce(|a, b| a.union(&b))?;
            if ids.len() == 1
                && let Some(vp) = frame.table_viewports.get(&ids[0])
            {
                let left = area.left().max(vp.left());
                let right = area.right().min(vp.right()).max(left);
                return Some(Bounds::from_corners(
                    point(left, area.top()),
                    point(right, area.bottom()),
                ));
            }
            if let Some(content) = frame.content {
                return Some(Bounds::from_corners(
                    point(content.left().min(area.left()), area.top()),
                    point(content.right().max(area.right()), area.bottom()),
                ));
            }
            Some(area)
        });
        let (highlight_rects, surface_map) = state.highlight_rects_by_owner();
        *self
            .surface_highlights
            .lock()
            .expect("surface highlights") = surface_map;

        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.state.clone()),
            cx,
        );
        if focus.is_focused(window) {
            let state = self.state.clone();
            window.on_key_event(move |_: &gpui::KeyUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    state.update(cx, |state, cx| state.pause_blink(cx));
                }
            });
        }
        let fold_buttons: Vec<(BlockId, Bounds<Pixels>)> = self
            .fold_bounds
            .lock()
            .expect("fold bounds")
            .iter()
            .map(|(id, bounds)| (*id, *bounds))
            .collect();
        // Register bubble-phase mouse-down and mouse-move listeners before painting
        // children so child controls run first and can stop propagation.
        let hitbox = prepaint.hitbox.clone();
        let grip_hitbox = prepaint.grip_hitbox.clone();
        let image_handles = prepaint.image_handles.clone();
        let table_add_handles = prepaint.table_add_handles.clone();
        let preview_bounds = self.code_preview_bounds.clone();
        let moving_bodies = self.fold_body_bounds.clone();
        let entity = self.state.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if event.button == MouseButton::Right {
                if grip_hitbox.is_hovered(window)
                    && entity.update(cx, |state, cx| state.right_click_table_grip(event.position, cx))
                {
                    let focus = entity.read(cx).focus_handle.clone();
                    window.focus(&focus, cx);
                    cx.stop_propagation();
                } else if hitbox.is_hovered(window) {
                    let editor = entity.read(cx);
                    let position = editor.frame.borrow().hit_test(event.position);
                    if let Some(pos) = position
                        && matches!(editor.model.doc.kind(pos.block), Some(super::kind::BlockKindData::HtmlTableCell(_)))
                        && editor.frame.borrow().cell_boxes.get(&pos.block).is_some_and(|b| b.contains(&event.position))
                        && !editor.model.selected_cells().is_some_and(|rows| rows.iter().flatten().any(|&id| id == pos.block))
                        && !matches!(editor.model.selection(), crate::BlockSelection::Text { head, .. } if head.block == pos.block)
                    {
                        entity.update(cx, |editor, cx| {
                            editor.set_selection(crate::BlockSelection::caret(pos), cx).expect("hit-tested cell");
                        });
                    }
                }
                return;
            }
            if event.button != MouseButton::Left {
                return;
            }
            if moving_bodies.lock().expect("moving fold bounds").values()
                .any(|bounds| bounds.contains(&event.position))
            {
                return;
            }
            if image_handles.iter().any(|handle| handle.is_hovered(window))
                && entity.update(cx, |state, cx| state.start_image_resize(event.position, cx))
            {
                let focus = entity.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
                cx.stop_propagation();
                return;
            }
            if table_add_handles.iter().any(|handle| handle.is_hovered(window))
                && entity.update(cx, |state, cx| state.click_table_add_area(event.position, cx))
            {
                let focus = entity.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
                cx.stop_propagation();
                return;
            }
            let in_editor = hitbox.is_hovered(window);
            let in_grip_gutter = grip_hitbox.is_hovered(window);
            if !in_editor && !in_grip_gutter {
                return;
            }
            // Preview controls and selection handle their own clicks; hit-testing
            // their synthetic text leaf would otherwise open the source editor.
            if preview_bounds.lock().expect("code preview bounds")
                .values().any(|bounds| bounds.contains(&event.position))
            {
                return;
            }
            if let Some((fold, _)) = fold_buttons.iter().find(|(_, bounds)| bounds.contains(&event.position)) {
                entity.update(cx, |state, cx| state.toggle_fold(*fold, cx));
                cx.stop_propagation();
                return;
            }
            // A table grip arms reorder drag (or opens the menu on click);
            // any other click closes an open menu.
            if !event.modifiers.shift
                && entity.update(cx, |state, cx| {
                    let hit = state.arm_table_line_drag(event.position, cx);
                    if !hit {
                        state.close_table_menu(cx);
                    }
                    hit
                })
            {
                let focus = entity.read(cx).focus_handle.clone();
                window.focus(&focus, cx);
                cx.stop_propagation();
                return;
            }
            if !in_editor && entity.read(cx).block_handle_at(event.position).is_none() {
                return;
            }
            // A task checkbox toggles without moving the caret or starting
            // a drag; nothing else handles this mouse-down.
            if !event.modifiers.shift
                && entity.update(cx, |state, cx| state.click_checkbox(event.position, cx))
            {
                cx.stop_propagation();
                return;
            }
            let mut activated_image = false;
            let mut moved_block_out = false;
            entity.update(cx, |state, cx| {
                let focus = state.focus_handle.clone();
                window.focus(&focus, cx);
                if (secondary_modifier().is_subset_of(&event.modifiers)
                    || state.footnote_link_at(event.position))
                    && state.follow_link_at(event.position, cx)
                {
                    return;
                }
                if !event.modifiers.shift
                    && event.click_count == 2
                    && state.activate_image_at(event.position, cx)
                {
                    activated_image = true;
                    return;
                }
                if !event.modifiers.shift
                    && event.click_count >= 2
                    && let Some(block) = state.block_handle_at(event.position)
                    && state.columns_of_block(block).is_some()
                {
                    state.move_block_out_of_column(block, cx);
                    moved_block_out = true;
                    return;
                }
                state.dragging = true;
                if !event.modifiers.shift {
                    state.arm_block_drag(event.position);
                    if event.click_count == 1
                        && state.block_drag.is_none()
                        && state.is_blank_at(event.position)
                    {
                        state.arm_inner_marquee(event.position);
                    }
                }
                state.mouse_at(event.position, event.modifiers.shift, cx);
                if !event.modifiers.shift && event.click_count >= 2 {
                    state.select_unit(event.click_count >= 3, cx);
                }
            });
            if activated_image || moved_block_out {
                cx.stop_propagation();
            }
        });
        let entity = self.state.clone();
        let moving_bodies = self.fold_body_bounds.clone();
        let hitbox = prepaint.hitbox.clone();
        let grip_hitbox = prepaint.grip_hitbox.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            // A host gutter or outer blank-space marquee sits outside the editor.
            // Continue tracking in capture phase so pointer movement anywhere works.
            if phase == DispatchPhase::Capture && event.pressed_button == Some(MouseButton::Left) {
                if entity.read(cx).is_column_resizing() {
                    if entity.update(cx, |state, cx| state.move_column_resize(event.position, cx)) {
                        window.refresh();
                    }
                    return;
                }
                if entity.read(cx).is_image_resizing() {
                    if entity.update(cx, |state, cx| state.move_image_resize(event.position, cx)) {
                        window.refresh();
                    }
                    return;
                }
                if entity.read(cx).table_line_drag.is_some() {
                    if entity.update(cx, |state, cx| state.move_table_line_drag(event.position, cx)) {
                        window.refresh();
                    }
                    return;
                }
                if entity.read(cx).block_drag.is_some() {
                    let handled = entity.update(cx, |state, cx| {
                        let was_dragging = state.is_block_dragging();
                        let moved = state.block_drag_to(event.position, cx);
                        if moved && !was_dragging {
                            window.focus(&state.focus_handle, cx);
                        }
                        moved
                    });
                    if handled {
                        window.refresh();
                    }
                } else if entity.read(cx).has_marquee() {
                    let handled = entity.update(cx, |state, cx| {
                        let was_active = state.is_marquee_active();
                        let moved = state.update_marquee(event.position, cx);
                        if moved && !was_active && state.is_marquee_active() {
                            window.focus(&state.focus_handle, cx);
                        }
                        moved
                    });
                    if handled {
                        window.refresh();
                    }
                }
            }
            if phase != DispatchPhase::Bubble {
                return;
            }
            if event.pressed_button.is_none() {
                let in_editor = hitbox.is_hovered(window);
                let in_grip = grip_hitbox.is_hovered(window);
                if in_editor {
                    entity.update(cx, |state, cx| {
                        state.hover_at(
                            event.position,
                            secondary_modifier().is_subset_of(&event.modifiers),
                            cx,
                        )
                    });
                } else if in_grip {
                    entity.update(cx, |state, cx| {
                        state.clear_inline_hover(cx);
                        state.hover_table(event.position, cx);
                    });
                } else {
                    entity.update(cx, |state, cx| state.clear_hover(cx));
                }
                return;
            }
            if event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            entity.update(cx, |state, cx| {
                if state.move_column_resize(event.position, cx)
                    || state.move_image_resize(event.position, cx)
                    || state.is_block_dragging()
                    || state.has_marquee()
                {
                    return;
                }
                if state.dragging && !moving_bodies.lock().expect("moving fold bounds").values()
                    .any(|bounds| bounds.contains(&event.position))
                {
                    state.mouse_at(event.position, true, cx);
                }
            });
        });
        for (block, rect, color) in highlight_rects {
            let mask = frame
                .borrow()
                .table_viewport_for_block(block)
                .map(|bounds| ContentMask { bounds });
            window.with_content_mask(mask, |window| {
                window.paint_quad(fill(rect, color));
            });
        }
        child.paint(window, cx);

        let frame = frame.borrow();
        let style = &self.style;
        let state_ref = self.state.read(cx);
        // Matching bracket highlight in focused code blocks (rounded subtle fill around both delimiters).
        if focus.is_focused(window)
            && collapsed
            && !dragging_block
            && !state_ref.is_marquee_active()
            && let Some(pos) = caret
            && matches!(
                state_ref.model.doc.kind(pos.block),
                Some(BlockKindData::CodeBlock { .. })
            )
            && let Some(code) = state_ref.model.doc.plain(pos.block)
            && let Some((open, close)) = crate::bracket_match::matching_bracket_pair(code, pos.offset)
            && let Some(leaf) = frame.leaf(pos.block)
        {
            let theme = gpui_kit::base::Theme::global(cx);
            let is_dark = theme.tokens.colors.background.l < 0.5;
            let bg = theme
                .tokens
                .colors
                .surface_foreground
                .opacity(if is_dark { 0.18 } else { 0.13 });
            let mask = frame
                .table_viewport_for_block(pos.block)
                .map(|bounds| ContentMask { bounds });
            window.with_content_mask(mask, |window| {
                for offset in [open, close] {
                    for rect in leaf.range_rects(offset..offset + 1) {
                        let pill = Bounds::new(
                            point(rect.origin.x - px(1.), rect.origin.y - px(0.5)),
                            size(rect.size.width + px(2.), rect.size.height + px(1.)),
                        );
                        window.paint_quad(fill(pill, bg).corner_radii(px(3.5)));
                    }
                }
            });
        }
        // Two-step armed deletion outline ring (shows exact structure next Backspace/Delete removes).
        if let Some(armed) = &state_ref.armed_delete {
            let theme = gpui_kit::base::Theme::global(cx);
            let danger = theme.tokens.colors.destructive;
            match &armed.target {
                crate::support::ArmedTarget::InlineSpan { block, range }
                | crate::support::ArmedTarget::EmptyPair { block, range } => {
                    if let Some(leaf) = frame.leaf(*block) {
                        let mask = frame
                            .table_viewport_for_block(*block)
                            .map(|bounds| ContentMask { bounds });
                        let rects = if let Some(atom_rect) = leaf.atom_bounds(range.start)
                            && range.len() == super::inline::ATOM_CHAR.len_utf8()
                        {
                            vec![atom_rect]
                        } else {
                            leaf.range_rects(range.clone())
                        };
                        window.with_content_mask(mask, |window| {
                            for rect in rects {
                                let ring = Bounds::new(
                                    point(rect.origin.x - px(2.5), rect.origin.y - px(1.5)),
                                    size(rect.size.width + px(5.), rect.size.height + px(3.)),
                                );
                                window.paint_quad(gpui::quad(
                                    ring,
                                    px(4.),
                                    danger.opacity(0.09),
                                    px(1.5),
                                    danger.opacity(0.78),
                                    gpui::BorderStyle::Solid,
                                ));
                            }
                        });
                    }
                }
                crate::support::ArmedTarget::AdjacentBlock { block } => {
                    if let Some(leaf) = frame.leaf(*block) {
                        let b = leaf.bounds();
                        let ring = Bounds::new(
                            point(b.origin.x - px(4.), b.origin.y - px(3.)),
                            size(b.size.width + px(8.), b.size.height + px(6.)),
                        );
                        window.paint_quad(gpui::quad(
                            ring,
                            px(6.),
                            danger.opacity(0.08),
                            px(1.5),
                            danger.opacity(0.78),
                            gpui::BorderStyle::Solid,
                        ));
                    }
                }
            }
        }
        // Directional edit pulse sweep (Undo right-to-left, Redo/Paste left-to-right).
        if !cx.reduce_motion()
            && let Some(pulse) = &state_ref.edit_pulse
            && !pulse.is_finished()
        {
            let alpha = pulse.alpha();
            let sweep = pulse.sweep();
            if alpha > 0.004 {
                let theme = gpui_kit::base::Theme::global(cx);
                let accent = theme.tokens.colors.primary;
                let mut rows: Vec<(Bounds<Pixels>, Option<ContentMask<Pixels>>)> = Vec::new();
                for (block, range) in &pulse.spans {
                    let Some(leaf) = frame.leaf(*block) else {
                        continue;
                    };
                    let mask = frame
                        .table_viewport_for_block(*block)
                        .map(|bounds| ContentMask { bounds });
                    for rect in leaf.range_rects(range.clone()) {
                        rows.push((rect, mask.clone()));
                    }
                }
                let total_w: f32 = rows.iter().map(|(r, _)| f32::from(r.size.width)).sum();
                if total_w > 0.0 {
                    let mut remaining = total_w * sweep;
                    let backward = pulse.direction == crate::support::PulseDirection::Backward;
                    let indices: Vec<usize> = if backward {
                        (0..rows.len()).rev().collect()
                    } else {
                        (0..rows.len()).collect()
                    };
                    for ix in indices {
                        if remaining <= 0.0 {
                            break;
                        }
                        let (mut r, mask) = rows[ix].clone();
                        let rw = f32::from(r.size.width);
                        let w = rw.min(remaining);
                        if backward {
                            r.origin.x += px(rw - w);
                        }
                        r.size.width = px(w);
                        remaining -= w;
                        let bg_rect = Bounds::new(
                            point(r.origin.x - px(2.), r.origin.y - px(1.)),
                            size(r.size.width + px(4.), r.size.height + px(2.)),
                        );
                        let underline = Bounds::new(
                            point(r.origin.x, r.bottom() + px(0.5)),
                            size(r.size.width, px(1.5)),
                        );
                        window.with_content_mask(mask, |window| {
                            window.paint_quad(
                                fill(bg_rect, accent.opacity(0.18 * alpha)).corner_radii(px(3.)),
                            );
                            window.paint_quad(
                                fill(underline, accent.opacity(0.55 * alpha)).corner_radii(px(0.75)),
                            );
                        });
                    }
                }
                window.request_animation_frame();
            }
        }
        // Draw against the new layout so line wrapping and hit testing settle
        // immediately. A code-line Tab leaves the leaf's column unchanged.
        if !cx.reduce_motion()
            && let Some(motion) = &state_ref.list_indent_motion
            && let Some(leaf) = frame.leaf(motion.leaf)
            && let Some(content) = frame.content
        {
            let t = cx.background_executor().now().saturating_duration_since(motion.started_at)
                .as_secs_f32() / super::state::ListIndentMotion::DURATION.as_secs_f32();
            let target = leaf.bounds();
            let from = content.left() + motion.from;
            let travel = target.left() - from;
            if t < 1. && travel.abs() > px(1.) {
                let slide = gpui_kit::base::animation::ease_in_out_cubic((t / 0.75).min(1.));
                let x = from + travel * slide - px(6.);
                let opacity = 0.72 * (1. - t.powi(3));
                let height = leaf.line_height().min(px(18.));
                let guide = Bounds::new(point(x, target.top() + px(2.)), size(px(3.), height));
                let accent = gpui_kit::base::Theme::global(cx).tokens.colors.primary;
                window.paint_quad(fill(guide, accent.opacity(opacity)).corner_radii(px(1.5)));
                window.request_animation_frame();
            }
        }
        let resizing_image = state_ref.is_image_resizing();
        if let Some((_, image, both, active_ring)) = state_ref.active_image_for_grips() {
            let theme = gpui_kit::base::Theme::global(cx);
            let colors = &theme.tokens.colors;
            if active_ring {
                window.paint_quad(gpui::quad(
                    image,
                    px(4.),
                    colors.surface.opacity(0.),
                    px(1.5),
                    colors.primary.opacity(if resizing_image { 0.9 } else { 0.65 }),
                    gpui::BorderStyle::Solid,
                ));
            }
            for (side, grip) in BlockEditorState::image_resize_grips(image, both) {
                let lit = state_ref.image_resize_grip_active(side);
                let fill_color = if lit {
                    colors.primary
                } else {
                    colors.surface.opacity(0.92)
                };
                let border_color = if lit {
                    colors.primary
                } else {
                    colors.border
                };
                window.paint_quad(gpui::quad(
                    grip,
                    px(3.),
                    fill_color,
                    px(1.),
                    border_color,
                    gpui::BorderStyle::Solid,
                ));
            }
        }
        let _ = state_ref;
        if resizing_image {
            window.set_cursor_style(CursorStyle::ResizeLeftRight, &prepaint.hitbox);
        }
        for handle in &prepaint.image_handles {
            window.set_cursor_style(CursorStyle::ResizeLeftRight, handle);
        }
        // Atomic content is painted before this overlay. Keep it translucent,
        // and let whole-block selection paint once instead of stacking two fills.
        if !dragging_block && selected_area.is_none() {
            let accent = gpui_kit::base::Theme::global(cx).tokens.colors.primary;
            for bounds in html_selection {
                window.paint_quad(fill(bounds, accent.opacity(0.13)));
            }
            for bounds in selected_atoms {
                window.paint_quad(fill(bounds, style.selection().opacity(0.12)));
            }
        }
        // Block handle: a grip in the left edge of the hovered table or code
        // block; clicking the edge node-selects it (`block_handle_at`).
        let mouse = window.mouse_position();
        // Tables use the corner handle below instead.
        let hovered = frame
            .leaves
            .iter()
            .filter(|l| state_plain(&self.state, l.info.block, cx))
            .map(|l| l.bounds())
            .find(|b| {
                mouse.y >= b.top()
                    && mouse.y < b.bottom()
                    && mouse.x >= b.left() - px(24.)
                    && mouse.x < b.right()
            });
        if !dragging_block && let Some(b) = hovered {
            let grip = Bounds::new(
                point(b.left() - px(14.), b.top() + px(2.)),
                size(px(4.), px(16.).min(b.size.height)),
            );
            window.paint_quad(fill(grip, style.caret().opacity(0.35)).corner_radii(px(2.)));
        }
        // Table grips (D20): only for the hovered column / row, or the
        // line whose menu is open.
        for (table, line, grip) in grips.into_iter().filter(|_| !dragging_block) {
            let open = menu_line == Some((table, line));
            let alpha = if open { 0.8 } else { 0.35 };
            window.paint_quad(fill(grip, style.caret().opacity(alpha)).corner_radii(px(2.)));
        }
        // Dashed `+` insertion areas around & between table lines, subtle active
        // row/column highlight (no text selection), and quiet drag-reorder veil + drop line.
        if !dragging_block {
            let theme = gpui_kit::base::Theme::global(cx);
            let colors = &theme.tokens.colors;
            let state_ref = self.state.read(cx);
            if let Some(highlight) = state_ref.highlighted_table_line_bounds() {
                window.paint_quad(fill(highlight, colors.primary.opacity(0.08)));
            }
            for area in state_ref.table_add_areas_at(mouse) {
                let lit = state_ref.table_add_hover == Some((area.table, area.kind));
                if let Some(guide) = area.guide {
                    window.paint_quad(fill(
                        guide,
                        colors.primary.opacity(if lit { 0.85 } else { 0.45 }),
                    ));
                }
                let bg = if lit {
                    colors.primary.opacity(0.14)
                } else {
                    colors.surface.opacity(0.65)
                };
                let border = if lit {
                    colors.primary
                } else {
                    colors.border
                };
                let radius = if area.compact { px(4.) } else { px(9.) };
                if !area.compact {
                    // Opaque backing keeps the table bottom border and guide
                    // hairline from showing through the centered pill label.
                    window.paint_quad(fill(area.bounds, colors.surface).corner_radii(radius));
                }
                window.paint_quad(gpui::quad(
                    area.bounds,
                    radius,
                    bg,
                    px(1.),
                    border,
                    gpui::BorderStyle::Dashed,
                ));
            }
            if let Some((veil, _)) = state_ref.table_line_drag_visuals() {
                let (lift, lift_anim) = state_ref.table_line_drag_lift(cx.reduce_motion());
                if lift_anim {
                    window.request_animation_frame();
                }
                let lift = lift.clamp(0., 1.);
                window.paint_quad(fill(veil, colors.primary.opacity(0.06 * lift)));
                window.paint_quad(fill(veil, colors.surface.opacity(0.60 * lift)));
            }
            if let Some(Some((_, target_bounds, remaining))) =
                state_ref.table_line_settle_card(cx.reduce_motion())
            {
                window.paint_quad(fill(target_bounds, colors.surface.opacity(0.62 * remaining)));
            }
            let line_dragging = state_ref.table_line_drag.as_ref().is_some_and(|d| d.active);
            let grip_hover = state_ref.grip_hover;
            let _ = state_ref;
            for handle in &prepaint.table_add_handles {
                window.set_cursor_style(CursorStyle::PointingHand, handle);
            }
            if line_dragging {
                window.set_cursor_style(folio_ui::REORDER_DRAG_CURSOR, &prepaint.grip_hitbox);
            } else if grip_hover {
                window.set_cursor_style(folio_ui::REORDER_HOVER_CURSOR, &prepaint.grip_hitbox);
            }
        }
        if !dragging_block && let Some(area) = selected_area {
            let theme = gpui_kit::base::Theme::global(cx);
            let colors = &theme.tokens.colors;
            let area = Bounds::from_corners(
                point(area.left() - px(6.), area.top() - px(4.)),
                point(area.right() + px(6.), area.bottom() + px(4.)),
            );
            window.paint_quad(
                fill(area, colors.primary.opacity(0.16)).corner_radii(px(6.)),
            );
        }
        if let Some(rect) = marquee_rect {
            let theme = gpui_kit::base::Theme::global(cx);
            let colors = &theme.tokens.colors;
            window.paint_quad(
                fill(rect, colors.surface_foreground.opacity(0.10)).corner_radii(px(2.)),
            );
        }
        if drag_needs_autoscroll {
            let entity = self.state.clone();
            window.on_next_frame(move |window, cx| {
                entity.update(cx, |state, cx| state.step_drag_autoscroll(cx));
                window.refresh();
            });
        }
        // Dragged list items fade via per-item opacity inside the list chunk renderer.
        if let Some((block, range)) = marked
            && let Some(leaf) = frame.leaf(block)
        {
            let a = leaf.caret_point(range.start);
            let b = leaf.caret_point(range.end);
            let thickness = style.caret_width();
            let underline = Bounds::new(
                point(a.x, a.y + leaf.line_height() - thickness),
                size((b.x - a.x).max(thickness), thickness),
            );
            let mask = frame
                .table_viewport_for_block(block)
                .map(|bounds| ContentMask { bounds });
            window.with_content_mask(mask, |window| {
                window.paint_quad(fill(underline, style.composition_underline()));
            });
        }
        if show_caret
            && let Some(pos) = caret
            && let Some(b) = frame.caret_bounds(pos, style.caret_width())
        {
            let mask = frame
                .table_viewport_for_block(pos.block)
                .map(|bounds| ContentMask { bounds });
            // Whole device pixels, like the input caret: a 1px line at a
            // fractional x would blur over two pixels.
            let scale = window.scale_factor();
            let mut b = crate::support::snap_caret_to_device_pixels(b, scale);
            b.size.width += px(1.) / scale;
            window.with_content_mask(mask, |window| {
                window.paint_quad(fill(b, style.caret()));
            });
        }
        if !cx.has_active_drag() && self.state.read(cx).external_text_drop_target.is_some() {
            self.state
                .update(cx, |state, _| state.external_text_drop_target = None);
        }
        let external_text_caret = cx.has_active_drag().then(|| {
            match self.state.read(cx).external_text_drop_target {
                Some(super::state::ExternalTextDropTarget::Inline(pos)) => Some(pos),
                _ => None,
            }
        }).flatten();
        if let Some(pos) = external_text_caret
            && let Some(b) = frame.caret_bounds(pos, px(2.))
        {
            let theme = gpui_kit::base::Theme::global(cx);
            let mask = frame
                .table_viewport_for_block(pos.block)
                .map(|bounds| ContentMask { bounds });
            let b = crate::support::snap_caret_to_device_pixels(b, window.scale_factor());
            window.with_content_mask(mask, |window| {
                window.paint_quad(fill(b, theme.tokens.colors.primary));
            });
        }
        drop(frame);

        // Keep MouseUpEvent after child.paint so drag state still clears even
        // when a child click handler calls stop_propagation().
        let entity = self.state.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if event.button != MouseButton::Left {
                return;
            }
            if phase == DispatchPhase::Capture && entity.read(cx).block_drag.is_some() {
                // Keep the active flag visible to the host's click handler until dispatch ends.
                let entity = entity.clone();
                let position = event.position;
                window.defer(cx, move |window, cx| {
                    entity.update(cx, |state, cx| state.finish_block_drag(position, cx));
                    window.refresh();
                });
            }
            if phase == DispatchPhase::Capture && entity.read(cx).has_marquee() {
                let entity = entity.clone();
                let position = event.position;
                window.defer(cx, move |window, cx| {
                    entity.update(cx, |state, cx| state.finish_marquee(position, cx));
                    window.refresh();
                });
            }
            if phase == DispatchPhase::Capture && entity.read(cx).is_column_resizing() {
                entity.update(cx, |state, cx| {
                    state.finish_column_resize(cx);
                });
            }
            if phase == DispatchPhase::Capture && entity.read(cx).is_image_resizing() {
                entity.update(cx, |state, cx| {
                    state.finish_image_resize(event.position, cx);
                });
            }
            if phase == DispatchPhase::Capture && entity.read(cx).table_line_drag.is_some() {
                entity.update(cx, |state, cx| {
                    state.finish_table_line_drag(cx);
                });
            }
            if phase == DispatchPhase::Bubble {
                entity.update(cx, |state, cx| {
                    state.finish_column_resize(cx);
                    state.finish_image_resize(event.position, cx);
                    state.finish_table_line_drag(cx);
                    let was_dragging = std::mem::take(&mut state.dragging);
                    if was_dragging && !state.selection_ranges().is_empty() {
                        state.selection_by_pointer = true;
                        cx.emit(BlockEditorEvent::SelectionChanged);
                        cx.notify();
                    }
                });
            }
        });
    }
}

fn state_plain(state: &Entity<BlockEditorState>, block: BlockId, cx: &App) -> bool {
    state.read(cx).model.doc.plain(block).is_some()
}
