//! Columns visibility/order, Add Property, and New Note popovers.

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

use folio_properties::PropertyType;
use crate::{
    database::{
        cell_editor::{column_icon, column_label, property_type_icon},
        model::ColumnKey,
        pane::{ActiveOverlay, DatabasePane, DbType, DropdownItem},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{FolioTooltipExt, RADIUS, SPACING, popover_card},
};

impl DatabasePane {
    pub(super) fn render_columns_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.current_view().is_board() {
            return self.render_board_fields_overlay(window, cx);
        }
        let cols_scroll = window
            .use_keyed_state(("db-cols-scroll", cx.entity_id()), cx, |_, _| {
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

                let cols = self
                    .current_view()
                    .table_config()
                    .map(|t| t.columns.clone())
                    .unwrap_or_default();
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
                                    if let Some(table) = this.current_view_mut().table_config_mut()
                                        && let Some(c) =
                                            table.columns.iter_mut().find(|c| c.key == key_toggle)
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
                                                    if let Some(table) =
                                                        this.current_view_mut().table_config_mut()
                                                    {
                                                        table.columns.swap(idx, idx - 1);
                                                    }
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
                                                    if let Some(table) =
                                                        this.current_view_mut().table_config_mut()
                                                    {
                                                        table.columns.swap(idx, idx + 1);
                                                    }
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
                                        .folio_tooltip("db-popover", i18n_db::BTN_SHOW_ALL.get())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(table) =
                                                this.current_view_mut().table_config_mut()
                                            {
                                                for c in &mut table.columns {
                                                    c.hidden = false;
                                                }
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
                                        .folio_tooltip("db-popover", i18n_db::BTN_HIDE_ALL.get())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(table) =
                                                this.current_view_mut().table_config_mut()
                                            {
                                                for c in &mut table.columns {
                                                    if !c.key.is_primary() {
                                                        c.hidden = true;
                                                    }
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

    fn render_board_fields_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cols_scroll = window
            .use_keyed_state(("db-board-fields-scroll", cx.entity_id()), cx, |_, _| {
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

        let board_cfg = self.current_view().board_config()?.clone();
        let all_cols = self.all_available_columns();
        let mut ordered: Vec<(ColumnKey, bool, Option<usize>)> = Vec::new();
        for (shown_idx, key) in board_cfg.card_fields.iter().enumerate() {
            if !key.is_primary() {
                ordered.push((key.clone(), true, Some(shown_idx)));
            }
        }
        for key in all_cols {
            if key.is_primary() || board_cfg.card_fields.contains(&key) {
                continue;
            }
            ordered.push((key, false, None));
        }

        let shown_len = board_cfg.card_fields.len();
        let mut inner_list = div()
            .id("db-board-fields-list")
            .max_h(px(260.))
            .overflow_y_scroll()
            .track_scroll(&cols_scroll)
            .pr(px(10.))
            .flex()
            .flex_col()
            .gap(SPACING.none);

        for (idx, (col_key, visible, shown_pos)) in ordered.into_iter().enumerate() {
            let ty = self.document.column_type(&col_key);
            let schema = match &col_key {
                ColumnKey::Property(k) => self.document.property_schema(k),
                _ => None,
            };
            let label = column_label(&col_key, schema);
            let key_toggle = col_key.clone();
            let row_grp = SharedString::from(format!("db-bf-grp-{idx}"));

            inner_list = inner_list.child(
                div()
                    .id(SharedString::from(format!("db-bf-item-{idx}")))
                    .group(row_grp.clone())
                    .h(px(30.))
                    .px(SPACING.inset_compact)
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_board_card_field(&key_toggle, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .text_size(px(db_type.header))
                            .text_color(if visible { text_color } else { muted })
                            .child(
                                crate::ui::icon(column_icon(&col_key, ty))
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
                            .when_some(shown_pos.filter(|&p| p > 0), |d, p| {
                                d.child(
                                    div()
                                        .opacity(0.)
                                        .group_hover(row_grp.clone(), |s| s.opacity(1.))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            Button::new(SharedString::from(format!("db-bf-up-{p}")))
                                                .ghost()
                                                .compact()
                                                .with_size(px(12.))
                                                .icon(
                                                    crate::ui::icon(IconName::ArrowUp)
                                                        .size(px(12.)),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.move_board_card_field(p, -1, cx);
                                                })),
                                        ),
                                )
                            })
                            .when_some(
                                shown_pos.filter(|&p| p + 1 < shown_len),
                                |d, p| {
                                    d.child(
                                        div()
                                            .opacity(0.)
                                            .group_hover(row_grp, |s| s.opacity(1.))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .child(
                                                Button::new(SharedString::from(format!(
                                                    "db-bf-dn-{p}"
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
                                                    this.move_board_card_field(p, 1, cx);
                                                })),
                                            ),
                                    )
                                },
                            )
                            .child(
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
                            ),
                    ),
            );
        }

        let show_unset = board_cfg.show_unset_lane;
        let card = popover_card("db-board-fields-popover")
            .w(px(284.))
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
                    .child(i18n_db::BOARD_CARD_FIELDS_TITLE.get()),
            )
            .child(crate::ui::scroll_with_bar(inner_list, &cols_scroll, true))
            .child(div().h(px(1.)).bg(divider))
            .child(
                div()
                    .id("db-board-toggle-unset")
                    .h(px(28.))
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
                        if let Some(cfg) = this.current_view_mut().board_config_mut() {
                            cfg.show_unset_lane = !show_unset;
                            if cfg.show_unset_lane {
                                cfg.hidden_lanes.retain(|k| k != crate::database::query::UNSET_GROUP_KEY);
                            }
                        }
                        this.recompute_query();
                        this.emit_document_change(cx);
                        cx.notify();
                    }))
                    .child(i18n_db::BOARD_SHOW_UNSET_LANE.get())
                    .child(
                        div()
                            .w(px(28.))
                            .h(px(16.))
                            .p(px(2.))
                            .rounded_full()
                            .bg(if show_unset { accent } else { divider })
                            .flex()
                            .items_center()
                            .when(show_unset, |s| s.justify_end())
                            .when(!show_unset, |s| s.justify_start())
                            .child(
                                div()
                                    .size(px(12.))
                                    .rounded_full()
                                    .bg(gpui_kit::rgb(palette.on_accent)),
                            ),
                    ),
            )
            .child(div().h(px(1.)).bg(divider))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("db-bf-add-prop")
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
                        crate::ui::control_sized("db-bf-hide-all", IconName::EyeOff, 24., 13.)
                            .folio_tooltip("db-popover", i18n_db::BTN_HIDE_ALL.get())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(cfg) = this.current_view_mut().board_config_mut() {
                                    cfg.card_fields.clear();
                                }
                                this.emit_document_change(cx);
                                cx.notify();
                            })),
                    ),
            );

        Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    pub(super) fn render_add_property_overlay(
        &mut self,
        selected_type: PropertyType,
        insert_at: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);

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

    pub(super) fn render_new_note_overlay(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let subtle_border = palette.subtle_border();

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
}
