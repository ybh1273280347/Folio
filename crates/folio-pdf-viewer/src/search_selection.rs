//! PDF text highlight management, drag selection, silhouette painting, full-text search,
//! and lazy per-page text layer extraction.

use super::*;

pub(super) fn rects_overlap(a: NormRect, b: NormRect) -> bool {
    let ox = a.right().min(b.right()) - a.x.max(b.x);
    let oy = a.bottom().min(b.bottom()) - a.y.max(b.y);
    ox > 0.0005 && oy > 0.0005
}

/// The normalized rect spanned by two drag endpoints, in either direction.
/// (`markup` feature.)
pub(super) fn norm_rect_between(a: NormPoint, b: NormPoint) -> NormRect {
    NormRect {
        x: a.x.min(b.x),
        y: a.y.min(b.y),
        w: (a.x - b.x).abs(),
        h: (a.y - b.y).abs(),
    }
}

/// In-progress pointer drag selection state (with column & line stickiness).
#[derive(Clone, Copy, Debug)]
pub(super) struct DragSelection {
    pub(super) page: usize,
    pub(super) start_pt: NormPoint,
    pub(super) current_pt: NormPoint,
    pub(super) start_screen: gpui::Point<gpui::Pixels>,
    pub(super) current_screen: gpui::Point<gpui::Pixels>,
    pub(super) anchor_run: Option<usize>,
    pub(super) focus_run: Option<usize>,
    pub(super) preferred_block: Option<usize>,
    pub(super) previous_line: Option<usize>,
}

/// A completed text or box selection, ready for copy or markup actions.
#[derive(Clone, Copy, Debug)]
pub(super) struct TextSelection {
    pub(super) page: usize,
    pub(super) start_pt: NormPoint,
    pub(super) end_pt: NormPoint,
    pub(super) is_box: bool,
    pub(super) run_range: Option<(usize, usize)>,
}

/// Paint closed rounded silhouette contours onto a GPUI `Window` via `PathBuilder`.
pub(super) fn paint_silhouette_contours(
    origin: gpui::Point<gpui::Pixels>,
    contours: &[SilhouetteContour],
    fill: Hsla,
    stroke: Option<Hsla>,
    window: &mut Window,
) {
    if contours.is_empty() {
        return;
    }
    let to_pt = |p: (f32, f32)| point(origin.x + px(p.0), origin.y + px(p.1));
    let append_contours = |builder: &mut PathBuilder| {
        for contour in contours {
            let Some(first) = contour.corners.first() else {
                continue;
            };
            builder.move_to(to_pt(first.before));
            for c in &contour.corners {
                let p0 = c.before;
                let ctrl = c.vertex;
                let p2 = c.after;
                builder.line_to(to_pt(p0));
                // Exact quadratic Bezier (p0, ctrl, p2) -> cubic Bezier (p0, c1, c2, p2).
                let c1 = (
                    p0.0 + (ctrl.0 - p0.0) * (2.0 / 3.0),
                    p0.1 + (ctrl.1 - p0.1) * (2.0 / 3.0),
                );
                let c2 = (
                    p2.0 + (ctrl.0 - p2.0) * (2.0 / 3.0),
                    p2.1 + (ctrl.1 - p2.1) * (2.0 / 3.0),
                );
                builder.cubic_bezier_to(to_pt(p2), to_pt(c1), to_pt(c2));
            }
            builder.close();
        }
    };
    if fill.a > 0.0 {
        let mut fill_builder = PathBuilder::fill();
        append_contours(&mut fill_builder);
        if let Ok(path) = fill_builder.build() {
            window.paint_path(path, fill);
        }
    }
    if let Some(stroke_color) = stroke
        && stroke_color.a > 0.0
    {
        let mut stroke_builder = PathBuilder::stroke(px(1.25));
        append_contours(&mut stroke_builder);
        if let Ok(path) = stroke_builder.build() {
            window.paint_path(path, stroke_color);
        }
    }
}

impl PdfView {
    pub fn set_highlights(&mut self, highlights: Vec<Highlight>, cx: &mut Context<Self>) {
        self.highlights.clear();
        self.contours.clear();
        for h in highlights {
            self.highlights.entry(h.page).or_default().push(h);
        }
        cx.notify();
    }

    /// Subtract `erase_rects` from a stored highlight on `page` using the page's text runs.
    pub fn subtract_highlight_range(
        &self,
        page: usize,
        quote: &str,
        occurrence: usize,
        rects: &[NormRect],
        erase_rects: &[NormRect],
    ) -> Option<Vec<Selection>> {
        match self.page_text.get(&page) {
            Some(TextSlot::Ready(text)) => {
                text.subtract_selection(quote, occurrence, rects, erase_rects)
            }
            _ => None,
        }
    }

    pub(super) fn resolve_selection(
        &self,
        sel: TextSelection,
        page_w: f32,
        page_h: f32,
    ) -> Option<(Selection, Vec<NormRect>)> {
        let Some(TextSlot::Ready(pt)) = self.page_text.get(&sel.page) else {
            return None;
        };
        if sel.is_box {
            let s = pt.select_in_rect(norm_rect_between(sel.start_pt, sel.end_pt))?;
            let obstacles = pt.obstacles_around(&s.rects);
            return Some((s, obstacles));
        }
        if let Some((a_run, f_run)) = sel.run_range {
            return pt.select_range_with_obstacles(a_run, f_run, page_w, page_h);
        }
        let c0 = pt.resolve_caret(sel.start_pt, None, None)?;
        let c1 = pt.resolve_caret(sel.end_pt, Some(c0.block_id), Some(c0.line_id))?;
        pt.select_range_with_obstacles(c0.run_index, c1.run_index, page_w, page_h)
    }

    /// Toggle highlight on the active drag/box selection (Ctrl+Shift+H):
    /// clears overlapping highlights if any exist, otherwise applies the active color.
    pub fn toggle_highlight_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(sel) = self.text_sel else {
            return false;
        };
        let pg = sel.page;
        let is_box = sel.is_box;
        let box_rect = norm_rect_between(sel.start_pt, sel.end_pt);
        let (pw, ph) = self.dims.get(pg).copied().unwrap_or((612.0, 792.0));
        let selection = self.resolve_selection(sel, pw, ph).map(|(s, _)| s);
        let erase_rects = selection.map_or_else(
            || if is_box { vec![box_rect] } else { Vec::new() },
            |s| s.rects,
        );
        if erase_rects.is_empty() {
            return false;
        }
        let overlaps_existing = self.highlights.get(&pg).into_iter().flatten().any(|h| {
            if h.page != pg || h.color.a <= 0.0 {
                return false;
            }
            let target_rects: Vec<NormRect> = if let Some(reg) = h.region {
                vec![reg]
            } else if !h.rects.is_empty() {
                h.rects.clone()
            } else if let Some(TextSlot::Ready(text)) = self.page_text.get(&pg) {
                text.locate(&h.quote, h.occurrence)
            } else {
                Vec::new()
            };
            target_rects
                .iter()
                .any(|tr| erase_rects.iter().any(|er| rects_overlap(*tr, *er)))
        });

        self.text_sel = None;
        self.palette_open = false;
        if overlaps_existing {
            cx.emit(PdfEvent::ClearHighlights {
                page: pg,
                erase_rects,
                box_rect: is_box.then_some(box_rect),
            });
            cx.notify();
        } else {
            let color = self.active_color_name();
            self.create_from_selection(sel, color, false, window, cx);
        }
        true
    }

    pub(super) fn extract_selected_text(&self, sel: TextSelection) -> Option<String> {
        let Some(TextSlot::Ready(pt)) = self.page_text.get(&sel.page) else {
            return None;
        };
        if sel.is_box {
            pt.selected_text_in_rect(norm_rect_between(sel.start_pt, sel.end_pt))
        } else if let Some((a_run, f_run)) = sel.run_range {
            pt.selected_text_range(a_run, f_run)
        } else {
            pt.selected_text(sel.start_pt, sel.end_pt)
        }
    }

    /// Create a highlight/annotation from a completed [`TextSelection`].
    /// When `sel.is_box` is true, extracts effective content inside the dragged rectangle
    /// via `PageText::select_in_rect` (and falls back to the rectangular box region if
    /// no text glyphs exist inside the rectangle).
    pub(super) fn create_from_selection(
        &mut self,
        sel: TextSelection,
        color_name: SharedString,
        open_comment: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pg = sel.page;
        let is_box = sel.is_box;
        let comment_anchor = open_comment.then(|| window.mouse_position());

        if is_box {
            let region = norm_rect_between(sel.start_pt, sel.end_pt);
            let parsed = match self.page_text.get(&pg) {
                Some(TextSlot::Ready(pt)) => pt.select_in_rect(region),
                _ => None,
            };
            let (quote, occurrence, rects) = match parsed {
                Some(s) => (s.quote, s.occurrence, s.rects),
                None => (String::new(), 0, vec![region]),
            };
            cx.emit(PdfEvent::CreateAnnotation {
                page: pg,
                quote,
                occurrence,
                rects,
                region: Some(region),
                color: color_name,
                comment_anchor,
            });
            cx.notify();
            return;
        }

        let (pw, ph) = self.dims.get(pg).copied().unwrap_or((612.0, 792.0));
        if let Some((parsed, _)) = self.resolve_selection(sel, pw, ph) {
            cx.emit(PdfEvent::CreateAnnotation {
                page: pg,
                quote: parsed.quote,
                occurrence: parsed.occurrence,
                rects: parsed.rects,
                region: None,
                color: color_name,
                comment_anchor,
            });
        }
        cx.notify();
    }

    /// Set the highlight colors the picker offers, as `(label, fill)` pairs. The label
    /// is opaque to the viewer — it's echoed back via [`PdfEvent::CreateAnnotation`].
    pub fn set_highlight_palette(
        &mut self,
        palette: Vec<(SharedString, Hsla)>,
        cx: &mut Context<Self>,
    ) {
        self.palette = palette;
        if self.active_color >= self.palette.len() {
            self.active_color = 0;
        }
        cx.notify();
    }

    /// The fill of the currently-selected palette color (default yellow if unset).
    pub(super) fn active_color_hsla(&self) -> Hsla {
        self.palette
            .get(self.active_color)
            .map(|(_, c)| *c)
            .unwrap_or_else(|| hsla(0.14, 0.95, 0.55, 1.0))
    }

    /// The label of the currently-selected palette color (empty if unset).
    pub(super) fn active_color_name(&self) -> SharedString {
        self.palette
            .get(self.active_color)
            .map(|(n, _)| n.clone())
            .unwrap_or_default()
    }

    /// Bring the requested highlight near the top of the viewport and briefly
    /// flash the page's highlights. Legacy highlights can resolve through the
    /// text layer once it is ready. (`markup` feature.)
    pub fn reveal_highlight(&mut self, page: usize, id: u64, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            // The document is still loading; apply the jump once it's measured.
            self.pending_reveal = Some(page);
            return;
        }
        let page = page.min(self.dims.len() - 1);
        if self.spread.is_some() {
            self.go_to_page(page, cx);
        }
        let pw = self.page_width();
        let page_top = if self.spread.is_some() {
            PAGE_PAD_Y
        } else if page == 0 {
            0.0
        } else {
            self.page_tops.0[page]
        };
        let rect = self
            .highlights
            .get(&page).into_iter().flatten()
            .find(|h| h.id == id && h.page == page)
            .and_then(|h| {
                h.region.or_else(|| h.rects.first().copied()).or_else(|| {
                    let TextSlot::Ready(text) = self.page_text.get(&page)? else {
                        return None;
                    };
                    text.locate(&h.quote, h.occurrence).first().copied()
                })
            });
        let y = rect.map_or(page_top, |rect| {
            let height = display_height(self.dims[page], pw);
            (page_top.max(PAGE_PAD_Y) + rect.y * height - 48.0).max((page_top - PAGE_PAD_Y).max(0.0))
        });
        self.scroll.set_offset(point(px(0.0), px(-y)));
        // Flash, then clear after a beat (unless a newer reveal supersedes this one).
        self.flash = Some(page);
        self.flash_gen = self.flash_gen.wrapping_add(1);
        let token = self.flash_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1200))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.flash_gen == token {
                    this.flash = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ───────────────────────────── Find-in-PDF (search) ─────────────────────────────

    /// Toggle the find bar. On open, extract every page's text (off-thread, cached)
    /// and compute matches; on close, drop them. (`search` feature.)
    pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = !self.search_open;
        if self.search_open {
            self.search_input.update(cx, |input, cx| {
                input.select_all(window, cx);
                input.focus(window, cx);
            });
        } else {
            window.focus(&self.focus, cx);
        }
        self.on_search_query_changed(cx);
    }

    /// Close the find bar and clear matches. (`search` feature.)
    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.on_search_query_changed(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn on_search_query_changed(&mut self, cx: &mut Context<Self>) {
        self.search_task = None;
        self.matches = SearchResults::default();
        self.current_match = None;
        let key = Arc::<str>::from(PageText::search_key(self.search_query.trim()));
        self.searching = self.search_open && !key.is_empty() && !self.dims.is_empty();
        cx.notify();
        if !self.searching {
            return;
        }
        let pdf = self.pdf.clone().unwrap();
        let origin = self.current_page_index();
        let total = self.dims.len();
        let cached = self.search_text.clone();
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            let mut counts = vec![0usize; total];
            // Publish the reading page first, then bounded batches. Dropping the
            // task on query change stops scheduling work after the current batch.
            let mut offset = 0;
            while offset < total {
                let end = if offset == 0 { 1 } else { (offset + 32).min(total) };
                let pages: Vec<_> = (offset..end).map(|i| {
                    let page = (origin + i) % total;
                    (page, cached[page].clone())
                }).collect();
                let doc = pdf.clone();
                let needle = key.clone();
                let batch = cx.background_executor().spawn(async move {
                    let mut extractor = folio_pdf::TextExtractor::new(&doc);
                    pages.into_iter().map(|(page, text)| {
                        let text = text.unwrap_or_else(|| {
                            extractor.search_text(page).unwrap().into()
                        });
                        let count = text.matches(&*needle).count();
                        (page, text, count)
                    }).collect::<Vec<_>>()
                }).await;
                if this.update(cx, |view, cx| {
                    let focused = view.current_match.map(|idx| {
                        let page = view.matches.page(idx);
                        (page, idx - view.matches.start(page))
                    });
                    for (page, text, count) in batch {
                        view.search_text[page] = Some(text);
                        counts[page] = count;
                    }
                    let mut sum = 0;
                    view.matches.ends = counts.iter().map(|n| { sum += n; sum }).collect();
                    view.searching = end < total;
                    if let Some((page, local)) = focused {
                        let idx = view.matches.start(page) + local;
                        view.current_match = Some(idx);
                        if view.matches.pending_jump.is_some() {
                            view.matches.pending_jump = Some(idx);
                        }
                    } else if sum > 0 {
                        view.ensure_match_rects(origin);
                        let start = view.matches.start(origin);
                        let scroll = f32::from(-view.scroll.offset().y);
                        let pw = view.page_width();
                        let top = view.page_tops.0[origin];
                        let height = display_height(view.dims[origin], pw);
                        let next = view.matches.rects.get(&origin).and_then(|hits| {
                            hits.iter().position(|r| view.spread.is_some() || top + r[0].y * height >= scroll)
                        }).map_or(view.matches.ends[origin], |i| start + i);
                        if next < sum || !view.searching {
                            let idx = next % sum;
                            view.current_match = Some(idx);
                            view.goto_match(idx, cx);
                        }
                    }
                    cx.notify();
                }).is_err() {
                    return;
                }
                offset = end;
            }
        }));
    }

    pub(super) fn ensure_match_rects(&mut self, page: usize) {
        if !self.matches.ends.is_empty()
            && self.matches.ends[page] > self.matches.start(page)
            && let Some(TextSlot::Ready(text)) = self.page_text.get(&page)
        {
            self.matches.rects.entry(page).or_insert_with(|| Arc::new(text.find_matches(self.search_query.trim())));
        }
    }

    /// Focus the next match (wrapping) and scroll to it. (`search` feature.)
    pub fn next_match(&mut self, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len();
        let i = self.current_match.map_or(0, |c| (c + 1) % n);
        self.current_match = Some(i);
        self.goto_match(i, cx);
    }

    /// Focus the previous match (wrapping) and scroll to it. (`search` feature.)
    pub fn prev_match(&mut self, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len();
        let i = self.current_match.map_or(0, |c| (c + n - 1) % n);
        self.current_match = Some(i);
        self.goto_match(i, cx);
    }

    /// Bring match `idx` into view — but only scroll if it isn't already comfortably
    /// visible, so starting a search on the page you're reading doesn't yank it around.
    /// When it does scroll, the match lands a little below the viewport top. (`search`.)
    pub(super) fn goto_match(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            return;
        }
        let page = self.matches.page(idx);
        self.ensure_match_rects(page);
        let Some(rects) = self.matches.rects.get(&page) else {
            self.matches.pending_jump = Some(idx);
            self.ensure_page_text(page, cx);
            return;
        };
        self.matches.pending_jump = None;
        let r = rects[idx - self.matches.start(page)][0];
        let (ry, rh) = (r.y, r.h);
        let page_top = if let Some(left) = self.spread {
            if page != left && (page != left + 1 || self.fit.is_none()) {
                self.go_to_page(page, cx);
            }
            PAGE_PAD_Y
        } else {
            self.page_tops.0[page]
        };
        let pw = self.page_width();
        let disp_h = display_height(self.dims[page], pw);
        let top = page_top + ry * disp_h;
        let bottom = top + rh * disp_h;
        let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
        let viewport_h = f32::from(self.scroll.bounds().size.height).max(1.0);
        if top < scroll_y + 8.0 || bottom > scroll_y + viewport_h - 8.0 {
            let y = (top - 80.0).max(0.0);
            self.scroll.set_offset(point(px(0.0), px(-y)));
        }
        cx.notify();
    }

    /// Map a window-space point to the page it's over and normalized page coords.
    ///
    /// Uses gpui's *actual* per-page laid-out bounds (`bounds_for_item`) rather than
    /// re-summing `display_height`. That sum drifts from gpui's pixel-snapped layout
    /// (~0.18px per Letter page), which by ~page 150 of a long PDF lands the highlight a
    /// couple of text rows off the cursor. `bounds_for_item` is in the scroll element's
    /// unscrolled frame, so the cursor is shifted by the scroll offset to match.
    /// (`markup` feature.)
    pub(super) fn point_to_page(&self, pos: gpui::Point<gpui::Pixels>) -> Option<(usize, NormPoint)> {
        if self.turn.is_some() {
            return None;
        }
        let probe_x = f32::from(pos.x) - f32::from(self.scroll.offset().x);
        let probe = f32::from(pos.y) - f32::from(self.scroll.offset().y);
        let spacer = usize::from(self.spread.is_none() && self.mounted.start > 0);
        for (i, page) in self.mounted.clone().enumerate() {
            let Some(cb) = self.scroll.bounds_for_item(i + spacer) else {
                continue;
            };
            let top = f32::from(cb.origin.y);
            let h = f32::from(cb.size.height);
            if h > 0.0 && probe >= top && probe < top + h {
                let left = f32::from(cb.origin.x);
                let w = f32::from(cb.size.width).max(1.0);
                if self.spread.is_some() && !(left..left + w).contains(&probe_x) {
                    continue;
                }
                return Some((
                    page,
                    NormPoint {
                        x: ((probe_x - left) / w).clamp(0.0, 1.0),
                        y: ((probe - top) / h).clamp(0.0, 1.0),
                    },
                ));
            }
        }
        None
    }

    /// Map a window-space point onto `target_page`, clamped to `0.0..=1.0`, so an active
    /// drag never freezes when the pointer sweeps slightly into margins or outside the page edge.
    pub(super) fn point_to_page_clamped(
        &self,
        pos: gpui::Point<gpui::Pixels>,
        target_page: usize,
    ) -> Option<NormPoint> {
        if !self.mounted.contains(&target_page) {
            return None;
        }
        let slot = target_page - self.mounted.start + usize::from(self.spread.is_none() && self.mounted.start > 0);
        let cb = self.scroll.bounds_for_item(slot)?;
        let h = f32::from(cb.size.height);
        if h <= 0.0 {
            return None;
        }
        let probe_x = f32::from(pos.x) - f32::from(self.scroll.offset().x);
        let probe_y = f32::from(pos.y) - f32::from(self.scroll.offset().y);
        let left = f32::from(cb.origin.x);
        let top = f32::from(cb.origin.y);
        let w = f32::from(cb.size.width).max(1.0);
        Some(NormPoint {
            x: ((probe_x - left) / w).clamp(0.0, 1.0),
            y: ((probe_y - top) / h).clamp(0.0, 1.0),
        })
    }

    /// Extract `page`'s text layer off-thread (cached), so its highlights can be
    /// located on the next frame. (`markup` feature.)
    pub(super) fn ensure_page_text(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.page_text.contains_key(&page) {
            return;
        }
        let Some(pdf) = self.pdf.clone() else {
            return;
        };
        self.page_text.insert(page, TextSlot::Loading);
        let generation = self.document_generation;
        cx.spawn(async move |this, cx| {
            let extracted = cx
                .background_executor()
                .spawn(async move { extract_page_text(&pdf, page) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.document_generation != generation {
                    return;
                }
                this.page_text.insert(
                    page,
                    match extracted {
                        Some(pt) => TextSlot::Ready(pt),
                        None => TextSlot::Failed,
                    },
                );
                cx.notify();
                if let Some(idx) = this.matches.pending_jump
                    && this.matches.page(idx) == page
                {
                    this.goto_match(idx, cx);
                }
            });
        })
        .detach();
    }
}
