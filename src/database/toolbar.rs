//! Anchored configuration popovers for Filter, Sort, Group, Fields, RowHeight, and Add Property.

use std::collections::BTreeSet;

use gpui::MouseButton;
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::Input,
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    cell_editor::{column_icon, column_label, property_type_icon, render_colored_pill},
    model::{
        BuiltInColumn, ColumnConfig, ColumnKey, FilterCondition, FilterLogic, FilterOp,
        FilterValue, PropertySchema, PropertyType, SortRule, file_kind_key,
    },
    pane::{ActiveOverlay, DatabasePane, DbType, DropdownItem},
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, popover_card, SPACING},
};

impl DatabasePane {
    pub(crate) fn all_available_columns(&self) -> Vec<ColumnKey> {
        let mut keys = Vec::new();
        for col in BuiltInColumn::ALL {
            keys.push(ColumnKey::BuiltIn(*col));
        }
        for schema in &self.document.properties {
            let ck = ColumnKey::Property(schema.key.clone());
            if !keys.contains(&ck) {
                keys.push(ck);
            }
        }
        keys
    }

    pub(crate) fn render_toolbar_overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let filter_pick_scroll = window
            .use_keyed_state(("db-filter-pick-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let group_scroll = window
            .use_keyed_state(("db-group-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let cols_scroll = window
            .use_keyed_state(("db-cols-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let palette = active_palette();
        let dark = palette.is_dark();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let divider = palette.divider();
        let subtle_border = palette.subtle_border();

        match self.overlay.clone() {
            ActiveOverlay::Filter => {
                let filters = self.document.active_view().filters.clone();
                let all_cols = self.all_available_columns();

                let mut body = div().flex().flex_col().gap(SPACING.inline);

                if filters.conditions.len() >= 2 {
                    let is_and = filters.logic == FilterLogic::And;
                    let (before, after) = i18n_db::filter_logic_sentence();
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .text_size(px(db_type.header))
                            .text_color(muted)
                            .child(before)
                            .child(
                                div()
                                    .id("db-filter-logic")
                                    .relative()
                                    .h(px(26.))
                                    .px(SPACING.inset_compact)
                                    .rounded(RADIUS.chip)
                                    .bg(palette.paper_surface())
                                    .border_1()
                                    .border_color(subtle_border)
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .cursor_pointer()
                                    .text_size(px(db_type.header))
                                    .text_color(text_color)
                                    .hover(move |s| s.bg(hover_bg))
                                    .child(self.anchor_marker("db-filter-logic"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let cur_and = this.document.active_view().filters.logic
                                            == FilterLogic::And;
                                        let items = vec![
                                            DropdownItem {
                                                label: i18n_db::LOGIC_ALL.get().to_owned(),
                                                icon: None,
                                                pill_color: None,
                                                pill_prefix: None,
                                                checked: cur_and,
                                            },
                                            DropdownItem {
                                                label: i18n_db::LOGIC_ANY.get().to_owned(),
                                                icon: None,
                                                pill_color: None,
                                                pill_prefix: None,
                                                checked: !cur_and,
                                            },
                                        ];
                                        this.open_dropdown_from_anchor(
                                            "db-filter-logic",
                                            96.0,
                                            false,
                                            items,
                                            |this, ix, _, cx| {
                                                this.document.active_view_mut().filters.logic =
                                                    if ix == 0 {
                                                        FilterLogic::And
                                                    } else {
                                                        FilterLogic::Or
                                                    };
                                                this.recompute_query();
                                                this.emit_document_change(cx);
                                            },
                                            cx,
                                        );
                                    }))
                                    .child(if is_and {
                                        i18n_db::LOGIC_ALL.get()
                                    } else {
                                        i18n_db::LOGIC_ANY.get()
                                    })
                                    .child(
                                        crate::ui::icon(IconName::ChevronDown)
                                            .size(px(11.5))
                                            .text_color(muted),
                                    ),
                            )
                            .child(after),
                    );
                }

                for (idx, cond) in filters.conditions.iter().enumerate() {
                    let ty = self.document.column_type(&cond.column);
                    let schema = match &cond.column {
                        ColumnKey::Property(k) => self.document.property_schema(k),
                        _ => None,
                    };
                    let col_name = column_label(&cond.column, schema);
                    let col_trigger = format!("db-f-col-{idx}");
                    let op_trigger = format!("db-f-op-{idx}");
                    let cols_for_drop = all_cols.clone();
                    let cur_col_for_drop = cond.column.clone();

                    let value_control: Option<AnyElement> = if !cond.op.needs_value() {
                        None
                    } else if ty == PropertyType::Bool {
                        let is_true = cond.value.as_bool().unwrap_or(true);
                        let bool_trigger = format!("db-f-bool-{idx}");
                        Some(
                            div()
                                .id(SharedString::from(bool_trigger.clone()))
                                .relative()
                                .flex_1()
                                .min_w(px(96.))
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
                                .child(self.anchor_marker(bool_trigger.clone()))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let cur = this
                                        .document
                                        .active_view()
                                        .filters
                                        .conditions
                                        .get(idx)
                                        .and_then(|c| c.value.as_bool())
                                        .unwrap_or(true);
                                    let items = vec![
                                        DropdownItem {
                                            label: i18n_db::BOOL_TRUE.get().to_owned(),
                                            icon: None,
                                            pill_color: None,
                                            pill_prefix: None,
                                            checked: cur,
                                        },
                                        DropdownItem {
                                            label: i18n_db::BOOL_FALSE.get().to_owned(),
                                            icon: None,
                                            pill_color: None,
                                            pill_prefix: None,
                                            checked: !cur,
                                        },
                                    ];
                                    this.open_dropdown_from_anchor(
                                        &bool_trigger,
                                        120.0,
                                        false,
                                        items,
                                        move |this, picked, _, cx| {
                                            if let Some(c) = this
                                                .document
                                                .active_view_mut()
                                                .filters
                                                .conditions
                                                .get_mut(idx)
                                            {
                                                c.op = FilterOp::Is;
                                                c.value = FilterValue::Bool(picked == 0);
                                            }
                                            this.recompute_query();
                                            this.emit_document_change(cx);
                                        },
                                        cx,
                                    );
                                }))
                                .child(if is_true {
                                    i18n_db::BOOL_TRUE.get()
                                } else {
                                    i18n_db::BOOL_FALSE.get()
                                })
                                .child(
                                    crate::ui::icon(IconName::ChevronDown)
                                        .size(px(11.5))
                                        .text_color(muted),
                                )
                                .into_any_element(),
                        )
                    } else if matches!(
                        ty,
                        PropertyType::Select | PropertyType::MultiSelect
                    ) {
                        let is_multi = ty == PropertyType::MultiSelect;
                        let candidates: Vec<(String, u8, Option<&'static str>)> =
                            match &cond.column {
                                ColumnKey::BuiltIn(BuiltInColumn::Tags) => self
                                    .tags
                                    .iter()
                                    .map(|t| (t.name.clone(), t.color, Some("#")))
                                    .collect(),
                                ColumnKey::BuiltIn(BuiltInColumn::Kind) => {
                                    let mut kinds: BTreeSet<String> = self
                                        .rows
                                        .iter()
                                        .map(|r| file_kind_key(r.kind).to_owned())
                                        .collect();
                                    for fallback in ["md", "pdf", "canvas", "drawio", "text"] {
                                        kinds.insert(fallback.to_owned());
                                    }
                                    kinds.into_iter().map(|k| (k, 0, None)).collect()
                                }
                                ColumnKey::Property(prop_key) => self
                                    .document
                                    .property_schema(prop_key)
                                    .map(|s| {
                                        s.options
                                            .iter()
                                            .map(|o| (o.value.clone(), o.color, None))
                                            .collect()
                                    })
                                    .unwrap_or_default(),
                                _ => Vec::new(),
                            };

                        if !candidates.is_empty() {
                            let selected: Vec<String> = if is_multi {
                                cond.value.as_list()
                            } else {
                                let t = cond.value.as_text();
                                if t.trim().is_empty() {
                                    Vec::new()
                                } else {
                                    vec![t]
                                }
                            };
                            let opts_trigger = format!("db-f-opts-{idx}");
                            let cands_for_click = candidates.clone();

                            let mut preview = div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .overflow_hidden();
                            if selected.is_empty() {
                                preview = preview.child(
                                    div()
                                        .text_size(px(db_type.header))
                                        .text_color(muted)
                                        .child(i18n_db::PLACEHOLDER_PICK_OPTION.get()),
                                );
                            } else {
                                for val in &selected {
                                    let (color, prefix) = candidates
                                        .iter()
                                        .find(|(name, _, _)| name.eq_ignore_ascii_case(val))
                                        .map(|(_, c, p)| (*c, *p))
                                        .unwrap_or((0, None));
                                    preview = preview.child(render_colored_pill(
                                        val,
                                        color,
                                        prefix,
                                        dark,
                                        db_type.pill,
                                    ));
                                }
                            }

                            Some(
                                div()
                                    .id(SharedString::from(opts_trigger.clone()))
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
                                    .child(self.anchor_marker(opts_trigger.clone()))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let cur_selected: Vec<String> = this
                                            .document
                                            .active_view()
                                            .filters
                                            .conditions
                                            .get(idx)
                                            .map(|c| {
                                                if is_multi {
                                                    c.value.as_list()
                                                } else {
                                                    let t = c.value.as_text();
                                                    if t.trim().is_empty() {
                                                        Vec::new()
                                                    } else {
                                                        vec![t]
                                                    }
                                                }
                                            })
                                            .unwrap_or_default();
                                        let items = cands_for_click
                                            .iter()
                                            .map(|(name, color, prefix)| DropdownItem {
                                                label: name.clone(),
                                                icon: None,
                                                pill_color: Some(*color),
                                                pill_prefix: *prefix,
                                                checked: cur_selected
                                                    .iter()
                                                    .any(|s| s.eq_ignore_ascii_case(name)),
                                            })
                                            .collect();
                                        let cands_pick = cands_for_click.clone();
                                        this.open_dropdown_from_anchor(
                                            &opts_trigger,
                                            170.0,
                                            is_multi,
                                            items,
                                            move |this, picked_ix, _, cx| {
                                                let Some((picked_name, _, _)) =
                                                    cands_pick.get(picked_ix)
                                                else {
                                                    return;
                                                };
                                                if let Some(c) = this
                                                    .document
                                                    .active_view_mut()
                                                    .filters
                                                    .conditions
                                                    .get_mut(idx)
                                                {
                                                    if is_multi {
                                                        let mut list = c.value.as_list();
                                                        let next_on = if let Some(pos) = list
                                                            .iter()
                                                            .position(|s| {
                                                                s.eq_ignore_ascii_case(picked_name)
                                                            }) {
                                                            list.remove(pos);
                                                            false
                                                        } else {
                                                            list.push(picked_name.clone());
                                                            true
                                                        };
                                                        c.value = FilterValue::List(list);
                                                        if let Some(d) = this.dropdown.as_mut()
                                                            && let Some(it) =
                                                                d.items.get_mut(picked_ix)
                                                        {
                                                            it.checked = next_on;
                                                        }
                                                    } else {
                                                        c.value =
                                                            FilterValue::Text(picked_name.clone());
                                                    }
                                                }
                                                this.recompute_query();
                                                this.emit_document_change(cx);
                                            },
                                            cx,
                                        );
                                    }))
                                    .child(preview)
                                    .child(
                                        crate::ui::icon(IconName::ChevronDown)
                                            .size(px(11.5))
                                            .flex_shrink_0()
                                            .text_color(muted),
                                    )
                                    .into_any_element(),
                            )
                        } else {
                            Some(self.render_filter_text_input(idx, cond, db_type, cx))
                        }
                    } else {
                        Some(self.render_filter_text_input(idx, cond, db_type, cx))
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
                                    .w(px(124.))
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
                                        let items = cols_for_drop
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
                                                    checked: ck == &cur_col_for_drop,
                                                }
                                            })
                                            .collect();
                                        let cols_pick = cols_for_drop.clone();
                                        this.open_dropdown_from_anchor(
                                            &col_trigger,
                                            170.0,
                                            false,
                                            items,
                                            move |this, picked_ix, _, cx| {
                                                let Some(new_col) = cols_pick.get(picked_ix).cloned()
                                                else {
                                                    return;
                                                };
                                                let next_ty = this.document.column_type(&new_col);
                                                let default_op = FilterOp::for_type(next_ty)[0];
                                                let default_val = match next_ty {
                                                    PropertyType::Bool => FilterValue::Bool(true),
                                                    PropertyType::MultiSelect => {
                                                        FilterValue::List(Vec::new())
                                                    }
                                                    _ => FilterValue::Text(String::new()),
                                                };
                                                if let Some(c) = this
                                                    .document
                                                    .active_view_mut()
                                                    .filters
                                                    .conditions
                                                    .get_mut(idx)
                                                {
                                                    c.column = new_col;
                                                    c.op = default_op;
                                                    c.value = default_val;
                                                }
                                                this.filter_editing_idx = None;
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
                                                crate::ui::icon(column_icon(&cond.column, ty))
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
                            .when(ty != PropertyType::Bool, |row| {
                                let ops = FilterOp::for_type(ty);
                                let cur_op = cond.op;
                                row.child(
                                    div()
                                        .id(SharedString::from(op_trigger.clone()))
                                        .relative()
                                        .w(px(94.))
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
                                        .text_color(muted)
                                        .child(self.anchor_marker(op_trigger.clone()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let items = ops
                                                .iter()
                                                .map(|&op| DropdownItem {
                                                    label: i18n_db::filter_op_label(op).to_owned(),
                                                    icon: None,
                                                    pill_color: None,
                                                    pill_prefix: None,
                                                    checked: op == cur_op,
                                                })
                                                .collect();
                                            this.open_dropdown_from_anchor(
                                                &op_trigger,
                                                126.0,
                                                false,
                                                items,
                                                move |this, picked_ix, _, cx| {
                                                    if let Some(&op) = ops.get(picked_ix)
                                                        && let Some(c) = this
                                                            .document
                                                            .active_view_mut()
                                                            .filters
                                                            .conditions
                                                            .get_mut(idx)
                                                    {
                                                        c.op = op;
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
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .whitespace_nowrap()
                                                .child(i18n_db::filter_op_label(cond.op)),
                                        )
                                        .child(
                                            crate::ui::icon(IconName::ChevronDown)
                                                .size(px(11.5))
                                                .flex_shrink_0()
                                                .text_color(muted),
                                        ),
                                )
                            })
                            .when_some(value_control, |row, ctrl| row.child(ctrl))
                            .child(
                                Button::new(SharedString::from(format!("db-f-rm-{idx}")))
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::Close).size(px(13.)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.dropdown = None;
                                        this.document
                                            .active_view_mut()
                                            .filters
                                            .conditions
                                            .remove(idx);
                                        this.filter_editing_idx = None;
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    })),
                            ),
                    );
                }

                if filters.conditions.is_empty() {
                    let mut inner_list = div()
                        .id("db-filter-col-pick-list")
                        .max_h(px(300.))
                        .overflow_y_scroll()
                        .track_scroll(&filter_pick_scroll)
                        .pr(px(10.))
                        .flex()
                        .flex_col()
                        .gap(SPACING.none);
                    for (ix, col) in all_cols.iter().enumerate() {
                        let ty = self.document.column_type(col);
                        let schema = match col {
                            ColumnKey::Property(k) => self.document.property_schema(k),
                            _ => None,
                        };
                        let label = column_label(col, schema);
                        let ck = col.clone();
                        inner_list = inner_list.child(
                            div()
                                .id(SharedString::from(format!("db-filter-pick-{ix}")))
                                .h(px(28.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(db_type.header))
                                .text_color(text_color)
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.dropdown = None;
                                    let ty = this.document.column_type(&ck);
                                    let default_op = FilterOp::for_type(ty)[0];
                                    let default_val = match ty {
                                        PropertyType::Bool => FilterValue::Bool(true),
                                        PropertyType::MultiSelect => FilterValue::List(Vec::new()),
                                        _ => FilterValue::Text(String::new()),
                                    };
                                    let idx =
                                        this.document.active_view().filters.conditions.len();
                                    this.document.active_view_mut().filters.conditions.push(
                                        FilterCondition {
                                            column: ck.clone(),
                                            op: default_op,
                                            value: default_val,
                                        },
                                    );
                                    if matches!(
                                        ty,
                                        PropertyType::Text
                                            | PropertyType::Number
                                            | PropertyType::Date
                                            | PropertyType::Url
                                    ) {
                                        this.filter_editing_idx = Some(idx);
                                        this.filter_value_input.update(cx, |input, cx| {
                                            input.set_value(String::new(), window, cx);
                                            input.focus(window, cx);
                                        });
                                    } else {
                                        this.filter_editing_idx = None;
                                    }
                                    this.recompute_query();
                                    this.emit_document_change(cx);
                                    cx.notify();
                                }))
                                .child(
                                    crate::ui::icon(column_icon(col, ty))
                                        .size(px(13.))
                                        .text_color(muted),
                                )
                                .child(label),
                        );
                    }
                    let card = popover_card("db-filter-popover")
                        .w(px(236.))
                        .p(SPACING.inset_compact)
                        .child(crate::ui::scroll_with_bar(inner_list, &filter_pick_scroll, true));
                    return Some(self.attach_dismiss_outside(card, cx).into_any_element());
                }

                let cols_for_add = all_cols.clone();
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .id("db-filter-add")
                                .relative()
                                .h(px(26.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(db_type.header))
                                .font_medium()
                                .text_color(accent)
                                .hover(move |s| s.bg(hover_bg))
                                .child(self.anchor_marker("db-filter-add"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let items = cols_for_add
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
                                    let cols_pick = cols_for_add.clone();
                                    this.open_dropdown_from_anchor(
                                        "db-filter-add",
                                        190.0,
                                        false,
                                        items,
                                        move |this, picked_ix, window, cx| {
                                            let Some(col) = cols_pick.get(picked_ix).cloned()
                                            else {
                                                return;
                                            };
                                            let ty = this.document.column_type(&col);
                                            let default_op = FilterOp::for_type(ty)[0];
                                            let default_val = match ty {
                                                PropertyType::Bool => FilterValue::Bool(true),
                                                PropertyType::MultiSelect => {
                                                    FilterValue::List(Vec::new())
                                                }
                                                _ => FilterValue::Text(String::new()),
                                            };
                                            let idx = this
                                                .document
                                                .active_view()
                                                .filters
                                                .conditions
                                                .len();
                                            this.document
                                                .active_view_mut()
                                                .filters
                                                .conditions
                                                .push(FilterCondition {
                                                    column: col,
                                                    op: default_op,
                                                    value: default_val,
                                                });
                                            if matches!(
                                                ty,
                                                PropertyType::Text
                                                    | PropertyType::Number
                                                    | PropertyType::Date
                                                    | PropertyType::Url
                                            ) {
                                                this.filter_editing_idx = Some(idx);
                                                this.filter_value_input.update(cx, |input, cx| {
                                                    input.set_value(String::new(), window, cx);
                                                    input.focus(window, cx);
                                                });
                                            } else {
                                                this.filter_editing_idx = None;
                                            }
                                            this.recompute_query();
                                            this.emit_document_change(cx);
                                        },
                                        cx,
                                    );
                                }))
                                .child(i18n_db::BTN_ADD_FILTER.get()),
                        )
                        .child(
                            crate::ui::control_sized("db-filter-clear", IconName::Trash, 24., 13.)
                                .tooltip(|w, cx| {
                                    crate::ui::tooltip(i18n_db::BTN_CLEAR_FILTERS.get(), w, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dropdown = None;
                                    this.document
                                        .active_view_mut()
                                        .filters
                                        .conditions
                                        .clear();
                                    this.filter_editing_idx = None;
                                    this.recompute_query();
                                    this.emit_document_change(cx);
                                    cx.notify();
                                })),
                        ),
                );

                let card = popover_card("db-filter-popover")
                    .w(px(496.))
                    .p(SPACING.inset)
                    .child(body);
                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::Sort => {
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
            ActiveOverlay::Group => {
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
            ActiveOverlay::Columns => {
                let cols = self.document.active_view().columns.clone();
                let mut inner_list = div()
                    .id("db-cols-list")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .track_scroll(&cols_scroll)
                    .pr(px(10.))
                    .flex()
                    .flex_col()
                    .gap(SPACING.none);
                for (idx, col_cfg) in cols.iter().enumerate() {
                    let ty = self.document.column_type(&col_cfg.key);
                    let schema = match &col_cfg.key {
                        ColumnKey::Property(k) => self.document.property_schema(k),
                        _ => None,
                    };
                    let label = column_label(&col_cfg.key, schema);
                    let is_primary = col_cfg.key.is_primary();
                    let hidden = col_cfg.hidden;
                    let visible = !hidden;
                    let key_toggle = col_cfg.key.clone();
                    let row_grp = SharedString::from(format!("db-cols-grp-{idx}"));

                    let row = div()
                        .id(SharedString::from(format!("db-cols-item-{idx}")))
                        .group(row_grp.clone())
                        .h(px(30.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .when(!is_primary, |d| {
                            d.cursor_pointer().hover(move |s| s.bg(hover_bg)).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(c) = this
                                        .document
                                        .active_view_mut()
                                        .columns
                                        .iter_mut()
                                        .find(|c| c.key == key_toggle)
                                    {
                                        c.hidden = !hidden;
                                    }
                                    this.recompute_query();
                                    this.emit_document_change(cx);
                                    cx.notify();
                                }),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .text_size(px(db_type.header))
                                .text_color(if hidden { muted } else { text_color })
                                .child(
                                    crate::ui::icon(column_icon(&col_cfg.key, ty))
                                        .size(px(13.))
                                        .text_color(muted),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(label),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .when(idx > 1, |d| {
                                    d.child(
                                        div()
                                            .opacity(0.)
                                            .group_hover(row_grp.clone(), |s| s.opacity(1.))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "db-col-up-{idx}"
                                                )))
                                                .ghost()
                                                .compact()
                                                .with_size(px(12.))
                                                .icon(
                                                    crate::ui::icon(IconName::ArrowUp)
                                                        .size(px(12.)),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.document
                                                        .active_view_mut()
                                                        .columns
                                                        .swap(idx, idx - 1);
                                                    this.emit_document_change(cx);
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                })
                                .when(idx + 1 < cols.len() && !is_primary, |d| {
                                    d.child(
                                        div()
                                            .opacity(0.)
                                            .group_hover(row_grp, |s| s.opacity(1.))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "db-col-dn-{idx}"
                                                )))
                                                .ghost()
                                                .compact()
                                                .with_size(px(12.))
                                                .icon(
                                                    crate::ui::icon(IconName::ArrowDown)
                                                        .size(px(12.)),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.document
                                                        .active_view_mut()
                                                        .columns
                                                        .swap(idx, idx + 1);
                                                    this.emit_document_change(cx);
                                                    cx.notify();
                                                })),
                                            ),
                                    )
                                })
                                .when(!is_primary, |d| {
                                    d.child(
                                        div()
                                            .w(px(28.))
                                            .h(px(16.))
                                            .p(px(2.))
                                            .rounded_full()
                                            .bg(if visible { accent } else { divider })
                                            .flex()
                                            .items_center()
                                            .when(visible, |s| s.justify_end())
                                            .when(!visible, |s| s.justify_start())
                                            .child(
                                                div()
                                                    .size(px(12.))
                                                    .rounded_full()
                                                    .bg(gpui_kit::rgb(palette.on_accent)),
                                            ),
                                    )
                                }),
                        );
                    inner_list = inner_list.child(row);
                }

                let card = popover_card("db-columns-popover")
                    .w(px(284.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(crate::ui::scroll_with_bar(inner_list, &cols_scroll, true))
                    .child(div().h(px(1.)).bg(divider))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .id("db-columns-add-prop")
                                    .h(px(26.))
                                    .px(SPACING.inset_compact)
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .cursor_pointer()
                                    .text_size(px(db_type.header))
                                    .font_medium()
                                    .text_color(accent)
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_add_property_overlay(
                                            "db-btn-columns",
                                            true,
                                            None,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        crate::ui::icon(IconName::Plus)
                                            .size(px(12.5))
                                            .text_color(accent),
                                    )
                                    .child(i18n_db::BTN_ADD_PROPERTY.get()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        crate::ui::control_sized(
                                            "db-cols-show-all",
                                            IconName::Eye,
                                            24.,
                                            13.,
                                        )
                                        .tooltip(|w, cx| {
                                            crate::ui::tooltip(i18n_db::BTN_SHOW_ALL.get(), w, cx)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            for c in &mut this.document.active_view_mut().columns {
                                                c.hidden = false;
                                            }
                                            this.recompute_query();
                                            this.emit_document_change(cx);
                                            cx.notify();
                                        })),
                                    )
                                    .child(
                                        crate::ui::control_sized(
                                            "db-cols-hide-all",
                                            IconName::EyeOff,
                                            24.,
                                            13.,
                                        )
                                        .tooltip(|w, cx| {
                                            crate::ui::tooltip(i18n_db::BTN_HIDE_ALL.get(), w, cx)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            for c in &mut this.document.active_view_mut().columns {
                                                if !c.key.is_primary() {
                                                    c.hidden = true;
                                                }
                                            }
                                            this.recompute_query();
                                            this.emit_document_change(cx);
                                            cx.notify();
                                        })),
                                    ),
                            ),
                    );

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::AddProperty {
                selected_type,
                insert_at,
            } => {
                let mut type_list = div().flex().flex_col().gap(SPACING.none);
                for ty in PropertyType::ALL {
                    let t = *ty;
                    let active = t == selected_type;
                    type_list = type_list.child(
                        div()
                            .id(SharedString::from(format!("db-new-prop-ty-{t:?}")))
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .when(active, |d| d.bg(palette.accent_alpha(0.11)))
                            .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(if active { accent } else { text_color })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.overlay = ActiveOverlay::AddProperty {
                                    selected_type: t,
                                    insert_at,
                                };
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        crate::ui::icon(property_type_icon(t))
                                            .size(px(13.))
                                            .text_color(if active { accent } else { muted }),
                                    )
                                    .child(i18n_db::property_type_label(t)),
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

                let card = popover_card("db-add-prop-popover")
                    .w(px(236.))
                    .p(SPACING.inset)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(Input::new(&self.prop_name_input))
                    .child(type_list)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .id("db-add-prop-cancel")
                                    .h(px(26.))
                                    .px(SPACING.inset)
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(px(db_type.meta))
                                    .text_color(muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_overlay(None, cx);
                                    }))
                                    .child(i18n_db::BTN_CANCEL.get()),
                            )
                            .child(
                                div()
                                    .id("db-add-prop-confirm")
                                    .h(px(26.))
                                    .px(SPACING.inset)
                                    .rounded(RADIUS.chip)
                                    .bg(accent)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(px(db_type.meta))
                                    .font_medium()
                                    .text_color(gpui_kit::rgb(palette.on_accent))
                                    .hover(|s| s.opacity(0.9))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let name = this
                                            .prop_name_input
                                            .read(cx)
                                            .value()
                                            .trim()
                                            .to_owned();
                                        this.add_property_schema(
                                            &name,
                                            selected_type,
                                            insert_at,
                                            cx,
                                        );
                                        this.close_overlay(None, cx);
                                    }))
                                    .child(i18n_db::BTN_CREATE.get()),
                            ),
                    );

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::NewNote => {
                const FILE_TYPES: &[&str] = &["md", "canvas", "tex", "drawio", "base", "txt"];
                let active_ext = self.new_file_ext;
                let open_preview = self.new_file_open_preview;
                let known_folders = self.all_known_folders();
                let current_folder = self
                    .new_file_folder_input
                    .read(cx)
                    .value()
                    .trim()
                    .trim_matches(['/', '\\'])
                    .replace('\\', "/");

                let mut type_row = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(SPACING.inline_tight);
                for &ext in FILE_TYPES {
                    let selected = active_ext == ext;
                    let label = format!(".{ext}");
                    type_row = type_row.child(
                        div()
                            .id(SharedString::from(format!("db-new-file-ext-{ext}")))
                            .h(px(22.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .border_1()
                            .border_color(if selected {
                                palette.accent_alpha(0.32)
                            } else {
                                subtle_border
                            })
                            .bg(if selected {
                                palette.accent_alpha(0.14)
                            } else {
                                gpui::transparent_black().into()
                            })
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(db_type.meta))
                            .when(selected, |d| d.font_medium().text_color(accent))
                            .when(!selected, |d| {
                                d.text_color(muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.new_file_ext = ext;
                                this.new_note_input.update(cx, |input, cx| {
                                    input.set_placeholder(i18n_db::PLACEHOLDER_NOTE_TITLE.get(), window, cx);
                                });
                                cx.notify();
                            }))
                            .child(label),
                    );
                }

                let folders_for_drop = known_folders.clone();
                let cur_folder_for_drop = current_folder.clone();
                let folder_picker_btn = div()
                    .id("db-new-file-folder-btn")
                    .relative()
                    .h(px(28.))
                    .px(SPACING.inset_compact)
                    .rounded(RADIUS.chip)
                    .border_1()
                    .border_color(subtle_border)
                    .bg(gpui_kit::rgb(palette.surface))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .cursor_pointer()
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                    .child(self.anchor_marker("db-new-file-folder-btn"))
                    .child(crate::ui::icon(IconName::Folder).size(px(13.)))
                    .child(crate::ui::icon(IconName::ChevronDown).size(px(11.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let mut items = Vec::with_capacity(folders_for_drop.len() + 1);
                        items.push(DropdownItem {
                            label: i18n_db::QF_ROOT_FOLDER.get().to_owned(),
                            icon: Some(IconName::Folder),
                            pill_color: None,
                            pill_prefix: None,
                            checked: cur_folder_for_drop.is_empty(),
                        });
                        for folder in &folders_for_drop {
                            items.push(DropdownItem {
                                label: folder.clone(),
                                icon: Some(IconName::Folder),
                                pill_color: None,
                                pill_prefix: None,
                                checked: cur_folder_for_drop == *folder,
                            });
                        }
                        let picks = folders_for_drop.clone();
                        this.open_dropdown_from_anchor(
                            "db-new-file-folder-btn",
                            240.0,
                            true,
                            items,
                            move |this, ix, window, cx| {
                                let next_val = if ix == 0 {
                                    String::new()
                                } else {
                                    picks.get(ix - 1).cloned().unwrap_or_default()
                                };
                                this.new_file_folder_input.update(cx, |input, cx| {
                                    input.set_value(next_val, window, cx);
                                });
                            },
                            cx,
                        );
                    }));

                let preview_toggle = div()
                    .id("db-new-file-open-preview")
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .text_size(px(db_type.meta))
                    .text_color(muted)
                    .hover(move |s| s.text_color(text_color))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.new_file_open_preview = !this.new_file_open_preview;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(14.))
                            .rounded(RADIUS.chip)
                            .border_1()
                            .border_color(if open_preview { accent } else { muted.opacity(0.45) })
                            .bg(if open_preview {
                                accent
                            } else {
                                gpui::transparent_black().into()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(open_preview, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(10.))
                                        .text_color(gpui_kit::rgb(palette.on_accent)),
                                )
                            }),
                    )
                    .child(i18n_db::LABEL_OPEN_AFTER_CREATE.get());

                let card = popover_card("db-new-note-popover")
                    .w(px(320.))
                    .p(SPACING.inset)
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .child(Input::new(&self.new_note_input))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .text_size(px(db_type.meta))
                                    .text_color(muted)
                                    .child(i18n_db::LABEL_FILE_TYPE.get()),
                            )
                            .child(type_row),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .text_size(px(db_type.meta))
                                    .text_color(muted)
                                    .child(i18n_db::LABEL_TARGET_FOLDER.get()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&self.new_file_folder_input)),
                                    )
                                    .child(folder_picker_btn),
                            ),
                    )
                    .child(
                        div()
                            .pt(SPACING.inline_tight)
                            .border_t_1()
                            .border_color(palette.subtle_divider())
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .child(preview_toggle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div()
                                            .id("db-new-note-cancel")
                                            .h(px(26.))
                                            .px(SPACING.inset)
                                            .rounded(RADIUS.chip)
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(db_type.meta))
                                            .text_color(muted)
                                            .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.close_overlay(None, cx);
                                            }))
                                            .child(i18n_db::BTN_CANCEL.get()),
                                    )
                                    .child(
                                        div()
                                            .id("db-new-note-confirm")
                                            .h(px(26.))
                                            .px(SPACING.inset)
                                            .rounded(RADIUS.chip)
                                            .bg(accent)
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(db_type.meta))
                                            .font_medium()
                                            .text_color(gpui_kit::rgb(palette.on_accent))
                                            .hover(|s| s.opacity(0.9))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let title = this
                                                    .new_note_input
                                                    .read(cx)
                                                    .value()
                                                    .trim()
                                                    .to_owned();
                                                this.submit_new_note(title, cx);
                                                this.close_overlay(None, cx);
                                            }))
                                            .child(i18n_db::BTN_CREATE.get()),
                                    ),
                            ),
                    );

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            _ => None,
        }
    }

    fn render_filter_text_input(
        &self,
        idx: usize,
        cond: &FilterCondition,
        db_type: DbType,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let subtle_border = palette.subtle_border();

        if self.filter_editing_idx == Some(idx) {
            div()
                .flex_1()
                .min_w(px(110.))
                .child(Input::new(&self.filter_value_input))
                .into_any_element()
        } else {
            let val_display = cond.value.as_text();
            let initial = val_display.clone();
            div()
                .id(SharedString::from(format!("db-f-val-{idx}")))
                .flex_1()
                .min_w(px(110.))
                .h(px(28.))
                .px(SPACING.inset_compact)
                .rounded(RADIUS.chip)
                .bg(palette.paper_surface())
                .border_1()
                .border_color(subtle_border)
                .flex()
                .items_center()
                .cursor_text()
                .hover(move |s| s.bg(hover_bg))
                .text_size(px(db_type.header))
                .text_color(if initial.is_empty() {
                    muted
                } else {
                    text_color
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.dropdown = None;
                    this.filter_editing_idx = Some(idx);
                    this.filter_value_input.update(cx, |input, cx| {
                        input.set_value(initial.clone(), window, cx);
                        input.focus(window, cx);
                    });
                    cx.notify();
                }))
                .child(if val_display.is_empty() {
                    "…".to_owned()
                } else {
                    val_display
                })
                .into_any_element()
        }
    }

    pub(crate) fn insert_view_column(
        &mut self,
        key: ColumnKey,
        width: f32,
        visible_insert_at: Option<usize>,
    ) {
        let active_id = self.document.active_view().id.clone();
        for view in &mut self.document.views {
            if view.id == active_id && let Some(vis_idx) = visible_insert_at {
                let mut col_cfg = if let Some(pos) = view.columns.iter().position(|c| c.key == key) {
                    let mut c = view.columns.remove(pos);
                    c.hidden = false;
                    c
                } else {
                    ColumnConfig::new(key.clone(), width)
                };
                col_cfg.hidden = false;
                let phys_idx = view
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| !c.hidden)
                    .nth(vis_idx)
                    .map(|(i, _)| i)
                    .unwrap_or(view.columns.len());
                view.columns.insert(phys_idx, col_cfg);
            } else if !view.columns.iter().any(|c| c.key == key) {
                view.columns.push(ColumnConfig::new(key.clone(), width));
            }
        }
    }

    pub(crate) fn add_property_schema(
        &mut self,
        raw_name: &str,
        ty: PropertyType,
        insert_at: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let key = raw_name.trim();
        if key.is_empty() || key.starts_with('$') || key.eq_ignore_ascii_case("tags") {
            return;
        }
        if let Some(existing) = self.document.property_schema_mut(key) {
            existing.ty = ty;
        } else {
            self.document
                .properties
                .push(PropertySchema::new(key.to_owned(), ty));
        }
        self.insert_view_column(ColumnKey::Property(key.to_owned()), 140.0, insert_at);
        self.recompute_query();
        self.emit_schema_change(key, cx);
    }

    pub(crate) fn change_property_type(
        &mut self,
        key: &str,
        ty: PropertyType,
        cx: &mut Context<Self>,
    ) {
        if let Some(schema) = self.document.property_schema_mut(key) {
            schema.ty = ty;
        } else {
            self.document
                .properties
                .push(PropertySchema::new(key.to_owned(), ty));
        }
        self.document.sync_discovered_properties(&self.rows);
        self.recompute_query();
        self.emit_schema_change(key, cx);
    }
}
