//! Anchored overlays for configuring `.base` data source (Auto scope vs Manual list)
//! and picking workspace files to track in a manual database.

use std::collections::BTreeMap;

use folio_ui::DropdownSearchField;
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    prelude::FluentBuilder,
    *,
};

use crate::{
    database::{
        model::BaseSourceMode,
        pane::{DatabasePane, DbType},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{FolioTooltipExt, RADIUS, SPACING, popover_card},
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
        let current_rows_count = self.query_result.filtered_rows;
        let missing = self.document.source.missing_files(&self.rows);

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
                                this.prune_missing_tracked_files(cx);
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

            if current_rows_count > 0 {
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

    pub(super) fn render_add_files_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let hover_bg = gpui_kit::rgb(palette.hover);

        let query = self
            .file_picker_search_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();

        // Group matching files by folder so long folder paths appear once per group
        // instead of repeating on every row and squeezing out filenames.
        let mut grouped: BTreeMap<String, Vec<(usize, bool)>> = BTreeMap::new();
        for (idx, row) in self.rows.iter().enumerate() {
            if !query.is_empty()
                && !row.title.to_lowercase().contains(&query)
                && !row.path.to_lowercase().contains(&query)
                && !row.folder.to_lowercase().contains(&query)
                && !row.tags.iter().any(|t| t.to_lowercase().contains(&query))
            {
                continue;
            }
            let already = self.document.source.contains_file(&row.path);
            grouped.entry(row.folder.clone()).or_default().push((idx, already));
        }

        for items in grouped.values_mut() {
            items.sort_by(|(idx_a, tracked_a), (idx_b, tracked_b)| {
                tracked_a
                    .cmp(tracked_b)
                    .then_with(|| {
                        self.rows[*idx_a]
                            .title
                            .to_lowercase()
                            .cmp(&self.rows[*idx_b].title.to_lowercase())
                    })
                    .then_with(|| {
                        self.rows[*idx_a]
                            .path
                            .to_lowercase()
                            .cmp(&self.rows[*idx_b].path.to_lowercase())
                    })
            });
        }

        let selected_count = self.file_picker_selected.len();
        let has_subfolders = grouped.keys().any(|folder| !folder.is_empty());

        let mut list = div()
            .id("db-file-picker-list")
            .max_h(px(300.))
            .overflow_y_scroll()
            .track_scroll(&self.file_picker_scroll)
            .flex()
            .flex_col()
            .gap(px(2.));

        if grouped.is_empty() {
            list = list.child(
                div()
                    .py(SPACING.group)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(db_type.meta))
                    .text_color(muted)
                    .child(i18n_db::PICKER_EMPTY.get()),
            );
        } else {
            let mut rendered = 0usize;
            let mut group_idx = 0usize;
            for (folder, items) in grouped {
                if rendered >= 240 {
                    break;
                }
                if !folder.is_empty() || has_subfolders {
                    let group_label = if folder.is_empty() {
                        i18n_db::QF_ROOT_FOLDER.get().to_owned()
                    } else {
                        folder.replace('/', " / ")
                    };
                    list = list.child(
                        div()
                            .when(group_idx > 0, |d| d.mt(SPACING.stack_tight))
                            .px(SPACING.inset_compact)
                            .pt(px(2.))
                            .pb(px(3.))
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .text_size(px(11.))
                            .text_color(muted.opacity(0.82))
                            .child(
                                crate::ui::icon(IconName::Folder)
                                    .size(px(11.5))
                                    .flex_shrink_0()
                                    .text_color(muted.opacity(0.70)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(group_label),
                            ),
                    );
                }
                group_idx += 1;

                for (row_idx, already_tracked) in items {
                    if rendered >= 240 {
                        break;
                    }
                    rendered += 1;
                    let row = &self.rows[row_idx];
                    let path = row.path.clone();
                    let tooltip_path = path.clone();
                    let is_picked = !already_tracked && self.file_picker_selected.contains(&path);

                    let mut item = div()
                        .id(SharedString::from(format!("db-pick-row-{row_idx}")))
                        .h(px(32.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .when(already_tracked, |d| d.opacity(0.46))
                        .when(!already_tracked, |d| {
                            d.cursor_pointer()
                                .when(is_picked, |d| d.bg(palette.accent_alpha(0.10)))
                                .when(!is_picked, |d| d.hover(move |s| s.bg(hover_bg)))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .child(crate::ui::file_icon(&row.path, false, false)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .text_size(px(db_type.body))
                                        .when(is_picked, |d| d.font_medium().text_color(accent))
                                        .when(!is_picked, |d| d.text_color(text_color))
                                        .child(row.title.clone()),
                                ),
                        )
                        .when(is_picked, |d| {
                            d.child(
                                crate::ui::icon(IconName::Check)
                                    .size(px(13.5))
                                    .flex_shrink_0()
                                    .text_color(accent),
                            )
                        })
                        .when(already_tracked, |d| {
                            d.child(
                                crate::ui::icon(IconName::Check)
                                    .size(px(12.5))
                                    .flex_shrink_0()
                                    .text_color(muted),
                            )
                        })
                        .folio_tooltip("db-picker", tooltip_path);

                    if !already_tracked {
                        item = item.on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !this.file_picker_selected.remove(&path) {
                                this.file_picker_selected.insert(path.clone());
                            }
                            cx.notify();
                        }));
                    }

                    list = list.child(item);
                }
            }
        }

        let card = popover_card("db-file-picker-popover")
            .w(px(416.))
            .p(SPACING.inset)
            .flex()
            .flex_col()
            .gap(SPACING.stack_tight)
            .child(DropdownSearchField::new(&self.file_picker_search_input))
            .child(crate::ui::scroll_with_bar(
                list,
                &self.file_picker_scroll,
                true,
            ))
            .when(selected_count > 0, |card| {
                card.child(
                    div()
                        .pt(SPACING.inline)
                        .border_t_1()
                        .border_color(palette.subtle_divider())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .child(
                            div()
                                .text_size(px(db_type.meta))
                                .text_color(muted)
                                .child(i18n_db::selected_count(selected_count)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .child(
                                    div()
                                        .id("db-picker-cancel")
                                        .h(px(26.))
                                        .px(SPACING.inset)
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .text_size(px(db_type.meta))
                                        .text_color(muted)
                                        .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.close_overlay(Some(window), cx);
                                        }))
                                        .child(i18n_db::BTN_CANCEL.get()),
                                )
                                .child(
                                    div()
                                        .id("db-picker-confirm")
                                        .h(px(26.))
                                        .px(SPACING.inset)
                                        .rounded(RADIUS.control)
                                        .bg(accent)
                                        .flex()
                                        .items_center()
                                        .cursor_pointer()
                                        .text_size(px(db_type.meta))
                                        .font_medium()
                                        .text_color(gpui_kit::rgb(palette.on_accent))
                                        .hover(|s| s.opacity(0.9))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            let picked: Vec<String> =
                                                std::mem::take(&mut this.file_picker_selected)
                                                    .into_iter()
                                                    .collect();
                                            this.add_tracked_files(picked, cx);
                                            this.close_overlay(Some(window), cx);
                                        }))
                                        .child(i18n_db::picker_add_confirm(selected_count)),
                                ),
                        ),
                )
            });

        Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }
}
