//! Virtualized table grid rendering (header, grouped rows, stat footer, horizontal scrollbar, column drag).

use std::rc::Rc;

use crate::ui::FolioTooltipExt as _;

use gpui::{
    Bounds, BoxShadow, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, ScrollEvent, canvas, hsla, linear_color_stop, linear_gradient,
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
    ADD_PROP_W, GROUP_GAP_H, MIN_COL_W, TableEntry, frozen_seam_progress, resolve_horizontal_wheel,
};
use crate::{
    database::{
        cell_editor::{column_icon, column_label, render_colored_pill},
        model::{BuiltInColumn, ColumnConfig, ColumnKey, RowHeight},
        pane::{self, ActiveOverlay, DatabasePane, DbType},
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, SPACING, scrollbar_horizontal_handle, scrollbar_vertical},
};

impl DatabasePane {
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
        let (freeze_first, frozen_w, scroll_start, _total_scroll_w, avail_scroll_w, max_hx) =
            self.compute_table_layout(&cols, viewport_w);
        let scroll_cols = &cols[scroll_start..];
        let now = std::time::Instant::now();
        let reduce_motion = cx.reduce_motion();
        let (
            hscroll_right_inset,
            hx,
            col_drag_active,
            col_drag_follow_x,
            col_drag_lift,
            col_settle_state,
            active_folds,
        ) = {
            let table = self.table_mut();
            let has_vscroll = table.table_scroll.max_offset().y > px(0.5);
            let hscroll_right_inset = if has_vscroll { 16.0 } else { 0.0 };
            let track_viewport_w = (avail_scroll_w - hscroll_right_inset).max(1.0);
            let hx = table.hscroll.sync_layout(max_hx, track_viewport_w);

            let col_drag_active = table.col_drag.as_ref().is_some_and(|d| d.active);
            let col_drag_follow_x =
                if let Some(drag) = table.col_drag.as_mut().filter(|d| d.active) {
                    let (pt, moving) = drag.follower.step(now, reduce_motion);
                    if moving {
                        window.request_animation_frame();
                    }
                    Some(f32::from(pt.x))
                } else {
                    None
                };
            let col_drag_lift = table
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
                    let (lift, animating) =
                        folio_ui::lift_pop_curve(started.elapsed().as_secs_f32());
                    if animating {
                        window.request_animation_frame();
                    }
                    lift
                })
                .unwrap_or(1.0);
            let col_settle_state: Option<(pane::ColumnDropSettle, f32, f32)> =
                if let Some(settle) = table.col_drop_settle.clone() {
                    if reduce_motion {
                        table.col_drop_settle = None;
                        None
                    } else {
                        let (spring_p, active) = folio_ui::spring_settle_progress(
                            settle.started_at.elapsed().as_secs_f32(),
                        );
                        if !active {
                            table.col_drop_settle = None;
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
                let mut ripple = table.col_ripple.borrow_mut();
                if let Some(drag) = table.col_drag.as_ref().filter(|d| d.active) {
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
            table.group_folds.retain(|key, fold| {
                let (progress, moving) = fold.sample(now);
                let moving = moving && !reduce_motion;
                if moving {
                    active_folds.insert(key.clone(), (progress, fold.opening));
                }
                moving
            });
            if !active_folds.is_empty() {
                window.request_animation_frame();
            }
            (
                hscroll_right_inset,
                hx,
                col_drag_active,
                col_drag_follow_x,
                col_drag_lift,
                col_settle_state,
                active_folds,
            )
        };

        let table = self.table();
        let active_view = self.current_view();
        let table_cfg = active_view.table_config();
        let row_h = db_type.row_h(RowHeight::Standard);
        let header_h = db_type.header_h;
        let footer_h = db_type.footer_h;
        let group_h = db_type.group_h;

        let collapsed_groups = table_cfg
            .map(|c| c.collapsed_groups.as_slice())
            .unwrap_or(&[]);
        let show_groups = active_view.group_by().is_some() || table.projection.groups.len() > 1;
        let mut entries = Vec::new();
        for (group_idx, group) in table.projection.groups.iter().enumerate() {
            let group_key = group.key();
            let collapsed = show_groups && collapsed_groups.iter().any(|k| k == group_key);
            if show_groups {
                if group_idx > 0 {
                    entries.push(TableEntry::GroupSpacer);
                }
                entries.push(TableEntry::GroupHeader {
                    key: group_key,
                    is_unset: group.is_unset(),
                    label: &group.label,
                    color: group.color,
                    count: group.row_indices.len(),
                    collapsed,
                });
            }
            let fold = active_folds.get(group_key).copied();
            if (!collapsed || fold.is_some()) && !group.row_indices.is_empty() {
                entries.push(TableEntry::Rows {
                    group_key,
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
        let scroll_y = f32::from(-table.table_scroll.offset().y).max(0.0);
        let measured_view_h = f32::from(table.viewport_size.get().height);
        let viewport_h = if measured_view_h > 1.0 {
            measured_view_h
        } else {
            f32::from(table.table_scroll.bounds().size.height).max(400.0)
        };
        let overscan = 8.0 * row_h;
        let viewport_top = (scroll_y - overscan).max(0.0);
        let viewport_bottom = scroll_y + viewport_h + overscan;

        let seam_progress = if freeze_first {
            frozen_seam_progress(hx)
        } else {
            0.0
        };
        let frozen_border_color = Rgba {
            r: col_line.r + (divider.r - col_line.r) * seam_progress,
            g: col_line.g + (divider.g - col_line.g) * seam_progress,
            b: col_line.b + (divider.b - col_line.b) * seam_progress,
            a: col_line.a + (divider.a - col_line.a) * seam_progress,
        };
        let fade_alpha = seam_progress * 0.94;
        let paper_fade_strip = |surface: Rgba, left_x: f32| -> Option<Div> {
            (fade_alpha > 0.005).then(|| {
                let base: gpui::Hsla = surface.into();
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(left_x))
                    .w(px(20.))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(base.alpha(fade_alpha), 0.),
                        linear_color_stop(base.alpha(0.), 1.),
                    ))
            })
        };

        let render_header_cell = |col: &ColumnConfig,
                                  idx: usize,
                                  col_w: f32,
                                  is_last_frozen: bool,
                                  cx: &mut Context<Self>|
         -> AnyElement {
            let ty = self.document.column_type(&col.key);
            let is_numeric_col = ty == folio_properties::PropertyType::Number;
            let schema = match &col.key {
                ColumnKey::Property(k) => self.document.property_schema(k),
                _ => None,
            };
            let label = column_label(&col.key, schema);
            let sort_dir = self
                .current_view()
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
            let resize_active = table.col_resize_hover.as_ref() == Some(&col.key)
                || table
                    .col_resize
                    .as_ref()
                    .is_some_and(|(k, _, _)| k == &col.key);
            let drag_active_info = table.col_drag.as_ref().filter(|d| d.active);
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
                table.col_ripple.borrow().offset(&col.key)
            };
            let insert_at = idx + 1;
            let can_insert_after = insert_at < cols.len()
                && table.col_drag.is_none()
                && table.col_resize.is_none();
            let insert_hovered = can_insert_after && table.col_insert_hover == Some(insert_at);
            let insert_trigger_key = format!("db-th-insert-{insert_at}");

            div()
                .id(SharedString::from(format!("db-th-{idx}")))
                .relative()
                .w(px(col_w))
                .h(px(header_h))
                .flex_shrink_0()
                .px(SPACING.inset)
                .border_r_1()
                .border_color(if is_last_frozen {
                    frozen_border_color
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
                            this.table_mut().col_drag = Some(pane::ColumnDragState {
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
                    if this.table().suppress_next_th_click {
                        this.table_mut().suppress_next_th_click = false;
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
                        .when(is_numeric_col && idx > 0, |d| d.justify_end())
                        .gap(SPACING.inline)
                        .when(idx == 0, |d| {
                            let (visible_total, visible_selected) = if self.selected_rows.is_empty() {
                                (0, 0)
                            } else {
                                table.projection.groups.iter()
                                    .filter(|group| {
                                        !show_groups
                                            || !collapsed_groups.iter().any(|k| k == group.key())
                                    })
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
                                    .folio_tooltip("db-table", i18n_db::TOOLTIP_SELECT_ALL.get())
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
                                .when(!is_numeric_col || idx == 0, |d| d.flex_1())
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
                        .folio_tooltip("db-table", i18n_db::BTN_MANAGE_TAGS.get())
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
                            let table = this.table_mut();
                            if table.col_resize_hover != next
                                && (*on || table.col_resize_hover.as_ref() == Some(&hover_col))
                            {
                                table.col_resize_hover = next;
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.table_mut().col_resize =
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
                                let table = this.table_mut();
                                if table.col_insert_hover != next
                                    && (*on || table.col_insert_hover == Some(insert_at))
                                {
                                    table.col_insert_hover = next;
                                    cx.notify();
                                }
                            }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.table_mut().col_insert_hover = None;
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
            .id("db-table-header")
            .h(px(header_h))
            .w_full()
            .flex_shrink_0()
            .bg(header_bg)
            .border_b_1()
            .border_color(divider)
            .flex()
            .items_center()
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                let (horiz, stop) = resolve_horizontal_wheel(ev.delta, ev.modifiers.shift);
                if horiz.abs() > 0.01
                    && max_hx > 0.0
                    && this.table().hscroll.scroll_by(-horiz, max_hx)
                {
                    cx.notify();
                }
                if stop {
                    cx.stop_propagation();
                }
            }))
            .when(freeze_first, |row| {
                row.child(
                    div()
                        .w(px(frozen_w))
                        .h_full()
                        .flex_shrink_0()
                        .bg(header_bg)
                        .child(render_header_cell(&cols[0], 0, frozen_w, true, cx)),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(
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
                                    .child(
                                        crate::ui::icon(IconName::Plus)
                                            .size(px(12.))
                                            .text_color(muted),
                                    )
                                    .child(i18n_db::BTN_ADD_PROPERTY.get()),
                            ),
                    )
                    .children(paper_fade_strip(header_bg, 0.0)),
            );

        // Table Body (virtualized)
        let mut body_list = div()
            .id("db-table-body-list")
            .w_full()
            .min_h_full()
            .flex()
            .flex_col()
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                let (horiz, stop) = resolve_horizontal_wheel(ev.delta, ev.modifiers.shift);
                if horiz.abs() > 0.01
                    && max_hx > 0.0
                    && this.table().hscroll.scroll_by(-horiz, max_hx)
                {
                    cx.notify();
                }
                if stop {
                    cx.stop_propagation();
                }
            }));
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
                            .child(
                                if self.document.source.is_manual() && self.matched_rows.total_rows == 0 {
                                    i18n_db::EMPTY_MANUAL_HINT.get()
                                } else {
                                    i18n_db::EMPTY_ROWS.get()
                                },
                            ),
                    )
                    .when(
                        self.document.source.is_manual() && self.matched_rows.total_rows == 0,
                        |empty| {
                            empty.child(
                                div()
                                    .id("db-empty-add-files")
                                    .mt(SPACING.inline)
                                    .h(px(28.))
                                    .px(SPACING.inset)
                                    .rounded(RADIUS.control)
                                    .bg(palette.accent_alpha(0.11))
                                    .border_1()
                                    .border_color(palette.accent_alpha(0.20))
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .cursor_pointer()
                                    .text_size(px(db_type.header))
                                    .font_medium()
                                    .text_color(accent)
                                    .hover(move |s| s.bg(palette.accent_alpha(0.17)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.open_add_files_overlay("db-btn-add-files", window, cx);
                                    }))
                                    .child(crate::ui::icon(IconName::Plus).size(px(13.)).text_color(accent))
                                    .child(i18n_db::BTN_ADD_FILES.get()),
                            )
                        },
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
                        let resize_line = table.col_resize_hover.as_ref() == Some(&col.key)
                            || table
                                .col_resize
                                .as_ref()
                                .is_some_and(|(k, _, _)| k == &col.key);
                        let drag_active_info = table.col_drag.as_ref().filter(|d| d.active);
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
                                cw,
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
                    && (table.col_resize_hover.as_ref() == Some(&cols[0].key)
                        || table
                            .col_resize
                            .as_ref()
                            .is_some_and(|(k, _, _)| k == &cols[0].key));

                let right_click_path = row.path.clone();
                let is_row_selected = self.selected_rows.contains(&row.path);
                let row_selected_bg = palette.accent_alpha(0.06);
                let drag_payload = pane::DatabaseRowDrag {
                    owner: cx.entity_id(),
                    count: if is_row_selected {
                        self.selected_rows.len()
                    } else {
                        1
                    },
                };
                let drag_path = row.path.clone();
                let drag_group = group_key.clone();
                let menu_group = group_key.clone();
                let drag_title = row.title.clone();
                let drag_untrack_bounds = self.batch_untrack_bounds.clone();
                let drag_move_bounds = self.batch_move_bounds.clone();
                let drag_trash_bounds = self.batch_trash_bounds.clone();
                let pane_handle = cx.entity().downgrade();
                div()
                    .id(SharedString::from(format!("db-row-{row_idx}")))
                    .group(row_group_name.clone())
                    .on_drag(
                        drag_payload,
                        move |dragged, offset, _, cx| {
                            let _ = pane_handle.update(cx, |this, cx| {
                                if !this.selected_rows.contains(&drag_path) {
                                    this.selected_rows.clear();
                                    this.selected_rows.insert(drag_path.clone());
                                    this.selection_anchor =
                                        Some((drag_path.clone(), drag_group.clone()));
                                }
                                this.dragged_paths = this.selected_paths_in_order();
                                cx.notify();
                            });
                            cx.new(|_| pane::DatabaseRowDragPreview {
                                count: dragged.count,
                                path: drag_path.clone(),
                                title: drag_title.clone(),
                                offset,
                                untrack_bounds: drag_untrack_bounds.clone(),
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
                            frozen_w,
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
                                .border_color(frozen_border_color)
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
                        is_unset,
                        label,
                        color,
                        count,
                        collapsed,
                    } => {
                        let toggle_key = key.to_owned();
                        let display_label = if is_unset {
                            match active_view.group_by() {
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
                                    let Some(table_cfg) = this.current_view_mut().table_config_mut()
                                    else {
                                        return;
                                    };
                                    let collapsed_vec = &mut table_cfg.collapsed_groups;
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
                                        let group_folds = &mut this.table_mut().group_folds;
                                        let from = group_folds.get(&toggle_key).map_or(
                                            if opening { 0.0 } else { 1.0 },
                                            |fold| fold.sample(now).0,
                                        );
                                        group_folds.insert(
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
        if max_hx > 0.5 {
            body_list = body_list.child(div().w_full().h(px(12.)).flex_shrink_0());
        }

        // Stat Footer Row
        let render_stat_cell = |col: &ColumnConfig,
                                idx: usize,
                                col_w: f32,
                                is_last_frozen: bool,
                                cx: &mut Context<Self>|
         -> AnyElement {
            let stat_val = table.projection.stats.get(&col.key).cloned();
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
                .border_color(if is_last_frozen {
                    frozen_border_color
                } else {
                    col_line
                })
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(db_type.meta))
                .text_color(muted)
                .hover(move |s| s.bg(hover_bg).text_color(text_color))
                .child(self.anchor_marker(stat_key.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this.close_if_same_overlay(
                        &stat_key,
                        |o| matches!(o, ActiveOverlay::StatMenu(_)),
                        None,
                        cx,
                    ) {
                        return;
                    }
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
            .id("db-table-footer")
            .h(px(footer_h))
            .w_full()
            .flex_shrink_0()
            .bg(header_bg)
            .border_t_1()
            .border_color(divider)
            .flex()
            .items_center()
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                let (horiz, stop) = resolve_horizontal_wheel(ev.delta, ev.modifiers.shift);
                if horiz.abs() > 0.01
                    && max_hx > 0.0
                    && this.table().hscroll.scroll_by(-horiz, max_hx)
                {
                    cx.notify();
                }
                if stop {
                    cx.stop_propagation();
                }
            }))
            .when(freeze_first, |row| {
                row.child(
                    div()
                        .w(px(frozen_w))
                        .h_full()
                        .flex_shrink_0()
                        .bg(header_bg)
                        .child(render_stat_cell(&cols[0], 0, frozen_w, true, cx)),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(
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
                                render_stat_cell(col, i + scroll_start, w, false, cx)
                            })),
                    )
                    .children(paper_fade_strip(header_bg, 0.0)),
            );

        let dragging_any = table.col_resize.is_some() || table.col_drag.is_some();
        let viewport_cell = table.viewport_size.clone();
        let table_bounds_cell = table.table_bounds.clone();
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
            if let Some(drag) = table.col_drag.as_ref().filter(|d| d.active) {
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
                            card_w,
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
            .with_priority(gpui_kit::base::POPUP_PRIORITY - 2)
        });
        let col_drop_target: Option<Bounds<Pixels>> = table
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
        let (sampled_col_indicator, col_indicator_anim) = table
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
            .with_priority(gpui_kit::base::POPUP_PRIORITY - 1)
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
                            .track_scroll(&table.table_scroll)
                            .size_full()
                            .overflow_y_scroll()
                            .restrict_scroll_to_axis()
                            .child(body_list),
                    )
                    .children(paper_fade_strip(bg, frozen_w))
                    .child(scrollbar_vertical(&table.table_scroll))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(px(frozen_w))
                            .right(px(hscroll_right_inset))
                            .child(
                                scrollbar_horizontal_handle(Rc::new(table.hscroll.clone()))
                                    .id("db-table-hscroll")
                                    .viewport_from_layout()
                                    .always_visible(true),
                            ),
                    ),
            )
            .child(footer_row)
            .children(col_drag_preview)
            .children(col_drop_indicator_overlay)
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
                                        this.update_column_drag(ev.position, cx);
                                    });
                                }
                            });
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = up_entity.update(cx, |this, cx| {
                                        this.finish_column_resize(cx);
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
}
