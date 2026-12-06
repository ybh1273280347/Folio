//! Cell rendering, inline editors, and anchored property/column/stat popovers.

use chrono::{Datelike, Duration, Local, NaiveDate};
use gpui::{ClickEvent, MouseButton, MouseDownEvent};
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
        PropertyType, SelectOption,
    },
    pane::{ActiveOverlay, DatabaseEvent, DatabasePane, DbType},
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{TAG_COLORS, popover_card},
};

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
        .px(px(7.))
        .map(|d| if is_tag { d.rounded_full() } else { d.rounded(px(5.)) })
        .bg(bg)
        .border_1()
        .border_color(fg.opacity(if dark { 0.22 } else { 0.14 }))
        .flex()
        .items_center()
        .gap(px(2.))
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

impl DatabasePane {
    pub(crate) fn tag_color_for_name(&self, name: &str) -> u8 {
        self.tag_snapshot
            .tags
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
            if let Some(key) = &trigger_key
                && let Some(b) = anchors.borrow().get(key)
                && b.contains(&ev.position)
            {
                return;
            }
            this.close_overlay(None, cx);
        }))
    }

    pub(crate) fn render_table_cell(
        &self,
        row: &DocumentRow,
        col: &ColumnKey,
        row_idx: usize,
        col_idx: usize,
        db_type: DbType,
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
            .is_some_and(|(p, c)| p == &row.path && c == col);
        let is_editing = self
            .editing_cell
            .as_ref()
            .is_some_and(|(p, c)| p == &row.path && c == col);

        let path = row.path.clone();
        let col_clone = col.clone();
        let cell_id = SharedString::from(format!("db-cell-{row_idx}-{col_idx}"));
        let cell_anchor = Self::cell_anchor_key(&row.path, col);

        if is_editing {
            return div()
                .id(cell_id)
                .size_full()
                .px_2p5()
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
                        .px_0()
                        .py_0()
                        .h(px(24.))
                        .text_size(px(db_type.body))
                        .text_color(text_color),
                )
                .into_any_element();
        }

        let inner: AnyElement = match col {
            ColumnKey::BuiltIn(BuiltInColumn::Title) => {
                let split_path = row.path.clone();
                let tab_path = row.path.clone();
                let click_title_path = row.path.clone();
                div()
                    .id(SharedString::from(format!("db-title-inner-{row_idx}")))
                    .size_full()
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
                            .gap_2()
                            .child(crate::ui::file_icon(&row.path, false, false))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(db_type.body))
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
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .opacity(0.)
                            .group_hover(row_group, |s| s.opacity(1.))
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-open-split-{row_idx}")))
                                    .h(px(22.))
                                    .px(px(7.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(palette.paper_border())
                                    .bg(palette.paper_surface())
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(db_type.meta))
                                    .font_medium()
                                    .text_color(text_color)
                                    .hover(move |s| s.bg(hover_bg))
                                    .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                                    .cursor_pointer()
                                    .tooltip(|w, cx| {
                                        crate::ui::tooltip(i18n_db::OPEN_SPLIT_TOOLTIP.get(), w, cx)
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(DatabaseEvent::OpenDocument {
                                            path: split_path.clone(),
                                            in_reading_pane: true,
                                        });
                                    }))
                                    .child(
                                        crate::ui::icon(IconName::PanelRightOpen)
                                            .size(px(11.5))
                                            .text_color(muted),
                                    )
                                    .child(i18n_db::BTN_OPEN_SPLIT.get()),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("db-open-tab-{row_idx}")))
                                    .size(px(22.))
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(palette.paper_border())
                                    .bg(palette.paper_surface())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(muted)
                                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                    .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                                    .cursor_pointer()
                                    .tooltip(|w, cx| {
                                        crate::ui::tooltip(i18n_db::OPEN_TAB_TOOLTIP.get(), w, cx)
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(DatabaseEvent::OpenDocument {
                                            path: tab_path.clone(),
                                            in_reading_pane: false,
                                        });
                                    }))
                                    .child(
                                        crate::ui::icon(IconName::ExternalLink).size(px(11.5)),
                                    ),
                            ),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.select_cell(
                            click_title_path.clone(),
                            col_clone.clone(),
                            window,
                            cx,
                        );
                        if ev.click_count() >= 2 {
                            cx.emit(DatabaseEvent::OpenDocument {
                                path: click_title_path.clone(),
                                in_reading_pane: true,
                            });
                        }
                    }))
                    .into_any_element()
            }
            ColumnKey::BuiltIn(BuiltInColumn::Kind) => {
                let kind_str = cell_val.as_plain_text().to_uppercase();
                div()
                    .h(px(20.))
                    .px(px(6.))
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
            ColumnKey::BuiltIn(BuiltInColumn::Folder | BuiltInColumn::Modified) => div()
                .w_full()
                .min_w_0()
                .text_size(px(db_type.header))
                .text_color(muted)
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(cell_val.as_plain_text())
                .into_any_element(),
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
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .overflow_hidden();
                for tag in &row.tags {
                    row_div = row_div.child(render_colored_pill(
                        tag,
                        self.tag_color_for_name(tag),
                        Some("#"),
                        dark,
                        db_type.pill,
                    ));
                }
                row_div.into_any_element()
            }
            ColumnKey::Property(prop_key) => match ty {
                PropertyType::Bool => {
                    let checked = matches!(cell_val, CellValue::Bool(true));
                    let toggle_path = row.path.clone();
                    let toggle_key = prop_key.clone();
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
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .overflow_hidden();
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
                    list.into_any_element()
                }
                PropertyType::Number => div()
                    .w_full()
                    .text_size(px(db_type.body))
                    .text_color(text_color)
                    .text_right()
                    .child(cell_val.as_plain_text())
                    .into_any_element(),
                PropertyType::Date => div()
                    .w_full()
                    .text_size(px(db_type.header))
                    .text_color(text_color)
                    .child(cell_val.as_plain_text())
                    .into_any_element(),
                PropertyType::Url => {
                    let url = cell_val.as_plain_text();
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(px(db_type.header))
                        .text_color(palette.link_color())
                        .underline()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(url)
                        .into_any_element()
                }
                PropertyType::Text => div()
                    .w_full()
                    .min_w_0()
                    .text_size(px(db_type.body))
                    .text_color(text_color)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(cell_val.as_plain_text())
                    .into_any_element(),
            },
        };

        let click_path = path;
        let click_col = col.clone();
        let trigger_key_for_click = cell_anchor.clone();
        let mut cell = div()
            .id(cell_id)
            .relative()
            .size_full()
            .px_2p5()
            .flex()
            .items_center()
            .overflow_hidden()
            .when(is_selected, |d| {
                d.border_2()
                    .border_color(accent)
                    .bg(palette.accent_alpha(0.05))
            })
            .child(self.anchor_marker(cell_anchor))
            .child(inner);

        if !matches!(col, ColumnKey::BuiltIn(BuiltInColumn::Title)) {
            cell = cell.on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.select_cell(click_path.clone(), click_col.clone(), window, cx);
                if ev.modifiers().control
                    && matches!(ty, PropertyType::Url)
                    && let Some(row_data) = this.rows.iter().find(|r| r.path == click_path)
                {
                    let url = row_data.cell_value(&click_col, Some(ty)).as_plain_text();
                    if url.starts_with("http://") || url.starts_with("https://") {
                        cx.open_url(&url);
                        return;
                    }
                }
                match &click_col {
                    ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                        this.open_tags_editor(
                            &click_path,
                            Some(trigger_key_for_click.clone()),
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
                                Some(trigger_key_for_click.clone()),
                                window,
                                cx,
                            );
                        }
                        PropertyType::MultiSelect => {
                            this.open_select_editor(
                                &click_path,
                                prop_key,
                                true,
                                Some(trigger_key_for_click.clone()),
                                window,
                                cx,
                            );
                        }
                        PropertyType::Date => {
                            this.open_date_editor(
                                &click_path,
                                prop_key,
                                Some(trigger_key_for_click.clone()),
                                window,
                                cx,
                            );
                        }
                        PropertyType::Bool => {}
                        PropertyType::Text | PropertyType::Number | PropertyType::Url => {
                            if ev.click_count() >= 2 {
                                this.start_editing_cell(&click_path, &click_col, window, cx);
                            }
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
        let divider = palette.divider();

        match self.overlay.clone() {
            ActiveOverlay::SelectEditor { path, key, multi } => {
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

                let mut list = div().flex().flex_col().gap_0p5().max_h(px(220.)).overflow_hidden();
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
                    let del_val = opt.value.clone();
                    let del_key = key.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("db-opt-{ix}")))
                            .h(px(28.))
                            .px_2()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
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
                                    .gap_1p5()
                                    .when(selected, |d| {
                                        d.child(
                                            crate::ui::icon(IconName::Check)
                                                .size(px(13.))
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
                                    .id(SharedString::from(format!("db-opt-del-{ix}")))
                                    .p_0p5()
                                    .rounded(px(4.))
                                    .text_color(muted)
                                    .hover(move |s| s.text_color(text_color))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.delete_schema_option(&del_key, &del_val, cx);
                                    }))
                                    .child(crate::ui::icon(IconName::Close).size(px(11.))),
                            ),
                    );
                }

                let mut card = popover_card("db-select-popover")
                    .w(px(264.))
                    .p_2p5()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(Input::new(&self.option_search_input))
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
                            .px_2()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap_1p5()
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
            ActiveOverlay::TagsEditor { path } => {
                let current_tags: Vec<String> = self
                    .rows
                    .iter()
                    .find(|r| r.path == path)
                    .map(|r| r.tags.clone())
                    .unwrap_or_default();
                let filter = self.option_search_input.read(cx).value().trim().to_owned();
                let filter_lower = filter.to_lowercase();
                let exact_exists = !filter.is_empty()
                    && self
                        .tag_snapshot
                        .tags
                        .iter()
                        .any(|t| t.name.eq_ignore_ascii_case(&filter));

                let mut list = div().flex().flex_col().gap_0p5().max_h(px(220.)).overflow_hidden();
                for (ix, tag) in self.tag_snapshot.tags.iter().enumerate() {
                    if !filter_lower.is_empty()
                        && !tag.name.to_lowercase().contains(&filter_lower)
                    {
                        continue;
                    }
                    let assigned = current_tags
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(&tag.name));
                    let p = path.clone();
                    let name = tag.name.clone();
                    let cur = current_tags.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("db-tag-opt-{ix}")))
                            .h(px(28.))
                            .px_2()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                let mut next = cur.clone();
                                if let Some(pos) =
                                    next.iter().position(|t| t.eq_ignore_ascii_case(&name))
                                {
                                    next.remove(pos);
                                } else {
                                    next.push(name.clone());
                                }
                                cx.emit(DatabaseEvent::UpdateTags {
                                    path: p.clone(),
                                    next_tags: next,
                                });
                                cx.notify();
                            }))
                            .when(assigned, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .text_color(accent),
                                )
                            })
                            .child(render_colored_pill(
                                &tag.name,
                                tag.color,
                                Some("#"),
                                dark,
                                db_type.pill,
                            )),
                    );
                }

                let mut card = popover_card("db-tags-popover")
                    .w(px(264.))
                    .p_2p5()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(Input::new(&self.option_search_input))
                    .child(list);

                if !filter.is_empty() && !exact_exists {
                    let new_tag = filter.clone();
                    let p = path;
                    let cur = current_tags;
                    card = card.child(
                        div()
                            .id("db-tag-create")
                            .h(px(28.))
                            .px_2()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(px(db_type.header))
                            .text_color(accent)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let mut next = cur.clone();
                                next.push(new_tag.clone());
                                cx.emit(DatabaseEvent::UpdateTags {
                                    path: p.clone(),
                                    next_tags: next,
                                });
                                this.option_search_input.update(cx, |i, cx| {
                                    i.set_value(String::new(), window, cx);
                                });
                                cx.notify();
                            }))
                            .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                            .child(format!("{} #{filter}", i18n_db::BTN_CREATE.get())),
                    );
                }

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
                let tomorrow = today + Duration::days(1);
                let next_week = today + Duration::days(7);

                let first_of_month =
                    NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(today);
                let leading_blanks = first_of_month.weekday().num_days_from_monday() as usize;
                let days_in_month = days_in_ym(year, month);

                let mut grid = div().flex().flex_col().gap_1();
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

                let card = popover_card("db-date-popover")
                    .w(px(238.))
                    .p_2p5()
                    .flex()
                    .flex_col()
                    .gap_2()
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
                            .pt_1p5()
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
                                "db-date-tomorrow",
                                i18n_db::BTN_TOMORROW.get(),
                                Some(tomorrow),
                                path.clone(),
                                key.clone(),
                                cx,
                            ))
                            .child(quick_btn(
                                "db-date-next-week",
                                i18n_db::BTN_NEXT_WEEK.get(),
                                Some(next_week),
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
            ActiveOverlay::ColumnMenu(col_key) => {
                let is_primary = col_key.is_primary();
                let is_prop = matches!(col_key, ColumnKey::Property(_));
                let cur_ty = self.document.column_type(&col_key);
                let c_asc = col_key.clone();
                let c_desc = col_key.clone();
                let c_grp = col_key.clone();
                let c_hide = col_key.clone();

                let mut card = popover_card("db-col-menu-popover")
                    .w(px(214.))
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_0p5()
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
                        IconName::ListTree,
                        i18n_db::COL_MENU_GROUP_BY.get(),
                        db_type.header,
                        move |this, cx| {
                            this.document.active_view_mut().group_by = Some(c_grp.clone());
                            this.recompute_query();
                            this.emit_document_change(cx);
                            this.close_overlay(None, cx);
                        },
                        cx,
                    ));

                if is_prop {
                    card = card
                        .child(div().h(px(1.)).my_1().bg(divider))
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .text_size(px(db_type.meta))
                                .text_color(muted)
                                .child(i18n_db::COL_MENU_CHANGE_TYPE.get()),
                        );
                    for ty in PropertyType::ALL {
                        let ck = col_key.clone();
                        let t = *ty;
                        let active = t == cur_ty;
                        card = card.child(
                            div()
                                .id(SharedString::from(format!("db-col-type-{t:?}")))
                                .h(px(26.))
                                .px_2()
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let ColumnKey::Property(ref key) = ck {
                                        this.change_property_type(key, t, cx);
                                    }
                                    this.close_overlay(None, cx);
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_size(px(db_type.header))
                                        .text_color(text_color)
                                        .child(
                                            crate::ui::icon(property_type_icon(t))
                                                .size(px(13.))
                                                .text_color(muted),
                                        )
                                        .child(i18n_db::property_type_label(t)),
                                )
                                .when(active, |d| {
                                    d.child(
                                        crate::ui::icon(IconName::Check)
                                            .size(px(13.))
                                            .text_color(accent),
                                    )
                                }),
                        );
                    }
                }

                if !is_primary {
                    card = card.child(div().h(px(1.)).my_1().bg(divider)).child(
                        self.menu_action_row(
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
                        ),
                    );
                }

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
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_0p5();

                for stat in ColumnStat::ALL {
                    let s = *stat;
                    let ck = col_key.clone();
                    let active = s == current_stat;
                    card = card.child(
                        div()
                            .id(SharedString::from(format!("db-stat-opt-{s:?}")))
                            .h(px(26.))
                            .px_2()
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
            .px_2()
            .rounded(px(5.))
            .flex()
            .items_center()
            .gap_2()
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
