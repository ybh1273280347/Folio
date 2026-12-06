//! GPUI Kanban board view with drag-and-drop status updates, column creation,
//! and inline group-prefilled note creation.

use gpui::{ClickEvent, MouseButton, Render};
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
    cell_editor::{column_icon, column_label, render_colored_pill},
    model::{
        BuiltInColumn, CellValue, ColumnKey, DocumentRow, PropertySchema, PropertyType,
        SelectOption,
    },
    pane::{ActiveOverlay, DatabaseEvent, DatabasePane},
    query::UNSET_GROUP_KEY,
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{FolioContextMenuExt, FolioMenuItem},
};

#[derive(Clone)]
struct KanbanCardDrag {
    path: String,
    title: String,
    from_group: String,
}

struct KanbanCardDragPreview {
    title: String,
}

impl Render for KanbanCardDragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let palette = active_palette();
        div()
            .w(px(220.))
            .px_3()
            .py_2()
            .rounded(px(8.))
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(gpui_kit::rgb(palette.accent))
            .shadow(palette.popover_shadow())
            .text_size(px(12.5))
            .font_medium()
            .text_color(gpui_kit::rgb(palette.text))
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .child(self.title.clone())
    }
}

impl DatabasePane {
    pub(crate) fn render_kanban_view(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let dark = palette.is_dark();
        let bg = gpui_kit::rgb(palette.surface);
        let board_bg = gpui_kit::rgb(palette.background);
        let border = gpui_kit::rgb(palette.border);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);

        let group_col = self.document.active_view().kanban_group_by.clone();
        let Some(group_col) = group_col else {
            return self.render_kanban_empty_setup(cx);
        };

        let group_ty = self.document.column_type(&group_col);
        let group_schema = match &group_col {
            ColumnKey::Property(k) => self.document.property_schema(k).cloned(),
            _ => None,
        };
        let group_label = column_label(&group_col, group_schema.as_ref());
        let can_drag_write = matches!(group_col, ColumnKey::Property(_))
            && matches!(group_ty, PropertyType::Select | PropertyType::Bool);
        let is_select_group =
            matches!(group_col, ColumnKey::Property(_)) && group_ty == PropertyType::Select;

        let subbar = div()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(border)
            .bg(bg)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(i18n_db::KANBAN_GROUP_FIELD.get()),
                    )
                    .child(
                        Button::new("db-kanban-group-field")
                            .ghost()
                            .compact()
                            .with_size(px(12.))
                            .icon(
                                crate::ui::icon(column_icon(&group_col, group_ty)).size(px(13.)),
                            )
                            .label(group_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::KanbanGroupField;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("db-kanban-card-fields")
                            .ghost()
                            .compact()
                            .with_size(px(12.))
                            .label(i18n_db::KANBAN_CARD_FIELDS.get())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::KanbanCardFields;
                                cx.notify();
                            })),
                    ),
            )
            .when(!can_drag_write, |bar| {
                bar.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(muted)
                        .child(i18n_db::KANBAN_READONLY_DRAG_HINT.get()),
                )
            });

        let card_cols = self.document.active_view().kanban_card_columns.clone();
        let collapsed_groups = self.document.active_view().collapsed_groups.clone();
        let groups = self.query_result.groups.clone();

        let mut columns_row = div()
            .id("db-kanban-board-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_x_scroll()
            .bg(board_bg)
            .p_3()
            .flex()
            .items_start()
            .gap_3();

        for (col_idx, group) in groups.iter().enumerate() {
            let group_key = group.key.clone();
            let display_label = if group_key == UNSET_GROUP_KEY {
                i18n_db::KANBAN_UNSET.get().to_owned()
            } else {
                group.label.clone()
            };
            let is_collapsed = collapsed_groups.contains(&group_key);
            let count = group.row_indices.len();

            if is_collapsed {
                let expand_key = group_key.clone();
                let drop_col = group_col.clone();
                let drop_key = group_key.clone();
                let mut col_shell = div()
                    .id(SharedString::from(format!("db-kb-col-collapsed-{col_idx}")))
                    .w(px(44.))
                    .flex_shrink_0()
                    .py_2p5()
                    .px_1p5()
                    .rounded(px(8.))
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.document
                            .active_view_mut()
                            .collapsed_groups
                            .retain(|k| k != &expand_key);
                        this.emit_document_change(cx);
                        cx.notify();
                    }))
                    .child(crate::ui::icon(IconName::ChevronRight).size(px(13.)).text_color(muted))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_medium()
                            .text_color(muted)
                            .child(format!("{count}")),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(text_color)
                            .child(display_label),
                    );
                if can_drag_write {
                    col_shell = col_shell
                        .drag_over::<KanbanCardDrag>(move |style, _, _, _| {
                            style.border_color(accent).bg(accent.opacity(0.08))
                        })
                        .on_drop(cx.listener(move |this, dragged: &KanbanCardDrag, _, cx| {
                            this.drop_kanban_card(dragged, &drop_col, group_ty, &drop_key, cx);
                        }));
                }
                columns_row = columns_row.child(col_shell);
                continue;
            }

            let toggle_collapse_key = group_key.clone();
            let col_header = div()
                .px_2p5()
                .py_2()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .when_some(group.color, |d, c| {
                            d.child(render_colored_pill(&display_label, c, None, dark))
                        })
                        .when(group.color.is_none(), |d| {
                            d.child(
                                div()
                                    .text_size(px(12.5))
                                    .font_medium()
                                    .text_color(text_color)
                                    .child(display_label),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(muted)
                                .child(format!("{count}")),
                        ),
                )
                .child(
                    Button::new(SharedString::from(format!("db-kb-fold-{col_idx}")))
                        .ghost()
                        .compact()
                        .with_size(px(12.))
                        .icon(crate::ui::icon(IconName::ChevronLeft).size(px(12.)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.document
                                .active_view_mut()
                                .collapsed_groups
                                .push(toggle_collapse_key.clone());
                            this.emit_document_change(cx);
                            cx.notify();
                        })),
                );

            let mut cards_list = div()
                .id(SharedString::from(format!("db-kb-cards-{col_idx}")))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px_2()
                .pb_2()
                .flex()
                .flex_col()
                .gap_2();

            for &row_idx in &group.row_indices {
                let row = self.rows[row_idx].clone();
                let card = self.render_kanban_card(
                    &row,
                    row_idx,
                    &card_cols,
                    &group_col,
                    group_ty,
                    &group_key,
                    &groups,
                    can_drag_write,
                    cx,
                );
                cards_list = cards_list.child(card);
            }

            let is_adding_here =
                self.new_note_active && self.new_note_group.as_deref() == Some(&group_key);
            let col_footer = if is_adding_here {
                div()
                    .p_2()
                    .border_t_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(Input::new(&self.new_note_input))
                    .child(
                        div().flex().justify_end().child(
                            Button::new(SharedString::from(format!("db-kb-new-cancel-{col_idx}")))
                                .ghost()
                                .compact()
                                .with_size(px(12.))
                                .label(i18n_db::BTN_CANCEL.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.new_note_active = false;
                                    this.new_note_group = None;
                                    cx.notify();
                                })),
                        ),
                    )
                    .into_any_element()
            } else {
                let new_group_key = group_key.clone();
                div()
                    .id(SharedString::from(format!("db-kb-add-note-{col_idx}")))
                    .px_2p5()
                    .py_1p5()
                    .border_t_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.new_note_active = true;
                        this.new_note_group = Some(new_group_key.clone());
                        this.new_note_input.update(cx, |input, cx| {
                            input.set_value(String::new(), window, cx);
                            input.focus(window, cx);
                        });
                        cx.notify();
                    }))
                    .child(crate::ui::icon(IconName::Plus).size(px(12.5)))
                    .child(i18n_db::BTN_NEW_NOTE.get())
                    .into_any_element()
            };

            let drop_col = group_col.clone();
            let drop_key = group_key.clone();
            let mut col_box = div()
                .id(SharedString::from(format!("db-kb-col-{col_idx}")))
                .w(px(280.))
                .max_h_full()
                .flex_shrink_0()
                .rounded(px(8.))
                .bg(bg)
                .border_1()
                .border_color(border)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(col_header)
                .child(cards_list)
                .child(col_footer);

            if can_drag_write {
                col_box = col_box
                    .drag_over::<KanbanCardDrag>(move |style, _, _, _| {
                        style.border_color(accent).bg(accent.opacity(0.05))
                    })
                    .on_drop(cx.listener(move |this, dragged: &KanbanCardDrag, _, cx| {
                        this.drop_kanban_card(dragged, &drop_col, group_ty, &drop_key, cx);
                    }));
            }

            columns_row = columns_row.child(col_box);
        }

        // Trailing "+ Add Group" column for Select fields
        if is_select_group {
            let add_group_el = if self.overlay == ActiveOverlay::KanbanAddGroup {
                div()
                    .w(px(240.))
                    .flex_shrink_0()
                    .p_2p5()
                    .rounded(px(8.))
                    .bg(bg)
                    .border_1()
                    .border_color(accent)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(Input::new(&self.option_search_input))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_1p5()
                            .child(
                                Button::new("db-kb-add-grp-cancel")
                                    .ghost()
                                    .compact()
                                    .with_size(px(12.))
                                    .label(i18n_db::BTN_CANCEL.get())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.overlay = ActiveOverlay::None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("db-kb-add-grp-ok")
                                    .primary()
                                    .compact()
                                    .with_size(px(12.))
                                    .label(i18n_db::BTN_CREATE.get())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_kanban_new_group(cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            } else {
                div()
                    .id("db-kb-add-group-btn")
                    .w(px(180.))
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(border)
                    .bg(bg.opacity(0.75))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .hover(move |s| s.bg(bg).text_color(text_color))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.option_search_input.update(cx, |input, cx| {
                            input.set_placeholder(
                                i18n_db::PLACEHOLDER_OPTION_SEARCH.get(),
                                window,
                                cx,
                            );
                            input.set_value(String::new(), window, cx);
                            input.focus(window, cx);
                        });
                        this.overlay = ActiveOverlay::KanbanAddGroup;
                        cx.notify();
                    }))
                    .child(i18n_db::KANBAN_ADD_GROUP.get())
                    .into_any_element()
            };
            columns_row = columns_row.child(add_group_el);
        }

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(subbar)
            .child(columns_row)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_kanban_card(
        &self,
        row: &DocumentRow,
        row_idx: usize,
        card_cols: &[ColumnKey],
        group_col: &ColumnKey,
        group_ty: PropertyType,
        current_group: &str,
        all_groups: &[super::query::RowGroup],
        can_drag_write: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let dark = palette.is_dark();
        let bg = gpui_kit::rgb(palette.surface);
        let border = gpui_kit::rgb(palette.border);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);

        let card_group = SharedString::from(format!("db-kb-card-{row_idx}"));
        let open_path = row.path.clone();
        let split_path = row.path.clone();

        let mut card = div()
            .id(SharedString::from(format!("db-kb-card-el-{row_idx}")))
            .group(card_group.clone())
            .w_full()
            .p_2p5()
            .rounded(px(8.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .hover(move |s| s.border_color(accent.opacity(0.5)).bg(hover_bg.opacity(0.35)))
            .flex()
            .flex_col()
            .gap_1p5()
            .on_click(cx.listener(move |_, ev: &ClickEvent, _, cx| {
                cx.emit(DatabaseEvent::OpenDocument {
                    path: open_path.clone(),
                    in_reading_pane: ev.click_count() < 2,
                });
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(crate::ui::file_icon(&row.path, false, false))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.5))
                                    .font_medium()
                                    .text_color(text_color)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(row.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("db-kb-card-split-{row_idx}")))
                            .px_1p5()
                            .py(px(1.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(border)
                            .text_size(px(10.5))
                            .text_color(muted)
                            .opacity(0.)
                            .group_hover(card_group, |s| s.opacity(1.))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(DatabaseEvent::OpenDocument {
                                    path: split_path.clone(),
                                    in_reading_pane: true,
                                });
                            }))
                            .child(i18n_db::BTN_OPEN_SPLIT.get()),
                    ),
            );

        // Card properties
        for col in card_cols {
            if col.is_primary() || col == group_col {
                continue;
            }
            let ty = self.document.column_type(col);
            let schema = match col {
                ColumnKey::Property(k) => self.document.property_schema(k),
                _ => None,
            };
            let val = row.cell_value(col, Some(ty));
            if val.is_empty() && ty != PropertyType::Bool {
                continue;
            }

            let val_el: AnyElement = match col {
                ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                    let mut tags_row = div().flex().flex_wrap().gap_1();
                    for tag in &row.tags {
                        tags_row = tags_row.child(render_colored_pill(
                            tag,
                            self.tag_color_for_name(tag),
                            Some("#"),
                            dark,
                        ));
                    }
                    tags_row.into_any_element()
                }
                ColumnKey::Property(prop_key) if ty == PropertyType::Bool => {
                    let checked = matches!(val, CellValue::Bool(true));
                    let p = row.path.clone();
                    let k = prop_key.clone();
                    div()
                        .id(SharedString::from(format!(
                            "db-kb-bool-{row_idx}-{prop_key}"
                        )))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(DatabaseEvent::SetProperty {
                                path: p.clone(),
                                key: k.clone(),
                                value: CellValue::Bool(!checked),
                            });
                        }))
                        .child(
                            div()
                                .size(px(14.))
                                .rounded(px(3.5))
                                .border_1()
                                .border_color(if checked { accent } else { muted.opacity(0.45) })
                                .bg(if checked { accent } else { accent.opacity(0.) })
                                .flex()
                                .items_center()
                                .justify_center()
                                .children(checked.then(|| {
                                    crate::ui::icon(IconName::Check)
                                        .size(px(10.))
                                        .text_color(gpui_kit::rgb(palette.on_accent))
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(muted)
                                .child(column_label(col, schema)),
                        )
                        .into_any_element()
                }
                _ => match ty {
                    PropertyType::Select => {
                        let s = val.as_plain_text();
                        let c = schema.and_then(|sc| sc.option_color(&s)).unwrap_or(0);
                        render_colored_pill(&s, c, None, dark)
                    }
                    PropertyType::MultiSelect => {
                        let items = match &val {
                            CellValue::List(l) => l.clone(),
                            _ => vec![val.as_plain_text()],
                        };
                        let mut wrap = div().flex().flex_wrap().gap_1();
                        for item in items {
                            let c = schema.and_then(|sc| sc.option_color(&item)).unwrap_or(0);
                            wrap = wrap.child(render_colored_pill(&item, c, None, dark));
                        }
                        wrap.into_any_element()
                    }
                    _ => div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px(11.5))
                        .text_color(muted)
                        .child(format!("{}:", column_label(col, schema)))
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_color(text_color)
                                .child(val.as_plain_text()),
                        )
                        .into_any_element(),
                },
            };

            card = card.child(val_el);
        }

        if can_drag_write {
            let drag = KanbanCardDrag {
                path: row.path.clone(),
                title: row.title.clone(),
                from_group: current_group.to_owned(),
            };
            card = card.on_drag(drag, |d, _offset, _, cx| {
                let title = d.title.clone();
                cx.new(move |_| KanbanCardDragPreview { title })
            });
        }

        // Context menu for quick open / move column
        let ctx_entity = cx.entity();
        let ctx_path = row.path.clone();
        let ctx_groups: Vec<(String, String)> = all_groups
            .iter()
            .filter(|g| g.key != current_group)
            .map(|g| {
                let lbl = if g.key == UNSET_GROUP_KEY {
                    i18n_db::KANBAN_UNSET.get().to_owned()
                } else {
                    g.label.clone()
                };
                (g.key.clone(), lbl)
            })
            .collect();
        let ctx_group_col = group_col.clone();
        card.folio_context_menu(move |menu, _, _| {
            let p_split = ctx_path.clone();
            let p_tab = ctx_path.clone();
            let ent_split = ctx_entity.clone();
            let ent_tab = ctx_entity.clone();
            let mut m = menu
                .min_w(px(172.))
                .item(
                    FolioMenuItem::new(i18n_db::BTN_OPEN_SPLIT.get())
                        .icon(IconName::Columns2)
                        .on_click(move |_, _, cx| {
                            ent_split.update(cx, |_, cx| {
                                cx.emit(DatabaseEvent::OpenDocument {
                                    path: p_split.clone(),
                                    in_reading_pane: true,
                                });
                            });
                        }),
                )
                .item(
                    FolioMenuItem::new(i18n_db::BTN_OPEN_TAB.get())
                        .icon(IconName::ExternalLink)
                        .on_click(move |_, _, cx| {
                            ent_tab.update(cx, |_, cx| {
                                cx.emit(DatabaseEvent::OpenDocument {
                                    path: p_tab.clone(),
                                    in_reading_pane: false,
                                });
                            });
                        }),
                );
            if can_drag_write && !ctx_groups.is_empty() {
                m = m.separator();
                for (target_key, target_label) in &ctx_groups {
                    let ent = ctx_entity.clone();
                    let path = ctx_path.clone();
                    let g_col = ctx_group_col.clone();
                    let t_key = target_key.clone();
                    let label = format!("→ {target_label}");
                    m = m.item(FolioMenuItem::new(label).on_click(move |_, _, cx| {
                        ent.update(cx, |this, cx| {
                            this.move_kanban_card(&path, &g_col, group_ty, &t_key, cx);
                        });
                    }));
                }
            }
            m
        })
        .into_any_element()
    }

    fn render_kanban_empty_setup(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let palette = active_palette();
        let bg = gpui_kit::rgb(palette.surface);
        let panel_bg = gpui_kit::rgb(palette.background);
        let border = gpui_kit::rgb(palette.border);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);

        div()
            .flex_1()
            .min_h_0()
            .bg(panel_bg)
            .p_6()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .max_w(px(460.))
                    .p_5()
                    .rounded(px(10.))
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_medium()
                            .text_color(text_color)
                            .child(i18n_db::KANBAN_EMPTY_NO_SELECT_TITLE.get()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(muted)
                            .child(i18n_db::KANBAN_EMPTY_NO_SELECT_DESC.get()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("db-kb-create-status")
                                    .primary()
                                    .compact()
                                    .with_size(px(13.))
                                    .label(i18n_db::KANBAN_CREATE_STATUS_BTN.get())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.create_default_status_for_kanban(cx);
                                    })),
                            )
                            .child(
                                Button::new("db-kb-group-folder")
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .label(i18n_db::builtin_label(BuiltInColumn::Folder))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.document.active_view_mut().kanban_group_by =
                                            Some(ColumnKey::BuiltIn(BuiltInColumn::Folder));
                                        this.recompute_query();
                                        this.emit_document_change(cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn create_default_status_for_kanban(&mut self, cx: &mut Context<Self>) {
        if self.document.property_schema("status").is_none() {
            self.document.properties.push(PropertySchema {
                key: "status".to_owned(),
                label: None,
                ty: PropertyType::Select,
                options: vec![
                    SelectOption {
                        value: "待办".to_owned(),
                        color: 0,
                    },
                    SelectOption {
                        value: "进行中".to_owned(),
                        color: 1,
                    },
                    SelectOption {
                        value: "已完成".to_owned(),
                        color: 2,
                    },
                ],
            });
            self.ensure_view_has_column(ColumnKey::Property("status".to_owned()), 124.0);
        }
        self.document.active_view_mut().kanban_group_by =
            Some(ColumnKey::Property("status".to_owned()));
        self.recompute_query();
        self.emit_document_change(cx);
        cx.notify();
    }

    fn drop_kanban_card(
        &mut self,
        dragged: &KanbanCardDrag,
        group_col: &ColumnKey,
        group_ty: PropertyType,
        target_group: &str,
        cx: &mut Context<Self>,
    ) {
        if dragged.from_group == target_group {
            return;
        }
        self.move_kanban_card(&dragged.path, group_col, group_ty, target_group, cx);
    }

    fn move_kanban_card(
        &mut self,
        path: &str,
        group_col: &ColumnKey,
        group_ty: PropertyType,
        target_group: &str,
        cx: &mut Context<Self>,
    ) {
        let ColumnKey::Property(prop_key) = group_col else {
            return;
        };
        let value = if target_group == UNSET_GROUP_KEY {
            CellValue::Empty
        } else if group_ty == PropertyType::Bool {
            CellValue::Bool(target_group == "true")
        } else {
            CellValue::Text(target_group.to_owned())
        };
        cx.emit(DatabaseEvent::SetProperty {
            path: path.to_owned(),
            key: prop_key.clone(),
            value,
        });
        cx.notify();
    }

    pub(crate) fn commit_kanban_new_group(&mut self, cx: &mut Context<Self>) {
        let name = self.option_search_input.read(cx).value().trim().to_owned();
        self.overlay = ActiveOverlay::None;
        if name.is_empty() {
            cx.notify();
            return;
        }
        if let Some(ColumnKey::Property(key)) = self.document.active_view().kanban_group_by.clone()
            && let Some(schema) = self.document.property_schema_mut(&key)
        {
            schema.ensure_option(&name);
            self.recompute_query();
            self.emit_document_change(cx);
        }
        cx.notify();
    }
}
