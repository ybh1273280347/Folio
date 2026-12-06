//! Virtualized GPUI table grid with frozen primary column, column resizing,
//! collapsible groups, bottom stat bar, and inline note creation.

use gpui::{
    DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollDelta,
    ScrollEvent, canvas,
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
    cell_editor::{column_icon, column_label, render_colored_pill},
    model::{BuiltInColumn, ColumnConfig, ColumnKey},
    pane::{ActiveOverlay, DatabasePane},
    query::UNSET_GROUP_KEY,
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::scrollbar_vertical,
};

const ROW_H: f32 = 34.0;
const HEADER_H: f32 = 34.0;
const FOOTER_H: f32 = 30.0;
const ADD_PROP_W: f32 = 108.0;
const MIN_COL_W: f32 = 80.0;

enum TableEntry {
    GroupHeader {
        key: String,
        label: String,
        color: Option<u8>,
        count: usize,
        collapsed: bool,
    },
    DataRow {
        row_idx: usize,
    },
}

impl DatabasePane {
    pub(crate) fn visible_table_columns(&self) -> Vec<ColumnConfig> {
        let view = self.document.active_view();
        let mut primary = ColumnConfig::new(ColumnKey::BuiltIn(BuiltInColumn::Title), 240.0);
        let mut rest = Vec::new();
        for col in &view.columns {
            if col.key.is_primary() {
                primary = col.clone();
                primary.hidden = false;
            } else if !col.hidden {
                rest.push(col.clone());
            }
        }
        let mut out = Vec::with_capacity(1 + rest.len());
        out.push(primary);
        out.extend(rest);
        out
    }

    pub(crate) fn visible_row_indices_flat(&self) -> Vec<usize> {
        let view = self.document.active_view();
        let show_groups = view.group_by.is_some() || self.query_result.groups.len() > 1;
        let mut out = Vec::new();
        for group in &self.query_result.groups {
            if show_groups && view.collapsed_groups.contains(&group.key) {
                continue;
            }
            out.extend(group.row_indices.iter().copied());
        }
        out
    }

    pub(crate) fn render_table_view(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let dark = palette.is_dark();
        let bg = gpui_kit::rgb(palette.surface);
        let header_bg = gpui_kit::rgb(palette.background);
        let border = gpui_kit::rgb(palette.border);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);

        let cols = self.visible_table_columns();
        let frozen_col = cols[0].clone();
        let frozen_w = frozen_col.width.max(140.0);
        let scroll_cols = &cols[1..];
        let total_scroll_w: f32 =
            scroll_cols.iter().map(|c| c.width.max(MIN_COL_W)).sum::<f32>() + ADD_PROP_W;
        let viewport_w = f32::from(self.table_scroll.bounds().size.width).max(700.0);
        let avail_scroll_w = (viewport_w - frozen_w).max(160.0);
        let max_hx = (total_scroll_w - avail_scroll_w).max(0.0);
        self.hx = self.hx.clamp(0.0, max_hx);
        let hx = self.hx;

        let view = self.document.active_view();
        let show_groups = view.group_by.is_some() || self.query_result.groups.len() > 1;
        let mut entries = Vec::new();
        for group in &self.query_result.groups {
            let collapsed = show_groups && view.collapsed_groups.contains(&group.key);
            if show_groups {
                entries.push(TableEntry::GroupHeader {
                    key: group.key.clone(),
                    label: group.label.clone(),
                    color: group.color,
                    count: group.row_indices.len(),
                    collapsed,
                });
            }
            if !collapsed {
                for &row_idx in &group.row_indices {
                    entries.push(TableEntry::DataRow { row_idx });
                }
            }
        }

        // Virtualized row slice
        let scroll_y = f32::from(-self.table_scroll.offset().y).max(0.0);
        let viewport_h = f32::from(self.table_scroll.bounds().size.height).max(520.0);
        let overscan = 8usize;
        let total_entries = entries.len();
        let start_idx = ((scroll_y / ROW_H).floor() as usize).saturating_sub(overscan);
        let end_idx =
            (((scroll_y + viewport_h) / ROW_H).ceil() as usize + overscan).min(total_entries);
        let top_spacer_h = start_idx as f32 * ROW_H;
        let bottom_spacer_h = total_entries.saturating_sub(end_idx) as f32 * ROW_H;

        let render_header_cell = |col: &ColumnConfig,
                                  idx: usize,
                                  is_frozen: bool,
                                  cx: &mut Context<Self>|
         -> AnyElement {
            let w = if is_frozen {
                frozen_w
            } else {
                col.width.max(MIN_COL_W)
            };
            let ty = self.document.column_type(&col.key);
            let schema = match &col.key {
                ColumnKey::Property(k) => self.document.property_schema(k),
                _ => None,
            };
            let label = column_label(&col.key, schema);
            let sort_dir = self
                .document
                .active_view()
                .sorts
                .iter()
                .find(|s| s.column == col.key)
                .map(|s| s.descending);
            let menu_col = col.key.clone();
            let resize_col = col.key.clone();
            let col_group = SharedString::from(format!("db-hdr-{idx}"));

            div()
                .id(SharedString::from(format!("db-th-{idx}")))
                .group(col_group.clone())
                .relative()
                .w(px(w))
                .h(px(HEADER_H))
                .flex_shrink_0()
                .px_2()
                .border_r_1()
                .border_color(border)
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.overlay = ActiveOverlay::ColumnMenu(menu_col.clone());
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            crate::ui::icon(column_icon(&col.key, ty))
                                .size(px(13.))
                                .text_color(muted),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(12.))
                                .font_medium()
                                .text_color(muted)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(label),
                        ),
                )
                .when_some(sort_dir, |d, desc| {
                    d.child(
                        crate::ui::icon(if desc {
                            IconName::ArrowDown
                        } else {
                            IconName::ArrowUp
                        })
                        .size(px(11.5))
                        .text_color(accent),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("db-th-resize-{idx}")))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right(px(-3.))
                        .w(px(6.))
                        .cursor(gpui::CursorStyle::ResizeLeftRight)
                        .hover(move |s| s.bg(accent.opacity(0.6)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.col_resize =
                                    Some((resize_col.clone(), f32::from(ev.position.x), w));
                                cx.notify();
                            }),
                        ),
                )
                .into_any_element()
        };

        // Table Header Row
        let header_row = div()
            .h(px(HEADER_H))
            .w_full()
            .flex_shrink_0()
            .bg(header_bg)
            .border_b_1()
            .border_color(border)
            .flex()
            .items_center()
            .child(
                div()
                    .w(px(frozen_w))
                    .h_full()
                    .flex_shrink_0()
                    .bg(header_bg)
                    .child(render_header_cell(&frozen_col, 0, true, cx)),
            )
            .child(
                div().flex_1().min_w_0().h_full().overflow_hidden().child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .ml(px(-hx))
                        .children(
                            scroll_cols
                                .iter()
                                .enumerate()
                                .map(|(i, col)| render_header_cell(col, i + 1, false, cx)),
                        )
                        .child(
                            div()
                                .id("db-th-add-prop")
                                .w(px(ADD_PROP_W))
                                .h_full()
                                .flex_shrink_0()
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_1()
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(muted)
                                .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_add_property_overlay(window, cx);
                                }))
                                .child(i18n_db::BTN_ADD_PROPERTY.get()),
                        ),
                ),
            );

        // Table Body (virtualized)
        let mut body_list = div().w_full().flex().flex_col();
        if total_entries == 0 {
            body_list = body_list.child(
                div()
                    .w_full()
                    .py_8()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(muted)
                    .child(i18n_db::EMPTY_ROWS.get()),
            );
        } else {
            if top_spacer_h > 0.0 {
                body_list = body_list.child(div().h(px(top_spacer_h)).flex_shrink_0());
            }
            for (slice_pos, entry) in entries[start_idx..end_idx].iter().enumerate() {
                let entry_idx = start_idx + slice_pos;
                match entry {
                    TableEntry::GroupHeader {
                        key,
                        label,
                        color,
                        count,
                        collapsed,
                    } => {
                        let toggle_key = key.clone();
                        let display_label = if key == UNSET_GROUP_KEY {
                            i18n_db::KANBAN_UNSET.get().to_owned()
                        } else {
                            label.clone()
                        };
                        body_list = body_list.child(
                            div()
                                .id(SharedString::from(format!("db-grp-hdr-{entry_idx}")))
                                .w_full()
                                .h(px(ROW_H))
                                .flex_shrink_0()
                                .px_3()
                                .bg(header_bg)
                                .border_b_1()
                                .border_color(border)
                                .flex()
                                .items_center()
                                .gap_2()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let collapsed_vec =
                                        &mut this.document.active_view_mut().collapsed_groups;
                                    if let Some(pos) =
                                        collapsed_vec.iter().position(|k| k == &toggle_key)
                                    {
                                        collapsed_vec.remove(pos);
                                    } else {
                                        collapsed_vec.push(toggle_key.clone());
                                    }
                                    this.emit_document_change(cx);
                                    cx.notify();
                                }))
                                .child(
                                    crate::ui::icon(if *collapsed {
                                        IconName::ChevronRight
                                    } else {
                                        IconName::ChevronDown
                                    })
                                    .size(px(13.))
                                    .text_color(muted),
                                )
                                .when_some(*color, |d, c| {
                                    d.child(render_colored_pill(&display_label, c, None, dark))
                                })
                                .when(color.is_none(), |d| {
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
                        );
                    }
                    TableEntry::DataRow { row_idx } => {
                        let row = self.rows[*row_idx].clone();
                        let frozen_cell =
                            self.render_table_cell(&row, &frozen_col.key, *row_idx, 0, cx);
                        let scroll_cells: Vec<AnyElement> = scroll_cols
                            .iter()
                            .enumerate()
                            .map(|(c_idx, col)| {
                                let cw = col.width.max(MIN_COL_W);
                                div()
                                    .w(px(cw))
                                    .h_full()
                                    .flex_shrink_0()
                                    .border_r_1()
                                    .border_color(border)
                                    .child(self.render_table_cell(
                                        &row,
                                        &col.key,
                                        *row_idx,
                                        c_idx + 1,
                                        cx,
                                    ))
                                    .into_any_element()
                            })
                            .collect();

                        body_list = body_list.child(
                            div()
                                .id(SharedString::from(format!("db-row-{row_idx}")))
                                .w_full()
                                .h(px(ROW_H))
                                .flex_shrink_0()
                                .border_b_1()
                                .border_color(border)
                                .flex()
                                .items_center()
                                .hover(move |s| s.bg(hover_bg.opacity(0.45)))
                                .child(
                                    div()
                                        .w(px(frozen_w))
                                        .h_full()
                                        .flex_shrink_0()
                                        .bg(bg)
                                        .border_r_1()
                                        .border_color(border)
                                        .child(frozen_cell),
                                )
                                .child(
                                    div().flex_1().min_w_0().h_full().overflow_hidden().child(
                                        div()
                                            .h_full()
                                            .flex()
                                            .items_center()
                                            .ml(px(-hx))
                                            .children(scroll_cells),
                                    ),
                                ),
                        );
                    }
                }
            }
            if bottom_spacer_h > 0.0 {
                body_list = body_list.child(div().h(px(bottom_spacer_h)).flex_shrink_0());
            }
        }

        // Bottom "+ New Note" inline row
        let new_note_row = if self.new_note_active {
            div()
                .id("db-new-note-editing")
                .w_full()
                .h(px(ROW_H))
                .flex_shrink_0()
                .px_3()
                .border_b_1()
                .border_color(border)
                .flex()
                .items_center()
                .gap_2()
                .child(crate::ui::icon(IconName::Plus).size(px(13.)).text_color(accent))
                .child(div().w(px(280.)).child(Input::new(&self.new_note_input)))
                .child(
                    Button::new("db-new-note-cancel")
                        .ghost()
                        .compact()
                        .with_size(px(12.))
                        .label(i18n_db::BTN_CANCEL.get())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.new_note_active = false;
                            cx.notify();
                        })),
                )
        } else {
            div()
                .id("db-new-note-row")
                .w_full()
                .h(px(ROW_H))
                .flex_shrink_0()
                .px_3()
                .border_b_1()
                .border_color(border)
                .flex()
                .items_center()
                .gap_1p5()
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(muted)
                .hover(move |s| s.bg(hover_bg).text_color(text_color))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.start_new_note_inline(window, cx);
                }))
                .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                .child(i18n_db::BTN_NEW_NOTE.get())
        };
        body_list = body_list.child(new_note_row);

        // Stat Footer Row
        let render_stat_cell = |col: &ColumnConfig,
                                idx: usize,
                                is_frozen: bool,
                                cx: &mut Context<Self>|
         -> AnyElement {
            let w = if is_frozen {
                frozen_w
            } else {
                col.width.max(MIN_COL_W)
            };
            let stat_val = self.query_result.stats.get(&col.key).cloned();
            let stat_col = col.key.clone();
            let label = if let Some(val) = stat_val {
                format!("{} {val}", i18n_db::stat_label(col.stat))
            } else if is_frozen {
                i18n_db::row_count_summary(
                    self.query_result.filtered_rows,
                    self.query_result.total_rows,
                )
            } else {
                String::new()
            };
            div()
                .id(SharedString::from(format!("db-stat-{idx}")))
                .w(px(w))
                .h(px(FOOTER_H))
                .flex_shrink_0()
                .px_2()
                .border_r_1()
                .border_color(border)
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(11.5))
                .text_color(muted)
                .hover(move |s| s.bg(hover_bg).text_color(text_color))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.overlay = ActiveOverlay::StatMenu(stat_col.clone());
                    cx.notify();
                }))
                .child(label)
                .into_any_element()
        };

        let footer_row = div()
            .h(px(FOOTER_H))
            .w_full()
            .flex_shrink_0()
            .bg(header_bg)
            .border_t_1()
            .border_color(border)
            .flex()
            .items_center()
            .child(render_stat_cell(&frozen_col, 0, true, cx))
            .child(
                div().flex_1().min_w_0().h_full().overflow_hidden().child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .ml(px(-hx))
                        .children(
                            scroll_cols
                                .iter()
                                .enumerate()
                                .map(|(i, col)| render_stat_cell(col, i + 1, false, cx)),
                        ),
                ),
            );

        let dragging_resize = self.col_resize.is_some();

        div()
            .id("db-table-root")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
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
                if horiz.abs() > 0.01 && max_hx > 0.0 {
                    this.hx = (this.hx - horiz).clamp(0.0, max_hx);
                    cx.notify();
                }
            }))
            .child(header_row)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(
                        div()
                            .id("db-table-scroll")
                            .track_scroll(&self.table_scroll)
                            .size_full()
                            .overflow_y_scroll()
                            .child(body_list),
                    )
                    .child(scrollbar_vertical(&self.table_scroll)),
            )
            .child(footer_row)
            .when(max_hx > 0.0, |root| {
                let thumb_ratio = (avail_scroll_w / total_scroll_w).clamp(0.12, 1.0);
                let offset_ratio = if max_hx > 0.0 {
                    (hx / max_hx) * (1.0 - thumb_ratio)
                } else {
                    0.0
                };
                root.child(
                    div()
                        .h(px(6.))
                        .w_full()
                        .bg(header_bg)
                        .flex()
                        .child(div().w(px(frozen_w)).flex_shrink_0())
                        .child(
                            div().flex_1().min_w_0().relative().px_1().py(px(1.)).child(
                                div()
                                    .h(px(4.))
                                    .w_full()
                                    .relative()
                                    .child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .left(relative(offset_ratio))
                                            .w(relative(thumb_ratio))
                                            .rounded_full()
                                            .bg(muted.opacity(0.35)),
                                    ),
                            ),
                        ),
                )
            })
            .when(dragging_resize, |root| {
                let move_entity = cx.weak_entity();
                let up_entity = cx.weak_entity();
                root.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = move_entity.update(cx, |this, cx| {
                                        this.update_column_resize(f32::from(ev.position.x), cx);
                                    });
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = up_entity.update(cx, |this, cx| {
                                        this.finish_column_resize(cx);
                                    });
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .into_any_element()
    }

    pub(crate) fn update_column_resize(&mut self, mouse_x: f32, cx: &mut Context<Self>) {
        let Some((col_key, start_x, start_w)) = self.col_resize.clone() else {
            return;
        };
        let min_w = if col_key.is_primary() { 140.0 } else { MIN_COL_W };
        let next_w = (start_w + (mouse_x - start_x)).clamp(min_w, 640.0);
        if let Some(col) = self
            .document
            .active_view_mut()
            .columns
            .iter_mut()
            .find(|c| c.key == col_key)
        {
            col.width = next_w;
        }
        cx.notify();
    }

    pub(crate) fn finish_column_resize(&mut self, cx: &mut Context<Self>) {
        if self.col_resize.take().is_some() {
            self.emit_document_change(cx);
            cx.notify();
        }
    }
}
