//! Date picker and Folder picker cell overlay editors.

use chrono::{Datelike, Duration, Local, NaiveDate};
use folio_ui::DropdownSearchField;
use gpui::ScrollHandle;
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

use folio_properties::CellValue;
use crate::{
    database::{
        pane::{ActiveOverlay, DatabaseEvent, DatabasePane, DbType},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, SPACING, popover_card},
};

impl DatabasePane {
    pub(super) fn render_date_editor_overlay(
        &mut self,
        path: String,
        key: String,
        year: i32,
        month: u32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);
        let divider = palette.divider();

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
                                .rounded(RADIUS.chip)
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

    pub(super) fn render_folder_editor_overlay(
        &mut self,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let folder_scroll = window
            .use_keyed_state(("db-folder-editor-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let accent = gpui_kit::rgb(palette.accent);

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

                let mut inner_list = div()
                    .id("db-folder-editor-list")
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .track_scroll(&folder_scroll)
                    .pr(px(10.))
                    .flex()
                    .flex_col()
                    .gap(SPACING.none);

                let root_label = i18n_db::QF_ROOT_FOLDER.get();
                if query_lc.is_empty() || root_label.to_lowercase().contains(&query_lc) {
                    let is_cur = single_current_folder.as_deref() == Some("");
                    let p = paths.clone();
                    inner_list = inner_list.child(
                        div()
                            .id("db-folder-opt-root")
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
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
                    inner_list = inner_list.child(
                        div()
                            .id(SharedString::from(format!("db-folder-opt-{ix}")))
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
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
                    .child(crate::ui::scroll_with_bar(inner_list, &folder_scroll, true));

                if !exact_match {
                    let p = paths.clone();
                    let target = query.clone();
                    card = card.child(
                        div()
                            .pt(SPACING.inline_tight)
                            .border_t_1()
                            .border_color(palette.subtle_divider())
                            .child(
                                div()
                                    .id("db-folder-create-move")
                                    .h(px(28.))
                                    .px(SPACING.inset_compact)
                                    .rounded(RADIUS.chip)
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
