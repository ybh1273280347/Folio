use super::*;

impl ScholarPane {
    pub(super) fn render_paper_card(
        &self,
        idx: usize,
        card_data: &PreparedPaperCard,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let paper = &card_data.paper;
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let divider = palette.subtle_divider();
        let card_hover = fg_alpha(palette.text, if palette.is_dark() { 0.03 } else { 0.02 });
        let chip_accent_bg = fg_alpha(palette.accent, if palette.is_dark() { 0.18 } else { 0.1 });
        let hover_bg = gpui_kit::rgb(palette.hover);

        let key = paper.paper_key.as_str();
        let expanded = self.expanded_cards.contains(key);
        let authors_expanded = self.expanded_authors.contains(key);
        let is_busy = self.busy_downloads.contains(key);
        let is_refreshing = self.refreshing_papers.contains(key);

        let imported_pdf_rel = self.imported_pdfs.get(key).cloned().or_else(|| {
            paper
                .arxiv_id
                .as_deref()
                .and_then(|id| self.imported_pdfs.get(id).cloned())
        });
        let imported_latex_rel = self.imported_latex.get(key).cloned().or_else(|| {
            paper
                .arxiv_id
                .as_deref()
                .and_then(|id| self.imported_latex.get(id).cloned())
        });
        let has_imported = imported_pdf_rel.is_some() || imported_latex_rel.is_some();

        let shown_authors = if authors_expanded {
            card_data.authors_full.clone()
        } else {
            card_data.authors_short.clone()
        };
        let hidden_authors = card_data.hidden_authors;

        let pane_entity = cx.entity();

        let mut card = div()
            .id(SharedString::from(format!("scholar-card-{idx}")))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .px(SPACING.inset)
            .py(SPACING.inset_surface)
            .when(idx > 0, |el| el.border_t_1().border_color(divider))
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .hover(move |st| st.bg(card_hover));

        // Row 1: Title (selectable) + imported status dot
        let card_uid = format!("{}-{idx}-{}", self.search_gen, card_data.paper_key);
        card = card.child(
            div()
                .w_full()
                .flex()
                .items_start()
                .justify_between()
                .gap(SPACING.stack)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(15.))
                        .line_height(relative(1.4))
                        .font_semibold()
                        .text_color(text)
                        .cursor(CursorStyle::IBeam)
                        .child(
                            SelectableText::new(
                                SharedString::from(format!("scholar-title-text-{card_uid}")),
                                card_data.title.clone(),
                            )
                            .in_paint_order(),
                        ),
                )
                .when(has_imported, |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .pt(px(3.))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child(div().size(px(6.)).rounded_full().bg(gpui_kit::rgb(0x22c55e)))
                            .child(s::BADGE_IMPORTED.get()),
                    )
                }),
        );

        // Row 2: Authors (selectable, wraps cleanly within narrow panes, expandable if >6)
        if !shown_authors.is_empty() {
            let auth_key = card_data.paper_key.clone();
            card = card.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(SPACING.inline_tight)
                    .text_size(px(12.5))
                    .line_height(relative(1.42))
                    .text_color(muted)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .cursor(CursorStyle::IBeam)
                            .child(
                                SelectableText::new(
                                    SharedString::from(format!(
                                        "scholar-authors-text-{card_uid}-{authors_expanded}"
                                    )),
                                    shown_authors,
                                )
                                .in_paint_order(),
                            ),
                    )
                    .when(hidden_authors > 0, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("scholar-more-auth-{idx}")))
                                .flex_shrink_0()
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(RADIUS.chip)
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(accent)
                                .hover(move |st| st.bg(hover_bg))
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    if !pane.expanded_authors.remove(auth_key.as_ref()) {
                                        pane.expanded_authors.insert(auth_key.to_string());
                                    }
                                    cx.notify();
                                }))
                                .child(if authors_expanded {
                                    s::BTN_COLLAPSE.get().to_string()
                                } else {
                                    format!("+{hidden_authors}")
                                }),
                        )
                    }),
            );
        }

        // Row 3: Highlighted citation count badge + wrapping metadata line
        if !card_data.meta_line.is_empty() || card_data.citations_label.is_some() {
            let cite_bg = if palette.is_dark() {
                fg_alpha(0xf59e0b, 0.16)
            } else {
                fg_alpha(0xd97706, 0.11)
            };
            let cite_fg = gpui_kit::rgb(if palette.is_dark() { 0xfbbf24 } else { 0xb45309 });

            let mut meta_row = div()
                .w_full()
                .min_w_0()
                .flex()
                .items_start()
                .gap(SPACING.inline)
                .text_size(px(12.))
                .line_height(relative(1.42))
                .text_color(muted);

            if let Some(cites_label) = &card_data.citations_label {
                meta_row = meta_row.child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.))
                        .py(px(1.5))
                        .rounded(RADIUS.chip)
                        .bg(cite_bg)
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(11.5))
                        .font_semibold()
                        .text_color(cite_fg)
                        .child(
                            gpui_kit::component::Icon::empty()
                                .path("icons/folio-quote.svg")
                                .size(px(11.))
                                .text_color(cite_fg),
                        )
                        .child(cites_label.clone()),
                );
            }

            if !card_data.meta_line.is_empty() {
                meta_row = meta_row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(card_data.citations_label.is_some(), |d| d.pt(px(1.5)))
                        .cursor(CursorStyle::IBeam)
                        .child(
                            SelectableText::new(
                                SharedString::from(format!("scholar-meta-text-{card_uid}")),
                                card_data.meta_line.clone(),
                            )
                            .in_paint_order(),
                        ),
                );
            }

            card = card.child(meta_row);
        }

        // Row 4: TLDR (selectable, rendered on demand only when present)
        if let Some(tldr) = &card_data.tldr {
            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .flex_shrink_0()
                            .mt(px(2.))
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(chip_accent_bg)
                            .text_size(px(10.5))
                            .font_semibold()
                            .text_color(accent)
                            .child("TLDR"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .line_height(relative(1.48))
                            .text_color(text)
                            .cursor(CursorStyle::IBeam)
                            .child(
                                SelectableText::new(
                                    SharedString::from(format!("scholar-tldr-text-{card_uid}")),
                                    tldr.clone(),
                                )
                                .in_paint_order(),
                            ),
                    ),
            );
        }

        // Row 5: Abstract (selectable, 3-line preview, click link to expand/collapse in place)
        let has_extras = card_data.extras_line.is_some();
        if let Some(display_abs) = if expanded {
            card_data.abstract_full.clone()
        } else {
            card_data.abstract_preview.clone()
        } {
            let show_toggle = card_data.abstract_truncated || has_extras;
            let exp_key = card_data.paper_key.clone();
            card = card.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .text_size(px(12.5))
                            .line_height(relative(1.52))
                            .text_color(fg_alpha(palette.text, 0.86))
                            .cursor(CursorStyle::IBeam)
                            .child(
                                SelectableText::new(
                                    SharedString::from(format!(
                                        "scholar-abs-text-{card_uid}-{expanded}"
                                    )),
                                    display_abs,
                                )
                                .in_paint_order(),
                            ),
                    )
                    .when(show_toggle, |col| {
                        col.child(
                            div()
                                .id(SharedString::from(format!("scholar-expand-{idx}")))
                                .w(px(56.))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(accent)
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    if !pane.expanded_cards.remove(exp_key.as_ref()) {
                                        pane.expanded_cards.insert(exp_key.to_string());
                                    }
                                    cx.notify();
                                }))
                                .child(if expanded {
                                    s::BTN_COLLAPSE.get()
                                } else {
                                    s::BTN_EXPAND.get()
                                }),
                        )
                    }),
            );
        }

        // Expanded extra metadata (DOI, comments)
        if expanded
            && let Some(extras) = &card_data.extras_line
        {
            card = card.child(
                div()
                    .w_full()
                    .min_w_0()
                    .pt(px(2.))
                    .text_size(px(11.5))
                    .text_color(muted)
                    .cursor(CursorStyle::IBeam)
                    .child(
                        SelectableText::new(
                            SharedString::from(format!("scholar-extras-text-{card_uid}")),
                            extras.clone(),
                        )
                        .in_paint_order(),
                    ),
            );
        }

        // Row 6: Quick action bar (primary PDF CTA first, lightweight secondary actions after)
        let mut actions_left = div()
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .flex_wrap();

        // Primary action: Import / Open PDF
        if let Some(rel_pdf) = imported_pdf_rel {
            let rel_open = rel_pdf.clone();
            let rel_split = rel_pdf.clone();
            actions_left = actions_left.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        Button::new(SharedString::from(format!("scholar-open-pdf-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .px(SPACING.inline)
                            .rounded(RADIUS.chip)
                            .bg(chip_accent_bg)
                            .text_size(px(12.))
                            .text_color(accent)
                            .icon(crate::ui::icon(IconName::BookOpenText).size(px(12.5)))
                            .label(s::BTN_OPEN_PDF.get())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ScholarPaneEvent::OpenImportedFile {
                                    rel_path: rel_open.clone(),
                                    split: false,
                                });
                            })),
                    )
                    .child(with_folio_tooltip(
                        SharedString::from(format!("scholar-split-pdf-tip-{idx}")),
                        "scholar-card",
                        s::BTN_OPEN_SPLIT.get(),
                        Button::new(SharedString::from(format!("scholar-split-pdf-{idx}")))
                            .ghost()
                            .compact()
                            .size(px(26.))
                            .rounded(RADIUS.chip)
                            .icon(crate::ui::icon(IconName::Columns2).size(px(13.)))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ScholarPaneEvent::OpenImportedFile {
                                    rel_path: rel_split.clone(),
                                    split: true,
                                });
                            })),
                    )),
            );
        } else if card_data.has_pdf {
            let p_default = Arc::clone(paper);
            let p_custom = Arc::clone(paper);
            let e = pane_entity.clone();
            actions_left = actions_left.child(
                div()
                    .flex()
                    .items_center()
                    .rounded(RADIUS.chip)
                    .bg(chip_accent_bg)
                    .child(
                        Button::new(SharedString::from(format!("scholar-dl-pdf-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .px(SPACING.inline)
                            .rounded(RADIUS.chip)
                            .text_size(px(12.))
                            .text_color(accent)
                            .icon(crate::ui::icon(IconName::FileDown).size(px(12.5)))
                            .label(if is_busy {
                                s::BTN_DOWNLOADING.get()
                            } else {
                                s::BTN_IMPORT_PDF.get()
                            })
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                if pane.busy_downloads.contains(&p_default.paper_key) {
                                    return;
                                }
                                cx.emit(ScholarPaneEvent::ImportPdf {
                                    paper: Arc::clone(&p_default),
                                    custom_dir: false,
                                });
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("scholar-pdf-menu-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .w(px(20.))
                            .rounded(RADIUS.chip)
                            .text_color(accent)
                            .icon(crate::ui::icon(IconName::ChevronDown).size(px(11.)))
                            .folio_dropdown_menu(move |menu, _, _| {
                                let e1 = e.clone();
                                let p1 = Arc::clone(&p_custom);
                                menu.min_w(px(156.)).item(
                                    FolioMenuItem::new(s::BTN_IMPORT_PDF_TO.get())
                                        .icon(IconName::FolderOpen)
                                        .on_click(move |_, _, cx| {
                                            e1.update(cx, |_, cx| {
                                                cx.emit(ScholarPaneEvent::ImportPdf {
                                                    paper: Arc::clone(&p1),
                                                    custom_dir: true,
                                                });
                                            });
                                        }),
                                )
                            }),
                    ),
            );
        }

        // Secondary action: Cite (opens BibTeX preview modal)
        let paper_for_cite = Arc::clone(paper);
        actions_left = actions_left.child(
            Button::new(SharedString::from(format!("scholar-cite-{idx}")))
                .ghost()
                .compact()
                .h(px(26.))
                .px(SPACING.inline)
                .rounded(RADIUS.chip)
                .text_size(px(12.))
                .text_color(muted)
                .icon(
                    gpui_kit::component::Icon::empty()
                        .path("icons/folio-quote.svg")
                        .size(px(12.)),
                )
                .label(s::BTN_CITE.get())
                .on_click(cx.listener(move |pane, _, window, cx| {
                    pane.open_cite_modal(Arc::clone(&paper_for_cite), window, cx);
                })),
        );

        // Secondary action: Import / Open LaTeX source (only when arXiv & not known pdf_only)
        if let Some(rel_tex) = imported_latex_rel {
            actions_left = actions_left.child(
                Button::new(SharedString::from(format!("scholar-open-tex-{idx}")))
                    .ghost()
                    .compact()
                    .h(px(26.))
                    .px(SPACING.inline)
                    .rounded(RADIUS.chip)
                    .bg(chip_accent_bg)
                    .text_size(px(12.))
                    .text_color(accent)
                    .icon(crate::ui::icon(IconName::FileCode).size(px(12.5)))
                    .label(s::BTN_OPEN_LATEX.get())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ScholarPaneEvent::OpenImportedFile {
                            rel_path: rel_tex.clone(),
                            split: false,
                        });
                    })),
            );
        } else if card_data.has_latex {
            let p_default = Arc::clone(paper);
            let p_proj = Arc::clone(paper);
            let p_custom = Arc::clone(paper);
            let e = pane_entity.clone();
            actions_left = actions_left.child(
                div()
                    .flex()
                    .items_center()
                    .rounded(RADIUS.chip)
                    .child(
                        Button::new(SharedString::from(format!("scholar-dl-tex-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .px(SPACING.inline)
                            .rounded(RADIUS.chip)
                            .text_size(px(12.))
                            .text_color(muted)
                            .icon(crate::ui::icon(IconName::FileCode).size(px(12.5)))
                            .label(if is_busy {
                                s::BTN_DOWNLOADING.get()
                            } else {
                                s::BTN_IMPORT_LATEX.get()
                            })
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                if pane.busy_downloads.contains(&p_default.paper_key) {
                                    return;
                                }
                                cx.emit(ScholarPaneEvent::ImportLatex {
                                    paper: Arc::clone(&p_default),
                                    as_new_project: false,
                                    custom_dir: false,
                                });
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("scholar-tex-menu-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .w(px(20.))
                            .rounded(RADIUS.chip)
                            .text_color(muted)
                            .icon(crate::ui::icon(IconName::ChevronDown).size(px(11.)))
                            .folio_dropdown_menu(move |menu, _, _| {
                                let e1 = e.clone();
                                let e2 = e.clone();
                                let p1 = Arc::clone(&p_proj);
                                let p2 = Arc::clone(&p_custom);
                                menu.min_w(px(196.))
                                    .item(
                                        FolioMenuItem::new(s::BTN_IMPORT_LATEX_PROJECT.get())
                                            .icon(IconName::FolderPlus)
                                            .on_click(move |_, _, cx| {
                                                e1.update(cx, |_, cx| {
                                                    cx.emit(ScholarPaneEvent::ImportLatex {
                                                        paper: Arc::clone(&p1),
                                                        as_new_project: true,
                                                        custom_dir: true,
                                                    });
                                                });
                                            }),
                                    )
                                    .item(
                                        FolioMenuItem::new(s::BTN_IMPORT_LATEX_TO.get())
                                            .icon(IconName::FolderOpen)
                                            .on_click(move |_, _, cx| {
                                                e2.update(cx, |_, cx| {
                                                    cx.emit(ScholarPaneEvent::ImportLatex {
                                                        paper: Arc::clone(&p2),
                                                        as_new_project: false,
                                                        custom_dir: true,
                                                    });
                                                });
                                            }),
                                    )
                            }),
                    ),
            );
        }

        // Right-aligned pure icon buttons + Tooltips (UI_UX_DESIGN §4)
        let mut actions_right = div().flex().items_center().gap(px(2.)).flex_shrink_0();
        if let Some(web_url) = card_data.web_url.clone() {
            actions_right = actions_right.child(with_folio_tooltip(
                SharedString::from(format!("scholar-ext-tip-{idx}")),
                "scholar-card",
                s::TIP_OPEN_BROWSER.get(),
                Button::new(SharedString::from(format!("scholar-ext-{idx}")))
                    .ghost()
                    .compact()
                    .size(px(26.))
                    .rounded(RADIUS.chip)
                    .icon(crate::ui::icon(IconName::ExternalLink).size(px(13.)))
                    .on_click(move |_, _, cx| {
                        cx.open_url(&web_url);
                    }),
            ));
        }
        let refresh_key = card_data.paper_key.clone();
        actions_right = actions_right.child(with_folio_tooltip(
            SharedString::from(format!("scholar-refresh-tip-{idx}")),
            "scholar-card",
            s::TIP_REFRESH_PAPER.get(),
            Button::new(SharedString::from(format!("scholar-refresh-{idx}")))
                .ghost()
                .compact()
                .size(px(26.))
                .rounded(RADIUS.chip)
                .when(is_refreshing, |b| b.text_color(accent))
                .icon(crate::ui::icon(IconName::RefreshCw).size(px(13.)))
                .on_click(cx.listener(move |pane, _, _, cx| {
                    pane.force_refresh_single(refresh_key.to_string(), cx);
                })),
        ));

        card = card.child(
            div()
                .w_full()
                .pt(px(2.))
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACING.inline)
                .child(actions_left)
                .child(actions_right),
        );

        card.into_any_element()
    }
}
