use super::*;

impl Drawer {
    pub(super) fn timeline(&self, cx: &mut Context<Workspace>) -> Div {
        let palette = crate::theme::palette();
        let is_dark = palette.is_dark();
        let text = rgb(palette.text);
        let muted = rgb(palette.muted);
        let accent = rgb(palette.accent);
        let divider = palette.subtle_divider();
        let selection_bg = if is_dark {
            rgb(palette.selection)
        } else {
            rgb(palette.hover)
        };
        let hover_bg = rgb(palette.hover).opacity(if is_dark { 0.55 } else { 0.6 });
        let visible = self.visible_indices();
        let selected_index = self.preview.as_ref().map(|p| p.selected);
        let searching = !self.search_query.is_empty();

        let header = div()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .px(SPACING.inset)
            .border_b_1()
            .border_color(divider)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text)
                    .child("版本历史"),
            )
            .when(!self.versions.is_empty(), |row| {
                row.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(muted)
                        .child(format!("{}", visible.len())),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("history-close")
                    .ghost()
                    .compact()
                    .size(px(24.))
                    .rounded(RADIUS.chip)
                    .icon(ui::icon(IconName::Close).size(px(13.)))
                    .accessibility_label("退出历史版本")
                    .on_click(cx.listener(|app, _, window, cx| app.close_history(window, cx))),
            );

        let search_bar = div()
            .px(SPACING.inset_compact)
            .pt(SPACING.inline)
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .child(ui::SearchField::new("history-search", &self.search_input).surface_bg())
            .when(searching, |col| {
                col.child(
                    div()
                        .px(px(4.))
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(if visible.is_empty() {
                            "未找到匹配的历史版本".to_owned()
                        } else {
                            format!("匹配 {} 个历史版本", visible.len())
                        }),
                )
            });

        let filter_bar = (self.has_agent_versions || self.has_checkpoints).then(|| {
            let pill_bg = rgb(palette.surface);
            let track_bg = if is_dark {
                rgb(palette.hover).opacity(0.6)
            } else {
                rgb(palette.border).opacity(0.45)
            };
            let mut modes: Vec<(TimelineFilter, &'static str, Option<Rgba>)> =
                vec![(TimelineFilter::All, "全部", None)];
            if self.has_checkpoints {
                modes.push((TimelineFilter::CheckpointsOnly, "标签", Some(accent)));
            }
            if self.has_agent_versions {
                modes.push((
                    TimelineFilter::AgentOnly,
                    "仅 AI",
                    Some(Author::Agent.dot_color(is_dark)),
                ));
            }
            div()
                .px(SPACING.inset_compact)
                .pt(SPACING.inline)
                .pb(SPACING.inline_tight)
                .flex_shrink_0()
                .child(
                    div()
                        .relative()
                        .p(px(2.))
                        .rounded(RADIUS.control)
                        .bg(track_bg)
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            self.filter_indicator
                                .layer(self.filter, pill_bg)
                                .radius(px(5.))
                                .animated(!cx.reduce_motion()),
                        )
                        .children(modes.into_iter().map(|(mode, label, dot)| {
                            let active = self.filter == mode;
                            div()
                                .id(("history-filter", mode as usize))
                                .relative()
                                .flex_1()
                                .h(px(24.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(5.))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .when(active, |el| {
                                    el.font_weight(FontWeight::MEDIUM)
                                        .text_color(text)
                                        .child(self.filter_indicator.marker())
                                })
                                .when(!active, |el| el.text_color(muted))
                                .when_some(dot, |el, color| {
                                    el.child(div().size(px(6.)).rounded_full().bg(color))
                                })
                                .child(label)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    let target_idx = {
                                        let drawer = app.documents.history.as_mut().unwrap();
                                        if drawer.filter == mode {
                                            return;
                                        }
                                        drawer.filter = mode;
                                        let vis = drawer.visible_indices();
                                        let cur = drawer.preview.as_ref().map(|p| p.selected);
                                        if cur.is_some_and(|c| vis.contains(&c)) {
                                            None
                                        } else {
                                            vis.first().copied()
                                        }
                                    };
                                    if let Some(idx) = target_idx {
                                        let compare = app
                                            .documents
                                            .history
                                            .as_ref()
                                            .and_then(|d| d.preview.as_ref())
                                            .map(|p| p.compare);
                                        if let Err(error) = app.select_version(idx, compare, cx) {
                                            app.report(error, cx);
                                        }
                                    } else {
                                        cx.notify();
                                    }
                                }))
                        })),
                )
        });

        let selected_visible = selected_index.filter(|idx| visible.contains(idx));

        let list = div()
            .id("history-versions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.list)
            .px(SPACING.inset_compact)
            .py(SPACING.inline)
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .when_some(selected_visible, |el, active_idx| {
                        el.child(
                            self.selection_indicator
                                .layer(active_idx, selection_bg)
                                .radius(RADIUS.control)
                                .animated(!cx.reduce_motion()),
                        )
                    })
                    .children(visible.into_iter().map(|index| {
                        let v = &self.versions[index];
                        let selected = selected_index == Some(index);
                        let dot_color = v.author.dot_color(is_dark);
                        let hit = searching
                            .then(|| self.search_hits.get(&v.hash))
                            .flatten();
                        let row_group = SharedString::from(format!("history-row-{index}"));
                        let pressed_bg = rgb(palette.pressed);
                        let danger_fg = rgb(palette.danger);
                        let danger_bg = palette.danger_surface();
                        let tooltip = if let Some(cp) = &v.checkpoint {
                            if cp.note.is_empty() {
                                format!("{} · 标签「{}」", v.time_with_seconds, cp.name)
                            } else {
                                format!(
                                    "{} · 标签「{}」\n{}",
                                    v.time_with_seconds, cp.name, cp.note
                                )
                            }
                        } else if v.is_baseline {
                            format!("{} · 初始版本", v.time_with_seconds)
                        } else {
                            format!("{} · {}", v.time_with_seconds, v.detail)
                        };
                        let badge_bg = if is_dark {
                            rgb(palette.surface).opacity(0.65)
                        } else {
                            rgb(palette.surface).opacity(0.85)
                        };

                        let row_actions: AnyElement = if let Some(cp) = &v.checkpoint {
                            let cp_id = cp.id;
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .id(("history-tag-edit", index))
                                        .size(px(22.))
                                        .rounded(RADIUS.chip)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(muted)
                                        .opacity(0.0)
                                        .group_hover(row_group.clone(), |s| s.opacity(1.0))
                                        .hover(move |s| s.bg(pressed_bg).text_color(text))
                                        .folio_tooltip("history-list", "编辑标签")
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |app, _, window, cx| {
                                            cx.stop_propagation();
                                            app.open_edit_tag_modal_for_version(index, window, cx);
                                        }))
                                        .child(ui::icon(IconName::PencilLine).size(px(12.))),
                                )
                                .child(
                                    div()
                                        .id(("history-tag-delete", index))
                                        .size(px(22.))
                                        .rounded(RADIUS.chip)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(muted)
                                        .opacity(0.0)
                                        .group_hover(row_group.clone(), |s| s.opacity(1.0))
                                        .hover(move |s| s.bg(danger_bg).text_color(danger_fg))
                                        .folio_tooltip("history-list", "删除标签")
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            cx.stop_propagation();
                                            app.delete_checkpoint(cp_id, cx);
                                        }))
                                        .child(ui::icon(IconName::Trash).size(px(12.))),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .id(("history-tag-add", index))
                                .size(px(22.))
                                .flex_shrink_0()
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(muted)
                                .opacity(0.0)
                                .group_hover(row_group.clone(), |s| s.opacity(1.0))
                                .hover(move |s| s.bg(pressed_bg).text_color(text))
                                .folio_tooltip("history-list", "打标签")
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    cx.stop_propagation();
                                    app.open_tag_modal_for_version(index, window, cx);
                                }))
                                .child(ui::icon(IconName::Tag).size(px(12.)))
                                .into_any_element()
                        };

                        div()
                            .id(("history-version", index))
                            .group(row_group)
                            .relative()
                            .w_full()
                            .rounded(RADIUS.control)
                            .px(px(10.))
                            .py(px(7.))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .cursor_pointer()
                            .when(selected, |row| row.child(self.selection_indicator.marker()))
                            .when(!selected, |row| row.hover(move |s| s.bg(hover_bg)))
                            .folio_tooltip("history-list", tooltip)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(12.5))
                                            .font_weight(if selected {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(text)
                                            .child(v.time_label.clone()),
                                    )
                                    .when(v.is_current, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(badge_bg)
                                                .text_size(px(10.5))
                                                .text_color(muted)
                                                .child("当前"),
                                        )
                                    })
                                    .when(v.is_baseline && !v.is_current, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(10.5))
                                                .text_color(muted)
                                                .child("初始"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(20.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .size(px(6.))
                                            .rounded_full()
                                            .flex_shrink_0()
                                            .bg(dot_color),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(muted)
                                            .child(v.author.label()),
                                    )
                                    .child(row_actions),
                            )
                            .when_some(v.checkpoint.as_ref(), |row, cp| {
                                row.child(
                                    div()
                                        .w_full()
                                        .pt(px(1.))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(
                                            ui::icon(IconName::Tag)
                                                .size(px(11.))
                                                .flex_shrink_0()
                                                .text_color(accent),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(text)
                                                .truncate()
                                                .child(cp.name.clone()),
                                        )
                                        .when(cp.pinned, |tag_row| {
                                            tag_row.child(
                                                ui::icon(IconName::Pin)
                                                    .size(px(10.5))
                                                    .flex_shrink_0()
                                                    .text_color(muted),
                                            )
                                        })
                                        .when(!cp.note.is_empty(), |tag_row| {
                                            tag_row
                                                .child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(muted)
                                                        .child("·"),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(px(11.))
                                                        .text_color(muted)
                                                        .child(cp.note.clone()),
                                                )
                                        }),
                                )
                            })
                            .when_some(hit, |row, info| {
                                let suffix = if info.match_count > 1 {
                                    format!(" (+{})", info.match_count - 1)
                                } else {
                                    String::new()
                                };
                                row.child(
                                    div()
                                        .w_full()
                                        .pt(px(2.))
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(accent)
                                        .child(format!(
                                            "L{}: {}{}",
                                            info.line_number, info.excerpt, suffix
                                        )),
                                )
                            })
                            .on_click(cx.listener(move |app, _, window, cx| {
                                let (focus, compare) = {
                                    let drawer = app.documents.history.as_ref().unwrap();
                                    (
                                        drawer.focus.clone(),
                                        drawer.preview.as_ref().map(|p| p.compare),
                                    )
                                };
                                window.focus(&focus, cx);
                                if let Err(error) = app.select_version(index, compare, cx) {
                                    app.report(error, cx);
                                }
                            }))
                    })),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(divider)
            .bg(rgb(palette.background))
            .child(header)
            .child(search_bar)
            .children(filter_bar)
            .child(list)
    }
}
