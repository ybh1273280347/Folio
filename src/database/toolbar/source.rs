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
        pane::{DatabasePane, DbType, DropdownItem},
    },
    files::FileKind,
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
        let chip_idle_bg = gpui_kit::rgb(palette.hover);
        let chip_active_bg = palette.accent_alpha(0.12);

        let query = self
            .file_picker_search_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();

        let folder_matches = |row_folder: &str, filter: &str| -> bool {
            if filter.is_empty() {
                row_folder.is_empty()
            } else if cfg!(windows) {
                row_folder.eq_ignore_ascii_case(filter)
                    || (row_folder.len() > filter.len()
                        && row_folder.as_bytes().get(filter.len()) == Some(&b'/')
                        && row_folder
                            .get(..filter.len())
                            .is_some_and(|head| head.eq_ignore_ascii_case(filter)))
            } else {
                row_folder == filter
                    || (row_folder.len() > filter.len()
                        && row_folder.as_bytes().get(filter.len()) == Some(&b'/')
                        && row_folder.starts_with(filter))
            }
        };

        // Gather available filter facets from all rows so active filters never hide alternatives.
        let mut root_count = 0usize;
        let mut folder_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut kind_counts: BTreeMap<FileKind, usize> = BTreeMap::new();
        for row in self.rows.iter() {
            *kind_counts.entry(row.kind).or_insert(0) += 1;
            if row.folder.is_empty() {
                root_count += 1;
            } else {
                let mut prefix = String::new();
                for seg in row.folder.split('/').filter(|s| !s.is_empty()) {
                    if !prefix.is_empty() {
                        prefix.push('/');
                    }
                    prefix.push_str(seg);
                    *folder_counts.entry(prefix.clone()).or_insert(0) += 1;
                }
            }
        }
        let has_folder_facets = !folder_counts.is_empty();
        let has_kind_facets = kind_counts.len() > 1;
        let has_tag_facets = !self.tags.is_empty();

        // Group matching files by folder so long folder paths appear once per group
        // instead of repeating on every row and squeezing out filenames.
        let mut grouped: BTreeMap<String, Vec<(usize, bool)>> = BTreeMap::new();
        let mut visible_untracked: Vec<String> = Vec::new();
        for (idx, row) in self.rows.iter().enumerate() {
            if let Some(folder_filter) = self.file_picker_folder_filter.as_deref()
                && !folder_matches(&row.folder, folder_filter)
            {
                continue;
            }
            if !self.file_picker_kind_filters.is_empty()
                && !self.file_picker_kind_filters.contains(&row.kind)
            {
                continue;
            }
            if !self.file_picker_tag_filters.is_empty()
                && !self.file_picker_tag_filters.iter().any(|wanted| {
                    row.tags.iter().any(|t| t.eq_ignore_ascii_case(wanted))
                })
            {
                continue;
            }
            if !query.is_empty()
                && !row.title.to_lowercase().contains(&query)
                && !row.path.to_lowercase().contains(&query)
                && !row.folder.to_lowercase().contains(&query)
                && !row.tags.iter().any(|t| t.to_lowercase().contains(&query))
            {
                continue;
            }
            let already = self.document.source.contains_file(&row.path);
            if !already {
                visible_untracked.push(row.path.clone());
            }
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
        let has_active_filters = self.file_picker_folder_filter.is_some()
            || !self.file_picker_kind_filters.is_empty()
            || !self.file_picker_tag_filters.is_empty();
        let all_visible_selected = !visible_untracked.is_empty()
            && visible_untracked
                .iter()
                .all(|p| self.file_picker_selected.contains(p));
        let has_subfolders = grouped.keys().any(|folder| !folder.is_empty());

        // Filter chip bar modeled after Trash popover's clean compact filter bar.
        let folder_chip = has_folder_facets.then(|| {
            let active = self.file_picker_folder_filter.is_some();
            let label = match self.file_picker_folder_filter.as_deref() {
                None => i18n_db::PICKER_FILTER_FOLDER.get().to_owned(),
                Some("") => i18n_db::QF_ROOT_FOLDER.get().to_owned(),
                Some(f) => f.rsplit('/').next().unwrap_or(f).to_owned(),
            };
            let folder_entries: Vec<(Option<String>, String)> = {
                let mut v = vec![(None, i18n_db::PICKER_FILTER_ALL_FOLDERS.get().to_owned())];
                if root_count > 0 {
                    v.push((
                        Some(String::new()),
                        format!("{} ({root_count})", i18n_db::QF_ROOT_FOLDER.get()),
                    ));
                }
                for (folder, count) in &folder_counts {
                    v.push((Some(folder.clone()), format!("{folder} ({count})")));
                }
                v
            };
            let current_filter = self.file_picker_folder_filter.clone();
            div()
                .id("db-pick-filter-folder")
                .relative()
                .h(px(24.))
                .max_w(px(142.))
                .px(px(7.))
                .rounded(RADIUS.chip)
                .bg(if active { chip_active_bg } else { chip_idle_bg })
                .text_color(if active { accent } else { text_color })
                .text_size(px(db_type.meta))
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .cursor_pointer()
                .hover(move |s| {
                    s.bg(if active {
                        palette.accent_alpha(0.18)
                    } else {
                        gpui_kit::rgb(palette.pressed)
                    })
                })
                .child(self.anchor_marker("db-pick-filter-folder"))
                .child(
                    crate::ui::icon(IconName::Folder)
                        .size(px(11.5))
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(label),
                )
                .child(
                    crate::ui::icon(IconName::ChevronDown)
                        .size(px(10.))
                        .flex_shrink_0()
                        .opacity(0.75),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let items: Vec<DropdownItem> = folder_entries
                        .iter()
                        .map(|(key, text)| DropdownItem {
                            label: text.clone(),
                            icon: Some(IconName::Folder),
                            pill_color: None,
                            pill_prefix: None,
                            checked: *key == current_filter,
                        })
                        .collect();
                    let keys: Vec<Option<String>> =
                        folder_entries.iter().map(|(k, _)| k.clone()).collect();
                    this.open_dropdown_from_anchor(
                        "db-pick-filter-folder",
                        210.0,
                        false,
                        items,
                        move |this, idx, _, _| {
                            if let Some(target) = keys.get(idx) {
                                this.file_picker_folder_filter = target.clone();
                            }
                        },
                        cx,
                    );
                }))
        });

        let kind_chip = has_kind_facets.then(|| {
            let active = !self.file_picker_kind_filters.is_empty();
            let label = if self.file_picker_kind_filters.is_empty() {
                i18n_db::PICKER_FILTER_KIND.get().to_owned()
            } else if self.file_picker_kind_filters.len() == 1 {
                let only = *self.file_picker_kind_filters.iter().next().expect("one kind");
                i18n_db::picker_kind_label(only).to_owned()
            } else {
                format!(
                    "{} · {}",
                    i18n_db::PICKER_FILTER_KIND.get(),
                    self.file_picker_kind_filters.len()
                )
            };
            let kind_entries: Vec<(Option<FileKind>, String)> = {
                let mut v = vec![(None, i18n_db::PICKER_FILTER_ALL_KINDS.get().to_owned())];
                for (&kind, &count) in &kind_counts {
                    v.push((
                        Some(kind),
                        format!("{} ({count})", i18n_db::picker_kind_label(kind)),
                    ));
                }
                v
            };
            let active_kinds = self.file_picker_kind_filters.clone();
            div()
                .id("db-pick-filter-kind")
                .relative()
                .h(px(24.))
                .px(px(7.))
                .rounded(RADIUS.chip)
                .bg(if active { chip_active_bg } else { chip_idle_bg })
                .text_color(if active { accent } else { text_color })
                .text_size(px(db_type.meta))
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .cursor_pointer()
                .hover(move |s| {
                    s.bg(if active {
                        palette.accent_alpha(0.18)
                    } else {
                        gpui_kit::rgb(palette.pressed)
                    })
                })
                .child(self.anchor_marker("db-pick-filter-kind"))
                .child(
                    crate::ui::icon(IconName::FileText)
                        .size(px(11.5))
                        .flex_shrink_0(),
                )
                .child(label)
                .child(
                    crate::ui::icon(IconName::ChevronDown)
                        .size(px(10.))
                        .flex_shrink_0()
                        .opacity(0.75),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let items: Vec<DropdownItem> = kind_entries
                        .iter()
                        .map(|(k, text)| DropdownItem {
                            label: text.clone(),
                            icon: None,
                            pill_color: None,
                            pill_prefix: None,
                            checked: match k {
                                None => active_kinds.is_empty(),
                                Some(kind) => active_kinds.contains(kind),
                            },
                        })
                        .collect();
                    let keys: Vec<Option<FileKind>> =
                        kind_entries.iter().map(|(k, _)| *k).collect();
                    this.open_dropdown_from_anchor(
                        "db-pick-filter-kind",
                        168.0,
                        true,
                        items,
                        move |this, idx, _, _| {
                            let Some(choice) = keys.get(idx) else {
                                return;
                            };
                            match choice {
                                None => this.file_picker_kind_filters.clear(),
                                Some(kind) => {
                                    if !this.file_picker_kind_filters.remove(kind) {
                                        this.file_picker_kind_filters.insert(*kind);
                                    }
                                }
                            }
                            if let Some(drop) = &mut this.dropdown {
                                for (i, item) in drop.items.iter_mut().enumerate() {
                                    item.checked = match keys.get(i).copied().flatten() {
                                        None => this.file_picker_kind_filters.is_empty(),
                                        Some(k) => this.file_picker_kind_filters.contains(&k),
                                    };
                                }
                            }
                        },
                        cx,
                    );
                }))
        });

        let tag_chip = has_tag_facets.then(|| {
            let active = !self.file_picker_tag_filters.is_empty();
            let label = if self.file_picker_tag_filters.is_empty() {
                i18n_db::PICKER_FILTER_TAG.get().to_owned()
            } else if self.file_picker_tag_filters.len() == 1 {
                self.file_picker_tag_filters
                    .iter()
                    .next()
                    .cloned()
                    .unwrap_or_default()
            } else {
                format!(
                    "{} · {}",
                    i18n_db::PICKER_FILTER_TAG.get(),
                    self.file_picker_tag_filters.len()
                )
            };
            let tag_entries: Vec<(Option<String>, Option<u8>, String)> = {
                let mut v = vec![(None, None, i18n_db::PICKER_FILTER_ALL_TAGS.get().to_owned())];
                for tag in &self.tags {
                    v.push((Some(tag.name.clone()), Some(tag.color), tag.name.clone()));
                }
                v
            };
            let active_tags = self.file_picker_tag_filters.clone();
            div()
                .id("db-pick-filter-tag")
                .relative()
                .h(px(24.))
                .max_w(px(120.))
                .px(px(7.))
                .rounded(RADIUS.chip)
                .bg(if active { chip_active_bg } else { chip_idle_bg })
                .text_color(if active { accent } else { text_color })
                .text_size(px(db_type.meta))
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .cursor_pointer()
                .hover(move |s| {
                    s.bg(if active {
                        palette.accent_alpha(0.18)
                    } else {
                        gpui_kit::rgb(palette.pressed)
                    })
                })
                .child(self.anchor_marker("db-pick-filter-tag"))
                .child(
                    crate::ui::icon(IconName::Tag)
                        .size(px(11.5))
                        .flex_shrink_0(),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(label),
                )
                .child(
                    crate::ui::icon(IconName::ChevronDown)
                        .size(px(10.))
                        .flex_shrink_0()
                        .opacity(0.75),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let items: Vec<DropdownItem> = tag_entries
                        .iter()
                        .map(|(name, color, text)| DropdownItem {
                            label: text.clone(),
                            icon: None,
                            pill_color: *color,
                            pill_prefix: color.map(|_| "#"),
                            checked: match name {
                                None => active_tags.is_empty(),
                                Some(n) => active_tags.contains(n),
                            },
                        })
                        .collect();
                    let keys: Vec<Option<String>> =
                        tag_entries.iter().map(|(n, _, _)| n.clone()).collect();
                    this.open_dropdown_from_anchor(
                        "db-pick-filter-tag",
                        176.0,
                        true,
                        items,
                        move |this, idx, _, _| {
                            let Some(choice) = keys.get(idx) else {
                                return;
                            };
                            match choice {
                                None => this.file_picker_tag_filters.clear(),
                                Some(tag_name) => {
                                    if !this.file_picker_tag_filters.remove(tag_name) {
                                        this.file_picker_tag_filters.insert(tag_name.clone());
                                    }
                                }
                            }
                            if let Some(drop) = &mut this.dropdown {
                                for (i, item) in drop.items.iter_mut().enumerate() {
                                    item.checked = match keys.get(i).and_then(|k| k.as_ref()) {
                                        None => this.file_picker_tag_filters.is_empty(),
                                        Some(t) => this.file_picker_tag_filters.contains(t),
                                    };
                                }
                            }
                        },
                        cx,
                    );
                }))
        });

        let show_filter_bar = has_folder_facets || has_kind_facets || has_tag_facets || !visible_untracked.is_empty();
        let select_all_targets = visible_untracked;
        let filter_bar = show_filter_bar.then(|| {
            let can_select_visible = !select_all_targets.is_empty();
            div()
                .pb(SPACING.inline)
                .border_b_1()
                .border_color(palette.subtle_divider())
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACING.inline)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .when_some(folder_chip, |row, chip| row.child(chip))
                        .when_some(kind_chip, |row, chip| row.child(chip))
                        .when_some(tag_chip, |row, chip| row.child(chip)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .when(has_active_filters, |actions| {
                            actions.child(
                                div()
                                    .id("db-pick-clear-filters")
                                    .size(px(24.))
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                    .folio_tooltip("db-picker", i18n_db::PICKER_CLEAR_FILTERS.get())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.file_picker_folder_filter = None;
                                        this.file_picker_kind_filters.clear();
                                        this.file_picker_tag_filters.clear();
                                        this.dropdown = None;
                                        cx.notify();
                                    }))
                                    .child(crate::ui::icon(IconName::Close).size(px(12.))),
                            )
                        })
                        .when(can_select_visible, |actions| {
                            let targets = select_all_targets.clone();
                            actions.child(
                                div()
                                    .id("db-pick-toggle-all")
                                    .size(px(24.))
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .when(all_visible_selected, |d| {
                                        d.bg(chip_active_bg).text_color(accent)
                                    })
                                    .when(!all_visible_selected, |d| {
                                        d.text_color(muted)
                                            .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                    })
                                    .folio_tooltip(
                                        "db-picker",
                                        if all_visible_selected {
                                            i18n_db::PICKER_DESELECT_VISIBLE.get()
                                        } else {
                                            i18n_db::PICKER_SELECT_VISIBLE.get()
                                        },
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if all_visible_selected {
                                            for p in &targets {
                                                this.file_picker_selected.remove(p);
                                            }
                                        } else {
                                            for p in &targets {
                                                this.file_picker_selected.insert(p.clone());
                                            }
                                        }
                                        cx.notify();
                                    }))
                                    .child(crate::ui::icon(IconName::ListTodo).size(px(13.5))),
                            )
                        }),
                )
        });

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
            .when_some(filter_bar, |card, bar| card.child(bar))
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
