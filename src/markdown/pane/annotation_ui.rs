//! Markdown highlights, inline annotation popover, and right-side annotations drawer.

use super::*;
use crate::ui::FolioTooltipExt as _;

impl MarkdownPane {
    pub(super) fn apply_highlight_color(&mut self, color_name: &str, cx: &mut Context<Self>) {
        self.active_highlight_color = color_name.to_owned();
        let hsla = hsla_for_color_name(color_name);
        self.visual_editor.update(cx, |editor, cx| {
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().with_highlight(hsla)),
                cx,
            );
        });
        self.close_color_picker();
        cx.notify();
    }

    pub(super) fn set_annotation_color(
        &mut self,
        id: u64,
        color_name: &str,
        cx: &mut Context<Self>,
    ) {
        let Some((quote, occurrence)) = self.annotations.iter_mut().find(|a| a.id == id).map(|a| {
            a.color = color_name.to_owned();
            (a.quote.clone(), a.occurrence)
        }) else {
            return;
        };
        let _ = annotations::save_annotations(&self.path, &self.annotations);
        self.active_highlight_color = color_name.to_owned();
        let hsla = hsla_for_color_name(color_name);
        self.visual_editor.update(cx, |editor, cx| {
            if editor.select_quote_occurrence(&quote, occurrence, cx) {
                let _ = editor.run(
                    EditorCommand::ApplyMark(MarkChange::new().with_highlight(hsla)),
                    cx,
                );
            }
        });
        self.close_color_picker();
        cx.notify();
    }

    pub(super) fn clear_highlight(&mut self, cx: &mut Context<Self>) {
        self.visual_editor.update(cx, |editor, cx| {
            // A caret inside a highlight targets the whole marked span; an
            // explicit selection continues to target only the selected text.
            if let Some((block, range)) = editor.highlight_span_at_caret() {
                editor.set_selection(BlockSelection::Text {
                    anchor: BlockPosition::new(block, range.start),
                    head: BlockPosition::new(block, range.end),
                }, cx).expect("highlight range belongs to the current document");
            }
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().clear(MarkKind::Highlight)),
                cx,
            );
        });
        self.close_color_picker();
        cx.notify();
    }

    pub(super) fn create_or_focus_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((quote, occurrence)) = self
            .visual_editor
            .read(cx)
            .selected_quote_and_occurrence()
        else {
            return;
        };
        let color = self.active_highlight_color.clone();
        let hsla = hsla_for_color_name(&color);
        self.visual_editor.update(cx, |editor, cx| {
            let _ = editor.run(
                EditorCommand::ApplyMark(MarkChange::new().with_highlight(hsla)),
                cx,
            );
        });
        let id = if let Some(existing) = self
            .annotations
            .iter()
            .find(|a| a.quote == quote && a.occurrence == occurrence)
        {
            existing.id
        } else {
            let next_id = self
                .annotations
                .iter()
                .map(|a| a.id)
                .max()
                .unwrap_or(0)
                + 1;
            self.annotations.push(AnnotationItem {
                id: next_id,
                file: String::new(),
                page: 0,
                quote,
                occurrence,
                color,
                comment: String::new(),
                is_note: true,
                pinned: false,
                region: None,
                rects: Vec::new(),
            });
            self.annotation_order.get_mut().take();
            let _ = annotations::save_annotations(&self.path, &self.annotations);
            next_id
        };
        let comment = self
            .annotations
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.comment.clone())
            .unwrap_or_default();
        self.active_annotation_id = Some(id);
        self.editing_popover_annotation = true;
        let note_input = self.note_input.clone();
        window.defer(cx, move |window, cx| {
            note_input.update(cx, |input, cx| {
                input.set_value(comment, window, cx);
                input.focus(window, cx);
            });
        });
        cx.notify();
    }

    pub(super) fn render_active_annotation_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = crate::theme::palette();
        let quote_font_size = 12.0;
        let comment_font_size = 12.5;
        let popover_w = 308.0;

        let anchor = self
            .visual_editor
            .read(cx)
            .selection_window_bounds()
            .or_else(|| self.visual_editor.read(cx).caret_window_bounds())?;

        let rel_x = (anchor.origin.x - pane_origin.x)
            .max(SPACING.inset_surface)
            .min(
                (pane_size.width - px(popover_w + f32::from(SPACING.inset_surface)))
                    .max(SPACING.inset_surface),
            );
        let rel_y = (anchor.bottom() - pane_origin.y + SPACING.inline)
            .min(pane_size.height - px(140.));

        if let Some(id) = self.active_annotation_id {
            let item = self.annotations.iter().find(|a| a.id == id)?.clone();
            let quote_for_canvas = item.quote.clone();
            let occ_for_canvas = item.occurrence;

            let swatches = HIGHLIGHT_COLORS.iter().map(|(name, _, hex)| {
                let cname = (*name).to_owned();
                let selected = item.color == *name;
                div()
                    .id(SharedString::from(format!("ann-color-{name}")))
                    .w(px(16.))
                    .h(px(16.))
                    .rounded_full()
                    .bg(gpui_kit::rgb(*hex))
                    .border_2()
                    .border_color(if selected {
                        gpui_kit::rgb(palette.text)
                    } else {
                        palette.elevated_surface()
                    })
                    .hover(move |s| s.border_color(gpui_kit::rgb(palette.text)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        pane.set_annotation_color(id, &cname, cx);
                    }))
            });

            let is_editing_popover =
                self.editing_popover_annotation || item.comment.trim().is_empty();
            let mut card = crate::ui::popover_card("md-annotation-popover")
                .w(px(popover_w))
                .p(SPACING.inset)
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .children(swatches),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .child(
                                    crate::ui::control_sized(
                                        "md-ann-canvas",
                                        IconName::LayoutGrid,
                                        24.,
                                        13.5,
                                    )
                                    .folio_tooltip("md-annotations", "发送到画布")
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        let (heading_path, line_hint) =
                                            pane.active_heading_context();
                                        pane.active_annotation_id = None;
                                        pane.editing_popover_annotation = false;
                                        cx.emit(MarkdownEvent::SendToCanvas {
                                            quote: quote_for_canvas.clone(),
                                            occurrence: occ_for_canvas,
                                            heading_path,
                                            line_hint,
                                        });
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    crate::ui::control_sized_with_hover(
                                        "delete-md-annotation",
                                        IconName::Trash,
                                        24.,
                                        13.5,
                                        move |s| {
                                            s.bg(palette.danger_surface())
                                                .text_color(gpui_kit::rgb(palette.danger))
                                        },
                                    )
                                    .folio_tooltip(
                                        "md-annotations",
                                        crate::i18n::media::PDF_CLEAR_HIGHLIGHT.get(),
                                    )
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(MarkdownEvent::DeleteAnnotation(id));
                                    })),
                                )
                                .child(
                                    crate::ui::control_sized(
                                        "close-md-annotation",
                                        IconName::Close,
                                        24.,
                                        13.5,
                                    )
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.active_annotation_id = None;
                                        pane.editing_popover_annotation = false;
                                        cx.notify();
                                    })),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_size(px(quote_font_size))
                        .text_color(gpui_kit::rgb(palette.muted))
                        .truncate()
                        .child(format!("“{}”", item.quote)),
                );

            if is_editing_popover {
                card = card
                    .child(
                        crate::ui::TextAreaField::new(&self.note_input)
                            .h(px(76.))
                            .text_size(px(comment_font_size)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .child(
                                crate::ui::button_primary(
                                    "save-md-annotation",
                                    crate::i18n::markdown::SAVE_ANNOTATION.get(),
                                )
                                .font_family(crate::ui::sans_font(&self.settings.interface_font))
                                .text_size(px(12.))
                                .min_h(px(26.))
                                .px(SPACING.inset)
                                .py(SPACING.inline_tight)
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    let comment =
                                        pane.note_input.read(cx).value().trim().to_string();
                                    if let Some(a) =
                                        pane.annotations.iter_mut().find(|a| a.id == id)
                                    {
                                        a.comment = comment;
                                    }
                                    let _ = annotations::save_annotations(
                                        &pane.path,
                                        &pane.annotations,
                                    );
                                    pane.active_annotation_id = None;
                                    pane.editing_popover_annotation = false;
                                    cx.notify();
                                })),
                            ),
                    );
            } else {
                let comment_for_edit = item.comment.clone();
                let comment_for_btn = item.comment.clone();
                let pop_scroll = window
                    .use_keyed_state(
                        (
                            SharedString::from(format!("md-pop-scroll-{id}")),
                            6usize,
                        ),
                        cx,
                        |_, _| ScrollHandle::new(),
                    )
                    .read(cx)
                    .clone();
                card = card
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .child(
                                div()
                                    .id(("md-pop-md-wrap", id as usize))
                                    .w_full()
                                    .max_h(px(220.))
                                    .overflow_y_scroll()
                                    .track_scroll(&pop_scroll)
                                    .pr(px(10.))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |pane, event: &ClickEvent, window, cx| {
                                        if event.click_count() >= 2 {
                                            pane.editing_popover_annotation = true;
                                            let note_input = pane.note_input.clone();
                                            let comment_cl = comment_for_edit.clone();
                                            window.defer(cx, move |window, cx| {
                                                note_input.update(cx, |input, cx| {
                                                    input.set_value(comment_cl, window, cx);
                                                    input.focus(window, cx);
                                                });
                                            });
                                            cx.notify();
                                        }
                                    }))
                                    .child(annotations::ui::render_markdown_comment(
                                        ("md-pop-md", id as usize),
                                        &item.comment,
                                        self.preview_extensions.clone(),
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(crate::ui::scrollbar_vertical_popover(&pop_scroll)),
                            ),
                    )
                    .child(
                        div()
                            .pt(SPACING.stack_tight)
                            .border_t_1()
                            .border_color(palette.divider())
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(
                                crate::ui::button("edit-md-annotation", "")
                                    .gap(SPACING.inline_tight)
                                    .font_family(crate::ui::sans_font(
                                        &self.settings.interface_font,
                                    ))
                                    .text_size(px(12.))
                                    .min_h(px(26.))
                                    .px(SPACING.inset_compact)
                                    .py(SPACING.inline_tight)
                                    .child(crate::ui::icon(IconName::PencilLine).size(px(13.)))
                                    .child(crate::i18n::common::EDIT.get())
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.editing_popover_annotation = true;
                                        let note_input = pane.note_input.clone();
                                        let comment_cl = comment_for_btn.clone();
                                        window.defer(cx, move |window, cx| {
                                            note_input.update(cx, |input, cx| {
                                                input.set_value(comment_cl, window, cx);
                                                input.focus(window, cx);
                                            });
                                        });
                                        cx.notify();
                                    })),
                            ),
                    );
            }

            return Some(
                deferred(
                    div()
                        .absolute()
                        .left(rel_x)
                        .top(rel_y)
                        .child(crate::ui::popover_enter(
                            card,
                            ("md-ann-pop", id as usize),
                            crate::ui::PopoverDirection::Down,
                        )),
                )
                .into_any_element(),
            );
        }

        // Pure <mark> highlight without a saved note: lightweight card matching PDF.
        let (block, range, quote, occurrence) = self.active_highlight_span.clone()?;
        let active_mark_hex = self
            .visual_editor
            .read(cx)
            .model()
            .active_marks()
            .highlight()
            .map(hsla_to_hex);
        let swatches = HIGHLIGHT_COLORS.iter().map(|(name, mark_hex, hex)| {
            let cname = (*name).to_owned();
            let selected = active_mark_hex
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(mark_hex));
            let range_cl = range.clone();
            div()
                .id(SharedString::from(format!("md-hl-pop-color-{name}")))
                .w(px(16.))
                .h(px(16.))
                .rounded_full()
                .bg(gpui_kit::rgb(*hex))
                .border_2()
                .border_color(if selected {
                    gpui_kit::rgb(palette.text)
                } else {
                    palette.elevated_surface()
                })
                .hover(move |s| s.border_color(gpui_kit::rgb(palette.text)))
                .cursor_pointer()
                .on_click(cx.listener(move |pane, _, _, cx| {
                    pane.visual_editor.update(cx, |editor, cx| {
                        let _ = editor.set_selection(
                            BlockSelection::Text {
                                anchor: BlockPosition::new(block, range_cl.start),
                                head: BlockPosition::new(block, range_cl.end),
                            },
                            cx,
                        );
                    });
                    pane.apply_highlight_color(&cname, cx);
                    pane.visual_editor.update(cx, |editor, cx| {
                        let _ = editor.set_selection(
                            BlockSelection::Text {
                                anchor: BlockPosition::new(block, range_cl.start),
                                head: BlockPosition::new(block, range_cl.start),
                            },
                            cx,
                        );
                    });
                }))
        });

        let quote_for_canvas = quote.clone();
        let range_for_note = range.clone();
        let card = crate::ui::popover_card("md-highlight-popover")
            .w(px(popover_w))
            .p(SPACING.inset)
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .children(swatches),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .child(
                                crate::ui::control_sized(
                                    "md-hl-canvas",
                                    IconName::LayoutGrid,
                                    24.,
                                    13.5,
                                )
                                .folio_tooltip("md-annotations", "发送到画布（支持直接拖入画布）")
                                .on_drag(
                                    crate::canvas::CanvasExcerptDrag {
                                        source_full_path: self.path.clone(),
                                        anchor: crate::canvas::KnowledgeAnchor::MarkdownQuote {
                                            path: self.path.to_string_lossy().into_owned(),
                                            quote: quote_for_canvas.clone(),
                                            occurrence,
                                            heading_path: Vec::new(),
                                            line_hint: None,
                                        },
                                        preview: quote_for_canvas.clone(),
                                    },
                                    |drag, _, _, cx| {
                                        cx.new(|_| crate::canvas::CanvasExcerptDragView::new(drag))
                                    },
                                )
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    let (heading_path, line_hint) = pane.active_heading_context();
                                    pane.active_highlight_span = None;
                                    cx.emit(MarkdownEvent::SendToCanvas {
                                        quote: quote_for_canvas.clone(),
                                        occurrence,
                                        heading_path,
                                        line_hint,
                                    });
                                    cx.notify();
                                })),
                            )
                            .child(
                                crate::ui::control_sized_with_hover(
                                    "md-hl-clear",
                                    IconName::Trash,
                                    24.,
                                    13.5,
                                    move |s| {
                                        s.bg(palette.danger_surface())
                                            .text_color(gpui_kit::rgb(palette.danger))
                                    },
                                )
                                .folio_tooltip(
                                    "md-annotations",
                                    crate::i18n::media::PDF_CLEAR_HIGHLIGHT.get(),
                                )
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.active_highlight_span = None;
                                    pane.clear_highlight(cx);
                                })),
                            )
                            .child(
                                crate::ui::control_sized("md-hl-close", IconName::Close, 24., 13.5)
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.active_highlight_span = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(px(quote_font_size))
                    .text_color(gpui_kit::rgb(palette.muted))
                    .truncate()
                    .child(format!("“{quote}”")),
            )
            .child(
                div()
                    .pt(SPACING.stack_tight)
                    .border_t_1()
                    .border_color(palette.divider())
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        crate::ui::button("md-hl-add-note", "")
                            .gap(SPACING.inline_tight)
                            .text_size(px(12.))
                            .min_h(px(26.))
                            .px(SPACING.inset_compact)
                            .py(SPACING.inline_tight)
                            .child(crate::ui::icon(IconName::MessageSquarePlus).size(px(13.)))
                            .child(crate::i18n::media::PDF_ADD_NOTE.get())
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.active_highlight_span = None;
                                pane.visual_editor.update(cx, |editor, cx| {
                                    let _ = editor.set_selection(
                                        BlockSelection::Text {
                                            anchor: BlockPosition::new(block, range_for_note.start),
                                            head: BlockPosition::new(block, range_for_note.end),
                                        },
                                        cx,
                                    );
                                });
                                pane.create_or_focus_annotation(window, cx);
                            })),
                    ),
            );

        Some(
            deferred(
                div()
                    .absolute()
                    .left(rel_x)
                    .top(rel_y)
                    .child(crate::ui::popover_enter(
                        card,
                        "md-hl-pop",
                        crate::ui::PopoverDirection::Down,
                    )),
            )
            .into_any_element(),
        )
    }

    pub(super) fn render_annotations_drawer_panel(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
            let ann_open = self.show_annotations_drawer;
            let ann_progress = crate::ui::sample_drawer(
                ("md-annotations-drawer-motion", cx.entity_id().as_u64() as usize),
                ann_open,
                window,
                cx,
            );
            let ann_rendered = ann_open || ann_progress > 0.001;
            let drawer_panel = if ann_rendered {
                let palette = crate::theme::palette();
                let title_font_size = 13.0;
                let drawer_width = self.annotations_drawer_width.clamp(200., 800.);

                let editor = self.visual_editor.read(cx);
                let revision = editor.model().revision();
                let structure_revision = editor.structure_revision();
                let mut order = self.annotation_order.borrow_mut();
                // Quote lookup can scan the document. Reuse the order while the
                // text and records are unchanged, or when edits only touched
                // leaves that do not hold any resolved annotation.
                let needs_order_refresh = match order.as_ref() {
                    Some((cached_rev, cached_struct, _, _))
                        if *cached_rev == revision && *cached_struct == structure_revision =>
                    {
                        false
                    }
                    Some((cached_rev, cached_struct, false, entries))
                        if !self.visual_needs_sync && *cached_struct == structure_revision =>
                    {
                        editor
                            .edited_leaves_since(*cached_rev)
                            .is_none_or(|mut edited| {
                                edited.any(|id| entries.iter().any(|(_, block)| *block == Some(id)))
                            })
                    }
                    _ => true,
                };
                if needs_order_refresh {
                    let source_model = self.visual_needs_sync.then(|| {
                        BlockEditorModel::from_markdown(self.text.as_str(), self.extensions.clone())
                            .expect("Markdown source parses with the configured extensions")
                    });
                    let model = source_model.as_ref().unwrap_or_else(|| editor.model());
                    let mut keyed: Vec<(usize, Option<BlockId>, (bool, bool, Option<(u32, usize)>, u64))> =
                        (0..self.annotations.len())
                            .map(|index| {
                                let item = &self.annotations[index];
                                let resolved = model.quote_order_block(&item.quote, item.occurrence);
                                let block = resolved.map(|(b, _, _)| b);
                                let pos = resolved.map(|(_, rank, off)| (rank, off));
                                // Use the saved ID to break ties and keep unresolved items stable.
                                (index, block, (!item.pinned, pos.is_none(), pos, item.id))
                            })
                            .collect();
                    keyed.sort_by_key(|(_, _, key)| *key);
                    let has_unresolved = keyed.iter().any(|(_, block, _)| block.is_none());
                    let entries = keyed
                        .into_iter()
                        .map(|(index, block, _)| (index, block))
                        .collect();
                    *order = Some((revision, structure_revision, has_unresolved, entries));
                } else if let Some((cached_rev, _, _, _)) = order.as_mut() {
                    *cached_rev = revision;
                }
                let cards = order
                    .as_ref()
                    .expect("annotation order is populated")
                    .3
                    .iter()
                    .map(|&(index, _)| {
                    let item = &self.annotations[index];
                    let id = item.id;
                    let pinned = item.pinned;
                    let pin_tip = if pinned {
                        crate::i18n::markdown::UNPIN_ANNOTATION.get()
                    } else {
                        crate::i18n::markdown::PIN_ANNOTATION.get()
                    };
                    let quote = item.quote.clone();
                    let comment = item.comment.clone();
                    let color = item.color.clone();
                    let is_selected = self.selected_annotation_id == Some(id);
                    let is_editing = self.editing_drawer_annotation_id == Some(id);
                    let drawer_swatches =
                        HIGHLIGHT_COLORS
                            .iter()
                            .enumerate()
                            .map(|(idx, (cname, _label, hex))| {
                                let active = color == *cname;
                                let next_color = (*cname).to_owned();
                                div()
                                    .id(("md-drawer-ann-color", id as usize * 10 + idx))
                                    .w(px(14.))
                                    .h(px(14.))
                                    .rounded_full()
                                    .bg(rgb(*hex))
                                    .border_1()
                                    .border_color(if active {
                                        gpui_kit::rgb(palette.text)
                                    } else {
                                        palette.card_border()
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        pane.set_annotation_color(id, &next_color, cx);
                                    }))
                            });

                    let drawer_drag = crate::canvas::CanvasExcerptDrag {
                        source_full_path: self.path.clone(),
                        anchor: crate::canvas::KnowledgeAnchor::MarkdownQuote {
                            path: self.path.to_string_lossy().into_owned(),
                            quote: quote.clone(),
                            occurrence: item.occurrence,
                            heading_path: Vec::new(),
                            line_hint: None,
                        },
                        preview: quote.clone(),
                    };

                    let row_group: SharedString = format!("md-ann-row-{id}").into();
                    annotations::ui::drawer_row(
                        SharedString::from(format!("md-ann-card-{id}")),
                        is_selected,
                        is_editing,
                        palette,
                    )
                    .group(row_group.clone())
                    .when(!is_editing, |row| {
                        row.on_drag(drawer_drag, |drag, _, _, cx| {
                            cx.new(|_| crate::canvas::CanvasExcerptDragView::new(drag))
                        })
                    })
                    .child(annotations::ui::color_dot(&color, palette))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_size(px(11.5))
                                            .text_color(gpui_kit::rgb(palette.muted))
                                            .truncate()
                                            .child(quote.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(SPACING.inline_tight)
                                            .flex_shrink_0()
                                            .opacity(0.0)
                                            .group_hover(row_group, |s| s.opacity(1.0))
                                            .child(
                                                crate::ui::control_sized(
                                                    SharedString::from(format!("pin-ann-{id}")),
                                                    IconName::Pin,
                                                    22.,
                                                    12.,
                                                )
                                                .when(pinned, |button| {
                                                    button
                                                        .text_color(gpui_kit::rgb(palette.accent))
                                                        .bg(palette.accent_alpha(0.12))
                                                })
                                                .folio_tooltip("md-annotations", pin_tip)
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.emit(MarkdownEvent::SetAnnotationPinned {
                                                        id,
                                                        pinned: !pinned,
                                                    });
                                                })),
                                            )
                                            .child(
                                                crate::ui::control_sized(
                                                    SharedString::from(format!("edit-ann-{id}")),
                                                    IconName::PencilLine,
                                                    22.,
                                                    12.,
                                                )
                                                .folio_tooltip(
                                                    "md-annotations",
                                                    crate::i18n::common::EDIT.get(),
                                                )
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener({
                                                    let comment_for_edit = comment.clone();
                                                    move |pane, _, window, cx| {
                                                        cx.stop_propagation();
                                                        pane.active_annotation_id = None;
                                                        pane.selected_annotation_id = Some(id);
                                                        pane.editing_drawer_annotation_id = Some(id);
                                                        let drawer_note_input =
                                                            pane.drawer_note_input.clone();
                                                        let comment_cl = comment_for_edit.clone();
                                                        window.defer(cx, move |window, cx| {
                                                            drawer_note_input.update(
                                                                cx,
                                                                |input, cx| {
                                                                    input.set_value(
                                                                        comment_cl, window, cx,
                                                                    );
                                                                    input.focus(window, cx);
                                                                },
                                                            );
                                                        });
                                                        cx.notify();
                                                    }
                                                })),
                                            )
                                            .child(
                                                crate::ui::control_sized_with_hover(
                                                    SharedString::from(format!("del-ann-{id}")),
                                                    IconName::Trash,
                                                    22.,
                                                    12.,
                                                    move |s| {
                                                        s.bg(palette.danger_surface())
                                                            .text_color(gpui_kit::rgb(palette.danger))
                                                    },
                                                )
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.emit(MarkdownEvent::DeleteAnnotation(id));
                                                })),
                                            ),
                                    ),
                            )
                            .when(is_editing, |col| {
                                col.child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(SPACING.stack_tight)
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_key_down(cx.listener(
                                            |pane, ev: &KeyDownEvent, window, cx| {
                                                if ev.keystroke.key == "escape" {
                                                    pane.editing_drawer_annotation_id = None;
                                                    pane.annotation_list_focus.focus(window, cx);
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .child(annotations::ui::inline_textarea(
                                            &self.drawer_note_input,
                                            palette,
                                        ))
                                        .child(
                                            div()
                                                .pt(SPACING.stack_tight)
                                                .border_t_1()
                                                .border_color(palette.subtle_divider())
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(SPACING.inline)
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(SPACING.inline)
                                                        .children(drawer_swatches),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(SPACING.inline_tight)
                                                        .child(
                                                            crate::ui::button(
                                                                "cancel-md-drawer-ann",
                                                                crate::i18n::common::CANCEL.get(),
                                                            )
                                                            .text_size(px(12.))
                                                            .min_h(px(24.))
                                                            .px(SPACING.inset_compact)
                                                            .py(SPACING.inline_tight)
                                                            .on_click(cx.listener(
                                                                |pane, _, window, cx| {
                                                                    pane.editing_drawer_annotation_id =
                                                                        None;
                                                                    pane.annotation_list_focus
                                                                        .focus(window, cx);
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        )
                                                        .child(
                                                            crate::ui::button_primary(
                                                                "save-md-drawer-ann",
                                                                crate::i18n::common::SAVE.get(),
                                                            )
                                                            .text_size(px(12.))
                                                            .min_h(px(24.))
                                                            .px(SPACING.inset_compact)
                                                            .py(SPACING.inline_tight)
                                                            .on_click(cx.listener(
                                                                move |pane, _, window, cx| {
                                                                    let next_comment = pane
                                                                        .drawer_note_input
                                                                        .read(cx)
                                                                        .value()
                                                                        .trim()
                                                                        .to_string();
                                                                    if let Some(a) = pane
                                                                        .annotations
                                                                        .iter_mut()
                                                                        .find(|a| a.id == id)
                                                                    {
                                                                        a.comment = next_comment;
                                                                    }
                                                                    let _ =
                                                                        annotations::save_annotations(
                                                                            &pane.path,
                                                                            &pane.annotations,
                                                                        );
                                                                    pane.editing_drawer_annotation_id =
                                                                        None;
                                                                    pane.annotation_list_focus
                                                                        .focus(window, cx);
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        ),
                                                ),
                                        ),
                                )
                            })
                            .when(!is_editing && !comment.is_empty(), |col| {
                                col.child(annotations::ui::render_markdown_comment(
                                    ("md-drawer-md", id as usize),
                                    &comment,
                                    self.preview_extensions.clone(),
                                    cx,
                                ))
                            }),
                    )
                    .on_click(cx.listener(move |pane, event: &ClickEvent, window, cx| {
                        let pane_view = cx.entity().downgrade();
                        let drawer_note_input = pane.drawer_note_input.clone();
                        let comment_cl = comment.clone();
                        let double_click = event.click_count() >= 2;
                        pane.active_annotation_id = None;
                        pane.selected_annotation_id = Some(id);
                        if double_click {
                            pane.editing_drawer_annotation_id = Some(id);
                        } else if pane.editing_drawer_annotation_id != Some(id) {
                            pane.editing_drawer_annotation_id = None;
                            pane.annotation_list_focus.focus(window, cx);
                        }
                        window.defer(cx, move |window, cx| {
                            let _ = pane_view.update(cx, |pane, cx| {
                                pane.reveal_annotation(id, cx);
                            });
                            if double_click {
                                drawer_note_input.update(cx, |input, cx| {
                                    input.set_value(comment_cl, window, cx);
                                    input.focus(window, cx);
                                });
                            }
                        });
                        cx.notify();
                    }))
                });

                let drawer_body = div()
                    .id("md-annotations-drawer")
                    .track_focus(&self.annotation_list_focus)
                    .on_key_down(cx.listener(
                        |pane, event: &KeyDownEvent, window, cx| {
                            // Deletion keys in the comment editor edit text, not the card.
                            if matches!(
                                event.keystroke.key.as_str(),
                                "delete" | "backspace"
                            ) && pane.editing_drawer_annotation_id.is_none()
                                && pane.annotation_list_focus.is_focused(window)
                                && let Some(id) = pane.selected_annotation_id
                            {
                                cx.stop_propagation();
                                cx.emit(MarkdownEvent::DeleteAnnotation(id));
                            }
                        },
                    ))
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .h_full()
                    .min_h_0()
                    .bg(gpui_kit::rgb(palette.background))
                    .border_l_1()
                    .border_color(palette.subtle_divider())
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(38.))
                            .flex_shrink_0()
                            .px(SPACING.inset)
                            .border_b_1()
                            .border_color(palette.subtle_divider())
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(title_font_size))
                                    .font_semibold()
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .child(
                                        crate::i18n::markdown::DOC_ANNOTATIONS
                                            .get(),
                                    ),
                            )
                            .child(
                                crate::ui::control(
                                    "close-ann-drawer",
                                    IconName::Close,
                                )
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.show_annotations_drawer = false;
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("md-annotations-list")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.annotation_list_scroll)
                                    .px(SPACING.inset_compact)
                                    .pb(SPACING.inset)
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.inline_tight)
                                    .when(self.annotations.is_empty(), |list| {
                                        list.child(
                                            div()
                                                .py(SPACING.section)
                                                .text_center()
                                                .text_sm()
                                                .text_color(gpui_kit::rgb(palette.muted))
                                                .child(
                                                    crate::i18n::markdown::DOC_ANNOTATIONS_EMPTY
                                                        .get(),
                                                ),
                                        )
                                    })
                                    .children(cards),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .child(crate::ui::scrollbar_vertical(
                                        &self.annotation_list_scroll,
                                    )),
                            ),
                    );

                let drag_pane = cx.entity();
                Some(
                    crate::ui::horizontal_drawer(
                        crate::ui::DrawerSide::Right,
                        ann_open,
                        ann_progress,
                        drawer_width,
                        drawer_body,
                    )
                    .when(ann_open && ann_progress >= 0.999, |drawer| {
                        drawer.child(
                            resize_handle("md-annotations-resize", Axis::Horizontal)
                                .inside(HandleEdge::Leading)
                                .on_drag(
                                    AnnotationsDrawerResizeDrag,
                                    move |_, _, window, cx| {
                                        let start_x = f32::from(window.mouse_position().x);
                                        drag_pane.update(cx, |pane, _| {
                                            pane.annotations_drawer_drag = Some((
                                                start_x,
                                                pane.annotations_drawer_width.clamp(200., 800.),
                                            ));
                                        });
                                        cx.new(|_| AnnotationsDrawerResizeDrag)
                                    },
                                ),
                        )
                    }),
                )
            } else {
                None
            };
            drawer_panel.map(|el| el.into_any_element())
    }
}
