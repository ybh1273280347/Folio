//! Sort rules and Group-by configuration popovers.

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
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
    ui::{FolioTooltipExt, RADIUS, SPACING, popover_card},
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

                let sorts = self.current_view().sorts.clone();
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
                                if let Some(s) = this.current_view_mut().sorts.get_mut(idx) {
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
                                                        .current_view_mut()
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
                            .child({
                                let danger = gpui_kit::rgb(palette.danger);
                                div()
                                    .id(SharedString::from(format!("db-s-rm-{idx}")))
                                    .size(px(24.))
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(muted)
                                    .hover(move |s| {
                                        s.bg(palette.danger_surface()).text_color(danger)
                                    })
                                    .folio_tooltip(
                                        "db-popover",
                                        i18n_db::SORT_DELETE_TOOLTIP.get(),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.dropdown = None;
                                        this.current_view_mut().sorts.remove(idx);
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    }))
                                    .child(crate::ui::icon(IconName::Trash).size(px(12.5)))
                            }),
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
                                                    this.current_view_mut().sorts.push(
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
                                    .folio_tooltip("db-popover", i18n_db::BTN_CLEAR_SORTS.get())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dropdown = None;
                                        this.current_view_mut().sorts.clear();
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
        if self.current_view().is_board() {
            return self.render_board_group_overlay(window, cx);
        }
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

                let current_group = self.current_view().group_by().cloned();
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
                                if let Some(table) = this.current_view_mut().table_config_mut() {
                                    table.group_by = None;
                                    table.collapsed_groups.clear();
                                }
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
                                if let Some(table) = this.current_view_mut().table_config_mut() {
                                    table.group_by = Some(ck.clone());
                                    table.collapsed_groups.clear();
                                }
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
                                .folio_tooltip("db-popover", i18n_db::BTN_COLLAPSE_ALL.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let keys: Vec<String> = this
                                        .table()
                                        .projection
                                        .groups
                                        .iter()
                                        .map(|g| g.key().to_owned())
                                        .collect();
                                    if let Some(table) = this.current_view_mut().table_config_mut()
                                    {
                                        table.collapsed_groups = keys;
                                    }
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
                                .folio_tooltip("db-popover", i18n_db::BTN_EXPAND_ALL.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(table) = this.current_view_mut().table_config_mut()
                                    {
                                        table.collapsed_groups.clear();
                                    }
                                    this.emit_document_change(cx);
                                    cx.notify();
                                })),
                            ),
                    );
                }

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    fn render_board_group_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let group_scroll = window
            .use_keyed_state(("db-board-group-scroll", cx.entity_id()), cx, |_, _| {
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

        let current_group = self.current_view().group_by().cloned();
        let select_props: Vec<ColumnKey> = self
            .document
            .properties
            .iter()
            .filter(|s| s.ty == folio_properties::PropertyType::Select)
            .map(|s| ColumnKey::Property(s.key.clone()))
            .collect();
        let hidden_lanes = self
            .board_opt()
            .map(|b| b.projection.hidden_lanes.clone())
            .unwrap_or_default();

        let mut inner_list = div()
            .id("db-board-group-list")
            .max_h(px(220.))
            .overflow_y_scroll()
            .track_scroll(&group_scroll)
            .pr(px(10.))
            .flex()
            .flex_col()
            .gap(SPACING.none);

        if select_props.is_empty() {
            inner_list = inner_list.child(
                div()
                    .px(SPACING.inset_compact)
                    .py(SPACING.stack_tight)
                    .text_size(px(db_type.meta))
                    .text_color(muted)
                    .child(i18n_db::BOARD_NO_SELECT_PROPS.get()),
            );
        } else {
            for (ix, col) in select_props.iter().enumerate() {
                let schema = match col {
                    ColumnKey::Property(k) => self.document.property_schema(k),
                    _ => None,
                };
                let label = column_label(col, schema);
                let active = current_group.as_ref() == Some(col);
                let ck = col.clone();
                inner_list = inner_list.child(
                    div()
                        .id(SharedString::from(format!("db-bgroup-col-{ix}")))
                        .h(px(28.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .text_size(px(db_type.header))
                        .text_color(if active { accent } else { text_color })
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_board_group_by(ck.clone(), cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    crate::ui::icon(IconName::CircleDot)
                                        .size(px(13.))
                                        .text_color(if active { accent } else { muted }),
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
        }

        let mut card = popover_card("db-board-group-popover")
            .w(px(248.))
            .p(SPACING.inset_compact)
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .child(
                div()
                    .px(SPACING.inset_compact)
                    .pt(SPACING.inline_tight)
                    .text_size(px(db_type.meta))
                    .font_medium()
                    .text_color(muted)
                    .child(i18n_db::BOARD_GROUP_SELECT_ONLY.get()),
            )
            .child(crate::ui::scroll_with_bar(inner_list, &group_scroll, true));

        if !hidden_lanes.is_empty() {
            let mut hidden_section = div()
                .flex()
                .flex_col()
                .gap(SPACING.none)
                .child(
                    div()
                        .px(SPACING.inset_compact)
                        .py(SPACING.inline_tight)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(db_type.meta))
                                .text_color(muted)
                                .child(i18n_db::BOARD_HIDDEN_LANES_TITLE.get()),
                        )
                        .child(
                            div()
                                .id("db-bgroup-restore-all")
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .text_color(accent)
                                .hover(|s| s.opacity(0.8))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.restore_all_board_lanes(cx);
                                }))
                                .child(i18n_db::BOARD_RESTORE_ALL_LANES.get()),
                        ),
                );
            for (ix, lane) in hidden_lanes.iter().enumerate() {
                let restore_key = lane.key().to_owned();
                let lane_label = if lane.is_unset() {
                    i18n_db::GROUP_UNSET.get().to_owned()
                } else {
                    lane.label.clone()
                };
                hidden_section = hidden_section.child(
                    div()
                        .id(SharedString::from(format!("db-bgroup-unhide-{ix}")))
                        .h(px(26.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .text_size(px(db_type.header))
                        .text_color(text_color)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.restore_board_lane(&restore_key, cx);
                        }))
                        .child(lane_label)
                        .child(
                            crate::ui::icon(IconName::Eye)
                                .size(px(12.5))
                                .text_color(muted),
                        ),
                );
            }
            card = card.child(div().h(px(1.)).bg(divider)).child(hidden_section);
        }

        card = card.child(div().h(px(1.)).bg(divider)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .id("db-bgroup-new-select")
                        .h(px(26.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .cursor_pointer()
                        .text_size(px(db_type.meta))
                        .font_medium()
                        .text_color(accent)
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.prop_name_input.update(cx, |input, cx| {
                                input.set_value(String::new(), window, cx);
                                input.focus(window, cx);
                            });
                            this.open_anchored_overlay(
                                "db-btn-group",
                                true,
                                false,
                                crate::database::pane::ActiveOverlay::AddProperty {
                                    selected_type: folio_properties::PropertyType::Select,
                                    insert_at: None,
                                },
                                cx,
                            );
                        }))
                        .child(
                            crate::ui::icon(IconName::Plus)
                                .size(px(12.))
                                .text_color(accent),
                        )
                        .child(i18n_db::BOARD_CREATE_SELECT_PROP.get()),
                )
                .when(current_group.is_some(), |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .child(
                                crate::ui::control_sized(
                                    "db-bgroup-collapse-all",
                                    IconName::ChevronUp,
                                    24.,
                                    13.,
                                )
                                .folio_tooltip("db-popover", i18n_db::BTN_COLLAPSE_ALL.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let keys: Vec<String> = this
                                        .board_opt()
                                        .map(|b| {
                                            b.projection
                                                .lanes
                                                .iter()
                                                .map(|l| l.key().to_owned())
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    if let Some(cfg) = this.current_view_mut().board_config_mut() {
                                        cfg.collapsed_lanes = keys;
                                    }
                                    this.recompute_query();
                                    this.emit_document_change(cx);
                                    cx.notify();
                                })),
                            )
                            .child(
                                crate::ui::control_sized(
                                    "db-bgroup-expand-all",
                                    IconName::ChevronDown,
                                    24.,
                                    13.,
                                )
                                .folio_tooltip("db-popover", i18n_db::BTN_EXPAND_ALL.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(cfg) = this.current_view_mut().board_config_mut() {
                                        cfg.collapsed_lanes.clear();
                                    }
                                    this.recompute_query();
                                    this.emit_document_change(cx);
                                    cx.notify();
                                })),
                            ),
                    )
                }),
        );

        Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }
}