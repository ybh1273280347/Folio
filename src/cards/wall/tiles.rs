use super::*;

impl CardWallPane {
    pub(super) fn render_card_tile(
        &self,
        card: &CardDocument,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = crate::theme::palette();
        let is_editing = self
            .editing
            .as_ref()
            .is_some_and(|session| session.rel_path == card.rel_path);
        let active_color = if is_editing {
            self.editing.as_ref().map_or(card.color, |s| s.color)
        } else {
            card.color
        };
        let style = self.resolve_style(active_color);

        if is_editing {
            return self.render_editing_card(card, index, &style, cx);
        }

        let is_quick_topicking =
            self.quick_topic_target.as_deref() == Some(card.rel_path.as_str());
        let group_name: SharedString = format!("card-tile-{index}").into();
        let rel_path_edit = card.clone();
        let rel_path_topics = card.rel_path.clone();
        let rel_path_open = card.rel_path.clone();
        let rel_path_convert = card.rel_path.clone();
        let rel_path_delete = card.rel_path.clone();
        let rel_path_link = card.rel_path.clone();

        let extensions = card_math_extensions(&self.math, cx);
        let entity = cx.entity().downgrade();
        let body_el = render_sticky_body(
            SharedString::from(format!("card-body-{index}")),
            &card.body,
            &style,
            extensions,
            move |url, _window, cx| {
                if url.starts_with("http://") || url.starts_with("https://") {
                    cx.open_url(url);
                } else if let Some(view) = entity.upgrade() {
                    let source_rel_path = rel_path_link.clone();
                    let url = url.to_owned();
                    view.update(cx, |_, cx| {
                        cx.emit(CardWallEvent::OpenLink {
                            source_rel_path,
                            url,
                        });
                    });
                }
            },
            cx,
        );

        let action_icon = |id: String, icon: IconName, danger: bool, tip: &'static str| {
            let hover_fg: Hsla = if danger {
                rgb(palette.danger).into()
            } else {
                style.text()
            };
            let hover_bg: Hsla = if style.is_dark {
                gpui_kit::rgba(0xffffff14).into()
            } else {
                gpui_kit::rgba(0x0000000d).into()
            };
            div()
                .id(SharedString::from(id))
                .size(px(24.))
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(style.muted())
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .child(Icon::new(icon).size(px(13.)))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                })
        };

        let mut color_dots = div().flex().items_center().gap(px(5.)).mr(px(4.));
        for color in CardColor::ALL {
            let rel_for_color = card.rel_path.clone();
            color_dots = color_dots.child(wall_tip(
                SharedString::from(format!("card-{index}-color-tip-{}", color.as_key())),
                color.label(),
                paper_color_dot(
                    SharedString::from(format!("card-{index}-color-{}", color.as_key())),
                    color,
                    color == card.color,
                    style.is_dark,
                    palette.accent,
                )
                .size(px(11.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(CardWallEvent::ChangeColor {
                        rel_path: rel_for_color.clone(),
                        color,
                    });
                })),
            ));
        }

        let card_for_edit_btn = card.clone();
        let hover_actions = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .opacity(if is_quick_topicking { 1. } else { 0. })
            .group_hover(group_name.clone(), |s| s.opacity(1.))
            .child(color_dots)
            .child(
                action_icon(
                    format!("card-topics-{index}"),
                    IconName::Hash,
                    false,
                    copy::ACTION_EDIT_TOPICS.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |pane, _, window, cx| {
                    cx.stop_propagation();
                    pane.open_quick_topic_edit(rel_path_topics.clone(), window, cx);
                })),
            )
            .child(
                action_icon(
                    format!("card-edit-{index}"),
                    IconName::PencilLine,
                    false,
                    copy::ACTION_EDIT.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |pane, _, window, cx| {
                    cx.stop_propagation();
                    pane.start_editing(&card_for_edit_btn, window, cx);
                })),
            )
            .child(
                action_icon(
                    format!("card-open-{index}"),
                    IconName::ExternalLink,
                    false,
                    copy::ACTION_OPEN_SOURCE.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(CardWallEvent::OpenSource {
                        rel_path: rel_path_open.clone(),
                    });
                })),
            )
            .child(
                action_icon(
                    format!("card-convert-{index}"),
                    IconName::FileText,
                    false,
                    copy::ACTION_CONVERT_TO_MD.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(CardWallEvent::ConvertToMarkdown {
                        rel_path: rel_path_convert.clone(),
                    });
                })),
            )
            .child(
                action_icon(
                    format!("card-delete-{index}"),
                    IconName::Trash,
                    true,
                    copy::ACTION_DELETE.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(CardWallEvent::DeleteCard {
                        rel_path: rel_path_delete.clone(),
                    });
                })),
            );

        // Quick inline topic editor drawer inside the card footer when active
        let quick_topic_section = is_quick_topicking.then(|| {
            let rel_rm = card.rel_path.clone();
            let rel_pick = card.rel_path.clone();
            let done_btn = wall_tip(
                SharedString::from(format!("card-qtopic-done-tip-{index}")),
                copy::ACTION_DONE.get(),
                div()
                    .id(SharedString::from(format!("card-qtopic-done-{index}")))
                    .size(px(20.))
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(rgb(palette.accent))
                    .hover(|s| s.bg(rgb(palette.hover)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|pane, _, window, cx| {
                        cx.stop_propagation();
                        pane.commit_quick_topic_input(window, cx);
                        pane.quick_topic_target = None;
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::Check).size(px(12.))),
            )
            .into_any_element();

            div()
                .w_full()
                .pt(SPACING.inline)
                .border_t_1()
                .border_color(style.border())
                .on_key_down(cx.listener(|pane, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key.as_str() == "escape" {
                        pane.quick_topic_target = None;
                        cx.notify();
                        cx.stop_propagation();
                    }
                }))
                .child(self.render_topic_editor_row(
                    &format!("card-qtopic-{index}"),
                    &card.topics,
                    &self.quick_topic_input,
                    &style,
                    move |pane, topic, _, cx| pane.quick_remove_topic(&rel_rm, &topic, cx),
                    move |pane, topic, window, cx| {
                        pane.quick_add_existing_topic(&rel_pick, &topic, window, cx)
                    },
                    Some(done_btn),
                    cx,
                ))
        });

        let time_label = format_card_time(card.sort_timestamp);
        let mut meta_left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(7.))
            .gap_y(px(2.))
            .text_size(px(12.))
            .text_color(style.muted());

        if !is_quick_topicking {
            for (topic_idx, topic) in card.topics.iter().enumerate() {
                let topic_filter = topic.clone();
                let text_hover = style.text();
                meta_left = meta_left.child(
                    div()
                        .id(SharedString::from(format!("card-{index}-topic-{topic_idx}")))
                        .cursor_pointer()
                        .hover(move |s| s.text_color(text_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            cx.stop_propagation();
                            pane.selected_topic = Some(topic_filter.clone());
                            pane.filter_open = true;
                            cx.notify();
                        }))
                        .child(format!("#{topic}")),
                );
            }
        }
        if !time_label.is_empty() {
            if !is_quick_topicking && !card.topics.is_empty() {
                meta_left = meta_left.child("·");
            }
            meta_left = meta_left.child(time_label);
        }
        if card.dirty {
            meta_left = meta_left.child(
                div()
                    .size(px(5.))
                    .rounded_full()
                    .bg(rgb(palette.accent)),
            );
        }

        let over_limit = card.metrics.exceeds_limit();
        let over_badge = over_limit.then(|| {
            wall_tip(
                SharedString::from(format!("card-over-tip-{index}")),
                copy::OVER_LIMIT_TOOLTIP.get(),
                div()
                    .id(SharedString::from(format!("card-over-{index}")))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(11.))
                    .text_color(rgb(palette.danger))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(palette.danger)))
                    .child(format!("{}/{}", card.metrics.effective_chars, CARD_CHAR_LIMIT)),
            )
        });

        let elevated_shadow = style.shadow(true);
        div()
            .id(SharedString::from(format!("card-wall-item-{index}")))
            .group(group_name)
            .w_full()
            .px(px(18.))
            .py(px(16.))
            .rounded(px(10.))
            .bg(style.bg())
            .border_1()
            .border_color(if is_quick_topicking {
                palette.accent_alpha(0.45).into()
            } else {
                style.border()
            })
            .shadow(style.shadow(false))
            .hover(move |s| s.shadow(elevated_shadow))
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .on_click(cx.listener(move |pane, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    pane.start_editing(&rel_path_edit, window, cx);
                }
            }))
            .child(body_el)
            .when_some(quick_topic_section, |card_el, el| card_el.child(el))
            .child(
                div()
                    .w_full()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(meta_left)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .when_some(over_badge, |r, badge| r.child(badge))
                            .child(hover_actions),
                    ),
            )
            .into_any_element()
    }
}
