//! Cell rendering, inline editors, nested dropdowns, and anchored property/column/stat popovers.

use std::collections::BTreeSet;

use chrono::{Datelike, Duration, Local, NaiveDate};
use folio_ui::DropdownSearchField;
use gpui::{
    Anchor, ClickEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollDelta, ScrollEvent,
    ScrollHandle,
};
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
    model::{
        BuiltInColumn, CellValue, ColumnKey, ColumnStat, DocumentRow, PropertySchema,
        PropertyType, SelectOption, row_matches_source,
    },
    pane::{ActiveOverlay, DatabaseEvent, DatabasePane, DbType, DropdownItem},
    query::{
        ColumnQuickFilter, DatePreset, MultiFilterMode, format_relative_date_str,
        format_relative_timestamp_ms, sort_folders_by_lca,
    },
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{TAG_COLORS, popover_card, SPACING},
};

fn wrap_cell_hscroll(
    content: AnyElement,
    is_selected: bool,
    scroll_id: SharedString,
    scroll_handle: &ScrollHandle,
) -> AnyElement {
    if !is_selected {
        return content;
    }
    div()
        .id(scroll_id)
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .track_scroll(scroll_handle)
        .flex()
        .items_center()
        .child(content)
        .into_any_element()
}

pub(crate) fn property_type_icon(ty: PropertyType) -> IconName {
    match ty {
        PropertyType::Text => IconName::TextAlignStart,
        PropertyType::Number => IconName::Sigma,
        PropertyType::Select => IconName::CircleDot,
        PropertyType::MultiSelect => IconName::List,
        PropertyType::Date => IconName::Clock,
        PropertyType::Bool => IconName::ListTodo,
        PropertyType::Url => IconName::Link,
    }
}

pub(crate) fn column_icon(col: &ColumnKey, ty: PropertyType) -> IconName {
    match col {
        ColumnKey::BuiltIn(BuiltInColumn::Title) => IconName::FileText,
        ColumnKey::BuiltIn(BuiltInColumn::Kind) => IconName::Code,
        ColumnKey::BuiltIn(BuiltInColumn::Folder) => IconName::Folder,
        ColumnKey::BuiltIn(BuiltInColumn::Tags) => IconName::Tag,
        ColumnKey::BuiltIn(BuiltInColumn::Modified) => IconName::Clock,
        ColumnKey::BuiltIn(BuiltInColumn::Backlinks) => IconName::Link,
        ColumnKey::Property(_) => property_type_icon(ty),
    }
}

pub(crate) fn column_label(col: &ColumnKey, schema: Option<&PropertySchema>) -> String {
    match col {
        ColumnKey::BuiltIn(b) => i18n_db::builtin_label(*b).to_owned(),
        ColumnKey::Property(key) => schema
            .map(|s| s.display_name().to_owned())
            .unwrap_or_else(|| key.clone()),
    }
}

pub(crate) fn pill_colors(color: u8, dark: bool) -> (Rgba, Rgba) {
    let (_, bg_hex, fg_hex) = TAG_COLORS[(color as usize) % TAG_COLORS.len()];
    let bg = gpui_kit::rgb(bg_hex).opacity(if dark { 0.22 } else { 0.58 });
    let fg = gpui_kit::rgb(if dark { bg_hex } else { fg_hex });
    (bg, fg)
}

pub(crate) fn render_colored_pill(
    text: &str,
    color: u8,
    prefix: Option<&str>,
    dark: bool,
    font_size: f32,
) -> AnyElement {
    let (bg, fg) = pill_colors(color, dark);
    let is_tag = prefix.is_some();
    div()
        .h(px(21.))
        .px(SPACING.inset_compact)
        .map(|d| if is_tag { d.rounded_full() } else { d.rounded(px(5.)) })
        .bg(bg)
        .border_1()
        .border_color(fg.opacity(if dark { 0.22 } else { 0.14 }))
        .flex()
        .items_center()
        .gap(SPACING.inline_tight)
        .max_w_full()
        .overflow_hidden()
        .text_size(px(font_size))
        .font_medium()
        .text_color(fg)
        .when_some(prefix, |d, p| {
            d.child(div().text_color(fg.opacity(0.65)).child(p.to_owned()))
        })
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .child(text.to_owned()),
        )
        .into_any_element()
}

fn tag_color_swatches(
    id_prefix: &'static str,
    selected: u8,
    dark: bool,
    on_select: impl Fn(&mut DatabasePane, u8, &mut Context<DatabasePane>) + Clone + 'static,
    cx: &Context<DatabasePane>,
) -> Div {
    let mut swatches = div()
        .flex()
        .items_center()
        .gap(SPACING.inline)
        .px(SPACING.inset_compact)
        .pb(SPACING.inline_tight);
    for slot in 0..TAG_COLORS.len() as u8 {
        let (bg, fg) = pill_colors(slot, dark);
        let is_cur = selected == slot;
        let title = TAG_COLORS[slot as usize].0.get();
        let on_select = on_select.clone();
        swatches = swatches.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-{slot}")))
                .size(px(18.))
                .rounded_full()
                .bg(bg)
                .border_1()
                .border_color(if is_cur { fg } else { fg.opacity(0.22) })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.border_color(fg))
                .tooltip(move |w, cx| crate::ui::tooltip(title, w, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    on_select(this, slot, cx);
                }))
                .when(is_cur, |d| {
                    d.child(
                        crate::ui::icon(IconName::Check)
                            .size(px(11.))
                            .text_color(fg),
                    )
                }),
        );
    }
    swatches
}

impl DatabasePane {
    pub(crate) fn tag_color_for_name(&self, name: &str) -> u8 {
        self.tags
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
            .map(|t| t.color)
            .unwrap_or(0)
    }

    pub(crate) fn attach_dismiss_outside(
        &self,
        card: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let anchors = self.anchors.clone();
        let trigger_key = self.overlay_trigger_key.clone();
        card.on_mouse_down_out(cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
            if this.dropdown.is_some() {
                return;
            }
            if let Some(key) = &trigger_key
                && let Some(b) = anchors.borrow().get(key)
                && b.contains(&ev.position)
            {
                return;
            }
            this.close_overlay(None, cx);
        }))
    }

    pub(crate) fn render_dropdown(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<(Point<Pixels>, Anchor, usize, AnyElement)> {
        let d = self.dropdown.as_ref()?;
        let palette = active_palette();
        let dark = palette.is_dark();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);

        let anchors = self.anchors.clone();
        let trigger_key = d.trigger_key.clone();
        let keep_open = d.keep_open;
        let on_pick = d.on_pick.clone();

        let mut list = div()
            .id("db-dropdown-list")
            .max_h(px(260.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(SPACING.none);

        for (ix, item) in d.items.iter().enumerate() {
            let pick = on_pick.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("db-drop-item-{ix}")))
                    .h(px(28.))
                    .px(SPACING.inset_compact)
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        pick(this, ix, window, cx);
                        if !keep_open {
                            this.dropdown = None;
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .when_some(item.icon, |row, ic| {
                                row.child(
                                    crate::ui::icon(ic)
                                        .size(px(13.))
                                        .flex_shrink_0()
                                        .text_color(muted),
                                )
                            })
                            .child(if let Some(color) = item.pill_color {
                                render_colored_pill(
                                    &item.label,
                                    color,
                                    item.pill_prefix,
                                    dark,
                                    db_type.pill,
                                )
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_size(px(db_type.header))
                                    .text_color(text_color)
                                    .child(item.label.clone())
                                    .into_any_element()
                            }),
                    )
                    .when(item.checked, |row| {
                        row.child(
                            crate::ui::icon(IconName::Check)
                                .size(px(13.))
                                .flex_shrink_0()
                                .text_color(accent),
                        )
                    }),
            );
        }

        let card = popover_card("db-dropdown")
            .w(px(d.width))
            .p(SPACING.inline_tight)
            .on_mouse_down_out(cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                if let Some(b) = anchors.borrow().get(&trigger_key)
                    && b.contains(&ev.position)
                {
                    return;
                }
                this.close_dropdown(cx);
            }))
            .child(list);

        Some((d.pos, d.corner, d.seq, card.into_any_element()))
    }

    pub(crate) fn render_table_cell(
        &self,
        row: &DocumentRow,
        col: &ColumnKey,
        row_idx: usize,
        col_idx: usize,
        db_type: DbType,
        group_key: &SharedString,
        row_group: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let dark = palette.is_dark();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let hover_bg = gpui_kit::rgb(palette.hover);

        let ty = self.document.column_type(col);
        let schema = match col {
            ColumnKey::Property(k) => self.document.property_schema(k),
            _ => None,
        };
        let cell_val = row.cell_value(col, Some(ty));
        let is_selected = self
            .selected_cell
            .as_ref()
            .is_some_and(|(p, c, g)| p == &row.path && c == col && g == group_key);
        let is_editing = is_selected
            && self
                .editing_cell
                .as_ref()
                .is_some_and(|(p, c)| p == &row.path && c == col);

        let path = row.path.clone();
        let col_clone = col.clone();
        let cell_id = SharedString::from(format!("db-cell-{row_idx}-{col_idx}"));
        let cell_anchor = Self::cell_anchor_key(&row.path, col, group_key);

        if is_editing {
            return div()
                .id(cell_id)
                .size_full()
                .px(SPACING.inset)
                .flex()
                .items_center()
                .border_2()
                .border_color(accent)
                .bg(gpui_kit::rgb(palette.surface))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(&self.cell_input)
                        .appearance(false)
                        .bordered(false)
                        .px(SPACING.none)
                        .py(SPACING.none)
                        .h(px(24.))
                        .text_size(px(db_type.body))
                        .text_color(text_color),
                )
                .into_any_element();
        }

        let inner: AnyElement = match col {
            ColumnKey::BuiltIn(BuiltInColumn::Title) => {
                let menu_path = row.path.clone();
                let check_path = row.path.clone();
                let menu_anchor_key = format!("row-menu:{group_key:?}:{}", row.path);
                let menu_group = group_key.clone();
                let check_group = group_key.clone();
                let title_group = group_key.clone();
                let click_title_path = row.path.clone();
                let is_row_checked = self.selected_rows.contains(&row.path);
                let has_any_selection = !self.selected_rows.is_empty();
                let row_group_cb = row_group.clone();
                div()
                    .id(SharedString::from(format!("db-title-inner-{row_idx}")))
                    .size_full()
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
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-row-check-{row_idx}")))
                                    .size(px(14.))
                                    .flex_shrink_0()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(if is_row_checked {
                                        accent
                                    } else {
                                        muted.opacity(0.45)
                                    })
                                    .bg(if is_row_checked {
                                        accent
                                    } else {
                                        gpui::transparent_black().into()
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .when(!is_row_checked && !has_any_selection, |d| {
                                        d.opacity(0.)
                                            .group_hover(row_group_cb, |s| s.opacity(1.))
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_row_selection(
                                            &check_path,
                                            check_group.clone(),
                                            ev.modifiers().shift,
                                            cx,
                                        );
                                    }))
                                    .when(is_row_checked, |d| {
                                        d.child(
                                            crate::ui::icon(IconName::Check)
                                                .size(px(10.))
                                                .text_color(gpui_kit::rgb(palette.on_accent)),
                                        )
                                    }),
                            )
                            .child(crate::ui::file_icon(&row.path, false, false))
                            .child(wrap_cell_hscroll(
                                div()
                                    .when(!is_selected, |d| {
                                        d.flex_1().min_w_0().overflow_hidden().text_ellipsis()
                                    })
                                    .text_size(px(db_type.body))
                                    .font_medium()
                                    .text_color(text_color)
                                    .whitespace_nowrap()
                                    .child(row.title.clone())
                                    .into_any_element(),
                                is_selected,
                                SharedString::from(format!("db-cell-scroll-{row_idx}-{col_idx}")),
                                &self.selected_cell_scroll,
                            )),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .opacity(0.)
                            .group_hover(row_group, |s| s.opacity(1.))
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-row-menu-{row_idx}")))
                                    .relative()
                                    .size(px(22.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                    .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                                    .cursor_pointer()
                                    .tooltip(|w, cx| {
                                        crate::ui::tooltip(
                                            i18n_db::ROW_ACTIONS_TOOLTIP.get(),
                                            w,
                                            cx,
                                        )
                                    })
                                    .child(self.anchor_marker(menu_anchor_key.clone()))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_anchored_overlay(
                                            &menu_anchor_key,
                                            true,
                                            ActiveOverlay::RowMenu {
                                                path: menu_path.clone(),
                                                group: menu_group.clone(),
                                            },
                                            cx,
                                        );
                                    }))
                                    .child(
                                        crate::ui::icon(IconName::Ellipsis).size(px(12.5)),
                                    ),
                            ),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if ev.click_count() >= 2 {
                            this.select_cell(
                                click_title_path.clone(),
                                col_clone.clone(),
                                title_group.clone(),
                                window,
                                cx,
                            );
                            cx.emit(DatabaseEvent::OpenDocument {
                                path: click_title_path.clone(),
                                in_reading_pane: true,
                            });
                        } else if this.selected_cell.as_ref().is_some_and(|(p, c, g)| {
                            p == &click_title_path && c == &col_clone && g == &title_group
                        }) {
                            this.clear_selected_cell(cx);
                        } else {
                            this.select_cell(
                                click_title_path.clone(),
                                col_clone.clone(),
                                title_group.clone(),
                                window,
                                cx,
                            );
                        }
                    }))
                    .into_any_element()
            }
            ColumnKey::BuiltIn(BuiltInColumn::Kind) => {
                let kind_str = super::model::row_kind_display(row.kind, &row.path);
                div()
                    .h(px(20.))
                    .px(SPACING.inset_compact)
                    .rounded(px(4.))
                    .bg(palette.paper_header())
                    .border_1()
                    .border_color(palette.subtle_border())
                    .text_size(px(10.5))
                    .font_medium()
                    .text_color(muted)
                    .flex()
                    .items_center()
                    .child(kind_str)
                    .into_any_element()
            }
            ColumnKey::BuiltIn(BuiltInColumn::Folder | BuiltInColumn::Modified) => {
                let relative_time = matches!(col, ColumnKey::BuiltIn(BuiltInColumn::Modified))
                    && self
                        .document
                        .active_view()
                        .columns
                        .iter()
                        .find(|c| &c.key == col)
                        .is_some_and(|c| c.relative_time);
                let display_text = if relative_time {
                    format_relative_timestamp_ms(row.modified_ms, Local::now().timestamp_millis())
                } else {
                    cell_val.as_plain_text()
                };
                wrap_cell_hscroll(
                    div()
                        .when(!is_selected, |d| {
                            d.w_full().min_w_0().overflow_hidden().text_ellipsis()
                        })
                        .text_size(px(db_type.header))
                        .text_color(muted)
                        .whitespace_nowrap()
                        .child(display_text)
                        .into_any_element(),
                    is_selected,
                    SharedString::from(format!("db-cell-scroll-{row_idx}-{col_idx}")),
                    &self.selected_cell_scroll,
                )
            }
            ColumnKey::BuiltIn(BuiltInColumn::Backlinks) => div()
                .w_full()
                .text_size(px(db_type.header))
                .font_medium()
                .text_color(if row.backlinks > 0 { accent } else { muted })
                .text_right()
                .child(if row.backlinks > 0 {
                    row.backlinks.to_string()
                } else {
                    "—".to_owned()
                })
                .into_any_element(),
            ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                let mut row_div = div()
                    .when(!is_selected, |d| d.w_full().min_w_0().overflow_hidden())
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight);
                for tag in &row.tags {
                    row_div = row_div.child(render_colored_pill(
                        tag,
                        self.tag_color_for_name(tag),
                        Some("#"),
                        dark,
                        db_type.pill,
                    ));
                }
                wrap_cell_hscroll(
                    row_div.into_any_element(),
                    is_selected,
                    SharedString::from(format!("db-cell-scroll-{row_idx}-{col_idx}")),
                    &self.selected_cell_scroll,
                )
            }
            ColumnKey::Property(prop_key) => match ty {
                PropertyType::Bool => {
                    let checked = matches!(cell_val, CellValue::Bool(true));
                    let toggle_path = row.path.clone();
                    let toggle_key = prop_key.clone();
                    let toggle_group = group_key.clone();
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id(SharedString::from(format!("db-bool-{row_idx}-{col_idx}")))
                                .size(px(16.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(if checked {
                                    accent
                                } else {
                                    palette.card_border()
                                })
                                .bg(if checked {
                                    accent
                                } else {
                                    palette.paper_surface()
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.select_cell(
                                        toggle_path.clone(),
                                        ColumnKey::Property(toggle_key.clone()),
                                        toggle_group.clone(),
                                        window,
                                        cx,
                                    );
                                    cx.emit(DatabaseEvent::SetProperty {
                                        path: toggle_path.clone(),
                                        key: toggle_key.clone(),
                                        value: CellValue::Bool(!checked),
                                    });
                                }))
                                .children(checked.then(|| {
                                    crate::ui::icon(IconName::Check)
                                        .size(px(11.))
                                        .text_color(gpui_kit::rgb(palette.on_accent))
                                })),
                        )
                        .into_any_element()
                }
                PropertyType::Select => {
                    let text = cell_val.as_plain_text();
                    if text.is_empty() {
                        div().into_any_element()
                    } else {
                        let color = schema.and_then(|s| s.option_color(&text)).unwrap_or(0);
                        render_colored_pill(&text, color, None, dark, db_type.pill)
                    }
                }
                PropertyType::MultiSelect => {
                    let items: Vec<String> = match &cell_val {
                        CellValue::List(items) => items.clone(),
                        CellValue::Empty => Vec::new(),
                        other => {
                            let s = other.as_plain_text();
                            if s.is_empty() { Vec::new() } else { vec![s] }
                        }
                    };
                    let mut list = div()
                        .when(!is_selected, |d| d.w_full().min_w_0().overflow_hidden())
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight);
                    for item in items {
                        let color = schema.and_then(|s| s.option_color(&item)).unwrap_or(0);
                        list = list.child(render_colored_pill(
                            &item,
                            color,
                            None,
                            dark,
                            db_type.pill,
                        ));
                    }
                    wrap_cell_hscroll(
                        list.into_any_element(),
                        is_selected,
                        SharedString::from(format!("db-cell-scroll-{row_idx}-{col_idx}")),
                        &self.selected_cell_scroll,
                    )
                }
                PropertyType::Number => div()
                    .w_full()
                    .text_size(px(db_type.body))
                    .text_color(text_color)
                    .text_right()
                    .child(cell_val.as_plain_text())
                    .into_any_element(),
                PropertyType::Date => {
                    let relative_time = self
                        .document
                        .active_view()
                        .columns
                        .iter()
                        .find(|c| &c.key == col)
                        .is_some_and(|c| c.relative_time);
                    let raw = cell_val.as_plain_text();
                    let display = if relative_time {
                        format_relative_date_str(&raw, Local::now().date_naive())
                    } else {
                        raw
                    };
                    div()
                        .w_full()
                        .text_size(px(db_type.header))
                        .text_color(text_color)
                        .child(display)
                        .into_any_element()
                }
                PropertyType::Url => {
                    let url = cell_val.as_plain_text();
                    wrap_cell_hscroll(
                        div()
                            .when(!is_selected, |d| {
                                d.w_full().min_w_0().overflow_hidden().text_ellipsis()
                            })
                            .text_size(px(db_type.header))
                            .text_color(palette.link_color())
                            .underline()
                            .whitespace_nowrap()
                            .child(url)
                            .into_any_element(),
                        is_selected,
                        SharedString::from(format!("db-cell-scroll-{row_idx}-{col_idx}")),
                        &self.selected_cell_scroll,
                    )
                }
                PropertyType::Text => wrap_cell_hscroll(
                    div()
                        .when(!is_selected, |d| {
                            d.w_full().min_w_0().overflow_hidden().text_ellipsis()
                        })
                        .text_size(px(db_type.body))
                        .text_color(text_color)
                        .whitespace_nowrap()
                        .child(cell_val.as_plain_text())
                        .into_any_element(),
                    is_selected,
                    SharedString::from(format!("db-cell-scroll-{row_idx}-{col_idx}")),
                    &self.selected_cell_scroll,
                ),
            },
        };

        let click_path = path;
        let click_col = col.clone();
        let click_group = group_key.clone();
        let trigger_key_for_click = cell_anchor.clone();
        let mut cell = div()
            .id(cell_id)
            .relative()
            .size_full()
            .px(SPACING.inset)
            .flex()
            .items_center()
            .overflow_hidden()
            .when(is_selected, |d| {
                let scroll_handle = self.selected_cell_scroll.clone();
                d.border_2()
                    .border_color(accent)
                    .bg(palette.accent_alpha(0.05))
                    .on_scroll(move |ev: &ScrollEvent, _, cx| {
                        let (dx, dy) = match ev.delta {
                            ScrollDelta::Pixels(d) => (f32::from(d.x), f32::from(d.y)),
                            ScrollDelta::Lines(l) => (l.x * 36.0, l.y * 36.0),
                        };
                        let horiz = if dx.abs() > 0.01 {
                            dx
                        } else if ev.modifiers.shift {
                            dy
                        } else {
                            0.0
                        };
                        if horiz.abs() > 0.01 {
                            let max_x = f32::from(scroll_handle.max_offset().x).max(0.0);
                            if max_x > 0.5 {
                                let cur_x = f32::from(-scroll_handle.offset().x).max(0.0);
                                let next_x = (cur_x - horiz).clamp(0.0, max_x);
                                scroll_handle.set_offset(gpui::point(px(-next_x), px(0.)));
                                cx.stop_propagation();
                            }
                        }
                    })
            })
            .child(self.anchor_marker(cell_anchor))
            .child(inner);

        if !matches!(col, ColumnKey::BuiltIn(BuiltInColumn::Title)) {
            cell = cell.on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                cx.stop_propagation();
                if ev.modifiers().control
                    && matches!(ty, PropertyType::Url)
                    && let Some(row_data) = this.rows.iter().find(|r| r.path == click_path)
                {
                    let url = row_data.cell_value(&click_col, Some(ty)).as_plain_text();
                    if url.starts_with("http://") || url.starts_with("https://") {
                        this.select_cell(
                            click_path.clone(),
                            click_col.clone(),
                            click_group.clone(),
                            window,
                            cx,
                        );
                        cx.open_url(&url);
                        return;
                    }
                }
                if ev.click_count() < 2 {
                    if this.selected_cell.as_ref().is_some_and(|(p, c, g)| {
                        p == &click_path && c == &click_col && g == &click_group
                    }) {
                        this.clear_selected_cell(cx);
                    } else {
                        this.select_cell(
                            click_path.clone(),
                            click_col.clone(),
                            click_group.clone(),
                            window,
                            cx,
                        );
                    }
                    return;
                }

                this.select_cell(
                    click_path.clone(),
                    click_col.clone(),
                    click_group.clone(),
                    window,
                    cx,
                );
                match &click_col {
                    ColumnKey::BuiltIn(BuiltInColumn::Folder) => {
                        this.open_folder_editor(
                            vec![click_path.clone()],
                            &trigger_key_for_click,
                            false,
                            window,
                            cx,
                        );
                    }
                    ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                        this.open_tags_editor(
                            vec![click_path.clone()],
                            &trigger_key_for_click,
                            false,
                            window,
                            cx,
                        );
                    }
                    ColumnKey::Property(prop_key) => match ty {
                        PropertyType::Select => {
                            this.open_select_editor(
                                &click_path,
                                prop_key,
                                false,
                                &trigger_key_for_click,
                                window,
                                cx,
                            );
                        }
                        PropertyType::MultiSelect => {
                            this.open_select_editor(
                                &click_path,
                                prop_key,
                                true,
                                &trigger_key_for_click,
                                window,
                                cx,
                            );
                        }
                        PropertyType::Date => {
                            this.open_date_editor(
                                &click_path,
                                prop_key,
                                &trigger_key_for_click,
                                window,
                                cx,
                            );
                        }
                        PropertyType::Bool => {}
                        PropertyType::Text | PropertyType::Number | PropertyType::Url => {
                            this.start_editing_cell(&click_path, &click_col, window, cx);
                        }
                    },
                    _ => {}
                }
            }));
        }

        cell.into_any_element()
    }

    pub(crate) fn render_cell_overlay(
        &mut self,
        window: &mut Window,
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

        match self.overlay.clone() {
            ActiveOverlay::SelectEditor {
                path,
                key,
                multi,
                editing_option,
            } => {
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
                                .rounded(px(6.))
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
                                .rounded(px(5.))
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

                let mut list = div()
                    .id("db-select-list")
                    .max_h(px(230.))
                    .overflow_y_scroll()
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
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("db-opt-{ix}")))
                            .group(row_grp.clone())
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(px(6.))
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
                                    .rounded(px(4.))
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
                    .child(list);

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
                            .rounded(px(6.))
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
            ActiveOverlay::TagsEditor { paths } => {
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

                let mut list = div()
                    .id("db-tags-list")
                    .max_h(px(230.))
                    .overflow_y_scroll()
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
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("db-tag-opt-{ix}")))
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(px(6.))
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
                        .rounded(px(6.))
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

                card = card.child(list);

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
                        .rounded(px(6.))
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
            ActiveOverlay::TagManager => {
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
                            .rounded(px(6.))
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

                let mut list = div()
                    .id("db-tag-manager-list")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(SPACING.none);

                if self.tags.is_empty() {
                    list = list.child(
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
                        list = list.child(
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
                        .rounded(px(6.))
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
                    list = list.child(row);

                    if showing_colors {
                        let color_tag_id = tag_id.clone();
                        list = list.child(tag_color_swatches(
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

                card = card.child(list);
                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::DateEditor {
                path,
                key,
                year,
                month,
            } => {
                let current_date_str = self.date_input.read(cx).value().trim().to_owned();
                let today = Local::now().date_naive();

                let first_of_month =
                    NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(today);
                let leading_blanks = first_of_month.weekday().num_days_from_monday() as usize;
                let days_in_month = days_in_ym(year, month);

                let mut grid = div().flex().flex_col().gap(SPACING.inline_tight);
                let weekday_row = ["一", "二", "三", "四", "五", "六", "日"];
                grid = grid.child(div().flex().children(weekday_row.into_iter().map(|w| {
                    div()
                        .w(px(30.))
                        .h(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(db_type.meta))
                        .text_color(muted)
                        .child(w)
                })));

                let total_cells = leading_blanks + days_in_month as usize;
                let rows_count = total_cells.div_ceil(7);
                for r in 0..rows_count {
                    let mut week = div().flex();
                    for c in 0..7 {
                        let cell_idx = r * 7 + c;
                        if cell_idx < leading_blanks
                            || cell_idx >= leading_blanks + days_in_month as usize
                        {
                            week = week.child(div().w(px(30.)).h(px(26.)));
                            continue;
                        }
                        let day = (cell_idx - leading_blanks + 1) as u32;
                        let iso = format!("{year:04}-{month:02}-{day:02}");
                        let is_selected = current_date_str.starts_with(&iso);
                        let is_today = today.year() == year
                            && today.month() == month
                            && today.day() == day;
                        let p = path.clone();
                        let k = key.clone();
                        week = week.child(
                            div()
                                .id(SharedString::from(format!("db-day-{day}")))
                                .w(px(30.))
                                .h(px(26.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(db_type.header))
                                .cursor_pointer()
                                .when(is_selected, |d| {
                                    d.bg(accent).text_color(gpui_kit::rgb(palette.on_accent))
                                })
                                .when(!is_selected && is_today, |d| {
                                    d.border_1().border_color(accent).text_color(accent)
                                })
                                .when(!is_selected && !is_today, |d| {
                                    d.text_color(text_color).hover(move |s| s.bg(hover_bg))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.emit(DatabaseEvent::SetProperty {
                                        path: p.clone(),
                                        key: k.clone(),
                                        value: CellValue::Date(iso.clone()),
                                    });
                                    this.close_overlay(None, cx);
                                }))
                                .child(format!("{day}")),
                        );
                    }
                    grid = grid.child(week);
                }

                let (prev_y, prev_m) = if month == 1 {
                    (year - 1, 12)
                } else {
                    (year, month - 1)
                };
                let (next_y, next_m) = if month == 12 {
                    (year + 1, 1)
                } else {
                    (year, month + 1)
                };
                let p_prev = path.clone();
                let k_prev = key.clone();
                let p_next = path.clone();
                let k_next = key.clone();

                let quick_btn = |id: &'static str,
                                 label: &'static str,
                                 date_opt: Option<NaiveDate>,
                                 p: String,
                                 k: String,
                                 cx: &mut Context<Self>| {
                    Button::new(id)
                        .ghost()
                        .compact()
                        .with_size(px(12.))
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let value = match date_opt {
                                Some(d) => CellValue::Date(d.format("%Y-%m-%d").to_string()),
                                None => CellValue::Empty,
                            };
                            cx.emit(DatabaseEvent::SetProperty {
                                path: p.clone(),
                                key: k.clone(),
                                value,
                            });
                            this.close_overlay(None, cx);
                        }))
                };

                let _ = Duration::zero();
                let card = popover_card("db-date-popover")
                    .w(px(238.))
                    .p(SPACING.inset)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(Input::new(&self.date_input))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("db-cal-prev")
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::ChevronLeft).size(px(13.)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.overlay = ActiveOverlay::DateEditor {
                                            path: p_prev.clone(),
                                            key: k_prev.clone(),
                                            year: prev_y,
                                            month: prev_m,
                                        };
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(px(db_type.body))
                                    .font_medium()
                                    .text_color(text_color)
                                    .child(format!("{year}-{month:02}")),
                            )
                            .child(
                                Button::new("db-cal-next")
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::ChevronRight).size(px(13.)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.overlay = ActiveOverlay::DateEditor {
                                            path: p_next.clone(),
                                            key: k_next.clone(),
                                            year: next_y,
                                            month: next_m,
                                        };
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(grid)
                    .child(
                        div()
                            .pt(SPACING.stack_tight)
                            .border_t_1()
                            .border_color(divider)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(quick_btn(
                                "db-date-today",
                                i18n_db::BTN_TODAY.get(),
                                Some(today),
                                path.clone(),
                                key.clone(),
                                cx,
                            ))
                            .child(quick_btn(
                                "db-date-clear",
                                i18n_db::BTN_CLEAR.get(),
                                None,
                                path,
                                key,
                                cx,
                            )),
                    );

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::ColumnMenu {
                col: col_key,
                renaming,
            } => {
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
                                .rounded(px(6.))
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
                                .rounded(px(5.))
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
                                .rounded(px(5.))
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
                            .rounded(px(4.))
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
            ActiveOverlay::StatMenu(col_key) => {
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
                            .rounded(px(5.))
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
            ActiveOverlay::FolderEditor { paths } => {
                let single_current_folder = (paths.len() == 1).then(|| {
                    self.rows
                        .iter()
                        .find(|r| r.path == paths[0])
                        .map(|r| r.folder.clone())
                        .unwrap_or_default()
                });
                let query = self
                    .option_search_input
                    .read(cx)
                    .value()
                    .trim()
                    .trim_matches(['/', '\\'])
                    .replace('\\', "/");
                let query_lc = query.to_lowercase();
                let known_folders = self.all_known_folders();
                let exact_match = query.is_empty()
                    || known_folders
                        .iter()
                        .any(|f| f.eq_ignore_ascii_case(&query));

                let mut list = div()
                    .id("db-folder-editor-list")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(SPACING.none);

                let root_label = i18n_db::QF_ROOT_FOLDER.get();
                if query_lc.is_empty() || root_label.to_lowercase().contains(&query_lc) {
                    let is_cur = single_current_folder.as_deref() == Some("");
                    let p = paths.clone();
                    list = list.child(
                        div()
                            .id("db-folder-opt-root")
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if !is_cur {
                                    cx.emit(DatabaseEvent::MoveFiles {
                                        paths: p.clone(),
                                        target_folder: String::new(),
                                    });
                                    this.clear_row_selection(cx);
                                }
                                this.close_overlay(Some(window), cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .text_size(px(db_type.header))
                                    .text_color(text_color)
                                    .child(
                                        crate::ui::icon(IconName::Folder)
                                            .size(px(13.))
                                            .text_color(muted),
                                    )
                                    .child(root_label),
                            )
                            .when(is_cur, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .text_color(accent),
                                )
                            }),
                    );
                }

                for (ix, folder) in known_folders.iter().enumerate() {
                    if !query_lc.is_empty() && !folder.to_lowercase().contains(&query_lc) {
                        continue;
                    }
                    let is_cur = single_current_folder.as_deref() == Some(folder.as_str());
                    let p = paths.clone();
                    let target = folder.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("db-folder-opt-{ix}")))
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if !is_cur {
                                    cx.emit(DatabaseEvent::MoveFiles {
                                        paths: p.clone(),
                                        target_folder: target.clone(),
                                    });
                                    this.clear_row_selection(cx);
                                }
                                this.close_overlay(Some(window), cx);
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
                                            .text_color(muted),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .text_size(px(db_type.header))
                                            .text_color(text_color)
                                            .child(folder.clone()),
                                    ),
                            )
                            .when(is_cur, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .flex_shrink_0()
                                        .text_color(accent),
                                )
                            }),
                    );
                }

                let mut card = popover_card("db-folder-editor")
                    .w(px(268.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(DropdownSearchField::new(&self.option_search_input))
                    .child(list);

                if !exact_match {
                    let p = paths.clone();
                    let target = query.clone();
                    card = card.child(
                        div()
                            .pt(SPACING.inline_tight)
                            .border_t_1()
                            .border_color(palette.subtle_border())
                            .child(
                                div()
                                    .id("db-folder-create-move")
                                    .h(px(28.))
                                    .px(SPACING.inset_compact)
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .cursor_pointer()
                                    .text_size(px(db_type.header))
                                    .text_color(accent)
                                    .hover(move |s| s.bg(palette.accent_alpha(0.10)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        cx.emit(DatabaseEvent::MoveFiles {
                                            paths: p.clone(),
                                            target_folder: target.clone(),
                                        });
                                        this.clear_row_selection(cx);
                                        this.close_overlay(Some(window), cx);
                                    }))
                                    .child(
                                        crate::ui::icon(IconName::Plus)
                                            .size(px(13.))
                                            .flex_shrink_0()
                                            .text_color(accent),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .child(format!(
                                                "{}{query}",
                                                i18n_db::CREATE_AND_MOVE_PREFIX.get()
                                            )),
                                    ),
                            ),
                    );
                }

                Some(self.attach_dismiss_outside(card, cx).into_any_element())
            }
            ActiveOverlay::RowMenu { path, group } => {
                let p_tab = path.clone();
                let p_split = path.clone();
                let p_tags = path.clone();
                let p_rename = path.clone();
                let p_move = path.clone();
                let p_delete = path.clone();
                let rename_group = group.clone();

                let card = popover_card("db-row-menu")
                    .w(px(192.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.none)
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
                            .rounded(px(5.))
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
                            .bg(palette.subtle_border()),
                    )
                    .child(
                        div()
                            .id("db-row-act-rename")
                            .h(px(26.))
                            .px(SPACING.inset_compact)
                            .rounded(px(5.))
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
                            .rounded(px(5.))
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
                            .bg(palette.subtle_border()),
                    )
                    .child(
                        div()
                            .id("db-row-act-delete")
                            .h(px(26.))
                            .px(SPACING.inset_compact)
                            .rounded(px(5.))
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
            _ => self.render_toolbar_overlays(window, cx),
        }
    }

    pub(crate) fn menu_action_row(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        font_size: f32,
        on_click: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let hover_bg = gpui_kit::rgb(palette.hover);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        div()
            .id(id)
            .h(px(26.))
            .px(SPACING.inset_compact)
            .rounded(px(5.))
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .cursor_pointer()
            .text_size(px(font_size))
            .text_color(text_color)
            .hover(move |s| s.bg(hover_bg))
            .on_click(cx.listener(move |this, _, _, cx| {
                on_click(this, cx);
            }))
            .child(crate::ui::icon(icon).size(px(13.)).text_color(muted))
            .child(label)
            .into_any_element()
    }

    fn collect_quick_filter_candidates(
        &self,
        col_key: &ColumnKey,
    ) -> (Vec<(String, String, Option<u8>)>, bool) {
        let ty = self.document.column_type(col_key);
        let schema = match col_key {
            ColumnKey::Property(k) => self.document.property_schema(k),
            _ => None,
        };
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        let mut has_empty = false;

        if let Some(s) = schema {
            for opt in &s.options {
                let lower = opt.value.to_lowercase();
                if seen.insert(lower) {
                    out.push((opt.value.clone(), opt.value.clone(), Some(opt.color)));
                }
            }
        }

        for row in self
            .rows
            .iter()
            .filter(|r| row_matches_source(r, &self.document.source))
        {
            match col_key {
                ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                    if row.tags.is_empty() {
                        has_empty = true;
                    }
                    for t in &row.tags {
                        if seen.insert(t.to_lowercase()) {
                            out.push((t.clone(), t.clone(), Some(self.tag_color_for_name(t))));
                        }
                    }
                }
                ColumnKey::BuiltIn(BuiltInColumn::Kind) => {
                    if row.kind == crate::files::FileKind::Text {
                        if seen.insert("others".to_owned()) {
                            out.push(("others".to_owned(), "OTHERS".to_owned(), None));
                        }
                    } else {
                        let v = row.cell_value(col_key, Some(ty)).as_plain_text();
                        if v.trim().is_empty() {
                            has_empty = true;
                        } else if seen.insert(v.to_lowercase()) {
                            out.push((v.clone(), v.to_uppercase(), None));
                        }
                    }
                }
                ColumnKey::BuiltIn(BuiltInColumn::Folder) => {
                    let v = row.folder.trim();
                    if v.is_empty() {
                        has_empty = true;
                    } else if seen.insert(v.to_lowercase()) {
                        out.push((v.to_owned(), v.to_owned(), None));
                    }
                }
                _ => match row.cell_value(col_key, Some(ty)) {
                    CellValue::List(items) => {
                        if items.is_empty() {
                            has_empty = true;
                        }
                        for item in items {
                            if seen.insert(item.to_lowercase()) {
                                let color = schema.and_then(|s| s.option_color(&item));
                                out.push((item.clone(), item, color));
                            }
                        }
                    }
                    CellValue::Empty => has_empty = true,
                    other => {
                        let v = other.as_plain_text().trim().to_owned();
                        if v.is_empty() {
                            has_empty = true;
                        } else if seen.insert(v.to_lowercase()) {
                            let color = schema.and_then(|s| s.option_color(&v));
                            out.push((v.clone(), v, color));
                        }
                    }
                },
            }
        }

        if *col_key == ColumnKey::BuiltIn(BuiltInColumn::Kind)
            && let Some(pos) = out.iter().position(|(raw, _, _)| raw == "others")
        {
            let others_item = out.remove(pos);
            out.push(others_item);
        }

        if *col_key == ColumnKey::BuiltIn(BuiltInColumn::Folder) {
            let sorted = sort_folders_by_lca(out.into_iter().map(|(raw, _, _)| raw));
            out = sorted
                .into_iter()
                .map(|p| (p.clone(), p, None))
                .collect();
        }

        (out, has_empty)
    }

    fn collect_other_file_extensions(&self) -> Vec<String> {
        let mut exts = BTreeSet::new();
        for row in self
            .rows
            .iter()
            .filter(|r| row_matches_source(r, &self.document.source))
        {
            if row.kind == crate::files::FileKind::Text
                && let Some(ext) = super::model::file_ext_badge(&row.path)
            {
                exts.insert(ext);
            }
        }
        exts.into_iter().collect()
    }

    fn render_quick_filter_section(
        &mut self,
        col_key: &ColumnKey,
        db_type: DbType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                    .tooltip(|w, cx| crate::ui::tooltip(i18n_db::QF_TITLE.get(), w, cx))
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
                    .rounded(px(4.))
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
                    .rounded(px(4.))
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
            let (candidates, has_empty) = self.collect_quick_filter_candidates(col_key);
            if candidates.len() > 8 {
                container = container.child(
                    div()
                        .px(SPACING.inline_tight)
                        .child(DropdownSearchField::new(&self.quick_filter_search_input)),
                );
            }
            let needle = self.quick_filter_search.trim().to_lowercase();
            let mut list = div()
                .id("db-qf-enum-list")
                .max_h(px(280.))
                .overflow_y_scroll()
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
            let other_exts = if is_kind_col {
                self.collect_other_file_extensions()
            } else {
                Vec::new()
            };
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
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("db-qf-opt-{idx}")))
                            .w_full()
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(px(5.))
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
                                            .rounded(px(3.))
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
                                                        .rounded(px(1.))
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
                                    .rounded(px(4.))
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
                                        "db-qf-others-chev",
                                        expanded,
                                        px(12.),
                                        muted,
                                        window,
                                        cx,
                                    )),
                            ),
                    );
                    if fold_progress > 0.0 && !matched_sub_exts.is_empty() {
                        let sub_count = matched_sub_exts.len();
                        let natural_h = (sub_count as f32) * 26.0
                            + ((sub_count - 1) as f32)
                                * f32::from(SPACING.inline_tight);
                        let target_h = natural_h.min(140.0);
                        let mut sub_list = div()
                            .id("db-qf-others-sub-list")
                            .w_full()
                            .max_h(px(140.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight);
                        for (sub_idx, ext) in matched_sub_exts.into_iter().enumerate() {
                            let ext_checked = selected_vals.contains("others")
                                || selected_vals.contains(&ext);
                            let sub_col = col_key.clone();
                            let sub_ext = ext.clone();
                            let all_exts_for_split = other_exts.clone();
                            sub_list = sub_list.child(
                                div()
                                    .id(SharedString::from(format!("db-qf-others-sub-{sub_idx}")))
                                    .w_full()
                                    .h(px(26.))
                                    .pl(SPACING.group)
                                    .pr(SPACING.inset_compact)
                                    .rounded(px(5.))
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
                                            .rounded(px(3.))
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
                        list = list.child(
                            div()
                                .w_full()
                                .h(px(target_h * fold_progress))
                                .overflow_hidden()
                                .child(sub_list),
                        );
                    }
                    continue;
                }
                let checked = selected_vals.contains(&raw_val);
                let toggle_col = col_key.clone();
                let toggle_val = raw_val.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("db-qf-opt-{idx}")))
                        .h(px(28.))
                        .px(SPACING.inset_compact)
                        .rounded(px(5.))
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
                                .rounded(px(3.))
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
                list = list.child(
                    div()
                        .id("db-qf-opt-empty")
                        .h(px(28.))
                        .px(SPACING.inset_compact)
                        .rounded(px(5.))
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
                                .rounded(px(3.))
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

            container = container.child(list);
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
                    .rounded(px(5.))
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
                        .rounded(px(5.))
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

fn days_in_ym(year: i32, month: u32) -> u32 {
    let (next_y, next_m) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let start = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    let end = NaiveDate::from_ymd_opt(next_y, next_m, 1).unwrap();
    (end - start).num_days().max(28) as u32
}
