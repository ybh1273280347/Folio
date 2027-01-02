//! Configure the automatic scope or manual tracking list of a `.base` view.

use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    prelude::FluentBuilder,
    *,
};

use crate::{
    database::{
        model::BaseSourceMode,
        pane::{DatabaseEvent, DatabasePane, DbType},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, SPACING, popover_card},
};

impl DatabasePane {
    pub(super) fn render_source_config_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let danger = gpui_kit::rgb(palette.danger);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let subtle_border = palette.subtle_border();

        let is_manual = self.document.source.is_manual();
        let current_folder = self.document.source.folder.clone();
        let include_subfolders = self.document.source.include_subfolders;
        let current_rows_count = self.matched_rows.filtered_rows();
        let missing = &self.missing_files;

        let mode_card = |id: &'static str,
                         title: &'static str,
                         sub: &'static str,
                         icon_name: IconName,
                         active: bool,
                         target_mode: BaseSourceMode,
                         cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .px(SPACING.inset)
                .py(px(10.))
                .rounded(RADIUS.control)
                .border_1()
                .border_color(if active { accent } else { subtle_border })
                .bg(if active {
                    palette.accent_alpha(0.09)
                } else {
                    palette.paper_surface()
                })
                .cursor_pointer()
                .when(!active, |d| d.hover(move |s| s.bg(hover_bg)))
                .flex()
                .flex_col()
                .gap(px(3.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_source_mode(target_mode, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .text_size(px(db_type.header))
                        .font_semibold()
                        .text_color(if active { accent } else { text_color })
                        .child(
                            crate::ui::icon(icon_name)
                                .size(px(13.))
                                .text_color(if active { accent } else { muted }),
                        )
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(db_type.meta))
                        .text_color(muted)
                        .child(sub),
                )
        };

        let mut card = popover_card("db-source-popover")
            .w(px(328.))
            .p(SPACING.inset)
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex()
                    .items_stretch()
                    .gap(SPACING.inline)
                    .child(mode_card(
                        "db-source-mode-manual",
                        i18n_db::SOURCE_MODE_MANUAL.get(),
                        i18n_db::SOURCE_MANUAL_SUB.get(),
                        IconName::ListTodo,
                        is_manual,
                        BaseSourceMode::Manual,
                        cx,
                    ))
                    .child(mode_card(
                        "db-source-mode-auto",
                        i18n_db::SOURCE_MODE_AUTO.get(),
                        i18n_db::SOURCE_AUTO_SUB.get(),
                        IconName::Folder,
                        !is_manual,
                        BaseSourceMode::Auto,
                        cx,
                    )),
            );

        if is_manual {
            if !missing.is_empty() {
                let missing_count = missing.len();
                card = card
                    .child(div().h(px(1.)).bg(palette.subtle_divider()))
                    .child(
                        div()
                            .id("db-source-prune-missing")
                            .h(px(30.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .bg(palette.danger_surface())
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(danger)
                            .hover(|s| s.opacity(0.9))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(DatabaseEvent::PruneMissingFiles(this.missing_files.clone()));
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(div().size(px(6.)).rounded_full().bg(danger))
                                    .child(i18n_db::missing_files_prune_label(missing_count)),
                            )
                            .child(crate::ui::icon(IconName::Close).size(px(12.)).text_color(danger)),
                    );
            }
        } else {
            let mut folders: Vec<String> = self.project_folders.clone();
            if let Some(cur) = &current_folder
                && !folders.iter().any(|f| f.eq_ignore_ascii_case(cur))
            {
                folders.push(cur.clone());
            }
            folders.sort();
            folders.dedup();

            let mut folder_list = div()
                .id("db-source-folder-list")
                .max_h(px(184.))
                .overflow_y_scroll()
                .track_scroll(&self.source_folder_scroll)
                .flex()
                .flex_col()
                .gap(px(2.));

            let root_selected = current_folder.is_none();
            folder_list = folder_list.child(
                div()
                    .id("db-source-folder-root")
                    .h(px(30.))
                    .px(SPACING.inset_compact)
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .text_size(px(db_type.header))
                    .text_color(if root_selected { accent } else { text_color })
                    .when(root_selected, |d| d.bg(palette.accent_alpha(0.08)))
                    .when(!root_selected, |d| d.hover(move |s| s.bg(hover_bg)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_source_folder(None, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                crate::ui::icon(IconName::Folder)
                                    .size(px(13.))
                                    .text_color(if root_selected { accent } else { muted }),
                            )
                            .child(i18n_db::SOURCE_ALL_PROJECT.get()),
                    )
                    .when(root_selected, |d| {
                        d.child(crate::ui::icon(IconName::Check).size(px(13.)).text_color(accent))
                    }),
            );

            for (ix, folder) in folders.into_iter().enumerate() {
                let selected = current_folder
                    .as_deref()
                    .is_some_and(|cur| cur.eq_ignore_ascii_case(&folder));
                let target = folder.clone();
                folder_list = folder_list.child(
                    div()
                        .id(SharedString::from(format!("db-source-folder-{ix}")))
                        .h(px(30.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .cursor_pointer()
                        .text_size(px(db_type.header))
                        .text_color(if selected { accent } else { text_color })
                        .when(selected, |d| d.bg(palette.accent_alpha(0.08)))
                        .when(!selected, |d| d.hover(move |s| s.bg(hover_bg)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_source_folder(Some(target.clone()), cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    crate::ui::icon(IconName::Folder)
                                        .size(px(13.))
                                        .flex_shrink_0()
                                        .text_color(if selected { accent } else { muted }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(folder),
                                ),
                        )
                        .when(selected, |d| {
                            d.child(
                                crate::ui::icon(IconName::Check)
                                    .size(px(13.))
                                    .flex_shrink_0()
                                    .text_color(accent),
                            )
                        }),
                );
            }

            card = card
                .child(div().h(px(1.)).bg(palette.subtle_divider()))
                .child(crate::ui::scroll_with_bar(
                    folder_list,
                    &self.source_folder_scroll,
                    true,
                ))
                .child(
                    div()
                        .id("db-source-subfolders")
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
                            cx.stop_propagation();
                            this.toggle_include_subfolders(cx);
                        }))
                        .child(i18n_db::SOURCE_INCLUDE_SUBFOLDERS.get())
                        .child(
                            div()
                                .size(px(15.))
                                .rounded(px(3.5))
                                .border_1()
                                .border_color(if include_subfolders {
                                    accent
                                } else {
                                    subtle_border
                                })
                                .when(include_subfolders, |d| d.bg(accent))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(include_subfolders, |d| {
                                    d.child(
                                        crate::ui::icon(IconName::Check)
                                            .size(px(10.5))
                                            .text_color(gpui_kit::rgb(palette.on_accent)),
                                    )
                                }),
                        ),
                );

            if self.rows_current && current_rows_count > 0 {
                card = card
                    .child(div().h(px(1.)).bg(palette.subtle_divider()))
                    .child(
                        div()
                            .id("db-source-convert-manual")
                            .h(px(30.))
                            .px(SPACING.inset)
                            .rounded(RADIUS.control)
                            .bg(palette.accent_alpha(0.11))
                            .border_1()
                            .border_color(palette.accent_alpha(0.20))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .font_medium()
                            .text_color(accent)
                            .hover(move |s| s.bg(palette.accent_alpha(0.17)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.convert_auto_to_manual(cx);
                                this.close_overlay(None, cx);
                            }))
                            .child(i18n_db::convert_to_manual_label(current_rows_count)),
                    );
            }
        }

        Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }
}
