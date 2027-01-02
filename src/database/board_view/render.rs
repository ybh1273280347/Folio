//! GPUI rendering for the Kanban Board view:
//! - Minimalist, noise-free swimlanes & cards (zero nested card-in-card chrome)
//! - Explicit horizontal scrolling with scrollbar + wheel/trackpad support
//! - Tactile drag-and-drop powered by `folio_ui::reorder_motion` (PointerFollower,
//!   lift pop curve, edge auto-scroll, and spring drop-settle).

use std::{rc::Rc, time::Instant};

use gpui::{
    BoxShadow, DispatchPhase, KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent, ScrollEvent,
    Window, canvas, point,
};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::input::Input,
    prelude::FluentBuilder,
    *,
};

use folio_properties::{CellValue, PropertyType};

use super::{
    BatchDropZone, BoardCardDropSettle, COLLAPSED_LANE_WIDTH, LANE_WIDTH, LANE_WIDTH_COMPACT,
    TRAILING_WIDTH,
};
use crate::{
    database::{
        cell_editor::{column_label, pill_colors},
        model::{BuiltInColumn, ColumnKey, DocumentRow, row_kind_display},
        pane::{ActiveOverlay, DatabaseEvent, DatabasePane, DbType},
        query::{BoardLane, GroupKey, unset_lane_conflicts_with_filter},
        table_view::resolve_horizontal_wheel,
    },
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{FolioTooltipExt, RADIUS, SPACING, TAG_COLORS, scrollbar_horizontal_handle},
};

struct LanePalette {
    lane_bg: Rgba,
    drop_bg: Rgba,
    drop_border: Rgba,
    dot: Rgba,
    header_fg: Rgba,
    muted_fg: Rgba,
}

/// Weakest effective separation: airy borderless tint per swimlane on pure surface,
/// with colored dot + crisp text header (no pill-inside-lane nesting).
fn lane_palette(color: Option<u8>, dark: bool) -> LanePalette {
    let palette = active_palette();
    // (light lane bg, light drop bg, light dot, light header fg)
    const LIGHT_LANES: [(u32, u32, u32, u32); 6] = [
        (0xf7f7f5, 0xededeb, 0x868580, 0x3f3e3b), // gray
        (0xf3f8fe, 0xe4effd, 0x3b82f6, 0x1e4e9e), // blue
        (0xf3faf6, 0xe1f4e9, 0x2ea063, 0x1b623c), // green
        (0xfef9f2, 0xfcedd9, 0xd97706, 0x8c470b), // orange
        (0xfef5f7, 0xfce4e9, 0xe11d48, 0x991b3b), // red
        (0xf9f6fe, 0xefe7fd, 0x7c3aed, 0x5622a8), // purple
    ];

    match color {
        Some(slot) => {
            let ix = (slot as usize) % LIGHT_LANES.len();
            if dark {
                let (_, bg_hex, fg_hex) = TAG_COLORS[ix % TAG_COLORS.len()];
                let accent = gpui_kit::rgb(bg_hex);
                LanePalette {
                    lane_bg: gpui_kit::rgb(fg_hex).opacity(0.13),
                    drop_bg: accent.opacity(0.18),
                    drop_border: accent.opacity(0.72),
                    dot: accent,
                    header_fg: gpui_kit::rgb(palette.text),
                    muted_fg: accent.opacity(0.72),
                }
            } else {
                let (bg, drop, dot, fg) = LIGHT_LANES[ix];
                let dot_c = gpui_kit::rgb(dot);
                let fg_c = gpui_kit::rgb(fg);
                LanePalette {
                    lane_bg: gpui_kit::rgb(bg),
                    drop_bg: gpui_kit::rgb(drop),
                    drop_border: dot_c.opacity(0.65),
                    dot: dot_c,
                    header_fg: fg_c,
                    muted_fg: fg_c.opacity(0.58),
                }
            }
        }
        None => {
            let muted = gpui_kit::rgb(palette.muted);
            let text = gpui_kit::rgb(palette.text);
            let accent = gpui_kit::rgb(palette.accent);
            LanePalette {
                lane_bg: if dark {
                    text.opacity(0.035)
                } else {
                    gpui_kit::rgb(0xf7f7f5)
                },
                drop_bg: palette.accent_alpha(0.10),
                drop_border: accent.opacity(0.65),
                dot: muted.opacity(0.75),
                header_fg: muted,
                muted_fg: muted.opacity(0.72),
            }
        }
    }
}

fn lifted_card_shadow(lift: f32, dark: bool) -> Vec<BoxShadow> {
    let k = lift.clamp(0.0, 1.0);
    let mul = if dark { 2.2 } else { 1.0 };
    vec![
        BoxShadow::new(px(0.), px(2. + 10. * k), hsla(0., 0., 0., (0.04 + 0.11 * k) * mul))
            .blur_radius(px(4. + 18. * k)),
        BoxShadow::new(px(0.), px(1. + 2. * k), hsla(0., 0., 0., (0.03 + 0.06 * k) * mul))
            .blur_radius(px(2. + 4. * k)),
    ]
}

impl DatabasePane {
    pub(crate) fn render_unknown_view(
        &self,
        kind: String,
        db_type: DbType,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        div()
            .size_full()
            .bg(gpui_kit::rgb(palette.surface))
            .flex()
            .items_center()
            .justify_center()
            .p(SPACING.group)
            .child(
                div()
                    .max_w(px(420.))
                    .p(SPACING.inset_surface)
                    .rounded(RADIUS.card)
                    .bg(palette.paper_surface())
                    .border_1()
                    .border_color(palette.card_border())
                    .shadow(palette.card_shadow())
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                crate::ui::icon(IconName::LayoutGrid)
                                    .size(px(16.))
                                    .text_color(muted),
                            )
                            .child(
                                div()
                                    .text_size(px(db_type.body))
                                    .font_semibold()
                                    .text_color(text_color)
                                    .child(format!(
                                        "{} ({kind})",
                                        i18n_db::VIEW_UNKNOWN_TITLE.get()
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(db_type.meta))
                            .text_color(muted)
                            .child(i18n_db::VIEW_UNKNOWN_HINT.get()),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn render_board_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let dark = palette.is_dark();
        let db_type = DbType::from_cx(cx);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let surface_bg = gpui_kit::rgb(palette.surface);
        let reduce_motion = cx.reduce_motion();
        let now = Instant::now();

        let view = self.current_view().clone();
        let Some(board_cfg) = view.board_config().cloned() else {
            return div().size_full().bg(surface_bg).into_any_element();
        };

        let (viewport_cell, bounds_cell, last_vp_w) = {
            let b = self.board_opt().expect("Board view state");
            (
                b.viewport_size.clone(),
                b.board_bounds.clone(),
                b.last_measured_viewport_w,
            )
        };
        let weak_pane = cx.weak_entity();
        let measure_vp = canvas(
            move |bounds, window, cx| {
                bounds_cell.set(bounds);
                viewport_cell.set(bounds.size);
                let w = f32::from(bounds.size.width);
                if w > 1.0 && (w - last_vp_w).abs() > 1.0 {
                    let weak = weak_pane.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if let Some(board) = this.board_opt_mut() {
                                board.last_measured_viewport_w = w;
                            }
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        // Cold-start setup screen when no Select grouping field is bound yet.
        let valid_group = board_cfg.group_by.as_ref().is_some_and(|col| {
            matches!(col, ColumnKey::Property(_))
                && self.document.column_type(col) == PropertyType::Select
        });
        if !valid_group {
            return self.render_board_setup_empty(measure_vp, db_type, cx);
        }

        let viewport_w = self.measured_viewport_width();
        let lane_w = if viewport_w < 620.0 {
            LANE_WIDTH_COMPACT
        } else {
            LANE_WIDTH
        };
        let lane_gap = 12.0_f32;
        let h_pad = if viewport_w < 460.0 { 12.0_f32 } else { 16.0_f32 };

        // Step active drag follower, lift pop curve, edge auto-scroll, and spring drop-settle.
        let (
            projection,
            hscroll,
            inline_new_lane,
            focused_card,
            drag_tracking,
            active_drag_snapshot,
            settle_state,
            hover_lane,
            board_bounds,
        ) = {
            let board = self.board_opt_mut().expect("Board view state");
            let drag_tracking = board.card_drag.is_some();

            let active_drag_snapshot =
                if let Some(drag) = board.card_drag.as_mut().filter(|d| d.active) {
                    let (pt, moving) = drag.follower.step(now, reduce_motion);
                    if moving {
                        window.request_animation_frame();
                    }
                    let lift = if reduce_motion {
                        1.0
                    } else if let Some(started) = drag.started_at {
                        let (v, anim) = folio_ui::lift_pop_curve(started.elapsed().as_secs_f32());
                        if anim {
                            window.request_animation_frame();
                        }
                        v
                    } else {
                        1.0
                    };
                    Some((
                        drag.path.clone(),
                        drag.title.clone(),
                        drag.paths.len(),
                        pt - drag.grab_offset,
                        drag.card_width,
                        lift,
                        drag.outside,
                        drag.hover_batch,
                    ))
                } else {
                    None
                };

            let settle_state: Option<(BoardCardDropSettle, f32, f32)> =
                if let Some(settle) = board.card_drop_settle.clone() {
                    if reduce_motion {
                        board.card_drop_settle = None;
                        None
                    } else {
                        let (spring_p, active) = folio_ui::spring_settle_progress(
                            settle.started_at.elapsed().as_secs_f32(),
                        );
                        if !active {
                            board.card_drop_settle = None;
                            None
                        } else {
                            window.request_animation_frame();
                            Some((settle, spring_p, (1.0 - spring_p).clamp(0.0, 1.0)))
                        }
                    }
                } else {
                    None
                };

            let hover_lane = board
                .card_drag
                .as_ref()
                .filter(|d| d.active && !d.outside)
                .and_then(|d| d.hover_lane.clone());

            (
                board.projection.clone(),
                board.hscroll.clone(),
                board.inline_new_lane.clone(),
                board.focused_card.clone(),
                drag_tracking,
                active_drag_snapshot,
                settle_state,
                hover_lane,
                board.board_bounds.get(),
            )
        };

        let unset_filter_conflict = unset_lane_conflicts_with_filter(&view);
        let card_fields = board_cfg.card_fields.clone();
        let view_id = view.id.clone();

        // Exact horizontal track width for reliable scrollbar & scrolling.
        let lanes_w: f32 = projection
            .lanes
            .iter()
            .map(|lane| {
                if lane.collapsed {
                    COLLAPSED_LANE_WIDTH
                } else {
                    lane_w
                }
            })
            .sum();
        let item_count = projection.lanes.len() + 1;
        let total_w = (h_pad * 2.0
            + lanes_w
            + TRAILING_WIDTH
            + lane_gap * item_count.saturating_sub(1) as f32)
            .max(viewport_w);
        let max_hx = (total_w - viewport_w).max(0.0);

        // Edge auto-scroll while actively dragging a card near left/right viewport edges.
        if let Some((_, _, _, origin, card_w, _, outside, hover_batch)) = &active_drag_snapshot
            && !outside
            && hover_batch.is_none()
            && max_hx > 0.5
            && f32::from(board_bounds.size.width) > 1.0
        {
            let center_x = f32::from(origin.x) + card_w * 0.5;
            let left_edge = f32::from(board_bounds.left()) + 52.0;
            let right_edge = f32::from(board_bounds.right()) - 52.0;
            let edge_delta = if center_x < left_edge {
                -((left_edge - center_x) / 52.0).clamp(0.15, 1.0) * 14.0
            } else if center_x > right_edge {
                ((center_x - right_edge) / 52.0).clamp(0.15, 1.0) * 14.0
            } else {
                0.0
            };
            if edge_delta.abs() > 0.1 && hscroll.scroll_by(edge_delta, max_hx) {
                window.request_animation_frame();
            }
        }

        let hx = hscroll.sync_layout(max_hx, viewport_w);

        let schema_option_set: std::collections::HashSet<String> = match board_cfg.group_by.as_ref()
        {
            Some(ColumnKey::Property(k)) => self
                .document
                .property_schema(k)
                .map(|s| s.options.iter().map(|o| o.value.clone()).collect())
                .unwrap_or_default(),
            _ => std::collections::HashSet::new(),
        };

        let settling_path = settle_state.as_ref().map(|(s, _, _)| s.path.as_str());

        let mut lanes_row = div()
            .id("db-board-lanes-row")
            .relative()
            .left(px(-hx))
            .w(px(total_w))
            .h_full()
            .flex()
            .items_start()
            .gap(px(lane_gap))
            .px(px(h_pad))
            .pt(SPACING.inset)
            .pb(px(22.));

        for (lane_idx, lane) in projection.lanes.iter().enumerate() {
            let lane_key = lane.key().to_owned();
            let lane_scroll = self
                .board_opt_mut()
                .expect("Board view state")
                .lane_scroll(&lane_key);
            let is_schema_option =
                matches!(&lane.group_key, GroupKey::Value(v) if schema_option_set.contains(v));
            let is_drop_hovered = hover_lane.as_ref() == Some(&lane.group_key);

            if lane.collapsed {
                lanes_row = lanes_row.child(self.render_collapsed_lane(
                    lane_idx,
                    lane,
                    &view_id,
                    is_drop_hovered,
                    dark,
                    db_type,
                    cx,
                ));
            } else {
                lanes_row = lanes_row.child(self.render_expanded_lane(
                    lane_idx,
                    lane,
                    lane_w,
                    lane_scroll,
                    is_schema_option,
                    is_drop_hovered,
                    &view_id,
                    &card_fields,
                    inline_new_lane.as_ref() == Some(&lane.group_key),
                    lane.is_unset() && unset_filter_conflict,
                    focused_card.as_ref(),
                    settling_path,
                    dark,
                    db_type,
                    cx,
                ));
            }
        }

        // Trailing "+ Add group" ghost trigger & hidden-lanes restore link.
        let add_lane_open = self.overlay == ActiveOverlay::BoardAddLane;
        let hidden_count = projection.hidden_lanes.len();
        let mut trailing = div()
            .flex_shrink_0()
            .w(px(TRAILING_WIDTH))
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .child(
                div()
                    .id("db-board-add-lane-btn")
                    .relative()
                    .h(px(32.))
                    .px(SPACING.inset)
                    .rounded(RADIUS.control)
                    .when(add_lane_open, |d| d.bg(palette.accent_alpha(0.10)))
                    .when(!add_lane_open, |d| d.hover(move |s| s.bg(hover_bg)))
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .cursor_pointer()
                    .text_size(px(db_type.header))
                    .text_color(if add_lane_open { accent } else { muted })
                    .hover(move |s| s.text_color(text_color))
                    .child(self.anchor_marker("db-board-add-lane-btn"))
                    .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                    .child(i18n_db::BOARD_ADD_LANE_BTN.get())
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        if this.close_if_same_overlay(
                            "db-board-add-lane-btn",
                            |o| *o == ActiveOverlay::BoardAddLane,
                            Some(window),
                            cx,
                        ) {
                            return;
                        }
                        this.board_add_option_input.update(cx, |input, cx| {
                            input.set_value(String::new(), window, cx);
                            input.focus(window, cx);
                        });
                        this.open_anchored_overlay(
                            "db-board-add-lane-btn",
                            false,
                            false,
                            ActiveOverlay::BoardAddLane,
                            cx,
                        );
                    })),
            );

        if hidden_count > 0 {
            let hidden_list = projection.hidden_lanes.clone();
            trailing = trailing.child(
                div()
                    .id("db-board-hidden-lanes-btn")
                    .relative()
                    .h(px(28.))
                    .px(SPACING.inset)
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .cursor_pointer()
                    .text_size(px(db_type.meta))
                    .text_color(muted)
                    .hover(move |s| s.bg(hover_bg).text_color(text_color))
                    .child(self.anchor_marker("db-board-hidden-lanes-btn"))
                    .child(crate::ui::icon(IconName::EyeOff).size(px(12.5)))
                    .child(i18n_db::board_hidden_lanes_badge(hidden_count))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let items: Vec<crate::database::pane::DropdownItem> = hidden_list
                            .iter()
                            .map(|lane| crate::database::pane::DropdownItem {
                                label: if lane.is_unset() {
                                    i18n_db::GROUP_UNSET.get().to_owned()
                                } else {
                                    lane.label.clone()
                                },
                                icon: Some(IconName::Eye),
                                pill_color: lane.color,
                                pill_prefix: None,
                                checked: false,
                            })
                            .collect();
                        let keys: Vec<String> =
                            hidden_list.iter().map(|l| l.key().to_owned()).collect();
                        this.open_dropdown_from_anchor(
                            "db-board-hidden-lanes-btn",
                            184.0,
                            false,
                            items,
                            move |this, ix, _, cx| {
                                if let Some(key) = keys.get(ix) {
                                    this.restore_board_lane(key, cx);
                                }
                            },
                            cx,
                        );
                    })),
            );
        }

        lanes_row = lanes_row.child(trailing);

        // Floating tactile drag / spring drop-settle overlay (matching `folio_ui::reorder_motion`).
        let floating_drag_card = if let Some((
            path,
            title,
            count,
            origin,
            card_w,
            lift,
            outside,
            hover_batch,
        )) = active_drag_snapshot
        {
            let lift_y = 6.0 * lift;
            let float_pos = point(origin.x, origin.y - px(lift_y));
            let batch_hint = hover_batch.map(|b| match b {
                BatchDropZone::Trash => (i18n_db::DRAG_TRASH.get(), true),
                BatchDropZone::Untrack => (i18n_db::DRAG_UNTRACK.get(), false),
                BatchDropZone::Move => (i18n_db::DRAG_MOVE_FOLDER.get(), false),
            });
            Some(
                deferred(
                    anchored()
                        .position(float_pos)
                        .anchor(gpui::Anchor::TopLeft)
                        .child(
                            div()
                                .w(px(card_w))
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .when(outside, |d| d.opacity(0.65))
                                .child(
                                    div()
                                        .w_full()
                                        .px(px(12.))
                                        .py(px(10.))
                                        .rounded(RADIUS.control)
                                        .bg(palette.paper_surface())
                                        .border_1()
                                        .border_color(if outside {
                                            palette.subtle_border()
                                        } else {
                                            accent.opacity(0.45)
                                        })
                                        .shadow(lifted_card_shadow(lift, dark))
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .child(crate::ui::file_icon(&path, false, false)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(db_type.body))
                                                .font_medium()
                                                .text_color(text_color)
                                                .line_clamp(2)
                                                .child(title),
                                        )
                                        .when(count > 1, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .h(px(18.))
                                                    .min_w(px(18.))
                                                    .px(px(5.))
                                                    .rounded_full()
                                                    .bg(accent)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_size(px(10.5))
                                                    .font_semibold()
                                                    .text_color(gpui_kit::rgb(palette.on_accent))
                                                    .child(format!("{count}")),
                                            )
                                        }),
                                )
                                .when_some(batch_hint, |col, (hint, is_danger)| {
                                    let fg = if is_danger {
                                        gpui_kit::rgb(palette.danger)
                                    } else {
                                        accent
                                    };
                                    col.child(
                                        div()
                                            .px(SPACING.inset_compact)
                                            .py(px(3.))
                                            .rounded(RADIUS.chip)
                                            .bg(palette.paper_surface())
                                            .border_1()
                                            .border_color(fg.opacity(0.35))
                                            .text_size(px(db_type.meta))
                                            .font_medium()
                                            .text_color(fg)
                                            .child(hint),
                                    )
                                }),
                        ),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY - 2)
                .into_any_element(),
            )
        } else if let Some((settle, spring_p, remaining)) = settle_state {
            let anchors = self.anchors.borrow();
            let card_key = format!(
                "card:{view_id}:{}:{}",
                settle.target_lane.as_protocol_str(),
                settle.path
            );
            let lane_key = format!("lane:{view_id}:{}", settle.target_lane.as_protocol_str());
            let target_origin = anchors
                .get(card_key.as_str())
                .map(|b| b.origin)
                .or_else(|| {
                    anchors
                        .get(lane_key.as_str())
                        .map(|b| point(b.origin.x + px(10.), b.origin.y + px(42.)))
                })
                .unwrap_or(settle.release_origin);

            let cur_x = f32::from(settle.release_origin.x)
                + (f32::from(target_origin.x) - f32::from(settle.release_origin.x)) * spring_p;
            let cur_y = f32::from(settle.release_origin.y)
                + (f32::from(target_origin.y) - f32::from(settle.release_origin.y)) * spring_p;

            Some(
                deferred(
                    anchored()
                        .position(point(px(cur_x), px(cur_y)))
                        .anchor(gpui::Anchor::TopLeft)
                        .child(
                            div()
                                .w(px(settle.card_width))
                                .px(px(12.))
                                .py(px(10.))
                                .rounded(RADIUS.control)
                                .bg(palette.paper_surface())
                                .border_1()
                                .border_color(accent.opacity(0.35 * remaining))
                                .shadow(lifted_card_shadow(remaining, dark))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .child(crate::ui::file_icon(&settle.path, false, false)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(db_type.body))
                                        .font_medium()
                                        .text_color(text_color)
                                        .line_clamp(2)
                                        .child(settle.title),
                                )
                                .when(settle.count > 1, |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .h(px(18.))
                                            .min_w(px(18.))
                                            .px(px(5.))
                                            .rounded_full()
                                            .bg(accent)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(10.5))
                                            .font_semibold()
                                            .text_color(gpui_kit::rgb(palette.on_accent))
                                            .child(format!("{}", settle.count)),
                                    )
                                }),
                        ),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY - 2)
                .into_any_element(),
            )
        } else {
            None
        };

        let is_actively_dragging = self
            .board_opt()
            .is_some_and(|b| b.card_drag.as_ref().is_some_and(|d| d.active));

        let hscroll_wheel = hscroll.clone();
        div()
            .id("db-board-root")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(surface_bg)
            .overflow_hidden()
            .when(is_actively_dragging, |d| {
                d.cursor(folio_ui::REORDER_DRAG_CURSOR)
            })
            .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                if max_hx <= 0.01 {
                    return;
                }
                let (mut horiz, stop) = resolve_horizontal_wheel(ev.delta, ev.modifiers.shift);
                if horiz.abs() <= 0.01 {
                    horiz = match ev.delta {
                        gpui::ScrollDelta::Pixels(d) => f32::from(d.y),
                        gpui::ScrollDelta::Lines(l) => l.y * 42.0,
                    };
                }
                if horiz.abs() > 0.01 && hscroll_wheel.scroll_by(-horiz, max_hx) {
                    cx.stop_propagation();
                    cx.notify();
                } else if stop {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if let Some(board) = this.board_opt_mut()
                        && board.focused_card.take().is_some()
                    {
                        cx.notify();
                    }
                    if this.new_note_active {
                        this.cancel_inline_board_new_card(Some(window), cx);
                    }
                }),
            )
            .child(measure_vp)
            .child(lanes_row)
            .when(max_hx > 0.5, |root| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(
                            scrollbar_horizontal_handle(Rc::new(hscroll.clone()))
                                .id("db-board-hscroll")
                                .viewport_from_layout()
                                .always_visible(true),
                        ),
                )
            })
            .when_some(floating_drag_card, |root, card| root.child(card))
            .when(drag_tracking, |root| {
                let move_entity = cx.weak_entity();
                let up_entity = cx.weak_entity();
                let key_entity = cx.weak_entity();
                root.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            if is_actively_dragging {
                                window.set_window_cursor_style(folio_ui::REORDER_DRAG_CURSOR);
                            }
                            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture {
                                    let _ = move_entity.update(cx, |this, cx| {
                                        this.update_board_card_drag(ev.position, cx);
                                    });
                                }
                            });
                            window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture && ev.button == MouseButton::Left
                                {
                                    let _ = up_entity.update(cx, |this, cx| {
                                        this.finish_board_card_drag(window, cx);
                                    });
                                }
                            });
                            window.on_key_event(move |ev: &KeyDownEvent, phase, _, cx| {
                                if phase == DispatchPhase::Capture
                                    && ev.keystroke.key == "escape"
                                {
                                    let _ = key_entity.update(cx, |this, cx| {
                                        if this.cancel_board_card_drag(cx) {
                                            cx.stop_propagation();
                                        }
                                    });
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .into_any_element()
    }

    fn render_board_setup_empty(
        &self,
        measure_vp: impl IntoElement,
        db_type: DbType,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let hover_bg = gpui_kit::rgb(palette.hover);

        let select_props: Vec<ColumnKey> = self
            .document
            .properties
            .iter()
            .filter(|s| s.ty == PropertyType::Select)
            .map(|s| ColumnKey::Property(s.key.clone()))
            .collect();

        let mut card = div()
            .max_w(px(440.))
            .w_full()
            .p(SPACING.inset_surface)
            .rounded(RADIUS.card)
            .bg(palette.paper_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.card_shadow())
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .size(px(28.))
                            .rounded(RADIUS.chip)
                            .bg(palette.accent_alpha(0.12))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                crate::ui::icon(IconName::Columns2)
                                    .size(px(14.))
                                    .text_color(accent),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(db_type.body + 1.0))
                            .font_semibold()
                            .text_color(text_color)
                            .child(i18n_db::BOARD_SETUP_TITLE.get()),
                    ),
            )
            .child(
                div()
                    .text_size(px(db_type.meta))
                    .text_color(muted)
                    .child(i18n_db::BOARD_SETUP_DESC.get()),
            )
            .child(
                div()
                    .id("db-board-setup-default")
                    .h(px(34.))
                    .px(SPACING.inset)
                    .rounded(RADIUS.control)
                    .bg(accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .text_size(px(db_type.header))
                    .font_medium()
                    .text_color(gpui_kit::rgb(palette.on_accent))
                    .hover(|s| s.opacity(0.92))
                    .active(|s| s.opacity(0.84))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.setup_default_board_status(cx);
                    }))
                    .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                    .child(i18n_db::BOARD_SETUP_CREATE_DEFAULT.get()),
            );

        if !select_props.is_empty() {
            let mut chips = div().flex().flex_wrap().gap(SPACING.inline_tight);
            for (ix, col) in select_props.into_iter().enumerate() {
                let schema = match &col {
                    ColumnKey::Property(k) => self.document.property_schema(k),
                    _ => None,
                };
                let label = column_label(&col, schema);
                chips = chips.child(
                    div()
                        .id(SharedString::from(format!("db-board-setup-pick-{ix}")))
                        .h(px(28.))
                        .px(SPACING.inset)
                        .rounded(RADIUS.chip)
                        .border_1()
                        .border_color(palette.paper_border())
                        .bg(palette.paper_header())
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .cursor_pointer()
                        .text_size(px(db_type.header))
                        .text_color(text_color)
                        .hover(move |s| s.bg(hover_bg).border_color(accent))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_board_group_by(col.clone(), cx);
                        }))
                        .child(
                            crate::ui::icon(IconName::CircleDot)
                                .size(px(12.))
                                .text_color(accent),
                        )
                        .child(label),
                );
            }
            card = card
                .child(
                    div()
                        .text_size(px(db_type.meta))
                        .text_color(muted)
                        .child(i18n_db::BOARD_SETUP_PICK_EXISTING.get()),
                )
                .child(chips);
        }

        div()
            .id("db-board-setup-root")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(gpui_kit::rgb(palette.surface))
            .flex()
            .items_center()
            .justify_center()
            .p(SPACING.group)
            .child(measure_vp)
            .child(card)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_collapsed_lane(
        &self,
        lane_idx: usize,
        lane: &BoardLane,
        view_id: &str,
        is_drop_hovered: bool,
        dark: bool,
        db_type: DbType,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lp = lane_palette(lane.color, dark);
        let lane_key = lane.key().to_owned();
        let lane_anchor = format!("lane:{view_id}:{lane_key}");
        let label = if lane.is_unset() {
            i18n_db::GROUP_UNSET.get().to_owned()
        } else {
            lane.label.clone()
        };
        let count = lane.row_indices.len();

        let mut vertical_chars = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(1.))
            .text_size(px(db_type.meta))
            .font_medium()
            .text_color(lp.header_fg);
        for ch in label.chars().take(12) {
            vertical_chars = vertical_chars.child(ch.to_string());
        }

        let drop_border = lp.drop_border;
        div()
            .id(SharedString::from(format!("db-board-lane-col-{lane_idx}")))
            .relative()
            .flex_shrink_0()
            .w(px(COLLAPSED_LANE_WIDTH))
            .min_h(px(164.))
            .max_h_full()
            .py(SPACING.inset_compact)
            .rounded(px(10.))
            .bg(if is_drop_hovered {
                lp.drop_bg
            } else {
                lp.lane_bg
            })
            .border_1()
            .border_color(if is_drop_hovered {
                drop_border
            } else {
                gpui::transparent_black().into()
            })
            .flex()
            .flex_col()
            .items_center()
            .gap(SPACING.inline)
            .cursor_pointer()
            .hover(move |s| s.border_color(drop_border.opacity(0.4)))
            .child(self.anchor_marker(lane_anchor))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_board_lane_collapsed(&lane_key, cx);
            }))
            .folio_tooltip("db-board", i18n_db::BOARD_LANE_EXPAND.get())
            .child(
                crate::ui::icon(IconName::ChevronRight)
                    .size(px(12.))
                    .text_color(lp.muted_fg),
            )
            .child(div().size(px(6.5)).rounded_full().bg(lp.dot))
            .child(vertical_chars)
            .child(
                div()
                    .text_size(px(db_type.meta))
                    .text_color(lp.muted_fg)
                    .child(format!("{count}")),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_expanded_lane(
        &self,
        lane_idx: usize,
        lane: &BoardLane,
        lane_w: f32,
        lane_scroll: gpui::ScrollHandle,
        is_schema_option: bool,
        is_drop_hovered: bool,
        view_id: &str,
        card_fields: &[ColumnKey],
        is_inline_new: bool,
        new_disabled_by_filter: bool,
        focused_card: Option<&(String, GroupKey)>,
        settling_path: Option<&str>,
        dark: bool,
        db_type: DbType,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = active_palette();
        let accent = gpui_kit::rgb(palette.accent);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.text).opacity(if dark { 0.08 } else { 0.05 });
        let lp = lane_palette(lane.color, dark);

        let lane_key = lane.key().to_owned();
        let lane_anchor = format!("lane:{view_id}:{lane_key}");
        let lane_grp = SharedString::from(format!("db-board-lane-grp-{lane_idx}"));
        let label = if lane.is_unset() {
            i18n_db::GROUP_UNSET.get().to_owned()
        } else {
            lane.label.clone()
        };
        let count = lane.row_indices.len();

        let menu_trigger = format!("db-lane-menu-btn-{lane_idx}");
        let menu_trigger_click = menu_trigger.clone();
        let menu_open_here = self.overlay_trigger_key.as_deref() == Some(menu_trigger.as_str())
            && matches!(self.overlay, ActiveOverlay::BoardLaneMenu { .. });
        let menu_lane_key = lane_key.clone();
        let menu_option_val = if is_schema_option {
            match &lane.group_key {
                GroupKey::Value(v) => Some(v.clone()),
                _ => None,
            }
        } else {
            None
        };
        let collapse_key = lane_key.clone();
        let add_lane_key = lane.group_key.clone();
        let bottom_add_lane_key = lane.group_key.clone();

        // Clean borderless header: colored dot + title + count (no pill wrapper inside lane).
        let lane_header = div()
            .w_full()
            .flex_shrink_0()
            .px(px(12.))
            .pt(px(10.))
            .pb(px(8.))
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline_tight)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .size(px(6.5))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(lp.dot),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_size(px(db_type.header))
                            .font_medium()
                            .text_color(lp.header_fg)
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .pl(px(2.))
                            .text_size(px(db_type.meta))
                            .text_color(lp.muted_fg)
                            .child(format!("{count}")),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .when(!menu_open_here, |d| {
                        d.opacity(0.)
                            .group_hover(lane_grp.clone(), |s| s.opacity(1.))
                    })
                    .when(!new_disabled_by_filter, |actions| {
                        actions.child(
                            div()
                                .id(SharedString::from(format!("db-lane-add-top-{lane_idx}")))
                                .size(px(22.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(lp.muted_fg)
                                .hover(move |s| s.bg(hover_bg).text_color(lp.header_fg))
                                .folio_tooltip(
                                    "db-board",
                                    i18n_db::BOARD_LANE_ADD_CARD_TOOLTIP.get(),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.start_inline_board_new_card(
                                        add_lane_key.clone(),
                                        window,
                                        cx,
                                    );
                                }))
                                .child(crate::ui::icon(IconName::Plus).size(px(12.5))),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("db-lane-collapse-{lane_idx}")))
                            .size(px(22.))
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(lp.muted_fg)
                            .hover(move |s| s.bg(hover_bg).text_color(lp.header_fg))
                            .folio_tooltip("db-board", i18n_db::BOARD_LANE_COLLAPSE.get())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_board_lane_collapsed(&collapse_key, cx);
                            }))
                            .child(crate::ui::icon(IconName::ChevronLeft).size(px(12.5))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(menu_trigger.clone()))
                            .relative()
                            .size(px(22.))
                            .rounded(RADIUS.chip)
                            .when(menu_open_here, |d| d.bg(hover_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(if menu_open_here {
                                lp.header_fg
                            } else {
                                lp.muted_fg
                            })
                            .hover(move |s| s.bg(hover_bg).text_color(lp.header_fg))
                            .child(self.anchor_marker(menu_trigger))
                            .folio_tooltip("db-board", i18n_db::BOARD_LANE_ACTIONS.get())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_board_lane_menu(
                                    &menu_trigger_click,
                                    menu_lane_key.clone(),
                                    menu_option_val.clone(),
                                    cx,
                                );
                            }))
                            .child(crate::ui::icon(IconName::Ellipsis).size(px(12.5))),
                    ),
            );

        let mut cards_list = div()
            .id(SharedString::from(format!("db-board-lane-cards-{lane_idx}")))
            .flex_1()
            .min_h(px(6.))
            .overflow_y_scroll()
            .track_scroll(&lane_scroll)
            .px(px(8.))
            .pb(px(4.))
            .flex()
            .flex_col()
            .gap(px(6.));

        for (card_pos, &row_idx) in lane.row_indices.iter().enumerate() {
            let Some(row) = self.rows.get(row_idx) else {
                continue;
            };
            let hidden_for_settle = settling_path == Some(row.path.as_str());
            cards_list = cards_list.child(self.render_board_card(
                lane_idx,
                card_pos,
                row,
                &lane.group_key,
                lane_w - 16.0,
                view_id,
                card_fields,
                focused_card.is_some_and(|(p, g)| p == &row.path && g == &lane.group_key),
                hidden_for_settle,
                dark,
                db_type,
                cx,
            ));
        }

        if is_inline_new {
            cards_list = cards_list.child(
                div()
                    .id(SharedString::from(format!("db-board-inline-new-{lane_idx}")))
                    .px(px(10.))
                    .py(px(9.))
                    .rounded(RADIUS.control)
                    .bg(palette.paper_surface())
                    .border_1()
                    .border_color(accent.opacity(0.75))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Input::new(&self.new_note_input)
                            .appearance(false)
                            .bordered(false)
                            .w_full()
                            .px(SPACING.none)
                            .py(SPACING.none)
                            .text_size(px(db_type.body))
                            .text_color(text_color),
                    ),
            );
        }

        // Borderless ghost "+ New" footer (no boxed button inside lane).
        let add_fg = lp.muted_fg;
        let add_hover_fg = lp.header_fg;
        let lane_footer = div()
            .w_full()
            .flex_shrink_0()
            .px(px(8.))
            .pb(px(8.))
            .pt(px(2.))
            .child(
                div()
                    .id(SharedString::from(format!("db-board-lane-new-btn-{lane_idx}")))
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .text_size(px(db_type.meta))
                    .when(new_disabled_by_filter, |d| {
                        d.opacity(0.45)
                            .text_color(muted)
                            .folio_tooltip(
                                "db-board",
                                i18n_db::BOARD_LANE_NEW_CONFLICT_TOOLTIP.get(),
                            )
                    })
                    .when(!new_disabled_by_filter, |d| {
                        d.cursor_pointer()
                            .text_color(add_fg)
                            .hover(move |s| s.bg(hover_bg).text_color(add_hover_fg))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.start_inline_board_new_card(
                                    bottom_add_lane_key.clone(),
                                    window,
                                    cx,
                                );
                            }))
                    })
                    .child(crate::ui::icon(IconName::Plus).size(px(12.5)))
                    .child(i18n_db::BOARD_LANE_NEW_CARD.get()),
            );

        div()
            .id(SharedString::from(format!("db-board-lane-{lane_idx}")))
            .group(lane_grp)
            .relative()
            .flex_shrink_0()
            .w(px(lane_w))
            .max_h_full()
            .rounded(px(10.))
            .bg(if is_drop_hovered {
                lp.drop_bg
            } else {
                lp.lane_bg
            })
            .border_1()
            .border_color(if is_drop_hovered {
                lp.drop_border
            } else {
                gpui::transparent_black().into()
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.anchor_marker(lane_anchor))
            .child(lane_header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(crate::ui::scroll_with_bar(cards_list, &lane_scroll, false)),
            )
            .child(lane_footer)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_board_card(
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
        let group_str = SharedString::from(lane_key.as_protocol_str().to_owned());
        let is_selected = self.selected_rows.contains(&path);
        let has_any_selection = !self.selected_rows.is_empty();
        let is_being_dragged = self.board_opt().is_some_and(|b| {
            b.card_drag
                .as_ref()
                .is_some_and(|d| d.active && d.paths.iter().any(|p| p == &path))
        });
        let card_grp = SharedString::from(format!("db-bcard-grp-{lane_idx}-{card_pos}"));
        let card_anchor = format!("card:{view_id}:{}:{path}", lane_key.as_protocol_str());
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
                lane_key.as_protocol_str(),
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
