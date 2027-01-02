//! Cell rendering, inline editors, nested dropdowns, and anchored property/column/stat popovers.

mod date_folder;
mod menus;
mod select_tags;

use crate::ui::FolioTooltipExt as _;

use chrono::Local;
use gpui::{
    Anchor, ClickEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollDelta, ScrollEvent,
    ScrollHandle,
};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::input::Input,
    prelude::FluentBuilder,
    *,
};

use folio_properties::{CellValue, PropertySchema, PropertyType};
use super::{
    model::{BuiltInColumn, ColumnKey, DocumentRow},
    pane::{ActiveOverlay, DatabaseEvent, DatabasePane, DbType},
    query::{format_relative_date_str, format_relative_timestamp_ms},
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, SPACING, TAG_COLORS, popover_card},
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
        .map(|d| if is_tag { d.rounded_full() } else { d.rounded(RADIUS.chip) })
        .bg(bg)
        .flex()
        .items_center()
        .gap(SPACING.inline_tight)
        .max_w_full()
        .flex_shrink_0()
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

fn estimate_pill_width(label: &str, has_prefix: bool, font_size: f32) -> f32 {
    let text_w: f32 = label
        .chars()
        .map(|c| if c.is_ascii() { font_size * 0.62 } else { font_size * 1.0 })
        .sum();
    let prefix_w = if has_prefix { font_size * 0.62 + 4.0 } else { 0.0 };
    // Horizontal padding (2 * inset_compact = 12 px) + text + prefix.
    14.0 + prefix_w + text_w
}

/// Returns how many leading pills fit inside `avail_width`, reserving space for a
/// `+N` overflow badge whenever not all pills fit. Always keeps at least 1 pill
/// for non-empty lists.
fn fit_pill_count<S: AsRef<str>>(
    labels: &[S],
    has_prefix: bool,
    font_size: f32,
    avail_width: f32,
) -> usize {
    if labels.is_empty() {
        return 0;
    }
    let gap = 4.0_f32;
    let total_w: f32 = labels
        .iter()
        .enumerate()
        .map(|(i, s)| {
            estimate_pill_width(s.as_ref(), has_prefix, font_size) + if i > 0 { gap } else { 0.0 }
        })
        .sum();
    if total_w <= avail_width {
        return labels.len();
    }
    let overflow_badge_w = 28.0_f32;
    let budget = (avail_width - overflow_badge_w - gap).max(0.0);
    let mut used = 0.0_f32;
    let mut count = 0;
    for label in labels {
        let w = estimate_pill_width(label.as_ref(), has_prefix, font_size);
        let needed = if count > 0 { used + gap + w } else { w };
        if count > 0 && needed > budget {
            break;
        }
        used = needed;
        count += 1;
    }
    count.max(1)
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
                .folio_tooltip("db-cell-editor", title)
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Point<Pixels>, Anchor, usize, AnyElement)> {
        let d = self.dropdown.as_ref()?;
        let dropdown_scroll = window
            .use_keyed_state(("db-dropdown-list", cx.entity_id()), cx, |_, _| {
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

        let anchors = self.anchors.clone();
        let trigger_key = d.trigger_key.clone();
        let keep_open = d.keep_open;
        let on_pick = d.on_pick.clone();

        let mut inner_list = div()
            .id("db-dropdown-list")
            .max_h(px(260.))
            .overflow_y_scroll()
            .track_scroll(&dropdown_scroll)
            .pr(px(10.))
            .flex()
            .flex_col()
            .gap(SPACING.none);

        for (ix, item) in d.items.iter().enumerate() {
            let pick = on_pick.clone();
            inner_list = inner_list.child(
                div()
                    .id(SharedString::from(format!("db-drop-item-{ix}")))
                    .h(px(28.))
                    .px(SPACING.inset_compact)
                    .rounded(RADIUS.control)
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
            .child(crate::ui::scroll_with_bar(inner_list, &dropdown_scroll, true));

        Some((d.pos, d.corner, d.seq, card.into_any_element()))
    }

    pub(crate) fn render_table_cell(
        &self,
        row: &DocumentRow,
        col: &ColumnKey,
        row_idx: usize,
        col_idx: usize,
        col_w: f32,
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
                                    .rounded(RADIUS.chip)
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
                    .child({
                        let is_manual = self.document.source.is_manual();
                        let untrack_path = row.path.clone();
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .opacity(0.)
                            .group_hover(row_group, |s| s.opacity(1.))
                            .when(is_manual, |actions| {
                                actions.child(
                                    div()
                                        .id(SharedString::from(format!("db-row-untrack-{row_idx}")))
                                        .size(px(22.))
                                        .rounded(RADIUS.chip)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(muted)
                                        .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                        .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                                        .cursor_pointer()
                                        .folio_tooltip(
                                            "db-table",
                                            i18n_db::ROW_UNTRACK_TOOLTIP.get(),
                                        )
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.remove_tracked_files(
                                                std::slice::from_ref(&untrack_path),
                                                cx,
                                            );
                                        }))
                                        .child(crate::ui::icon(IconName::Close).size(px(12.))),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-row-menu-{row_idx}")))
                                    .relative()
                                    .size(px(22.))
                                    .rounded(RADIUS.chip)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                    .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                                    .cursor_pointer()
                                    .folio_tooltip("db-table", i18n_db::ROW_ACTIONS_TOOLTIP.get())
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
                            )
                    })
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
                    .rounded(RADIUS.chip)
                    .bg(palette.paper_header())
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
                let avail_w = (col_w - 24.0).max(24.0);
                let visible_count = if is_selected {
                    row.tags.len()
                } else {
                    fit_pill_count(&row.tags, true, db_type.pill, avail_w)
                };
                let hidden_count = row.tags.len().saturating_sub(visible_count);
                let mut row_div = div()
                    .when(!is_selected, |d| d.w_full().min_w_0().overflow_hidden())
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight);
                for tag in row.tags.iter().take(visible_count) {
                    row_div = row_div.child(render_colored_pill(
                        tag,
                        self.tag_color_for_name(tag),
                        Some("#"),
                        dark,
                        db_type.pill,
                    ));
                }
                if hidden_count > 0 {
                    let all_tags_tip = row
                        .tags
                        .iter()
                        .map(|t| format!("#{t}"))
                        .collect::<Vec<_>>()
                        .join("  ");
                    row_div = row_div.child(
                        div()
                            .id(SharedString::from(format!("db-tags-more-{row_idx}-{col_idx}")))
                            .h(px(21.))
                            .px(SPACING.inset_compact)
                            .rounded_full()
                            .bg(palette.paper_header())
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .text_size(px(db_type.pill))
                            .font_medium()
                            .text_color(muted)
                            .folio_tooltip("db-table", all_tags_tip)
                            .child(format!("+{hidden_count}")),
                    );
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
                                .rounded(RADIUS.chip)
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
                    let avail_w = (col_w - 24.0).max(24.0);
                    let visible_count = if is_selected {
                        items.len()
                    } else {
                        fit_pill_count(&items, false, db_type.pill, avail_w)
                    };
                    let hidden_count = items.len().saturating_sub(visible_count);
                    let mut list = div()
                        .when(!is_selected, |d| d.w_full().min_w_0().overflow_hidden())
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight);
                    for item in items.iter().take(visible_count) {
                        let color = schema.and_then(|s| s.option_color(item)).unwrap_or(0);
                        list = list.child(render_colored_pill(
                            item,
                            color,
                            None,
                            dark,
                            db_type.pill,
                        ));
                    }
                    if hidden_count > 0 {
                        let all_items_tip = items.join("  ·  ");
                        list = list.child(
                            div()
                                .id(SharedString::from(format!(
                                    "db-multi-more-{row_idx}-{col_idx}"
                                )))
                                .h(px(21.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .bg(palette.paper_header())
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .text_size(px(db_type.pill))
                                .font_medium()
                                .text_color(muted)
                                .folio_tooltip("db-table", all_items_tip)
                                .child(format!("+{hidden_count}")),
                        );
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
        match self.overlay.clone() {
            ActiveOverlay::SelectEditor {
                path,
                key,
                multi,
                editing_option,
            } => self.render_select_editor_overlay(path, key, multi, editing_option, window, cx),
            ActiveOverlay::TagsEditor { paths } => {
                self.render_tags_editor_overlay(paths, window, cx)
            }
            ActiveOverlay::TagManager => self.render_tag_manager_overlay(window, cx),
            ActiveOverlay::DateEditor {
                path,
                key,
                year,
                month,
            } => self.render_date_editor_overlay(path, key, year, month, cx),
            ActiveOverlay::ColumnMenu {
                col: col_key,
                renaming,
            } => self.render_column_menu_overlay(col_key, renaming, window, cx),
            ActiveOverlay::StatMenu(col_key) => self.render_stat_menu_overlay(col_key, cx),
            ActiveOverlay::FolderEditor { paths } => {
                self.render_folder_editor_overlay(paths, window, cx)
            }
            ActiveOverlay::RowMenu { path, group } => {
                self.render_row_menu_overlay(path, group, cx)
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
            .rounded(RADIUS.chip)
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
}

#[cfg(test)]
mod tests {
    use super::fit_pill_count;

    #[test]
    fn pill_fitting_keeps_all_when_wide_and_folds_overflow() {
        let empty: [&str; 0] = [];
        assert_eq!(fit_pill_count(&empty, true, 11.5, 160.0), 0);

        let tags = ["rust", "gpui", "latex", "paper-notes"];
        assert_eq!(fit_pill_count(&tags, true, 11.5, 420.0), 4);
        assert_eq!(fit_pill_count(&tags, true, 11.5, 120.0), 1);

        let wide_enough_for_two = fit_pill_count(&tags, true, 11.5, 170.0);
        assert!((2..4).contains(&wide_enough_for_two));
    }
}
