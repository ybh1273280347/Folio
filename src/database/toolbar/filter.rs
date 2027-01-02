//! Advanced Filter popover overlay.

use std::collections::BTreeSet;

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    prelude::FluentBuilder,
    *,
};

use folio_properties::PropertyType;
use crate::{
    database::{
        cell_editor::{column_icon, column_label, render_colored_pill},
        model::{
            BuiltInColumn, ColumnKey, FilterCondition, FilterLogic, FilterOp, FilterValue,
            file_kind_key,
        },
        pane::{DatabasePane, DbType, DropdownItem},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{FolioTooltipExt, RADIUS, SPACING, popover_card},
};

impl DatabasePane {
    pub(super) fn render_filter_overlay(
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
        let palette = active_palette();
        let dark = palette.is_dark();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let subtle_border = palette.subtle_border();

                let filters = self.current_view().filters.clone();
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
                                        let cur_and = this.current_view().filters.logic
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
                                                this.current_view_mut().filters.logic =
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
                                        .current_view()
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
                                                .current_view_mut()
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
                                            .current_view()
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
                                                    .current_view_mut()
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
                                                    .current_view_mut()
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
                                                            .current_view_mut()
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
                            .child({
                                let editing_this = self.filter_editing_idx == Some(idx);
                                let danger = gpui_kit::rgb(palette.danger);
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("db-f-ok-{idx}")))
                                            .size(px(24.))
                                            .rounded(RADIUS.chip)
                                            .when(editing_this, |d| {
                                                d.bg(palette.accent_alpha(0.14))
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .text_color(if editing_this { accent } else { muted })
                                            .hover(move |s| {
                                                s.bg(palette.accent_alpha(0.14)).text_color(accent)
                                            })
                                            .folio_tooltip(
                                                "db-popover",
                                                i18n_db::FILTER_CONFIRM_TOOLTIP.get(),
                                            )
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.dropdown = None;
                                                if this.filter_editing_idx == Some(idx) {
                                                    this.filter_editing_idx = None;
                                                    this.focus_handle.focus(window, cx);
                                                    cx.notify();
                                                } else {
                                                    this.close_overlay(Some(window), cx);
                                                }
                                            }))
                                            .child(crate::ui::icon(IconName::Check).size(px(13.))),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("db-f-rm-{idx}")))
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
                                                i18n_db::FILTER_DELETE_TOOLTIP.get(),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.dropdown = None;
                                                this.current_view_mut()
                                                    .filters
                                                    .conditions
                                                    .remove(idx);
                                                this.filter_editing_idx = None;
                                                this.recompute_query();
                                                this.emit_document_change(cx);
                                                cx.notify();
                                            }))
                                            .child(crate::ui::icon(IconName::Trash).size(px(12.5))),
                                    )
                            }),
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
                                        this.current_view().filters.conditions.len();
                                    this.current_view_mut().filters.conditions.push(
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
                                                .current_view()
                                                .filters
                                                .conditions
                                                .len();
                                            this.current_view_mut()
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
                        .when(filters.conditions.len() >= 2, |footer| {
                            let danger = gpui_kit::rgb(palette.danger);
                            footer.child(
                                div()
                                    .id("db-filter-clear")
                                    .h(px(24.))
                                    .px(SPACING.inset_compact)
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .cursor_pointer()
                                    .text_size(px(db_type.meta))
                                    .text_color(muted)
                                    .hover(move |s| {
                                        s.bg(palette.danger_surface()).text_color(danger)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.dropdown = None;
                                        this.current_view_mut()
                                            .filters
                                            .conditions
                                            .clear();
                                        this.filter_editing_idx = None;
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    }))
                                    .child(crate::ui::icon(IconName::Trash).size(px(11.5)))
                                    .child(i18n_db::BTN_CLEAR_FILTERS.get()),
                            )
                        }),
                );

                let card = popover_card("db-filter-popover")
                    .w(px(520.))
                    .p(SPACING.inset)
                    .child(body);
                Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }
}
