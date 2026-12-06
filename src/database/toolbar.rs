//! Anchored configuration popovers for Filter, Sort, Group, Fields, RowHeight, and Add Property.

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
    cell_editor::{column_icon, column_label, property_type_icon},
    model::{
        BuiltInColumn, ColumnConfig, ColumnKey, FilterCondition, FilterLogic, FilterOp,
        FilterValue, PropertySchema, PropertyType, RowHeight, SortRule,
    },
    pane::{ActiveOverlay, DatabasePane, DbType},
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::popover_card,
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
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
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

                let mut body = div().flex().flex_col().gap_2();
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::new("db-filter-and")
                                        .ghost()
                                        .compact()
                                        .with_size(px(12.))
                                        .when(filters.logic == FilterLogic::And, |b| {
                                            b.bg(palette.accent_alpha(0.12))
                                        })
                                        .label(i18n_db::FILTER_LOGIC_AND.get())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.document.active_view_mut().filters.logic =
                                                FilterLogic::And;
                                            this.recompute_query();
                                            this.emit_document_change(cx);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("db-filter-or")
                                        .ghost()
                                        .compact()
                                        .with_size(px(12.))
                                        .when(filters.logic == FilterLogic::Or, |b| {
                                            b.bg(palette.accent_alpha(0.12))
                                        })
                                        .label(i18n_db::FILTER_LOGIC_OR.get())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.document.active_view_mut().filters.logic =
                                                FilterLogic::Or;
                                            this.recompute_query();
                                            this.emit_document_change(cx);
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(!filters.conditions.is_empty(), |d| {
                            d.child(
                                Button::new("db-filter-clear")
                                    .ghost()
                                    .compact()
                                    .with_size(px(12.))
                                    .label(i18n_db::BTN_CLEAR_FILTERS.get())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.document.active_view_mut().filters.conditions.clear();
                                        this.filter_editing_idx = None;
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    })),
                            )
                        }),
                );

                for (idx, cond) in filters.conditions.iter().enumerate() {
                    let ty = self.document.column_type(&cond.column);
                    let schema = match &cond.column {
                        ColumnKey::Property(k) => self.document.property_schema(k),
                        _ => None,
                    };
                    let col_name = column_label(&cond.column, schema);
                    let ops = FilterOp::for_type(ty);
                    let next_col = {
                        let pos = all_cols.iter().position(|c| c == &cond.column).unwrap_or(0);
                        all_cols[(pos + 1) % all_cols.len()].clone()
                    };
                    let next_op = {
                        let pos = ops.iter().position(|o| *o == cond.op).unwrap_or(0);
                        ops[(pos + 1) % ops.len()]
                    };
                    let is_editing_val = self.filter_editing_idx == Some(idx);
                    let val_display = cond.value.as_text();

                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-f-col-{idx}")))
                                    .px_2()
                                    .h(px(28.))
                                    .rounded(px(6.))
                                    .bg(palette.paper_surface())
                                    .border_1()
                                    .border_color(subtle_border)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .text_size(px(db_type.header))
                                    .text_color(text_color)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next_ty = this.document.column_type(&next_col);
                                        let default_op = FilterOp::for_type(next_ty)[0];
                                        if let Some(c) = this
                                            .document
                                            .active_view_mut()
                                            .filters
                                            .conditions
                                            .get_mut(idx)
                                        {
                                            c.column = next_col.clone();
                                            c.op = default_op;
                                        }
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    }))
                                    .child(col_name),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-f-op-{idx}")))
                                    .px_2()
                                    .h(px(28.))
                                    .rounded(px(6.))
                                    .bg(palette.paper_surface())
                                    .border_1()
                                    .border_color(subtle_border)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .text_size(px(db_type.header))
                                    .text_color(muted)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(c) = this
                                            .document
                                            .active_view_mut()
                                            .filters
                                            .conditions
                                            .get_mut(idx)
                                        {
                                            c.op = next_op;
                                        }
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    }))
                                    .child(i18n_db::filter_op_label(cond.op)),
                            )
                            .when(cond.op.needs_value(), |row| {
                                if is_editing_val {
                                    row.child(
                                        div()
                                            .flex_1()
                                            .min_w(px(110.))
                                            .child(Input::new(&self.filter_value_input)),
                                    )
                                } else {
                                    let initial = val_display.clone();
                                    row.child(
                                        div()
                                            .id(SharedString::from(format!("db-f-val-{idx}")))
                                            .flex_1()
                                            .min_w(px(110.))
                                            .h(px(28.))
                                            .px_2()
                                            .rounded(px(6.))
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
                                            }),
                                    )
                                }
                            })
                            .child(
                                Button::new(SharedString::from(format!("db-f-rm-{idx}")))
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::Close).size(px(13.)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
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

                body = body.child(
                    Button::new("db-filter-add")
                        .ghost()
                        .compact()
                        .with_size(px(12.))
                        .label(i18n_db::BTN_ADD_FILTER.get())
                        .on_click(cx.listener(|this, _, window, cx| {
                            let col = ColumnKey::BuiltIn(BuiltInColumn::Title);
                            let idx = this.document.active_view().filters.conditions.len();
                            this.document.active_view_mut().filters.conditions.push(
                                FilterCondition {
                                    column: col,
                                    op: FilterOp::Contains,
                                    value: FilterValue::Text(String::new()),
                                },
                            );
                            this.filter_editing_idx = Some(idx);
                            this.filter_value_input.update(cx, |input, cx| {
                                input.set_value(String::new(), window, cx);
                                input.focus(window, cx);
                            });
                            this.recompute_query();
                            this.emit_document_change(cx);
                            cx.notify();
                        })),
                );

                let card = popover_card("db-filter-popover")
                    .w(px(460.))
                    .p_3()
                    .child(body);
                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::Sort => {
                let sorts = self.document.active_view().sorts.clone();
                let all_cols = self.all_available_columns();

                let mut body = div().flex().flex_col().gap_2();
                if !sorts.is_empty() {
                    body = body.child(
                        div().flex().justify_end().child(
                            Button::new("db-sort-clear")
                                .ghost()
                                .compact()
                                .with_size(px(12.))
                                .label(i18n_db::BTN_CLEAR_SORTS.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.document.active_view_mut().sorts.clear();
                                    this.recompute_query();
                                    this.emit_document_change(cx);
                                    cx.notify();
                                })),
                        ),
                    );
                }

                for (idx, rule) in sorts.iter().enumerate() {
                    let schema = match &rule.column {
                        ColumnKey::Property(k) => self.document.property_schema(k),
                        _ => None,
                    };
                    let col_name = column_label(&rule.column, schema);
                    let next_col = {
                        let pos = all_cols.iter().position(|c| c == &rule.column).unwrap_or(0);
                        all_cols[(pos + 1) % all_cols.len()].clone()
                    };
                    let desc = rule.descending;

                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-s-col-{idx}")))
                                    .flex_1()
                                    .px_2()
                                    .h(px(28.))
                                    .rounded(px(6.))
                                    .bg(palette.paper_surface())
                                    .border_1()
                                    .border_color(subtle_border)
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .text_size(px(db_type.header))
                                    .text_color(text_color)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(s) =
                                            this.document.active_view_mut().sorts.get_mut(idx)
                                        {
                                            s.column = next_col.clone();
                                        }
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    }))
                                    .child(col_name),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-s-dir-{idx}")))
                                    .px_2p5()
                                    .h(px(28.))
                                    .rounded(px(6.))
                                    .bg(palette.paper_surface())
                                    .border_1()
                                    .border_color(subtle_border)
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .text_size(px(db_type.header))
                                    .text_color(text_color)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(s) =
                                            this.document.active_view_mut().sorts.get_mut(idx)
                                        {
                                            s.descending = !desc;
                                        }
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    }))
                                    .child(crate::ui::icon(if desc {
                                        IconName::ArrowDown
                                    } else {
                                        IconName::ArrowUp
                                    }).size(px(12.)))
                                    .child(if desc {
                                        i18n_db::SORT_DESC.get()
                                    } else {
                                        i18n_db::SORT_ASC.get()
                                    }),
                            )
                            .child(
                                Button::new(SharedString::from(format!("db-s-rm-{idx}")))
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::Close).size(px(13.)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.document.active_view_mut().sorts.remove(idx);
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    })),
                            ),
                    );
                }

                body = body.child(
                    Button::new("db-sort-add")
                        .ghost()
                        .compact()
                        .with_size(px(12.))
                        .label(i18n_db::BTN_ADD_SORT.get())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.document.active_view_mut().sorts.push(SortRule {
                                column: ColumnKey::BuiltIn(BuiltInColumn::Title),
                                descending: false,
                            });
                            this.recompute_query();
                            this.emit_document_change(cx);
                            cx.notify();
                        })),
                );

                let card = popover_card("db-sort-popover")
                    .w(px(330.))
                    .p_3()
                    .child(body);
                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::Group => {
                let current_group = self.document.active_view().group_by.clone();
                let all_cols = self.all_available_columns();
                let mut card = popover_card("db-group-popover")
                    .w(px(236.))
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .id("db-group-none")
                            .h(px(28.))
                            .px_2()
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.document.active_view_mut().group_by = None;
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
                    .child(div().h(px(1.)).my_0p5().bg(divider));

                for (ix, col) in all_cols.into_iter().enumerate() {
                    let ty = self.document.column_type(&col);
                    let schema = match &col {
                        ColumnKey::Property(k) => self.document.property_schema(k),
                        _ => None,
                    };
                    let label = column_label(&col, schema);
                    let active = current_group.as_ref() == Some(&col);
                    let ck = col.clone();
                    card = card.child(
                        div()
                            .id(SharedString::from(format!("db-group-col-{ix}")))
                            .h(px(28.))
                            .px_2()
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.document.active_view_mut().group_by = Some(ck.clone());
                                this.recompute_query();
                                this.emit_document_change(cx);
                                this.close_overlay(None, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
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

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::Columns => {
                let cols = self.document.active_view().columns.clone();
                let mut list = div().flex().flex_col().gap_0p5().max_h(px(300.)).overflow_hidden();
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
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("db-cols-item-{idx}")))
                            .h(px(30.))
                            .px_2()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .hover(move |s| s.bg(hover_bg))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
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
                                    .gap_1()
                                    .when(idx > 1, |d| {
                                        d.child(
                                            Button::new(SharedString::from(format!(
                                                "db-col-up-{idx}"
                                            )))
                                            .ghost()
                                            .compact()
                                            .with_size(px(12.))
                                            .icon(crate::ui::icon(IconName::ArrowUp).size(px(12.)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.document
                                                    .active_view_mut()
                                                    .columns
                                                    .swap(idx, idx - 1);
                                                this.emit_document_change(cx);
                                                cx.notify();
                                            })),
                                        )
                                    })
                                    .when(idx + 1 < cols.len() && !is_primary, |d| {
                                        d.child(
                                            Button::new(SharedString::from(format!(
                                                "db-col-dn-{idx}"
                                            )))
                                            .ghost()
                                            .compact()
                                            .with_size(px(12.))
                                            .icon(
                                                crate::ui::icon(IconName::ArrowDown).size(px(12.)),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.document
                                                    .active_view_mut()
                                                    .columns
                                                    .swap(idx, idx + 1);
                                                this.emit_document_change(cx);
                                                cx.notify();
                                            })),
                                        )
                                    })
                                    .when(!is_primary, |d| {
                                        d.child(
                                            div()
                                                .id(SharedString::from(format!("db-col-vis-{idx}")))
                                                .w(px(28.))
                                                .h(px(16.))
                                                .p(px(2.))
                                                .rounded_full()
                                                .bg(if visible { accent } else { divider })
                                                .flex()
                                                .items_center()
                                                .when(visible, |s| s.justify_end())
                                                .when(!visible, |s| s.justify_start())
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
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
                                                }))
                                                .child(
                                                    div()
                                                        .size(px(12.))
                                                        .rounded_full()
                                                        .bg(gpui_kit::rgb(palette.on_accent)),
                                                ),
                                        )
                                    }),
                            ),
                    );
                }

                let card = popover_card("db-columns-popover")
                    .w(px(284.))
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(list)
                    .child(div().h(px(1.)).bg(divider))
                    .child(
                        div()
                            .id("db-columns-add-prop")
                            .h(px(28.))
                            .px_2()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .font_medium()
                            .text_color(accent)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_add_property_overlay(
                                    "db-btn-columns",
                                    true,
                                    window,
                                    cx,
                                );
                            }))
                            .child(crate::ui::icon(IconName::Plus).size(px(13.)).text_color(accent))
                            .child(i18n_db::BTN_ADD_PROPERTY.get()),
                    );

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::RowHeight => {
                let cur = self.document.active_view().row_height;
                let mut card = popover_card("db-row-height-popover")
                    .w(px(204.))
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(px(db_type.meta))
                            .text_color(muted)
                            .child(i18n_db::BTN_ROW_HEIGHT.get()),
                    );

                for h in RowHeight::ALL {
                    let h_val = *h;
                    let active = h_val == cur;
                    let px_hint = db_type.row_h(h_val).round() as u32;
                    card = card.child(
                        div()
                            .id(SharedString::from(format!("db-rh-{h_val:?}")))
                            .h(px(28.))
                            .px_2()
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.document.active_view_mut().row_height = h_val;
                                this.emit_document_change(cx);
                                this.close_overlay(None, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(i18n_db::row_height_label(h_val))
                                    .child(
                                        div()
                                            .text_size(px(db_type.meta))
                                            .text_color(muted)
                                            .child(format!("{px_hint}px")),
                                    ),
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

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::AddProperty { selected_type } => {
                let mut type_grid = div().flex().flex_wrap().gap_1();
                for ty in PropertyType::ALL {
                    let t = *ty;
                    let active = t == selected_type;
                    type_grid = type_grid.child(
                        div()
                            .id(SharedString::from(format!("db-new-prop-ty-{t:?}")))
                            .px_2()
                            .py_1()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(if active { accent } else { subtle_border })
                            .bg(if active {
                                palette.accent_alpha(0.11)
                            } else {
                                palette.paper_surface()
                            })
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .text_size(px(db_type.meta))
                            .text_color(if active { accent } else { text_color })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.overlay = ActiveOverlay::AddProperty { selected_type: t };
                                cx.notify();
                            }))
                            .child(crate::ui::icon(property_type_icon(t)).size(px(12.)))
                            .child(i18n_db::property_type_label(t)),
                    );
                }

                let card = popover_card("db-add-prop-popover")
                    .w(px(304.))
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(Input::new(&self.prop_name_input))
                    .child(type_grid)
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_1p5()
                            .child(
                                Button::new("db-add-prop-cancel")
                                    .ghost()
                                    .compact()
                                    .with_size(px(12.))
                                    .label(i18n_db::BTN_CANCEL.get())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_overlay(None, cx);
                                    })),
                            )
                            .child(
                                Button::new("db-add-prop-confirm")
                                    .primary()
                                    .compact()
                                    .with_size(px(12.))
                                    .label(i18n_db::BTN_CREATE.get())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let name = this
                                            .prop_name_input
                                            .read(cx)
                                            .value()
                                            .trim()
                                            .to_owned();
                                        this.add_property_schema(&name, selected_type, cx);
                                        this.close_overlay(None, cx);
                                    })),
                            ),
                    );

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            _ => None,
        }
    }

    pub(crate) fn ensure_view_has_column(&mut self, key: ColumnKey, width: f32) {
        for view in &mut self.document.views {
            if !view.columns.iter().any(|c| c.key == key) {
                view.columns.push(ColumnConfig::new(key.clone(), width));
            }
        }
    }

    pub(crate) fn add_property_schema(
        &mut self,
        raw_name: &str,
        ty: PropertyType,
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
        self.ensure_view_has_column(ColumnKey::Property(key.to_owned()), 140.0);
        self.recompute_query();
        self.emit_document_change(cx);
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
        self.emit_document_change(cx);
    }
}
