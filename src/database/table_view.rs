//! Virtualized GPUI table grid with adaptive frozen primary column,
//! interactive horizontal scrollbar, column resizing, animated collapsible groups,
//! bottom stat bar, floating find bar, and inline note creation.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, BoxShadow, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, ScrollDelta, ScrollEvent, canvas, hsla,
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
    model::{BuiltInColumn, ColumnConfig, ColumnKey, RowHeight},
    pane::{ActiveOverlay, DatabasePane, DbType},
    query::UNSET_GROUP_KEY,
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, popover_card, popover_enter, scrollbar_vertical, SPACING},
};

const ADD_PROP_W: f32 = 112.0;
const MIN_COL_W: f32 = 84.0;
const FREEZE_MIN_VIEWPORT_W: f32 = 420.0;
const HSCROLL_LANE_H: f32 = 14.0;
const GROUP_GAP_H: f32 = 16.0;
const COL_DRAG_SLOP: f32 = 5.0;

enum TableEntry<'a> {
    GroupSpacer,
    GroupHeader {
        key: &'a str,
        label: &'a str,
        color: Option<u8>,
        count: usize,
        collapsed: bool,
    },
    Rows {
        group_key: &'a str,
        row_indices: &'a [usize],
        fold: Option<(f32, bool)>,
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

    pub(crate) fn visible_rows_flat(&self) -> Vec<(usize, &str)> {
        let view = self.document.active_view();
        let show_groups = view.group_by.is_some() || self.query_result.groups.len() > 1;
        let mut out = Vec::new();
        for group in &self.query_result.groups {
            if show_groups && view.collapsed_groups.contains(&group.key) {
                continue;
            }
            out.extend(
                group.row_indices.iter().map(|&idx| (idx, group.key.as_str())),
            );
        }
        out
    }

    fn measured_viewport_width(&self) -> f32 {
        let w = f32::from(self.viewport_size.get().width);
        if w > 1.0 {
            return w;
        }
        let pw = self.pane_width.get();
        if pw > 1.0 {
            return pw;
        }
        640.0
    }

    fn compute_table_layout(
        &self,
        cols: &[ColumnConfig],
        viewport_w: f32,
    ) -> (bool, f32, usize, f32, f32, f32) {
        let freeze_first = viewport_w >= FREEZE_MIN_VIEWPORT_W && !cols.is_empty();
        let (frozen_w, scroll_start) = if freeze_first {
            let max_frozen = (viewport_w * 0.44).max(150.0);
            let fw = cols[0].width.max(140.0).min(max_frozen);
            (fw, 1usize)
        } else {
            (0.0, 0usize)
        };
        let scroll_cols = &cols[scroll_start..];
        let total_scroll_w: f32 =
            scroll_cols.iter().map(|c| c.width.max(MIN_COL_W)).sum::<f32>() + ADD_PROP_W;
        let avail_scroll_w = (viewport_w - frozen_w).max(80.0);
        let max_hx = (total_scroll_w - avail_scroll_w).max(0.0);
        (
            freeze_first,
            frozen_w,
            scroll_start,
            total_scroll_w,
            avail_scroll_w,
            max_hx,
        )
    }

    pub(crate) fn reveal_column(&mut self, col_idx: usize) {
        let cols = self.visible_table_columns();
        if col_idx >= cols.len() {
            return;
        }
        let viewport_w = self.measured_viewport_width();
        let (freeze_first, _, scroll_start, _, avail_scroll_w, max_hx) =
            self.compute_table_layout(&cols, viewport_w);
        if freeze_first && col_idx == 0 {
            return;
        }
        let mut x = 0.0_f32;
        for col in &cols[scroll_start..col_idx] {
            x += col.width.max(MIN_COL_W);
        }
        let w = cols[col_idx].width.max(MIN_COL_W);
        if x < self.hx {
            self.hx = x;
        } else if x + w > self.hx + avail_scroll_w {
            self.hx = x + w - avail_scroll_w;
        }
        self.hx = self.hx.clamp(0.0, max_hx);
    }

    pub(crate) fn reveal_row(&mut self, flat_row_idx: usize, db_type: DbType) {
        let view = self.document.active_view();
        let row_h = db_type.row_h(RowHeight::Standard);
        let group_h = db_type.group_h;
        let show_groups = view.group_by.is_some() || self.query_result.groups.len() > 1;

        let mut y = 0.0_f32;
        let mut seen = 0usize;
        let mut target_top = None;
        for (group_idx, group) in self.query_result.groups.iter().enumerate() {
            if show_groups {
                if group_idx > 0 {
                    y += GROUP_GAP_H;
                }
                if view.collapsed_groups.contains(&group.key) {
                    y += group_h;
                    continue;
                }
                y += group_h;
            }
            if flat_row_idx < seen + group.row_indices.len() {
                target_top = Some(y + (flat_row_idx - seen) as f32 * row_h);
                break;
            }
            seen += group.row_indices.len();
            y += group.row_indices.len() as f32 * row_h;
        }
        let Some(top) = target_top else {
            return;
        };
        let scroll_y = f32::from(-self.table_scroll.offset().y).max(0.0);
        let viewport_h = f32::from(self.table_scroll.bounds().size.height);
        if viewport_h <= 1.0 {
            return;
        }
        if top < scroll_y {
            self.table_scroll.set_offset(gpui::point(px(0.), px(-top)));
        } else if top + row_h > scroll_y + viewport_h {
            let next_y = (top + row_h - viewport_h).max(0.0);
            self.table_scroll
                .set_offset(gpui::point(px(0.), px(-next_y)));
        }
    }

    pub(crate) fn render_floating_find_bar(
        &self,
        db_type: DbType,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.find_open {
            return None;
        }
        let palette = active_palette();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let danger = gpui_kit::rgb(palette.danger);
        let viewport_w = self.measured_viewport_width();
        let bar_w = (viewport_w - 24.0).clamp(200.0, 290.0);
        let has_query = !self.search_query.trim().is_empty();
        let count_text = if !has_query {
            String::new()
        } else if self.query_result.filtered_rows == 0 {
            i18n_db::FIND_NO_RESULTS.get().to_owned()
        } else {
            format!(
                "{}/{}",
                self.query_result.filtered_rows, self.query_result.total_rows
            )
        };
        let count_color = if has_query && self.query_result.filtered_rows == 0 {
            danger
        } else {
            muted
        };

        let bar = popover_card("db-findbar")
            .w(px(bar_w))
            .h(px(36.))
            .px(SPACING.inset)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(
                crate::ui::icon(IconName::Search)
                    .size(px(13.))
                    .flex_shrink_0()
                    .text_color(muted),
            )
            .child(
                Input::new(&self.search_input)
                    .appearance(false)
                    .bordered(false)
                    .flex_1()
                    .min_w_0()
                    .px(SPACING.none)
                    .py(SPACING.none)
                    .text_size(px(db_type.body))
                    .text_color(text_color),
            )
            .when(!count_text.is_empty(), |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(db_type.meta))
                        .text_color(count_color)
                        .child(count_text),
                )
            })
            .child(
                crate::ui::control_sized("db-find-close", IconName::Close, 22., 12.)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_find_bar(true, window, cx);
                    })),
            );

        Some(
            div()
                .absolute()
                .top(px(8.))
                .right(px(12.))
                .child(popover_enter(
                    bar,
                    "db-findbar-enter",
                    crate::ui::PopoverDirection::Down,
                ))
                .into_any_element(),
        )
    }

    pub(crate) fn render_table_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let dark = palette.is_dark();
        let db_type = DbType::from_cx(cx);
        let bg = gpui_kit::rgb(palette.surface);
        let header_bg = palette.paper_header();
        let subtle_border = palette.subtle_border();
        let divider = palette.divider();
        let col_line = Rgba {
            a: if dark { 0.32 } else { 0.48 },
            ..divider
        };
        let row_hover_bg = palette.paper_hover();
        let hover_bg = gpui_kit::rgb(palette.hover);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);

        let cols = self.visible_table_columns();
        let viewport_w = self.measured_viewport_width();
        let (freeze_first, frozen_w, scroll_start, total_scroll_w, avail_scroll_w, max_hx) =
            self.compute_table_layout(&cols, viewport_w);
        let scroll_cols = &cols[scroll_start..];
        self.hx = self.hx.clamp(0.0, max_hx);
        let hx = self.hx;

        let now = std::time::Instant::now();
        let reduce_motion = cx.reduce_motion();
        let col_drag_active = self.col_drag.as_ref().is_some_and(|d| d.active);
        let col_drag_follow_x = if let Some(drag) = self.col_drag.as_mut().filter(|d| d.active) {
            let (pt, moving) = drag.follower.step(now, reduce_motion);
            if moving {
                window.request_animation_frame();
            }
            Some(f32::from(pt.x))
        } else {
            None
        };
        let col_drag_lift = self
            .col_drag
            .as_ref()
            .filter(|d| d.active)
            .map(|d| {
                if reduce_motion {
                    return 1.0_f32;
                }
                let Some(started) = d.started_at else {
                    return 1.0;
                };
                let (lift, animating) = folio_ui::lift_pop_curve(started.elapsed().as_secs_f32());
                if animating {
                    window.request_animation_frame();
                }
                lift
            })
            .unwrap_or(1.0);
        let col_settle_state: Option<(super::pane::ColumnDropSettle, f32, f32)> =
            if let Some(settle) = self.col_drop_settle.clone() {
                if reduce_motion {
                    self.col_drop_settle = None;
                    None
                } else {
                    let (spring_p, active) =
                        folio_ui::spring_settle_progress(settle.started_at.elapsed().as_secs_f32());
                    if !active {
                        self.col_drop_settle = None;
                        None
                    } else {
                        window.request_animation_frame();
                        Some((settle, spring_p, (1.0 - spring_p).clamp(0.0, 1.0)))
                    }
                }
            } else {
                None
            };
        {
            let mut ripple = self.col_ripple.borrow_mut();
            if let Some(drag) = self.col_drag.as_ref().filter(|d| d.active) {
                let unchanged = drag.outside
                    || drag.target_slot == drag.from_visible_idx
                    || drag.target_slot == drag.from_visible_idx + 1;
                if unchanged {
                    ripple.clear_gap(now);
                } else {
                    let mut before = Vec::new();
                    let mut after = Vec::new();
                    for (ix, c) in cols.iter().enumerate() {
                        if ix == 0 || c.key == drag.col {
                            continue;
                        }
                        if ix < drag.target_slot {
                            before.push(c.key.clone());
                        } else {
                            after.push(c.key.clone());
                        }
                    }
                    let mut neighbors = Vec::with_capacity(14);
                    for (n, key) in before.into_iter().rev().take(7).enumerate() {
                        neighbors.push((key, -1.0_f32, n));
                    }
                    for (n, key) in after.into_iter().take(7).enumerate() {
                        neighbors.push((key, 1.0_f32, n));
                    }
                    ripple.set_gap(drag.target_slot as u64, neighbors, now);
                }
            } else {
                ripple.clear_gap(now);
            }
            if ripple.advance(now, reduce_motion) {
                window.request_animation_frame();
            }
        }
        let mut active_folds = std::collections::BTreeMap::new();
        self.group_folds.retain(|key, fold| {
            let (progress, moving) = fold.sample(now);
            let moving = moving && !cx.reduce_motion();
            if moving {
                active_folds.insert(key.clone(), (progress, fold.opening));
            }
            moving
        });
        if !active_folds.is_empty() {
            window.request_animation_frame();
        }

        let active_view = self.document.active_view();
        let row_h = db_type.row_h(RowHeight::Standard);
        let header_h = db_type.header_h;
        let footer_h = db_type.footer_h;
        let group_h = db_type.group_h;

        let show_groups = active_view.group_by.is_some() || self.query_result.groups.len() > 1;
        let mut entries = Vec::new();
        for (group_idx, group) in self.query_result.groups.iter().enumerate() {
            let collapsed = show_groups && active_view.collapsed_groups.contains(&group.key);
            if show_groups {
                if group_idx > 0 {
                    entries.push(TableEntry::GroupSpacer);
                }
                entries.push(TableEntry::GroupHeader {
                    key: &group.key,
                    label: &group.label,
                    color: group.color,
                    count: group.row_indices.len(),
                    collapsed,
                });
            }
            let fold = active_folds.get(&group.key).copied();
            if (!collapsed || fold.is_some()) && !group.row_indices.is_empty() {
                entries.push(TableEntry::Rows {
                    group_key: &group.key,
                    row_indices: &group.row_indices,
                    fold,
                });
            }
        }

        // Track one height per group section. Scroll and fold animation only build
        // rows that intersect the viewport plus a small overscan window.
        let entry_height = |entry: &TableEntry<'_>| -> f32 {
            match entry {
                TableEntry::GroupSpacer => GROUP_GAP_H,
                TableEntry::GroupHeader { .. } => group_h,
                TableEntry::Rows { row_indices, fold, .. } => {
                    row_indices.len() as f32 * row_h * fold.map_or(1.0, |(progress, _)| progress)
                }
            }
        };
        let scroll_y = f32::from(-self.table_scroll.offset().y).max(0.0);
        let measured_view_h = f32::from(self.viewport_size.get().height);
        let viewport_h = if measured_view_h > 1.0 {
            measured_view_h
        } else {
            f32::from(self.table_scroll.bounds().size.height).max(400.0)
        };
        let overscan = 8.0 * row_h;
        let viewport_top = (scroll_y - overscan).max(0.0);
        let viewport_bottom = scroll_y + viewport_h + overscan;

        let frozen_seam_shadow = |show: bool| -> Vec<BoxShadow> {
            if !show {
                return Vec::new();
            }
            vec![
                BoxShadow::new(px(3.), px(0.), hsla(0., 0., 0., if dark { 0.28 } else { 0.06 }))
                    .blur_radius(px(6.)),
            ]
        };

        let render_header_cell = |col: &ColumnConfig,
                                  idx: usize,
                                  col_w: f32,
                                  is_last_frozen: bool,
                                  cx: &mut Context<Self>|
         -> AnyElement {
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
            let has_quick_filter = self.quick_filters.contains_key(&col.key);
            let menu_col = col.key.clone();
            let resize_col = col.key.clone();
            let hover_col = col.key.clone();
            let drag_col = col.key.clone();
            let th_key = format!("th:{}", col.key.as_str());
            let resize_active = self.col_resize_hover.as_ref() == Some(&col.key)
                || self
                    .col_resize
                    .as_ref()
                    .is_some_and(|(k, _, _)| k == &col.key);
            let drag_active_info = self.col_drag.as_ref().filter(|d| d.active);
            let is_drag_source = drag_active_info.is_some_and(|d| d.col == col.key);
            let settle_remaining = col_settle_state
                .as_ref()
                .filter(|(s, _, _)| s.col == col.key)
                .map(|(_, _, rem)| *rem)
                .unwrap_or(0.0);
            let lift_clamped = col_drag_lift.clamp(0.0, 1.0);
            let drag_source_opacity = 1.0 - (1.0 - 0.35) * lift_clamped;
            let header_ripple_x = if is_drag_source {
                0.0
            } else {
                self.col_ripple.borrow().offset(&col.key)
            };
            let insert_at = idx + 1;
            let can_insert_after = insert_at < cols.len()
                && self.col_drag.is_none()
                && self.col_resize.is_none();
            let insert_hovered = can_insert_after && self.col_insert_hover == Some(insert_at);
            let insert_trigger_key = format!("db-th-insert-{insert_at}");

            div()
                .id(SharedString::from(format!("db-th-{idx}")))
                .relative()
                .w(px(col_w))
                .h(px(header_h))
                .flex_shrink_0()
                .px(SPACING.inset)
                .border_r_1()
                .border_color(if is_last_frozen && hx > 0.5 {
                    divider
                } else {
                    col_line
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACING.inline_tight)
                .cursor(if col_drag_active {
                    folio_ui::REORDER_DRAG_CURSOR
                } else if idx > 0 {
                    folio_ui::REORDER_HOVER_CURSOR
                } else {
                    gpui::CursorStyle::PointingHand
                })
                .when(is_drag_source, |d| {
                    d.opacity(drag_source_opacity)
                        .bg(palette.accent_alpha(0.06 * lift_clamped))
                })
                .when(!is_drag_source && settle_remaining > 0.004, |d| {
                    d.opacity(1.0 - (1.0 - 0.35) * settle_remaining)
                })
                .when(!is_drag_source, |d| d.hover(move |s| s.bg(row_hover_bg)))
                .child(self.anchor_marker(th_key.clone()))
                .when(idx > 0, |d| {
                    let drag_th_key = th_key.clone();
                    d.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let mx = f32::from(ev.position.x);
                            let (grab_offset_x, header_top, measured_w) = this
                                .anchors
                                .borrow()
                                .get(drag_th_key.as_str())
                                .map(|b| {
                                    let left = f32::from(b.left());
                                    let w = f32::from(b.size.width).max(col_w);
                                    ((mx - left).clamp(0.0, w), f32::from(b.top()), w)
                                })
                                .unwrap_or((col_w * 0.5, f32::from(ev.position.y) - 16.0, col_w));
                            this.col_drag = Some(super::pane::ColumnDragState {
                                col: drag_col.clone(),
                                from_visible_idx: idx,
                                start_x: mx,
                                current_x: mx,
                                follower: folio_ui::PointerFollower::new(
                                    ev.position,
                                    std::time::Instant::now(),
                                ),
                                grab_offset_x,
                                col_width: measured_w,
                                header_top,
                                started_at: None,
                                active: false,
                                outside: false,
                                target_slot: idx,
                            });
                            cx.notify();
                        }),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if this.suppress_next_th_click {
                        this.suppress_next_th_click = false;
                        return;
                    }
                    this.open_column_menu(&th_key, menu_col.clone(), window, cx);
                }))
                .child(
                    div()
                        .relative()
                        .when(header_ripple_x.abs() > 0.05, |d| d.left(px(header_ripple_x)))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .when(idx == 0, |d| {
                            let (visible_total, visible_selected) = if self.selected_rows.is_empty() {
                                (0, 0)
                            } else {
                                self.query_result.groups.iter()
                                    .filter(|group| !show_groups || !active_view.collapsed_groups.contains(&group.key))
                                    .flat_map(|group| &group.row_indices)
                                    .fold((0, 0), |(total, selected), &idx| {
                                        (total + 1, selected + usize::from(self.selected_rows.contains(&self.rows[idx].path)))
                                    })
                            };
                            let all_selected = visible_total > 0 && visible_selected == visible_total;
                            let partial = visible_selected > 0 && !all_selected;
                            let checked_any = all_selected || partial;
                            d.child(
                                div()
                                    .id("db-th-select-all")
                                    .size(px(14.))
                                    .flex_shrink_0()
                                    .rounded(RADIUS.chip)
                                    .border_1()
                                    .border_color(if checked_any {
                                        accent
                                    } else {
                                        muted.opacity(0.45)
                                    })
                                    .bg(if checked_any {
                                        accent
                                    } else {
                                        gpui::transparent_black().into()
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .tooltip(|w, cx| {
                                        crate::ui::tooltip(i18n_db::TOOLTIP_SELECT_ALL.get(), w, cx)
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_select_all_visible(cx);
                                    }))
                                    .when(all_selected, |box_div| {
                                        box_div.child(
                                            crate::ui::icon(IconName::Check)
                                                .size(px(10.))
                                                .text_color(gpui_kit::rgb(palette.on_accent)),
                                        )
                                    })
                                    .when(partial, |box_div| {
                                        box_div.child(
                                            div()
                                                .w(px(7.))
                                                .h(px(1.5))
                                                .rounded_full()
                                                .bg(gpui_kit::rgb(palette.on_accent)),
                                        )
                                    }),
                            )
                        })
                        .child(
                            crate::ui::icon(column_icon(&col.key, ty))
                                .size(px(12.5))
                                .flex_shrink_0()
                                .text_color(muted),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(db_type.header))
                                .font_medium()
                                .text_color(muted)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(label),
                        ),
                )
                .when(col.key == ColumnKey::BuiltIn(BuiltInColumn::Tags), |d| {
                    d.child(
                        crate::ui::control_sized(
                            "db-th-manage-tags",
                            IconName::Settings,
                            20.,
                            12.,
                        )
                        .relative()
                        .child(self.anchor_marker("db-th-manage-tags"))
                        .tooltip(|w, cx| {
                            crate::ui::tooltip(i18n_db::BTN_MANAGE_TAGS.get(), w, cx)
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_tag_manager("db-th-manage-tags", window, cx);
                        })),
                    )
                })
                .when(has_quick_filter, |d| {
                    d.child(
                        crate::ui::icon(IconName::SlidersHorizontal)
                            .size(px(11.))
                            .flex_shrink_0()
                            .text_color(accent),
                    )
                })
                .when_some(sort_dir, |d, desc| {
                    d.child(
                        crate::ui::icon(if desc {
                            IconName::ArrowDown
                        } else {
                            IconName::ArrowUp
                        })
                        .size(px(11.5))
                        .flex_shrink_0()
                        .text_color(accent),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!("db-th-resize-{idx}")))
                        .absolute()
                        .top(px(12.))
                        .bottom_0()
                        .right(px(-4.))
                        .w(px(8.))
                        .flex()
                        .justify_center()
                        .cursor(gpui::CursorStyle::ResizeLeftRight)
                        .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                            let next = on.then(|| hover_col.clone());
                            if this.col_resize_hover != next
                                && (*on || this.col_resize_hover.as_ref() == Some(&hover_col))
                            {
                                this.col_resize_hover = next;
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.col_resize =
                                    Some((resize_col.clone(), f32::from(ev.position.x), col_w));
                                cx.notify();
                            }),
                        )
                        .when(resize_active, |grip| {
                            grip.child(div().w(px(2.)).h_full().bg(accent))
                        }),
                )
                .when(can_insert_after, |d| {
                    let trigger_key_click = insert_trigger_key.clone();
                    d.child(
                        div()
                            .id(SharedString::from(format!("db-th-insert-{idx}")))
                            .absolute()
                            .top(px(1.))
                            .right(px(-7.))
                            .w(px(14.))
                            .h(px(14.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(self.anchor_marker(insert_trigger_key))
                            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                                let next = on.then_some(insert_at);
                                if this.col_insert_hover != next
                                    && (*on || this.col_insert_hover == Some(insert_at))
                                {
                                    this.col_insert_hover = next;
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.col_insert_hover = None;
                                this.open_add_property_overlay(
                                    &trigger_key_click,
                                    false,
                                    Some(insert_at),
                                    window,
                                    cx,
                                );
                            }))
                            .when(insert_hovered, |btn| {
                                btn.child(
                                    div()
                                        .size(px(14.))
                                        .rounded_full()
                                        .bg(accent)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            crate::ui::icon(IconName::Plus)
                                                .size(px(9.5))
                                                .text_color(gpui_kit::rgb(palette.on_accent)),
                                        ),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .top(px(14.))
                                        .left(px(6.))
                                        .w(px(2.))
                                        .h(px((header_h - 15.0).max(0.0)))
                                        .bg(accent.opacity(0.45)),
                                )
                            }),
                    )
                })
                .into_any_element()
        };

        // Table Header Row
        let header_row = div()
            .h(px(header_h))
            .w_full()
            .flex_shrink_0()
            .bg(header_bg)
            .border_b_1()
            .border_color(divider)
            .flex()
            .items_center()
            .when(freeze_first, |row| {
                row.child(
                    div()
                        .w(px(frozen_w))
                        .h_full()
                        .flex_shrink_0()
                        .bg(header_bg)
                        .shadow(frozen_seam_shadow(hx > 0.5))
                        .child(render_header_cell(&cols[0], 0, frozen_w, true, cx)),
                )
            })
            .child(
                div().flex_1().min_w_0().h_full().overflow_hidden().child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .ml(px(-hx))
                        .children(scroll_cols.iter().enumerate().map(|(i, col)| {
                            let w = if !freeze_first && i == 0 {
                                col.width.max(140.0)
                            } else {
                                col.width.max(MIN_COL_W)
                            };
                            render_header_cell(col, i + scroll_start, w, false, cx)
                        }))
                        .child(
                            div()
                                .id("db-th-add-prop")
                                .relative()
                                .w(px(ADD_PROP_W))
                                .h_full()
                                .flex_shrink_0()
                                .px(SPACING.inset)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .cursor_pointer()
                                .text_size(px(db_type.header))
                                .text_color(muted)
                                .hover(move |s| s.bg(row_hover_bg).text_color(text_color))
                                .child(self.anchor_marker("db-th-add-prop"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_add_property_overlay(
                                        "db-th-add-prop",
                                        true,
                                        None,
                                        window,
                                        cx,
                                    );
                                }))
                                .child(crate::ui::icon(IconName::Plus).size(px(12.)).text_color(muted))
                                .child(i18n_db::BTN_ADD_PROPERTY.get()),
                        ),
                ),
            );

        // Table Body (virtualized)
        let mut body_list = div().w_full().flex().flex_col();
        if entries.is_empty() {
            body_list = body_list.child(
                div()
                    .w_full()
                    .py(SPACING.page)
                    .px(SPACING.inset_surface)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(SPACING.stack)
                    .child(
                        div()
                            .size(px(40.))
                            .rounded(RADIUS.card)
                            .bg(header_bg)
                            .border_1()
                            .border_color(subtle_border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                crate::ui::icon(IconName::Table2)
                                    .size(px(18.))
                                    .text_color(muted),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(db_type.body))
                            .font_medium()
                            .text_color(muted)
                            .child(i18n_db::EMPTY_ROWS.get()),
                    ),
            );
        } else {
            let render_data_row = |row_idx: usize,
                                   group_key: &SharedString,
                                   cx: &mut Context<Self>|
             -> Stateful<Div> {
                let row = &self.rows[row_idx];
                let row_group_name = SharedString::from(format!("db-row-grp-{row_idx}-{group_key}"));
                let scroll_cells: Vec<AnyElement> = scroll_cols
                    .iter()
                    .enumerate()
                    .map(|(c_idx, col)| {
                        let abs_c_idx = c_idx + scroll_start;
                        let cw = if !freeze_first && c_idx == 0 {
                            col.width.max(140.0)
                        } else {
                            col.width.max(MIN_COL_W)
                        };
                        let resize_line = self.col_resize_hover.as_ref() == Some(&col.key)
                            || self
                                .col_resize
                                .as_ref()
                                .is_some_and(|(k, _, _)| k == &col.key);
                        let drag_active_info = self.col_drag.as_ref().filter(|d| d.active);
                        let is_drag_source = drag_active_info.is_some_and(|d| d.col == col.key);
                        let settle_remaining = col_settle_state
                            .as_ref()
                            .filter(|(s, _, _)| s.col == col.key)
                            .map(|(_, _, rem)| *rem)
                            .unwrap_or(0.0);
                        let drag_source_opacity = 1.0 - (1.0 - 0.35) * col_drag_lift;
                        div()
                            .relative()
                            .w(px(cw))
                            .h_full()
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(col_line)
                            .when(is_drag_source, |d| {
                                d.opacity(drag_source_opacity)
                                    .bg(palette.accent_alpha(0.04 * col_drag_lift))
                            })
                            .when(!is_drag_source && settle_remaining > 0.004, |d| {
                                d.opacity(1.0 - (1.0 - 0.35) * settle_remaining)
                            })
                            .child(self.render_table_cell(
                                row,
                                &col.key,
                                row_idx,
                                abs_c_idx,
                                db_type,
                                group_key,
                                row_group_name.clone(),
                                cx,
                            ))
                            .when(resize_line, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .right(px(-1.))
                                        .w(px(2.))
                                        .bg(accent),
                                )
                            })
                            .into_any_element()
                    })
                    .collect();

                let primary_resize_line = freeze_first
                    && (self.col_resize_hover.as_ref() == Some(&cols[0].key)
                        || self
                            .col_resize
                            .as_ref()
                            .is_some_and(|(k, _, _)| k == &cols[0].key));

                let right_click_path = row.path.clone();
                let is_row_selected = self.selected_rows.contains(&row.path);
                let row_selected_bg = palette.accent_alpha(0.06);
                let drag_paths = if is_row_selected {
                    self.selected_paths_in_order()
                } else {
                    vec![row.path.clone()]
                };
                let drag_path = row.path.clone();
                let drag_group = group_key.clone();
                let menu_group = group_key.clone();
                let drag_title = row.title.clone();
                let drag_move_bounds = self.batch_move_bounds.clone();
                let drag_trash_bounds = self.batch_trash_bounds.clone();
                let pane_handle = cx.entity().downgrade();
                div()
                    .id(SharedString::from(format!("db-row-{row_idx}")))
                    .group(row_group_name.clone())
                    .on_drag(
                        super::pane::DatabaseRowDrag { paths: drag_paths },
                        move |dragged, offset, _, cx| {
                            let _ = pane_handle.update(cx, |this, cx| {
                                this.dragging_rows
                                    .store(true, std::sync::atomic::Ordering::Relaxed);
                                if !this.selected_rows.contains(&drag_path) {
                                    this.selected_rows.clear();
                                    this.selected_rows.insert(drag_path.clone());
                                    this.selection_anchor =
                                        Some((drag_path.clone(), drag_group.clone()));
                                }
                                cx.notify();
                            });
                            cx.new(|_| super::pane::DatabaseRowDragPreview {
                                count: dragged.paths.len(),
                                path: drag_path.clone(),
                                title: drag_title.clone(),
                                offset,
                                move_bounds: drag_move_bounds.clone(),
                                trash_bounds: drag_trash_bounds.clone(),
                            })
                        },
                    )
                    .w_full()
                    .h(px(row_h))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(divider)
                    .when(is_row_selected, |d| d.bg(row_selected_bg))
                    .flex()
                    .items_center()
                    .hover(move |s| s.bg(row_hover_bg))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.select_cell(
                                right_click_path.clone(),
                                ColumnKey::BuiltIn(BuiltInColumn::Title),
                                menu_group.clone(),
                                window,
                                cx,
                            );
                            this.open_overlay_at(
                                ev.position,
                                gpui::Anchor::TopLeft,
                                ActiveOverlay::RowMenu {
                                    path: right_click_path.clone(),
                                    group: menu_group.clone(),
                                },
                                cx,
                            );
                        }),
                    )
                    .when(freeze_first, |row_div| {
                        let frozen_cell = self.render_table_cell(
                            row,
                            &cols[0].key,
                            row_idx,
                            0,
                            db_type,
                            group_key,
                            row_group_name.clone(),
                            cx,
                        );
                        row_div.child(
                            div()
                                .relative()
                                .w(px(frozen_w))
                                .h_full()
                                .flex_shrink_0()
                                .bg(bg)
                                .group_hover(row_group_name.clone(), move |s| s.bg(row_hover_bg))
                                .border_r_1()
                                .border_color(if hx > 0.5 { divider } else { col_line })
                                .shadow(frozen_seam_shadow(hx > 0.5))
                                .child(
                                    div()
                                        .size_full()
                                        .when(is_row_selected, |d| d.bg(row_selected_bg))
                                        .child(frozen_cell),
                                )
                                .when(primary_resize_line, |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .right(px(-1.))
                                            .w(px(2.))
                                            .bg(accent),
                                    )
                                }),
                        )
                    })
                    .child(
                        div().flex_1().min_w_0().h_full().overflow_hidden().child(
                            div()
                                .h_full()
                                .flex()
                                .items_center()
                                .ml(px(-hx))
                                .children(scroll_cells),
                        ),
                    )
            };

            let mut layout_y = 0.0;
            let mut skipped_height = 0.0;
            for (entry_idx, entry) in entries.into_iter().enumerate() {
                let top = layout_y;
                let height = entry_height(&entry);
                layout_y += height;
                if layout_y <= viewport_top || top >= viewport_bottom {
                    skipped_height += height;
                    continue;
                }
                if skipped_height > 0.0 {
                    body_list = body_list.child(div().h(px(skipped_height)).flex_shrink_0());
                    skipped_height = 0.0;
                }
                match entry {
                    TableEntry::GroupSpacer => {
                        body_list = body_list.child(
                            div()
                                .id(SharedString::from(format!("db-grp-gap-{entry_idx}")))
                                .w_full()
                                .h(px(GROUP_GAP_H))
                                .flex_shrink_0(),
                        );
                    }
                    TableEntry::GroupHeader {
                        key,
                        label,
                        color,
                        count,
                        collapsed,
                    } => {
                        let toggle_key = key.to_owned();
                        let is_unset = key == UNSET_GROUP_KEY;
                        let display_label = if is_unset {
                            match active_view.group_by.as_ref() {
                                Some(ColumnKey::BuiltIn(BuiltInColumn::Folder)) => {
                                    i18n_db::QF_ROOT_FOLDER.get()
                                }
                                _ => i18n_db::GROUP_UNSET.get(),
                            }
                        } else {
                            label
                        };
                        body_list = body_list.child(
                            div()
                                .id(SharedString::from(format!("db-grp-hdr-{entry_idx}")))
                                .w_full()
                                .h(px(group_h))
                                .flex_shrink_0()
                                .px(SPACING.inset)
                                .bg(header_bg)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .hover(move |s| s.bg(row_hover_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let collapsed_vec =
                                        &mut this.document.active_view_mut().collapsed_groups;
                                    let opening = if let Some(pos) =
                                        collapsed_vec.iter().position(|k| k == &toggle_key)
                                    {
                                        collapsed_vec.remove(pos);
                                        true
                                    } else {
                                        collapsed_vec.push(toggle_key.clone());
                                        false
                                    };
                                    if !cx.reduce_motion() {
                                        let now = std::time::Instant::now();
                                        let from = this.group_folds.get(&toggle_key).map_or(
                                            if opening { 0.0 } else { 1.0 },
                                            |fold| fold.sample(now).0,
                                        );
                                        this.group_folds.insert(
                                            toggle_key.clone(),
                                            crate::ui::FoldClip {
                                                from,
                                                opening,
                                                started: now,
                                            },
                                        );
                                    }
                                    this.emit_document_change(cx);
                                    cx.notify();
                                }))
                                .child(crate::ui::fold_chevron(
                                    active_folds.get(key).map_or(
                                        if collapsed { 0.0 } else { 1.0 },
                                        |(progress, _)| *progress,
                                    ),
                                    px(13.),
                                    muted,
                                ))
                                .when_some(color, |d, c| {
                                    d.child(render_colored_pill(
                                        display_label,
                                        c,
                                        None,
                                        dark,
                                        db_type.pill,
                                    ))
                                })
                                .when(color.is_none(), |d| {
                                    d.child(
                                        div()
                                            .text_size(px(db_type.body))
                                            .font_semibold()
                                            .text_color(if is_unset { muted } else { text_color })
                                            .child(display_label.to_owned()),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(px(db_type.meta))
                                        .text_color(muted)
                                        .child(format!("{count}")),
                                ),
                        );
                    }
                    TableEntry::Rows { group_key, row_indices, fold } => {
                        let group_key = SharedString::from(group_key.to_owned());
                        let start = ((viewport_top - top).max(0.0) / row_h).floor() as usize;
                        let end = (((viewport_bottom - top).min(height) / row_h).ceil() as usize)
                            .min(row_indices.len());
                        let visible_rows = row_indices[start..end]
                            .iter()
                            .enumerate()
                            .map(|(i, &row_idx)| {
                                let row = render_data_row(row_idx, &group_key, cx);
                                if fold.is_some() {
                                    let reveal = (height / row_h - (start + i) as f32).clamp(0.0, 1.0);
                                    row.opacity(0.55 + 0.45 * reveal)
                                } else {
                                    row
                                }
                            });
                        body_list = body_list.child(
                            div()
                                .id(SharedString::from(format!("db-grp-drawer-{entry_idx}")))
                                .relative()
                                .w_full()
                                .h(px(height))
                                .flex_shrink_0()
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .when(start > 0, |section| {
                                    section.child(div().h(px(start as f32 * row_h)).flex_shrink_0())
                                })
                                .children(visible_rows)
                                .when(fold.is_some_and(|(_, opening)| !opening), |clip| {
                                    clip.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .block_mouse_except_scroll(),
                                    )
                                }),
                        );
                    }
                }
            }
            if skipped_height > 0.0 {
                body_list = body_list.child(div().h(px(skipped_height)).flex_shrink_0());
            }
        }

        // Bottom "+ New Note" inline row
        let new_note_row = if self.new_note_active {
            div()
                .id("db-new-note-editing")
                .w_full()
                .h(px(row_h))
                .flex_shrink_0()
                .px(SPACING.inset)
                .border_b_1()
                .border_color(divider)
                .bg(palette.accent_alpha(0.04))
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .child(crate::ui::icon(IconName::Plus).size(px(13.)).text_color(accent))
                .child(
                    div()
                        .flex_1()
                        .max_w(px(320.))
                        .child(
                            Input::new(&self.new_note_input)
                                .appearance(false)
                                .bordered(false)
                                .px(SPACING.none)
                                .py(SPACING.none)
                                .text_size(px(db_type.body)),
                        ),
                )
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
                .relative()
                .w_full()
                .h(px(row_h))
                .flex_shrink_0()
                .px(SPACING.inset)
                .border_b_1()
                .border_color(divider)
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .cursor_pointer()
                .text_size(px(db_type.body))
                .text_color(muted)
                .hover(move |s| s.bg(row_hover_bg).text_color(text_color))
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_new_note_overlay("db-new-note-row", window, cx);
                }))
                .child(self.anchor_marker("db-new-note-row"))
                .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                .child(i18n_db::BTN_NEW_NOTE.get())
        };
        body_list = body_list.child(new_note_row);

        // Stat Footer Row
        let render_stat_cell = |col: &ColumnConfig,
                                idx: usize,
                                col_w: f32,
                                cx: &mut Context<Self>|
         -> AnyElement {
            let stat_val = self.query_result.stats.get(&col.key).cloned();
            let stat_col = col.key.clone();
            let stat_key = format!("stat:{}", col.key.as_str());
            let label = stat_val
                .map(|val| format!("{} {val}", i18n_db::stat_label(col.stat)))
                .unwrap_or_default();
            div()
                .id(SharedString::from(format!("db-stat-{idx}")))
                .relative()
                .w(px(col_w))
                .h(px(footer_h))
                .flex_shrink_0()
                .px(SPACING.inset)
                .border_r_1()
                .border_color(col_line)
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(db_type.meta))
                .text_color(muted)
                .hover(move |s| s.bg(hover_bg).text_color(text_color))
                .child(self.anchor_marker(stat_key.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open_anchored_overlay(
                        &stat_key,
                        false,
                        true,
                        ActiveOverlay::StatMenu(stat_col.clone()),
                        cx,
                    );
                }))
                .child(label)
                .into_any_element()
        };

        let footer_row = div()
            .h(px(footer_h))
            .w_full()
            .flex_shrink_0()
            .bg(header_bg)
            .border_t_1()
            .border_color(divider)
            .flex()
            .items_center()
            .when(freeze_first, |row| {
                row.child(
                    div()
                        .w(px(frozen_w))
                        .h_full()
                        .flex_shrink_0()
                        .bg(header_bg)
                        .shadow(frozen_seam_shadow(hx > 0.5))
                        .child(render_stat_cell(&cols[0], 0, frozen_w, cx)),
                )
            })
            .child(
                div().flex_1().min_w_0().h_full().overflow_hidden().child(
                    div()
                        .h_full()
                        .flex()
                        .items_center()
                        .ml(px(-hx))
                        .children(scroll_cols.iter().enumerate().map(|(i, col)| {
                            let w = if !freeze_first && i == 0 {
                                col.width.max(140.0)
                            } else {
                                col.width.max(MIN_COL_W)
                            };
                            render_stat_cell(col, i + scroll_start, w, cx)
                        })),
                ),
            );

        // Interactive Horizontal Scrollbar (visible whenever columns overflow horizontally)
        let hscroll_bar = (max_hx > 1.0).then(|| {
            let track_pad_x = f32::from(SPACING.inline);
            let track_w = (avail_scroll_w - track_pad_x * 2.0).max(40.0);
            let thumb_w = (track_w * (avail_scroll_w / total_scroll_w)).clamp(36.0, track_w);
            let travel = (track_w - thumb_w).max(0.0);
            let thumb_x = if max_hx > 0.0 {
                travel * (hx / max_hx)
            } else {
                0.0
            };
            let hx_per_px = if travel > 0.5 { max_hx / travel } else { 0.0 };
            let dragging_thumb = self.hscroll_drag.is_some();
            let track_bounds: Rc<Cell<Bounds<Pixels>>> = Rc::new(Cell::new(Bounds::default()));
            let track_bounds_set = track_bounds.clone();
            let track_bounds_click = track_bounds.clone();

            div()
                .id("db-hscroll-lane")
                .h(px(HSCROLL_LANE_H))
                .w_full()
                .flex_shrink_0()
                .bg(header_bg)
                .border_t_1()
                .border_color(palette.subtle_divider())
                .flex()
                .items_center()
                .when(freeze_first, |row| {
                    row.child(
                        div()
                            .w(px(frozen_w))
                            .h_full()
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(col_line),
                    )
                })
                .child(
                    div()
                        .id("db-hscroll-track-wrap")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .px(SPACING.inline)
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id("db-hscroll-track")
                                .relative()
                                .w_full()
                                .h(px(HSCROLL_LANE_H))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .child(
                                    canvas(
                                        move |bounds, _, _| track_bounds_set.set(bounds),
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        let b = track_bounds_click.get();
                                        let local_x = f32::from(ev.position.x - b.origin.x);
                                        let bw = f32::from(b.size.width).max(1.0);
                                        let target_left = (local_x - thumb_w * 0.5).clamp(0.0, (bw - thumb_w).max(0.0));
                                        let norm = if bw > thumb_w {
                                            target_left / (bw - thumb_w)
                                        } else {
                                            0.0
                                        };
                                        this.hx = (norm * max_hx).clamp(0.0, max_hx);
                                        this.hscroll_drag = Some((
                                            f32::from(ev.position.x),
                                            this.hx,
                                            hx_per_px,
                                            max_hx,
                                        ));
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .id("db-hscroll-thumb")
                                        .absolute()
                                        .left(px(thumb_x))
                                        .w(px(thumb_w))
                                        .h(px(6.))
                                        .rounded_full()
                                        .bg(if dragging_thumb {
                                            palette.scroll_thumb_active()
                                        } else {
                                            palette.scroll_thumb()
                                        })
                                        .hover(move |s| s.h(px(8.)).bg(palette.scroll_thumb_hover()))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.hscroll_drag = Some((
                                                    f32::from(ev.position.x),
                                                    this.hx,
                                                    hx_per_px,
                                                    max_hx,
                                                ));
                                                cx.notify();
                                            }),
                                        ),
                                ),
                        ),
                )
        });

        let dragging_any =
            self.col_resize.is_some() || self.hscroll_drag.is_some() || self.col_drag.is_some();
        let viewport_cell = self.viewport_size.clone();
        let table_bounds_cell = self.table_bounds.clone();
        let last_view_w = self.last_measured_view_w;
        let weak_self = cx.weak_entity();
        let measure_table = canvas(
            move |bounds, window, cx| {
                viewport_cell.set(bounds.size);
                table_bounds_cell.set(bounds);
                let w = f32::from(bounds.size.width);
                if w > 1.0 && (w - last_view_w).abs() > 1.0 {
                    let weak = weak_self.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.last_measured_view_w = w;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        let col_drag_card_spec: Option<(ColumnKey, usize, f32, f32, f32, f32)> =
            if let Some(drag) = self.col_drag.as_ref().filter(|d| d.active) {
                let fx = col_drag_follow_x.unwrap_or(drag.current_x);
                Some((
                    drag.col.clone(),
                    drag.from_visible_idx,
                    fx - drag.grab_offset_x,
                    drag.header_top - folio_ui::HORIZONTAL_LIFT_TOP_OFFSET_PX * col_drag_lift,
                    drag.col_width,
                    col_drag_lift,
                ))
            } else if let Some((settle, spring_p, remaining)) = &col_settle_state {
                let target_x = self
                    .anchors
                    .borrow()
                    .get(format!("th:{}", settle.col.as_str()).as_str())
                    .map(|b| f32::from(b.left()))
                    .unwrap_or(settle.release_x);
                let x = settle.release_x + (target_x - settle.release_x) * *spring_p;
                let y = settle.header_top
                    - folio_ui::HORIZONTAL_LIFT_TOP_OFFSET_PX * (1.0 - *spring_p);
                Some((
                    settle.col.clone(),
                    settle.col_idx,
                    x,
                    y,
                    settle.col_width,
                    *remaining,
                ))
            } else {
                None
            };
        let col_drag_preview = col_drag_card_spec.map(|(col_key, col_idx, card_x, card_y, col_w, lift)| {
            let lift = lift.clamp(0.0, 1.0);
            let schema = match &col_key {
                ColumnKey::Property(k) => self.document.property_schema(k),
                _ => None,
            };
            let label = column_label(&col_key, schema);
            let preview_rows: Vec<_> = self.rows.iter().take(8).cloned().collect();
            let card_w = col_w.clamp(88.0, 360.0);
            let card_h = (header_h + preview_rows.len() as f32 * row_h).min(360.0);
            let shadows = vec![
                BoxShadow::new(px(0.), px(8. * lift), hsla(0., 0., 0., 0.12 * lift))
                    .blur_radius(px(22. * lift)),
                BoxShadow::new(px(0.), px(2. * lift), hsla(0., 0., 0., 0.06 * lift))
                    .blur_radius(px(6. * lift)),
            ];
            let mut body = div().flex().flex_col().w_full();
            let preview_group = SharedString::from("\0db-col-drag-preview");
            for (r_ix, row) in preview_rows.iter().enumerate() {
                body = body.child(
                    div()
                        .w_full()
                        .h(px(row_h))
                        .border_t_1()
                        .border_color(col_line)
                        .overflow_hidden()
                        .child(self.render_table_cell(
                            row,
                            &col_key,
                            r_ix,
                            col_idx,
                            db_type,
                            &preview_group,
                            SharedString::from(format!("db-col-drag-preview-{r_ix}")),
                            cx,
                        )),
                );
            }
            deferred(
                anchored()
                    .position(point(px(card_x), px(card_y)))
                    .position_mode(AnchoredPositionMode::Window)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .w(px(card_w))
                            .max_h(px(card_h))
                            .overflow_hidden()
                            .rounded(RADIUS.card)
                            .bg(Rgba { a: 0.72, ..bg })
                            .border_1()
                            .border_color(Rgba {
                                a: subtle_border.a * (0.25 + 0.55 * lift),
                                ..subtle_border
                            })
                            .shadow(shadows)
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .w_full()
                                    .h(px(header_h))
                                    .px(SPACING.inset)
                                    .bg(Rgba { a: 0.78, ..header_bg })
                                    .flex()
                                    .items_center()
                                    .text_size(px(db_type.header))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text_color)
                                    .child(div().min_w_0().truncate().child(label)),
                            )
                            .child(body),
                    ),
            )
            .with_priority(3)
        });
        let col_drop_target: Option<Bounds<Pixels>> = self
            .col_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|drag| {
                let unchanged = drag.outside
                    || drag.target_slot == drag.from_visible_idx
                    || drag.target_slot == drag.from_visible_idx + 1;
                if unchanged {
                    return None;
                }
                let anchors = self.anchors.borrow();
                let line_x = if drag.target_slot >= cols.len() {
                    cols.last().and_then(|c| {
                        anchors
                            .get(format!("th:{}", c.key.as_str()).as_str())
                            .map(|b| f32::from(b.right()))
                    })
                } else {
                    cols.get(drag.target_slot).and_then(|c| {
                        anchors
                            .get(format!("th:{}", c.key.as_str()).as_str())
                            .map(|b| f32::from(b.left()))
                    })
                }?;
                let line_h = (header_h + (self.rows.len() as f32 * row_h).min(viewport_h))
                    .max(header_h + 40.0);
                let thick = folio_ui::DROP_INDICATOR_THICKNESS_PX;
                Some(Bounds::new(
                    point(px(line_x - thick * 0.5), px(drag.header_top)),
                    size(px(thick), px(line_h)),
                ))
            });
        let (sampled_col_indicator, col_indicator_anim) = self
            .col_drop_indicator
            .borrow_mut()
            .sample(col_drop_target, now, reduce_motion);
        if col_indicator_anim {
            window.request_animation_frame();
        }
        let col_drop_indicator_overlay = sampled_col_indicator.map(|sampled| {
            let line_color: gpui::Hsla = accent.into();
            deferred(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        folio_ui::paint_drop_indicator(sampled, line_color, window);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .with_priority(4)
        });

        div()
            .id("db-table-root")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(measure_table)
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
            .when_some(hscroll_bar, |root, bar| root.child(bar))
            .children(col_drag_preview)
            .children(col_drop_indicator_overlay)
            .child(footer_row)
            .when(dragging_any, |root| {
                let move_entity = cx.weak_entity();
                let up_entity = cx.weak_entity();
                let key_entity = cx.weak_entity();
                let drag_cursor = col_drag_active;
                root.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = move_entity.update(cx, |this, cx| {
                                        let mx = f32::from(ev.position.x);
                                        this.update_column_resize(mx, cx);
                                        this.update_hscroll_drag(mx, cx);
                                        this.update_column_drag(ev.position, cx);
                                    });
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = up_entity.update(cx, |this, cx| {
                                        this.finish_column_resize(cx);
                                        this.finish_hscroll_drag(cx);
                                        this.finish_column_drag(cx);
                                    });
                                }
                            });
                            window.on_key_event(move |ev: &KeyDownEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture
                                    && ev.keystroke.key.as_str() == "escape"
                                {
                                    let _ = key_entity.update(cx, |this, cx| {
                                        if this.cancel_column_drag(cx) {
                                            cx.stop_propagation();
                                        }
                                    });
                                }
                            });
                        },
                    )
                    .when(drag_cursor, |el| el.cursor(folio_ui::REORDER_DRAG_CURSOR))
                    .absolute()
                    .size_full(),
                )
            })
            .into_any_element()
    }

    pub(crate) fn update_hscroll_drag(&mut self, mouse_x: f32, cx: &mut Context<Self>) {
        let Some((start_x, start_hx, per_px, max_hx)) = self.hscroll_drag else {
            return;
        };
        let next_hx = (start_hx + (mouse_x - start_x) * per_px).clamp(0.0, max_hx);
        if (next_hx - self.hx).abs() > 0.1 {
            self.hx = next_hx;
            cx.notify();
        }
    }

    pub(crate) fn finish_hscroll_drag(&mut self, cx: &mut Context<Self>) {
        if self.hscroll_drag.take().is_some() {
            cx.notify();
        }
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

    pub(crate) fn update_column_drag(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let mouse_x = f32::from(pos.x);
        let Some(drag) = self.col_drag.as_mut() else {
            return;
        };
        let now = std::time::Instant::now();
        if !drag.active {
            if (mouse_x - drag.start_x).abs() < COL_DRAG_SLOP {
                return;
            }
            drag.active = true;
            drag.started_at = Some(now);
            drag.follower = folio_ui::PointerFollower::new(pos, now);
            self.col_drop_settle = None;
            self.col_drop_indicator.borrow_mut().reset();
            self.col_insert_hover = None;
        }
        let outside = folio_ui::is_outside_cancel_bounds(
            pos,
            self.table_bounds.get(),
            px(folio_ui::CANCEL_OUTSIDE_MARGIN_PX),
        );
        if let Some(drag) = self.col_drag.as_mut() {
            drag.current_x = mouse_x;
            drag.follower.set_target(pos);
            drag.outside = outside;
        }
        if !outside {
            let cols = self.visible_table_columns();
            let anchors = self.anchors.borrow();
            let slot = cols
                .iter()
                .skip(1)
                .filter(|c| {
                    anchors
                        .get(format!("th:{}", c.key.as_str()).as_str())
                        .is_some_and(|b| f32::from(b.left() + b.size.width / 2.0) < mouse_x)
                })
                .count()
                + 1;
            if let Some(drag) = self.col_drag.as_mut() {
                drag.target_slot = slot.clamp(1, cols.len());
            }
        }
        cx.notify();
    }

    pub(crate) fn cancel_column_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.col_drag.take() else {
            return false;
        };
        let now = std::time::Instant::now();
        self.col_ripple.borrow_mut().clear_gap(now);
        if !drag.active {
            return false;
        }
        self.suppress_next_th_click = true;
        let release_x = f32::from(drag.follower.current().x) - drag.grab_offset_x;
        self.col_drop_settle = Some(super::pane::ColumnDropSettle {
            col: drag.col,
            col_idx: drag.from_visible_idx,
            release_x,
            header_top: drag.header_top,
            col_width: drag.col_width,
            started_at: now,
        });
        cx.notify();
        true
    }

    pub(crate) fn finish_column_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.col_drag.take() else {
            return;
        };
        let now = std::time::Instant::now();
        self.col_ripple.borrow_mut().clear_gap(now);
        if !drag.active {
            return;
        }
        self.suppress_next_th_click = true;
        let release_x = f32::from(drag.follower.current().x) - drag.grab_offset_x;
        let mut landed_idx = drag.from_visible_idx;
        let unchanged = drag.outside
            || drag.target_slot == drag.from_visible_idx
            || drag.target_slot == drag.from_visible_idx + 1;
        if !unchanged {
            let visible_cols = self.visible_table_columns();
            let view_cols = &mut self.document.active_view_mut().columns;
            if let Some(from_phys) = view_cols.iter().position(|c| c.key == drag.col) {
                let moved = view_cols.remove(from_phys);
                let target_phys = if drag.target_slot >= visible_cols.len() {
                    view_cols.len()
                } else {
                    let anchor_key = &visible_cols[drag.target_slot].key;
                    view_cols
                        .iter()
                        .position(|c| &c.key == anchor_key)
                        .unwrap_or(view_cols.len())
                };
                view_cols.insert(target_phys, moved);
                landed_idx = if drag.target_slot > drag.from_visible_idx {
                    drag.target_slot.saturating_sub(1)
                } else {
                    drag.target_slot
                };
                self.emit_document_change(cx);
            }
        }
        self.col_drop_settle = Some(super::pane::ColumnDropSettle {
            col: drag.col,
            col_idx: landed_idx,
            release_x,
            header_top: drag.header_top,
            col_width: drag.col_width,
            started_at: now,
        });
        cx.notify();
    }
}
