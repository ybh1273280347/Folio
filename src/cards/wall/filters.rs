use super::*;

impl CardWallPane {
    pub(super) fn render_header(&self, shown: usize, total: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let filtered = self.has_active_filters(cx);
        let filter_active = self.selected_topic.is_some() || self.selected_color.is_some();
        let sort_icon = match self.sort_order {
            CardSortOrder::NewestFirst => IconName::ArrowDown,
            CardSortOrder::OldestFirst => IconName::ArrowUp,
        };
        let sort_tip = match self.sort_order {
            CardSortOrder::NewestFirst => copy::SORT_NEWEST_TOOLTIP.get(),
            CardSortOrder::OldestFirst => copy::SORT_OLDEST_TOOLTIP.get(),
        };

        let icon_btn = |id: &'static str, icon: IconName, active: bool, tip: &'static str| {
            let fg: Hsla = if active {
                rgb(palette.accent).into()
            } else {
                rgb(palette.muted).into()
            };
            let bg: Hsla = if active {
                palette.accent_alpha(0.12).into()
            } else {
                gpui_kit::rgba(0x00000000).into()
            };
            let hover_bg: Hsla = rgb(palette.hover).into();
            let hover_fg: Hsla = rgb(palette.text).into();
            div()
                .id(id)
                .size(px(28.))
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(bg)
                .text_color(fg)
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .child(Icon::new(icon).size(px(15.)))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                })
        };

        div()
            .w_full()
            .pb(SPACING.inset)
            .border_b_1()
            .border_color(palette.subtle_divider())
            .flex()
            .items_start()
            .justify_between()
            .gap(SPACING.inset)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                Icon::new(IconName::StickyNotes)
                                    .size(px(18.))
                                    .text_color(rgb(palette.text)),
                            )
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_semibold()
                                    .text_color(rgb(palette.text))
                                    .child(copy::WALL_TITLE.get()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(palette.muted))
                            .child(copy::card_count_label(shown, total, filtered)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .child(
                        icon_btn(
                            "cards-toggle-search",
                            IconName::Search,
                            self.search_open,
                            copy::SEARCH_TOOLTIP.get(),
                        )
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.search_open = !pane.search_open;
                            if pane.search_open {
                                let input = pane.search_input.clone();
                                window.defer(cx, move |window, cx| {
                                    input.update(cx, |s, cx| s.focus(window, cx));
                                });
                            } else {
                                pane.search_input.update(cx, |s, cx| {
                                    s.set_value(String::new(), window, cx);
                                });
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                icon_btn(
                                    "cards-toggle-filter",
                                    IconName::SlidersHorizontal,
                                    self.filter_open || filter_active,
                                    copy::FILTER_TOOLTIP.get(),
                                )
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.filter_open = !pane.filter_open;
                                    cx.notify();
                                })),
                            )
                            .when(filter_active, |wrap| {
                                wrap.child(
                                    div()
                                        .absolute()
                                        .top(px(3.))
                                        .right(px(3.))
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(rgb(palette.accent)),
                                )
                            }),
                    )
                    .child(
                        icon_btn("cards-toggle-sort", sort_icon, false, sort_tip).on_click(
                            cx.listener(|pane, _, _, cx| {
                                pane.sort_order = pane.sort_order.toggle();
                                cx.notify();
                            }),
                        ),
                    )
                    .when(self.has_workspace, |bar| {
                        bar.child(
                            icon_btn(
                                "cards-new-btn",
                                IconName::Plus,
                                self.composer_open,
                                copy::NEW_CARD_TOOLTIP.get(),
                            )
                            .on_click(cx.listener(|pane, _, window, cx| {
                                if pane.composer_open {
                                    pane.cancel_composer(window, cx);
                                } else {
                                    pane.open_composer(window, cx);
                                }
                            })),
                        )
                    })
                    .child(
                        icon_btn(
                            "cards-close-wall",
                            IconName::Close,
                            false,
                            copy::CLOSE_WALL_TOOLTIP.get(),
                        )
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(CardWallEvent::Close);
                        })),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_search_and_filters(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let has_filters = self.has_active_filters(cx);
        if !self.search_open && !self.filter_open && !has_filters {
            return None;
        }
        let palette = crate::theme::palette();
        let is_dark = palette.is_dark();
        let topics = self.all_topics();

        Some(
            div()
                .w_full()
                .pt(SPACING.stack)
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .when(
                    self.search_open || !self.search_input.read(cx).value().is_empty(),
                    |col| {
                        col.child(
                            div().max_w(px(360.)).child(
                                SearchField::new("cards-wall-search", &self.search_input)
                                    .surface_bg(),
                            ),
                        )
                    },
                )
                .when(
                    self.filter_open || self.selected_topic.is_some() || self.selected_color.is_some(),
                    |col| {
                        let mut bar = div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(SPACING.inline);

                        let mut color_group = div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .pr(SPACING.inline)
                            .border_r_1()
                            .border_color(palette.subtle_divider());
                        for color in CardColor::ALL {
                            let active = self.selected_color == Some(color);
                            color_group = color_group.child(wall_tip(
                                SharedString::from(format!(
                                    "cards-filter-color-tip-{}",
                                    color.as_key()
                                )),
                                color.label(),
                                paper_color_dot(
                                    SharedString::from(format!(
                                        "cards-filter-color-{}",
                                        color.as_key()
                                    )),
                                    color,
                                    active,
                                    is_dark,
                                    palette.accent,
                                )
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    pane.selected_color = if pane.selected_color == Some(color) {
                                        None
                                    } else {
                                        Some(color)
                                    };
                                    cx.notify();
                                })),
                            ));
                        }
                        bar = bar.child(color_group);

                        for (topic, count) in topics.iter().take(18) {
                            let active = self
                                .selected_topic
                                .as_deref()
                                .is_some_and(|t| t.eq_ignore_ascii_case(topic));
                            let topic_clone = topic.clone();
                            let bg: Hsla = if active {
                                palette.accent_alpha(0.16).into()
                            } else {
                                palette.paper_header().into()
                            };
                            let fg: Hsla = if active {
                                rgb(palette.accent).into()
                            } else {
                                rgb(palette.muted).into()
                            };
                            let hover_bg: Hsla = rgb(palette.hover).into();
                            bar = bar.child(
                                div()
                                    .id(SharedString::from(format!("cards-filter-topic-{topic}")))
                                    .px(px(9.))
                                    .py(px(3.))
                                    .rounded(RADIUS.chip)
                                    .bg(bg)
                                    .text_size(px(12.))
                                    .text_color(fg)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        let same = pane
                                            .selected_topic
                                            .as_deref()
                                            .is_some_and(|t| t.eq_ignore_ascii_case(&topic_clone));
                                        pane.selected_topic =
                                            if same { None } else { Some(topic_clone.clone()) };
                                        cx.notify();
                                    }))
                                    .child(format!("#{topic} · {count}")),
                            );
                        }

                        if has_filters {
                            let hover_fg: Hsla = rgb(palette.text).into();
                            bar = bar.child(
                                div()
                                    .id("cards-clear-filters")
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(RADIUS.control)
                                    .text_size(px(12.))
                                    .text_color(rgb(palette.muted))
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(hover_fg))
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.selected_topic = None;
                                        pane.selected_color = None;
                                        pane.search_input.update(cx, |s, cx| {
                                            s.set_value(String::new(), window, cx);
                                        });
                                        cx.notify();
                                    }))
                                    .child(copy::CLEAR_FILTERS.get()),
                            );
                        }

                        col.child(bar)
                    },
                )
                .into_any_element(),
        )
    }
}
