//! Column header menu, column stat selector, and row context menu overlays.

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::input::Input,
    prelude::FluentBuilder,
    *,
};

use super::{column_label, property_type_icon};
use folio_properties::PropertyType;
use crate::{
    database::{
        model::{ColumnKey, ColumnStat},
        pane::{ActiveOverlay, DatabaseEvent, DatabasePane, DbType, DropdownItem},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, SPACING, popover_card},
};

impl DatabasePane {
    pub(super) fn render_column_menu_overlay(
        &mut self,
        col_key: ColumnKey,
        renaming: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let divider = palette.divider();

                if renaming && let ColumnKey::Property(prop_key) = col_key {
                    let confirm_key = prop_key.clone();
                    let card = popover_card("db-col-rename-popover")
                        .w(px(232.))
                        .p(SPACING.inset_compact)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .child(div().flex_1().min_w_0().child(Input::new(&self.rename_input)))
                        .child(
                            div()
                                .id("db-col-rename-ok")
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
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let val =
                                        this.rename_input.read(cx).value().trim().to_owned();
                                    this.rename_property_label(&confirm_key, &val, window, cx);
                                }))
                                .child(i18n_db::BTN_CONFIRM.get()),
                        );
                    return Some(self.attach_dismiss_outside(card, cx).into_any_element());
                }

                let is_primary = col_key.is_primary();
                let cur_ty = self.document.column_type(&col_key);
                let col_idx = self
                    .document
                    .active_view()
                    .columns
                    .iter()
                    .position(|c| c.key == col_key);
                let total_cols = self.document.active_view().columns.len();
                let can_move_left = col_idx.is_some_and(|i| i > 1);
                let can_move_right = col_idx.is_some_and(|i| i > 0 && i + 1 < total_cols);

                let c_asc = col_key.clone();
                let c_desc = col_key.clone();
                let c_grp = col_key.clone();
                let c_left = col_key.clone();
                let c_right = col_key.clone();
                let c_hide = col_key.clone();
                let is_grouped = self.document.active_view().group_by.as_ref() == Some(&col_key);

                let mut card = popover_card("db-col-menu-popover")
                    .w(px(208.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(self.menu_action_row(
                        "db-col-sort-asc",
                        IconName::ArrowUp,
                        i18n_db::COL_MENU_SORT_ASC.get(),
                        db_type.header,
                        move |this, cx| {
                            this.set_single_sort(c_asc.clone(), false, cx);
                        },
                        cx,
                    ))
                    .child(self.menu_action_row(
                        "db-col-sort-desc",
                        IconName::ArrowDown,
                        i18n_db::COL_MENU_SORT_DESC.get(),
                        db_type.header,
                        move |this, cx| {
                            this.set_single_sort(c_desc.clone(), true, cx);
                        },
                        cx,
                    ))
                    .child(self.menu_action_row(
                        "db-col-group",
                        if is_grouped {
                            IconName::X
                        } else {
                            IconName::ListTree
                        },
                        if is_grouped {
                            i18n_db::COL_MENU_UNGROUP.get()
                        } else {
                            i18n_db::COL_MENU_GROUP_BY.get()
                        },
                        db_type.header,
                        move |this, cx| {
                            this.document.active_view_mut().group_by = if is_grouped {
                                None
                            } else {
                                Some(c_grp.clone())
                            };
                            this.document.active_view_mut().collapsed_groups.clear();
                            this.recompute_query();
                            this.emit_document_change(cx);
                            this.close_overlay(None, cx);
                        },
                        cx,
                    ));

                if let ColumnKey::Property(prop_key) = &col_key {
                    let type_key = prop_key.clone();
                    let rename_col = col_key.clone();
                    let cur_label = column_label(&col_key, self.document.property_schema(prop_key));
                    card = card
                        .child(div().h(px(1.)).my(SPACING.inline_tight).bg(divider))
                        .child(
                            div()
                                .id("db-col-type-btn")
                                .relative()
                                .h(px(26.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .text_size(px(db_type.header))
                                .text_color(text_color)
                                .hover(move |s| s.bg(hover_bg))
                                .child(self.anchor_marker("db-col-type-btn"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    let items = PropertyType::ALL
                                        .iter()
                                        .map(|&t| DropdownItem {
                                            label: i18n_db::property_type_label(t).to_owned(),
                                            icon: Some(property_type_icon(t)),
                                            pill_color: None,
                                            pill_prefix: None,
                                            checked: t == cur_ty,
                                        })
                                        .collect();
                                    let pk = type_key.clone();
                                    this.open_dropdown_from_anchor(
                                        "db-col-type-btn",
                                        160.0,
                                        false,
                                        items,
                                        move |this, idx, _, cx| {
                                            if let Some(&ty) = PropertyType::ALL.get(idx) {
                                                this.change_property_type(&pk, ty, cx);
                                            }
                                            this.close_overlay(None, cx);
                                        },
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .child(
                                            crate::ui::icon(property_type_icon(cur_ty))
                                                .size(px(13.))
                                                .text_color(muted),
                                        )
                                        .child(i18n_db::COL_MENU_TYPE.get()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline_tight)
                                        .text_size(px(db_type.meta))
                                        .text_color(muted)
                                        .child(i18n_db::property_type_label(cur_ty))
                                        .child(crate::ui::icon(IconName::ChevronRight).size(px(12.))),
                                ),
                        )
                        .child(
                            div()
                                .id("db-col-rename")
                                .h(px(26.))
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
                                    cx.stop_propagation();
                                    this.dropdown = None;
                                    this.overlay = ActiveOverlay::ColumnMenu {
                                        col: rename_col.clone(),
                                        renaming: true,
                                    };
                                    this.rename_input.update(cx, |input, cx| {
                                        input.set_value(cur_label.clone(), window, cx);
                                        input.focus(window, cx);
                                    });
                                    cx.notify();
                                }))
                                .child(
                                    crate::ui::icon(IconName::PencilLine)
                                        .size(px(13.))
                                        .text_color(muted),
                                )
                                .child(i18n_db::COL_MENU_RENAME.get()),
                        );
                }

                if !is_primary {
                    card = card
                        .child(div().h(px(1.)).my(SPACING.inline_tight).bg(divider))
                        .when(can_move_left, |c| {
                            c.child(self.menu_action_row(
                                "db-col-move-left",
                                IconName::ChevronLeft,
                                i18n_db::COL_MENU_MOVE_LEFT.get(),
                                db_type.header,
                                move |this, cx| {
                                    this.move_column_relative(&c_left, -1, cx);
                                    this.close_overlay(None, cx);
                                },
                                cx,
                            ))
                        })
                        .when(can_move_right, |c| {
                            c.child(self.menu_action_row(
                                "db-col-move-right",
                                IconName::ChevronRight,
                                i18n_db::COL_MENU_MOVE_RIGHT.get(),
                                db_type.header,
                                move |this, cx| {
                                    this.move_column_relative(&c_right, 1, cx);
                                    this.close_overlay(None, cx);
                                },
                                cx,
                            ))
                        })
                        .child(self.menu_action_row(
                            "db-col-hide",
                            IconName::Close,
                            i18n_db::COL_MENU_HIDE.get(),
                            db_type.header,
                            move |this, cx| {
                                if let Some(col) = this
                                    .document
                                    .active_view_mut()
                                    .columns
                                    .iter_mut()
                                    .find(|c| c.key == c_hide)
                                {
                                    col.hidden = true;
                                }
                                this.recompute_query();
                                this.emit_document_change(cx);
                                this.close_overlay(None, cx);
                            },
                            cx,
                        ));
                }

                if cur_ty == PropertyType::Date {
                    let is_rel = self
                        .document
                        .active_view()
                        .columns
                        .iter()
                        .find(|c| c.key == col_key)
                        .is_some_and(|c| c.relative_time);
                    let fmt_col_abs = col_key.clone();
                    let fmt_col_rel = col_key.clone();
                    let fmt_btn = |label: &'static str, rel: bool, ck: ColumnKey, id: &'static str| {
                        let active = is_rel == rel;
                        div()
                            .id(id)
                            .px(SPACING.inset_compact)
                            .py(SPACING.inline_tight)
                            .rounded(RADIUS.chip)
                            .cursor_pointer()
                            .text_size(px((db_type.meta - 1.0).max(10.0)))
                            .when(active, |d| {
                                d.bg(palette.accent_alpha(0.14))
                                    .text_color(accent)
                                    .font_medium()
                            })
                            .when(!active, |d| {
                                d.text_color(muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(col) = this
                                    .document
                                    .active_view_mut()
                                    .columns
                                    .iter_mut()
                                    .find(|c| c.key == ck)
                                {
                                    col.relative_time = rel;
                                    this.emit_document_change(cx);
                                    cx.notify();
                                }
                            }))
                            .child(label)
                    };
                    card = card
                        .child(div().h(px(1.)).my(SPACING.inline_tight).bg(divider))
                        .child(
                            div()
                                .h(px(26.))
                                .px(SPACING.inset_compact)
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .child(
                                            crate::ui::icon(IconName::Clock)
                                                .size(px(13.))
                                                .text_color(muted),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(db_type.header))
                                                .text_color(text_color)
                                                .child(i18n_db::TIME_FMT_LABEL.get()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline_tight)
                                        .child(fmt_btn(
                                            i18n_db::TIME_FMT_ABS.get(),
                                            false,
                                            fmt_col_abs,
                                            "db-col-time-abs",
                                        ))
                                        .child(fmt_btn(
                                            i18n_db::TIME_FMT_REL.get(),
                                            true,
                                            fmt_col_rel,
                                            "db-col-time-rel",
                                        )),
                                ),
                        );
                }

                card = card
                    .child(div().h(px(1.)).my(SPACING.inline_tight).bg(divider))
                    .child(self.render_quick_filter_section(&col_key, db_type, window, cx));

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    pub(super) fn render_stat_menu_overlay(
        &mut self,
        col_key: ColumnKey,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);

                let current_stat = self
                    .document
                    .active_view()
                    .columns
                    .iter()
                    .find(|c| c.key == col_key)
                    .map(|c| c.stat)
                    .unwrap_or(ColumnStat::None);

                let mut card = popover_card("db-stat-popover")
                    .w(px(180.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.none);

                for stat in ColumnStat::ALL {
                    let s = *stat;
                    let ck = col_key.clone();
                    let active = s == current_stat;
                    card = card.child(
                        div()
                            .id(SharedString::from(format!("db-stat-opt-{s:?}")))
                            .h(px(26.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(text_color)
                            .hover(move |d| d.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(col) = this
                                    .document
                                    .active_view_mut()
                                    .columns
                                    .iter_mut()
                                    .find(|c| c.key == ck)
                                {
                                    col.stat = s;
                                }
                                this.recompute_query();
                                this.emit_document_change(cx);
                                this.close_overlay(None, cx);
                            }))
                            .child(i18n_db::stat_label(s))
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

    pub(super) fn render_row_menu_overlay(
        &mut self,
        path: String,
        group: SharedString,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let danger = gpui_kit::rgb(palette.danger);

                let p_tab = path.clone();
                let p_split = path.clone();
                let p_tags = path.clone();
                let p_untrack = path.clone();
                let p_rename = path.clone();
                let p_move = path.clone();
                let p_delete = path.clone();
                let rename_group = group.clone();
                let is_manual = self.document.source.is_manual();

                let card = popover_card("db-row-menu")
                    .w(px(192.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.none)
                    .when(is_manual, |menu| {
                        menu.child(self.menu_action_row(
                            "db-row-act-untrack",
                            IconName::Close,
                            i18n_db::ROW_MENU_UNTRACK.get(),
                            db_type.header,
                            move |this, cx| {
                                this.remove_tracked_files(std::slice::from_ref(&p_untrack), cx);
                                this.close_overlay(None, cx);
                            },
                            cx,
                        ))
                        .child(
                            div()
                                .my(SPACING.inline_tight)
                                .h(px(1.))
                                .bg(palette.subtle_divider()),
                        )
                    })
                    .child(self.menu_action_row(
                        "db-row-act-open-tab",
                        IconName::ExternalLink,
                        i18n_db::ROW_MENU_OPEN_TAB.get(),
                        db_type.header,
                        move |this, cx| {
                            cx.emit(DatabaseEvent::OpenDocument {
                                path: p_tab.clone(),
                                in_reading_pane: false,
                            });
                            this.close_overlay(None, cx);
                        },
                        cx,
                    ))
                    .child(self.menu_action_row(
                        "db-row-act-open-split",
                        IconName::Columns2,
                        i18n_db::ROW_MENU_OPEN_SPLIT.get(),
                        db_type.header,
                        move |this, cx| {
                            cx.emit(DatabaseEvent::OpenDocument {
                                path: p_split.clone(),
                                in_reading_pane: true,
                            });
                            this.close_overlay(None, cx);
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .id("db-row-act-tags")
                            .h(px(26.))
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
                                cx.stop_propagation();
                                if let Some(trigger_key) = this.overlay_trigger_key.clone() {
                                    this.open_tags_editor(
                                        vec![p_tags.clone()],
                                        &trigger_key,
                                        true,
                                        window,
                                        cx,
                                    );
                                } else if let Some((pos, anchor)) = this.overlay_anchor {
                                    this.open_tags_editor_at(
                                        vec![p_tags.clone()],
                                        pos,
                                        anchor,
                                        window,
                                        cx,
                                    );
                                }
                            }))
                            .child(
                                crate::ui::icon(IconName::Tag)
                                    .size(px(13.))
                                    .text_color(muted),
                            )
                            .child(i18n_db::BTN_BATCH_TAGS.get()),
                    )
                    .child(
                        div()
                            .my(SPACING.inline_tight)
                            .h(px(1.))
                            .bg(palette.subtle_divider()),
                    )
                    .child(
                        div()
                            .id("db-row-act-rename")
                            .h(px(26.))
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
                                cx.stop_propagation();
                                this.close_overlay(None, cx);
                                this.start_renaming_file(
                                    &p_rename,
                                    rename_group.clone(),
                                    window,
                                    cx,
                                );
                            }))
                            .child(
                                crate::ui::icon(IconName::PencilLine)
                                    .size(px(13.))
                                    .text_color(muted),
                            )
                            .child(i18n_db::ROW_MENU_RENAME.get()),
                    )
                    .child(
                        div()
                            .id("db-row-act-move")
                            .h(px(26.))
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
                                cx.stop_propagation();
                                if let Some(trigger_key) = this.overlay_trigger_key.clone() {
                                    this.open_folder_editor(
                                        vec![p_move.clone()],
                                        &trigger_key,
                                        false,
                                        window,
                                        cx,
                                    );
                                } else if let Some((pos, anchor)) = this.overlay_anchor {
                                    this.open_folder_editor_at(
                                        vec![p_move.clone()],
                                        pos,
                                        anchor,
                                        window,
                                        cx,
                                    );
                                }
                            }))
                            .child(
                                crate::ui::icon(IconName::Folder)
                                    .size(px(13.))
                                    .text_color(muted),
                            )
                            .child(i18n_db::ROW_MENU_MOVE_FOLDER.get()),
                    )
                    .child(
                        div()
                            .my(SPACING.inline_tight)
                            .h(px(1.))
                            .bg(palette.subtle_divider()),
                    )
                    .child(
                        div()
                            .id("db-row-act-delete")
                            .h(px(26.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(danger)
                            .hover(move |s| s.bg(palette.danger_surface()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_overlay(None, cx);
                                cx.emit(DatabaseEvent::DeleteFiles {
                                    paths: vec![p_delete.clone()],
                                });
                            }))
                            .child(
                                crate::ui::icon(IconName::Trash)
                                    .size(px(13.))
                                    .text_color(danger),
                            )
                            .child(i18n_db::ROW_MENU_DELETE.get()),
                    );

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }
}
