//! Kanban Board view state, lane actions, inline creation, and tactile cross-lane drag motion.

mod render;

use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
    rc::Rc,
    time::Instant,
};

use gpui::{Bounds, Pixels, Point, ScrollHandle, Size, Window};
use gpui_kit::*;

use folio_properties::PropertyType;

use super::{
    model::ColumnKey,
    pane::{ActiveOverlay, DatabaseEvent, DatabasePane},
    query::{
        BoardProjection, GroupKey, UNSET_GROUP_KEY, plan_board_move,
        unset_lane_conflicts_with_filter,
    },
    scroll::TableHScrollHandle,
};
use crate::i18n::database as i18n_db;

pub(super) const LANE_WIDTH: f32 = 264.0;
pub(super) const LANE_WIDTH_COMPACT: f32 = 236.0;
pub(super) const COLLAPSED_LANE_WIDTH: f32 = 38.0;
pub(super) const TRAILING_WIDTH: f32 = 148.0;
pub(super) const CARD_DRAG_SLOP: f32 = 5.0;

#[derive(Clone, Debug)]
pub(crate) struct BoardCardDragState {
    pub path: String,
    pub title: String,
    pub paths: Vec<String>,
    pub from_lane: GroupKey,
    pub start_pos: Point<Pixels>,
    pub grab_offset: Point<Pixels>,
    pub card_width: f32,
    pub follower: folio_ui::PointerFollower,
    pub started_at: Option<Instant>,
    pub active: bool,
    pub outside: bool,
    pub hover_lane: Option<GroupKey>,
    pub hover_batch: Option<BatchDropZone>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchDropZone {
    Untrack,
    Move,
    Trash,
}

#[derive(Clone, Debug)]
pub(crate) struct BoardCardDropSettle {
    pub path: String,
    pub title: String,
    pub count: usize,
    pub release_origin: Point<Pixels>,
    pub card_width: f32,
    pub target_lane: GroupKey,
    pub started_at: Instant,
}

/// View-local runtime state owned exclusively by the Board view.
pub(crate) struct BoardViewState {
    pub(crate) projection: BoardProjection,
    pub(crate) hscroll: TableHScrollHandle,
    pub(crate) lane_scrolls: BTreeMap<String, ScrollHandle>,
    pub(crate) inline_new_lane: Option<GroupKey>,
    pub(crate) focused_card: Option<(String, GroupKey)>,
    pub(crate) card_drag: Option<BoardCardDragState>,
    pub(crate) card_drop_settle: Option<BoardCardDropSettle>,
    pub(crate) suppress_next_card_click: bool,
    pub(crate) board_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) viewport_size: Rc<Cell<Size<Pixels>>>,
    pub(crate) last_measured_viewport_w: f32,
}

impl BoardViewState {
    pub(crate) fn new() -> Self {
        Self {
            projection: BoardProjection::default(),
            hscroll: TableHScrollHandle::new(),
            lane_scrolls: BTreeMap::new(),
            inline_new_lane: None,
            focused_card: None,
            card_drag: None,
            card_drop_settle: None,
            suppress_next_card_click: false,
            board_bounds: Rc::new(Cell::new(Bounds::default())),
            viewport_size: Rc::new(Cell::new(Size::default())),
            last_measured_viewport_w: 0.0,
        }
    }

    pub(crate) fn lane_scroll(&mut self, lane_key: &str) -> ScrollHandle {
        self.lane_scrolls
            .entry(lane_key.to_owned())
            .or_insert_with(ScrollHandle::new)
            .clone()
    }

    pub(crate) fn has_escape_target(&self) -> bool {
        self.card_drag.as_ref().is_some_and(|d| d.active)
            || self.inline_new_lane.is_some()
            || self.focused_card.is_some()
    }

    pub(crate) fn clear_transient_interactions(&mut self) {
        self.inline_new_lane = None;
        self.card_drag = None;
        self.card_drop_settle = None;
        self.suppress_next_card_click = false;
    }

    pub(crate) fn prune_stale_targets(&mut self, live_paths: &HashSet<&str>) {
        if let Some((path, _)) = &self.focused_card
            && !live_paths.contains(path.as_str())
        {
            self.focused_card = None;
        }
        if let Some(drag) = &self.card_drag
            && !live_paths.contains(drag.path.as_str())
        {
            self.card_drag = None;
        }
    }
}

impl DatabasePane {
    pub(crate) fn board_opt(&self) -> Option<&BoardViewState> {
        self.view_state.as_board()
    }

    pub(crate) fn board_opt_mut(&mut self) -> Option<&mut BoardViewState> {
        self.view_state.as_board_mut()
    }

    /// Cold-start action: create a default Select status schema and bind the active Board view to it.
    pub(crate) fn setup_default_board_status(&mut self, cx: &mut Context<Self>) {
        let schema = self.document.ensure_default_status_schema(&[
            (i18n_db::BOARD_DEFAULT_TODO.get(), 0),
            (i18n_db::BOARD_DEFAULT_IN_PROGRESS.get(), 1),
            (i18n_db::BOARD_DEFAULT_DONE.get(), 2),
        ]);
        let key = schema.key.clone();
        self.document.sync_table_columns();
        if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
            board_cfg.group_by = Some(ColumnKey::Property(key.clone()));
            board_cfg.collapsed_lanes.clear();
            board_cfg.hidden_lanes.clear();
            board_cfg.show_unset_lane = true;
        }
        self.recompute_query();
        self.emit_schema_change(&key, cx);
        cx.notify();
    }

    pub(crate) fn set_board_group_by(&mut self, col: ColumnKey, cx: &mut Context<Self>) {
        if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
            board_cfg.group_by = Some(col);
            board_cfg.collapsed_lanes.clear();
            board_cfg.hidden_lanes.clear();
            board_cfg.show_unset_lane = true;
        }
        self.cancel_inline_board_new_card(None, cx);
        self.recompute_query();
        self.emit_document_change(cx);
        self.close_overlay(None, cx);
    }

    pub(crate) fn toggle_board_lane_collapsed(&mut self, lane_key: &str, cx: &mut Context<Self>) {
        if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
            if let Some(pos) = board_cfg
                .collapsed_lanes
                .iter()
                .position(|k| k == lane_key)
            {
                board_cfg.collapsed_lanes.remove(pos);
            } else {
                board_cfg.collapsed_lanes.push(lane_key.to_owned());
            }
            self.recompute_query();
            self.emit_document_change(cx);
            cx.notify();
        }
    }

    pub(crate) fn hide_board_lane(&mut self, lane_key: &str, cx: &mut Context<Self>) {
        if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
            if lane_key == UNSET_GROUP_KEY {
                board_cfg.show_unset_lane = false;
            } else if !board_cfg.hidden_lanes.iter().any(|k| k == lane_key) {
                board_cfg.hidden_lanes.push(lane_key.to_owned());
            }
            board_cfg.collapsed_lanes.retain(|k| k != lane_key);
            self.recompute_query();
            self.emit_document_change(cx);
            cx.notify();
        }
    }

    pub(crate) fn restore_board_lane(&mut self, lane_key: &str, cx: &mut Context<Self>) {
        if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
            if lane_key == UNSET_GROUP_KEY {
                board_cfg.show_unset_lane = true;
            }
            board_cfg.hidden_lanes.retain(|k| k != lane_key);
            self.recompute_query();
            self.emit_document_change(cx);
            cx.notify();
        }
    }

    pub(crate) fn restore_all_board_lanes(&mut self, cx: &mut Context<Self>) {
        if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
            board_cfg.hidden_lanes.clear();
            board_cfg.show_unset_lane = true;
            self.recompute_query();
            self.emit_document_change(cx);
            cx.notify();
        }
    }

    pub(crate) fn toggle_board_card_field(&mut self, col: &ColumnKey, cx: &mut Context<Self>) {
        if col.is_primary() {
            return;
        }
        if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
            if let Some(pos) = board_cfg.card_fields.iter().position(|c| c == col) {
                board_cfg.card_fields.remove(pos);
            } else {
                board_cfg.card_fields.push(col.clone());
            }
            self.emit_document_change(cx);
            cx.notify();
        }
    }

    pub(crate) fn move_board_card_field(&mut self, idx: usize, delta: isize, cx: &mut Context<Self>) {
        if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
            let len = board_cfg.card_fields.len();
            if idx >= len {
                return;
            }
            let target = (idx as isize + delta).clamp(0, len.saturating_sub(1) as isize) as usize;
            if target != idx {
                board_cfg.card_fields.swap(idx, target);
                self.emit_document_change(cx);
                cx.notify();
            }
        }
    }

    pub(crate) fn start_inline_board_new_card(
        &mut self,
        lane_key: GroupKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if lane_key.is_unset() && unset_lane_conflicts_with_filter(self.current_view()) {
            return;
        }
        self.close_overlay(None, cx);
        self.new_note_active = true;
        if let Some(board) = self.board_opt_mut() {
            board.inline_new_lane = Some(lane_key);
        }
        self.new_note_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::BOARD_LANE_NEW_CARD_PLACEHOLDER.get(), window, cx);
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn cancel_inline_board_new_card(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.new_note_active = false;
        if let Some(board) = self.board_opt_mut() {
            board.inline_new_lane = None;
        }
        if let Some(window) = window {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn rename_board_lane_option(
        &mut self,
        old: &str,
        new: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ColumnKey::Property(key)) = self.current_view().group_by() {
            cx.emit(DatabaseEvent::RenameSelectOption {
                key: key.clone(),
                old: old.to_owned(),
                new: new.trim().to_owned(),
            });
        }
        self.close_overlay(Some(window), cx);
    }

    pub(crate) fn add_board_lane_option(&mut self, raw: &str, cx: &mut Context<Self>) {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(ColumnKey::Property(prop_key)) = self
            .current_view()
            .board_config()
            .and_then(|c| c.group_by.clone())
        else {
            return;
        };
        if self.document.column_type(&ColumnKey::Property(prop_key.clone())) != PropertyType::Select
        {
            return;
        }
        if let Some(schema) = self.document.property_schema_mut(&prop_key) {
            schema.ensure_option(trimmed);
            if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
                let lane = crate::database::model::BoardConfig::option_key(trimmed);
                board_cfg.hidden_lanes.retain(|k| k != &lane);
                board_cfg.collapsed_lanes.retain(|k| k != &lane);
            }
            self.recompute_query();
            self.emit_schema_change(&prop_key, cx);
        }
        self.close_overlay(None, cx);
    }

    pub(crate) fn begin_board_card_drag(
        &mut self,
        path: String,
        title: String,
        from_lane: GroupKey,
        card_anchor: &str,
        fallback_w: f32,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let paths = if self.selected_rows.contains(&path) {
            self.selected_paths_in_order()
        } else {
            vec![path.clone()]
        };
        let (grab_offset, card_width) = self
            .anchors
            .borrow()
            .get(card_anchor)
            .copied()
            .map(|b| (pos - b.origin, f32::from(b.size.width).max(160.0)))
            .unwrap_or((gpui::point(px(24.), px(16.)), fallback_w));
        let now = Instant::now();
        if let Some(board) = self.board_opt_mut() {
            board.card_drag = Some(BoardCardDragState {
                path,
                title,
                paths,
                from_lane,
                start_pos: pos,
                grab_offset,
                card_width,
                follower: folio_ui::PointerFollower::new(pos, now),
                started_at: None,
                active: false,
                outside: false,
                hover_lane: None,
                hover_batch: None,
            });
            board.suppress_next_card_click = false;
        }
        cx.notify();
    }

    pub(crate) fn update_board_card_drag(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let now = Instant::now();
        let (became_active, active_now, outside) = {
            let Some(board) = self.board_opt_mut() else {
                return;
            };
            let Some(drag) = board.card_drag.as_mut() else {
                return;
            };
            let mut became = false;
            if !drag.active {
                let dx = f32::from(pos.x - drag.start_pos.x);
                let dy = f32::from(pos.y - drag.start_pos.y);
                if dx * dx + dy * dy < CARD_DRAG_SLOP * CARD_DRAG_SLOP {
                    return;
                }
                drag.active = true;
                drag.started_at = Some(now);
                drag.follower = folio_ui::PointerFollower::new(pos, now);
                board.card_drop_settle = None;
                became = true;
            }
            let outside = folio_ui::is_outside_cancel_bounds(
                pos,
                board.board_bounds.get(),
                px(folio_ui::CANCEL_OUTSIDE_MARGIN_PX),
            );
            drag.follower.set_target(pos);
            drag.outside = outside;
            (became, drag.active, outside)
        };
        if !active_now {
            return;
        }
        if became_active {
            if let Some(drag_paths) = self.board_opt().and_then(|b| b.card_drag.as_ref()).map(|d| d.paths.clone()) {
                self.dragged_paths = drag_paths;
            }
        }

        // Check bottom batch bar zones first when selection is active.
        let hover_batch = if !self.selected_rows.is_empty() {
            if self
                .batch_trash_bounds
                .lock()
                .expect("batch trash bounds")
                .is_some_and(|b| b.contains(&pos))
            {
                Some(BatchDropZone::Trash)
            } else if self
                .batch_untrack_bounds
                .lock()
                .expect("batch untrack bounds")
                .is_some_and(|b| b.contains(&pos))
            {
                Some(BatchDropZone::Untrack)
            } else if self
                .batch_move_bounds
                .lock()
                .expect("batch move bounds")
                .is_some_and(|b| b.contains(&pos))
            {
                Some(BatchDropZone::Move)
            } else {
                None
            }
        } else {
            None
        };

        let hover_lane = if hover_batch.is_some() || outside {
            None
        } else {
            let lanes = self
                .board_opt()
                .map(|b| b.projection.lanes.clone())
                .unwrap_or_default();
            let view_id = self.current_view().id.clone();
            let anchors = self.anchors.borrow();
            lanes.into_iter().find_map(|lane| {
                let key = format!("lane:{view_id}:{}", lane.key());
                anchors
                    .get(key.as_str())
                    .filter(|b| b.contains(&pos))
                    .map(|_| lane.group_key)
            })
        };

        if let Some(board) = self.board_opt_mut()
            && let Some(drag) = board.card_drag.as_mut()
        {
            drag.hover_batch = hover_batch;
            drag.hover_lane = hover_lane;
        }
        cx.notify();
    }

    pub(crate) fn cancel_board_card_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(board) = self.board_opt_mut() else {
            return false;
        };
        let Some(drag) = board.card_drag.take() else {
            return false;
        };
        self.dragged_paths.clear();
        self.dragged_from_lane = None;
        if !drag.active {
            return false;
        }
        let release_origin = drag.follower.current() - drag.grab_offset;
        if let Some(board) = self.board_opt_mut() {
            board.suppress_next_card_click = true;
            board.card_drop_settle = Some(BoardCardDropSettle {
                path: drag.path,
                title: drag.title,
                count: drag.paths.len(),
                release_origin,
                card_width: drag.card_width,
                target_lane: drag.from_lane,
                started_at: Instant::now(),
            });
        }
        cx.notify();
        true
    }

    pub(crate) fn finish_board_card_drag(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drag = {
            let Some(board) = self.board_opt_mut() else {
                return;
            };
            board.card_drag.take()
        };
        self.dragged_paths.clear();
        self.dragged_from_lane = None;
        let Some(drag) = drag else {
            return;
        };
        if !drag.active {
            return;
        }
        if let Some(board) = self.board_opt_mut() {
            board.suppress_next_card_click = true;
        }

        // Handle drops onto bottom batch bar zones.
        if let Some(batch) = drag.hover_batch {
            match batch {
                BatchDropZone::Untrack => {
                    self.remove_tracked_files(&drag.paths, cx);
                    self.clear_row_selection(cx);
                }
                BatchDropZone::Move => {
                    self.open_folder_editor(drag.paths, "db-batch-move", true, window, cx);
                }
                BatchDropZone::Trash => {
                    cx.emit(DatabaseEvent::DeleteFiles { paths: drag.paths });
                }
            }
            cx.notify();
            return;
        }

        let release_origin = drag.follower.current() - drag.grab_offset;
        let mut landed_lane = drag.from_lane.clone();

        if !drag.outside
            && let Some(target_lane) = drag.hover_lane.clone()
            && target_lane != drag.from_lane
        {
            let view = self.current_view().clone();
            let mut moves = Vec::new();
            for path in &drag.paths {
                let Some(row) = self.rows.iter().find(|r| &r.path == path) else {
                    continue;
                };
                if let Ok(mv) =
                    plan_board_move(row, &self.document, &view, &drag.from_lane, &target_lane)
                {
                    moves.push(mv);
                }
            }
            if !moves.is_empty() {
                cx.emit(DatabaseEvent::MoveCards(moves));
                landed_lane = target_lane;
            }
        }

        if let Some(board) = self.board_opt_mut() {
            board.card_drop_settle = Some(BoardCardDropSettle {
                path: drag.path,
                title: drag.title,
                count: drag.paths.len(),
                release_origin,
                card_width: drag.card_width,
                target_lane: landed_lane,
                started_at: Instant::now(),
            });
        }
        cx.notify();
    }

    pub(crate) fn toggle_board_lane_menu(
        &mut self,
        trigger_key: &str,
        lane_key: String,
        option_value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.toggle_anchored_overlay(
            trigger_key,
            true,
            ActiveOverlay::BoardLaneMenu {
                lane_key,
                option_value,
                renaming: false,
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::BoardViewState;
    use crate::database::query::GroupKey;

    #[test]
    fn board_view_state_prunes_stale_focus_and_clears_inline_new() {
        let mut state = BoardViewState::new();
        state.inline_new_lane = Some(GroupKey::Value("进行中".into()));
        state.focused_card = Some(("gone.md".into(), GroupKey::Value("进行中".into())));
        assert!(state.has_escape_target());

        let live = HashSet::from(["keep.md"]);
        state.prune_stale_targets(&live);
        assert!(state.focused_card.is_none());
        assert!(state.has_escape_target());

        state.clear_transient_interactions();
        assert!(state.inline_new_lane.is_none());
        assert!(!state.has_escape_target());
    }
}
