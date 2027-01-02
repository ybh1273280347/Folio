//! Card content, field editors and pointer interactions.
use super::*;

impl DatabasePane {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_board_card(
        &self,
        lane_idx: usize,
        card_pos: usize,
        row: &DocumentRow,
        lane_key: &GroupKey,
        fallback_card_w: f32,
        view_id: &str,
        card_fields: &[ColumnKey],
        is_focused: bool,
        hidden_for_settle: bool,
        dark: bool,
        db_type: DbType,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let hover_bg = gpui_kit::rgb(palette.text).opacity(if dark { 0.09 } else { 0.055 });

        let path = row.path.clone();
        let group_str = SharedString::from(lane_key.board_key());
        let is_selected = self.selected_rows.contains(&path);
        let has_any_selection = !self.selected_rows.is_empty();
        let is_being_dragged = self.board_opt().is_some_and(|b| {
            b.card_drag
                .as_ref()
                .is_some_and(|d| d.active && d.paths.iter().any(|p| p == &path))
        });
        let card_grp = SharedString::from(format!("db-bcard-grp-{lane_idx}-{card_pos}"));
        let card_anchor = format!("card:{view_id}:{group_str}:{path}");
        let card_anchor_drag = card_anchor.clone();

        let path_open = path.clone();
        let lane_for_focus = lane_key.clone();
        let path_focus = path.clone();
        let title_drag = row.title.clone();
        let path_select = path.clone();
        let group_select = group_str.clone();
        let path_main_tab = path.clone();
        let path_menu = path.clone();
        let group_menu = group_str.clone();
        let path_rclick = path.clone();
        let group_rclick = group_str.clone();

        let menu_btn_key = format!("db-bcard-menu-{lane_idx}-{card_pos}");
        let menu_btn_key_click = menu_btn_key.clone();
        let menu_open_here = self.overlay_trigger_key.as_deref() == Some(menu_btn_key.as_str())
            && matches!(self.overlay, ActiveOverlay::RowMenu { .. });

        // Optional metadata items (only rendered when user explicitly enables card fields).
        let mut field_items: Vec<AnyElement> = Vec::new();
        for (f_idx, col) in card_fields.iter().enumerate() {
            if col.is_primary() {
                continue;
            }
            if let Some(item) = self.render_board_card_field(
                row,
                col,
                &group_str,
                lane_idx,
                card_pos,
                f_idx,
                dark,
                db_type,
                cx,
            ) {
                field_items.push(item);
            }
        }

        // Weakest effective card chrome: pure white surface + near-invisible hairline, zero static shadow.
        let card_bg = if is_selected {
            palette.accent_alpha(0.07)
        } else {
            palette.paper_surface()
        };
        let hairline_border = gpui_kit::rgb(palette.text).opacity(if dark { 0.08 } else { 0.055 });
        let hover_border = gpui_kit::rgb(palette.text).opacity(if dark { 0.18 } else { 0.13 });
        let card_border = if is_selected || is_focused {
            accent.opacity(0.65)
        } else {
            hairline_border
        };

        // Fixed left slot: file icon normally, swaps in-place to checkbox on hover/selection.
        let show_checkbox_always = is_selected || has_any_selection;
        let leading_slot = div()
            .id(SharedString::from(format!(
                "db-bcard-chk-{lane_idx}-{card_pos}"
            )))
            .relative()
            .mt(px(2.))
            .size(px(16.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_row_selection(
                    &path_select,
                    group_select.clone(),
                    ev.modifiers().shift,
                    cx,
                );
            }))
            .when(!show_checkbox_always, |slot| {
                slot.child(
                    div()
                        .opacity(1.)
                        .group_hover(card_grp.clone(), |s| s.opacity(0.))
                        .child(crate::ui::file_icon(&row.path, false, false)),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!show_checkbox_always, |d| {
                        d.opacity(0.)
                            .group_hover(card_grp.clone(), |s| s.opacity(1.))
                    })
                    .child(
                        div()
                            .size(px(14.))
                            .rounded(px(3.5))
                            .border_1()
                            .border_color(if is_selected {
                                accent
                            } else {
                                muted.opacity(0.45)
                            })
                            .bg(if is_selected {
                                accent
                            } else {
                                palette.paper_surface()
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(is_selected, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(10.))
                                        .text_color(gpui_kit::rgb(palette.on_accent)),
                                )
                            }),
                    ),
            );

        div()
            .id(SharedString::from(format!("db-bcard-{lane_idx}-{card_pos}")))
            .group(card_grp.clone())
            .relative()
            .w_full()
            .px(px(10.))
            .py(px(9.))
            .rounded(RADIUS.control)
            .bg(card_bg)
            .border_1()
            .border_color(card_border)
            .when(is_being_dragged, |d| d.opacity(0.28))
            .when(hidden_for_settle, |d| d.opacity(0.))
            .cursor_pointer()
            .hover(move |s| {
                if is_selected || is_focused {
                    s
                } else {
                    s.border_color(hover_border)
                }
            })
            .child(self.anchor_marker(card_anchor))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Some(board) = this.board_opt_mut() {
                        board.focused_card = Some((path_focus.clone(), lane_for_focus.clone()));
                    }
                    this.focus_handle.focus(window, cx);
                    this.begin_board_card_drag(
                        path_focus.clone(),
                        title_drag.clone(),
                        lane_for_focus.clone(),
                        &card_anchor_drag,
                        fallback_card_w,
                        ev.position,
                        cx,
                    );
                }),
            )
            // Click opens document in right reading pane (matching Notion side-peek & Table view).
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if let Some(board) = this.board_opt_mut()
                    && board.suppress_next_card_click
                {
                    board.suppress_next_card_click = false;
                    return;
                }
                if ev.modifiers().shift {
                    this.toggle_row_selection(&path_open, group_str.clone(), true, cx);
                    return;
                }
                let open_in_main_tab =
                    ev.modifiers().control || ev.modifiers().alt || ev.modifiers().platform;
                cx.emit(DatabaseEvent::OpenDocument {
                    path: path_open.clone(),
                    in_reading_pane: !open_in_main_tab,
                });
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_overlay_at(
                        ev.position,
                        gpui::Anchor::TopLeft,
                        ActiveOverlay::RowMenu {
                            path: path_rclick.clone(),
                            group: group_rclick.clone(),
                        },
                        cx,
                    );
                }),
            )
            .flex()
            .flex_col()
            .gap(px(6.))
            // Card title row: fixed leading icon + clean title
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(SPACING.inline)
                    .child(leading_slot)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(db_type.body))
                            .font_medium()
                            .line_height(px(db_type.body * 1.38))
                            .text_color(text_color)
                            .line_clamp(2)
                            .child(row.title.clone()),
                    ),
            )
            // Frameless hover actions blended seamlessly into top-right of the card (no mini-card chrome).
            .child(
                div()
                    .absolute()
                    .top(px(6.))
                    .right(px(6.))
                    .pl(px(6.))
                    .rounded(RADIUS.chip)
                    .bg(card_bg)
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .when(!menu_open_here, |d| {
                        d.opacity(0.)
                            .group_hover(card_grp, |s| s.opacity(1.))
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "db-bcard-open-tab-{lane_idx}-{card_pos}"
                            )))
                            .size(px(22.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(muted)
                            .hover(move |s| s.bg(hover_bg).text_color(text_color))
                            .folio_tooltip("db-board", i18n_db::ROW_MENU_OPEN_TAB.get())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(DatabaseEvent::OpenDocument {
                                    path: path_main_tab.clone(),
                                    in_reading_pane: false,
                                });
                            }))
                            .child(crate::ui::icon(IconName::ExternalLink).size(px(12.))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(menu_btn_key.clone()))
                            .relative()
                            .size(px(22.))
                            .rounded(px(4.))
                            .when(menu_open_here, |d| d.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(if menu_open_here { text_color } else { muted })
                            .hover(move |s| s.bg(hover_bg).text_color(text_color))
                            .child(self.anchor_marker(menu_btn_key))
                            .folio_tooltip("db-board", i18n_db::ROW_ACTIONS_TOOLTIP.get())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_anchored_overlay(
                                    &menu_btn_key_click,
                                    true,
                                    ActiveOverlay::RowMenu {
                                        path: path_menu.clone(),
                                        group: group_menu.clone(),
                                    },
                                    cx,
                                );
                            }))
                            .child(crate::ui::icon(IconName::Ellipsis).size(px(12.5))),
                    ),
            )
            // Compact flat metadata block (only shown if user explicitly turns on card fields).
            .when(!field_items.is_empty(), |card| {
                card.child(
                    div()
                        .pl(px(24.))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(8.))
                        .gap_y(px(3.))
                        .children(field_items),
                )
            })
            .into_any_element()
    }

    /// Flat, unboxed metadata items suited to each property type — no nested mini-cards inside cards.
    #[allow(clippy::too_many_arguments)]
    fn render_board_card_field(
        &self,
        row: &DocumentRow,
        col: &ColumnKey,
        group_str: &str,
        lane_idx: usize,
        card_pos: usize,
        field_idx: usize,
        dark: bool,
        db_type: DbType,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let ty = self.document.column_type(col);
        let cell_val = row.cell_value(col, Some(ty));
        if cell_val.is_empty() {
            return None;
        }

        let trigger_key = self.cell_anchor_key(&row.path, col, group_str);
        let chip_id = SharedString::from(format!("db-bfield-{lane_idx}-{card_pos}-{field_idx}"));
        let path = row.path.clone();

        match col {
            ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                if row.tags.is_empty() {
                    return None;
                }
                let trig = trigger_key.clone();
                let mut group = div()
                    .id(chip_id)
                    .relative()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .child(self.anchor_marker(trigger_key))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_tags_editor(vec![path.clone()], &trig, false, window, cx);
                    }));
                for tag in row.tags.iter().take(3) {
                    let (_, fg) = pill_colors(self.tag_color_for_name(tag), dark);
                    group = group.child(
                        div()
                            .text_size(px(db_type.meta))
                            .text_color(fg.opacity(0.85))
                            .child(format!("#{tag}")),
                    );
                }
                if row.tags.len() > 3 {
                    group = group.child(
                        div()
                            .text_size(px(db_type.meta))
                            .text_color(muted)
                            .child(format!("+{}", row.tags.len() - 3)),
                    );
                }
                Some(group.into_any_element())
            }
            ColumnKey::BuiltIn(BuiltInColumn::Kind) => Some(
                div()
                    .text_size(px(db_type.meta))
                    .text_color(muted)
                    .child(row_kind_display(row.kind, &row.path))
                    .into_any_element(),
            ),
            ColumnKey::BuiltIn(BuiltInColumn::Folder) => {
                let trig = trigger_key.clone();
                Some(
                    div()
                        .id(chip_id)
                        .relative()
                        .max_w(px(140.))
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .cursor_pointer()
                        .text_size(px(db_type.meta))
                        .text_color(muted)
                        .hover(move |s| s.text_color(text_color))
                        .child(self.anchor_marker(trigger_key))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_folder_editor(vec![path.clone()], &trig, false, window, cx);
                        }))
                        .child(
                            crate::ui::icon(IconName::Folder)
                                .size(px(10.5))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(row.folder.clone()),
                        )
                        .into_any_element(),
                )
            }
            ColumnKey::BuiltIn(BuiltInColumn::Modified) => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .text_size(px(db_type.meta))
                    .text_color(muted)
                    .child(crate::ui::icon(IconName::Clock).size(px(10.5)))
                    .child(cell_val.as_plain_text())
                    .into_any_element(),
            ),
            ColumnKey::Property(prop_key) => {
                let schema = self.document.property_schema(prop_key);
                let prop_key_owned = prop_key.clone();
                let trig = trigger_key.clone();
                match ty {
                    PropertyType::Select | PropertyType::MultiSelect => {
                        let multi = ty == PropertyType::MultiSelect;
                        let values: Vec<String> = match &cell_val {
                            CellValue::List(items) => items.clone(),
                            other => {
                                let s = other.as_plain_text();
                                if s.is_empty() { Vec::new() } else { vec![s] }
                            }
                        };
                        if values.is_empty() {
                            return None;
                        }
                        let mut wrap = div()
                            .id(chip_id)
                            .relative()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .child(self.anchor_marker(trigger_key))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_select_editor(
                                    &path,
                                    &prop_key_owned,
                                    multi,
                                    &trig,
                                    window,
                                    cx,
                                );
                            }));
                        for val in values.iter().take(3) {
                            let color = schema.and_then(|s| s.option_color(val)).unwrap_or(0);
                            let (_, fg) = pill_colors(color, dark);
                            wrap = wrap.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(db_type.meta))
                                    .text_color(fg.opacity(0.9))
                                    .child(div().size(px(5.5)).rounded_full().bg(fg))
                                    .child(val.clone()),
                            );
                        }
                        Some(wrap.into_any_element())
                    }
                    PropertyType::Date => Some(
                        div()
                            .id(chip_id)
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .cursor_pointer()
                            .text_size(px(db_type.meta))
                            .text_color(muted)
                            .hover(move |s| s.text_color(text_color))
                            .child(self.anchor_marker(trigger_key))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_date_editor(&path, &prop_key_owned, &trig, window, cx);
                            }))
                            .child(crate::ui::icon(IconName::Clock).size(px(10.5)))
                            .child(cell_val.as_plain_text())
                            .into_any_element(),
                    ),
                    PropertyType::Bool => {
                        let checked = matches!(cell_val, CellValue::Bool(true));
                        let label = column_label(col, schema);
                        Some(
                            div()
                                .id(chip_id)
                                .flex()
                                .items_center()
                                .gap(px(3.))
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .text_color(if checked { accent } else { muted })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(DatabaseEvent::SetProperty {
                                        path: path.clone(),
                                        key: prop_key_owned.clone(),
                                        value: CellValue::Bool(!checked),
                                    });
                                }))
                                .child(
                                    crate::ui::icon(if checked {
                                        IconName::Check
                                    } else {
                                        IconName::Square
                                    })
                                    .size(px(11.)),
                                )
                                .child(label)
                                .into_any_element(),
                        )
                    }
                    PropertyType::Text | PropertyType::Number | PropertyType::Url => {
                        let text = cell_val.as_plain_text();
                        let label = column_label(col, schema);
                        Some(
                            div()
                                .max_w(px(160.))
                                .flex()
                                .items_center()
                                .gap(px(3.))
                                .overflow_hidden()
                                .text_size(px(db_type.meta))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_color(muted.opacity(0.75))
                                        .child(format!("{label}:")),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .text_color(muted)
                                        .child(text),
                                )
                                .into_any_element(),
                        )
                    }
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Title | BuiltInColumn::Backlinks) => None,
        }
    }
}
