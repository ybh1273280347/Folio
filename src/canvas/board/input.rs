//! Pointer interaction, keyboard/IME text editing (`EntityInputHandler`), arrow snap-binding,
//! and right-drag panning for `CanvasPane`.

use std::ops::Range;
use std::time::{Duration, Instant};

use folio_canvas::ink::InkCollector;
use folio_canvas::platform::{latest_pen_sample, refresh_cursor};
use folio_canvas::render::{handle_rects, measure_text};
use folio_canvas::text::{utf8_to_utf16, utf16_to_utf8};
use folio_canvas::{
    ActiveTool, DragState, Element, ElementId, ElementKind, EndpointBinding, PointTarget,
    TextAlign, TextEditSession, WBounds, WPoint,
};
use gpui::{
    Bounds, ClipboardItem, CursorStyle, EntityInputHandler, KeyDownEvent, KeyUpEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent,
    UTF16Selection, Window, point, px, size,
};
use gpui_kit::*;

use super::paint::{line_offsets, place_label};
use super::{CanvasEvent, CanvasPane, EditingState};

const WHEEL_ZOOM_STEP: f64 = 1.10;
const DOUBLE_CLICK_MS: u64 = 380;
const DOUBLE_CLICK_DIST_PX: f32 = 8.0;

impl EntityInputHandler for CanvasPane {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let ed = self.editing.as_ref()?;
        let text = ed.session.text();
        let start = utf16_to_utf8(&text, range.start);
        let end = utf16_to_utf8(&text, range.end);
        text.get(start..end).map(str::to_string)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let ed = self.editing.as_ref()?;
        Some(UTF16Selection {
            range: ed.session.utf16_selection(),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let ed = self.editing.as_ref()?;
        let marked = ed.session.marked.clone()?;
        let text = ed.session.text();
        let start = utf8_to_utf16(
            &text,
            folio_canvas::text::char_to_byte(&ed.session.rope, marked.start),
        );
        let end = utf8_to_utf16(
            &text,
            folio_canvas::text::char_to_byte(&ed.session.rope, marked.end),
        );
        Some(start..end)
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ed) = self.editing.as_mut() {
            ed.session.marked = None;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ed) = self.editing.as_mut() {
            ed.session.replace_utf16_range(range, text);
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ed) = self.editing.as_mut() {
            ed.session
                .replace_and_mark_utf16_range(range, new_text, new_selected_range);
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let ed = self.editing.as_ref()?;
        let el = self.scene.get(ed.element_id)?;
        let text = ed.session.text();
        let byte_off = utf16_to_utf8(&text, range_utf16.end);
        let char_off = ed.session.rope.byte_to_char(byte_off);
        let (origin, line_height) = self.caret_screen_rect(el, ed, char_off, window)?;
        Some(Bounds {
            origin,
            size: size(px(2.0), line_height),
        })
    }

    fn character_index_for_point(
        &mut self,
        pt: Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let char_off = self.char_index_for_screen(pt, window)?;
        let ed = self.editing.as_ref()?;
        let text = ed.session.text();
        let byte = folio_canvas::text::char_to_byte(&ed.session.rope, char_off);
        Some(utf8_to_utf16(&text, byte))
    }
}

impl CanvasPane {
    fn char_index_for_screen(&self, screen: Point<Pixels>, window: &Window) -> Option<usize> {
        let ed = self.editing.as_ref()?;
        let el = self.scene.get(ed.element_id)?;
        let font_cfg = self.canvas_font_config();
        let text = ed.session.text();
        let color = gpui::hsla(0., 0., 0., 1.);
        let shaped = self.text_cache.shaped(
            &text,
            ed.font_size,
            &ed.font_family,
            &font_cfg,
            ed.wrap_width,
            color,
            &self.camera,
            window,
        );
        let content_w = shaped
            .lines
            .iter()
            .map(|l| l.width)
            .fold(px(0.0), |a, b| a.max(b));
        let content_h = shaped.line_height * shaped.lines.len().max(1) as f32;
        let origin = self.editing_origin(el, ed, Some((content_w, content_h)));
        let box_w = self.editing_box_width(ed, &shaped.lines);
        let offsets = line_offsets(&shaped.lines, box_w, ed.text_align);

        let rel_y = f32::from(screen.y - origin.y);
        let lh = f32::from(shaped.line_height).max(1.0);
        let line_idx = (rel_y / lh)
            .floor()
            .clamp(0.0, shaped.lines.len().saturating_sub(1) as f32)
            as usize;
        let line = &shaped.lines[line_idx];
        let rel_x = (screen.x - origin.x - offsets[line_idx]).max(px(0.0));
        let local_byte = line
            .line
            .closest_index_for_x(rel_x)
            .min(line.byte_range.len());
        let total_byte = (line.byte_range.start + local_byte).min(text.len());
        Some(ed.session.rope.byte_to_char(total_byte))
    }

    fn live_editing_screen_bounds(&self, window: &Window) -> Option<Bounds<Pixels>> {
        let ed = self.editing.as_ref()?;
        let el = self.scene.get(ed.element_id)?;
        let font_cfg = self.canvas_font_config();
        let text = ed.session.text();
        let shaped = self.text_cache.shaped(
            &text,
            ed.font_size,
            &ed.font_family,
            &font_cfg,
            ed.wrap_width,
            gpui::hsla(0., 0., 0., 1.),
            &self.camera,
            window,
        );
        let content_w = shaped
            .lines
            .iter()
            .map(|l| l.width)
            .fold(px(0.0), |a, b| a.max(b));
        let mut content_h = shaped.line_height * shaped.lines.len().max(1) as f32;
        if let Some(mh) = ed.min_height {
            content_h = content_h.max(self.camera.scale(mh));
        }
        let origin = self.editing_origin(el, ed, Some((content_w, content_h)));
        let box_w = self.editing_box_width(ed, &shaped.lines).max(px(24.0));
        let live_text = Bounds {
            origin,
            size: size(box_w, content_h.max(shaped.line_height)),
        };
        if let Some(cid) = ed.container_id
            && let Some(container) = self.scene.get(cid)
        {
            return Some(live_text.union(&self.world_bounds_to_screen(container.bounds)));
        }
        Some(live_text)
    }

    pub(super) fn cursor_style(&self) -> CursorStyle {
        match &self.drag {
            DragState::Panning { .. } => CursorStyle::ClosedHand,
            DragState::Resizing { handle, .. } => handle_cursor(*handle),
            DragState::EditingPoint { .. } => CursorStyle::Crosshair,
            DragState::Moving { .. } => CursorStyle::ClosedHand,
            DragState::Drawing { .. } | DragState::Freedraw { .. } => CursorStyle::Crosshair,
            _ if self.space_pressed => CursorStyle::OpenHand,
            _ if self.editing.is_some() => CursorStyle::IBeam,
            _ => match self.tool {
                ActiveTool::Hand => CursorStyle::OpenHand,
                ActiveTool::Select => {
                    if self.hover_point.is_some() {
                        CursorStyle::Crosshair
                    } else if let Some(h) = self.hover_handle {
                        handle_cursor(h)
                    } else {
                        CursorStyle::Arrow
                    }
                }
                ActiveTool::Text => CursorStyle::IBeam,
                ActiveTool::Eraser => CursorStyle::Crosshair,
                _ => CursorStyle::Crosshair,
            },
        }
    }

    pub(super) fn handle_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let viewport = self.viewport_bounds.get();
        self.context_menu = None;
        if event.modifiers.control || event.modifiers.platform {
            let steps = match event.delta {
                ScrollDelta::Pixels(delta) => f64::from(delta.y) / 40.0,
                ScrollDelta::Lines(lines) => f64::from(lines.y),
            };
            if steps != 0.0 {
                let factor = WHEEL_ZOOM_STEP.powf(steps);
                self.camera.zoom_at(factor, event.position, viewport.origin);
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(delta) => (delta.x, delta.y),
            ScrollDelta::Lines(lines) => (px(lines.x * 36.0), px(lines.y * 36.0)),
        };
        if dx != px(0.0) || dy != px(0.0) {
            self.camera.pan_by_screen(dx, dy);
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn handle_mouse_down(
        &mut self,
        button: MouseButton,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(CanvasEvent::Focus);
        self.focus_handle.focus(window, cx);
        self.context_menu = None;
        self.stroke_palette_open = false;
        self.bg_palette_open = false;
        self.close_more_menu(cx);
        self.dismiss_excerpt_preview(cx);

        if self.note_card_editor.is_some() {
            self.commit_note_card_edit(true, window, cx);
        }

        // Right-drag, middle-drag, Space + Left-drag, or Hand tool pans the viewport.
        if button == MouseButton::Right
            || button == MouseButton::Middle
            || (button == MouseButton::Left
                && (self.space_pressed || self.tool == ActiveTool::Hand))
        {
            if self.editing.is_some() {
                self.commit_text_edit(window, cx);
            }
            self.drag = DragState::Panning {
                last_screen: event.position,
                moved: false,
            };
            refresh_cursor(window, CursorStyle::ClosedHand);
            cx.notify();
            return;
        }

        if button != MouseButton::Left {
            return;
        }

        let origin = self.viewport_bounds.get().origin;
        let world = self.camera.screen_to_world(event.position, origin);

        // If editing text: click/drag inside moves caret & selects range; click outside commits.
        if self.editing.is_some() {
            let inside = self
                .live_editing_screen_bounds(window)
                .is_some_and(|b| b.dilate(px(14.0)).contains(&event.position));
            if inside {
                if let Some(off) = self.char_index_for_screen(event.position, window) {
                    if event.click_count >= 3 {
                        if let Some(ed) = self.editing.as_mut() {
                            ed.session.select_all();
                        }
                        self.selecting_text = false;
                    } else if event.click_count == 2 {
                        if let Some(ed) = self.editing.as_mut() {
                            let (start, end) = word_bounds_at(&ed.session.text(), off);
                            ed.session.set_caret(start, false);
                            ed.session.set_caret(end, true);
                        }
                        self.selecting_text = false;
                    } else {
                        if let Some(ed) = self.editing.as_mut() {
                            ed.session.set_caret(off, event.modifiers.shift);
                        }
                        self.selecting_text = true;
                    }
                    cx.notify();
                }
                return;
            }
            self.selecting_text = false;
            self.commit_text_edit(window, cx);
        }

        // Stylus hardware eraser tip automatically enters erasing regardless of active tool.
        let stylus = latest_pen_sample();
        let effective_tool = if stylus.is_some_and(|s| s.eraser) {
            ActiveTool::Eraser
        } else {
            self.tool
        };

        match effective_tool {
            ActiveTool::Hand => {}
            ActiveTool::Select => self.mouse_down_select(event, world, window, cx),
            ActiveTool::Rectangle
            | ActiveTool::Diamond
            | ActiveTool::Ellipse
            | ActiveTool::Arrow
            | ActiveTool::Line => {
                let seed = folio_canvas::scene::new_seed();
                let start = if matches!(effective_tool, ActiveTool::Arrow | ActiveTool::Line) {
                    if let Some((target_id, snap_pt, _)) =
                        self.find_snap_target(world, None)
                    {
                        self.hover_bind_target = Some((target_id, snap_pt));
                        snap_pt
                    } else {
                        self.hover_bind_target = None;
                        world
                    }
                } else {
                    world
                };
                self.selection.clear();
                self.drag = DragState::Drawing { start, seed };
                self.draft = None;
                cx.notify();
            }
            ActiveTool::Pen => {
                let seed = folio_canvas::scene::new_seed();
                let mut collector = InkCollector::new(self.camera.zoom, true);
                let hw_p = stylus.map(|s| f64::from(s.pressure));
                collector.push_with_pressure(world, hw_p);
                self.selection.clear();
                self.drag = DragState::Freedraw { collector, seed };
                self.update_freedraw_draft();
                cx.notify();
            }
            ActiveTool::Text => {
                self.begin_new_text_at(world, window, cx);
            }
            ActiveTool::Eraser => {
                self.selection.clear();
                let mut pending = std::collections::HashSet::new();
                if !event.modifiers.alt
                    && let Some(hit) = self.resolve_eraser_hit(world)
                {
                    pending.insert(hit);
                }
                self.drag = DragState::Erasing {
                    pending,
                    trail: vec![world],
                };
                cx.notify();
            }
        }
    }

    fn mouse_down_select(
        &mut self,
        event: &MouseDownEvent,
        world: WPoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tol = 7.0 / self.camera.zoom;

        // 1. Line/arrow vertex & midpoint control handles.
        if let Some((line_id, handles)) = self.selected_line_point_handles() {
            for (target, rect) in handles {
                if rect.dilate(px(3.0)).contains(&event.position) {
                    if let Some(original) = self.scene.get(line_id).cloned() {
                        self.drag = DragState::EditingPoint {
                            element: line_id,
                            original,
                            target,
                            recorded: false,
                        };
                        cx.notify();
                        return;
                    }
                }
            }
        }

        // 2. Selection box 8 resize handles.
        if !self.selection.is_empty()
            && self.selected_line_point_handles().is_none()
            && let Some(wb) = self.selection_world_bounds()
        {
            let screen = self.world_bounds_to_screen(wb);
            for (handle, rect) in handle_rects(screen) {
                if rect.dilate(px(4.0)).contains(&event.position) {
                    let originals: Vec<Element> = self
                        .selection
                        .iter()
                        .filter_map(|id| self.scene.get(*id).cloned())
                        .collect();
                    self.drag = DragState::Resizing {
                        handle,
                        original_bounds: wb,
                        originals,
                        recorded: false,
                    };
                    refresh_cursor(window, handle_cursor(handle));
                    cx.notify();
                    return;
                }
            }
        }

        // 3. Hit test elements (prefer non-label hits; resolve bound labels to container on single click).
        let raw_hit = self.scene.hit_test(world, tol);
        let hit = raw_hit.map(|id| {
            self.scene
                .get(id)
                .and_then(|e| e.container_id())
                .filter(|cid| self.scene.get(*cid).is_some())
                .unwrap_or(id)
        });

        let now = Instant::now();
        let is_double_click = self.last_click.is_some_and(|(t, pos, prev_hit)| {
            now.duration_since(t) <= Duration::from_millis(DOUBLE_CLICK_MS)
                && (f32::from(event.position.x - pos.x))
                    .hypot(f32::from(event.position.y - pos.y))
                    <= DOUBLE_CLICK_DIST_PX
                && prev_hit == hit
        });
        self.last_click = if is_double_click {
            None
        } else {
            Some((now, event.position, hit))
        };

        if is_double_click {
            match hit {
                Some(id) => {
                    if let Some(el) = self.scene.get(id) {
                        if el.is_text() {
                            self.begin_edit_existing_text(id, window, cx);
                            return;
                        } else if el.is_container() {
                            self.begin_edit_bound_label(id, window, cx);
                            return;
                        } else if el.is_card() {
                            self.begin_edit_note_card(id, window, cx);
                            return;
                        }
                    }
                }
                None => {
                    self.begin_new_text_at(world, window, cx);
                    return;
                }
            }
        }

        match hit {
            Some(id) => {
                if event.modifiers.shift {
                    if let Some(pos) = self.selection.iter().position(|s| *s == id) {
                        self.selection.remove(pos);
                    } else {
                        self.selection.push(id);
                    }
                } else if !self.selection.contains(&id) {
                    self.selection = vec![id];
                }
                self.sync_style_from_selection();
                self.drag = DragState::Moving {
                    last_world: world,
                    recorded: false,
                };
            }
            None => {
                let base_selection = if event.modifiers.shift {
                    self.selection.clone()
                } else {
                    self.selection.clear();
                    Vec::new()
                };
                self.drag = DragState::Marquee {
                    start: world,
                    current: world,
                    base_selection,
                };
            }
        }
        cx.notify();
    }

    pub(super) fn handle_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.last_mouse_pos = Some(event.position);
        self.pointer_velocity
            .record(event.position, Instant::now());
        if self.dragging_opacity {
            self.update_opacity_from_point(event.position, cx);
            return;
        }
        if self.selecting_text && self.editing.is_some() {
            if let Some(off) = self.char_index_for_screen(event.position, window)
                && let Some(ed) = self.editing.as_mut()
            {
                ed.session.set_caret(off, true);
                cx.notify();
            }
            return;
        }
        let origin = self.viewport_bounds.get().origin;
        let world = self.camera.screen_to_world(event.position, origin);

        match &mut self.drag {
            DragState::Idle => {
                // Update hover handle / point handle cursor feedback.
                let mut next_point = None;
                let mut next_handle = None;
                if self.tool == ActiveTool::Select && self.editing.is_none() {
                    if let Some((_, handles)) = self.selected_line_point_handles() {
                        for (target, rect) in handles {
                            if rect.dilate(px(3.0)).contains(&event.position) {
                                next_point = Some(target);
                                break;
                            }
                        }
                    }
                    if next_point.is_none()
                        && !self.selection.is_empty()
                        && self.selected_line_point_handles().is_none()
                        && let Some(wb) = self.selection_world_bounds()
                    {
                        let screen = self.world_bounds_to_screen(wb);
                        for (h, rect) in handle_rects(screen) {
                            if rect.dilate(px(4.0)).contains(&event.position) {
                                next_handle = Some(h);
                                break;
                            }
                        }
                    }
                }
                if next_point != self.hover_point || next_handle != self.hover_handle {
                    self.hover_point = next_point;
                    self.hover_handle = next_handle;
                    refresh_cursor(window, self.cursor_style());
                    cx.notify();
                }
            }
            DragState::Panning { last_screen, moved } => {
                let dx = event.position.x - last_screen.x;
                let dy = event.position.y - last_screen.y;
                if f32::from(dx).hypot(f32::from(dy)) > 2.0 {
                    *moved = true;
                }
                *last_screen = event.position;
                self.camera.pan_by_screen(dx, dy);
                refresh_cursor(window, CursorStyle::ClosedHand);
                cx.notify();
            }
            DragState::Drawing { start, seed } => {
                let start = *start;
                let seed = *seed;
                let tool = self.tool;
                let mut end = world;
                if event.modifiers.shift {
                    end = constrain_shift(tool, start, end);
                }
                let (start_binding, end_binding) = if matches!(tool, ActiveTool::Arrow | ActiveTool::Line) {
                    let sb = self.find_snap_target(start, None).map(|(_, _, b)| b);
                    let eb = if let Some((tid, snap_pt, b)) = self.find_snap_target(end, None) {
                        end = snap_pt;
                        self.hover_bind_target = Some((tid, snap_pt));
                        Some(b)
                    } else {
                        self.hover_bind_target = None;
                        None
                    };
                    (sb, eb)
                } else {
                    self.hover_bind_target = None;
                    (None, None)
                };
                self.draft = self.build_shape_draft(tool, start, end, seed, start_binding, end_binding);
                cx.notify();
            }
            DragState::Freedraw { collector, .. } => {
                let hw_p = latest_pen_sample().map(|s| f64::from(s.pressure));
                if collector.push_with_pressure(world, hw_p) {
                    self.update_freedraw_draft();
                    cx.notify();
                }
            }
            DragState::Moving {
                last_world,
                recorded,
            } => {
                let dx = world.x - last_world.x;
                let dy = world.y - last_world.y;
                if dx.abs() < 1e-6 && dy.abs() < 1e-6 {
                    return;
                }
                if !*recorded {
                    self.history.record(&self.scene);
                    *recorded = true;
                }
                *last_world = world;
                let mut moved_ids = self.selection.clone();
                // Move bound labels together with their containers.
                let extra_labels: Vec<ElementId> = self
                    .scene
                    .elements
                    .iter()
                    .filter(|e| {
                        e.container_id().is_some_and(|cid| moved_ids.contains(&cid))
                            && !moved_ids.contains(&e.id)
                    })
                    .map(|e| e.id)
                    .collect();
                moved_ids.extend(extra_labels);
                for id in &moved_ids {
                    if let Some(el) = self.scene.get_mut(*id) {
                        el.translate(dx, dy);
                    }
                }
                self.scene.sync_bindings_for(&moved_ids);
                cx.notify();
            }
            DragState::Resizing {
                handle,
                original_bounds,
                originals,
                recorded,
            } => {
                let handle = *handle;
                let orig_b = *original_bounds;
                if !*recorded {
                    self.history.record(&self.scene);
                    *recorded = true;
                }
                let next_b = handle.resize_bounds(orig_b, world);
                let sx = (next_b.w / orig_b.w.max(1.0)).max(0.05);
                let sy = (next_b.h / orig_b.h.max(1.0)).max(0.05);
                let (fx, fy) = handle.fraction();
                let pivot = WPoint::new(
                    orig_b.x + orig_b.w * (1.0 - fx),
                    orig_b.y + orig_b.h * (1.0 - fy),
                );
                let mut resized_ids = Vec::with_capacity(originals.len());
                for orig in originals.iter() {
                    let mut updated = orig.clone();
                    updated.rescale(sx, sy, pivot);
                    resized_ids.push(updated.id);
                    if let Some(slot) = self.scene.get_mut(updated.id) {
                        *slot = updated;
                    }
                }
                // Re-center bound labels on resized containers.
                for cid in &resized_ids {
                    if let Some(cb) = self.scene.get(*cid).map(|c| c.bounds)
                        && let Some(lid) = self.scene.bound_label_of(*cid)
                        && let Some(label) = self.scene.get_mut(lid)
                    {
                        let align = label.text_align();
                        place_label(&mut label.bounds, cb, align);
                    }
                }
                self.scene.sync_bindings_for(&resized_ids);
                cx.notify();
            }
            DragState::EditingPoint {
                element,
                original,
                target,
                recorded,
            } => {
                let elem_id = *element;
                let target = *target;
                let orig = original.clone();
                if !*recorded {
                    self.history.record(&self.scene);
                    *recorded = true;
                }
                let mut updated = orig;
                let mut snap_pt = world;
                let mut next_binding = None;
                let pt_count = updated.absolute_points().len();
                let is_start = matches!(target, PointTarget::Vertex(0));
                let is_end = matches!(target, PointTarget::Vertex(i) if i + 1 == pt_count);
                if is_start || is_end {
                    if let Some((tid, sp, b)) = self.find_snap_target(world, Some(elem_id)) {
                        snap_pt = sp;
                        next_binding = Some(b);
                        self.hover_bind_target = Some((tid, sp));
                    } else {
                        self.hover_bind_target = None;
                    }
                }
                match target {
                    PointTarget::Vertex(i) => {
                        updated.set_absolute_point(i, snap_pt);
                        if let ElementKind::Line {
                            start_binding,
                            end_binding,
                            ..
                        }
                        | ElementKind::Arrow {
                            start_binding,
                            end_binding,
                            ..
                        } = &mut updated.kind
                        {
                            if is_start {
                                *start_binding = next_binding;
                            } else if is_end {
                                *end_binding = next_binding;
                            }
                        }
                    }
                    PointTarget::Midpoint(seg) => {
                        updated.insert_absolute_point_after(seg, world);
                    }
                }
                if let Some(slot) = self.scene.get_mut(elem_id) {
                    *slot = updated;
                }
                cx.notify();
            }
            DragState::Marquee {
                start,
                current,
                base_selection,
            } => {
                *current = world;
                let rect = WBounds::from_corners(*start, *current);
                let mut sel = base_selection.clone();
                for id in self.scene.elements_in(&rect) {
                    if self.scene.get(id).and_then(|e| e.container_id()).is_some() {
                        continue;
                    }
                    if !sel.contains(&id) {
                        sel.push(id);
                    }
                }
                self.selection = sel;
                cx.notify();
            }
            DragState::Erasing { pending, trail } => {
                let prev = trail.last().copied().unwrap_or(world);
                trail.push(world);
                if trail.len() > 36 {
                    let excess = trail.len() - 36;
                    trail.drain(0..excess);
                }
                // Sample along the segment from previous cursor position to avoid skipping thin strokes.
                let tol = 8.0 / self.camera.zoom;
                let dist = prev.distance(world);
                let steps = ((dist / (tol * 0.75).max(1.0)).ceil() as usize).clamp(1, 24);
                let unmark = event.modifiers.alt;
                for s in 1..=steps {
                    let t = s as f64 / steps as f64;
                    let sample = WPoint::new(
                        prev.x + (world.x - prev.x) * t,
                        prev.y + (world.y - prev.y) * t,
                    );
                    if let Some(hit) = self.scene.hit_test(sample, tol) {
                        let resolved = self
                            .scene
                            .get(hit)
                            .and_then(|e| e.container_id())
                            .filter(|cid| self.scene.get(*cid).is_some())
                            .unwrap_or(hit);
                        if unmark {
                            pending.remove(&resolved);
                        } else {
                            pending.insert(resolved);
                        }
                    }
                }
                cx.notify();
            }
        }
    }

    pub(super) fn handle_mouse_up(
        &mut self,
        button: MouseButton,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dragging_opacity {
            self.finish_opacity_drag(cx);
            return;
        }
        if self.selecting_text {
            self.selecting_text = false;
            return;
        }
        let drag = std::mem::take(&mut self.drag);
        self.hover_bind_target = None;
        let mut mutated = false;
        let mut finished_drawing_tool = false;

        match drag {
            DragState::Idle => {}
            DragState::Panning { moved, .. } => {
                if button == MouseButton::Right && !moved {
                    let origin = self.viewport_bounds.get().origin;
                    let local = point(event.position.x - origin.x, event.position.y - origin.y);
                    let world = self.camera.screen_to_world(event.position, origin);
                    let tol = 7.0 / self.camera.zoom;
                    if let Some(hit) = self.scene.hit_test(world, tol) {
                        let resolved = self
                            .scene
                            .get(hit)
                            .and_then(|e| e.container_id())
                            .filter(|cid| self.scene.get(*cid).is_some())
                            .unwrap_or(hit);
                        if !self.selection.contains(&resolved) {
                            self.selection = vec![resolved];
                        }
                    }
                    self.context_menu = Some((local, world));
                }
            }
            DragState::Drawing { .. } => {
                if let Some(el) = self.draft.take() {
                    let valid = if el.is_point_based() {
                        el.bounds.w.hypot(el.bounds.h) >= 4.0
                    } else {
                        el.bounds.w >= 4.0 && el.bounds.h >= 4.0
                    };
                    if valid {
                        self.history.record(&self.scene);
                        let id = self.scene.add(el);
                        self.selection = vec![id];
                        mutated = true;
                        finished_drawing_tool = true;
                    }
                }
            }
            DragState::Freedraw { collector, seed } => {
                self.draft = None;
                let stroke = collector.finish();
                if !stroke.points.is_empty() {
                    self.history.record(&self.scene);
                    let mut el = Element::from_absolute_points(
                        |points| ElementKind::Freedraw {
                            points,
                            widths: stroke.widths,
                        },
                        stroke.points,
                        self.style.clone(),
                    );
                    el.seed = seed;
                    let id = self.scene.add(el);
                    if !self.tool_locked {
                        self.selection = vec![id];
                    }
                    mutated = true;
                }
            }
            DragState::Moving { recorded, .. }
            | DragState::Resizing { recorded, .. }
            | DragState::EditingPoint { recorded, .. } => {
                mutated = recorded;
            }
            DragState::Marquee { .. } => {
                self.sync_style_from_selection();
            }
            DragState::Erasing { pending, .. } => {
                if !pending.is_empty() {
                    self.history.record(&self.scene);
                    let ids: Vec<ElementId> = pending.into_iter().collect();
                    for id in ids {
                        self.remove_element_with_label(id);
                    }
                    mutated = true;
                }
            }
        }

        if finished_drawing_tool && !self.tool_locked {
            self.tool = ActiveTool::Select;
        }
        if mutated {
            self.emit_change(cx);
        }
        refresh_cursor(window, self.cursor_style());
        cx.notify();
    }

    pub(super) fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.note_card_editor.is_some() || self.link_dialog.is_some() {
            return;
        }
        if self.editing.is_some() {
            self.handle_editing_key_down(event, window, cx);
            return;
        }

        let mods = &event.keystroke.modifiers;
        if event.keystroke.key == "escape" && matches!(self.drag, DragState::Erasing { .. }) {
            // Abort eraser preview without deleting any pending elements.
            self.drag = DragState::Idle;
            refresh_cursor(window, self.cursor_style());
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if event.keystroke.key == "space" && !mods.control && !mods.alt && !mods.platform {
            self.space_pressed = true;
            refresh_cursor(window, self.cursor_style());
            cx.notify();
            return;
        }

        // Single-key tool switching when no modifier keys are held.
        // Switching tool while sweeping the eraser aborts pending erasures without deleting!
        if !mods.control && !mods.alt && !mods.platform && !mods.shift {
            if event.keystroke.key == "n" {
                if matches!(self.drag, DragState::Erasing { .. }) {
                    self.drag = DragState::Idle;
                }
                let center = self.viewport_center_world();
                cx.emit(CanvasEvent::RequestNotePicker {
                    world_pos: (center.x as f32, center.y as f32),
                });
                cx.stop_propagation();
                cx.notify();
                return;
            }
            let next_tool = match event.keystroke.key.as_str() {
                "h" => Some(ActiveTool::Hand),
                "v" => Some(ActiveTool::Select),
                "r" => Some(ActiveTool::Rectangle),
                "d" => Some(ActiveTool::Diamond),
                "o" => Some(ActiveTool::Ellipse),
                "a" => Some(ActiveTool::Arrow),
                "l" => Some(ActiveTool::Line),
                "p" => Some(ActiveTool::Pen),
                "t" => Some(ActiveTool::Text),
                "e" => Some(ActiveTool::Eraser),
                _ => None,
            };
            if let Some(tool) = next_tool {
                if matches!(self.drag, DragState::Erasing { .. }) {
                    self.drag = DragState::Idle;
                }
                self.set_tool(tool, window, cx);
                cx.stop_propagation();
            }
        }
    }

    pub(super) fn handle_key_up(
        &mut self,
        event: &KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "space" && self.space_pressed {
            self.space_pressed = false;
            refresh_cursor(window, self.cursor_style());
            cx.notify();
        }
    }

    fn handle_editing_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        let ctrl = mods.control || mods.platform;

        if key == "escape" || (key == "enter" && ctrl) {
            self.commit_text_edit(window, cx);
            cx.stop_propagation();
            return;
        }

        let Some(ed) = self.editing.as_mut() else {
            return;
        };

        if ctrl {
            match key {
                "a" => {
                    ed.session.select_all();
                    cx.stop_propagation();
                    cx.notify();
                }
                "c" => {
                    let sel = ed.session.selection();
                    if !sel.is_empty() {
                        let s = ed.session.rope.slice(sel).to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(s));
                    }
                    cx.stop_propagation();
                }
                "x" => {
                    let sel = ed.session.selection();
                    if !sel.is_empty() {
                        let s = ed.session.rope.slice(sel).to_string();
                        cx.write_to_clipboard(ClipboardItem::new_string(s));
                        ed.session.backspace();
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
                "v" => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(text) = item.text()
                    {
                        ed.session.insert(&text);
                        cx.notify();
                    }
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }

        match key {
            "backspace" => {
                ed.session.backspace();
                cx.stop_propagation();
                cx.notify();
            }
            "delete" => {
                ed.session.delete_forward();
                cx.stop_propagation();
                cx.notify();
            }
            "enter" => {
                ed.session.insert("\n");
                cx.stop_propagation();
                cx.notify();
            }
            "left" => {
                ed.session.move_left(mods.shift);
                cx.stop_propagation();
                cx.notify();
            }
            "right" => {
                ed.session.move_right(mods.shift);
                cx.stop_propagation();
                cx.notify();
            }
            "up" => {
                ed.session.move_vertical(-1, mods.shift);
                cx.stop_propagation();
                cx.notify();
            }
            "down" => {
                ed.session.move_vertical(1, mods.shift);
                cx.stop_propagation();
                cx.notify();
            }
            "home" => {
                ed.session.move_home(mods.shift);
                cx.stop_propagation();
                cx.notify();
            }
            "end" => {
                ed.session.move_end(mods.shift);
                cx.stop_propagation();
                cx.notify();
            }
            _ => {}
        }
    }

    // --- Helper builders -------------------------------------------------

    fn resolve_eraser_hit(&self, world: WPoint) -> Option<ElementId> {
        let tol = 8.0 / self.camera.zoom;
        let hit = self.scene.hit_test(world, tol)?;
        Some(
            self.scene
                .get(hit)
                .and_then(|e| e.container_id())
                .filter(|cid| self.scene.get(*cid).is_some())
                .unwrap_or(hit),
        )
    }

    fn find_snap_target(
        &self,
        world: WPoint,
        exclude: Option<ElementId>,
    ) -> Option<(ElementId, WPoint, EndpointBinding)> {
        let tol = 16.0 / self.camera.zoom;
        let tid = self.scene.hit_bindable(world, tol, exclude)?;
        let target = self.scene.get(tid)?;
        let (rel_x, rel_y) = target.nearest_boundary_anchor(world);
        let snap_pt = target.bounds.anchor_point(rel_x, rel_y);
        Some((
            tid,
            snap_pt,
            EndpointBinding {
                element_id: tid,
                rel_x,
                rel_y,
            },
        ))
    }

    fn build_shape_draft(
        &self,
        tool: ActiveTool,
        start: WPoint,
        end: WPoint,
        seed: u64,
        start_binding: Option<EndpointBinding>,
        end_binding: Option<EndpointBinding>,
    ) -> Option<Element> {
        let style = self.style.clone();
        let mut el = match tool {
            ActiveTool::Rectangle => {
                Element::new(ElementKind::Rectangle, WBounds::from_corners(start, end), style)
            }
            ActiveTool::Diamond => {
                Element::new(ElementKind::Diamond, WBounds::from_corners(start, end), style)
            }
            ActiveTool::Ellipse => {
                Element::new(ElementKind::Ellipse, WBounds::from_corners(start, end), style)
            }
            ActiveTool::Line => Element::from_absolute_points(
                |points| ElementKind::Line {
                    points,
                    start_binding,
                    end_binding,
                },
                vec![start, end],
                style,
            ),
            ActiveTool::Arrow => Element::from_absolute_points(
                |points| ElementKind::Arrow {
                    points,
                    end_arrowhead: true,
                    start_arrowhead: false,
                    start_binding,
                    end_binding,
                },
                vec![start, end],
                style,
            ),
            _ => return None,
        };
        el.seed = seed;
        Some(el)
    }

    fn update_freedraw_draft(&mut self) {
        let DragState::Freedraw { collector, seed } = &self.drag else {
            return;
        };
        let pts = collector.points().to_vec();
        let widths = collector.widths().to_vec();
        let seed = *seed;
        if pts.is_empty() {
            return;
        }
        let mut el = Element::from_absolute_points(
            |points| ElementKind::Freedraw { points, widths },
            pts,
            self.style.clone(),
        );
        el.seed = seed;
        self.draft = Some(el);
    }

    pub(super) fn begin_new_text_at(
        &mut self,
        world: WPoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.history.record(&self.scene);
        let mut style = self.style.clone();
        style.background = None;
        let el = Element::new_text(
            world,
            String::new(),
            self.font_size,
            self.font_family.clone(),
            self.text_align,
            style,
        );
        let id = self.scene.add(el);
        self.selection = vec![id];
        self.editing = Some(EditingState {
            element_id: id,
            container_id: None,
            session: TextEditSession::new(""),
            font_size: self.font_size,
            font_family: self.font_family.clone(),
            wrap_width: None,
            min_height: None,
            text_align: self.text_align,
            is_new: true,
        });
        if !self.tool_locked {
            self.tool = ActiveTool::Select;
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn begin_edit_existing_text(
        &mut self,
        id: ElementId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(el) = self.scene.get(id) else {
            return;
        };
        let ElementKind::Text {
            text,
            font_size,
            font_family,
            wrap_width,
            min_height,
            container_id,
            text_align,
            ..
        } = &el.kind
        else {
            return;
        };
        self.history.record(&self.scene);
        self.editing = Some(EditingState {
            element_id: id,
            container_id: *container_id,
            session: TextEditSession::new(text),
            font_size: *font_size,
            font_family: font_family.clone(),
            wrap_width: *wrap_width,
            min_height: *min_height,
            text_align: *text_align,
            is_new: false,
        });
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn begin_edit_bound_label(
        &mut self,
        container_id: ElementId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing_label) = self.scene.bound_label_of(container_id) {
            self.begin_edit_existing_text(existing_label, window, cx);
            return;
        }
        let Some(container) = self.scene.get(container_id).cloned() else {
            return;
        };
        self.history.record(&self.scene);
        let mut style = self.style.clone();
        style.background = None;
        let wrap_w = (container.bounds.w - 20.0).max(60.0);
        let mut label = Element::new_text(
            container.bounds.center(),
            String::new(),
            self.font_size,
            self.font_family.clone(),
            TextAlign::Center,
            style,
        );
        if let ElementKind::Text {
            container_id: cid,
            wrap_width,
            ..
        } = &mut label.kind
        {
            *cid = Some(container_id);
            *wrap_width = Some(wrap_w);
        }
        let label_id = self.scene.add(label);
        self.editing = Some(EditingState {
            element_id: label_id,
            container_id: Some(container_id),
            session: TextEditSession::new(""),
            font_size: self.font_size,
            font_family: self.font_family.clone(),
            wrap_width: Some(wrap_w),
            min_height: None,
            text_align: TextAlign::Center,
            is_new: true,
        });
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn commit_text_edit(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.selecting_text = false;
        let Some(ed) = self.editing.take() else {
            return;
        };
        let text = ed.session.text();
        if text.trim().is_empty() {
            self.scene.remove(ed.element_id);
            self.selection.retain(|id| *id != ed.element_id);
            if !ed.is_new {
                self.emit_change(cx);
            }
            cx.notify();
            return;
        }
        let font_cfg = self.canvas_font_config();
        let (mut w, h) = measure_text(
            &text,
            ed.font_size,
            ed.wrap_width,
            ed.min_height,
            &ed.font_family,
            &font_cfg,
            window,
        );
        if ed.container_id.is_none()
            && let Some(ww) = ed.wrap_width
        {
            w = ww.max(w);
        }
        let container_bounds = ed
            .container_id
            .and_then(|cid| self.scene.get(cid))
            .map(|c| c.bounds);
        if let Some(el) = self.scene.get_mut(ed.element_id) {
            if let ElementKind::Text {
                text: slot,
                font_size,
                font_family,
                text_align,
                ..
            } = &mut el.kind
            {
                *slot = text;
                *font_size = ed.font_size;
                *font_family = ed.font_family;
                *text_align = ed.text_align;
            }
            el.bounds.w = w.max(8.0);
            el.bounds.h = h.max(8.0);
            if let Some(cb) = container_bounds {
                place_label(&mut el.bounds, cb, ed.text_align);
            }
        }
        self.emit_change(cx);
        cx.notify();
    }
}

fn constrain_shift(tool: ActiveTool, start: WPoint, end: WPoint) -> WPoint {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    match tool {
        ActiveTool::Rectangle | ActiveTool::Diamond | ActiveTool::Ellipse => {
            let side = dx.abs().max(dy.abs());
            WPoint::new(
                start.x + side * if dx >= 0.0 { 1.0 } else { -1.0 },
                start.y + side * if dy >= 0.0 { 1.0 } else { -1.0 },
            )
        }
        ActiveTool::Line | ActiveTool::Arrow => {
            // Snap to 15-degree increments.
            let len = dx.hypot(dy);
            let angle = dy.atan2(dx);
            let step = std::f64::consts::PI / 12.0;
            let snapped = (angle / step).round() * step;
            WPoint::new(start.x + len * snapped.cos(), start.y + len * snapped.sin())
        }
        _ => end,
    }
}

fn handle_cursor(handle: folio_canvas::render::Handle) -> CursorStyle {
    use folio_canvas::render::Handle;
    match handle {
        Handle::Nw | Handle::Se => CursorStyle::ResizeUpLeftDownRight,
        Handle::Ne | Handle::Sw => CursorStyle::ResizeUpRightDownLeft,
        Handle::N | Handle::S => CursorStyle::ResizeUpDown,
        Handle::E | Handle::W => CursorStyle::ResizeLeftRight,
    }
}

fn word_bounds_at(text: &str, char_off: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    if n == 0 {
        return (0, 0);
    }
    let idx = char_off.min(n - 1);
    let kind = |c: char| -> u8 {
        if c.is_whitespace() {
            0
        } else if c.is_ascii_alphanumeric() || c == '_' {
            1
        } else if c.is_alphanumeric() {
            2
        } else {
            3
        }
    };
    let target = kind(chars[idx]);
    let mut start = idx;
    while start > 0 && kind(chars[start - 1]) == target {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < n && kind(chars[end]) == target {
        end += 1;
    }
    (start, end)
}
