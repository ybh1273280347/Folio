//! Kanban Board view state, lane actions, inline creation, and cross-lane drag mutations.

mod render;

use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
    rc::Rc,
};

use gpui::{Pixels, ScrollHandle, Size, Window};
use gpui_kit::*;

use folio_properties::PropertyType;

use super::{
    model::ColumnKey,
    pane::{ActiveOverlay, DatabaseEvent, DatabasePane, DatabaseRowDrag},
    query::{BoardProjection, GroupKey, UNSET_GROUP_KEY, plan_board_move, unset_lane_conflicts_with_filter},
    table_view::TableHScrollHandle,
};
use crate::i18n::database as i18n_db;

pub(super) const LANE_WIDTH: f32 = 264.0;
pub(super) const LANE_WIDTH_COMPACT: f32 = 236.0;
pub(super) const COLLAPSED_LANE_WIDTH: f32 = 38.0;
pub(super) const TRAILING_WIDTH: f32 = 152.0;

/// View-local runtime state owned exclusively by the Board view.
pub(crate) struct BoardViewState {
    pub(crate) projection: BoardProjection,
    pub(crate) hscroll: TableHScrollHandle,
    pub(crate) lane_scrolls: BTreeMap<String, ScrollHandle>,
    pub(crate) inline_new_lane: Option<GroupKey>,
    pub(crate) focused_card: Option<(String, GroupKey)>,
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
        self.inline_new_lane.is_some() || self.focused_card.is_some()
    }

    pub(crate) fn clear_transient_interactions(&mut self) {
        self.inline_new_lane = None;
    }

    pub(crate) fn clear_selection_and_edits(&mut self) {
        self.inline_new_lane = None;
        self.focused_card = None;
    }

    pub(crate) fn prune_stale_targets(&mut self, live_paths: &HashSet<&str>) {
        if let Some((path, _)) = &self.focused_card
            && !live_paths.contains(path.as_str())
        {
            self.focused_card = None;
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
        if let Some(board) = self.board_opt_mut() {
            board.inline_new_lane = None;
        }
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
        self.new_note_group = Some(lane_key.as_protocol_str().to_owned());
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
        self.new_note_group = None;
        if let Some(board) = self.board_opt_mut() {
            board.inline_new_lane = None;
        }
        if let Some(window) = window {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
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
        if self.document.column_type(&ColumnKey::Property(prop_key.clone())) != PropertyType::Select {
            return;
        }
        if let Some(schema) = self.document.property_schema_mut(&prop_key) {
            schema.ensure_option(trimmed);
            if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
                board_cfg.hidden_lanes.retain(|k| k != trimmed);
                board_cfg.collapsed_lanes.retain(|k| k != trimmed);
            }
            self.recompute_query();
            self.emit_schema_change(&prop_key, cx);
        }
        self.close_overlay(None, cx);
    }

    /// Execute cross-lane drop using `folio-database::query::plan_board_move`,
    /// delegating every actual file mutation to `Workspace` via `DatabaseEvent::SetProperty`.
    pub(crate) fn handle_board_lane_drop(
        &mut self,
        dragged: &DatabaseRowDrag,
        target_lane: &GroupKey,
        cx: &mut Context<Self>,
    ) {
        let Some(paths) = self.take_dragged_paths(dragged, cx) else {
            return;
        };
        let from_lane = self
            .dragged_from_lane
            .take()
            .unwrap_or_else(|| GroupKey::All);
        let view = self.current_view().clone();
        let mut emitted = false;
        for path in paths {
            let Some(row) = self.rows.iter().find(|r| r.path == path) else {
                continue;
            };
            if let Ok(mv) = plan_board_move(row, &self.document, &view, &from_lane, target_lane) {
                cx.emit(DatabaseEvent::SetProperty {
                    path: mv.path,
                    key: mv.key,
                    value: mv.value,
                });
                emitted = true;
            }
        }
        if emitted {
            cx.notify();
        }
    }

    pub(crate) fn open_board_lane_menu(
        &mut self,
        trigger_key: &str,
        lane_key: String,
        option_value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_anchored_overlay(
            trigger_key,
            true,
            false,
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
