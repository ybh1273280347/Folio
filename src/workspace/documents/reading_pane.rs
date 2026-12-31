//! Reading split-pane opening, closing, width persistence, and rendering.

use super::*;
use crate::ui::FolioTooltipExt as _;

impl Workspace {
    pub(in crate::workspace) fn open_reading_pane(
        &mut self,
        file: &ProjectFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneKey> {
        self.open_reading_pane_with_width(file, None, window, cx)
    }

    pub(in crate::workspace) fn open_reading_pane_with_width(
        &mut self,
        file: &ProjectFile,
        initial_width: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneKey> {
        if self.documents.tabs.is_empty() {
            return match self.open_file(file, window, cx) {
                Ok(()) => Some(PaneKey::tab(&file.path)),
                Err(error) => {
                    self.report(error, cx);
                    None
                }
            };
        }
        if self.documents.reading_panes.contains(&file.path) {
            let key = PaneKey::reading(&file.path);
            if let Some(pane) = self.documents.markdown_panes.get(&key) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(pane) = self.documents.canvas_panes.get(&key) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(pane) = self.documents.base_panes.get(&key) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some((editor, _)) = self.documents.reading_editors.get(&file.path) {
                editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
            return Some(key);
        }
        let key = PaneKey::reading(&file.path);
        if let Err(error) = self.mount_document_pane(&key, window, cx) {
            self.report(error, cx);
            return None;
        }
        if self.projects.directory().is_none() && files::is_markdown(&file.path) {
            self.refresh_active_markdown_backlinks(cx);
        }
        if let Some(width) = initial_width {
            self.documents
                .reading_pane_initial_widths
                .insert(file.path.clone(), width);
        }
        if let Err(error) = self.projects.record_loose_file(&file.path) {
            self.report(error, cx);
        }
        self.documents.reading_panes.push(file.path.clone());
        if self.projects.directory().is_none() {
            self.mark_database_dirty(cx);
        }
        self.documents.clear_reading_focus();
        if let Some(pane) = self.documents.markdown_panes.get(&key) {
            pane.update(cx, |pane, cx| pane.focus(window, cx));
        } else if let Some(pane) = self.documents.canvas_panes.get(&key) {
            pane.update(cx, |pane, cx| pane.focus(window, cx));
        } else if let Some((editor, _)) = self.documents.reading_editors.get(&file.path) {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
        }
        cx.notify();
        Some(key)
    }

    pub(in crate::workspace) fn close_reading_pane(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_document_pane(path, PaneRole::Reading, false, window, cx);
    }

    pub(in crate::workspace) fn render_reading_pane(&self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let close = path.to_owned();
        let key = PaneKey::reading(path);
        let pdf = self.documents.pdf_panes.get(&key);
        let is_pdf = pdf.is_some();
        let markdown = self.documents.markdown_panes.get(&key);
        let html = self.documents.html_panes.get(&key);
        let canvas = self.documents.canvas_panes.get(&key);
        let base = self.documents.base_panes.get(&key);
        let reading_editor = self.documents.reading_editors.get(path).map(|(editor, _)| editor);
        let document = self.documents.open.get(path);
        let show_background =
            self.has_visible_background() && (markdown.is_some() || reading_editor.is_some());
        let source = self.document_path(path);
        let filename = Path::new(path)
            .file_name()
            .expect("reading pane has filename")
            .to_string_lossy()
            .into_owned();
        let active_tab_bg = if palette.is_dark() {
            gpui_kit::rgb(palette.selection)
        } else {
            gpui_kit::rgb(palette.hover)
        };
        let translucent_tab_bg = gpui_kit::rgb(palette.text).opacity(if palette.is_dark() {
            0.08
        } else {
            0.06
        });

        let mut pane = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .when(!show_background, |pane| pane.bg(gpui_kit::rgb(palette.surface)));

        let mut titlebar = div()
            .h(px(crate::ui::PANE_HEADER_HEIGHT))
            .px(SPACING.inset_compact)
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .when(!show_background, |bar| bar.bg(gpui_kit::rgb(palette.surface)))
            .border_b_1()
            .border_color(gpui_kit::rgb(palette.divider));

        if let Some(md_pane) = markdown {
            let outline_open = md_pane.read(cx).is_outline_open();
            let outline_peeking = md_pane.read(cx).is_outline_peek_open();
            let outline_pane = md_pane.clone();
            let hover_pane = md_pane.clone();
            let outline_tip = if outline_open {
                crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
            } else {
                crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
            };
            titlebar = titlebar.child(
                div()
                    .id(SharedString::from(format!("reading-md-outline-hover-{path}")))
                    .on_hover(move |hovered, window, cx| {
                        hover_pane.update(cx, |pane, cx| {
                            pane.on_outline_peek_trigger_hover(*hovered, window, cx);
                        });
                    })
                    .when(!outline_peeking, |el| {
                        el.folio_tooltip("reading-bar", outline_tip)
                    })
                    .child(
                        Button::new(SharedString::from(format!("reading-md-outline-{path}")))
                            .ghost()
                            .compact()
                            .with_size(px(16.))
                            .w(px(26.))
                            .h(px(26.))
                            .rounded(RADIUS.chip)
                            .when(outline_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                            .icon(crate::ui::icon(IconName::ListTree).size(px(15.)))
                            .accessibility_label(outline_tip)
                            .on_click(move |_, window, cx| {
                                outline_pane.update(cx, |pane, cx| {
                                    pane.dismiss_outline_peek(cx);
                                    pane.toggle_outline(cx);
                                    if pane.is_outline_open() && !pane.is_focused(window, cx) {
                                        pane.focus(window, cx);
                                    }
                                });
                            }),
                    ),
            );
        } else if let Some(pdf_pane) = pdf {
            let outline_open = pdf_pane.read(cx).is_outline_open(cx);
            let outline_pane = pdf_pane.clone();
            let pdf_tip = if outline_open {
                crate::i18n::workspace::TOOLTIP_COLLAPSE_OUTLINE.get()
            } else {
                crate::i18n::workspace::TOOLTIP_EXPAND_OUTLINE.get()
            };
            titlebar = titlebar.child(crate::ui::with_folio_tooltip(
                SharedString::from(format!("reading-pdf-outline-tip-{path}")),
                "reading-bar",
                pdf_tip,
                Button::new(SharedString::from(format!("reading-pdf-outline-{path}")))
                    .ghost()
                    .compact()
                    .with_size(px(16.))
                    .w(px(26.))
                    .h(px(26.))
                    .rounded(RADIUS.chip)
                    .when(outline_open, |b| b.bg(gpui_kit::rgb(palette.selection)))
                    .icon(crate::ui::icon(IconName::ListTree).size(px(15.)))
                    .accessibility_label(pdf_tip)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        outline_pane.update(cx, |pane, cx| pane.toggle_outline(window, cx));
                        cx.notify();
                    })),
            ));
        } else if let Some(html_pane) = html {
            let back_pane = html_pane.clone();
            let fwd_pane = html_pane.clone();
            let reload_pane = html_pane.clone();
            titlebar = titlebar
                .child(
                    crate::ui::control_sized(
                        SharedString::from(format!("reading-html-back-{path}")),
                        IconName::ChevronLeft,
                        26.,
                        15.,
                    )
                    .folio_tooltip("reading-bar", crate::i18n::media::HTML_BACK.get())
                    .on_click(move |_, _, cx| {
                        back_pane.update(cx, |pane, cx| pane.go_back(cx));
                    }),
                )
                .child(
                    crate::ui::control_sized(
                        SharedString::from(format!("reading-html-forward-{path}")),
                        IconName::ChevronRight,
                        26.,
                        15.,
                    )
                    .folio_tooltip("reading-bar", crate::i18n::media::HTML_FORWARD.get())
                    .on_click(move |_, _, cx| {
                        fwd_pane.update(cx, |pane, cx| pane.go_forward(cx));
                    }),
                )
                .child(
                    crate::ui::control_sized(
                        SharedString::from(format!("reading-html-reload-{path}")),
                        IconName::RotateCcw,
                        26.,
                        15.,
                    )
                    .folio_tooltip("reading-bar", crate::i18n::media::HTML_REFRESH.get())
                    .on_click(move |_, window, cx| {
                        reload_pane.update(cx, |pane, cx| pane.reload(window, cx));
                    }),
                );
        }

        let html_status = html.and_then(|p| p.read(cx).status_label());
        let tooltip_path = path.to_owned();
        let tab_pill = div()
            .id(SharedString::from(format!("reading-tab-{path}")))
            .h(px(crate::ui::TAB_HEIGHT))
            .max_w(relative(0.68))
            .min_w_0()
            .px(SPACING.inset)
            .rounded(RADIUS.chip)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .overflow_hidden()
            .bg(if show_background {
                translucent_tab_bg
            } else {
                active_tab_bg
            })
            .text_color(gpui_kit::rgb(palette.text))
            .font_medium()
            .map(|pill| {
                let probe =
                    crate::ui::TruncationProbe::with_fallback(tooltip_path != filename);
                pill.folio_tooltip_when("reading-bar", tooltip_path.clone(), probe.clone())
                    .child(crate::ui::file_icon(path, false, false))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(filename.clone())
                            .child(crate::ui::measure_text_truncation(filename, probe)),
                    )
            })
            .when_some(html_status, |pill, status| {
                pill.child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .font_normal()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(format!("· {status}")),
                )
            })
            .child(crate::ui::with_folio_tooltip(
                SharedString::from(format!("close-reading-tip-{path}")),
                "reading-bar",
                crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                Button::new(SharedString::from(format!("close-reading-{path}")))
                    .ghost()
                    .compact()
                    .with_size(px(16.))
                    .w(px(18.))
                    .h(px(18.))
                    .flex_shrink_0()
                    .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                    .accessibility_label(crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get())
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.close_reading_pane(&close, window, cx);
                    })),
            ));

        titlebar = titlebar.child(tab_pill).child(div().flex_1().min_w(px(4.)));
        if markdown.is_some() || reading_editor.is_some() {
            titlebar = titlebar.child(self.history_toggle(key.clone(), cx));
        }

        if let Some(md_pane) = markdown {
            titlebar = view::markdown_toolbar_actions(
                titlebar, md_pane,
                SharedString::from(format!("reading-md-annotations-{path}")),
                SharedString::from(format!("reading-md-copy-{path}")),
                SharedString::from(format!("reading-md-source-{path}")),
                palette, cx,
            );
        } else if is_pdf {
            if let Some(pdf_pane) = pdf {
                titlebar = view::pdf_toolbar_actions(
                    titlebar,
                    pdf_pane,
                    SharedString::from(format!("reading-pdf-search-{path}")),
                    palette,
                    cx,
                );
            }
            let source = source.clone();
            titlebar = titlebar.child(
                button(
                    SharedString::from(format!("export-reading-pdf-{path}")),
                    crate::i18n::workspace::EXPORT_BTN.get(),
                )
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.export_pdf(source.clone(), window, cx)
                })),
            );
        } else if let Some(html_pane) = html {
            let ext_pane = html_pane.clone();
            titlebar = titlebar.child(
                crate::ui::control_sized(
                    SharedString::from(format!("reading-html-external-{path}")),
                    IconName::ExternalLink,
                    26.,
                    15.,
                )
                .folio_tooltip("reading-bar", crate::i18n::media::HTML_OPEN_BROWSER.get())
                .on_click(move |_, _, cx| {
                    ext_pane.update(cx, |pane, cx| pane.open_external(cx));
                }),
            );
        } else if let Some(canvas_pane) = canvas {
            titlebar = view::canvas_toolbar_actions(
                titlebar,
                canvas_pane,
                SharedString::from(format!("reading-canvas-grid-{path}")),
                SharedString::from(format!("reading-canvas-export-{path}")),
                SharedString::from(format!("reading-canvas-copy-{path}")),
                palette,
                cx,
            );
        } else if let Some(base_pane) = base {
            let copy_pane = base_pane.clone();
            titlebar = titlebar.child(crate::ui::copy_document_button(
                SharedString::from(format!("reading-base-copy-{path}")),
                move |cx| copy_pane.read(cx).document().to_json().unwrap_or_default(),
            ));
        } else if let Some(editor) = reading_editor {
            let editor = editor.clone();
            titlebar = titlebar.child(crate::ui::copy_document_button(
                SharedString::from(format!("reading-text-copy-{path}")),
                move |cx| editor.read(cx).value().to_string(),
            ));
        }

        pane = pane.child(titlebar);
        if let Some(history) = self.history_surface(&key, window, cx) {
            return pane.child(history).into_any_element();
        }
        if let Some(viewer) = self.documents.viewer(&key) {
            pane = pane.child(div().flex_1().min_h_0().child(viewer));
        } else if let Some(markdown) = markdown {
            pane = pane.child(div().flex_1().min_h_0().child(markdown.clone()));
        } else if let Some(canvas) = canvas {
            pane = pane.child(div().flex_1().min_h_0().child(canvas.clone()));
        } else if let Some(base) = base {
            let mut slot = div().flex_1().min_h_0();
            if !self.database.is_fullscreen_pane(base) {
                slot = slot.child(base.clone());
            }
            pane = pane.child(slot);
        } else if let (Some(editor), Some(document)) = (reading_editor, document) {
            if let Some(banner) = self.render_document_status_banner(path, document, cx) {
                pane = pane.child(banner);
            }
            pane = pane.child(self.render_code_editor_surface(
                SharedString::from(format!("reading-code-editor-{path}")),
                PaneKey::reading(path),
                editor,
                document,
                (self.documents.focused_reading_editor.as_deref() == Some(path))
                    .then_some("reading-editor-zoom-hud"),
                cx,
            ));
        }
        pane.into_any_element()
    }
}
