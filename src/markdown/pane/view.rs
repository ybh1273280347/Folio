//! Main Markdown pane presentation and input surface.

use super::*;
use crate::ui::{RADIUS, SPACING};

/// Horizontal padding applied by the visual editor column.
const VISUAL_EDITOR_PADDING_X: f32 = 36.;

impl Render for MarkdownPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane_bounds = self.scroll.bounds();
        let pane_origin = pane_bounds.origin;
        let pane_size = pane_bounds.size;
        // Keep room below the last line without letting the canvas scroll indefinitely.
        let trailing_space = (pane_size.height * 0.4).clamp(px(160.), px(480.));
        // Keep the writing line above the viewport edge, using the existing
        // trailing space when the caret reaches the end of the document.
        let caret_bottom_margin = (pane_size.height * 0.18).clamp(px(64.), px(160.));

        let mut content = div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();
        let outline_overlay = self.is_outline_overlay();
        if self.is_outline_rendered() && !outline_overlay {
            content = content.child(outline::render_docked(self, window, cx));
        }
        if self.is_outline_open() && !outline_overlay {
            content = content.child(outline::render_resize_handle(
                "markdown-outline-resize",
                self.source,
                cx,
            ));
        }

        if self.source {
            let source_editor = self.ensure_source_editor(window, cx);
            if self.source_needs_sync {
                self.load_source(false, window, cx);
            }
            let loading = source_editor.read(cx).is_loading_wrapped_value();
            if !loading && self.pending_source_jump.is_some() {
                let pane = cx.entity().downgrade();
                window.on_next_frame(move |window, cx| {
                    let _ = pane.update(cx, |pane, cx| {
                        if pane.source
                            && pane
                                .source_state
                                .as_ref()
                                .is_some_and(|s| !s.editor.read(cx).is_loading_wrapped_value())
                            && let Some(jump) = pane.pending_source_jump.take()
                        {
                            match jump {
                                PendingSourceJump::Heading(index) => pane.navigate_heading(index, window, cx),
                                PendingSourceJump::KbHit(hit) => pane.jump_to_kb_hit(&hit, window, cx),
                            }
                        }
                    });
                });
            }
            let pane = cx.entity();
            let menu_editor = source_editor.clone();
            let menu_pane = cx.entity().downgrade();
            let ask_shortcut: SharedString =
                crate::model::AppSettings::format_key_badge(&self.settings.key_for("ask_ai")).into();
            let editor = Editor::new(&source_editor)
                .appearance(false)
                .bordered(false)
                .size_full()
                .font_family(crate::model::monospace_family(&self.settings.editor_font).to_owned())
                .text_size(px(self.settings.editor_font_size as f32))
                .on_paste(move |item, window, cx| {
                    pane.update(cx, |pane, cx| pane.handle_source_paste(item, window, cx))
                });
            content = content.child(
                div().id("md-source-editor-surface").relative().flex_1().min_w_0().min_h_0().p(SPACING.inset_compact).flex().justify_center()
                    // Mount the empty editor during preparation so it can measure the
                    // actual text area without shaping the entire source in prepaint.
                    .child(div().size_full().min_w_0()
                        .when(self.settings.line_width_limited, |editor| {
                            editor.max_w(px(
                                crate::markdown::LIMITED_LINE_WIDTH
                                    + crate::markdown::SOURCE_EDITOR_INNER_PADDING_X * 2.,
                            ))
                        })
                        .when(loading, |editor| editor.invisible())
                        .child(editor))
                    .when(loading, |source| {
                        source.child(div().absolute().inset_2().text_sm().text_color(rgb(0x787774))
                            .child(crate::i18n::markdown::LOADING_MORE_CONTENT.get()))
                    })
                    .folio_context_menu(move |menu, _, cx| {
                        let ask_editor = menu_editor.clone();
                        let ask_pane = menu_pane.clone();
                        crate::ui::populate_editor_context_menu(
                            menu,
                            &menu_editor,
                            Some(ask_shortcut.clone()),
                            move |_, cx| {
                                let selected = ask_editor.read(cx).selected_text().to_string();
                                let _ = ask_pane.update(cx, |_, cx| {
                                    cx.emit(MarkdownEvent::AskAi(selected));
                                });
                            },
                            cx,
                        )
                    }),
            );
        } else {
            // The title is document content, so it shares the body's scroll
            // owner and width instead of occupying a fixed row above the canvas.
            let document_title = div()
                .id("markdown-title")
                // The input uses percentage width; give it a full-width flex
                // row and a definite height inside the scrollable document.
                .flex()
                .w_full()
                .h(px(56.))
                .mb(SPACING.group)
                .flex_shrink_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|pane, _, _, cx| {
                        pane.block_menu_for = None;
                        pane.block_menu_turn_open = false;
                        cx.stop_propagation();
                    }),
                )
                .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        let path = pane.path.clone();
                        pane.set_path(path, window, cx);
                        pane.focus(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    Input::new(&self.title_input)
                        .appearance(false)
                        .bordered(false)
                        .w_full()
                        .h(px(56.))
                        .px(SPACING.none)
                        .py(SPACING.none)
                        .text_size(px(32.))
                        .line_height(relative(1.25))
                        .font_semibold()
                        .text_color(rgb(0x37352f)),
                );
            let floating_toolbar =
                self.render_floating_selection_toolbar(pane_origin, pane_size, cx);
            let slash_menu = self.render_slash_menu(pane_origin, pane_size, window, cx);
            let block_handle = self.render_left_block_handle(pane_origin, pane_size, window, cx);
            let annotation_popover =
                self.render_active_annotation_popover(pane_origin, pane_size, window, cx);
            let link_hover_popover =
                self.render_link_hover_popover(pane_origin, pane_size, window, cx);
            let link_edit_popover =
                self.render_link_edit_popover(pane_origin, pane_size, cx);
            let bookmark_create_popover =
                self.render_bookmark_create_popover(pane_origin, pane_size, cx);
            let tweet_create_popover =
                self.render_tweet_create_popover(pane_origin, pane_size, cx);
            let footnote_edit_popover =
                self.render_footnote_edit_popover(pane_origin, pane_size, cx);
            let translate_popover =
                self.translate
                    .render("md-translate", None, None, Some(pane_size), window, cx, |this| {
                        &mut this.translate
                    });
            let note_badges: Vec<AnyElement> =
                if !self.source && (!self.annotations.is_empty() || !self.canvas_backlinks.is_empty())
                {
                    let editor = self.visual_editor.read(cx);
                    let revision = editor.model().revision();
                    let structure_revision = editor.structure_revision();
                    let needs_canvas_refresh = match &self.canvas_highlight_ends {
                        Some((cached_rev, cached_struct, ends)) if *cached_rev == revision && *cached_struct == structure_revision => false,
                        Some((cached_rev, cached_struct, ends))
                            if *cached_struct == structure_revision
                                && ends.len() == self.canvas_backlinks.len() =>
                        {
                            // Reuse cached backlink positions unless an edited leaf holds one of them.
                            editor
                                .edited_leaves_since(*cached_rev)
                                .is_none_or(|mut edited| {
                                    edited.any(|id| ends.iter().any(|(pos, _)| pos.block == id))
                                })
                        }
                        _ => true,
                    };
                    if needs_canvas_refresh {
                        let ends = self.canvas_backlinks.iter().enumerate()
                            .filter_map(|(index, link)| {
                                let (occurrence, quote) =
                                    link.anchor_ref.strip_prefix("md_quote_at:")?.split_once(':')?;
                                let selection = editor.model().quote_selection(
                                    quote, occurrence.parse().ok()?, false,
                                )?;
                                let BlockSelection::Text { head, .. } = selection else {
                                    unreachable!("quote selection returns a text range");
                                };
                                Some((head, index))
                            })
                            .collect();
                        self.canvas_highlight_ends = Some((revision, structure_revision, ends));
                    } else if let Some((cached_rev, _, _)) = &mut self.canvas_highlight_ends {
                        *cached_rev = revision;
                    }
                    let mut canvas_badges = std::collections::HashMap::new();
                    if let Some((_, _, ends)) = &self.canvas_highlight_ends {
                        for &(end, index) in ends {
                            if let Some(bounds) = editor.highlighted_end_bounds(end) {
                                // The first backlink follows the index's stable canvas/node order.
                                canvas_badges.entry(end).or_insert((index, bounds, false));
                            }
                        }
                    }
                    let mut seen_ids = std::collections::HashSet::new();
                    let mut badges = Vec::new();
                    let palette = crate::theme::palette();
                    let right_limit = (pane_size.width - px(18.)).max(px(8.));
                    let note_bounds = if self.annotations.is_empty() {
                        Vec::new()
                    } else {
                        editor.visible_highlight_end_bounds()
                    };
                    for (quote, end, bounds) in note_bounds {
                        let rel_y = bounds.bottom() - pane_origin.y - px(12.);
                        if rel_y < px(0.) || rel_y > pane_size.height - px(14.) {
                            continue;
                        }
                        let item = self.annotations.iter().find(|a| {
                            a.quote.trim() == quote && !seen_ids.contains(&a.id)
                        });
                        if let Some(item) = item {
                            let next_x = if let Some((_, _, beside_note)) = canvas_badges.get_mut(&end) {
                                *beside_note = true;
                                (right_limit - px(15.)).max(px(8.))
                            } else {
                                right_limit
                            };
                            let rel_x = (bounds.right() - pane_origin.x + px(2.))
                                .clamp(px(8.), next_x);
                            seen_ids.insert(item.id);
                            let id = item.id;
                            let comment = item.comment.clone();
                            let badge_rgb = HIGHLIGHT_COLORS
                                .iter()
                                .find(|(n, _, _)| *n == item.color)
                                .map(|(_, _, hex)| *hex)
                                .unwrap_or(0xfacc15);
                            let base_color: Hsla = gpui_kit::rgb(badge_rgb).into();
                            let is_active = self.active_annotation_id == Some(id);
                            let subtle_color = Hsla {
                                a: if is_active { 0.95 } else { 0.68 },
                                ..base_color
                            };
                            let hover_color = Hsla { a: 1.0, ..base_color };
                            badges.push(
                                div()
                                    .id(("md-note-badge", id as usize))
                                    .absolute()
                                    .left(rel_x)
                                    .top(rel_y)
                                    .size(px(14.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(subtle_color)
                                    .hover(move |s| s.text_color(hover_color))
                                    .cursor_pointer()
                                    .child(
                                        crate::ui::icon(IconName::MessageSquareText).size(px(12.)),
                                    )
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |pane, _, window, cx| {
                                        pane.active_highlight_span = None;
                                        pane.active_annotation_id = Some(id);
                                        pane.selected_annotation_id = Some(id);
                                        let is_empty = comment.trim().is_empty();
                                        pane.editing_popover_annotation = is_empty;
                                        let note_input = pane.note_input.clone();
                                        let comment_cl = comment.clone();
                                        window.defer(cx, move |window, cx| {
                                            note_input.update(cx, |input, cx| {
                                                input.set_value(comment_cl, window, cx);
                                                if is_empty {
                                                    input.focus(window, cx);
                                                }
                                            });
                                        });
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }

                    for (idx, bounds, beside_note) in canvas_badges.into_values() {
                        let rel_y = bounds.bottom() - pane_origin.y - px(12.);
                        if rel_y >= px(0.) && rel_y <= pane_size.height - px(14.) {
                            let next_x = (bounds.right() - pane_origin.x + px(2.))
                                .max(px(8.)) + if beside_note { px(15.) } else { px(0.) };
                            let link = self.canvas_backlinks[idx].clone();
                            let base_color: Hsla = gpui_kit::rgb(palette.accent).into();
                            let subtle_color = Hsla { a: 0.72, ..base_color };
                            let hover_color = Hsla { a: 1.0, ..base_color };
                            badges.push(
                                div()
                                    .id(("md-canvas-badge", idx))
                                    .absolute()
                                    .left(next_x.min(right_limit))
                                    .top(rel_y)
                                    .size(px(14.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(subtle_color)
                                    .hover(move |s| s.text_color(hover_color))
                                    .cursor_pointer()
                                    .tooltip(|window, cx| {
                                        crate::ui::tooltip("在画布中查看", window, cx)
                                    })
                                    .child(crate::ui::icon(IconName::LayoutGrid).size(px(11.5)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(MarkdownEvent::OpenCanvasBacklink(link.clone()));
                                    }))
                                    .into_any_element(),
                            );
                        }
                    }
                    badges
                } else {
                    Vec::new()
                };

            let show_templates = self.show_empty_templates();
            let template_pills = show_templates.then(|| {
                div()
                    .id("md-empty-templates")
                    .w_full()
                    .pb(SPACING.inset_surface)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .id("md-template-todo")
                            .h(px(30.))
                            .px(SPACING.inset)
                            .rounded_full()
                            .bg(rgb(0xf4f4f2))
                            .border_1()
                            .border_color(rgb(0xe8e7e3))
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(0xeae9e5)))
                            .active(|s| s.bg(rgb(0xe2e1dc)))
                            .on_click(cx.listener(|pane, _, window, cx| {
                                pane.apply_empty_template("todo", window, cx);
                            }))
                            .child(
                                crate::ui::icon(IconName::ListTodo)
                                    .size(px(14.))
                                    .text_color(rgb(0x16a34a)),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(rgb(0x37352f))
                                    .child(crate::i18n::markdown::TEMPLATE_TODO_LABEL.get()),
                            ),
                    )
            });
            let template_ghost_preview = show_templates.then(|| {
                let date_label = crate::i18n::markdown::today_date_or_fallback();
                let ghost_items = [
                    crate::i18n::markdown::TEMPLATE_TODO_CH1.get(),
                    crate::i18n::markdown::TEMPLATE_TODO_CH2.get(),
                    crate::i18n::markdown::TEMPLATE_TODO_CH3.get(),
                ];
                let item_size = px(self.settings.markdown_font_size as f32);
                div()
                    .id("md-template-ghost-preview")
                    .w_full()
                    .pt(SPACING.stack_tight)
                    .opacity(0.48)
                    .cursor_text()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|pane, _, window, cx| {
                            pane.defer_focus_visual(window, cx);
                        }),
                    )
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .child(
                        div()
                            .text_size(px(24.))
                            .line_height(relative(1.3))
                            .font_semibold()
                            .text_color(rgb(0x787774))
                            .child(crate::i18n::markdown::TEMPLATE_TODO_TITLE.get()),
                    )
                    .child(
                        div()
                            .pt(SPACING.inline_tight)
                            .text_size(px(18.))
                            .line_height(relative(1.35))
                            .font_semibold()
                            .text_color(rgb(0x787774))
                            .child(date_label),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline)
                            .children(ghost_items.into_iter().map(|label| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div()
                                            .size(px(15.))
                                            .flex_shrink_0()
                                            .rounded(RADIUS.chip)
                                            .border_1()
                                            .border_color(rgb(0xa8a7a2)),
                                    )
                                    .child(
                                        div()
                                            .text_size(item_size)
                                            .text_color(rgb(0x787774))
                                            .child(label),
                                    )
                            })),
                    )
            });

            // Advance any active critically-damped wheel spring or jump glide
            // before the scroll container lays out so frames paint with 0-frame lag.
            if self.visual_editor.read(cx).advance_scroll_glide(!cx.reduce_motion()) {
                window.request_animation_frame();
            }

            // Chrome-like ~96-100px per discrete 3-line Windows mouse-wheel notch.
            let wheel_line_height =
                px((self.settings.markdown_font_size as f32 * 2.0).clamp(30.0, 36.0));

            content = content.child(
                // Floating controls must be outside the scroll owner: their
                // screen-relative positions otherwise enlarge its scroll bounds.
                div().relative().flex_1().min_w_0().min_h_0()
                .child({
                    let editor = self.visual_editor.clone();
                    let pane = cx.entity().downgrade();
                    canvas(
                        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                        move |_, hitbox, window, _| {
                            let editor = editor.clone();
                            let pane = pane.clone();
                            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                                if phase != DispatchPhase::Capture
                                    || event.modifiers.control
                                    || event.modifiers.shift
                                    || !hitbox.should_handle_scroll(window)
                                {
                                    return;
                                }
                                if pane
                                    .upgrade()
                                    .is_some_and(|pane| {
                                        let p = pane.read(cx);
                                        p.is_link_popover_hovered()
                                            || (p.slash_menu_hovered
                                                && p.active_quick_insert_menu(cx).is_some())
                                    })
                                {
                                    return;
                                }
                                match event.delta {
                                    ScrollDelta::Lines(delta)
                                        if delta.y != 0.0 && delta.x == 0.0 =>
                                    {
                                        let pixel_y = event.delta.pixel_delta(wheel_line_height).y;
                                        let handled = editor.update(cx, |ed, cx| {
                                            if cx.reduce_motion() {
                                                ed.instant_wheel_scroll(pixel_y, cx)
                                            } else {
                                                ed.smooth_wheel_scroll(pixel_y, cx)
                                            }
                                        });
                                        if handled {
                                            if let Some(pane) = pane.upgrade() {
                                                let needs_dismiss = {
                                                    let p = pane.read(cx);
                                                    p.block_menu_for.is_some_and(|m| m.indent_y.is_some())
                                                        || p.link_hover.is_some()
                                                };
                                                if needs_dismiss {
                                                    pane.update(cx, |pane, cx| {
                                                        if pane.block_menu_for.is_some_and(|m| m.indent_y.is_some()) {
                                                            pane.block_menu_for = None;
                                                        }
                                                        pane.dismiss_link_hover(cx);
                                                    });
                                                }
                                            }
                                            cx.stop_propagation();
                                        }
                                    }
                                    ScrollDelta::Pixels(_) => {
                                        editor.update(cx, |ed, _| ed.cancel_smooth_scroll());
                                    }
                                    _ => {}
                                }
                            });
                        },
                    )
                    .absolute()
                    .inset_0()
                })
                .child(div()
                    .id("markdown-content")
                    .size_full()
                    .flex()
                    .items_start()
                    .justify_center()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(self.loading.is_none(), |area| {
                        area.on_drag_move(cx.listener(|pane, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                            let over_image = event.bounds.contains(&event.event.position)
                                && event.drag(cx).paths().iter().any(|path| {
                                    crate::image::clipboard::has_supported_image_extension(path)
                                });
                            pane.visual_editor.update(cx, |editor, cx| {
                                editor.set_external_block_drag_over(over_image, cx);
                            });
                        }))
                        .on_file_drop_exit(cx.listener(|pane, _, _, cx| {
                            pane.visual_editor.update(cx, |editor, cx| {
                                editor.set_external_block_drag_over(false, cx);
                            });
                        }))
                        .on_drop(cx.listener(|pane, paths: &ExternalPaths, window, cx| {
                            pane.drop_image_files(paths, window, cx);
                        }))
                        .on_drag_move(cx.listener(|pane, event: &DragMoveEvent<gpui::ExternalText>, _, cx| {
                            let pos = event
                                .bounds
                                .contains(&event.event.position)
                                .then_some(event.event.position);
                            pane.visual_editor.update(cx, |editor, cx| {
                                editor.set_external_text_drag_over(pos, cx);
                            });
                        }))
                        .on_text_drop_exit(cx.listener(|pane, _, _, cx| {
                            pane.visual_editor.update(cx, |editor, cx| {
                                editor.set_external_text_drag_over(None, cx);
                            });
                        }))
                        .on_drop(cx.listener(|pane, text: &gpui::ExternalText, window, cx| {
                            pane.drop_external_text(text, window, cx);
                        }))
                    })
                    .on_scroll(cx.listener(|pane, _: &ScrollEvent, _, cx| {
                        if pane.block_menu_for.is_some_and(|menu| menu.indent_y.is_some()) {
                            pane.block_menu_for = None;
                        }
                        if pane.link_hover.is_some() {
                            pane.dismiss_link_hover(cx);
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(|pane, ev: &MouseDownEvent, window, cx| {
                        if pane.source
                            || ev.modifiers.shift
                            || ev.click_count != 1
                            || window.default_prevented()
                        {
                            return;
                        }
                        let armed = pane.visual_editor.update(cx, |editor, _| {
                            editor.begin_outer_marquee(ev.position)
                        });
                        if armed {
                            pane.block_menu_for = None;
                            pane.block_menu_turn_open = false;
                            let focus = pane.visual_editor.read(cx).focus_handle(cx);
                            window.focus(&focus, cx);
                            cx.notify();
                        }
                    }))
                    .on_mouse_move(cx.listener(|pane, ev: &MouseMoveEvent, _, cx| {
                        pane.mouse_pos = Some(ev.position);
                        let locked = pane.block_menu_for.map(|menu| menu.block);
                        let next_id = pane
                            .visual_editor
                            .read(cx)
                            .block_handle_at_or_active(Some(ev.position), locked)
                            .map(|target| target.block);
                        if next_id != pane.hovered_block_id {
                            pane.hovered_block_id = next_id;
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .flex_shrink_0()
                            .font_family(crate::ui::sans_font(&self.settings.markdown_font))
                            .text_size(px(self.settings.markdown_font_size as f32))
                            .when_some(self.settings.markdown_line_height.ratio(), |el, ratio| {
                                el.line_height(relative(ratio))
                            })
                            .when(self.settings.line_width_limited, |content| {
                                content.max_w(px(
                                    crate::markdown::LIMITED_LINE_WIDTH
                                        + VISUAL_EDITOR_PADDING_X * 2.,
                                ))
                            })
                            .px(px(VISUAL_EDITOR_PADDING_X))
                            .pt(SPACING.group)
                            .pb(trailing_space)
                            .child(document_title)
                            .children(template_pills)
                            .child(BlockEditor::new(&self.visual_editor)
                                .with_caret_bottom_margin(caret_bottom_margin)
                                .when(self.backdrop_visible, |editor| {
                                    editor.with_content_background_opacity(0.35)
                                }))
                            .children(template_ghost_preview)
                            .when(self.loading.is_some(), |content| {
                                content.child(
                                    div()
                                        .mt(SPACING.inset_surface)
                                        .text_sm()
                                        .text_color(rgb(0x787774))
                                        .child(crate::i18n::markdown::LOADING_MORE_CONTENT.get()),
                                )
                            }),
                    ))
                    .when(!self.backdrop_visible, |area| {
                        let offset_y = f32::from(self.scroll.offset().y);
                        let max_y = f32::from(self.scroll.max_offset().y).max(0.0);
                        let top_alpha = ((-offset_y - 4.0) / 24.0).clamp(0.0, 1.0);
                        let bottom_alpha = (((max_y + offset_y) - 4.0) / 24.0).clamp(0.0, 1.0);
                        let bg: Hsla = gpui_kit::rgb(crate::theme::palette().background).into();
                        area.when(top_alpha > 0.01, |area| {
                            area.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(22.))
                                    .bg(gpui::linear_gradient(
                                        180.,
                                        gpui::linear_color_stop(bg.alpha(top_alpha), 0.),
                                        gpui::linear_color_stop(bg.alpha(0.), 1.),
                                    )),
                            )
                        })
                        .when(bottom_alpha > 0.01, |area| {
                            area.child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(28.))
                                    // Match the editor card's rounded bottom corners;
                                    // otherwise this full-width fade paints a square
                                    // rectangle across the corner arcs.
                                    .when(!self.zen_mode, |fade| {
                                        fade.rounded_b(px(crate::ui::PANEL_RADIUS))
                                    })
                                    .bg(gpui::linear_gradient(
                                        0.,
                                        gpui::linear_color_stop(bg.alpha(bottom_alpha), 0.),
                                        gpui::linear_color_stop(bg.alpha(0.), 1.),
                                    )),
                            )
                        })
                    })
                    .children(block_handle)
                    .children(note_badges)
                    .children(floating_toolbar)
                    .children(slash_menu)
                    .children(annotation_popover)
                    .children(link_hover_popover)
                    .children(link_edit_popover)
                    .children(bookmark_create_popover)
                    .children(tweet_create_popover)
                    .children(footnote_edit_popover)
                    .children(translate_popover)
                    .when(self.is_search_open(), |area| {
                        let palette = crate::theme::palette();
                        let query = self.search_input.read(cx).value().to_string();
                        let count_label = self.search.count_label(&query);
                        let right_offset = px(16.);
                        let active_bg = gpui_kit::rgb(palette.accent).opacity(if palette.is_dark() {
                            0.22
                        } else {
                            0.14
                        });
                        let active_text = gpui_kit::rgb(palette.accent);
                        let muted_text = gpui_kit::rgb(palette.muted);
                        let case_on = self.search.case_sensitive();
                        let word_on = self.search.whole_word();
                        let replace_on = self.search.replacing();
                        let replace_open = replace_on && !self.reading;
                        let replace_sample = crate::ui::sample_disclosure(
                            ("md-search-replace-fold", cx.entity_id().as_u64() as usize),
                            replace_open,
                            window,
                            cx,
                        );
                        let replace_rendered = replace_open || replace_sample.open > 0.001;

                        let search_card = div()
                            .id("md-search-bar")
                            .px(SPACING.inset_compact)
                            .py(SPACING.stack_tight)
                            .rounded(RADIUS.card)
                            .bg(palette.elevated_surface())
                            .border_1()
                            .border_color(palette.card_border())
                            .shadow_md()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        div()
                                            .w(px(230.))
                                            .h(px(26.))
                                            .px(SPACING.inset_compact)
                                            .rounded(RADIUS.chip)
                                            .bg(gpui_kit::rgb(palette.background))
                                            .border_1()
                                            .border_color(gpui_kit::rgb(palette.border))
                                            .flex()
                                            .items_center()
                                            .gap(SPACING.inline_tight)
                                            .child(
                                                Input::new(&self.search_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .xsmall()
                                                    .h(px(22.))
                                                    .text_size(px(12.))
                                                    .flex_1()
                                                    .min_w_0(),
                                            )
                                            .child(
                                                crate::ui::control("toggle-md-case", IconName::CaseSensitive)
                                                    .size(px(20.))
                                                    .rounded(RADIUS.chip)
                                                    .when(case_on, |s| s.bg(active_bg).text_color(active_text))
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new(crate::i18n::markdown::FIND_CASE_SENSITIVE.get()).build(window, cx)
                                                    })
                                                    .on_click(cx.listener(|pane, _, _, cx| {
                                                        pane.toggle_search_case(cx);
                                                    })),
                                            )
                                            .child(
                                                crate::ui::control("toggle-md-word", IconName::WholeWord)
                                                    .size(px(20.))
                                                    .rounded(RADIUS.chip)
                                                    .when(word_on, |s| s.bg(active_bg).text_color(active_text))
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new(crate::i18n::markdown::FIND_WHOLE_WORD.get()).build(window, cx)
                                                    })
                                                    .on_click(cx.listener(|pane, _, _, cx| {
                                                        pane.toggle_search_word(cx);
                                                    })),
                                            ),
                                    )
                                    .when(!self.reading, |row| {
                                        row.child(
                                            crate::ui::control("toggle-md-replace", IconName::Replace)
                                                .size(px(22.))
                                                .when(replace_on, |s| s.bg(active_bg).text_color(active_text))
                                                .tooltip(|window, cx| {
                                                    Tooltip::new(crate::i18n::markdown::FIND_TOGGLE_REPLACE.get()).build(window, cx)
                                                })
                                                .on_click(cx.listener(|pane, _, window, cx| {
                                                    pane.toggle_replace(window, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        div()
                                            .w(px(1.))
                                            .h(px(14.))
                                            .mx(SPACING.inline_tight)
                                            .bg(gpui_kit::rgb(palette.divider)),
                                    )
                                    .child(
                                        crate::ui::control("prev-md-search", IconName::ChevronLeft)
                                            .size(px(20.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::FIND_PREV.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                let q = pane.search_input.read(cx).value().to_string();
                                                pane.step_search(&q, -1, cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        crate::ui::control("next-md-search", IconName::ChevronRight)
                                            .size(px(20.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::FIND_NEXT.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                let q = pane.search_input.read(cx).value().to_string();
                                                pane.step_search(&q, 1, cx);
                                                cx.notify();
                                            })),
                                    )
                                    .when_some(count_label, |row, label| {
                                        row.child(
                                            div()
                                                .px(SPACING.inline_tight)
                                                .text_size(px(11.))
                                                .text_color(muted_text)
                                                .flex_shrink_0()
                                                .child(label),
                                        )
                                    })
                                    .child(
                                        crate::ui::control("close-md-search", IconName::Close)
                                            .size(px(20.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::FIND_CLOSE.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, window, cx| {
                                                pane.close_search(window, cx);
                                            })),
                                    ),
                            )
                            .when(replace_rendered, |col| {
                                let replace_row = div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        div()
                                            .w(px(230.))
                                            .h(px(26.))
                                            .px(SPACING.inset_compact)
                                            .rounded(RADIUS.chip)
                                            .bg(gpui_kit::rgb(palette.background))
                                            .border_1()
                                            .border_color(gpui_kit::rgb(palette.border))
                                            .flex()
                                            .items_center()
                                            .child(
                                                Input::new(&self.replace_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .xsmall()
                                                    .h(px(22.))
                                                    .text_size(px(12.))
                                                    .flex_1()
                                                    .min_w_0(),
                                            ),
                                    )
                                    .child(
                                        crate::ui::control("replace-md-one", IconName::Replace)
                                            .size(px(22.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::REPLACE_ONE.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.replace_current(cx);
                                            })),
                                    )
                                    .child(
                                        crate::ui::control("replace-md-all", IconName::ReplaceAll)
                                            .size(px(22.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::REPLACE_ALL.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.replace_all(cx);
                                            })),
                                    );
                                col.child(crate::ui::disclosure_body(
                                    ("md-search-replace-body", cx.entity_id().as_u64() as usize),
                                    replace_open,
                                    replace_sample,
                                    replace_row,
                                    window,
                                    cx,
                                ))
                            });

                        area.child(
                            div()
                                .absolute()
                                .top_2p5()
                                .right(right_offset)
                                .child(crate::ui::popover_enter(
                                    search_card,
                                    "md-search-bar-enter",
                                    crate::ui::PopoverDirection::Down,
                                )),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical(&self.scroll)),
                    ),
            );

            // Observe outer pane width (for wide auto-open / narrow overlay switching)
            // and scroll offset changes (including scrollbar drag) after BlockEditor prepaints.
            {
                let weak_pane = cx.weak_entity();
                let pane_outer_width = self.pane_outer_width.clone();
                let last_scroll_y = self.last_scroll_y.clone();
                let scroll = self.scroll.clone();
                let visual_editor = self.visual_editor.clone();
                let current_active = self.active_heading;
                let initialized = self.outline_initialized;
                content = content.child(
                    canvas(
                        move |bounds, window, cx| {
                            let width = f32::from(bounds.size.width);
                            if width > 0.0 {
                                let prev = pane_outer_width.get();
                                let crossed_overlay = (prev > 0.0 && prev < outline::OVERLAY_WIDTH)
                                    != (width < outline::OVERLAY_WIDTH);
                                let crossed_auto = (prev < outline::AUTO_OPEN_WIDTH)
                                    != (width >= outline::AUTO_OPEN_WIDTH);
                                if !initialized || crossed_overlay || crossed_auto {
                                    let weak = weak_pane.clone();
                                    window.defer(cx, move |_, cx| {
                                        if let Some(pane) = weak.upgrade() {
                                            pane.update(cx, |pane, cx| {
                                                pane.handle_pane_width(width, cx)
                                            });
                                        }
                                    });
                                } else {
                                    pane_outer_width.set(width);
                                }
                            }
                            let scroll_y = scroll.offset().y;
                            if (f32::from(scroll_y) - f32::from(last_scroll_y.get())).abs() > 0.5 {
                                last_scroll_y.set(scroll_y);
                                let trigger = Self::outline_trigger_offset_for(scroll.bounds().size.height);
                                let next = visual_editor.read(cx).active_heading_index(trigger);
                                if next != current_active {
                                    let weak = weak_pane.clone();
                                    window.defer(cx, move |_, cx| {
                                        if let Some(pane) = weak.upgrade() {
                                            pane.update(cx, |pane, cx| {
                                                pane.sync_active_heading(cx)
                                            });
                                        }
                                    });
                                }
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                );
            }

            if self.is_outline_rendered() && outline_overlay {
                content = content.child(outline::render_overlay(self, window, cx));
            }

            // Keep the document width stable when deleting the last annotation.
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
                let mut order = self.annotation_order.borrow_mut();
                // Quote lookup can scan the document. Reuse the order while the
                // text and records are unchanged, including during drawer animation.
                if order.as_ref().is_none_or(|(cached, _)| *cached != revision) {
                    let source_model = self.visual_needs_sync.then(|| {
                        BlockEditorModel::from_markdown(self.text.as_str(), self.extensions.clone())
                            .expect("Markdown source parses with the configured extensions")
                    });
                    let model = source_model.as_ref().unwrap_or_else(|| editor.model());
                    let mut indices: Vec<_> = (0..self.annotations.len()).collect();
                    indices.sort_by_cached_key(|&index| {
                        let item = &self.annotations[index];
                        let position = model.quote_order_key(&item.quote, item.occurrence);
                        // Use the saved ID to break ties and keep unresolved items stable.
                        (!item.pinned, position.is_none(), position, item.id)
                    });
                    *order = Some((revision, indices));
                }
                let cards = order.as_ref().expect("annotation order is populated").1.iter().map(|&index| {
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

                    annotations::ui::drawer_row(
                        SharedString::from(format!("md-ann-card-{id}")),
                        is_selected,
                        is_editing,
                        palette,
                    )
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
                                                .tooltip(move |window, cx| {
                                                    crate::ui::tooltip(pin_tip, window, cx)
                                                })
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
                                                .tooltip(|window, cx| {
                                                    crate::ui::tooltip(
                                                        crate::i18n::common::EDIT.get(),
                                                        window,
                                                        cx,
                                                    )
                                                })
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

            content = div().relative().flex().flex_1().min_w_0().min_h_0().child(
                div()
                    .id("markdown-annotations-layout")
                    .relative()
                    .flex()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .on_drag_move(cx.listener(
                        |pane, event: &DragMoveEvent<AnnotationsDrawerResizeDrag>, _, cx| {
                            let Some((start_x, start_w)) = pane.annotations_drawer_drag else {
                                return;
                            };
                            let delta = f32::from(event.event.position.x) - start_x;
                            let next_w = (start_w - delta).clamp(200., 800.).round();
                            if (pane.annotations_drawer_width - next_w).abs() >= 1.0 {
                                pane.annotations_drawer_width = next_w;
                                cx.notify();
                            }
                        },
                    ))
                    .child(div().relative().flex().flex_1().min_w_0().min_h_0().h_full().child(content))
                    .children(drawer_panel),
            );
        }

        // Pane chrome: the badge stays put while the document scrolls and is
        // shared by both view modes, which report the same source text.
        if !self.show_annotations_drawer {
            let editor = self.visual_editor.read(cx);
            let mut formats = None;
            if !self.source && !editor.is_readonly() && editor.focus_handle(cx).is_focused(window)
                && editor.model().selection().is_collapsed()
            {
                let marks = editor.model().active_marks();
                let mut icons = [
                    (MarkKind::Bold, IconName::Bold),
                    (MarkKind::Strikethrough, IconName::Strikethrough),
                    (MarkKind::Italic, IconName::Italic),
                    (MarkKind::Underline, IconName::Underline),
                    (MarkKind::Code, IconName::Code),
                ]
                .into_iter()
                .filter(|(kind, _)| marks.has(*kind))
                .map(|(_, icon)| crate::ui::icon(icon).size(px(12.)))
                .peekable();
                if icons.peek().is_some() {
                    let palette = crate::theme::palette();
                    formats = Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .text_color(gpui_kit::rgb(palette.accent))
                            .children(icons)
                            .pr(SPACING.inline)
                            .mr(SPACING.inline)
                            .border_r_1()
                            .border_color(gpui_kit::rgb(palette.border))
                            .into_any_element(),
                    );
                }
            }
            if self.char_count > 0 || formats.is_some() {
                content = content.child(crate::ui::char_count_badge(self.char_count, formats));
            }
        }

        let visual_editor = self.visual_editor.clone();
        let image_dir = (!self.source).then(|| {
            self.path.parent().expect("Markdown file has parent").to_owned()
        });
        div()
            .relative()
            .size_full()
            .font_family(crate::ui::sans_font(&self.settings.interface_font))
            .text_size(px(13.))
            .when(!self.source, |pane| pane.key_context("FolioMarkdownVisual"))
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            // The workspace container supplies the surface and unified header bar.
            .child(crate::ui::ctrl_scroll_capture(cx.listener(
                |pane, event: &ScrollEvent, window, cx| {
                    if event.modifiers.control {
                        let delta = if event.delta.pixel_delta(px(20.)).y > px(0.) {
                            1
                        } else {
                            -1
                        };
                        pane.settings.markdown_font_size =
                            crate::model::adjust_body_font_size(pane.settings.markdown_font_size, delta);
                        let rem_size = window.rem_size();
                        pane.visual_editor.update(cx, |editor, cx| {
                            let body_size = px(pane.settings.markdown_font_size as f32);
                            editor.set_code_styles(
                                crate::ui::inline_code_style(&pane.settings, body_size),
                                crate::ui::block_code_style(&pane.settings, body_size),
                                cx,
                            );
                            editor.set_typography_styles(
                                crate::ui::markdown_paragraph_gap(body_size, rem_size),
                                move |level| crate::ui::markdown_heading_style(body_size, level),
                                cx,
                            );
                        });
                        pane.zoom_hud
                            .show(pane.settings.markdown_font_size, cx, |pane| {
                                &mut pane.zoom_hud
                            });
                        cx.stop_propagation();
                        cx.notify();
                        cx.emit(MarkdownEvent::Zoom(pane.settings.markdown_font_size));
                    }
                },
            )))
            .child(content)
            .children(outline::render_peek(self, window, cx))
            .on_drag_move(cx.listener(
                |pane, e: &DragMoveEvent<OutlineResizeDrag>, _, cx| {
                    if let Some((start_x, start_w)) = pane.outline_drag {
                        let delta = f32::from(e.event.position.x) - start_x;
                        let next = (start_w + delta).clamp(outline::MIN_WIDTH, outline::MAX_WIDTH);
                        if (pane.outline_width - next).abs() >= 0.5 {
                            pane.outline_width = next;
                            cx.notify();
                        }
                    }
                },
            ))
            .on_drop(cx.listener(|pane, _: &OutlineResizeDrag, _, cx| {
                if pane.outline_drag.take().is_some()
                    && pane.outline_peek_open
                    && !pane.is_outline_peek_hovered()
                {
                    pane.schedule_outline_peek_close(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|pane, _, _, cx| {
                    if pane.outline_drag.take().is_some()
                        && pane.outline_peek_open
                        && !pane.is_outline_peek_hovered()
                    {
                        pane.schedule_outline_peek_close(cx);
                    }
                }),
            )
            .when_some(self.zoom_hud.render("md-zoom-hud"), |pane, hud| {
                pane.child(hud)
            })
            .on_key_down(cx.listener(|pane, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if pane.active_quick_insert_menu(cx).is_some()
                    {
                        pane.dismissed_slash_prefix =
                            pane.visual_editor.read(cx).caret_prefix().map(str::to_owned);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if pane.outline_peek_open {
                        pane.dismiss_outline_peek(cx);
                        cx.stop_propagation();
                        return;
                    }
                    if !pane.source && pane.is_outline_open() && pane.is_outline_overlay() {
                        pane.close_outline(cx);
                        cx.stop_propagation();
                        return;
                    }
                    if pane.show_color_picker
                        || pane.link_edit.is_some()
                        || pane.bookmark_create.is_some()
                        || pane.tweet_create.is_some()
                        || pane.link_hover.is_some()
                        || pane.block_menu_for.is_some()
                        || pane.active_annotation_id.is_some()
                        || pane.active_highlight_span.is_some()
                        || pane.search.is_open()
                        || pane.translate.is_open()
                    {
                        let was_search = pane.search.is_open();
                        let was_link_edit = pane.link_edit.is_some()
                            || pane.bookmark_create.is_some()
                            || pane.tweet_create.is_some();
                        pane.close_color_picker();
                        pane.link_edit = None;
                        pane.bookmark_create = None;
                        pane.tweet_create = None;
                        pane.dismiss_link_hover(cx);
                        pane.block_menu_for = None;
                        pane.block_menu_turn_open = false;
                        pane.active_annotation_id = None;
                        pane.active_highlight_span = None;
                        pane.search.dismiss();
                        pane.translate.dismiss();
                        if was_search || was_link_edit {
                            pane.defer_focus_visual(window, cx);
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pane, _, _, cx| {
                    if pane.is_link_popover_hovered() || pane.translate.is_hovered() {
                        return;
                    }
                    pane.close_color_picker();
                    pane.clear_toolbar_nav();
                    pane.link_edit = None;
                    pane.bookmark_create = None;
                    pane.tweet_create = None;
                    pane.dismiss_link_hover(cx);
                    pane.block_menu_for = None;
                    pane.block_menu_turn_open = false;
                    if pane.translate.is_open() {
                        pane.translate.dismiss();
                        cx.notify();
                    }
                    cx.emit(MarkdownEvent::Focus);
                }),
            )
            .on_modifiers_changed(cx.listener(|pane, ev: &ModifiersChangedEvent, _, cx| {
                pane.on_modifiers_changed(ev.modifiers, cx);
            }))
            .on_action(cx.listener(|pane, _: &FindInDocument, window, cx| {
                pane.open_search(window, cx);
            }))
            .on_action(cx.listener(|pane, _: &ReplaceInDocument, window, cx| {
                pane.open_replace(window, cx);
            }))
            .on_action(
                cx.listener(|pane, _: &gpui_kit::component::input::Search, window, cx| {
                    if !pane.source {
                        pane.open_search(window, cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|pane, _: &ToggleSource, window, cx| pane.toggle_source(window, cx)),
            )
            .on_action(cx.listener(|pane, _: &Bold, _, cx| {
                pane.run_command(EditorCommand::ToggleMark(MarkKind::Bold), cx)
            }))
            .on_action(cx.listener(|pane, _: &Italic, _, cx| {
                pane.run_command(EditorCommand::ToggleMark(MarkKind::Italic), cx)
            }))
            .on_action(cx.listener(|pane, _: &Underline, _, cx| {
                pane.run_command(EditorCommand::ToggleMark(MarkKind::Underline), cx)
            }))
            .on_action(cx.listener(|pane, _: &Strikethrough, _, cx| {
                pane.run_command(EditorCommand::ToggleMark(MarkKind::Strikethrough), cx)
            }))
            .on_action(cx.listener(|pane, _: &InlineCode, _, cx| {
                pane.run_command(EditorCommand::ToggleMark(MarkKind::Code), cx)
            }))
            .on_action(cx.listener(|pane, _: &Highlight, _, cx| {
                let c = pane.active_highlight_color.clone();
                pane.apply_highlight_color(&c, cx);
            }))
            .on_action(cx.listener(|pane, _: &LinkAction, _, cx| {
                pane.visual_editor
                    .update(cx, |editor, cx| editor.request_link_edit(cx));
            }))
            .on_action(cx.listener(|pane, _: &HeadingAction, _, cx| {
                pane.run_command(
                    EditorCommand::SetBlockKind(BlockKind::Heading { level: 2 }),
                    cx,
                )
            }))
            .on_action(cx.listener(|pane, _: &BulletList, _, cx| {
                pane.run_command(EditorCommand::ToggleList { ordered: false }, cx)
            }))
            .on_action(cx.listener(|pane, _: &TaskList, _, cx| {
                pane.run_command(EditorCommand::ToggleTask, cx)
            }))
            .on_action(
                cx.listener(|pane, _: &InsertImage, window, cx| pane.insert_image(window, cx)),
            )
            .on_action(cx.listener(|pane, _: &InsertTable, _, cx| {
                pane.run_command(EditorCommand::InsertTable { rows: 3, cols: 3 }, cx)
            }))
            .folio_context_menu(move |menu, window, cx| {
                let menu = if let Some(dir) = &image_dir
                    && let Some(uri) = visual_editor.read(cx).image_url_at(window.mouse_position())
                {
                    let image = crate::image::clipboard::CopyImage::Markdown(dir.clone(), uri);
                    menu.item(image.menu_item()).separator()
                } else {
                    menu
                };
                let has_selection = !visual_editor.read(cx).selection().is_collapsed();
                let cut_editor = visual_editor.clone();
                let copy_editor = visual_editor.clone();
                let paste_editor = visual_editor.clone();
                let select_all_editor = visual_editor.clone();
                menu.min_w(px(180.))
                    .item(
                        crate::ui::FolioMenuItem::new(crate::i18n::workspace::MENU_CUT.get())
                            .icon(IconName::Scissors)
                            .shortcut("Ctrl+X")
                            .disabled(!has_selection)
                            .on_click(move |_, window, cx| {
                                cut_editor.update(cx, |editor, cx| {
                                    if let Some(text) = editor.selected_plain_text() {
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    }
                                    let _ = editor.run(EditorCommand::DeleteSelection, cx);
                                    editor.focus(window, cx);
                                });
                            }),
                    )
                    .item(
                        crate::ui::FolioMenuItem::new(crate::i18n::common::COPY.get())
                            .icon(IconName::Copy)
                            .shortcut("Ctrl+C")
                            .disabled(!has_selection)
                            .on_click(move |_, window, cx| {
                                copy_editor.update(cx, |editor, cx| {
                                    if let Some(text) = editor.selected_plain_text() {
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    }
                                    editor.focus(window, cx);
                                });
                            }),
                    )
                    .item(
                        crate::ui::FolioMenuItem::new(crate::i18n::workspace::MENU_PASTE.get())
                            .icon(IconName::ClipboardPaste)
                            .shortcut("Ctrl+V")
                            .on_click(move |_, window, cx| {
                                paste_editor.update(cx, |editor, cx| {
                                    if let Some(item) = cx.read_from_clipboard() {
                                        editor.paste(item, false, cx);
                                    }
                                    editor.focus(window, cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        crate::ui::FolioMenuItem::new(crate::i18n::workspace::MENU_SELECT_ALL.get())
                            .icon(IconName::SquareDashed)
                            .shortcut("Ctrl+A")
                            .on_click(move |_, window, cx| {
                                select_all_editor.update(cx, |editor, cx| {
                                    let _ = editor.run(EditorCommand::SelectAll, cx);
                                    editor.focus(window, cx);
                                });
                            }),
                    )
            })
            .when_some(
                self.formula_editor
                    .as_ref()
                    .map(|session| (session.editor.clone(), session.display, session.last_good.clone())),
                |pane, (editor, display, last_good)| {
                    let latex_now = editor.read(cx).value().to_string();
                    let math = self.math.read(cx);
                    let scale = math.preview_scale(display);
                    let preview = {
                        let mut guard = last_good.borrow_mut();
                        math.preview(&latex_now, display, &mut guard)
                    };
                    let palette = crate::theme::palette();
                    let preview_bg = gpui_kit::rgb(palette.background);
                    let preview_border = palette.card_border();
                    let (preview_body, is_stale) = match preview {
                        MathPreview::Ready(layout) => {
                            let width = (layout.width * scale).ceil() + 4.;
                            let height = (layout.height * scale).ceil() + 6.;
                            (
                                Some(
                                    canvas(
                                        |_, _, _| (),
                                        move |bounds, _, window, cx| {
                                            layout.paint_with_alpha(
                                                bounds.origin,
                                                scale,
                                                1.0,
                                                window,
                                                cx,
                                            )
                                        },
                                    )
                                    .w(px(width))
                                    .h(px(height))
                                    .into_any_element(),
                                ),
                                false,
                            )
                        }
                        MathPreview::Stale(layout) => {
                            let width = (layout.width * scale).ceil() + 4.;
                            let height = (layout.height * scale).ceil() + 6.;
                            (
                                Some(
                                    canvas(
                                        |_, _, _| (),
                                        move |bounds, _, window, cx| {
                                            layout.paint_with_alpha(
                                                bounds.origin,
                                                scale,
                                                0.42,
                                                window,
                                                cx,
                                            )
                                        },
                                    )
                                    .w(px(width))
                                    .h(px(height))
                                    .into_any_element(),
                                ),
                                true,
                            )
                        }
                        MathPreview::Empty | MathPreview::Pending | MathPreview::Failed => {
                            (None, false)
                        }
                    };
                    // Block the underlying editor's mouse handler while the formula input is open,
                    // and intercept Escape / Ctrl+Enter in capture phase before Editor or Workspace
                    // actions (Escape / Dismiss / Compile) can consume them.
                    pane.child(crate::ui::modal_overlay(
                        crate::i18n::markdown::EDIT_FORMULA_TITLE.get(),
                        None,
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.stack)
                            .capture_action(cx.listener(
                                |pane, _: &gpui_kit::base::input::Escape, window, cx| {
                                    pane.cancel_formula_editor(window, cx);
                                    cx.stop_propagation();
                                },
                            ))
                            .capture_action(cx.listener(
                                |pane, _: &crate::workspace::Dismiss, window, cx| {
                                    pane.cancel_formula_editor(window, cx);
                                    cx.stop_propagation();
                                },
                            ))
                            .capture_action(cx.listener(
                                |pane, action: &gpui_kit::base::input::Enter, window, cx| {
                                    if action.secondary {
                                        pane.apply_formula_editor(window, cx);
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .capture_action(cx.listener(
                                |pane, _: &crate::workspace::Compile, window, cx| {
                                    pane.apply_formula_editor(window, cx);
                                    cx.stop_propagation();
                                },
                            ))
                            .capture_key_down(cx.listener(
                                |pane, ev: &KeyDownEvent, window, cx| {
                                    if ev.keystroke.key == "escape" {
                                        pane.cancel_formula_editor(window, cx);
                                        cx.stop_propagation();
                                    } else if ev.keystroke.key == "enter"
                                        && (ev.keystroke.modifiers.control
                                            || ev.keystroke.modifiers.platform)
                                    {
                                        pane.apply_formula_editor(window, cx);
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .child(
                                div()
                                    .w_full()
                                    .min_h(px(96.))
                                    .px(SPACING.inset_surface)
                                    .py(SPACING.inset_surface)
                                    .rounded(RADIUS.card)
                                    .bg(preview_bg)
                                    .border_1()
                                    .border_color(if is_stale {
                                        preview_border
                                    } else {
                                        palette.accent_alpha(0.28)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .overflow_hidden()
                                    .children(preview_body),
                            )
                            .child(
                                div().h(px(140.)).w_full().child(
                                    Editor::new(&editor)
                                        .appearance(false)
                                        .bordered(true)
                                        .size_full()
                                        .font_family("Consolas")
                                        .text_size(px(16.)),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(SPACING.inline)
                                    .child(
                                        crate::ui::button_secondary(
                                            "cancel-formula",
                                            crate::i18n::common::CANCEL.get(),
                                        )
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            pane.cancel_formula_editor(window, cx);
                                        })),
                                    )
                                    .child(
                                        crate::ui::button_primary(
                                            "apply-formula",
                                            crate::i18n::common::APPLY.get(),
                                        )
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            pane.apply_formula_editor(window, cx);
                                        })),
                                    ),
                            ),
                    ))
                },
            )
            .when_some(self.pending_image.clone(), |pane, (_, destination)| {
                pane.child(crate::ui::modal_overlay(
                    crate::i18n::markdown::OVERWRITE_IMAGE_TITLE.get(),
                    Some(destination.to_string_lossy().into_owned()),
                    div()
                        .flex()
                        .justify_end()
                        .gap(SPACING.inline)
                        .child(
                            crate::ui::button_secondary(
                                "cancel-image-overwrite",
                                crate::i18n::common::CANCEL.get(),
                            )
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.pending_image = None;
                                cx.notify();
                            })),
                        )
                        .child(
                            crate::ui::button_danger(
                                "confirm-image-overwrite",
                                crate::i18n::common::REPLACE.get(),
                            )
                            .on_click(cx.listener(|pane, _, _, cx| pane.confirm_image_import(cx))),
                        ),
                ))
            })
            .when_some(self.image_error.clone(), |pane, error| {
                pane.child(crate::ui::modal_overlay(
                    crate::i18n::markdown::IMAGE_IMPORT_FAILED.get(),
                    Some(error),
                    div().flex().justify_end().child(
                        crate::ui::button_primary(
                            "dismiss-image-error",
                            crate::i18n::common::CONFIRM.get(),
                        )
                        .on_click(cx.listener(|pane, _, _, cx| {
                            pane.image_error = None;
                            cx.notify();
                        })),
                    ),
                ))
            })
    }
}
