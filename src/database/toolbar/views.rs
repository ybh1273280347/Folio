//! Anchored overlays for multi-view creation/management, Board lane menus, and card file rename.

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::input::Input,
    prelude::FluentBuilder,
    *,
};

use crate::{
    database::{
        cell_editor::tag_color_swatches,
        model::{ColumnKey, ViewKind},
        pane::{ActiveOverlay, DatabasePane, DbType},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, SPACING, popover_card},
};

impl DatabasePane {
    pub(super) fn render_add_view_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);

        let option_row = |id: &'static str,
                          icon: IconName,
                          title: &'static str,
                          desc: &'static str,
                          kind: ViewKind,
                          cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(SPACING.inset_compact)
                .py(SPACING.stack_tight)
                .rounded(RADIUS.chip)
                .flex()
                .items_start()
                .gap(SPACING.inline)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.create_view(kind, cx);
                }))
                .child(
                    div()
                        .mt(px(2.))
                        .size(px(24.))
                        .flex_shrink_0()
                        .rounded(RADIUS.chip)
                        .bg(palette.accent_alpha(0.10))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::ui::icon(icon).size(px(13.)).text_color(accent)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(db_type.header))
                                .font_medium()
                                .text_color(text_color)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(db_type.meta))
                                .text_color(muted)
                                .child(desc),
                        ),
                )
        };

        let card = popover_card("db-add-view-popover")
            .w(px(252.))
            .p(SPACING.inset_compact)
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .child(option_row(
                "db-add-view-table",
                IconName::Table2,
                i18n_db::VIEW_KIND_TABLE.get(),
                i18n_db::VIEW_ADD_TABLE_DESC.get(),
                ViewKind::Table,
                cx,
            ))
            .child(option_row(
                "db-add-view-board",
                IconName::Columns2,
                i18n_db::VIEW_KIND_BOARD.get(),
                i18n_db::VIEW_ADD_BOARD_DESC.get(),
                ViewKind::Board,
                cx,
            ));

        Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    pub(super) fn render_view_menu_overlay(
        &mut self,
        view_id: String,
        renaming: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let danger = gpui_kit::rgb(palette.danger);
        let divider = palette.divider();

        let view = self.document.view(&view_id)?.clone();

        if renaming {
            let vid = view_id.clone();
            let card = popover_card("db-view-rename-popover")
                .w(px(236.))
                .p(SPACING.inset_compact)
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .child(div().flex_1().min_w_0().child(Input::new(&self.view_rename_input)))
                .child(
                    div()
                        .id("db-view-rename-ok")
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
                            let val = this.view_rename_input.read(cx).value().trim().to_owned();
                            this.rename_view(&vid, &val, Some(window), cx);
                        }))
                        .child(i18n_db::BTN_CONFIRM.get()),
                );
            return Some(self.attach_dismiss_outside(card, cx).into_any_element());
        }

        let is_default = self.document.active_view_id.as_deref() == Some(view_id.as_str());
        let can_delete = self.document.views.len() > 1;
        let vid_rename = view_id.clone();
        let cur_name = view.name.clone();
        let vid_dup = view_id.clone();
        let vid_default = view_id.clone();
        let vid_del = view_id;

        let card = popover_card("db-view-menu-popover")
            .w(px(196.))
            .p(SPACING.inset_compact)
            .flex()
            .flex_col()
            .gap(SPACING.none)
            .child(
                div()
                    .id("db-view-act-rename")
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
                        this.overlay = ActiveOverlay::ViewMenu {
                            view_id: vid_rename.clone(),
                            renaming: true,
                        };
                        this.view_rename_input.update(cx, |input, cx| {
                            input.set_value(cur_name.clone(), window, cx);
                            input.focus(window, cx);
                        });
                        cx.notify();
                    }))
                    .child(
                        crate::ui::icon(IconName::PencilLine)
                            .size(px(13.))
                            .text_color(muted),
                    )
                    .child(i18n_db::VIEW_MENU_RENAME.get()),
            )
            .child(self.menu_action_row(
                "db-view-act-dup",
                IconName::Copy,
                i18n_db::VIEW_MENU_DUPLICATE.get(),
                db_type.header,
                move |this, cx| {
                    this.duplicate_view(&vid_dup, cx);
                },
                cx,
            ))
            .child(
                div()
                    .id("db-view-act-default")
                    .h(px(26.))
                    .px(SPACING.inset_compact)
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .when(!is_default, |d| {
                        d.cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_default_view(&vid_default, cx);
                            }))
                    })
                    .text_size(px(db_type.header))
                    .text_color(if is_default { muted } else { text_color })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                crate::ui::icon(IconName::Pin)
                                    .size(px(13.))
                                    .text_color(if is_default { accent } else { muted }),
                            )
                            .child(if is_default {
                                i18n_db::VIEW_MENU_IS_DEFAULT.get()
                            } else {
                                i18n_db::VIEW_MENU_SET_DEFAULT.get()
                            }),
                    )
                    .when(is_default, |d| {
                        d.child(
                            crate::ui::icon(IconName::Check)
                                .size(px(12.5))
                                .text_color(accent),
                        )
                    }),
            )
            .when(can_delete, |menu| {
                menu.child(div().my(SPACING.inline_tight).h(px(1.)).bg(divider))
                    .child(
                        div()
                            .id("db-view-act-delete")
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
                                this.delete_view(&vid_del, cx);
                            }))
                            .child(
                                crate::ui::icon(IconName::Trash)
                                    .size(px(13.))
                                    .text_color(danger),
                            )
                            .child(i18n_db::VIEW_MENU_DELETE.get()),
                    )
            });

        Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    pub(super) fn render_board_lane_menu_overlay(
        &mut self,
        lane_key: String,
        option_value: Option<String>,
        renaming: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let dark = palette.is_dark();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let danger = gpui_kit::rgb(palette.danger);
        let divider = palette.divider();

        if renaming && let Some(old_val) = option_value.clone() {
            let card = popover_card("db-lane-rename-popover")
                .w(px(236.))
                .p(SPACING.inset_compact)
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .child(div().flex_1().min_w_0().child(Input::new(&self.rename_input)))
                .child(
                    div()
                        .id("db-lane-rename-ok")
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
                            let val = this.rename_input.read(cx).value().trim().to_owned();
                            this.rename_board_lane_option(&old_val, &val, window, cx);
                        }))
                        .child(i18n_db::BTN_CONFIRM.get()),
                );
            return Some(self.attach_dismiss_outside(card, cx).into_any_element());
        }

        let prop_key = match self
            .current_view()
            .board_config()
            .and_then(|c| c.group_by.as_ref())
        {
            Some(ColumnKey::Property(k)) => Some(k.clone()),
            _ => None,
        };
        let current_color = prop_key
            .as_deref()
            .and_then(|k| self.document.property_schema(k))
            .and_then(|s| {
                option_value
                    .as_deref()
                    .and_then(|v| s.option_color(v))
            })
            .unwrap_or(0);

        let collapse_key = lane_key.clone();
        let hide_key = lane_key.clone();
        let mut card = popover_card("db-lane-menu-popover")
            .w(px(208.))
            .p(SPACING.inset_compact)
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .child(self.menu_action_row(
                "db-lane-act-collapse",
                IconName::ChevronLeft,
                i18n_db::BOARD_LANE_COLLAPSE.get(),
                db_type.header,
                move |this, cx| {
                    this.toggle_board_lane_collapsed(&collapse_key, cx);
                    this.close_overlay(None, cx);
                },
                cx,
            ))
            .child(self.menu_action_row(
                "db-lane-act-hide",
                IconName::EyeOff,
                i18n_db::BOARD_LANE_HIDE.get(),
                db_type.header,
                move |this, cx| {
                    this.hide_board_lane(&hide_key, cx);
                    this.close_overlay(None, cx);
                },
                cx,
            ));

        if let (Some(prop_key), Some(opt_val)) = (prop_key, option_value) {
            let opt_for_color = opt_val.clone();
            let prop_for_color = prop_key.clone();
            let opt_for_rename = opt_val.clone();
            let lane_for_rename = lane_key.clone();
            let opt_for_del = opt_val;
            let prop_for_del = prop_key;

            card = card
                .child(div().h(px(1.)).bg(divider))
                .child(
                    div()
                        .px(SPACING.inset_compact)
                        .text_size(px(db_type.meta))
                        .text_color(muted)
                        .child(i18n_db::BOARD_OPTION_COLOR.get()),
                )
                .child(tag_color_swatches(
                    "db-lane-color",
                    current_color,
                    dark,
                    move |this, slot, cx| {
                        this.set_schema_option_color(&prop_for_color, &opt_for_color, slot, cx);
                    },
                    cx,
                ))
                .child(
                    div()
                        .id("db-lane-act-rename")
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
                            this.overlay = ActiveOverlay::BoardLaneMenu {
                                lane_key: lane_for_rename.clone(),
                                option_value: Some(opt_for_rename.clone()),
                                renaming: true,
                            };
                            this.rename_input.update(cx, |input, cx| {
                                input.set_value(opt_for_rename.clone(), window, cx);
                                input.focus(window, cx);
                            });
                            cx.notify();
                        }))
                        .child(
                            crate::ui::icon(IconName::PencilLine)
                                .size(px(13.))
                                .text_color(muted),
                        )
                        .child(i18n_db::BOARD_RENAME_OPTION.get()),
                )
                .child(
                    div()
                        .id("db-lane-act-delete")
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
                            this.delete_schema_option(&prop_for_del, &opt_for_del, cx);
                            this.close_overlay(None, cx);
                        }))
                        .child(
                            crate::ui::icon(IconName::Trash)
                                .size(px(13.))
                                .text_color(danger),
                        )
                        .child(i18n_db::OPT_DELETE.get()),
                );
        }

        Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    pub(super) fn render_board_add_lane_overlay(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let accent = gpui_kit::rgb(palette.accent);
        let card = popover_card("db-board-add-lane-popover")
            .w(px(240.))
            .p(SPACING.inset_compact)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.board_add_option_input)),
            )
            .child(
                div()
                    .id("db-board-add-lane-ok")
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
                    .on_click(cx.listener(|this, _, window, cx| {
                        let raw = this
                            .board_add_option_input
                            .read(cx)
                            .value()
                            .trim()
                            .to_owned();
                        this.add_board_lane_option(&raw, cx);
                        this.board_add_option_input
                            .update(cx, |i, cx| i.set_value(String::new(), window, cx));
                    }))
                    .child(i18n_db::BTN_CREATE.get()),
            );
        Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    pub(super) fn render_rename_file_overlay(
        &mut self,
        path: String,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let accent = gpui_kit::rgb(palette.accent);
        let card = popover_card("db-file-rename-popover")
            .w(px(252.))
            .p(SPACING.inset_compact)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(div().flex_1().min_w_0().child(Input::new(&self.rename_input)))
            .child(
                div()
                    .id("db-file-rename-ok")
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
                        let val = this.rename_input.read(cx).value().trim().to_owned();
                        this.commit_overlay_file_rename(&path, &val, window, cx);
                    }))
                    .child(i18n_db::BTN_CONFIRM.get()),
            );
        Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }
}
