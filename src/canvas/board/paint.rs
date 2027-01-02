//! GPUI canvas painting pipeline: dot grid, images, rough paths, eraser preview trail,
//! shaped text, IME inline editing overlay, selection handles, and arrow snap halos.

use std::sync::Arc;

use folio_canvas::render::rough::{
    ReadyPath, color_u32, paint_colored, world_geometry,
};
use folio_canvas::render::{ShapedTextLine, handle_rects, point_handle_rects};
use folio_canvas::{
    DragState, Element, ElementKind, LineType, PointTarget, TextAlign, WBounds, WPoint,
};
use gpui::{
    AnyElement, BorderStyle, Bounds, Hsla, ObjectFit, PaintQuad, PathBuilder, Pixels, Point, StyledImage, Window, fill,
    outline, point, px, quad, size,
};
use gpui_kit::*;

use crate::theme::palette as active_palette;

use super::{CanvasPane, EditingState};

const ERASER_PREVIEW_OPACITY: f32 = 0.22;

pub(super) struct TextPaintItem {
    pub(super) lines: Arc<Vec<ShapedTextLine>>,
    pub(super) line_offsets: Vec<Pixels>,
    pub(super) origin: Point<Pixels>,
    pub(super) line_height: Pixels,
    pub(super) bounds: Bounds<Pixels>,
    pub(super) background: Option<Hsla>,
}

pub(super) struct EditingPaint {
    pub(super) item: TextPaintItem,
    pub(super) frame_quad: Option<PaintQuad>,
    pub(super) selection_quads: Vec<PaintQuad>,
    pub(super) marked_quads: Vec<PaintQuad>,
    pub(super) caret_quad: Option<PaintQuad>,
}

pub(super) enum BoardItem {
    Paths(Vec<ReadyPath>),
    Text(TextPaintItem),
    Layer(AnyElement),
}

impl BoardItem {
    fn layer(child: AnyElement) -> Self {
        // Absolute card, image and badge offsets are relative to the board viewport.
        Self::Layer(div().relative().size_full().child(child).into_any_element())
    }
}

pub(super) struct BoardPaint {
    pub(super) background: PaintQuad,
    pub(super) grid: Vec<ReadyPath>,
    pub(super) items: Vec<BoardItem>,
    pub(super) editing: Option<EditingPaint>,
    pub(super) snap_halo: Option<PaintQuad>,
    pub(super) selection_outline: Option<PaintQuad>,
    pub(super) handles: Vec<PaintQuad>,
    pub(super) marquee: Option<PaintQuad>,
    pub(super) eraser_trail: Option<ReadyPath>,
    pub(super) eraser_dot: Option<PaintQuad>,
}

pub(super) fn line_offsets(
    lines: &[ShapedTextLine],
    box_width: Pixels,
    align: TextAlign,
) -> Vec<Pixels> {
    lines
        .iter()
        .map(|l| {
            let slack = (box_width - l.width).max(px(0.0));
            match align {
                TextAlign::Left => px(0.0),
                TextAlign::Center => slack / 2.0,
                TextAlign::Right => slack,
            }
        })
        .collect()
}

pub(super) fn place_label(label: &mut WBounds, container: WBounds, align: TextAlign) {
    let pad = 10.0;
    label.y = container.y + (container.h - label.h) / 2.0;
    label.x = match align {
        TextAlign::Left => container.x + pad,
        TextAlign::Center => container.x + (container.w - label.w) / 2.0,
        TextAlign::Right => container.right() - pad - label.w,
    };
}

pub(super) fn paint_text_item(item: &TextPaintItem, window: &mut Window, cx: &mut App) {
    if let Some(bg) = item.background {
        window.paint_quad(fill(item.bounds, bg));
    }
    for (i, line) in item.lines.iter().enumerate() {
        let pos = point(
            item.origin.x + item.line_offsets[i],
            item.origin.y + item.line_height * i as f32,
        );
        let _ = line
            .line
            .paint(pos, item.line_height, gpui::TextAlign::Left, None, window, cx);
    }
}

impl CanvasPane {
    pub(super) fn world_bounds_to_screen(&self, b: WBounds) -> Bounds<Pixels> {
        let origin = self.viewport_bounds.get().origin;
        let tl = self.camera.world_to_screen(WPoint::new(b.x, b.y), origin);
        Bounds {
            origin: tl,
            size: size(self.camera.scale(b.w), self.camera.scale(b.h)),
        }
    }

    pub(super) fn selection_world_bounds(&self) -> Option<WBounds> {
        self.selection.iter().filter_map(|id| self.scene.get(*id))
            .map(|el| el.bounds)
            .reduce(|a, b| a.union(&b))
    }

    pub(super) fn selected_line_point_handles(
        &self,
    ) -> Option<(folio_canvas::ElementId, Vec<(PointTarget, Bounds<Pixels>)>)> {
        if self.selection.len() != 1 {
            return None;
        }
        let el = self.scene.get(self.selection[0])?;
        if !matches!(el.kind, ElementKind::Line { .. } | ElementKind::Arrow { .. }) {
            return None;
        }
        let origin = self.viewport_bounds.get().origin;
        let screen_pts: Vec<Point<Pixels>> = el
            .absolute_points()
            .into_iter()
            .map(|p| self.camera.world_to_screen(p, origin))
            .collect();
        let curved = el.style.line_type == LineType::Curved;
        Some((el.id, point_handle_rects(&screen_pts, curved)))
    }

    pub(super) fn effective_stroke_u32(&self, el: &Element, is_dark: bool) -> u32 {
        el.effective_stroke(is_dark, self.canvas_background)
    }

    pub(super) fn is_pending_erase(&self, el: &Element) -> bool {
        let DragState::Erasing { pending, .. } = &self.drag else {
            return false;
        };
        pending.contains(&el.container_id().unwrap_or(el.id))
    }

    pub(super) fn build_paint(&self, viewport: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) -> BoardPaint {
        let palette = active_palette();
        let is_dark = palette.is_dark();
        let font_cfg = self.canvas_font_config();
        let origin = viewport.origin;
        let margin = px(120.0);
        let view_world_tl = self.camera.screen_to_world(
            point(viewport.origin.x - margin, viewport.origin.y - margin),
            origin,
        );
        let view_world_br = self.camera.screen_to_world(
            point(
                viewport.origin.x + viewport.size.width + margin,
                viewport.origin.y + viewport.size.height + margin,
            ),
            origin,
        );
        let view_world = WBounds::from_corners(view_world_tl, view_world_br);

        let bg_hsla: Hsla = self
            .canvas_background
            .map(|c| color_u32(c, 1.0))
            .unwrap_or_else(|| palette.island_canvas().into());
        let background = fill(viewport, bg_hsla);

        let grid = if self.show_grid {
            let grid_color: Hsla = Hsla::from(gpui_kit::rgb(palette.muted))
                .alpha(if is_dark { 0.24 } else { 0.30 });
            self.grid_cache.paths(&self.camera, viewport, grid_color)
        } else {
            Vec::new()
        };

        let editing_id = self.editing.as_ref().map(|e| e.element_id);
        let mut items = Vec::new();
        let zoom = self.camera.zoom as f32;

        let canvas_dir = self
            .file_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));

        for el in self.scene.elements() {
            if !el.bounds.inflate(40.0, 40.0).intersects(&view_world) {
                continue;
            }
            if Some(el.id) == editing_id {
                continue;
            }
            let pending_erase = self.is_pending_erase(el);
            let opacity_scale = if pending_erase {
                ERASER_PREVIEW_OPACITY
            } else {
                1.0
            };
            match &el.kind {
                ElementKind::NoteCard { anchor, note, file } => {
                    items.push(BoardItem::layer(self.render_single_note_card(
                        el, anchor, note.as_deref(), file.as_deref(), zoom, palette, cx,
                    )));
                }
                ElementKind::LinkCard { url, title, note } => {
                    items.push(BoardItem::layer(self.render_single_link_card(
                        el, url, title.as_deref(), note.as_deref(), zoom, palette, cx,
                    )));
                }
                ElementKind::Text {
                    text, font_size, ..
                } => {
                    let stroke = self.effective_stroke_u32(el, is_dark);
                    let eff_op = (el.style.opacity * opacity_scale).clamp(0.0, 1.0);
                    let color = color_u32(stroke, eff_op);
                    let bg = el.style.background.map(|c| color_u32(c, eff_op));
                    let screen_origin = self
                        .camera
                        .world_to_screen(WPoint::new(el.bounds.x, el.bounds.y), origin);
                    let top = viewport.origin.y - screen_origin.y;
                    let shaped = self.text_cache.shaped_in_view(
                        text,
                        *font_size,
                        el.font_family(),
                        &font_cfg,
                        el.wrap_width(),
                        color,
                        &self.camera,
                        window,
                        Some(top..top + viewport.size.height),
                    );
                    let screen_bounds = Bounds {
                        origin: screen_origin,
                        size: size(
                            self.camera.scale(el.bounds.w.max(1.0)),
                            self.camera.scale(el.bounds.h.max(1.0)),
                        ),
                    };
                    let offsets =
                        line_offsets(&shaped.lines, screen_bounds.size.width, el.text_align());
                    items.push(BoardItem::Text(TextPaintItem {
                        lines: shaped.lines,
                        line_offsets: offsets,
                        origin: point(screen_origin.x, screen_origin.y + shaped.line_height * shaped.first_line as f32),
                        line_height: shaped.line_height,
                        bounds: screen_bounds,
                        background: bg,
                    }));
                }
                ElementKind::Image { asset } => {
                    if let Some(img) = self.image_cache.load(canvas_dir, asset) {
                        let bounds = self.world_bounds_to_screen(el.bounds);
                        items.push(BoardItem::layer(gpui::img(img)
                            .absolute()
                            .left(bounds.origin.x - origin.x)
                            .top(bounds.origin.y - origin.y)
                            .w(bounds.size.width)
                            .h(bounds.size.height)
                            .object_fit(ObjectFit::Fill)
                            .opacity((el.style.opacity * opacity_scale).clamp(0.0, 1.0))
                            .into_any_element()));
                    }
                }
                _ => {
                    let stroke = self.effective_stroke_u32(el, is_dark);
                    let (_, paths) = self.render_cache.paths(el, &self.camera, origin, opacity_scale, stroke);
                    items.push(BoardItem::Paths(paths));
                }
            }
            if let Some(link) = &el.link {
                items.push(BoardItem::layer(self.render_element_link_badge(el, link, palette, cx)));
            }
        }

        // Live draft while drawing shapes, lines, arrows, or freedraw strokes.
        if let Some(draft) = &self.draft {
            let stroke = self.effective_stroke_u32(draft, is_dark);
            if let DragState::Freedraw { ribbon, sampled, .. } = &self.drag {
                if matches!(sampled, folio_canvas::render::rough::WorldGeom::Sampled(_)) {
                    items.push(BoardItem::Paths(paint_colored(sampled, draft, &self.camera,
                        origin, 1., stroke)));
                } else if !draft.style.stroke_none {
                    let color = color_u32(stroke, draft.style.opacity);
                    let path = folio_canvas::render::rough::paint_outline(
                        ribbon.contour(), &self.camera, origin, color);
                    items.push(BoardItem::Paths(path.into_iter().collect()));
                }
            } else {
                items.push(BoardItem::Paths(paint_colored(&world_geometry(draft), draft,
                    &self.camera, origin, 1., stroke)));
            }
        }

        // Eraser trail + cursor dot (Excalidraw-style visual preview while sweeping).
        let (eraser_trail, eraser_dot) = if let DragState::Erasing { trail, .. } = &self.drag {
            let trail_col: Hsla = Hsla::from(gpui_kit::rgb(palette.muted)).alpha(0.32);
            let trail_path = if trail.len() >= 2 {
                let mut builder = PathBuilder::stroke(px(4.0));
                builder.move_to(self.camera.world_to_screen(trail[0], origin));
                for p in trail.iter().skip(1) {
                    builder.line_to(self.camera.world_to_screen(*p, origin));
                }
                builder.build().ok().map(|path| ReadyPath {
                    path,
                    color: trail_col.into(),
                })
            } else {
                None
            };
            let dot = trail.last().map(|&last| {
                let sp = self.camera.world_to_screen(last, origin);
                let r = px(6.0);
                quad(
                    Bounds {
                        origin: point(sp.x - r, sp.y - r),
                        size: size(r * 2.0, r * 2.0),
                    },
                    r,
                    Hsla::from(gpui_kit::rgb(palette.muted)).alpha(0.55),
                    px(1.0),
                    Hsla::from(gpui_kit::rgb(palette.muted)).alpha(0.75),
                    BorderStyle::Solid,
                )
            });
            (trail_path, dot)
        } else {
            (None, None)
        };

        let sel_color: Hsla = gpui_kit::rgb(palette.accent).into();

        // Snap halo when an arrow/line endpoint approaches a bindable shape or card.
        let snap_halo = self.hover_bind_target.map(|(_, wp)| {
            let sp = self.camera.world_to_screen(wp, origin);
            let r = px(6.0);
            quad(
                Bounds {
                    origin: point(sp.x - r, sp.y - r),
                    size: size(r * 2.0, r * 2.0),
                },
                r,
                sel_color.alpha(0.22),
                px(1.5),
                sel_color,
                BorderStyle::Solid,
            )
        });

        // Selection box + resize handles + line/arrow vertex & midpoint handles.
        let mut selection_outline = None;
        let mut handle_quads = Vec::new();
        if !self.selection.is_empty()
            && self.editing.is_none()
            && self.sticky_card_editor.is_none()
        {
            if let Some(wb) = self.selection_world_bounds() {
                let mut screen = self.world_bounds_to_screen(wb);
                let pad_world = self
                    .selection
                    .iter()
                    .filter_map(|id| self.scene.get(*id))
                    .map(|el| {
                        if el.is_card() {
                            2.0
                        } else {
                            f64::from(el.style.roughness) + el.style.stroke_width * 0.5
                        }
                    })
                    .fold(1.0f64, f64::max);
                let pad = self.camera.scale(pad_world).max(px(2.0));
                screen = Bounds {
                    origin: point(screen.origin.x - pad, screen.origin.y - pad),
                    size: size(
                        screen.size.width + pad * 2.0,
                        screen.size.height + pad * 2.0,
                    ),
                };

                let dragging_point = matches!(self.drag, DragState::EditingPoint { .. });
                let single_line = self.selected_line_point_handles();
                if !dragging_point && single_line.is_none() {
                    selection_outline = Some(outline(screen, sel_color, BorderStyle::Solid));
                    for (_, rect) in handle_rects(screen) {
                        handle_quads.push(quad(
                            rect,
                            px(2.0),
                            color_u32(0xffffff, 1.0),
                            px(1.2),
                            sel_color,
                            BorderStyle::Solid,
                        ));
                    }
                }
                if let Some((_, handles)) = single_line {
                    let active = match &self.drag {
                        DragState::EditingPoint { target, .. } => Some(match target {
                            PointTarget::Midpoint(seg) => PointTarget::Vertex(seg + 1),
                            t => *t,
                        }),
                        _ => self.hover_point,
                    };
                    let white = color_u32(0xffffff, 1.0);
                    for (target, rect) in handles.into_iter().rev() {
                        let is_active = active == Some(target);
                        let q = match target {
                            PointTarget::Vertex(_) => quad(
                                rect,
                                px(2.0),
                                if is_active { sel_color } else { white },
                                px(1.2),
                                sel_color,
                                BorderStyle::Solid,
                            ),
                            PointTarget::Midpoint(_) => quad(
                                rect,
                                px(3.0),
                                if is_active {
                                    sel_color
                                } else {
                                    sel_color.alpha(0.45)
                                },
                                px(1.0),
                                sel_color,
                                BorderStyle::Solid,
                            ),
                        };
                        handle_quads.push(q);
                    }
                }
            }
        }

        let marquee = if let DragState::Marquee { start, current, .. } = &self.drag {
            let b = WBounds::from_corners(*start, *current);
            let screen = self.world_bounds_to_screen(b);
            Some(quad(
                screen,
                px(2.0),
                sel_color.alpha(0.08),
                px(1.0),
                sel_color.alpha(0.65),
                BorderStyle::Solid,
            ))
        } else {
            None
        };

        let editing = self.build_editing_paint(window, is_dark, sel_color);

        BoardPaint {
            background,
            grid,
            items,
            editing,
            snap_halo,
            selection_outline,
            handles: handle_quads,
            marquee,
            eraser_trail,
            eraser_dot,
        }
    }

    pub(super) fn editing_origin(
        &self,
        el: &Element,
        ed: &EditingState,
        live_size: Option<(Pixels, Pixels)>,
    ) -> Point<Pixels> {
        let origin = self.viewport_bounds.get().origin;
        if let Some(cid) = ed.container_id
            && let Some(container) = self.scene.get(cid)
            && let Some((cw, ch)) = live_size
        {
            let cb = self.world_bounds_to_screen(container.bounds);
            let pad = self.camera.scale(10.0);
            let y = cb.origin.y + (cb.size.height - ch) * 0.5;
            let x = match ed.text_align {
                TextAlign::Left => cb.origin.x + pad,
                TextAlign::Center => cb.origin.x + (cb.size.width - cw) * 0.5,
                TextAlign::Right => cb.origin.x + cb.size.width - pad - cw,
            };
            return point(x, y);
        }
        self.camera
            .world_to_screen(WPoint::new(el.bounds.x, el.bounds.y), origin)
    }

    pub(super) fn editing_box_width(&self, ed: &EditingState, lines: &[ShapedTextLine]) -> Pixels {
        let content_w = lines.iter().map(|l| l.width).fold(px(0.0), |a, b| a.max(b));
        if ed.container_id.is_none()
            && let Some(ww) = ed.wrap_width
        {
            return self.camera.scale(ww).max(content_w);
        }
        content_w
    }

    pub(super) fn caret_screen_rect(
        &self,
        el: &Element,
        ed: &EditingState,
        char_off: usize,
        window: &Window,
    ) -> Option<(Point<Pixels>, Pixels)> {
        let palette = active_palette();
        let font_cfg = self.canvas_font_config();
        let text = ed.session.text();
        let color = color_u32(
            self.effective_stroke_u32(el, palette.is_dark()),
            el.style.opacity,
        );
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

        let byte_off = folio_canvas::text::char_to_byte(&ed.session.rope, char_off);
        let (mut line_idx, mut x_off) = (0usize, px(0.0));
        for (i, line) in shaped.lines.iter().enumerate() {
            if byte_off >= line.byte_range.start && byte_off <= line.byte_range.end {
                line_idx = i;
                x_off = line
                    .line
                    .x_for_index((byte_off - line.byte_range.start).min(line.byte_range.len()));
                break;
            }
            if byte_off > line.byte_range.end {
                line_idx = i;
                x_off = line.width;
            }
        }
        Some((
            point(
                origin.x + offsets[line_idx] + x_off,
                origin.y + shaped.line_height * line_idx as f32,
            ),
            shaped.line_height,
        ))
    }

    fn build_editing_paint(
        &self,
        window: &Window,
        is_dark: bool,
        sel_color: Hsla,
    ) -> Option<EditingPaint> {
        let ed = self.editing.as_ref()?;
        let el = self.scene.get(ed.element_id)?;
        let font_cfg = self.canvas_font_config();
        let text = ed.session.text();
        let stroke = self.effective_stroke_u32(el, is_dark);
        let color = color_u32(stroke, el.style.opacity);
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
        let lines = shaped.lines;
        let line_height = shaped.line_height;
        let content_w = lines.iter().map(|l| l.width).fold(px(0.0), |a, b| a.max(b));
        let mut content_h = line_height * lines.len().max(1) as f32;
        if let Some(mh) = ed.min_height {
            content_h = content_h.max(self.camera.scale(mh));
        }
        let origin = self.editing_origin(el, ed, Some((content_w, content_h)));
        let box_w = self.editing_box_width(ed, &lines);
        let offsets = line_offsets(&lines, box_w, ed.text_align);

        let mut selection_quads = Vec::new();
        let sel = ed.session.selection();
        if !sel.is_empty() {
            let start_byte = ed.session.rope.char_to_byte(sel.start);
            let end_byte = ed.session.rope.char_to_byte(sel.end);
            for (i, line) in lines.iter().enumerate() {
                let overlap_start = start_byte.max(line.byte_range.start);
                let overlap_end = end_byte.min(line.byte_range.end);
                if overlap_start < overlap_end {
                    let x0 = line.line.x_for_index(
                        (overlap_start - line.byte_range.start).min(line.byte_range.len()),
                    );
                    let x1 = line.line.x_for_index(
                        (overlap_end - line.byte_range.start).min(line.byte_range.len()),
                    );
                    if x1 > x0 {
                        selection_quads.push(fill(
                            Bounds {
                                origin: point(
                                    origin.x + offsets[i] + x0,
                                    origin.y + line_height * i as f32,
                                ),
                                size: size(x1 - x0, line_height),
                            },
                            sel_color.alpha(0.32),
                        ));
                    }
                }
            }
        }

        let mut marked_quads = Vec::new();
        if let Some(marked) = &ed.session.marked {
            let start_byte = ed.session.rope.char_to_byte(marked.start);
            let end_byte = ed.session.rope.char_to_byte(marked.end);
            for (i, line) in lines.iter().enumerate() {
                let overlap_start = start_byte.max(line.byte_range.start);
                let overlap_end = end_byte.min(line.byte_range.end);
                if overlap_start <= overlap_end && marked.end > marked.start {
                    let x0 = line.line.x_for_index(
                        (overlap_start - line.byte_range.start).min(line.byte_range.len()),
                    );
                    let x1 = line.line.x_for_index(
                        (overlap_end - line.byte_range.start).min(line.byte_range.len()),
                    );
                    marked_quads.push(fill(
                        Bounds {
                            origin: point(
                                origin.x + offsets[i] + x0,
                                origin.y + line_height * (i as f32 + 1.0) - px(2.0),
                            ),
                            size: size((x1 - x0).max(px(2.0)), px(1.5)),
                        },
                        sel_color,
                    ));
                }
            }
        }

        let caret_quad = if sel.is_empty() {
            self.caret_screen_rect(el, ed, sel.start, window)
                .map(|(pos, lh)| {
                    fill(
                        Bounds {
                            origin: pos,
                            size: size(px(1.5), lh),
                        },
                        color,
                    )
                })
        } else {
            None
        };

        let text_bounds = Bounds {
            origin,
            size: size(box_w.max(px(16.0)), content_h.max(line_height)),
        };
        let pad = px(4.0);
        let frame_quad = ed.container_id.is_none().then(|| {
            outline(
                Bounds {
                    origin: point(origin.x - pad, origin.y - pad),
                    size: size(
                        text_bounds.size.width + pad * 2.0,
                        text_bounds.size.height + pad * 2.0,
                    ),
                },
                sel_color,
                BorderStyle::Dashed,
            )
        });

        Some(EditingPaint {
            item: TextPaintItem {
                lines,
                line_offsets: offsets,
                origin,
                line_height,
                bounds: text_bounds,
                background: el.style.background.map(|c| color_u32(c, el.style.opacity)),
            },
            frame_quad,
            selection_quads,
            marked_quads,
            caret_quad,
        })
    }
}
