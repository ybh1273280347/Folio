//! Left-hand PDF navigation sidebar: outline tree, thumbnail lazy-loader, and 3-tab panel shell.

use folio_ui::FolioTooltipExt as _;
use super::*;

fn thumbnail_range(scroll: &ScrollHandle, len: usize) -> std::ops::Range<usize> {
    let y = f32::from(-scroll.offset().y).max(0.);
    let height = f32::from(scroll.bounds().size.height).max(500.);
    let start = ((y / THUMB_ROW_HEIGHT) as usize).saturating_sub(2).min(len);
    start..(((y + height) / THUMB_ROW_HEIGHT).ceil() as usize + 2).min(len)
}

fn scroll_probe(scroll: &ScrollHandle, cx: &Context<PdfView>) -> impl IntoElement + use<> {
    let scroll = scroll.clone();
    let rendered = (scroll.offset(), scroll.bounds().size);
    let view = cx.weak_entity();
    canvas(move |_, window, _| {
        if rendered != (scroll.offset(), scroll.bounds().size) {
            let view = view.clone();
            window.on_next_frame(move |_, cx| {
                let _ = view.update(cx, |_, cx| cx.notify());
            });
        }
    }, |_, _, _, _| {}).absolute().w_0().h_0()
}

impl PdfView {
    fn effective_outline_mode(&self) -> OutlineMode {
        if self.outline_mode == OutlineMode::Annotations && self.annotations_renderer.is_none() {
            OutlineMode::Thumbnails
        } else {
            self.outline_mode
        }
    }

    fn render_outline_nodes(
        &self,
        nodes: &[PdfOutlineNode],
        depth: usize,
        visible: std::ops::Range<usize>,
        active_index: Option<usize>,
        style: PdfStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let mut out = Vec::new();
        let mut cursor = 0;
        let mut skipped = 0;
        for node in nodes {
            let count = self.outline_sizes[node.index];
            let local = visible.start.saturating_sub(cursor + 1)..visible.end.saturating_sub(cursor + 1);
            let hidden = cursor >= visible.end || cursor + count <= visible.start;
            cursor += count;
            if hidden {
                skipped += count;
                continue;
            }
            if skipped > 0 {
                out.push(div().h(px(skipped as f32 * 29. - 1.)).flex_shrink_0().into_any_element());
                skipped = 0;
            }
            let has_children = !node.children.is_empty();
            let collapsed = has_children && self.collapsed_outline.contains(&node.index);
            let is_active = active_index == Some(node.index)
                || (collapsed
                    && active_index.is_some_and(|target| node.contains_index(target)));
            let idx = node.index;
            let page = node.page;
            let muted = page.is_none();
            let row_bg = if is_active {
                style.hover
            } else {
                Hsla { a: 0.0, ..style.bg }
            };

            let fold = has_children.then(|| {
                folio_ui::sample_disclosure(("pdf-outline-node-fold", idx), !collapsed, window, cx)
            });
            let chevron = if let Some(sample) = fold {
                div()
                    .id(("pdf-outline-fold", idx))
                    .w(px(14.0))
                    .h(px(18.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .text_color(style.header_muted)
                    .hover(move |h| h.text_color(style.header_fg))
                    .cursor_pointer()
                    .child(folio_ui::fold_chevron(sample.open, px(10.), style.header_muted))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        if !this.collapsed_outline.remove(&idx) {
                            this.collapsed_outline.insert(idx);
                        }
                        for node in &this.outline_tree {
                            node.measure(&this.collapsed_outline, &mut this.outline_sizes);
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                div().w(px(14.0)).flex_shrink_0().into_any_element()
            };

            let full_title = node.title.clone();
            let title_truncated = folio_ui::TruncationProbe::new();
            let mut row = div()
                .id(("pdf-toc", idx))
                .h(px(28.)).flex_shrink_0()
                .relative()
                .w_full()
                .min_w_0()
                .px(px(6.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(row_bg)
                .flex()
                .flex_row()
                .items_start()
                .gap(px(4.0))
                .folio_tooltip_when("pdf-outline", full_title, title_truncated.clone())
                .when(is_active, |r| {
                    r.child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(5.0))
                            .bottom(px(5.0))
                            .w(px(2.5))
                            .rounded(px(1.5))
                            .bg(style.accent),
                    )
                })
                .child(chevron)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .text_size(px(12.5))
                        .line_height(px(17.5))
                        .when(is_active, |t| t.font_weight(FontWeight::MEDIUM))
                        .text_color(if is_active {
                            style.header_fg
                        } else if muted {
                            style.header_muted
                        } else {
                            style.header_muted
                        })
                        .child(node.title.clone())
                        .child(folio_ui::measure_text_truncation(
                            node.title.clone(),
                            title_truncated,
                        )),
                );

            if !muted {
                row = row
                    .cursor_pointer()
                    .hover(move |h| h.bg(style.hover).text_color(style.header_fg))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        if let Some(p) = page {
                            this.go_to_page(p, cx);
                        }
                    }));
            }

            let mut group = div().w_full().min_w_0().flex_shrink_0().flex().flex_col().gap(px(1.0)).child(row);
            if let Some(sample) = fold
                && (!collapsed || sample.open > 0.001)
            {
                let (ml, pl) = if depth < 3 { (12.0, 4.0) } else { (10.0, 2.0) };
                let children =
                    self.render_outline_nodes(&node.children, depth + 1, local, active_index, style, window, cx);
                group = group.child(folio_ui::disclosure_body(
                    ("pdf-outline-body", idx),
                    !collapsed,
                    sample,
                    div()
                        .ml(px(ml))
                        .pl(px(pl))
                        .min_w_0()
                        .border_l_1()
                        .border_color(style.divider)
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .children(children),
                    window,
                    cx,
                ));
            }
            out.push(group.into_any_element());
        }
        if skipped > 0 {
            out.push(div().h(px(skipped as f32 * 29. - 1.)).flex_shrink_0().into_any_element());
        }
        out
    }

    pub(super) fn thumbnails_visible(&self) -> bool {
        self.outline_open
            && matches!(
                self.effective_outline_mode(),
                OutlineMode::Thumbnails | OutlineMode::Bookmarks
            )
    }

    pub(super) fn ensure_thumbnails(&mut self, cx: &mut Context<Self>) {
        if !self.thumbnails_visible() || self.dims.is_empty() || self.pdf.is_none() {
            return;
        }
        let wanted: BTreeSet<usize> = match self.effective_outline_mode() {
            OutlineMode::Thumbnails => {
                let offset = f32::from(-self.thumbnail_scroll.offset().y).max(0.0);
                let viewport_h = f32::from(self.thumbnail_scroll.bounds().size.height).max(500.0);
                let start = ((offset / THUMB_ROW_HEIGHT) as usize).saturating_sub(2);
                let end = (((offset + viewport_h) / THUMB_ROW_HEIGHT).ceil() as usize + 2)
                    .min(self.dims.len());
                (start..end).collect()
            }
            OutlineMode::Bookmarks => {
                let bookmarked: Vec<usize> = self
                    .bookmarks
                    .iter()
                    .copied()
                    .filter(|&page| page < self.dims.len())
                    .collect();
                let offset = f32::from(-self.bookmark_scroll.offset().y).max(0.0);
                let viewport_h = f32::from(self.bookmark_scroll.bounds().size.height).max(500.0);
                let start = ((offset / THUMB_ROW_HEIGHT) as usize).saturating_sub(2);
                let end = (((offset + viewport_h) / THUMB_ROW_HEIGHT).ceil() as usize + 2)
                    .min(bookmarked.len());
                bookmarked[start.min(end)..end].iter().copied().collect()
            }
            OutlineMode::Directory | OutlineMode::Annotations => return,
        };
        for (index, image) in self.thumbnails.iter_mut().enumerate() {
            if !wanted.contains(&index) {
                if let Some(image) = image.take() {
                    self.pending_drops.push(image);
                }
            }
        }
        let pdf = self
            .pdf
            .as_ref()
            .expect("loaded PDF has a document")
            .clone();
        let generation = self.document_generation;
        for index in wanted {
            if self.thumbnails[index].is_some() || self.thumbnail_loading[index] {
                continue;
            }
            self.thumbnail_loading[index] = true;
            let pdf = pdf.clone();
            let scale = THUMB_WIDTH / self.dims[index].0.max(1.0);
            cx.spawn(async move |this, cx| {
                let thumbnail = cx
                    .background_executor()
                    .spawn(async move { render_page(&pdf, index, scale) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.document_generation != generation {
                        return;
                    }
                    this.thumbnail_loading[index] = false;
                    match thumbnail {
                        Ok(image) if this.thumbnails_visible() => this.thumbnails[index] = Some(image),
                        Ok(_) => {}
                        Err(error) => log::error!("PDF thumbnail: {error}"),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn render_thumbnail_card(
        &self,
        id_prefix: &'static str,
        index: usize,
        current: usize,
        style: PdfStyle,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (width, height) = self.dims[index];
        let max_w = (self.toc_width - 32.0).clamp(124.0, 172.0);
        let max_h = THUMB_ROW_HEIGHT - 16.0;
        let scale = (max_w / width.max(1.0)).min(max_h / height.max(1.0));
        let thumb_w = width * scale;
        let thumb_h = height * scale;
        let page = self.thumbnails[index].clone();
        let is_current = index == current;
        let is_bookmarked = self.bookmarks.contains(&index);
        let group_name = SharedString::from(format!("{id_prefix}-group-{index}"));
        let badge_bg = Hsla {
            a: if style.is_dark { 0.86 } else { 0.90 },
            ..style.surface
        };
        let bookmark_btn = div()
            .id(SharedString::from(format!("{id_prefix}-bm-{index}")))
            .absolute()
            .top(px(5.0))
            .right(px(5.0))
            .size(px(24.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(is_bookmarked, |btn| {
                btn.bg(badge_bg)
                    .border_1()
                    .border_color(Hsla { a: 0.35, ..style.accent })
                    .text_color(style.accent)
                    .hover(move |s| s.bg(style.accent_tint()))
            })
            .when(!is_bookmarked, |btn| {
                btn.opacity(0.0)
                    .group_hover(group_name.clone(), |s| s.opacity(1.0))
                    .bg(badge_bg)
                    .border_1()
                    .border_color(style.border)
                    .text_color(style.header_muted)
                    .hover(move |s| {
                        s.text_color(style.accent)
                            .border_color(Hsla { a: 0.4, ..style.accent })
                    })
            })
            .child(Icon::new(IconName::Bookmark).size(px(13.0)))
            .folio_tooltip(
                "pdf-sidebar",
                self.tip_text(if is_bookmarked {
                    self.strings.remove_bookmark
                } else {
                    self.strings.add_bookmark
                }),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _window, cx| {
                cx.stop_propagation();
                this.toggle_page_bookmark(index, cx);
            }));

        let page_badge = div()
            .absolute()
            .left(px(6.0))
            .bottom(px(5.0))
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(badge_bg)
            .text_size(px(11.0))
            .font_weight(if is_current {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(if is_current {
                style.accent
            } else {
                style.header_muted
            })
            .child(format!("{}", index + 1));

        let card_content = match page {
            Some(page) => img(page).w(px(thumb_w)).h(px(thumb_h)).into_any_element(),
            None => div()
                .w(px(thumb_w))
                .h(px(thumb_h))
                .flex()
                .items_center()
                .justify_center()
                .bg(style.placeholder_bg)
                .text_color(style.placeholder_fg)
                .child("…")
                .into_any_element(),
        };

        div()
            .id(SharedString::from(format!("{id_prefix}-{index}")))
            .group(group_name)
            .w_full()
            .h(px(THUMB_ROW_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(
                div()
                    .relative()
                    .w(px(thumb_w))
                    .h(px(thumb_h))
                    .rounded(px(6.0))
                    .when(is_current, |card| {
                        card.border_2().border_color(style.accent)
                    })
                    .when(!is_current, |card| {
                        card.border_1()
                            .border_color(style.border)
                            .hover(move |s| s.border_color(Hsla { a: 0.5, ..style.accent }))
                    })
                    .shadow(style.page_shadow())
                    .overflow_hidden()
                    .child(card_content)
                    .child(bookmark_btn)
                    .child(page_badge),
            )
            .on_click(cx.listener(move |this, _, _window, cx| this.go_to_page(index, cx)))
            .into_any_element()
    }

    /// Whether the document has an outline (bookmarks) to show.

    pub(super) fn render_outline_sidebar(
        &mut self,
        outline_rendered: bool,
        outline_progress: f32,
        current: usize,
        total: usize,
        style: PdfStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<gpui::AnyElement>, Option<gpui::AnyElement>) {
        let outline_mode = self.effective_outline_mode();
        let has_outline = self.has_outline();
        let outline_panel = outline_rendered.then(|| {
            let body: gpui::AnyElement = match outline_mode {
                OutlineMode::Directory => {
                    if !has_outline {
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .px(px(16.0))
                            .text_color(style.header_muted)
                            .child(Icon::new(IconName::ListTree).size(px(22.0)).opacity(0.45))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .child(self.strings.no_outline),
                            )
                            .into_any_element()
                    } else {
                        let y = f32::from(-self.toc_scroll.offset().y).max(0.);
                        let height = f32::from(self.toc_scroll.bounds().size.height).max(500.);
                        let visible = ((y / 29.) as usize).saturating_sub(8)..((y + height) / 29.) as usize + 9;
                        let active_index = self
                            .outline
                            .iter()
                            .enumerate()
                            .rfind(|(_, item)| item.page.is_some_and(|p| p <= current))
                            .map(|(i, _)| i);
                        let nodes = self.render_outline_nodes(&self.outline_tree, 0, visible, active_index, style, window, cx);
                        let toc_scrollbar = self.render_overlay_scrollbar(
                            "pdf-toc-scrollbar-thumb",
                            &style,
                            TocScrollbarDrag,
                            self.toc_scroll.clone(),
                            |this| this.toc_scrollbar_drag,
                            |this, v| this.toc_scrollbar_drag = v,
                            None,
                            cx,
                        );
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                div()
                                    .id("pdf-toc")
                                    .size_full()
                                    .min_w_0()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.toc_scroll)
                                    .child(scroll_probe(&self.toc_scroll, cx))
                                    .on_scroll(cx.listener(|_this, _event, _window, cx| {
                                        cx.notify();
                                    }))
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.0))
                                    .children(nodes),
                            )
                            .children(toc_scrollbar)
                            .into_any_element()
                    }
                }
                OutlineMode::Thumbnails => {
                    let range = thumbnail_range(&self.thumbnail_scroll, total);
                    let rows = range.clone()
                        .map(|index| self.render_thumbnail_card("pdf-thumb", index, current, style, cx))
                        .collect::<Vec<_>>();
                    let thumbnail_scrollbar = self.render_overlay_scrollbar(
                        "pdf-thumbnail-scrollbar-thumb",
                        &style,
                        ThumbnailScrollbarDrag,
                        self.thumbnail_scroll.clone(),
                        |this| this.thumbnail_scrollbar_drag,
                        |this, v| this.thumbnail_scrollbar_drag = v,
                        Some(|this, cx| this.ensure_thumbnails(cx)),
                        cx,
                    );
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("pdf-thumbnail-scroll")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.thumbnail_scroll)
                                .child(scroll_probe(&self.thumbnail_scroll, cx))
                                .child(div().h(px(range.start as f32 * THUMB_ROW_HEIGHT)))
                                .px(px(8.0))
                                .py(px(8.0))
                                .on_scroll(cx.listener(|this, _event, _window, cx| {
                                    this.ensure_thumbnails(cx);
                                    cx.notify();
                                }))
                                .children(rows)
                                .child(div().h(px((total - range.end) as f32 * THUMB_ROW_HEIGHT))),
                        )
                        .children(thumbnail_scrollbar)
                        .into_any_element()
                }
                OutlineMode::Bookmarks => {
                    let bookmarked_pages: Vec<usize> = self
                        .bookmarks
                        .iter()
                        .copied()
                        .filter(|&page| page < total)
                        .collect();
                    if bookmarked_pages.is_empty() {
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(8.0))
                            .px(px(16.0))
                            .text_color(style.header_muted)
                            .child(Icon::new(IconName::Bookmark).size(px(22.0)).opacity(0.45))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .child(self.strings.no_bookmarks),
                            )
                            .into_any_element()
                    } else {
                        let range = thumbnail_range(&self.bookmark_scroll, bookmarked_pages.len());
                        let rows = bookmarked_pages[range.clone()]
                            .iter().copied()
                            .map(|index| {
                                self.render_thumbnail_card("pdf-bm", index, current, style, cx)
                            })
                            .collect::<Vec<_>>();
                        let bookmark_scrollbar = self.render_overlay_scrollbar(
                            "pdf-bookmark-scrollbar-thumb",
                            &style,
                            ThumbnailScrollbarDrag,
                            self.bookmark_scroll.clone(),
                            |this| this.bookmark_scrollbar_drag,
                            |this, v| this.bookmark_scrollbar_drag = v,
                            Some(|this, cx| this.ensure_thumbnails(cx)),
                            cx,
                        );
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("pdf-bookmark-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.bookmark_scroll)
                                    .child(scroll_probe(&self.bookmark_scroll, cx))
                                    .child(div().h(px(range.start as f32 * THUMB_ROW_HEIGHT)))
                                    .px(px(8.0))
                                    .py(px(8.0))
                                    .on_scroll(cx.listener(|this, _event, _window, cx| {
                                        this.ensure_thumbnails(cx);
                                        cx.notify();
                                    }))
                                    .children(rows)
                                    .child(div().h(px((bookmarked_pages.len() - range.end) as f32 * THUMB_ROW_HEIGHT))),
                            )
                            .children(bookmark_scrollbar)
                            .into_any_element()
                    }
                }
                OutlineMode::Annotations => {
                    if let Some(renderer) = self.annotations_renderer.clone() {
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(renderer(window, cx))
                            .into_any_element()
                    } else {
                        div().flex_1().min_h_0().into_any_element()
                    }
                }
            };

            let tab_selection = self.outline_tab_selection.clone();
            let indicator_layer = tab_selection
                .layer(outline_mode, style.accent)
                .radius(px(1.5))
                .map_bounds(|raw, row| {
                    let bar_w = (f32::from(raw.size.width) * 0.46).clamp(24.0, 36.0);
                    let bar_h = 2.5_f32;
                    let local_x = f32::from(raw.origin.x)
                        + (f32::from(raw.size.width) - bar_w) * 0.5;
                    let local_y = (f32::from(row.size.height) - bar_h).max(0.0);
                    Bounds::new(
                        point(px(local_x), px(local_y)),
                        size(px(bar_w), px(bar_h)),
                    )
                });

            let make_tab = |id: &'static str,
                            icon: IconName,
                            mode: OutlineMode,
                            tip_text: &'static str,
                            cx: &mut Context<Self>| {
                let active = outline_mode == mode;
                let tab_selection = tab_selection.clone();
                div()
                    .id(id)
                    .relative()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(if active {
                        style.accent
                    } else {
                        style.header_muted
                    })
                    .hover(move |s| {
                        s.text_color(if active {
                            style.accent
                        } else {
                            style.header_fg
                        })
                    })
                    .when(active, |tab| {
                        tab.child(tab_selection.marker())
                    })
                    .child(Icon::new(icon).size(px(16.0)))
                    .folio_tooltip("pdf-sidebar", self.tip_text(tip_text))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.set_outline_mode(mode, cx);
                    }))
            };

            let has_annotations = self.annotations_renderer.is_some();
            let header_title: SharedString = match outline_mode {
                OutlineMode::Thumbnails => self.strings.all_pages.into(),
                OutlineMode::Bookmarks => self.strings.bookmarks.into(),
                OutlineMode::Directory => self.strings.outline.into(),
                OutlineMode::Annotations => {
                    (self.strings.annotations_count)(self.annotation_count).into()
                }
            };

            let header = div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(36.0))
                        .px(px(14.0))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(style.header_fg)
                                .child(header_title),
                        ),
                )
                .child(
                    div()
                        .relative()
                        .h(px(34.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(style.divider)
                        .child(make_tab(
                            "pdf-outline-view-thumbs",
                            IconName::LayoutGrid,
                            OutlineMode::Thumbnails,
                            self.strings.all_pages,
                            cx,
                        ))
                        .child(make_tab(
                            "pdf-outline-view-bookmarks",
                            IconName::Bookmark,
                            OutlineMode::Bookmarks,
                            self.strings.bookmarks,
                            cx,
                        ))
                        .child(make_tab(
                            "pdf-outline-view-dir",
                            IconName::ListTree,
                            OutlineMode::Directory,
                            self.strings.outline,
                            cx,
                        ))
                        .when(has_annotations, |bar| {
                            bar.child(make_tab(
                                "pdf-outline-view-annotations",
                                IconName::MessageSquareText,
                                OutlineMode::Annotations,
                                self.strings.annotations,
                                cx,
                            ))
                        })
                        .child(indicator_layer),
                );

            let panel_w = self.toc_width;
            let inner_panel = div()
                .id("pdf-outline-panel")
                .relative()
                .flex_shrink_0()
                .w(px(panel_w))
                .h_full()
                .flex()
                .flex_col()
                .bg(style.bg)
                .border_r_1()
                .border_color(style.divider)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(header)
                .child(body);

            div()
                .relative()
                .w(px(panel_w * outline_progress))
                .h_full()
                .flex_shrink_0()
                .overflow_hidden()
                .child(
                    div()
                        .relative()
                        .w(px(panel_w))
                        .h_full()
                        .left(px(-panel_w * (1.0 - outline_progress)))
                        .opacity(0.6 + 0.4 * outline_progress)
                        .child(inner_panel),
                )
        });

        let outline_resize_handle = (self.outline_open && outline_progress >= 0.999).then(|| {
            div()
                .id("pdf-toc-resize")
                .w(px(5.0))
                .ml(px(-3.0))
                .flex_shrink_0()
                .h_full()
                .cursor_col_resize()
                .hover(|s| s.bg(style.hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, _window, cx| {
                        this.toc_drag = Some((f32::from(ev.position.x), this.toc_width));
                        cx.stop_propagation();
                    }),
                )
                .on_drag(TocResizeDrag, |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| TocResizeDrag)
                })
                .on_drag_move(cx.listener(
                    |this, e: &gpui::DragMoveEvent<TocResizeDrag>, _window, cx| {
                        if let Some((start_x, start_w)) = this.toc_drag {
                            let delta = f32::from(e.event.position.x) - start_x;
                            this.toc_width = (start_w + delta).clamp(168.0, 480.0);
                            this.outline_tab_selection.reset();
                            cx.notify();
                        }
                    },
                ))
        });
        (
            outline_panel.map(|el| el.into_any_element()),
            outline_resize_handle.map(|el| el.into_any_element()),
        )
    }
}
