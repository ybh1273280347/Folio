//! Sort rules and Group-by configuration popovers.

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    database::{
        cell_editor::{column_icon, column_label},
        model::{ColumnKey, SortRule},
        pane::{DatabasePane, DbType, DropdownItem},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, SPACING, popover_card},
};

impl DatabasePane {
    pub(super) fn render_sort_overlay(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let subtle_border = palette.subtle_border();

                let sorts = self.document.active_view().sorts.clone();
                let all_cols = self.all_available_columns();

                let mut body = div().flex().flex_col().gap(SPACING.inline);

                for (idx, rule) in sorts.iter().enumerate() {
                    let ty = self.document.column_type(&rule.column);
                    let schema = match &rule.column {
                        ColumnKey::Property(k) => self.document.property_schema(k),
                        _ => None,
                    };
                    let col_name = column_label(&rule.column, schema);
                    let desc = rule.descending;
                    let col_trigger = format!("db-s-col-{idx}");

                    let candidates: Vec<ColumnKey> = all_cols
                        .iter()
                        .filter(|c| {
                            *c == &rule.column
                                || !sorts
                                    .iter()
                                    .enumerate()
                                    .any(|(k, r)| k != idx && &r.column == *c)
                        })
                        .cloned()
                        .collect();
                    let cur_col = rule.column.clone();

                    let dir_seg = |seg_id: usize, label: &'static str, active: bool, next_desc: bool| {
                        div()
                            .id(SharedString::from(format!("db-s-seg-{idx}-{seg_id}")))
                            .flex_1()
                            .h_full()
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(db_type.meta))
                            .when(active, |d| {
                                d.bg(palette.paper_surface())
                                    .border_1()
                                    .border_color(palette.paper_border())
                                    .font_medium()
                                    .text_color(text_color)
                            })
                            .when(!active, |d| {
                                d.text_color(muted).hover(move |s| s.text_color(text_color))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) =
                                    this.document.active_view_mut().sorts.get_mut(idx)
                                {
                                    s.descending = next_desc;
                                }
                                this.recompute_query();
                                this.emit_document_change(cx);
                                cx.notify();
                            }))
                            .child(label)
                    };

                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .id(SharedString::from(col_trigger.clone()))
                                    .relative()
                                    .flex_1()
                                    .min_w(px(120.))
                                    .h(px(28.))
                                    .px(SPACING.inset_compact)
                                    .rounded(RADIUS.chip)
                                    .bg(palette.paper_surface())
                                    .border_1()
                                    .border_color(subtle_border)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(SPACING.inline_tight)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .text_size(px(db_type.header))
                                    .text_color(text_color)
                                    .child(self.anchor_marker(col_trigger.clone()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let items = candidates
                                            .iter()
                                            .map(|ck| {
                                                let col_ty = this.document.column_type(ck);
                                                let sch = match ck {
                                                    ColumnKey::Property(k) => {
                                                        this.document.property_schema(k)
                                                    }
                                                    _ => None,
                                                };
                                                DropdownItem {
                                                    label: column_label(ck, sch),
                                                    icon: Some(column_icon(ck, col_ty)),
                                                    pill_color: None,
                                                    pill_prefix: None,
                                                    checked: ck == &cur_col,
                                                }
                                            })
                                            .collect();
                                        let cols_pick = candidates.clone();
                                        this.open_dropdown_from_anchor(
                                            &col_trigger,
                                            170.0,
                                            false,
                                            items,
                                            move |this, picked_ix, _, cx| {
                                                if let Some(new_col) = cols_pick.get(picked_ix).cloned()
                                                    && let Some(s) = this
                                                        .document
                                                        .active_view_mut()
                                                        .sorts
                                                        .get_mut(idx)
                                                {
                                                    s.column = new_col;
                                                }
                                                this.recompute_query();
                                                this.emit_document_change(cx);
                                            },
                                            cx,
                                        );
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(SPACING.inline_tight)
                                            .child(
                                                crate::ui::icon(column_icon(&rule.column, ty))
                                                    .size(px(12.))
                                                    .flex_shrink_0()
                                                    .text_color(muted),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .whitespace_nowrap()
                                                    .child(col_name),
                                            ),
                                    )
                                    .child(
                                        crate::ui::icon(IconName::ChevronDown)
                                            .size(px(11.5))
                                            .flex_shrink_0()
                                            .text_color(muted),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(114.))
                                    .h(px(28.))
                                    // 4px track padding keeps inner options concentric: 8 - 4 = 4.
                                    .p(SPACING.inline_tight)
                                    .rounded(RADIUS.control)
                                    .bg(palette.paper_header())
                                    .border_1()
                                    .border_color(subtle_border)
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(dir_seg(0, i18n_db::SORT_ASC.get(), !desc, false))
                                    .child(dir_seg(1, i18n_db::SORT_DESC.get(), desc, true)),
                            )
                            .child(
                                Button::new(SharedString::from(format!("db-s-rm-{idx}")))
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::Close).size(px(13.)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.dropdown = None;
                                        this.document.active_view_mut().sorts.remove(idx);
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    })),
                            ),
                    );
                }

                let remaining_cols: Vec<ColumnKey> = all_cols
                    .into_iter()
                    .filter(|c| !sorts.iter().any(|r| &r.column == c))
                    .collect();
                let can_add = !remaining_cols.is_empty();

                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .when(can_add, |row| {
                            row.child(
                                div()
                                    .id("db-sort-add")
                                    .relative()
                                    .h(px(26.))
                                    .px(SPACING.inset_compact)
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .cursor_pointer()
                                    .text_size(px(db_type.header))
                                    .text_color(muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                    .child(self.anchor_marker("db-sort-add"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let items = remaining_cols
                                            .iter()
                                            .map(|ck| {
                                                let col_ty = this.document.column_type(ck);
                                                let sch = match ck {
                                                    ColumnKey::Property(k) => {
                                                        this.document.property_schema(k)
                                                    }
                                                    _ => None,
                                                };
                                                DropdownItem {
                                                    label: column_label(ck, sch),
                                                    icon: Some(column_icon(ck, col_ty)),
                                                    pill_color: None,
                                                    pill_prefix: None,
                                                    checked: false,
                                                }
                                            })
                                            .collect();
                                        let cols_pick = remaining_cols.clone();
                                        this.open_dropdown_from_anchor(
                                            "db-sort-add",
                                            170.0,
                                            false,
                                            items,
                                            move |this, picked_ix, _, cx| {
                                                if let Some(col) = cols_pick.get(picked_ix).cloned() {
                                                    this.document.active_view_mut().sorts.push(
                                                        SortRule {
                                                            column: col,
                                                            descending: false,
                                                        },
                                                    );
                                                    this.recompute_query();
                                                    this.emit_document_change(cx);
                                                }
                                            },
                                            cx,
                                        );
                                    }))
                                    .child(i18n_db::BTN_ADD_SORT.get()),
                            )
                        })
                        .when(!sorts.is_empty(), |row| {
                            row.child(
                                crate::ui::control_sized("db-sort-clear", IconName::Trash, 24., 13.)
                                    .tooltip(|w, cx| {
                                        crate::ui::tooltip(i18n_db::BTN_CLEAR_SORTS.get(), w, cx)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dropdown = None;
                                        this.document.active_view_mut().sorts.clear();
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    })),
                            )
                        }),
                );

                let w = if sorts.is_empty() { 220.0 } else { 356.0 };
                let card = popover_card("db-sort-popover")
                    .w(px(w))
                    .p(SPACING.inset)
                    .child(body);
                Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    pub(super) fn render_group_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let group_scroll = window
            .use_keyed_state(("db-group-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let divider = palette.divider();

                let current_group = self.document.active_view().group_by.clone();
                let all_cols = self.all_available_columns();

                let mut inner_list = div()
                    .id("db-group-list")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .track_scroll(&group_scroll)
                    .pr(px(10.))
                    .flex()
                    .flex_col()
                    .gap(SPACING.none)
                    .child(
                        div()
                            .id("db-group-none")
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.document.active_view_mut().group_by = None;
                                this.document.active_view_mut().collapsed_groups.clear();
                                this.recompute_query();
                                this.emit_document_change(cx);
                                this.close_overlay(None, cx);
                            }))
                            .child(i18n_db::GROUP_NONE.get())
                            .when(current_group.is_none(), |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .text_color(accent),
                                )
                            }),
                    )
                    .child(div().h(px(1.)).my(SPACING.inline_tight).bg(divider));

                for (ix, col) in all_cols.into_iter().enumerate() {
                    let ty = self.document.column_type(&col);
                    let schema = match &col {
                        ColumnKey::Property(k) => self.document.property_schema(k),
                        _ => None,
                    };
                    let label = column_label(&col, schema);
                    let active = current_group.as_ref() == Some(&col);
                    let ck = col.clone();
                    inner_list = inner_list.child(
                        div()
                            .id(SharedString::from(format!("db-group-col-{ix}")))
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.document.active_view_mut().group_by = Some(ck.clone());
                                this.document.active_view_mut().collapsed_groups.clear();
                                this.recompute_query();
                                this.emit_document_change(cx);
                                this.close_overlay(None, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        crate::ui::icon(column_icon(&col, ty))
                                            .size(px(13.))
                                            .text_color(muted),
                                    )
                                    .child(label),
                            )
                            .when(active, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .text_color(accent),
                                )
                            }),
                    );
                }

                let mut card = popover_card("db-group-popover")
                    .w(px(236.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(crate::ui::scroll_with_bar(inner_list, &group_scroll, true));

                if current_group.is_some() {
                    card = card.child(div().h(px(1.)).bg(divider)).child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(SPACING.inline_tight)
                            .child(
                                crate::ui::control_sized(
                                    "db-group-collapse-all",
                                    IconName::ChevronUp,
                                    24.,
                                    13.,
                                )
                                .tooltip(|w, cx| {
                                    crate::ui::tooltip(i18n_db::BTN_COLLAPSE_ALL.get(), w, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let keys: Vec<String> = this
                                        .query_result
                                        .groups
                                        .iter()
                                        .map(|g| g.key.clone())
                                        .collect();
                                    this.document.active_view_mut().collapsed_groups = keys;
                                    this.emit_document_change(cx);
                                    cx.notify();
                                })),
                            )
                            .child(
                                crate::ui::control_sized(
                                    "db-group-expand-all",
                                    IconName::ChevronDown,
                                    24.,
                                    13.,
                                )
                                .tooltip(|w, cx| {
                                    crate::ui::tooltip(i18n_db::BTN_EXPAND_ALL.get(), w, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.document.active_view_mut().collapsed_groups.clear();
                                    this.emit_document_change(cx);
                                    cx.notify();
                                })),
                            ),
                    );
                }

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }
}