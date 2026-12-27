//! Inline quick-filter section rendered inside the column header menu.

use std::collections::BTreeSet;

use folio_ui::DropdownSearchField;
use gpui::ScrollHandle;
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::input::Input,
    prelude::FluentBuilder,
    *,
};

use folio_properties::PropertyType;
use crate::{
    database::{
        cell_editor::render_colored_pill,
        model::{BuiltInColumn, ColumnKey},
        pane::{DatabasePane, DbType},
        query::{ColumnQuickFilter, DatePreset, MultiFilterMode, quick_filter_choices},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{FolioTooltipExt, RADIUS, SPACING},
};

impl DatabasePane {
    pub(crate) fn render_quick_filter_section(
        &mut self,
        col_key: &ColumnKey,
        db_type: DbType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let qf_enum_scroll = window
            .use_keyed_state(("db-qf-enum-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let qf_others_scroll = window
            .use_keyed_state(("db-qf-others-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let palette = active_palette();
        let dark = palette.is_dark();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let subtle_border = palette.subtle_border();

        let ty = self.document.column_type(col_key);
        let active_filter = self.quick_filters.get(col_key).cloned();
        let has_active = active_filter.is_some();

        let is_multi = matches!(col_key, ColumnKey::BuiltIn(BuiltInColumn::Tags))
            || ty == PropertyType::MultiSelect;
        let is_enum = matches!(
            col_key,
            ColumnKey::BuiltIn(BuiltInColumn::Kind | BuiltInColumn::Folder)
        ) || ty == PropertyType::Select;

        let checkbox_border = muted.opacity(0.45);
        let clear_col = col_key.clone();
        let mut header_row = div()
            .px(SPACING.inset_compact)
            .pb(SPACING.inline_tight)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(
                div()
                    .id("db-qf-icon")
                    .flex()
                    .items_center()
                    .folio_tooltip("db-toolbar", i18n_db::QF_TITLE.get())
                    .child(
                        crate::ui::icon(IconName::SlidersHorizontal)
                            .size(px(12.))
                            .text_color(muted),
                    ),
            );

        let mut left_mode_actions = div()
            .flex()
            .items_center()
            .gap(SPACING.inline);
        let mut right_actions = div()
            .ml_auto()
            .flex()
            .items_center()
            .gap(SPACING.inline);
        if is_multi {
            let mode_col = col_key.clone();
            let cur_mode = match &active_filter {
                Some(ColumnQuickFilter::Multi { mode, .. }) => *mode,
                _ => self
                    .quick_filter_multi_modes
                    .get(col_key)
                    .copied()
                    .unwrap_or(MultiFilterMode::All),
            };
            let mode_pill = |label: &'static str, target: MultiFilterMode, id: &'static str| {
                let selected = cur_mode == target;
                let mc = mode_col.clone();
                div()
                    .id(id)
                    .px(SPACING.inset_compact)
                    .py(SPACING.inline_tight)
                    .rounded(RADIUS.chip)
                    .cursor_pointer()
                    .text_size(px((db_type.meta - 1.0).max(10.0)))
                    .when(selected, |d| {
                        d.bg(palette.accent_alpha(0.14))
                            .text_color(accent)
                            .font_medium()
                    })
                    .when(!selected, |d| {
                        d.text_color(muted)
                            .hover(move |s| s.bg(hover_bg).text_color(text_color))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.quick_filter_multi_modes.insert(mc.clone(), target);
                        if let Some(ColumnQuickFilter::Multi {
                            values,
                            include_empty,
                            mode,
                        }) = this.quick_filters.get_mut(&mc)
                        {
                            *mode = target;
                            if target == MultiFilterMode::All
                                && *include_empty
                                && !values.is_empty()
                            {
                                *include_empty = false;
                            }
                            if this
                                .quick_filters
                                .get(&mc)
                                .is_some_and(ColumnQuickFilter::is_empty)
                            {
                                this.quick_filters.remove(&mc);
                            }
                            this.recompute_query();
                        }
                        cx.notify();
                    }))
                    .child(label)
            };
            left_mode_actions = left_mode_actions.child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .child(mode_pill(
                        i18n_db::QF_ALL_MODE.get(),
                        MultiFilterMode::All,
                        "db-qf-mode-all",
                    ))
                    .child(mode_pill(
                        i18n_db::QF_ANY_MODE.get(),
                        MultiFilterMode::Any,
                        "db-qf-mode-any",
                    )),
            );
        }

        if has_active {
            right_actions = right_actions.child(
                div()
                    .id("db-qf-clear-col")
                    .px(SPACING.inline_tight)
                    .rounded(RADIUS.chip)
                    .cursor_pointer()
                    .text_size(px(db_type.meta))
                    .text_color(accent)
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.quick_filters.remove(&clear_col);
                        this.quick_filter_text_input.update(cx, |input, cx| {
                            input.set_value(String::new(), window, cx);
                        });
                        this.quick_filter_min_input.update(cx, |input, cx| {
                            input.set_value(String::new(), window, cx);
                        });
                        this.quick_filter_max_input.update(cx, |input, cx| {
                            input.set_value(String::new(), window, cx);
                        });
                        this.recompute_query();
                        cx.notify();
                    }))
                    .child(i18n_db::QF_CLEAR.get()),
            );
        }
        header_row = header_row.child(left_mode_actions).child(right_actions);

        let mut container = div()
            .pt(SPACING.inline_tight)
            .px(SPACING.inline_tight)
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .child(header_row);

        if is_multi || is_enum {
            let choices = quick_filter_choices(&self.rows, &self.document, col_key, |tag| self.tag_color_for_name(tag));
            let (candidates, has_empty) = (choices.values, choices.has_empty);
            if candidates.len() > 8 {
                container = container.child(
                    div()
                        .px(SPACING.inline_tight)
                        .child(DropdownSearchField::new(&self.quick_filter_search_input)),
                );
            }
            let needle = self.quick_filter_search.trim().to_lowercase();
            let mut inner_list = div()
                .id("db-qf-enum-list")
                .max_h(px(280.))
                .overflow_y_scroll()
                .track_scroll(&qf_enum_scroll)
                .pr(px(10.))
                .flex()
                .flex_col()
                    .gap(SPACING.inline_tight);

            let (selected_vals, include_empty, cur_mode) = match &active_filter {
                Some(ColumnQuickFilter::Multi {
                    values,
                    include_empty,
                    mode,
                }) => (values.clone(), *include_empty, *mode),
                Some(ColumnQuickFilter::OneOf {
                    values,
                    include_empty,
                }) => (values.clone(), *include_empty, MultiFilterMode::Any),
                _ => (BTreeSet::new(), false, MultiFilterMode::All),
            };

            let is_kind_col = matches!(col_key, ColumnKey::BuiltIn(BuiltInColumn::Kind));
            let other_exts = choices.other_extensions;
            let prefix = matches!(col_key, ColumnKey::BuiltIn(BuiltInColumn::Tags)).then_some("#");
            for (idx, (raw_val, display_label, color)) in candidates.into_iter().enumerate() {
                let is_others_group = is_kind_col && raw_val == "others" && !other_exts.is_empty();
                let matched_sub_exts: Vec<String> = if is_others_group && !needle.is_empty() {
                    other_exts
                        .iter()
                        .filter(|e| e.to_lowercase().contains(&needle))
                        .cloned()
                        .collect()
                } else {
                    other_exts.clone()
                };
                if !needle.is_empty()
                    && !display_label.to_lowercase().contains(&needle)
                    && matched_sub_exts.is_empty()
                {
                    continue;
                }
                if is_others_group {
                    let all_others_checked = selected_vals.contains("others")
                        || (!other_exts.is_empty()
                            && other_exts.iter().all(|e| selected_vals.contains(e)));
                    let partial_others_checked = !all_others_checked
                        && other_exts.iter().any(|e| selected_vals.contains(e));
                    let expanded = self.quick_filter_others_expanded
                        || (!needle.is_empty() && !matched_sub_exts.is_empty());
                    let mut fold_progress = if expanded { 1.0_f32 } else { 0.0_f32 };
                    if needle.is_empty()
                        && let Some(fold) = &self.quick_filter_others_fold
                    {
                        let (p, moving) = fold.sample(std::time::Instant::now());
                        if moving && !cx.reduce_motion() {
                            fold_progress = p;
                            window.request_animation_frame();
                        } else {
                            self.quick_filter_others_fold = None;
                        }
                    }
                    let toggle_col = col_key.clone();
                    let all_exts_for_toggle = other_exts.clone();
                    inner_list = inner_list.child(
                        div()
                            .id(SharedString::from(format!("db-qf-opt-{idx}")))
                            .w_full()
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline_tight)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                let entry = this.quick_filters.entry(toggle_col.clone()).or_insert(
                                    ColumnQuickFilter::OneOf {
                                        values: BTreeSet::new(),
                                        include_empty: false,
                                    },
                                );
                                if let ColumnQuickFilter::OneOf { values, .. } = entry {
                                    let currently_all = values.contains("others")
                                        || (!all_exts_for_toggle.is_empty()
                                            && all_exts_for_toggle
                                                .iter()
                                                .all(|e| values.contains(e)));
                                    values.remove("others");
                                    for ext in &all_exts_for_toggle {
                                        values.remove(ext);
                                    }
                                    if !currently_all {
                                        values.insert("others".to_owned());
                                    }
                                }
                                if this
                                    .quick_filters
                                    .get(&toggle_col)
                                    .is_some_and(ColumnQuickFilter::is_empty)
                                {
                                    this.quick_filters.remove(&toggle_col);
                                }
                                this.recompute_query();
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(14.))
                                            .rounded(RADIUS.chip)
                                            .border_1()
                                            .border_color(
                                                if all_others_checked || partial_others_checked {
                                                    accent
                                                } else {
                                                    checkbox_border
                                                },
                                            )
                                            .bg(if all_others_checked {
                                                accent
                                            } else {
                                                palette.paper_surface()
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .when(all_others_checked, |d| {
                                                d.child(
                                                    crate::ui::icon(IconName::Check)
                                                        .size(px(10.))
                                                        .text_color(gpui_kit::rgb(
                                                            palette.on_accent,
                                                        )),
                                                )
                                            })
                                            .when(partial_others_checked, |d| {
                                                d.child(
                                                    div()
                                                        .w(px(7.))
                                                        .h(px(2.))
                                                        .rounded_full()
                                                        .bg(accent),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_size(px(db_type.header))
                                            .text_color(text_color)
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(display_label),
                                    ),
                            )
                            .child(
                                div()
                                    .id("db-qf-others-expand")
                                    .size(px(20.))
                                    .flex_shrink_0()
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        let opening = !this.quick_filter_others_expanded;
                                        this.quick_filter_others_expanded = opening;
                                        if !cx.reduce_motion() {
                                            let now = std::time::Instant::now();
                                            let from = this
                                                .quick_filter_others_fold
                                                .as_ref()
                                                .map_or(
                                                    if opening { 0.0 } else { 1.0 },
                                                    |f| f.sample(now).0,
                                                );
                                            this.quick_filter_others_fold =
                                                Some(crate::ui::FoldClip {
                                                    from,
                                                    opening,
                                                    started: now,
                                                });
                                        }
                                        cx.notify();
                                    }))
                                    .child(crate::ui::fold_chevron(
                                        fold_progress,
                                        px(12.),
                                        muted,
                                    )),
                            ),
                    );
                    if fold_progress > 0.0 && !matched_sub_exts.is_empty() {
                        let sub_count = matched_sub_exts.len();
                        let natural_h = (sub_count as f32) * 26.0
                            + ((sub_count - 1) as f32)
                                * f32::from(SPACING.inline_tight);
                        let target_h = natural_h.min(140.0);
                        let mut inner_sub_list = div()
                            .id("db-qf-others-sub-list")
                            .w_full()
                            .max_h(px(140.))
                            .overflow_y_scroll()
                            .track_scroll(&qf_others_scroll)
                            .pr(px(10.))
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight);
                        for (sub_idx, ext) in matched_sub_exts.into_iter().enumerate() {
                            let ext_checked = selected_vals.contains("others")
                                || selected_vals.contains(&ext);
                            let sub_col = col_key.clone();
                            let sub_ext = ext.clone();
                            let all_exts_for_split = other_exts.clone();
                            inner_sub_list = inner_sub_list.child(
                                div()
                                    .id(SharedString::from(format!("db-qf-others-sub-{sub_idx}")))
                                    .w_full()
                                    .h(px(26.))
                                    .pl(SPACING.group)
                                    .pr(SPACING.inset_compact)
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        let entry =
                                            this.quick_filters.entry(sub_col.clone()).or_insert(
                                                ColumnQuickFilter::OneOf {
                                                    values: BTreeSet::new(),
                                                    include_empty: false,
                                                },
                                            );
                                        if let ColumnQuickFilter::OneOf { values, .. } = entry {
                                            if values.remove("others") {
                                                for candidate_ext in &all_exts_for_split {
                                                    if candidate_ext != &sub_ext {
                                                        values.insert(candidate_ext.clone());
                                                    }
                                                }
                                            } else if !values.remove(&sub_ext) {
                                                values.insert(sub_ext.clone());
                                            }
                                        }
                                        if this
                                            .quick_filters
                                            .get(&sub_col)
                                            .is_some_and(ColumnQuickFilter::is_empty)
                                        {
                                            this.quick_filters.remove(&sub_col);
                                        }
                                        this.recompute_query();
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .size(px(13.))
                                            .rounded(RADIUS.chip)
                                            .border_1()
                                            .border_color(if ext_checked {
                                                accent
                                            } else {
                                                checkbox_border
                                            })
                                            .bg(if ext_checked {
                                                accent
                                            } else {
                                                palette.paper_surface()
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .children(ext_checked.then(|| {
                                                crate::ui::icon(IconName::Check)
                                                    .size(px(9.5))
                                                    .text_color(gpui_kit::rgb(palette.on_accent))
                                            })),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_size(px(db_type.meta))
                                            .text_color(text_color)
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(ext),
                                    ),
                            );
                        }
                        inner_list = inner_list.child(
                            div()
                                .w_full()
                                .h(px(target_h * fold_progress))
                                .overflow_hidden()
                                .child(crate::ui::scroll_with_bar(
                                    inner_sub_list,
                                    &qf_others_scroll,
                                    true,
                                )),
                        );
                    }
                    continue;
                }
                let checked = selected_vals.contains(&raw_val);
                let toggle_col = col_key.clone();
                let toggle_val = raw_val.clone();
                inner_list = inner_list.child(
                    div()
                        .id(SharedString::from(format!("db-qf-opt-{idx}")))
                        .h(px(28.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if is_multi {
                                let default_mode = this
                                    .quick_filter_multi_modes
                                    .get(&toggle_col)
                                    .copied()
                                    .unwrap_or(MultiFilterMode::All);
                                let entry = this.quick_filters.entry(toggle_col.clone()).or_insert(
                                    ColumnQuickFilter::Multi {
                                        values: BTreeSet::new(),
                                        include_empty: false,
                                        mode: default_mode,
                                    },
                                );
                                if let ColumnQuickFilter::Multi {
                                    values,
                                    include_empty,
                                    mode,
                                } = entry
                                {
                                    if !values.remove(&toggle_val) {
                                        values.insert(toggle_val.clone());
                                        if *mode == MultiFilterMode::All {
                                            *include_empty = false;
                                        }
                                    }
                                }
                            } else {
                                let entry = this.quick_filters.entry(toggle_col.clone()).or_insert(
                                    ColumnQuickFilter::OneOf {
                                        values: BTreeSet::new(),
                                        include_empty: false,
                                    },
                                );
                                if let ColumnQuickFilter::OneOf { values, .. } = entry
                                    && !values.remove(&toggle_val)
                                {
                                    values.insert(toggle_val.clone());
                                }
                            }
                            if this
                                .quick_filters
                                .get(&toggle_col)
                                .is_some_and(ColumnQuickFilter::is_empty)
                            {
                                this.quick_filters.remove(&toggle_col);
                            }
                            this.recompute_query();
                            cx.notify();
                        }))
                        .child(
                            div()
                                .size(px(14.))
                                .rounded(RADIUS.chip)
                                .border_1()
                                .border_color(if checked { accent } else { checkbox_border })
                                .bg(if checked {
                                    accent
                                } else {
                                    palette.paper_surface()
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .children(checked.then(|| {
                                    crate::ui::icon(IconName::Check)
                                        .size(px(10.))
                                        .text_color(gpui_kit::rgb(palette.on_accent))
                                })),
                        )
                        .child(if let Some(c) = color {
                            render_colored_pill(
                                &display_label,
                                c,
                                prefix,
                                dark,
                                (db_type.pill - 0.5).max(10.0),
                            )
                        } else {
                            div()
                                .min_w_0()
                                .text_size(px(db_type.header))
                                .text_color(text_color)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(display_label)
                                .into_any_element()
                        }),
                );
            }

            if has_empty && needle.is_empty() {
                let empty_label = if matches!(col_key, ColumnKey::BuiltIn(BuiltInColumn::Folder)) {
                    i18n_db::QF_ROOT_FOLDER.get()
                } else {
                    i18n_db::QF_UNSET.get()
                };
                let empty_col = col_key.clone();
                inner_list = inner_list.child(
                    div()
                        .id("db-qf-opt-empty")
                        .h(px(28.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if is_multi {
                                let entry = this.quick_filters.entry(empty_col.clone()).or_insert(
                                    ColumnQuickFilter::Multi {
                                        values: BTreeSet::new(),
                                        include_empty: false,
                                        mode: cur_mode,
                                    },
                                );
                                if let ColumnQuickFilter::Multi {
                                    values,
                                    include_empty,
                                    mode,
                                } = entry
                                {
                                    *include_empty = !*include_empty;
                                    if *include_empty && *mode == MultiFilterMode::All {
                                        values.clear();
                                    }
                                }
                            } else {
                                let entry = this.quick_filters.entry(empty_col.clone()).or_insert(
                                    ColumnQuickFilter::OneOf {
                                        values: BTreeSet::new(),
                                        include_empty: false,
                                    },
                                );
                                if let ColumnQuickFilter::OneOf { include_empty, .. } = entry {
                                    *include_empty = !*include_empty;
                                }
                            }
                            if this
                                .quick_filters
                                .get(&empty_col)
                                .is_some_and(ColumnQuickFilter::is_empty)
                            {
                                this.quick_filters.remove(&empty_col);
                            }
                            this.recompute_query();
                            cx.notify();
                        }))
                        .child(
                            div()
                                .size(px(14.))
                                .rounded(RADIUS.chip)
                                .border_1()
                                .border_color(if include_empty { accent } else { checkbox_border })
                                .bg(if include_empty {
                                    accent
                                } else {
                                    palette.paper_surface()
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .children(include_empty.then(|| {
                                    crate::ui::icon(IconName::Check)
                                        .size(px(10.))
                                        .text_color(gpui_kit::rgb(palette.on_accent))
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(db_type.header))
                                .text_color(muted)
                                .child(empty_label),
                        ),
                );
            }

            container = container.child(crate::ui::scroll_with_bar(
                inner_list,
                &qf_enum_scroll,
                true,
            ));
        } else if ty == PropertyType::Bool {
            let cur_bool = match active_filter {
                Some(ColumnQuickFilter::Bool(b)) => Some(b),
                _ => None,
            };
            let bool_btn = |label: &'static str, target: Option<bool>, id: &'static str| {
                let selected = cur_bool == target;
                let bc = col_key.clone();
                div()
                    .id(id)
                    .flex_1()
                    .h(px(26.))
                    .rounded(RADIUS.chip)
                    .border_1()
                    .border_color(if selected { accent } else { subtle_border })
                    .bg(if selected {
                        palette.accent_alpha(0.11)
                    } else {
                        palette.paper_surface()
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(db_type.meta))
                    .text_color(if selected { accent } else { text_color })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        match target {
                            Some(b) => {
                                this.quick_filters
                                    .insert(bc.clone(), ColumnQuickFilter::Bool(b));
                            }
                            None => {
                                this.quick_filters.remove(&bc);
                            }
                        }
                        this.recompute_query();
                        cx.notify();
                    }))
                    .child(label)
            };
            container = container.child(
                div()
                    .px(SPACING.inline_tight)
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .child(bool_btn(i18n_db::QF_BOOL_ALL.get(), None, "db-qf-bool-all"))
                    .child(bool_btn(
                        i18n_db::QF_BOOL_TRUE.get(),
                        Some(true),
                        "db-qf-bool-true",
                    ))
                    .child(bool_btn(
                        i18n_db::QF_BOOL_FALSE.get(),
                        Some(false),
                        "db-qf-bool-false",
                    )),
            );
        } else if ty == PropertyType::Date {
            let cur_preset = match active_filter {
                Some(ColumnQuickFilter::Date(p)) => Some(p),
                _ => None,
            };
            let mut grid = div()
                .px(SPACING.inline_tight)
                .flex()
                .flex_wrap()
                .gap(SPACING.inline_tight);
            for &preset in DatePreset::ALL {
                let selected = cur_preset == Some(preset);
                let dc = col_key.clone();
                grid = grid.child(
                    div()
                        .id(SharedString::from(format!("db-qf-date-{preset:?}")))
                        .px(SPACING.inset_compact)
                        .py(SPACING.inline_tight)
                        .rounded(RADIUS.chip)
                        .border_1()
                        .border_color(if selected { accent } else { subtle_border })
                        .bg(if selected {
                            palette.accent_alpha(0.11)
                        } else {
                            palette.paper_surface()
                        })
                        .cursor_pointer()
                        .text_size(px(db_type.meta))
                        .text_color(if selected { accent } else { text_color })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if selected {
                                this.quick_filters.remove(&dc);
                            } else {
                                this.quick_filters
                                    .insert(dc.clone(), ColumnQuickFilter::Date(preset));
                            }
                            this.recompute_query();
                            cx.notify();
                        }))
                        .child(i18n_db::date_preset_label(preset)),
                );
            }
            container = container.child(grid);
        } else if ty == PropertyType::Number {
            container = container.child(
                div()
                    .px(SPACING.inline_tight)
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().flex_1().min_w_0().child(Input::new(&self.quick_filter_min_input)))
                    .child(div().text_size(px(db_type.meta)).text_color(muted).child("~"))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.quick_filter_max_input))),
            );
        } else {
            container = container.child(
                div()
                    .px(SPACING.inline_tight)
                    .child(Input::new(&self.quick_filter_text_input)),
            );
        }

        container.into_any_element()
    }
}
