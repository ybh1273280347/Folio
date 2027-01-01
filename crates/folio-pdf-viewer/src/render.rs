//! Top-level Render implementation for PdfView, plus loading/error views and tooltip component.

use folio_ui::FolioTooltipExt as _;
use super::*;

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A sticky fit mode re-fits when the viewport size changes (window or
        // sidebar resize) — and computes the first real fit once layout exists.
        let mut waiting_for_initial_fit = false;
        if self.fit.is_some() {
            let vp = self.scroll.bounds().size;
            let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
            if !self.dims.is_empty() && (vw <= 1.0 || vh <= 1.0) {
                waiting_for_initial_fit = true;
            } else if (vw - self.fit_viewport.0).abs() > 1.0 || (vh - self.fit_viewport.1).abs() > 1.0 {
                self.apply_fit(self.current_page_index(), cx);
            }
        }
        let outline_progress = gpui_kit::base::transition_with_status(
            gpui::ElementId::from((
                "pdf-outline-drawer-motion",
                cx.entity_id().as_u64() as usize,
            )),
            if self.outline_open { 1.0_f32 } else { 0.0_f32 },
            gpui_kit::base::Transition::new(std::time::Duration::from_millis(200))
                .ease(gpui_kit::base::animation::ease_out_cubic),
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0);
        let outline_rendered = self.outline_open || outline_progress > 0.001;
        if self.thumbnails_visible() {
            self.ensure_thumbnails(cx);
        } else if !outline_rendered {
            for (_, thumbnail) in self.thumbnails.drain() {
                self.pending_drops.push(thumbnail);
            }
        }
        let slide_position = self.turn.as_ref().and_then(|slide| {
            let target = self.current_page_index();
            let position = slide.position(target, std::time::Instant::now());
            (position != target as f32).then_some(position)
        });
        if slide_position.is_some() {
            window.request_animation_frame();
        } else {
            self.turn = None;
        }
        // Keep only the on-screen pages rasterized for the current scroll position.
        if !waiting_for_initial_fit {
            self.ensure_window(window, cx);
        }
        let style = (self.style)();

        if let Some(err) = &self.load_error {
            return load_failed(style, self.strings.open_failed, err.clone()).into_any_element();
        }
        if self.dims.is_empty() {
            return loading(style, self.strings.loading).into_any_element();
        }

        let total = self.dims.len();
        let page_width = self.page_width();
        let current = self.current_page_index();
        let paired = self.spread.is_some();

        // Page slots are *direct* children of the scroll container (assembled below), so
        // `bounds_for_item` after the leading spacer yields real laid-out bounds —
        // which `point_to_page` maps the cursor against, instead of re-summing
        // `display_height`. That sum drifts from gpui's pixel-snapped layout (~0.18px per
        // Letter page → ~2 text rows off by page 150 of a long PDF).
        let page_hairline = Hsla {
            a: if style.is_dark { 0.14 } else { 0.06 },
            ..style.border
        };
        let visible = if let Some(position) = slide_position {
            position.floor() as usize..position.ceil() as usize + 2
        } else if paired {
            current..current + 2
        } else {
            let (first, last) = self.raster_window();
            first..last + 1
        };
        self.mounted = visible.clone();
        let mut slots: Vec<gpui::AnyElement> = Vec::with_capacity(visible.len() + 2);
        if !paired && visible.start > 0 {
            let height = self.page_tops.0[visible.start] - PAGE_PAD_Y - PAGE_GAP;
            slots.push(div().flex_shrink_0().h(px(height)).into_any_element());
        }
        for i in visible {
            let disp_h = display_height(self.dims[i], page_width);
            let slot = div()
                .relative()
                .cursor(if self.pan_drag.is_some() {
                    gpui::CursorStyle::ClosedHand
                } else {
                    gpui::CursorStyle::IBeam
                })
                // The scroll container is now a flex column, so pages must NOT shrink to
                // fit the viewport — keep their full height and let the column overflow.
                .flex_shrink_0()
                .w(px(page_width))
                .h(px(disp_h))
                .rounded(px(2.0))
                .border_1()
                .border_color(page_hairline)
                .shadow(style.page_shadow())
                .overflow_hidden();
            let slot = match self.pages.get(i).and_then(|s| s.image.as_ref()) {
                Some(image) => slot.child(img(image.clone()).w(px(page_width)).h(px(disp_h))),
                // No bitmap yet: a sized placeholder so layout is stable; it fills in
                // once rasterized.
                None => slot
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(style.placeholder_bg)
                    .child(
                        div()
                            .text_color(style.placeholder_fg)
                            .child((self.strings.page_number)(i + 1)),
                    ),
            };
            // Markup: paint text highlights as unified single-contour rounded silhouettes
            // (eliminating overlap darkening across lines & equations) while keeping
            // rectangular area highlights (`region`) as crisp rounded boxes.
            let slot = {
                let mut slot = slot;
                let flashing = self.flash == Some(i);
                let page_text_ready = match self.page_text.get(&i) {
                    Some(TextSlot::Ready(pt)) => Some(pt),
                    _ => None,
                };
                let page_line_em_px = page_text_ready.map(|pt| pt.median_em() * disp_h);

                // Collect single-contour silhouettes for all text highlights on this page
                // and paint them in one GPU canvas pass underneath clickable hit targets.
                let mut hl_silhouettes: Vec<(Arc<Vec<SilhouetteContour>>, Hsla, Option<Hsla>)> =
                    Vec::new();
                let mut resolved_highlights: Vec<(&Highlight, Vec<NormRect>, bool, Hsla, Option<Hsla>)> =
                    Vec::new();

                for h in self.highlights.get(&i).into_iter().flatten() {
                    let fill = Hsla {
                        a: h.color.a * if flashing { 0.6 } else { 0.35 },
                        ..h.color
                    };
                    let paint_fill = if flashing || h.selected {
                        if h.color.a > 0.0 {
                            Hsla {
                                a: (fill.a + 0.14).min(0.58),
                                ..fill
                            }
                        } else {
                            style.accent_tint()
                        }
                    } else {
                        fill
                    };
                    let paint_ring = if flashing || h.selected {
                        Some(if h.color.a > 0.0 {
                            Hsla { a: 0.78, ..h.color }
                        } else {
                            Hsla { a: 0.65, ..style.accent }
                        })
                    } else {
                        None
                    };

                    let is_region = h.region.is_some();
                    let rects: Vec<NormRect> = if let Some(r) = h.region {
                        vec![r]
                    } else if !h.rects.is_empty() {
                        h.rects.clone()
                    } else {
                        page_text_ready
                            .map(|pt| pt.locate(&h.quote, h.occurrence))
                            .unwrap_or_default()
                    };
                    if rects.is_empty() {
                        continue;
                    }
                    if !is_region {
                        if page_text_ready.is_some() && self.contours.get(&h.id).is_some_and(|c| !c.0) {
                            self.contours.remove(&h.id);
                        }
                        let (_, contours) = self.contours.entry(h.id).or_insert_with(|| {
                            let obstacles = page_text_ready.map(|pt| pt.obstacles_around(&rects)).unwrap_or_default();
                            (page_text_ready.is_some(), Arc::new(build_highlight_silhouette(
                                &rects, page_width, disp_h, page_line_em_px, &obstacles,
                            )))
                        });
                        if !contours.is_empty() {
                            hl_silhouettes.push((contours.clone(), paint_fill, paint_ring));
                        }
                    }
                    resolved_highlights.push((h, rects, is_region, paint_fill, paint_ring));
                }

                if !hl_silhouettes.is_empty() {
                    let shapes = Arc::new(hl_silhouettes);
                    slot = slot.child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, (), window, _| {
                                for (contours, fill, stroke) in shapes.iter() {
                                    paint_silhouette_contours(
                                        bounds.origin,
                                        contours,
                                        *fill,
                                        *stroke,
                                        window,
                                    );
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    );
                }

                for (h, rects, is_region, paint_fill, paint_ring) in resolved_highlights {
                    let rect_count = rects.len();
                    for (ri, r) in rects.into_iter().enumerate() {
                        let id = h.id;
                        let mut hl = div()
                            .id(gpui::SharedString::from(format!(
                                "pdf-hl-{i}-{}-{ri}",
                                h.id
                            )))
                            .absolute()
                            .left(px(r.x * page_width))
                            .top(px(r.y * disp_h))
                            .w(px(r.w * page_width))
                            .h(px(r.h * disp_h))
                            .cursor_pointer()
                            .on_click(cx.listener(move |_this, event: &ClickEvent, window, cx| {
                                cx.emit(PdfEvent::HighlightClicked {
                                    id,
                                    double_click: event.click_count() >= 2,
                                    anchor: window.mouse_position(),
                                });
                            }));
                        // Region (box) highlights keep crisp rounded rectangles; text highlights
                        // were already painted above as a single unified silhouette.
                        if is_region {
                            hl = hl.rounded(px(2.0)).bg(paint_fill);
                            if let Some(ring) = paint_ring {
                                hl = hl.border_1().border_color(ring);
                            }
                        }
                        slot = slot.child(hl);
                        if ri + 1 == rect_count && (h.has_note || h.has_canvas) {
                            let base_color = if h.color.a > 0.0 {
                                h.color
                            } else {
                                style.accent
                            };
                            let subtle_color = Hsla {
                                a: if h.selected { 0.95 } else { 0.68 },
                                ..base_color
                            };
                            let hover_color = Hsla { a: 1.0, ..base_color };
                            let badge_top = ((r.y + r.h) * disp_h - 12.).max(2.);
                            let right_limit = page_width - if h.has_note && h.has_canvas { 31. } else { 16. };
                            let mut next_left = ((r.x + r.w) * page_width + 2.).min(right_limit).max(0.);
                            if h.has_note {
                                slot = slot.child(
                                    div()
                                        .id(("pdf-note", id as usize))
                                        .absolute()
                                        .left(px(next_left))
                                        .top(px(badge_top))
                                        .size(px(14.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(subtle_color)
                                        .hover(move |s| s.text_color(hover_color))
                                        .child(Icon::new(IconName::MessageSquareText).size(px(12.)))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |_this, event: &ClickEvent, window, cx| {
                                            cx.emit(PdfEvent::HighlightClicked {
                                                id,
                                                double_click: event.click_count() >= 2,
                                                anchor: window.mouse_position(),
                                            });
                                        })),
                                );
                                next_left += 15.;
                            }
                            if h.has_canvas {
                                slot = slot.child(
                                    div()
                                        .id(("pdf-canvas-badge", id as usize))
                                        .absolute()
                                        .left(px(next_left))
                                        .top(px(badge_top))
                                        .size(px(14.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(subtle_color)
                                        .hover(move |s| s.text_color(hover_color))
                                        .child(Icon::new(IconName::LayoutGrid).size(px(11.5)))
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |_this, _, _window, cx| {
                                            cx.emit(PdfEvent::CanvasBadgeClicked { id });
                                        })),
                                );
                            }
                        }
                    }
                }
                for q in self.questions.get(&(i + 1)).into_iter().flatten() {
                    let index = q.index;
                    for r in &q.rects {
                        slot = slot.child(div().absolute().left(px(r.x * page_width)).top(px(r.y * disp_h))
                            .w(px(r.w * page_width)).h(px(r.h * disp_h))
                            .bg(hsla(0.58, 0.9, 0.55, 0.24)));
                    }
                    if let Some(end) = q.rects.last() {
                        let pos = gpui::point(px((end.right() * page_width).min(page_width - 22.)), px((end.y * disp_h - 18.).max(0.)));
                        slot = slot.child(folio_ui::question_badge(index + 1, pos)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |_, _, window, cx| {
                                cx.emit(PdfEvent::QuestionClicked { index, anchor: window.mouse_position() });
                            })));
                    }
                }
                // Live drag feedback + finished selection + Chrome-style floating action bar.
                let active_sel = self
                    .sel_drag
                    .map(|d| {
                        (
                            TextSelection {
                                page: d.page,
                                start_pt: d.start_pt,
                                end_pt: d.current_pt,
                                is_box: self.box_drag,
                                run_range: d.anchor_run.zip(d.focus_run),
                            },
                            true,
                        )
                    })
                    .or_else(|| self.text_sel.map(|s| (s, false)));
                if let Some((sel_state, is_dragging)) = active_sel
                    && sel_state.page == i
                {
                    let is_box = sel_state.is_box;
                    let box_rect = norm_rect_between(sel_state.start_pt, sel_state.end_pt);
                    let live = is_dragging && !is_box;
                    let resolved = if live { None } else {
                        self.resolve_selection(sel_state, page_width, disp_h)
                    };
                    let has_text = resolved
                        .as_ref()
                        .is_some_and(|(selected, _)| !selected.quote.trim().is_empty());
                    let occurrence = resolved
                        .as_ref()
                        .map_or(0, |(selected, _)| selected.occurrence);
                    let (rects, obstacles) = match resolved {
                        Some((selected, obstacles)) => (selected.rects, obstacles),
                        None => (
                            if is_box { vec![box_rect] } else { Vec::new() },
                            Vec::new(),
                        ),
                    };
                    if is_box {
                        slot = slot.child(
                            div()
                                .absolute()
                                .left(px(box_rect.x * page_width))
                                .top(px(box_rect.y * disp_h))
                                .w(px(box_rect.w * page_width))
                                .h(px(box_rect.h * disp_h))
                                .rounded(px(2.0))
                                .border_1()
                                .border_color(hsla(0.58, 0.9, 0.45, 0.85))
                                .bg(hsla(0.58, 0.9, 0.55, 0.08)),
                        );
                        for r in &rects {
                            slot = slot.child(
                                div()
                                    .absolute()
                                    .left(px(r.x * page_width))
                                    .top(px(r.y * disp_h))
                                    .w(px(r.w * page_width))
                                    .h(px(r.h * disp_h))
                                    .rounded(px(1.0))
                                    .bg(hsla(0.58, 0.9, 0.55, 0.32)),
                            );
                        }
                    } else if live || !rects.is_empty() {
                        let contours = Arc::new(if live {
                            page_text_ready.zip(sel_state.run_range).map_or_else(Vec::new, |(pt, (a, b))| {
                                pt.drag_contours(a, b, page_width, disp_h)
                            })
                        } else { build_highlight_silhouette(
                            &rects,
                            page_width,
                            disp_h,
                            page_line_em_px,
                            &obstacles,
                        ) });
                        let sel_fill = hsla(0.58, 0.9, 0.55, 0.32);
                        slot = slot.child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, (), window, _| {
                                    paint_silhouette_contours(
                                        bounds.origin,
                                        &contours,
                                        sel_fill,
                                        None,
                                        window,
                                    );
                                },
                            )
                            .absolute()
                            .inset_0(),
                        );
                    }
                    // A completed selection offers explicit actions without writing anything.
                    if !is_dragging && !rects.is_empty() {
                        let min_x = rects.iter().map(|r| r.x).fold(1.0_f32, f32::min);
                        let min_y = rects.iter().map(|r| r.y).fold(1.0_f32, f32::min);
                        let ocr_image = self.pages[i].image.clone().filter(|_| {
                            is_box && box_rect.w > 0.0 && box_rect.h > 0.0
                        });
                        let mut est_pill_w = if has_text { 242.0 } else { 100.0 };
                        if ocr_image.is_some() {
                            est_pill_w += 32.0;
                        }
                        let pill_left =
                            (min_x * page_width).clamp(8.0, (page_width - est_pill_w).max(8.0));
                        let pill_top = if min_y * disp_h > 46.0 {
                            min_y * disp_h - 42.0
                        } else {
                            (min_y * disp_h + 24.0).min((disp_h - 44.0).max(8.0))
                        };
                        let accent_tint = style.accent_tint();
                        let pill_btn = |id: SharedString, active: bool| {
                            div()
                                .id(id)
                                .w(px(28.0))
                                .h(px(28.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .when(active, move |s| {
                                    s.bg(accent_tint)
                                        .text_color(style.accent)
                                        .hover(move |h| h.bg(accent_tint))
                                        .active(move |a| a.bg(style.pressed))
                                })
                                .when(!active, move |s| {
                                    s.text_color(style.header_fg)
                                        .hover(move |h| h.bg(style.hover))
                                        .active(move |a| a.bg(style.pressed))
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        };
                        let active_hl_color = self.active_color_hsla();
                        let mut pill = div()
                            .id(SharedString::from(format!("pdf-sel-pill-{i}")))
                            .h(px(36.0))
                            .px(px(6.0))
                            .rounded(px(18.0))
                            .bg(style.surface)
                            .border_1()
                            .border_color(style.card_border)
                            .shadow(style.popover_shadow())
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(2.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            });

                        pill = pill
                            .child(
                                pill_btn(
                                    SharedString::from(format!("pdf-sel-hl-{i}")),
                                    self.palette_open,
                                )
                                .flex_col()
                                .gap(px(1.5))
                                .child(Icon::new(IconName::Highlighter).size(px(13.0)))
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .h(px(2.5))
                                        .rounded(px(1.5))
                                        .bg(active_hl_color),
                                )
                                .folio_tooltip("pdf-selection", self.tip_text(self.strings.highlight))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.palette_open = !this.palette_open;
                                    cx.notify();
                                })),
                            )
                            .child(div().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(style.divider))
                            .child(
                                pill_btn(SharedString::from(format!("pdf-sel-comment-{i}")), false)
                                    .child(Icon::new(IconName::MessageSquarePlus).size(px(14.0)))
                                    .folio_tooltip("pdf-selection", self.tip_text(self.strings.add_note))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.text_sel = None;
                                        this.palette_open = false;
                                        let color = this.active_color_name();
                                        this.create_from_selection(
                                            sel_state,
                                            color,
                                            true,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .when_some(ocr_image, |pill, image| {
                                pill.child(
                                    pill_btn(SharedString::from(format!("pdf-sel-ocr-{i}")), false)
                                        .child(
                                            Icon::default()
                                                .data(include_bytes!("../assets/scan-text.svg"))
                                                .size(px(14.0)),
                                        )
                                        .folio_tooltip("pdf-selection", self.tip_text(self.strings.recognize))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            cx.emit(PdfEvent::RecognizeSelection {
                                                page: i + 1,
                                                image: image.clone(),
                                                region: box_rect,
                                                anchor: window.mouse_position(),
                                            });
                                            this.text_sel = None;
                                            this.palette_open = false;
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(has_text, |pill| {
                                pill.child(
                                    pill_btn(
                                        SharedString::from(format!("pdf-sel-copy-{i}")),
                                        false,
                                    )
                                    .child(Icon::new(IconName::Copy).size(px(14.0)))
                                    .folio_tooltip("pdf-selection", self.tip_text(self.strings.copy))
                                    .on_click(cx.listener(move |this, _, _window, cx| {
                                        if let Some(text) = this.extract_selected_text(sel_state) {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                text,
                                            ));
                                        }
                                        this.text_sel = None;
                                        this.palette_open = false;
                                        cx.notify();
                                    })),
                                )
                            });
                        if has_text {
                            let selection = rects.clone();
                            pill = pill.child(
                                pill_btn(SharedString::from(format!("pdf-sel-edit-{i}")), false)
                                    .child(Icon::new(IconName::PencilLine).size(px(14.0)))
                                    .folio_tooltip("pdf-selection", self.tip_text(self.strings.edit_text))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(text) = this.extract_selected_text(sel_state)
                                            && let Some(document) = this.pdf.clone()
                                        {
                                            cx.emit(PdfEvent::EditSelection {
                                                document,
                                                page: i,
                                                rects: selection.clone(),
                                                text,
                                                anchor: window.mouse_position(),
                                            });
                                        }
                                        this.text_sel = None;
                                        this.palette_open = false;
                                        cx.notify();
                                    })),
                            );
                            pill = pill.child(
                                pill_btn(
                                    SharedString::from(format!("pdf-sel-translate-{i}")),
                                    false,
                                )
                                .child(Icon::new(IconName::Languages).size(px(14.0)))
                                    .folio_tooltip("pdf-selection", self.tip_text(self.strings.translate))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(text) = this.extract_selected_text(sel_state)
                                        && !text.trim().is_empty()
                                    {
                                        cx.emit(PdfEvent::TranslateSelection {
                                            text,
                                            anchor: window.mouse_position(),
                                        });
                                    }
                                    this.text_sel = None;
                                    this.palette_open = false;
                                    cx.notify();
                                })),
                            );
                            let question_rects = rects.clone();
                            pill = pill.child(
                                pill_btn(
                                    SharedString::from(format!("pdf-sel-ask-ai-{i}")),
                                    false,
                                )
                                .child(Icon::new(IconName::Sparkles).size(px(14.0)))
                                .folio_tooltip("pdf-selection", self.tip_text(self.strings.ask_ai))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(text) = this.extract_selected_text(sel_state)
                                        && !text.trim().is_empty()
                                    {
                                        this.text_sel = None;
                                        cx.emit(PdfEvent::AskAi {
                                            text, page: i + 1, rects: question_rects.clone(),
                                            anchor: window.mouse_position(),
                                        });
                                    }
                                    this.palette_open = false;
                                    cx.notify();
                                })),
                            );
                        }

                        {
                            let canvas_rects = rects.clone();
                            let canvas_region = is_box.then_some(box_rect);
                            pill = pill.child(
                                pill_btn(
                                    SharedString::from(format!("pdf-sel-canvas-{i}")),
                                    false,
                                )
                                .child(Icon::new(IconName::LayoutGrid).size(px(14.0)))
                                    .folio_tooltip("pdf-selection", self.tip_text(self.strings.send_to_canvas))
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    let quote = this
                                        .extract_selected_text(sel_state)
                                        .unwrap_or_default();
                                    cx.emit(PdfEvent::SendToCanvas {
                                        page: sel_state.page,
                                        quote,
                                        occurrence,
                                        rects: canvas_rects.clone(),
                                        region: canvas_region,
                                    });
                                    this.text_sel = None;
                                    this.palette_open = false;
                                    cx.notify();
                                })),
                            );
                        }

                        let animated_pill = pill.with_animation(
                            SharedString::from(format!(
                                "pdf-sel-pill-enter-{i}-{}-{}",
                                f32::from(pill_left).to_bits(),
                                f32::from(pill_top).to_bits()
                            )),
                            Animation::new(std::time::Duration::from_millis(160)),
                            |el, t| {
                                let geometry =
                                    gpui_kit::base::animation::cubic_bezier(0.22, 1.0, 0.36, 1.0)(t);
                                let opacity = (t * 160.0 / 140.0).clamp(0.0, 1.0);
                                el.relative()
                                    .top(px(-3.0 * (1.0 - geometry)))
                                    .opacity(opacity)
                            },
                        );
                        let mut stack = div()
                            .absolute()
                            .left(px(pill_left))
                            .top(px(pill_top))
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(6.0))
                            .child(animated_pill);

                        if self.palette_open {
                            let erase_rects = rects.clone();
                            let erase_box = is_box.then_some(box_rect);
                            let mut swatches_row = div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0));
                            for (ci, (cname, cfill)) in self.palette.iter().enumerate() {
                                let cname = cname.clone();
                                let cfill = *cfill;
                                let selected = ci == self.active_color;
                                swatches_row = swatches_row.child(
                                    div()
                                        .id(SharedString::from(format!("pdf-sel-color-{i}-{ci}")))
                                        .size(px(18.0))
                                        .rounded(px(9.0))
                                        .bg(cfill)
                                        .border_2()
                                        .border_color(if selected {
                                            style.header_fg
                                        } else {
                                            style.surface
                                        })
                                        .hover(move |s| s.border_color(style.header_fg))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.active_color = ci;
                                            this.text_sel = None;
                                            this.palette_open = false;
                                            this.create_from_selection(
                                                sel_state,
                                                cname.clone(),
                                                false,
                                                window,
                                                cx,
                                            );
                                        })),
                                );
                            }
                            let tray = div()
                                .id(SharedString::from(format!("pdf-sel-palette-{i}")))
                                .px(px(9.0))
                                .pt(px(4.0))
                                .pb(px(7.0))
                                .rounded(px(9.0))
                                .bg(style.surface)
                                .border_1()
                                .border_color(style.card_border)
                                .shadow(style.popover_shadow())
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .line_height(px(14.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(style.header_muted)
                                                .child(self.strings.highlighter),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "pdf-sel-clear-{i}"
                                                )))
                                                .px(px(4.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .hover(move |s| s.bg(style.hover))
                                                .active(move |s| s.bg(style.pressed))
                                                .text_size(px(11.0))
                                                .line_height(px(14.0))
                                                .text_color(style.header_muted)
                                                .cursor_pointer()
                                                .child(self.strings.clear)
                                                .on_click(cx.listener(
                                                    move |this, _, _window, cx| {
                                                        this.text_sel = None;
                                                        this.palette_open = false;
                                                        cx.emit(PdfEvent::ClearHighlights {
                                                            page: sel_state.page,
                                                            erase_rects: erase_rects.clone(),
                                                            box_rect: erase_box,
                                                        });
                                                        cx.notify();
                                                    },
                                                )),
                                        ),
                                )
                                .child(swatches_row);
                            stack = stack.child(tray);
                        }

                        slot = slot.child(stack);
                    }
                }
                // Find-in-PDF: box every match on this page; emphasize the focused one.
                if let Some(hits) = self.matches.rects.get(&i).cloned() {
                    let start = self.matches.start(i);
                    let focused = self.current_match;
                    slot = slot.child(canvas(|_, _, _| {}, move |bounds, (), window, _| {
                        for (local, rects) in hits.iter().enumerate() {
                            let current = focused == Some(start + local);
                            let fill = hsla(0.09, 0.95, 0.5, if current { 0.55 } else { 0.3 });
                            for r in rects {
                                window.paint_quad(gpui::quad(
                                    Bounds::new(bounds.origin + point(px(r.x * page_width), px(r.y * disp_h)),
                                        size(px(r.w * page_width), px(r.h * disp_h))),
                                    px(1.), fill, px(if current { 1. } else { 0. }),
                                    hsla(0.09, 0.95, 0.4, 0.95), gpui::BorderStyle::Solid,
                                ));
                            }
                        }
                    }).absolute().inset_0());
                }
                // SyncTeX forward-search highlight pulse (supports multi-line wrapped boxes).
                if let Some((sync_page, rects)) = self.synctex_highlight.as_ref()
                    && *sync_page == i
                {
                    let sync_fill = Hsla { a: 0.22, ..style.accent };
                    let sync_border = Hsla { a: 0.78, ..style.accent };
                    for r in rects {
                        slot = slot.child(
                            div()
                                .absolute()
                                .left(px((r.x * page_width - 3.0).max(0.0)))
                                .top(px((r.y * disp_h - 1.5).max(0.0)))
                                .w(px((r.w * page_width + 6.0).min(page_width)))
                                .h(px((r.h * disp_h + 3.0).min(disp_h)))
                                .rounded(px(3.0))
                                .bg(sync_fill)
                                .border_1()
                                .border_color(sync_border),
                        );
                    }
                }
                slot
            };
            // Clickable link annotations: transparent overlays that navigate on click
            // (internal page jump or external URL), with a faint hover so they read as
            // links. Coordinates are normalized to the page, like highlights.
            let mut slot = slot;
            if let Some(links) = self.links.get(i) {
                for (li, link) in links.iter().enumerate() {
                    let target = link.target.clone();
                    slot = slot.child(
                        div()
                            .id(SharedString::from(format!("pdf-link-{i}-{li}")))
                            .absolute()
                            .left(px(link.x * page_width))
                            .top(px(link.y * disp_h))
                            .w(px(link.w * page_width))
                            .h(px(link.h * disp_h))
                            .rounded(px(2.0))
                            .cursor_pointer()
                            .hover(|h| h.bg(hsla(0.58, 0.9, 0.55, 0.12)))
                            .on_click(cx.listener(move |this, _, _window, cx| match &target {
                                LinkTarget::Page(p) => this.go_to_page(*p, cx),
                                LinkTarget::Uri(u) => cx.open_url(u),
                            })),
                    );
                }
            }
            let slot = if self.flash == Some(i) {
                slot.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_2()
                        .border_color(hsla(0.14, 0.92, 0.50, 0.78))
                        .bg(hsla(0.14, 0.92, 0.55, 0.05)),
                )
            } else {
                slot
            };
            let slot = if let Some(position) = slide_position {
                let height = f32::from(self.scroll.bounds().size.height) - 2. * PAGE_PAD_Y;
                slot.absolute()
                    .left(px((i as f32 - position) * (page_width + PAGE_GAP)))
                    .top(px((height - disp_h) / 2.))
            } else {
                slot
            };
            slots.push(slot.into_any_element());
        }
        if !paired && self.mounted.end < total {
            let height = self.page_tops.0[total] - self.page_tops.0[self.mounted.end] - PAGE_GAP;
            slots.push(div().flex_shrink_0().h(px(height)).into_any_element());
        }
        // Clip the moving strip to the spread, including on very wide screens.
        if slide_position.is_some() {
            slots = vec![div()
                .relative()
                .w(px(2. * page_width + PAGE_GAP))
                .h_full()
                .overflow_hidden()
                .children(slots)
                .into_any_element()];
        }

        // Bottom-right floating control capsule:
        // [ <  1 / 13  >  |  −  100%  +  |  100% ]
        // Aligns with Folio's Canvas & Image viewers (click middle % -> Fit Page,
        // click 100% -> reset to 100%), with compact PDF page nav beside it.
        let counter_label = match &self.page_input {
            Some(buf) => format!("{buf}| / {total}"),
            None if paired => format!("{}–{} / {total}", current + 1, current + 2),
            None => format!("{} / {total}", current + 1),
        };
        let editing = self.page_input.is_some();
        let zoom_percent = (self.zoom * 100.0).round() as i32;
        let is_actual_100 = zoom_percent == 100 && self.fit.is_none();
        let capsule_sep = || div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(style.divider);

        let bottom_right_capsule = div()
            .id("pdf-bottom-right-controls")
            .absolute()
            .bottom(px(14.0))
            .right(px(14.0))
            .h(px(32.0))
            .px(px(6.0))
            .rounded(px(8.0))
            .bg(style.surface)
            .border_1()
            .border_color(style.card_border)
            .shadow(style.popover_shadow())
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .when(total > 1, |bar| {
                bar.child(
                    self.icon_control("pdf-two-page", IconName::BookOpen, paired)
                        .size(px(22.))
                        .rounded(px(5.))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_two_page(this.spread.is_none(), cx);
                            window.focus(&this.focus, cx);
                        }))
                        .folio_tooltip("pdf-viewport", self.tip_text(if paired {
                            self.strings.continuous
                        } else {
                            self.strings.two_page
                        })),
                ).child(capsule_sep())
            })
            .child(
                div()
                    .id("pdf-page-nav-zone")
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(2.0))
                    .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _window, cx| {
                        if ev.modifiers.control {
                            return;
                        }
                        this.turn_with_wheel(ev, cx);
                        cx.stop_propagation();
                    }))
                    .child(
                        self.icon_control("pdf-prev", IconName::ChevronLeft, false)
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .on_click(cx.listener(|this, _, _window, cx| this.prev_page(cx)))
                            .folio_tooltip("pdf-viewport", self.tip_text(self.strings.prev_page)),
                    )
                    .child(
                        div()
                            .id("pdf-page-counter")
                            .h(px(22.0))
                            .min_w(px(46.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(editing, |el| el.border_1().border_color(style.accent))
                            .text_size(px(11.5))
                            .text_color(if editing {
                                style.header_fg
                            } else {
                                style.header_muted
                            })
                            .cursor_pointer()
                            .hover(move |s| s.bg(style.hover).text_color(style.header_fg))
                            .child(counter_label)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.page_input.get_or_insert_with(String::new);
                                window.focus(&this.focus, cx);
                                cx.notify();
                            }))
                            .folio_tooltip("pdf-viewport", self.tip_text(self.strings.page_jump_tip)),
                    )
                    .child(
                        self.icon_control("pdf-next", IconName::ChevronRight, false)
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .on_click(cx.listener(|this, _, _window, cx| this.next_page(cx)))
                            .folio_tooltip("pdf-viewport", self.tip_text(self.strings.next_page)),
                    )
                    .child({
                        let bookmarked = !self.dims.is_empty() && self.is_page_bookmarked(current);
                        self.icon_control("pdf-toggle-bookmark", IconName::Bookmark, bookmarked)
                            .size(px(22.0))
                            .rounded(px(5.0))
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.toggle_current_page_bookmark(cx)
                            }))
                            .folio_tooltip(
                                "pdf-viewport",
                                self.tip_text(if bookmarked {
                                    self.strings.unbookmark_page
                                } else {
                                    self.strings.bookmark_page
                                }),
                            )
                    }),
            )
            .child(capsule_sep())
            .child(
                self.icon_control("pdf-zoom-out", IconName::Minus, false)
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .on_click(cx.listener(|this, _, _window, cx| this.zoom_out(cx)))
                    .folio_tooltip("pdf-viewport", self.tip_text(self.strings.zoom_out)),
            )
            .child(
                div()
                    .id("pdf-zoom-fit-page")
                    .h(px(22.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .text_color(if self.fit == Some(FitMode::Page) {
                        style.accent
                    } else {
                        style.header_muted
                    })
                    .hover(move |s| s.bg(style.hover).text_color(style.header_fg))
                    .on_click(cx.listener(|this, _, _window, cx| this.fit_page(cx)))
                    .folio_tooltip("pdf-viewport", self.tip_text(self.strings.fit_page))
                    .child(format!("{zoom_percent}%")),
            )
            .child(
                self.icon_control("pdf-zoom-in", IconName::Plus, false)
                    .size(px(22.0))
                    .rounded(px(5.0))
                    .on_click(cx.listener(|this, _, _window, cx| this.zoom_in(cx)))
                    .folio_tooltip("pdf-viewport", self.tip_text(self.strings.zoom_in)),
            )
            .child(capsule_sep())
            .child(
                div()
                    .id("pdf-zoom-100")
                    .h(px(22.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .when(is_actual_100, |btn| {
                        btn.cursor_default()
                            .text_color(style.header_muted)
                            .opacity(0.5)
                    })
                    .when(!is_actual_100, |btn| {
                        btn.cursor_pointer()
                            .text_color(style.header_fg)
                            .hover(move |s| s.bg(style.hover))
                            .on_click(cx.listener(|this, _, _window, cx| this.reset_zoom(cx)))
                    })
                    .folio_tooltip("pdf-viewport", self.tip_text(self.strings.actual_size))
                    .child("100%"),
            );

        let root = div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_row()
            .bg(style.canvas_bg)
            // Left click on text -> text cursor selection; left click on blank space (or Alt+drag)
            // -> rectangular box selection. Right drag -> hand pan.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseDownEvent, window, cx| {
                    if this.page_input.is_some() {
                        this.page_input = None;
                        cx.notify();
                    }
                    {
                        this.text_sel = None;
                        this.palette_open = false;
                        if let Some((pg, n)) = this.point_to_page(_ev.position) {
                            if _ev.click_count >= 2 {
                                if let Some(&(pw, ph)) = this.dims.get(pg) {
                                    cx.emit(PdfEvent::DoubleClicked {
                                        page: pg + 1,
                                        x_pt: (n.x as f64) * (pw as f64),
                                        y_pt: (n.y as f64) * (ph as f64),
                                    });
                                }
                                window.focus(&this.focus, cx);
                                cx.notify();
                                return;
                            }
                            let on_text = match this.page_text.get(&pg) {
                                Some(TextSlot::Ready(pt)) => pt.hits_text(n),
                                _ => true,
                            };
                            this.box_drag = _ev.modifiers.alt || !on_text;
                            window.focus(&this.focus, cx);
                            this.ensure_page_text(pg, cx);
                            let initial_caret = if !this.box_drag {
                                match this.page_text.get(&pg) {
                                    Some(TextSlot::Ready(pt)) => pt.resolve_caret(n, None, None),
                                    _ => None,
                                }
                            } else {
                                None
                            };
                            this.sel_drag = Some(DragSelection {
                                page: pg,
                                start_pt: n,
                                current_pt: n,
                                start_screen: _ev.position,
                                current_screen: _ev.position,
                                anchor_run: initial_caret.map(|c| c.run_index),
                                focus_run: initial_caret.map(|c| c.run_index),
                                preferred_block: initial_caret.map(|c| c.block_id),
                                previous_line: initial_caret.map(|c| c.line_id),
                            });
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if this.page_input.is_some() {
                        this.page_input = None;
                    }
                    {
                        this.text_sel = None;
                        this.palette_open = false;
                    }
                    window.focus(&this.focus, cx);
                    this.pan_drag = Some((ev.position, this.scroll.offset()));
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let key = ev.keystroke.key.as_str();
                // Page-number entry mode swallows keys until Enter/Esc.
                if this.page_input.is_some() {
                    match key {
                        "escape" => {
                            this.page_input = None;
                            cx.notify();
                        }
                        "enter" => {
                            let n = this
                                .page_input
                                .as_deref()
                                .and_then(|s| s.trim().parse::<usize>().ok());
                            this.page_input = None;
                            if let Some(n) = n
                                && !this.dims.is_empty()
                            {
                                this.go_to_page(n.saturating_sub(1).min(this.dims.len() - 1), cx);
                            }
                            cx.notify();
                        }
                        "backspace" => {
                            if let Some(b) = this.page_input.as_mut() {
                                b.pop();
                            }
                            cx.notify();
                        }
                        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_digit()) => {
                            if let Some(b) = this.page_input.as_mut()
                                && b.len() < 7
                            {
                                b.push_str(k);
                            }
                            cx.notify();
                        }
                        _ => {}
                    }
                    return;
                }
                let secondary = ev.keystroke.modifiers.secondary(cx);
                // ⌘⌥G: jump to a page (focus the page-number field to type into).
                if secondary && ev.keystroke.modifiers.alt && key == "g" {
                    this.page_input.get_or_insert_with(String::new);
                    cx.notify();
                    return;
                }
                // ⌘D / Ctrl+D: toggle bookmark on current page.
                if secondary && !ev.keystroke.modifiers.alt && !ev.keystroke.modifiers.shift && key == "d" {
                    this.toggle_current_page_bookmark(cx);
                    return;
                }
                {
                    // ⌘F toggles the find bar; ⌘G / ⌘⇧G step matches (bar open or not).
                    if secondary && key == "f" {
                        this.toggle_search(window, cx);
                        return;
                    }
                    if secondary && key == "g" {
                        if ev.keystroke.modifiers.shift {
                            this.prev_match(cx);
                        } else {
                            this.next_match(cx);
                        }
                        return;
                    }
                    // While the bar is open, type to edit the query and Enter/⇧Enter to
                    // step matches. Keys we don't consume (arrows, PageUp/Down…) fall
                    // through, so the page still scrolls with the bar open.
                    if this.search_open {
                        match key {
                            "escape" => {
                                this.close_search(window, cx);
                                return;
                            }
                            _ => {}
                        }
                    }
                }
                // ⌘⇧H: toggle highlight mode.
                if secondary && ev.keystroke.modifiers.shift && key == "h" {
                    if let Some(sel) = this.text_sel.take() {
                        this.palette_open = false;
                        let color = this.active_color_name();
                        this.create_from_selection(sel, color, false, window, cx);
                    }
                    return;
                }
                if key == "escape" && (this.text_sel.is_some() || this.sel_drag.is_some()) {
                    this.text_sel = None;
                    this.sel_drag = None;
                    this.palette_open = false;
                    cx.notify();
                    return;
                }
                // ⌘C: copy the selected text (or box-extracted text).
                if secondary
                    && key == "c"
                    && let Some(sel) = this.text_sel
                    && let Some(text) = this.extract_selected_text(sel)
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    return;
                }
                match key {
                    "right" if this.spread.is_some() => this.next_page(cx),
                    "left" if this.spread.is_some() => this.prev_page(cx),
                    "pagedown" => this.next_page(cx),
                    "pageup" => this.prev_page(cx),
                    "home" => this.go_to_page(0, cx),
                    "end" => {
                        let last = this.dims.len().saturating_sub(1);
                        this.go_to_page(last, cx);
                    }
                    "=" | "+" if secondary => this.zoom_in(cx),
                    "-" if secondary => this.zoom_out(cx),
                    "0" if secondary => this.reset_zoom(cx),
                    _ => {}
                }
            }));

        // Right-button pan + left-button text/box selection drag handlers.
        let root = root
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _window, cx| {
                if let Some((start_pos, start_offset)) = this.pan_drag {
                    let dx = f32::from(ev.position.x - start_pos.x);
                    let dy = f32::from(ev.position.y - start_pos.y);
                    let max = this.scroll.max_offset();
                    let next_x = (f32::from(start_offset.x) + dx)
                        .clamp(-f32::from(max.x).max(0.0), 0.0);
                    let next_y = (f32::from(start_offset.y) + dy)
                        .clamp(-f32::from(max.y).max(0.0), 0.0);
                    this.scroll.set_offset(point(px(next_x), px(next_y)));
                    cx.notify();
                    return;
                }
                {
                    let Some(mut drag) = this.sel_drag else {
                        return;
                    };
                    if let Some(n) = this.point_to_page_clamped(ev.position, drag.page) {
                        let previous = drag.focus_run;
                        drag.current_pt = n;
                        drag.current_screen = ev.position;
                        if !this.box_drag
                            && let Some(TextSlot::Ready(pt)) = this.page_text.get(&drag.page)
                        {
                            if drag.anchor_run.is_none()
                                && let Some(anchor) = pt.resolve_caret(drag.start_pt, None, None)
                            {
                                drag.anchor_run = Some(anchor.run_index);
                                drag.preferred_block = Some(anchor.block_id);
                                drag.previous_line = Some(anchor.line_id);
                            }
                            if let Some(focus) =
                                pt.resolve_caret(n, drag.preferred_block, drag.previous_line)
                            {
                                drag.focus_run = Some(focus.run_index);
                                drag.preferred_block = Some(focus.block_id);
                                drag.previous_line = Some(focus.line_id);
                            }
                        }
                        this.sel_drag = Some(drag);
                        if this.box_drag || previous != drag.focus_run {
                            cx.notify();
                        }
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, _ev, _window, cx| {
                    if this.pan_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Right,
                cx.listener(|this, _ev, _window, cx| {
                    if this.pan_drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.scrollbar_drag = None;
                    this.thumbnail_scrollbar_drag = None;
                    this.toc_scrollbar_drag = None;
                    this.toc_drag = None;
                    {
                        let Some(drag) = this.sel_drag.take() else {
                            return;
                        };
                        let dx = f32::from(drag.current_screen.x - drag.start_screen.x);
                        let dy = f32::from(drag.current_screen.y - drag.start_screen.y);
                        if dx.hypot(dy) < 3.0 {
                            cx.notify();
                            return;
                        }
                        this.text_sel = Some(TextSelection {
                            page: drag.page,
                            start_pt: drag.start_pt,
                            end_pt: drag.current_pt,
                            is_box: this.box_drag,
                            run_range: drag.anchor_run.zip(drag.focus_run),
                        });
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _ev, _window, cx| {
                    this.scrollbar_drag = None;
                    this.thumbnail_scrollbar_drag = None;
                    this.toc_scrollbar_drag = None;
                    this.toc_drag = None;
                    if let Some(drag) = this.sel_drag.take() {
                        let dx = f32::from(drag.current_screen.x - drag.start_screen.x);
                        let dy = f32::from(drag.current_screen.y - drag.start_screen.y);
                        if dx.hypot(dy) >= 3.0 {
                            this.text_sel = Some(TextSelection {
                                page: drag.page,
                                start_pt: drag.start_pt,
                                end_pt: drag.current_pt,
                                is_box: this.box_drag,
                                run_range: drag.anchor_run.zip(drag.focus_run),
                            });
                        }
                        cx.notify();
                    }
                }),
            );

        // Find bar overlay (search): shared floating bar matching Markdown & code editors.
        // Deferred so it paints over the page area below the header.
        let root = if self.search_open {
            let query_empty = self.search_query.trim().is_empty();
            let status: Option<SharedString> = if query_empty {
                None
            } else if self.searching {
                Some(self.strings.searching.into())
            } else if self.matches.is_empty() {
                Some("0/0".into())
            } else {
                Some(
                    format!(
                        "{}/{}",
                        self.current_match.map_or(0, |i| i + 1),
                        self.matches.len()
                    )
                    .into(),
                )
            };
            let entity_key = cx.entity_id().as_u64() as usize;
            let view_for_close = cx.entity().downgrade();
            let colors = folio_ui::FindBarColors {
                surface: style.surface,
                card_border: style.card_border,
                input_bg: style.bg,
                input_border: style.border,
                divider: style.divider,
                text: style.header_fg,
                muted: style.header_muted,
                hover: style.hover,
                pressed: style.pressed,
                accent: style.accent,
                danger: style.accent,
                is_dark: style.is_dark,
            };
            let bar = folio_ui::FindBar::new(
                ("pdf-search-bar", entity_key),
                "pdf-search",
                colors,
                self.search_input.clone(),
                ("pdf-find-prev", entity_key),
                self.tip_text(self.strings.prev_match),
                cx.listener(|this, _, _w, cx| this.prev_match(cx)),
                ("pdf-find-next", entity_key),
                self.tip_text(self.strings.next_match),
                cx.listener(|this, _, _w, cx| this.next_match(cx)),
                ("pdf-find-close", entity_key),
                self.tip_text(self.strings.close_find),
                move |window, cx| {
                    let _ = view_for_close.update(cx, |this, cx| this.close_search(window, cx));
                },
            )
            .has_matches(!self.matches.is_empty())
            .status(status)
            .animate_enter(("pdf-search-bar-enter", entity_key));

            root.child(deferred(
                div()
                    .absolute()
                    .top_2p5()
                    .right(px(16.0))
                    .child(bar),
            ))
        } else {
            root
        };

        // Custom overlay scrollbar: a draggable thumb floating over the viewport's
        // right edge. `None` when the whole document fits (or before first layout), so
        // it only appears when there's something to scroll. The track is transparent
        // and event-transparent (no id/handlers) — only the thumb is grabbable.
        let scrollbar = self.scrollbar_metrics().map(|m| {
            let dragging = self.scrollbar_drag.is_some();
            let thumb_bg = Hsla {
                a: 0.45,
                ..style.header_muted
            };
            let thumb_hover = Hsla {
                a: 0.75,
                ..style.header_muted
            };
            div()
                .absolute()
                .top_0()
                .right_0()
                .w(px(16.0))
                .h(px(m.track_h))
                .group("pdf-scrollbar-track")
                .child(
                    div()
                        .id("pdf-scrollbar-thumb")
                        .absolute()
                        .top(px(m.thumb_top))
                        .right(px(2.0))
                        .w(px(SCROLLBAR_W - 4.0))
                        .h(px(m.thumb_h))
                        .rounded(px((SCROLLBAR_W - 4.0) / 2.0))
                        .bg(thumb_bg)
                        .when(!dragging, |s| {
                            s.opacity(0.)
                                .group_hover("pdf-scrollbar-track", |h| h.opacity(1.))
                        })
                        .hover(|h| h.bg(thumb_hover))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                // Remember where on the thumb we grabbed so it tracks the
                                // cursor without jumping; stop propagation so the viewer's
                                // root mouse-down doesn't also start a highlight selection.
                                if let Some(m) = this.scrollbar_metrics() {
                                    window.focus(&this.focus, cx);
                                    this.scrollbar_drag =
                                        Some(f32::from(ev.position.y) - m.track_top - m.thumb_top);
                                }
                                cx.stop_propagation();
                            }),
                        )
                        // `on_drag` + `on_drag_move` (not a bounds-gated root
                        // `on_mouse_move`) so the thumb keeps following the cursor even
                        // when it leaves the element — or the window — mid-drag.
                        .on_drag(ScrollbarDrag, |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| ScrollbarDrag)
                        })
                        .on_drag_move(cx.listener(
                            |this, e: &gpui::DragMoveEvent<ScrollbarDrag>, _window, cx| {
                                let Some(grab) = this.scrollbar_drag else {
                                    return;
                                };
                                let Some(m) = this.scrollbar_metrics() else {
                                    return;
                                };
                                if m.thumb_max_travel <= 0.0 {
                                    return;
                                }
                                let pointer = f32::from(e.event.position.y);
                                let thumb_top =
                                    (pointer - m.track_top - grab).clamp(0.0, m.thumb_max_travel);
                                let scroll_y = thumb_top / m.thumb_max_travel * m.max_scroll;
                                let cur_x = this.scroll.offset().x;
                                this.scroll.set_offset(point(cur_x, px(-scroll_y)));
                                cx.notify();
                            },
                        )),
                )
        });

        // Floating jump buttons above the bottom-right capsule: "scroll to top"
        // (shown past half a viewport from top) and "scroll to bottom" (shown
        // when more than half a viewport remains below).
        let scroll_jump_btns = {
            let viewport_h = f32::from(self.scroll.bounds().size.height);
            let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
            let max_scroll = self
                .scrollbar_metrics()
                .map(|m| m.max_scroll)
                .unwrap_or_else(|| f32::from(self.scroll.max_offset().y).max(0.0));
            let show_top = !paired && viewport_h > 1.0 && scroll_y > viewport_h * 0.5;
            let show_bottom = !paired && viewport_h > 1.0 && max_scroll - scroll_y > viewport_h * 0.5;

            let make_jump_btn =
                |id: &'static str, icon: IconName, tip_text: &'static str| {
                    div()
                        .id(id)
                        .size(px(32.0))
                        .rounded(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(style.surface)
                        .text_color(style.header_fg)
                        .border_1()
                        .border_color(style.card_border)
                        .shadow(style.popover_shadow())
                        .cursor_pointer()
                        .hover(|s| s.bg(style.hover))
                        .child(Icon::new(icon).size(px(15.0)))
                        .folio_tooltip("pdf-scroll-jump", self.tip_text(tip_text))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                };

            (show_top || show_bottom).then(|| {
                div()
                    .id("pdf-scroll-jump-controls")
                    .absolute()
                    .bottom(px(56.0))
                    .right(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .children(show_top.then(|| {
                        make_jump_btn(
                            "pdf-scroll-top",
                            IconName::ChevronUp,
                            self.strings.scroll_top,
                        )
                        .on_click(cx.listener(|this, _, _window, cx| this.go_to_page(0, cx)))
                    }))
                    .children(show_bottom.then(|| {
                        make_jump_btn(
                            "pdf-scroll-bottom",
                            IconName::ChevronDown,
                            self.strings.scroll_bottom,
                        )
                        .on_click(cx.listener(|this, _, _window, cx| this.scroll_to_bottom(cx)))
                    }))
            })
        };

        // Unified left-hand navigation panel with 3-tab icon bar ("全部页面" / "书签" / "文档大纲")

        let (outline_panel, outline_resize_handle) = self.render_outline_sidebar(
            outline_rendered,
            outline_progress,
            current,
            total,
            style,
            window,
            cx,
        );

        let pan_cursor_veil = self.pan_drag.is_some().then(|| {
            div()
                .absolute()
                .inset_0()
                .cursor(gpui::CursorStyle::ClosedHand)
        });

        let scroll = self.scroll.clone();
        let rendered_viewport = (scroll.offset(), scroll.bounds().size);
        let view = cx.weak_entity();
        let stage = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(style.canvas_bg)
            .when(self.pan_drag.is_some(), |s| s.cursor(gpui::CursorStyle::ClosedHand))
            .child(
                div()
                    .id("pdf-scroll")
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .when(self.pan_drag.is_some(), |s| s.cursor(gpui::CursorStyle::ClosedHand))
                    // The page column lives directly on the scroll element
                    // (not nested) so each page is a tracked scroll item —
                    // `point_to_page` reads real bounds via `bounds_for_item`.
                    .flex()
                    .when(!paired, |s| s.flex_col().items_center())
                    .when(paired, |s| {
                        let vp = self.scroll.bounds().size;
                        let width = 2. * page_width + PAGE_GAP;
                        let height = display_height(self.dims[current], page_width)
                            .max(display_height(self.dims[current + 1], page_width));
                        s.flex_row()
                            .when(width <= f32::from(vp.width), |s| s.justify_center())
                            .when(height + 2. * PAGE_PAD_Y <= f32::from(vp.height), |s| s.items_center())
                            .when(height + 2. * PAGE_PAD_Y > f32::from(vp.height), |s| s.items_start())
                    })
                    .gap(px(PAGE_GAP))
                    .py(px(PAGE_PAD_Y))
                    // Scrolling doesn't re-run render on its own; notify so
                    // the next frame re-runs `ensure_window` + page counter.
                    .on_scroll(cx.listener(
                        |this, ev: &gpui::ScrollEvent, _window, cx| {
                            if ev.modifiers.control {
                                let delta = f32::from(ev.delta.pixel_delta(px(20.0)).y);
                                this.set_zoom(
                                    // GPUI reports upward wheel motion as positive.
                                    this.zoom * (delta * 0.001).exp(),
                                    cx,
                                );
                                cx.stop_propagation();
                            } else if this.spread.is_some() {
                                this.turn_with_wheel(ev, cx);
                                cx.stop_propagation();
                            } else {
                                cx.notify();
                            }
                        },
                    ))
                    .children(slots),
            )
            .child(
                gpui::canvas(
                    move |_, window, _| {
                        // The scroll element commits item jumps and clamps its
                        // offset in prepaint, after render chose the page window.
                        if (scroll.offset(), scroll.bounds().size) != rendered_viewport {
                            window.on_next_frame(move |_, cx| {
                                let _ = view.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(scrollbar)
            .children(scroll_jump_btns)
            .child(bottom_right_capsule)
            .children(pan_cursor_veil);

        root.children(outline_panel)
            .children(outline_resize_handle)
            .child(stage)
            .into_any_element()
    }
}

/// The terminal-failure pane: the file name stays in the tab; the pane says
/// why the viewer is empty (instead of an eternal loading indicator).
fn load_failed(style: PdfStyle, title: &'static str, err: SharedString) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(6.))
        .items_center()
        .justify_center()
        .bg(style.bg)
        .child(
            div()
                .text_color(style.placeholder_fg)
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(style.placeholder_fg)
                .max_w(px(520.))
                .child(err),
        )
}

fn loading(style: PdfStyle, label: &'static str) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(style.bg)
        .child(
            div()
                .text_color(style.placeholder_fg)
                .child(label),
        )
}
