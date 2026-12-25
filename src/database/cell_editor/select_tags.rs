//! Select, MultiSelect, Tags, and Tag Manager cell overlay editors.

use folio_ui::DropdownSearchField;
use gpui::{MouseButton, ScrollHandle};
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

use super::{pill_colors, render_colored_pill, tag_color_swatches};
use crate::{
    database::{
        model::{CellValue, SelectOption},
        pane::{ActiveOverlay, DatabaseEvent, DatabasePane, DbType},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, SPACING, TAG_COLORS, popover_card},
};

impl DatabasePane {
    pub(super) fn render_select_editor_overlay(
        &mut self,
        path: String,
        key: String,
        multi: bool,
        editing_option: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let select_scroll = window
            .use_keyed_state(("db-select-scroll", cx.entity_id()), cx, |_, _| {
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
        let danger = gpui_kit::rgb(palette.danger);
        let divider = palette.divider();

                if let Some(opt_name) = editing_option {
                    let cur_color = self
                        .document
                        .property_schema(&key)
                        .and_then(|s| s.option_color(&opt_name))
                        .unwrap_or(0);
                    let mut swatches = div().flex().flex_wrap().gap(SPACING.inline);
                    for slot in 0..TAG_COLORS.len() as u8 {
                        let (bg_s, fg_s) = pill_colors(slot, dark);
                        let key_color = key.clone();
                        let opt_color = opt_name.clone();
                        let is_cur = cur_color == slot;
                        swatches = swatches.child(
                            div()
                                .id(SharedString::from(format!("db-opt-swatch-{slot}")))
                                .size(px(24.))
                                .rounded(RADIUS.chip)
                                .bg(bg_s)
                                .border_1()
                                .border_color(if is_cur {
                                    fg_s
                                } else {
                                    fg_s.opacity(0.22)
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.set_schema_option_color(&key_color, &opt_color, slot, cx);
                                }))
                                .when(is_cur, |d| {
                                    d.child(
                                        crate::ui::icon(IconName::Check)
                                            .size(px(12.))
                                            .text_color(fg_s),
                                    )
                                }),
                        );
                    }

                    let del_key = key.clone();
                    let del_opt = opt_name.clone();
                    let confirm_path = path.clone();
                    let confirm_key = key.clone();
                    let confirm_old = opt_name.clone();

                    let card = popover_card("db-select-opt-edit")
                        .w(px(248.))
                        .p(SPACING.inset)
                        .flex()
                        .flex_col()
                        .gap(SPACING.inline)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .child(
                                    crate::ui::control_sized(
                                        "db-opt-edit-back",
                                        IconName::ChevronLeft,
                                        24.,
                                        13.,
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let ActiveOverlay::SelectEditor {
                                            editing_option, ..
                                        } = &mut this.overlay
                                        {
                                            *editing_option = None;
                                        }
                                        this.option_search_input
                                            .update(cx, |i, cx| i.focus(window, cx));
                                        cx.notify();
                                    })),
                                )
                                .child(div().flex_1().min_w_0().child(Input::new(&self.rename_input)))
                                .child(
                                    crate::ui::control_sized(
                                        "db-opt-edit-save",
                                        IconName::Check,
                                        24.,
                                        13.,
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let next = this
                                            .rename_input
                                            .read(cx)
                                            .value()
                                            .trim()
                                            .to_owned();
                                        this.rename_schema_option(
                                            &confirm_path,
                                            &confirm_key,
                                            &confirm_old,
                                            &next,
                                            window,
                                            cx,
                                        );
                                    })),
                                ),
                        )
                        .child(swatches)
                        .child(div().h(px(1.)).bg(divider))
                        .child(
                            div()
                                .id("db-opt-edit-delete")
                                .h(px(28.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(db_type.header))
                                .text_color(danger)
                                .hover(move |s| s.bg(palette.danger_surface()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.delete_schema_option(&del_key, &del_opt, cx);
                                    if let ActiveOverlay::SelectEditor { editing_option, .. } =
                                        &mut this.overlay
                                    {
                                        *editing_option = None;
                                    }
                                    this.option_search_input
                                        .update(cx, |i, cx| i.focus(window, cx));
                                    cx.notify();
                                }))
                                .child(
                                    crate::ui::icon(IconName::Trash)
                                        .size(px(13.))
                                        .text_color(danger),
                                )
                                .child(i18n_db::OPT_DELETE.get()),
                        );

                    return Some(self.attach_dismiss_outside(card, cx).into_any_element());
                }

                let row = self.rows.iter().find(|r| r.path == path).cloned();
                let current_values: Vec<String> = row
                    .as_ref()
                    .and_then(|r| r.properties.get(&key))
                    .map(|val| match val {
                        CellValue::List(items) => items.clone(),
                        CellValue::Empty => Vec::new(),
                        other => {
                            let s = other.as_plain_text();
                            if s.is_empty() { Vec::new() } else { vec![s] }
                        }
                    })
                    .unwrap_or_default();

                let filter = self.option_search_input.read(cx).value().trim().to_owned();
                let filter_lower = filter.to_lowercase();
                let options: Vec<SelectOption> = self
                    .document
                    .property_schema(&key)
                    .map(|s| s.options.clone())
                    .unwrap_or_default();
                let exact_exists = !filter.is_empty()
                    && options
                        .iter()
                        .any(|o| o.value.eq_ignore_ascii_case(&filter));

                let mut inner_list = div()
                    .id("db-select-list")
                    .max_h(px(230.))
                    .overflow_y_scroll()
                    .track_scroll(&select_scroll)
                    .pr(px(10.))
                    .flex()
                    .flex_col()
                    .gap(SPACING.none);
                for (ix, opt) in options.iter().enumerate() {
                    if !filter_lower.is_empty()
                        && !opt.value.to_lowercase().contains(&filter_lower)
                    {
                        continue;
                    }
                    let selected = current_values
                        .iter()
                        .any(|v| v.eq_ignore_ascii_case(&opt.value));
                    let opt_val = opt.value.clone();
                    let p = path.clone();
                    let k = key.clone();
                    let cur = current_values.clone();
                    let edit_val = opt.value.clone();
                    let row_grp = SharedString::from(format!("db-opt-grp-{ix}"));
                    inner_list = inner_list.child(
                        div()
                            .id(SharedString::from(format!("db-opt-{ix}")))
                            .group(row_grp.clone())
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_select_option(&p, &k, &opt_val, multi, &cur, cx);
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .when(selected, |d| {
                                        d.child(
                                            crate::ui::icon(IconName::Check)
                                                .size(px(13.))
                                                .flex_shrink_0()
                                                .text_color(accent),
                                        )
                                    })
                                    .child(render_colored_pill(
                                        &opt.value,
                                        opt.color,
                                        None,
                                        dark,
                                        db_type.pill,
                                    )),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-opt-more-{ix}")))
                                    .size(px(22.))
                                    .flex_shrink_0()
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .opacity(0.)
                                    .group_hover(row_grp, |s| s.opacity(1.))
                                    .text_color(muted)
                                    .hover(move |s| s.bg(palette.paper_hover()).text_color(text_color))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        if let ActiveOverlay::SelectEditor {
                                            editing_option, ..
                                        } = &mut this.overlay
                                        {
                                            *editing_option = Some(edit_val.clone());
                                        }
                                        this.rename_input.update(cx, |input, cx| {
                                            input.set_value(edit_val.clone(), window, cx);
                                            input.focus(window, cx);
                                        });
                                        cx.notify();
                                    }))
                                    .child(crate::ui::icon(IconName::Ellipsis).size(px(12.5))),
                            ),
                    );
                }

                let mut card = popover_card("db-select-popover")
                    .w(px(264.))
                    .p(SPACING.inset)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(DropdownSearchField::new(&self.option_search_input))
                    .child(crate::ui::scroll_with_bar(inner_list, &select_scroll, true));

                if !filter.is_empty() && !exact_exists {
                    let new_val = filter.clone();
                    let p = path.clone();
                    let k = key.clone();
                    let cur = current_values.clone();
                    card = card.child(
                        div()
                            .id("db-opt-create")
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .text_size(px(db_type.header))
                            .text_color(accent)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.create_and_pick_select_option(&p, &k, &new_val, multi, &cur, cx);
                            }))
                            .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                            .child(format!("{} \"{filter}\"", i18n_db::BTN_CREATE.get())),
                    );
                }

                if !current_values.is_empty() {
                    let p = path;
                    let k = key;
                    card = card.child(
                        Button::new("db-opt-clear")
                            .ghost()
                            .compact()
                            .with_size(px(12.))
                            .label(i18n_db::BTN_CLEAR.get())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.emit(DatabaseEvent::SetProperty {
                                    path: p.clone(),
                                    key: k.clone(),
                                    value: CellValue::Empty,
                                });
                                this.close_overlay(None, cx);
                            })),
                    );
                }

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    pub(super) fn render_tags_editor_overlay(
        &mut self,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tags_scroll = window
            .use_keyed_state(("db-tags-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let palette = active_palette();
        let dark = palette.is_dark();
        let db_type = DbType::from_cx(cx);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);

                let total = paths.len();
                let mut tag_counts: std::collections::HashMap<String, usize> =
                    std::collections::HashMap::new();
                for p in &paths {
                    if let Some(row) = self.rows.iter().find(|r| r.path == *p) {
                        for tag_name in &row.tags {
                            *tag_counts.entry(tag_name.to_lowercase()).or_insert(0) += 1;
                        }
                    }
                }
                let filter = self.option_search_input.read(cx).value().trim().to_owned();
                let filter_lower = filter.to_lowercase();
                let exact_exists = !filter.is_empty()
                    && self
                        .tags
                        .iter()
                        .any(|t| t.name.eq_ignore_ascii_case(&filter));

                let mut inner_list = div()
                    .id("db-tags-list")
                    .max_h(px(230.))
                    .overflow_y_scroll()
                    .track_scroll(&tags_scroll)
                    .pr(px(10.))
                    .flex()
                    .flex_col()
                    .gap(SPACING.none);
                for (ix, tag) in self.tags.iter().enumerate() {
                    if !filter_lower.is_empty()
                        && !tag.name.to_lowercase().contains(&filter_lower)
                    {
                        continue;
                    }
                    let count = tag_counts
                        .get(&tag.name.to_lowercase())
                        .copied()
                        .unwrap_or(0);
                    let all_assigned = total > 0 && count == total;
                    let partial = total > 1 && count > 0 && count < total;
                    let target_paths = paths.clone();
                    let tag_id = tag.id.clone();
                    let add = count < total;
                    inner_list = inner_list.child(
                        div()
                            .id(SharedString::from(format!("db-tag-opt-{ix}")))
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                cx.emit(DatabaseEvent::BatchUpdateTag {
                                    paths: target_paths.clone(),
                                    tag_id: tag_id.clone(),
                                    add,
                                });
                                cx.notify();
                            }))
                            .child(render_colored_pill(
                                &tag.name,
                                tag.color,
                                Some("#"),
                                dark,
                                db_type.pill,
                            ))
                            .when(all_assigned, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .flex_shrink_0()
                                        .text_color(accent),
                                )
                            })
                            .when(partial, |d| {
                                d.child(
                                    div()
                                        .text_size(px(db_type.pill))
                                        .text_color(muted)
                                        .flex_shrink_0()
                                        .child(format!("{count}/{total}")),
                                )
                            }),
                    );
                }

                let mut card = popover_card("db-tags-popover")
                    .w(px(264.))
                    .p(SPACING.inset)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(DropdownSearchField::new(&self.option_search_input));

                if total > 1 {
                    let assigned_tags: Vec<(&crate::tags::Tag, usize)> = self
                        .tags
                        .iter()
                        .filter_map(|tag| {
                            let count = tag_counts
                                .get(&tag.name.to_lowercase())
                                .copied()
                                .unwrap_or(0);
                            (count > 0).then_some((tag, count))
                        })
                        .collect();
                    let summary = div()
                        .w_full()
                        .min_h(px(30.))
                        .p(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .bg(gpui_kit::rgb(palette.background))
                        .border_1()
                        .border_color(palette.paper_border())
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .when(assigned_tags.is_empty(), |box_el| {
                            box_el.child(
                                div()
                                    .text_size(px(db_type.pill))
                                    .text_color(muted)
                                    .child(crate::i18n::tags::NO_ASSIGNED_TAGS.get()),
                            )
                        })
                        .children(assigned_tags.into_iter().map(|(tag, count)| {
                            let partial = count < total;
                            let label = if partial {
                                format!("#{} {count}/{total}", tag.name)
                            } else {
                                format!("#{}", tag.name)
                            };
                            let (_, bg_hex, fg_hex) =
                                TAG_COLORS[(tag.color as usize) % TAG_COLORS.len()];
                            let pill_bg = gpui_kit::rgb(bg_hex).opacity(if dark { 0.34 } else { 1.0 });
                            let pill_fg = gpui_kit::rgb(if dark { bg_hex } else { fg_hex });
                            let id_add = tag.id.clone();
                            let paths_add = paths.clone();
                            let id_remove = tag.id.clone();
                            let paths_remove = paths.clone();
                            div()
                                .id(SharedString::from(format!("db-assigned-chip-{}", tag.id)))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .px(SPACING.inset_compact)
                                .py(SPACING.inline_tight)
                                .rounded_full()
                                .bg(pill_bg)
                                .text_color(pill_fg)
                                .text_size(px(db_type.pill))
                                .child(div().max_w(px(150.)).text_ellipsis().child(label))
                                .when(partial, |chip| {
                                    chip.child(
                                        div()
                                            .id(SharedString::from(format!("db-chip-add-all-{}", tag.id)))
                                            .size(px(14.))
                                            .rounded_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|s| s.opacity(0.7))
                                            .tooltip(|w, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    crate::i18n::tags::APPLY_TAG_TO_ALL.get(),
                                                )
                                                .build(w, cx)
                                            })
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                cx.emit(DatabaseEvent::BatchUpdateTag {
                                                    paths: paths_add.clone(),
                                                    tag_id: id_add.clone(),
                                                    add: true,
                                                });
                                                cx.notify();
                                            }))
                                            .child(crate::ui::icon(IconName::Plus).size(px(10.))),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!("db-chip-remove-{}", tag.id)))
                                        .size(px(14.))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.opacity(0.7))
                                        .tooltip(|w, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(
                                                crate::i18n::tags::REMOVE_TAG.get(),
                                            )
                                            .build(w, cx)
                                        })
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(DatabaseEvent::BatchUpdateTag {
                                                paths: paths_remove.clone(),
                                                tag_id: id_remove.clone(),
                                                add: false,
                                            });
                                            cx.notify();
                                        }))
                                        .child(crate::ui::icon(IconName::Close).size(px(10.))),
                                )
                        }));
                    card = card.child(summary);
                }

                card = card.child(crate::ui::scroll_with_bar(inner_list, &tags_scroll, true));

                if !filter.is_empty() && !exact_exists {
                    let new_tag = filter.clone();
                    let target_paths = paths;
                    let selected_color = self.tag_create_color;
                    let swatches = tag_color_swatches(
                        "db-tag-create-color",
                        selected_color,
                        dark,
                        |this, slot, cx| {
                            this.tag_create_color = slot;
                            cx.notify();
                        },
                        cx,
                    );
                    let create_row = div()
                        .id("db-tag-create")
                        .h(px(28.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .text_size(px(db_type.header))
                        .text_color(accent)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.emit(DatabaseEvent::CreateTag {
                                paths: target_paths.clone(),
                                name: new_tag.clone(),
                                color: this.tag_create_color,
                            });
                            this.tag_create_color = 0;
                            this.option_search_input.update(cx, |i, cx| {
                                i.set_value(String::new(), window, cx);
                            });
                            cx.notify();
                        }))
                        .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                        .child(format!("{} #{filter}", i18n_db::BTN_CREATE.get()));
                    card = card.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(create_row)
                            .child(swatches),
                    );
                }

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }

    pub(super) fn render_tag_manager_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tag_manager_scroll = window
            .use_keyed_state(("db-tag-manager-scroll", cx.entity_id()), cx, |_, _| {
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

                let mut tag_counts: std::collections::HashMap<String, usize> =
                    std::collections::HashMap::new();
                for row in self.rows.iter() {
                    for tag_name in &row.tags {
                        *tag_counts.entry(tag_name.to_lowercase()).or_insert(0) += 1;
                    }
                }

                let header = div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        crate::ui::icon(IconName::Tag)
                            .size(px(13.))
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .text_size(px(db_type.header))
                            .font_medium()
                            .text_color(text_color)
                            .child(crate::i18n::tags::TAGS_TITLE.get()),
                    )
                    .child(
                        div()
                            .text_size(px(db_type.meta))
                            .text_color(muted)
                            .child(format!("{}", self.tags.len())),
                    )
                    .child(div().flex_1())
                    .child(
                        crate::ui::control_sized(
                            "db-tag-manager-close",
                            IconName::Close,
                            22.,
                            12.,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.close_overlay(None, cx))),
                    );

                let mut card = popover_card("db-tag-manager")
                    .w(px(300.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(header);

                if self.tag_manager_creating {
                    let create_row = div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.option_search_input)),
                        )
                        .child(
                            crate::ui::control_sized(
                                "db-tag-manager-create-save",
                                IconName::Check,
                                24.,
                                13.,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit_tag_manager_create(window, cx);
                            })),
                        )
                        .child(
                            crate::ui::control_sized(
                                "db-tag-manager-create-cancel",
                                IconName::Close,
                                24.,
                                13.,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.tag_manager_creating = false;
                                this.tag_create_color = 0;
                                this.option_search_input.update(cx, |input, cx| {
                                    input.set_value(String::new(), window, cx);
                                });
                                cx.notify();
                            })),
                        );
                    card = card.child(create_row).child(tag_color_swatches(
                        "db-tag-manager-color",
                        self.tag_create_color,
                        dark,
                        |this, slot, cx| {
                            this.tag_create_color = slot;
                            cx.notify();
                        },
                        cx,
                    ));
                } else {
                    card = card.child(
                        div()
                            .id("db-tag-manager-create-toggle")
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_size(px(db_type.header))
                            .text_color(accent)
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.tag_manager_creating = true;
                                this.tag_manager_renaming = None;
                                this.tag_manager_coloring = None;
                                this.tag_create_color = 0;
                                this.option_search_input.update(cx, |input, cx| {
                                    input.set_placeholder(
                                        crate::i18n::tags::NEW_TAG_PLACEHOLDER.get(),
                                        window,
                                        cx,
                                    );
                                    input.set_value(String::new(), window, cx);
                                    input.focus(window, cx);
                                });
                                cx.notify();
                            }))
                            .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                            .child(crate::i18n::tags::NEW_TAG_BTN.get()),
                    );
                }

                let mut inner_list = div()
                    .id("db-tag-manager-list")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .track_scroll(&tag_manager_scroll)
                    .pr(px(10.))
                    .flex()
                    .flex_col()
                    .gap(SPACING.none);

                if self.tags.is_empty() {
                    inner_list = inner_list.child(
                        div()
                            .px(SPACING.inset_compact)
                            .py(SPACING.stack)
                            .text_size(px(db_type.pill))
                            .text_color(muted)
                            .child(crate::i18n::tags::NO_ASSIGNED_TAGS.get()),
                    );
                }

                for (ix, tag) in self.tags.iter().enumerate() {
                    let tag_id = tag.id.clone();
                    let tag_name = tag.name.clone();
                    let tag_color = tag.color;

                    if self.tag_manager_renaming.as_deref() == Some(&tag_id) {
                        inner_list = inner_list.child(
                            div()
                                .id(SharedString::from(format!(
                                    "db-tag-manager-rename-row-{ix}"
                                )))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .px(SPACING.inline_tight)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&self.rename_input)),
                                )
                                .child(
                                    crate::ui::control_sized(
                                        SharedString::from(format!(
                                            "db-tag-manager-rename-save-{ix}"
                                        )),
                                        IconName::Check,
                                        24.,
                                        13.,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_tag_manager_rename(cx);
                                    })),
                                )
                                .child(
                                    crate::ui::control_sized(
                                        SharedString::from(format!(
                                            "db-tag-manager-rename-cancel-{ix}"
                                        )),
                                        IconName::Close,
                                        24.,
                                        13.,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.tag_manager_renaming = None;
                                        cx.notify();
                                    })),
                                ),
                        );
                        continue;
                    }

                    let count = tag_counts
                        .get(&tag_name.to_lowercase())
                        .copied()
                        .unwrap_or(0);
                    let rename_id = tag_id.clone();
                    let rename_name = tag_name.clone();
                    let color_id = tag_id.clone();
                    let delete_id = tag_id.clone();
                    let delete_name = tag_name.clone();
                    let showing_colors = self.tag_manager_coloring.as_deref() == Some(&tag_id);

                    let row = div()
                        .id(SharedString::from(format!("db-tag-manager-tag-{ix}")))
                        .h(px(30.))
                        .px(SPACING.inline_tight)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .child(render_colored_pill(
                            &tag_name,
                            tag_color,
                            Some("#"),
                            dark,
                            db_type.pill,
                        ))
                        .child(div().flex_1())
                        .child(
                            div()
                                .text_size(px(db_type.meta))
                                .text_color(muted)
                                .child(format!("{count}")),
                        )
                        .child(
                            crate::ui::control_sized(
                                SharedString::from(format!("db-tag-manager-rename-{ix}")),
                                IconName::PencilLine,
                                22.,
                                12.,
                            )
                            .tooltip(|w, cx| {
                                crate::ui::tooltip(
                                    crate::i18n::tags::MODE_RENAME_TAG.get(),
                                    w,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tag_manager_creating = false;
                                this.tag_manager_coloring = None;
                                this.tag_manager_renaming = Some(rename_id.clone());
                                this.rename_input.update(cx, |input, cx| {
                                    input.set_value(rename_name.clone(), window, cx);
                                });
                                let rename_input = this.rename_input.clone();
                                window.defer(cx, move |window, cx| {
                                    rename_input.update(cx, |input, cx| {
                                        input.focus(window, cx)
                                    })
                                });
                                cx.notify();
                            })),
                        )
                        .child(
                            crate::ui::control_sized(
                                SharedString::from(format!("db-tag-manager-color-{ix}")),
                                IconName::Palette,
                                22.,
                                12.,
                            )
                            .tooltip(|w, cx| {
                                crate::ui::tooltip(
                                    crate::i18n::tags::CHANGE_TAG_COLOR.get(),
                                    w,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tag_manager_creating = false;
                                this.tag_manager_renaming = None;
                                if this.tag_manager_coloring.as_ref() == Some(&color_id) {
                                    this.tag_manager_coloring = None;
                                } else {
                                    this.tag_manager_coloring = Some(color_id.clone());
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            crate::ui::control_sized(
                                SharedString::from(format!("db-tag-manager-delete-{ix}")),
                                IconName::Trash,
                                22.,
                                12.,
                            )
                            .tooltip(|w, cx| {
                                crate::ui::tooltip(crate::i18n::tags::DELETE_TAG.get(), w, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.emit(DatabaseEvent::DeleteTag {
                                    tag_id: delete_id.clone(),
                                    name: delete_name.clone(),
                                });
                                this.tag_manager_coloring = None;
                                cx.notify();
                            })),
                        );
                    inner_list = inner_list.child(row);

                    if showing_colors {
                        let color_tag_id = tag_id.clone();
                        inner_list = inner_list.child(tag_color_swatches(
                            "db-tag-manager-row-color",
                            tag_color,
                            dark,
                            move |this, color, cx| {
                                cx.emit(DatabaseEvent::SetTagColor {
                                    tag_id: color_tag_id.clone(),
                                    color,
                                });
                                this.tag_manager_coloring = None;
                                cx.notify();
                            },
                            cx,
                        ));
                    }
                }

                card = card.child(crate::ui::scroll_with_bar(
                    inner_list,
                    &tag_manager_scroll,
                    true,
                ));
                Some(self.attach_dismiss_outside(card, cx).into_any_element())
    }
}