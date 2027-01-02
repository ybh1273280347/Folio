use super::*;

impl CardWallPane {
    /// Reusable borderless inline topic editor row (chips with `×`, inline `+ Topic…` input,
    /// and clickable suggestions from existing card topics).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_topic_editor_row(
        &self,
        id_prefix: &str,
        topics: &[String],
        input: &Entity<InputState>,
        style: &StickyCardStyle,
        on_remove: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + Clone + 'static,
        on_pick_suggestion: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>)
            + Clone
            + 'static,
        trailing: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chip_bg: Hsla = if style.is_dark {
            gpui_kit::rgba(0xffffff12).into()
        } else {
            gpui_kit::rgba(0x0000000b).into()
        };
        let chip_hover: Hsla = if style.is_dark {
            gpui_kit::rgba(0xffffff1e).into()
        } else {
            gpui_kit::rgba(0x00000014).into()
        };
        let query = input.read(cx).value();
        let suggestions = self.topic_suggestions(topics, &query);

        let mut row = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(6.))
            .gap_y(px(5.));

        for (idx, topic) in topics.iter().enumerate() {
            let topic_remove = topic.clone();
            let remove_cb = on_remove.clone();
            let muted = style.muted();
            let text_col = style.text();
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id_prefix}-chip-{idx}")))
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(RADIUS.chip)
                    .bg(chip_bg)
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(11.5))
                    .text_color(text_col)
                    .child(format!("#{topic}"))
                    .child(
                        div()
                            .id(SharedString::from(format!("{id_prefix}-rm-{idx}")))
                            .cursor_pointer()
                            .text_color(muted)
                            .hover(move |s| s.text_color(text_col))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                cx.stop_propagation();
                                remove_cb(pane, topic_remove.clone(), window, cx);
                            }))
                            .child(Icon::new(IconName::Close).size(px(10.))),
                    ),
            );
        }

        row = row.child(
            div()
                .w(px(92.))
                .min_w(px(72.))
                .text_size(px(11.5))
                .text_color(style.text())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(input)
                        .appearance(false)
                        .bordered(false)
                        .px_0()
                        .py_0()
                        .h(px(20.)),
                ),
        );

        if let Some(trailing_el) = trailing {
            row = row.child(trailing_el);
        }

        let suggestion_row = (!suggestions.is_empty()).then(|| {
            let mut srow = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.));
            for (sidx, sug) in suggestions.iter().enumerate() {
                let sug_pick = sug.clone();
                let pick_cb = on_pick_suggestion.clone();
                let muted = style.muted();
                let text_col = style.text();
                srow = srow.child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-sug-{sidx}")))
                        .px(px(6.))
                        .py(px(1.5))
                        .rounded(RADIUS.chip)
                        .border_1()
                        .border_color(style.border())
                        .text_size(px(11.))
                        .text_color(muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(chip_hover).text_color(text_col))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            cx.stop_propagation();
                            pick_cb(pane, sug_pick.clone(), window, cx);
                        }))
                        .child(format!("+{sug}")),
                );
            }
            srow
        });

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(row)
            .when_some(suggestion_row, |col, srow| col.child(srow))
            .into_any_element()
    }

    pub(super) fn render_composer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.composer_open || !self.has_workspace {
            return None;
        }
        let palette = crate::theme::palette();
        let style = self.resolve_style(self.composer_color);
        let draft = self.composer_editor.read(cx).source();
        let is_empty = draft.trim().is_empty();
        let metrics = measure_card_length(&draft);
        let can_submit = !is_empty;
        let over_limit = metrics.exceeds_limit();

        let count_color: Hsla = if over_limit {
            rgb(palette.danger).into()
        } else {
            style.muted()
        };

        let mut color_row = div().flex().items_center().gap(px(7.));
        for color in CardColor::ALL {
            color_row = color_row.child(wall_tip(
                SharedString::from(format!("cards-composer-color-tip-{}", color.as_key())),
                color.label(),
                paper_color_dot(
                    SharedString::from(format!("cards-composer-color-{}", color.as_key())),
                    color,
                    color == self.composer_color,
                    style.is_dark,
                    palette.accent,
                )
                .on_click(cx.listener(move |pane, _, _, cx| {
                    pane.composer_color = color;
                    pane.sync_editors_style(cx);
                    cx.notify();
                })),
            ));
        }

        let topic_row = self.render_topic_editor_row(
            "composer-topics",
            &self.composer_topics,
            &self.composer_topic_input,
            &style,
            |pane, topic, _, cx| {
                pane.composer_topics
                    .retain(|t| !t.eq_ignore_ascii_case(&topic));
                cx.notify();
            },
            |pane, topic, window, cx| {
                push_topics_from_input(&mut pane.composer_topics, &topic);
                pane.composer_topic_input
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                cx.notify();
            },
            None,
            cx,
        );

        Some(
            div()
                .id("cards-quick-composer")
                .w_full()
                .mt(SPACING.inset)
                .px(px(18.))
                .py(px(16.))
                .rounded(px(10.))
                .bg(style.bg())
                .border_1()
                .border_color(palette.accent_alpha(0.45))
                .shadow(style.shadow(true))
                .flex()
                .flex_col()
                .gap(SPACING.stack)
                .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key.as_str() == "escape" {
                        pane.cancel_composer(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .min_h(px(72.))
                        .font_family(style.font_family.clone())
                        .text_size(px(style.body_size))
                        .line_height(relative(1.62))
                        .text_color(style.text())
                        .when(is_empty, |area| {
                            area.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .text_color(style.muted())
                                    .opacity(0.75)
                                    .child(copy::COMPOSER_PLACEHOLDER.get()),
                            )
                        })
                        .child(
                            BlockEditor::new(&self.composer_editor)
                                .min_h(px(72.))
                                .with_content_background_opacity(0.0),
                        ),
                )
                .child(topic_row)
                .child(
                    div()
                        .w_full()
                        .pt(SPACING.inline)
                        .border_t_1()
                        .border_color(style.border())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .child(color_row)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .when(over_limit, |row| {
                                            row.child(
                                                div()
                                                    .size(px(6.))
                                                    .rounded_full()
                                                    .bg(rgb(palette.danger)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(count_color)
                                                .child(format!(
                                                    "{}/{}",
                                                    metrics.effective_chars, CARD_CHAR_LIMIT
                                                )),
                                        ),
                                )
                                .child(wall_tip(
                                    "cards-composer-cancel-tip",
                                    copy::ACTION_CANCEL.get(),
                                    div()
                                        .id("cards-composer-cancel")
                                        .size(px(26.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(style.muted())
                                        .hover(|s| {
                                            s.bg(rgb(palette.hover)).text_color(rgb(palette.text))
                                        })
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            pane.cancel_composer(window, cx);
                                        }))
                                        .child(Icon::new(IconName::Close).size(px(14.))),
                                ))
                                .child(wall_tip(
                                    "cards-composer-save-tip",
                                    copy::ACTION_SAVE.get(),
                                    div()
                                        .id("cards-composer-save")
                                        .size(px(26.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(can_submit, |btn| {
                                            btn.cursor_pointer()
                                                .bg(rgb(palette.accent))
                                                .text_color(crate::theme::on_accent())
                                                .on_click(cx.listener(|pane, _, window, cx| {
                                                    pane.submit_composer(window, cx);
                                                }))
                                        })
                                        .when(!can_submit, |btn| {
                                            btn.bg(palette.paper_header())
                                                .text_color(style.muted())
                                                .opacity(0.55)
                                        })
                                        .child(Icon::new(IconName::Check).size(px(14.))),
                                )),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_editing_card(
        &self,
        card: &CardDocument,
        index: usize,
        style: &StickyCardStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = crate::theme::palette();
        let active_color = self.editing.as_ref().map_or(card.color, |s| s.color);
        let active_topics: Vec<String> = self
            .editing
            .as_ref()
            .map_or_else(|| card.topics.clone(), |s| s.topics.clone());
        let current_text = self.edit_editor.read(cx).source();
        let metrics = measure_card_length(&current_text);
        let over_limit = metrics.exceeds_limit();
        let count_color: Hsla = if over_limit {
            rgb(palette.danger).into()
        } else {
            style.muted()
        };
        let rel_path_convert = card.rel_path.clone();

        let mut color_row = div().flex().items_center().gap(px(6.));
        for color in CardColor::ALL {
            color_row = color_row.child(wall_tip(
                SharedString::from(format!("card-edit-{index}-color-tip-{}", color.as_key())),
                color.label(),
                paper_color_dot(
                    SharedString::from(format!("card-edit-{index}-color-{}", color.as_key())),
                    color,
                    color == active_color,
                    style.is_dark,
                    palette.accent,
                )
                .on_click(cx.listener(move |pane, _, _, cx| {
                    if let Some(session) = pane.editing.as_mut() {
                        session.color = color;
                    }
                    pane.sync_editors_style(cx);
                    cx.notify();
                })),
            ));
        }

        let topic_row = self.render_topic_editor_row(
            &format!("card-edit-topics-{index}"),
            &active_topics,
            &self.edit_topic_input,
            style,
            |pane, topic, _, cx| {
                if let Some(session) = pane.editing.as_mut() {
                    session.topics.retain(|t| !t.eq_ignore_ascii_case(&topic));
                }
                cx.notify();
            },
            |pane, topic, window, cx| {
                if let Some(session) = pane.editing.as_mut() {
                    push_topics_from_input(&mut session.topics, &topic);
                }
                pane.edit_topic_input
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                cx.notify();
            },
            None,
            cx,
        );

        div()
            .id(SharedString::from(format!("card-editing-{index}")))
            .w_full()
            .px(px(18.))
            .py(px(16.))
            .rounded(px(10.))
            .bg(style.bg())
            .border_1()
            .border_color(palette.accent_alpha(0.55))
            .shadow(style.shadow(true))
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key.as_str() == "escape" {
                    pane.cancel_editing(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .min_h(px(52.))
                    .font_family(style.font_family.clone())
                    .text_size(px(style.body_size))
                    .line_height(relative(1.62))
                    .text_color(style.text())
                    .child(
                        BlockEditor::new(&self.edit_editor)
                            .min_h(px(52.))
                            .with_content_background_opacity(0.0),
                    ),
            )
            .child(topic_row)
            .child(
                div()
                    .w_full()
                    .pt(SPACING.inline)
                    .border_t_1()
                    .border_color(style.border())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(color_row)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .when(over_limit, |row| {
                                        row.child(
                                            div()
                                                .size(px(6.))
                                                .rounded_full()
                                                .bg(rgb(palette.danger)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(count_color)
                                            .child(format!(
                                                "{}/{}",
                                                metrics.effective_chars, CARD_CHAR_LIMIT
                                            )),
                                    ),
                            )
                            .when(over_limit, |row| {
                                row.child(wall_tip(
                                    SharedString::from(format!("card-edit-convert-tip-{index}")),
                                    copy::ACTION_CONVERT_TO_MD.get(),
                                    div()
                                        .id(SharedString::from(format!(
                                            "card-edit-convert-{index}"
                                        )))
                                        .size(px(24.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(palette.accent))
                                        .hover(|s| s.bg(rgb(palette.hover)))
                                        .on_click(cx.listener(move |pane, _, window, cx| {
                                            pane.commit_editing(window, cx);
                                            cx.emit(CardWallEvent::ConvertToMarkdown {
                                                rel_path: rel_path_convert.clone(),
                                            });
                                        }))
                                        .child(Icon::new(IconName::FileText).size(px(13.))),
                                ))
                            })
                            .child(wall_tip(
                                SharedString::from(format!("card-edit-cancel-tip-{index}")),
                                copy::ACTION_CANCEL.get(),
                                div()
                                    .id(SharedString::from(format!("card-edit-cancel-{index}")))
                                    .size(px(24.))
                                    .rounded(RADIUS.control)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(style.muted())
                                    .hover(|s| {
                                        s.bg(rgb(palette.hover)).text_color(rgb(palette.text))
                                    })
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.cancel_editing(window, cx);
                                    }))
                                    .child(Icon::new(IconName::Close).size(px(13.))),
                            ))
                            .child(wall_tip(
                                SharedString::from(format!("card-edit-save-tip-{index}")),
                                copy::ACTION_SAVE.get(),
                                div()
                                    .id(SharedString::from(format!("card-edit-save-{index}")))
                                    .size(px(24.))
                                    .rounded(RADIUS.control)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .bg(rgb(palette.accent))
                                    .text_color(crate::theme::on_accent())
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.commit_editing(window, cx);
                                    }))
                                    .child(Icon::new(IconName::Check).size(px(13.))),
                            )),
                    ),
            )
            .into_any_element()
    }
}
