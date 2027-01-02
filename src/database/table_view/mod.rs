//! Virtualized GPUI table grid layout, scrolling, drag/resize interactions, and floating find bar.

mod cell;
mod render;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashSet},
    rc::Rc,
};

use gpui::{Bounds, Pixels, ScrollHandle, Size};
use gpui_kit::{
    assets::IconName,
    base::ScrollbarHandle,
    component::input::Input,
    prelude::FluentBuilder,
    *,
};

use super::{
    model::{BuiltInColumn, ColumnConfig, ColumnKey, RowHeight},
    pane::{ColumnDragState, ColumnDropSettle, DatabasePane, DbType},
    query::TableProjection,
};
use crate::{
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{SPACING, popover_card, popover_enter},
};

pub(super) const ADD_PROP_W: f32 = 112.0;
pub(super) const MIN_COL_W: f32 = 84.0;
pub(super) const FREEZE_MIN_VIEWPORT_W: f32 = 420.0;
pub(super) const FROZEN_SEAM_RAMP_PX: f32 = 24.0;
pub(super) const GROUP_GAP_H: f32 = 16.0;
pub(super) const COL_DRAG_SLOP: f32 = 5.0;

#[derive(Clone, Copy, Default)]
struct TableHScrollState {
    hx: f32,
    max_hx: f32,
    track_viewport_w: f32,
}

/// Shared horizontal scroll state bridged directly into `folio_ui::Scrollbar`.
#[derive(Clone, Default)]
pub(crate) struct TableHScrollHandle {
    state: Rc<Cell<TableHScrollState>>,
}

impl TableHScrollHandle {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn hx(&self) -> f32 {
        self.state.get().hx
    }

    pub(crate) fn set_hx_clamped(&self, hx: f32, max_hx: f32) {
        let mut s = self.state.get();
        let max_hx = max_hx.max(0.0);
        s.max_hx = max_hx;
        s.hx = hx.clamp(0.0, max_hx);
        self.state.set(s);
    }

    pub(crate) fn sync_layout(&self, max_hx: f32, track_viewport_w: f32) -> f32 {
        let mut s = self.state.get();
        let max_hx = max_hx.max(0.0);
        s.max_hx = max_hx;
        s.track_viewport_w = track_viewport_w.max(0.0);
        s.hx = s.hx.clamp(0.0, max_hx);
        self.state.set(s);
        s.hx
    }

    pub(crate) fn scroll_by(&self, delta_x: f32, max_hx: f32) -> bool {
        let mut s = self.state.get();
        let max_hx = max_hx.max(0.0);
        let next = (s.hx + delta_x).clamp(0.0, max_hx);
        let changed = (next - s.hx).abs() > 0.01;
        s.max_hx = max_hx;
        s.hx = next;
        self.state.set(s);
        changed
    }
}

impl ScrollbarHandle for TableHScrollHandle {
    fn viewport_bounds(&self) -> gpui::Bounds<Pixels> {
        gpui::Bounds::default()
    }

    fn offset(&self) -> gpui::Point<Pixels> {
        gpui::point(px(-self.state.get().hx), px(0.))
    }

    fn set_offset(&self, offset: gpui::Point<Pixels>) {
        let mut s = self.state.get();
        s.hx = (-f32::from(offset.x)).clamp(0.0, s.max_hx.max(0.0));
        self.state.set(s);
    }

    fn content_size(&self) -> gpui::Size<Pixels> {
        let s = self.state.get();
        gpui::size(px(s.track_viewport_w + s.max_hx), px(0.))
    }
}

/// View-local runtime state owned exclusively by the Table view.
pub(crate) struct TableViewState {
    pub(crate) projection: TableProjection,
    pub(crate) group_folds: BTreeMap<String, crate::ui::FoldClip>,
    pub(crate) table_scroll: ScrollHandle,
    pub(crate) selected_cell_scroll: ScrollHandle,
    pub(crate) hscroll: TableHScrollHandle,
    // A file can appear in several groups, each with its own focus and editor position.
    pub(crate) selected_cell: Option<(String, ColumnKey, SharedString)>,
    pub(crate) editing_cell: Option<(String, ColumnKey)>,
    pub(crate) col_resize: Option<(ColumnKey, f32, f32)>,
    pub(crate) col_resize_hover: Option<ColumnKey>,
    pub(crate) col_drag: Option<ColumnDragState>,
    pub(crate) col_drop_settle: Option<ColumnDropSettle>,
    pub(crate) col_ripple: RefCell<folio_ui::RippleField<ColumnKey>>,
    pub(crate) col_drop_indicator: RefCell<folio_ui::DropIndicatorMotion>,
    pub(crate) table_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) suppress_next_th_click: bool,
    pub(crate) col_insert_hover: Option<usize>,
    pub(crate) viewport_size: Rc<Cell<Size<Pixels>>>,
}

impl TableViewState {
    pub(crate) fn new() -> Self {
        Self {
            projection: TableProjection::default(),
            group_folds: BTreeMap::new(),
            table_scroll: ScrollHandle::new(),
            selected_cell_scroll: ScrollHandle::new(),
            hscroll: TableHScrollHandle::new(),
            selected_cell: None,
            editing_cell: None,
            col_resize: None,
            col_resize_hover: None,
            col_drag: None,
            col_drop_settle: None,
            col_ripple: RefCell::new(folio_ui::RippleField::new(folio_ui::RipplePreset::Card)),
            col_drop_indicator: RefCell::new(folio_ui::DropIndicatorMotion::new()),
            table_bounds: Rc::new(Cell::new(Bounds::default())),
            suppress_next_th_click: false,
            col_insert_hover: None,
            viewport_size: Rc::new(Cell::new(Size::default())),
        }
    }

    pub(crate) fn has_escape_target(&self) -> bool {
        self.col_drag.is_some() || self.editing_cell.is_some()
    }

    pub(crate) fn clear_transient_interactions(&mut self) {
        self.editing_cell = None;
        self.col_resize = None;
        self.col_resize_hover = None;
        self.col_drag = None;
        self.col_drop_settle = None;
        self.col_insert_hover = None;
        self.suppress_next_th_click = false;
    }

    pub(crate) fn clear_selection_and_edits(&mut self) {
        self.clear_transient_interactions();
        self.selected_cell = None;
        self.selected_cell_scroll
            .set_offset(gpui::point(px(0.), px(0.)));
    }

    pub(crate) fn prune_stale_targets(&mut self, live_paths: &HashSet<&str>) {
        if let Some((path, _, _)) = &self.selected_cell
            && !live_paths.contains(path.as_str())
        {
            self.selected_cell = None;
            self.selected_cell_scroll
                .set_offset(gpui::point(px(0.), px(0.)));
        }
        if let Some((path, _)) = &self.editing_cell
            && !live_paths.contains(path.as_str())
        {
            self.editing_cell = None;
        }
    }
}

/// Smooth ease-out reveal ratio (`0.0..=1.0`) for the frozen-column seam as `hx` grows.
pub(super) fn frozen_seam_progress(hx: f32) -> f32 {
    let t = (hx / FROZEN_SEAM_RAMP_PX).clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t)
}

/// Extract horizontal scroll delta and whether vertical scrolling must be suppressed.
/// Holding Shift always suppresses vertical scrolling even at horizontal scroll limits.
pub(crate) fn resolve_horizontal_wheel(delta: gpui::ScrollDelta, shift: bool) -> (f32, bool) {
    let (dx, dy) = match delta {
        gpui::ScrollDelta::Pixels(d) => (f32::from(d.x), f32::from(d.y)),
        gpui::ScrollDelta::Lines(l) => (l.x * 36.0, l.y * 36.0),
    };
    if shift {
        let horiz = if dx.abs() > 0.01 { dx } else { dy };
        (horiz, true)
    } else if dx.abs() > 0.01 {
        (dx, dy.abs() <= 0.01)
    } else {
        (0.0, false)
    }
}

pub(super) enum TableEntry<'a> {
    GroupSpacer,
    GroupHeader {
        key: &'a str,
        is_unset: bool,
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
        let Some(table) = self.current_view().table_config() else {
            return Vec::new();
        };
        let mut primary = ColumnConfig::new(ColumnKey::BuiltIn(BuiltInColumn::Title), 240.0);
        let mut rest = Vec::new();
        for col in &table.columns {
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
        match &self.view_state {
            super::pane::ViewState::Table(table) => {
                let Some(cfg) = self.current_view().table_config() else {
                    return Vec::new();
                };
                let projection = &table.projection;
                let show_groups = cfg.group_by.is_some() || projection.groups.len() > 1;
                let mut out = Vec::new();
                for group in &projection.groups {
                    if show_groups
                        && cfg
                            .collapsed_groups
                            .iter()
                            .any(|collapsed| collapsed == group.key())
                    {
                        continue;
                    }
                    out.extend(group.row_indices.iter().map(|&idx| (idx, group.key())));
                }
                out
            }
            super::pane::ViewState::Board(board) => {
                let mut out = Vec::new();
                for lane in &board.projection.lanes {
                    if lane.collapsed {
                        continue;
                    }
                    out.extend(lane.row_indices.iter().map(|&idx| (idx, lane.key())));
                }
                out
            }
            super::pane::ViewState::Unknown { .. } => Vec::new(),
        }
    }

    pub(super) fn measured_viewport_width(&self) -> f32 {
        let w = f32::from(self.view_state.viewport_size().width);
        if w > 1.0 {
            return w;
        }
        let pw = self.pane_width.get();
        if pw > 1.0 {
            return pw;
        }
        640.0
    }

    pub(super) fn compute_table_layout(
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
        let mut next_hx = self.table().hscroll.hx();
        if x < next_hx {
            next_hx = x;
        } else if x + w > next_hx + avail_scroll_w {
            next_hx = x + w - avail_scroll_w;
        }
        self.table().hscroll.set_hx_clamped(next_hx, max_hx);
    }

    pub(crate) fn reveal_row(&mut self, flat_row_idx: usize, db_type: DbType) {
        let Some(cfg) = self.current_view().table_config() else {
            return;
        };
        let Some(table) = self.table_opt() else {
            return;
        };
        let projection = &table.projection;
        let row_h = db_type.row_h(RowHeight::Standard);
        let group_h = db_type.group_h;
        let show_groups = cfg.group_by.is_some() || projection.groups.len() > 1;

        let mut y = 0.0_f32;
        let mut seen = 0usize;
        let mut target_top = None;
        for (group_idx, group) in projection.groups.iter().enumerate() {
            if show_groups {
                if group_idx > 0 {
                    y += GROUP_GAP_H;
                }
                if cfg
                    .collapsed_groups
                    .iter()
                    .any(|collapsed| collapsed == group.key())
                {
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
        let table = self.table();
        let scroll_y = f32::from(-table.table_scroll.offset().y).max(0.0);
        let viewport_h = f32::from(table.table_scroll.bounds().size.height);
        if viewport_h <= 1.0 {
            return;
        }
        if top < scroll_y {
            table.table_scroll.set_offset(gpui::point(px(0.), px(-top)));
        } else if top + row_h > scroll_y + viewport_h {
            let next_y = (top + row_h - viewport_h).max(0.0);
            table
                .table_scroll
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
        let filtered_rows = self.matched_rows.filtered_rows();
        let total_rows = self.matched_rows.total_rows;
        let count_text = if !has_query {
            String::new()
        } else if filtered_rows == 0 {
            i18n_db::FIND_NO_RESULTS.get().to_owned()
        } else {
            format!("{filtered_rows}/{total_rows}")
        };
        let count_color = if has_query && filtered_rows == 0 {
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

    pub(crate) fn update_column_resize(&mut self, mouse_x: f32, cx: &mut Context<Self>) {
        let Some((col_key, start_x, start_w)) = self.table().col_resize.clone() else {
            return;
        };
        let min_w = if col_key.is_primary() { 140.0 } else { MIN_COL_W };
        let next_w = (start_w + (mouse_x - start_x)).clamp(min_w, 640.0);
        if let Some(table_cfg) = self.current_view_mut().table_config_mut()
            && let Some(col) = table_cfg.columns.iter_mut().find(|c| c.key == col_key)
        {
            col.width = next_w;
        }
        cx.notify();
    }

    pub(crate) fn finish_column_resize(&mut self, cx: &mut Context<Self>) {
        if self.table_mut().col_resize.take().is_some() {
            self.emit_document_change(cx);
            cx.notify();
        }
    }

    pub(crate) fn update_column_drag(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let mouse_x = f32::from(pos.x);
        let outside = {
            let table = self.table_mut();
            let Some(drag) = table.col_drag.as_mut() else {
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
                table.col_drop_settle = None;
                table.col_drop_indicator.borrow_mut().reset();
                table.col_insert_hover = None;
            }
            let outside = folio_ui::is_outside_cancel_bounds(
                pos,
                table.table_bounds.get(),
                px(folio_ui::CANCEL_OUTSIDE_MARGIN_PX),
            );
            if let Some(drag) = table.col_drag.as_mut() {
                drag.current_x = mouse_x;
                drag.follower.set_target(pos);
                drag.outside = outside;
            }
            outside
        };
        if !outside {
            let cols = self.visible_table_columns();
            let slot = {
                let anchors = self.anchors.borrow();
                cols.iter()
                    .skip(1)
                    .filter(|c| {
                        anchors
                            .get(format!("th:{}", c.key.as_str()).as_str())
                            .is_some_and(|b| f32::from(b.left() + b.size.width / 2.0) < mouse_x)
                    })
                    .count()
                    + 1
            };
            if let Some(drag) = self.table_mut().col_drag.as_mut() {
                drag.target_slot = slot.clamp(1, cols.len());
            }
        }
        cx.notify();
    }

    pub(crate) fn cancel_column_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let table = self.table_mut();
        let Some(drag) = table.col_drag.take() else {
            return false;
        };
        let now = std::time::Instant::now();
        table.col_ripple.borrow_mut().clear_gap(now);
        if !drag.active {
            return false;
        }
        table.suppress_next_th_click = true;
        let release_x = f32::from(drag.follower.current().x) - drag.grab_offset_x;
        table.col_drop_settle = Some(ColumnDropSettle {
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
        let (drag, now) = {
            let table = self.table_mut();
            let Some(drag) = table.col_drag.take() else {
                return;
            };
            let now = std::time::Instant::now();
            table.col_ripple.borrow_mut().clear_gap(now);
            if !drag.active {
                return;
            }
            table.suppress_next_th_click = true;
            (drag, now)
        };
        let release_x = f32::from(drag.follower.current().x) - drag.grab_offset_x;
        let mut landed_idx = drag.from_visible_idx;
        let unchanged = drag.outside
            || drag.target_slot == drag.from_visible_idx
            || drag.target_slot == drag.from_visible_idx + 1;
        if !unchanged {
            let visible_cols = self.visible_table_columns();
            if let Some(table_cfg) = self.current_view_mut().table_config_mut() {
                let view_cols = &mut table_cfg.columns;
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
        }
        self.table_mut().col_drop_settle = Some(ColumnDropSettle {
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

#[cfg(test)]
mod tests {
    use gpui_kit::{ScrollDelta, base::ScrollbarHandle, point, px};

    use super::{
        FROZEN_SEAM_RAMP_PX, TableHScrollHandle, frozen_seam_progress, resolve_horizontal_wheel,
    };

    #[test]
    fn resolve_horizontal_wheel_suppresses_vertical_on_shift() {
        let (h, stop) =
            resolve_horizontal_wheel(ScrollDelta::Lines(point(0.0, -3.0)), true);
        assert_eq!(h, -108.0);
        assert!(stop);

        let (h, stop) =
            resolve_horizontal_wheel(ScrollDelta::Lines(point(0.0, 0.0)), true);
        assert_eq!(h, 0.0);
        assert!(stop);

        let (h, stop) =
            resolve_horizontal_wheel(ScrollDelta::Lines(point(0.0, -3.0)), false);
        assert_eq!(h, 0.0);
        assert!(!stop);

        let (h, stop) = resolve_horizontal_wheel(
            ScrollDelta::Pixels(point(px(-20.0), px(0.0))),
            false,
        );
        assert_eq!(h, -20.0);
        assert!(stop);

        let (h, stop) = resolve_horizontal_wheel(
            ScrollDelta::Pixels(point(px(-20.0), px(-12.0))),
            false,
        );
        assert_eq!(h, -20.0);
        assert!(!stop);
    }

    #[test]
    fn frozen_seam_progress_ramps_smoothly_and_saturates() {
        assert_eq!(frozen_seam_progress(-4.0), 0.0);
        assert_eq!(frozen_seam_progress(0.0), 0.0);
        let early = frozen_seam_progress(4.0);
        let mid = frozen_seam_progress(12.0);
        assert!(early > 0.0 && early < mid && mid < 1.0);
        assert_eq!(frozen_seam_progress(FROZEN_SEAM_RAMP_PX), 1.0);
        assert_eq!(frozen_seam_progress(FROZEN_SEAM_RAMP_PX * 3.0), 1.0);
    }

    #[test]
    fn hscroll_handle_clamps_and_roundtrips_scrollbar_offsets() {
        let handle = TableHScrollHandle::new();
        assert_eq!(handle.sync_layout(200.0, 500.0), 0.0);
        assert_eq!(f32::from(handle.content_size().width), 700.0);

        handle.set_offset(point(px(-125.0), px(0.)));
        assert_eq!(handle.hx(), 125.0);
        assert_eq!(f32::from(handle.offset().x), -125.0);

        handle.set_offset(point(px(-999.0), px(0.)));
        assert_eq!(handle.hx(), 200.0);

        handle.set_offset(point(px(40.0), px(0.)));
        assert_eq!(handle.hx(), 0.0);

        assert!(handle.scroll_by(80.0, 200.0));
        assert_eq!(handle.sync_layout(50.0, 500.0), 50.0);
    }

    #[test]
    fn table_view_state_prunes_deleted_targets_and_clears_transient_interactions() {
        use std::collections::HashSet;
        use crate::database::model::{BuiltInColumn, ColumnKey};
        use super::TableViewState;

        let mut state = TableViewState::new();
        state.selected_cell = Some((
            "gone.md".into(),
            ColumnKey::BuiltIn(BuiltInColumn::Title),
            gpui_kit::SharedString::from("g1"),
        ));
        state.editing_cell = Some(("keep.md".into(), ColumnKey::Property("status".into())));
        state.col_resize = Some((ColumnKey::Property("status".into()), 10.0, 120.0));
        assert!(state.has_escape_target());

        let live = HashSet::from(["keep.md"]);
        state.prune_stale_targets(&live);
        assert!(state.selected_cell.is_none());
        assert!(state.editing_cell.is_some());

        state.clear_transient_interactions();
        assert!(state.editing_cell.is_none());
        assert!(state.col_resize.is_none());
        assert!(!state.has_escape_target());
    }
}