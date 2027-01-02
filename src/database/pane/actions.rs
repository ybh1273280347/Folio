//! Database pane selection, overlay management, editing mutations, and keyboard navigation.

use std::{path::Path, rc::Rc};

use chrono::{Datelike, Local, NaiveDate};
use gpui::{Anchor, KeyDownEvent, Pixels, Point, Window, canvas, point};
use gpui_kit::*;

use super::{
    ActiveDropdown, ActiveOverlay, DatabaseEvent, DatabasePane, DbType, DropdownItem, PaneMode,
};
use folio_properties::{CellValue, PropertyType, format_number};
use crate::{
    database::{
        model::{self, BuiltInColumn, ColumnKey},
        query::{
            self, ColumnQuickFilter, default_properties_for_new_row, project_board, project_table,
            query_rows,
        },
    },
    i18n::database as i18n_db,
};

impl DatabasePane {
    pub(crate) fn toggle_row_selection(
        &mut self,
        path: &str,
        group: SharedString,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        if shift
            && let Some((anchor, anchor_group)) = &self.selection_anchor
        {
            let flat = self.visible_rows_flat();
            let a_pos = flat.iter().position(|&(idx, key)| {
                &self.rows[idx].path == anchor && key == anchor_group.as_ref()
            });
            let b_pos = flat
                .iter()
                .position(|&(idx, key)| self.rows[idx].path == path && key == group.as_ref());
            if let (Some(a), Some(b)) = (a_pos, b_pos) {
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                let paths: Vec<_> = flat[lo..=hi]
                    .iter()
                    .map(|&(idx, _)| self.rows[idx].path.clone())
                    .collect();
                self.selected_rows.extend(paths);
                cx.notify();
                return;
            }
        }
        if !self.selected_rows.remove(path) {
            self.selected_rows.insert(path.to_owned());
        }
        self.selection_anchor = Some((path.to_owned(), group));
        cx.notify();
    }

    pub(crate) fn toggle_select_all_visible(&mut self, cx: &mut Context<Self>) {
        let flat = self.visible_rows_flat();
        if flat.is_empty() {
            self.selected_rows.clear();
            self.selection_anchor = None;
            cx.notify();
            return;
        }
        let all_selected = flat
            .iter()
            .all(|&(idx, _)| self.selected_rows.contains(&self.rows[idx].path));
        if all_selected {
            self.selected_rows.clear();
            self.selection_anchor = None;
        } else {
            let paths: Vec<_> = flat
                .into_iter()
                .map(|(idx, _)| self.rows[idx].path.clone())
                .collect();
            self.selected_rows.extend(paths);
        }
        cx.notify();
    }

    pub(crate) fn clear_row_selection(&mut self, cx: &mut Context<Self>) {
        if !self.selected_rows.is_empty() {
            self.selected_rows.clear();
            self.selection_anchor = None;
            cx.notify();
        }
    }

    pub(crate) fn take_dragged_paths(
        &mut self,
        drag: &super::DatabaseRowDrag,
        cx: &Context<Self>,
    ) -> Option<Vec<String>> {
        (drag.owner == cx.entity_id() && !self.dragged_paths.is_empty())
            .then(|| std::mem::take(&mut self.dragged_paths))
    }

    pub(crate) fn selected_paths_in_order(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.selected_rows.len());
        let mut seen = std::collections::HashSet::with_capacity(self.selected_rows.len());
        for (idx, _) in self.visible_rows_flat() {
            let p = &self.rows[idx].path;
            if self.selected_rows.contains(p) && seen.insert(p.as_str()) {
                out.push(p.clone());
            }
        }
        for p in &self.selected_rows {
            if seen.insert(p.as_str()) {
                out.push(p.clone());
            }
        }
        out
    }

    pub(crate) fn all_known_folders(&self) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        for f in &self.project_folders {
            let clean = f.trim().trim_matches(['/', '\\']).replace('\\', "/");
            if !clean.is_empty() {
                set.insert(clean);
            }
        }
        for row in self.rows.iter() {
            if !row.folder.is_empty() {
                set.insert(row.folder.clone());
            }
        }
        query::sort_folders_by_lca(set)
    }

    pub(crate) fn anchor_marker(&self, key: impl Into<SharedString>) -> AnyElement {
        let record = self.anchors.clone();
        let seen = self.anchor_seen.clone();
        let frame_gen = self.anchor_gen;
        let key: SharedString = key.into();
        canvas(
            move |bounds, _, _| {
                record.borrow_mut().insert(key.clone(), bounds);
                seen.borrow_mut().insert(key.clone(), frame_gen);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    pub(crate) fn close_if_same_overlay(
        &mut self,
        trigger_key: &str,
        matches_overlay: impl FnOnce(&ActiveOverlay) -> bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.overlay_trigger_key.as_deref() == Some(trigger_key)
            && matches_overlay(&self.overlay)
        {
            self.close_overlay(window, cx);
            true
        } else {
            false
        }
    }

    pub(crate) fn toggle_anchored_overlay(
        &mut self,
        trigger_key: &str,
        align_right: bool,
        next: ActiveOverlay,
        cx: &mut Context<Self>,
    ) {
        if self.close_if_same_overlay(trigger_key, |o| *o != ActiveOverlay::None, None, cx) {
            return;
        }
        self.open_anchored_overlay(trigger_key, align_right, false, next, cx);
    }

    pub(crate) fn open_anchored_overlay(
        &mut self,
        trigger_key: &str,
        align_right: bool,
        above: bool,
        next: ActiveOverlay,
        cx: &mut Context<Self>,
    ) {
        let anchor = if let Some(b) = self.anchors.borrow().get(trigger_key).copied() {
            match (align_right, above) {
                (true, false) => (point(b.right(), b.bottom() + px(4.)), Anchor::TopRight),
                (false, false) => (point(b.left(), b.bottom() + px(4.)), Anchor::TopLeft),
                (true, true) => (point(b.right(), b.top() - px(4.)), Anchor::BottomRight),
                (false, true) => (point(b.left(), b.top() - px(4.)), Anchor::BottomLeft),
            }
        } else {
            (point(px(160.), px(96.)), Anchor::TopLeft)
        };
        self.overlay_seq = self.overlay_seq.wrapping_add(1);
        self.overlay = next;
        self.overlay_anchor = Some(anchor);
        self.overlay_trigger_key = Some(trigger_key.to_owned().into());
        self.dropdown = None;
        cx.notify();
    }

    pub(crate) fn open_overlay_at(
        &mut self,
        pos: Point<Pixels>,
        anchor: Anchor,
        next: ActiveOverlay,
        cx: &mut Context<Self>,
    ) {
        self.overlay_seq = self.overlay_seq.wrapping_add(1);
        self.overlay = next;
        self.overlay_anchor = Some((pos, anchor));
        self.overlay_trigger_key = None;
        self.dropdown = None;
        cx.notify();
    }

    pub(crate) fn close_overlay(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.overlay = ActiveOverlay::None;
        self.overlay_anchor = None;
        self.overlay_trigger_key = None;
        self.dropdown = None;
        self.filter_editing_idx = None;
        self.tag_create_color = 0;
        self.tag_manager_creating = false;
        self.tag_manager_renaming = None;
        self.tag_manager_coloring = None;
        self.file_picker_selected.clear();
        self.file_picker_folder_filter = None;
        self.file_picker_kind_filters.clear();
        self.file_picker_tag_filters.clear();
        if let Some(window) = window {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_dropdown_from_anchor(
        &mut self,
        trigger_key: &str,
        min_width: f32,
        keep_open: bool,
        items: Vec<DropdownItem>,
        on_pick: impl Fn(&mut Self, usize, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = &self.dropdown
            && existing.trigger_key.as_ref() == trigger_key
        {
            self.dropdown = None;
            cx.notify();
            return;
        }
        let (pos, corner, width) = if let Some(b) = self.anchors.borrow().get(trigger_key).copied()
        {
            (
                point(b.left(), b.bottom() + px(4.)),
                Anchor::TopLeft,
                f32::from(b.size.width).max(min_width),
            )
        } else {
            (point(px(180.), px(140.)), Anchor::TopLeft, min_width)
        };
        self.dropdown_seq = self.dropdown_seq.wrapping_add(1);
        self.dropdown = Some(ActiveDropdown {
            pos,
            corner,
            width,
            trigger_key: trigger_key.to_owned().into(),
            seq: self.dropdown_seq,
            keep_open,
            items,
            on_pick: Rc::new(on_pick),
        });
        cx.notify();
    }

    pub(crate) fn close_dropdown(&mut self, cx: &mut Context<Self>) {
        if self.dropdown.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn recompute_query(&mut self) {
        self.missing_files = if self.rows_current {
            self.document.source.missing_files(&self.rows)
        } else {
            Vec::new()
        };
        self.sync_view_state_for_current();
        let view = self.current_view().clone();
        self.matched_rows = query_rows(
            &self.rows,
            &self.document,
            &view,
            &self.search_query,
            &self.quick_filters,
        );
        match &mut self.view_state {
            super::ViewState::Table(table) => {
                table.projection =
                    project_table(&self.rows, &self.document, &view, &self.matched_rows);
            }
            super::ViewState::Board(board) => {
                board.projection =
                    project_board(&self.rows, &self.document, &view, &self.matched_rows);
            }
            super::ViewState::Unknown { .. } => {}
        }
    }

    pub(crate) fn open_column_menu(
        &mut self,
        trigger_key: &str,
        col: ColumnKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay_trigger_key.as_deref() == Some(trigger_key)
            && matches!(self.overlay, ActiveOverlay::ColumnMenu { .. })
        {
            self.close_overlay(None, cx);
            return;
        }
        self.quick_filter_search.clear();
        self.quick_filter_search_input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
        });
        let text_val = match self.quick_filters.get(&col) {
            Some(ColumnQuickFilter::Text { contains, .. }) => contains.clone(),
            _ => String::new(),
        };
        self.quick_filter_text_input.update(cx, |input, cx| {
            input.set_value(text_val, window, cx);
        });
        let (min_val, max_val) = match self.quick_filters.get(&col) {
            Some(ColumnQuickFilter::NumberRange { min, max, .. }) => (
                min.map(format_number).unwrap_or_default(),
                max.map(format_number).unwrap_or_default(),
            ),
            _ => (String::new(), String::new()),
        };
        self.quick_filter_min_input.update(cx, |input, cx| {
            input.set_value(min_val, window, cx);
        });
        self.quick_filter_max_input.update(cx, |input, cx| {
            input.set_value(max_val, window, cx);
        });
        self.open_anchored_overlay(
            trigger_key,
            false,
            false,
            ActiveOverlay::ColumnMenu {
                col,
                renaming: false,
            },
            cx,
        );
    }

    pub(crate) fn emit_document_change(&mut self, cx: &mut Context<Self>) {
        let Ok(json) = self.document.to_json() else {
            return;
        };
        self.last_synced_json = json.clone();
        match &self.mode {
            PaneMode::File(_) => cx.emit(DatabaseEvent::BaseJsonChanged(json)),
            PaneMode::Instant { scope_key, .. } => {
                cx.emit(DatabaseEvent::InstantDocumentChanged {
                    scope_key: scope_key.clone(),
                    json,
                });
            }
        }
    }

    pub(crate) fn emit_schema_change(&mut self, key: &str, cx: &mut Context<Self>) {
        let schema = self.document.property_schema(key).expect("edited property schema");
        cx.emit(DatabaseEvent::SchemaChanged(schema.clone()));
        self.emit_document_change(cx);
    }

    pub(crate) fn select_cell(
        &mut self,
        path: String,
        col: ColumnKey,
        group: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let table = self.table_mut();
        let changed = table
            .selected_cell
            .as_ref()
            .is_none_or(|(p, c, g)| p != &path || c != &col || g != &group);
        table.selected_cell = Some((path, col, group));
        if changed {
            table.selected_cell_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn clear_selected_cell(&mut self, cx: &mut Context<Self>) {
        let table = self.table_mut();
        if table.selected_cell.take().is_some() {
            table.selected_cell_scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }
    }

    pub(crate) fn cell_anchor_key(&self, path: &str, col: &ColumnKey, group: &str) -> String {
        let view_id = &self.current_view().id;
        format!("cell:{view_id}:{group:?}:{path}:{}", col.as_str())
    }

    pub(crate) fn start_editing_cell(
        &mut self,
        path: &str,
        col: &ColumnKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_editing_cell_with_initial(path, col, None, window, cx);
    }

    pub(crate) fn start_editing_cell_with_initial(
        &mut self,
        path: &str,
        col: &ColumnKey,
        initial_override: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !col.is_writable() || matches!(col, ColumnKey::BuiltIn(BuiltInColumn::Tags)) {
            return;
        }
        let ty = self.document.column_type(col);
        let initial = match initial_override {
            Some(s) => s,
            None => self
                .rows
                .iter()
                .find(|r| r.path == path)
                .map(|r| r.cell_value(col, Some(ty)).as_plain_text())
                .unwrap_or_default(),
        };
        self.table_mut().editing_cell = Some((path.to_owned(), col.clone()));
        self.cell_input.update(cx, |input, cx| {
            input.set_value(initial, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn start_renaming_file(
        &mut self,
        path: &str,
        group: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned();
        if let Some(table) = self.table_opt_mut() {
            let col = ColumnKey::BuiltIn(BuiltInColumn::Title);
            table.selected_cell = Some((path.to_owned(), col.clone(), group));
            table.editing_cell = Some((path.to_owned(), col));
            self.cell_input.update(cx, |input, cx| {
                input.set_value(initial, window, cx);
                input.focus(window, cx);
            });
            cx.notify();
            return;
        }
        let anchor_key = format!("card:{}:{}:{}", self.current_view().id, group.as_ref(), path);
        self.rename_input.update(cx, |input, cx| {
            input.set_value(initial, window, cx);
            input.focus(window, cx);
        });
        self.open_anchored_overlay(
            &anchor_key,
            false,
            false,
            ActiveOverlay::RenameFile {
                path: path.to_owned(),
            },
            cx,
        );
    }

    pub(crate) fn commit_overlay_file_rename(
        &mut self,
        path: &str,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let orig_name = Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let orig_ext = Path::new(path).extension().and_then(|s| s.to_str());
            let new_name = match orig_ext {
                Some(ext) if !ext.is_empty() => {
                    let suffix = format!(".{ext}");
                    if trimmed.len() > suffix.len()
                        && trimmed
                            .get(trimmed.len() - suffix.len()..)
                            .is_some_and(|tail| tail.eq_ignore_ascii_case(&suffix))
                    {
                        trimmed.to_owned()
                    } else {
                        format!("{trimmed}.{ext}")
                    }
                }
                _ => trimmed.to_owned(),
            };
            if new_name != orig_name {
                cx.emit(DatabaseEvent::RenameFile {
                    path: path.to_owned(),
                    new_name,
                });
            }
        }
        self.close_overlay(Some(window), cx);
    }

    pub(crate) fn rename_board_lane_option(
        &mut self,
        old_val: &str,
        new_val: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = new_val.trim();
        let Some(ColumnKey::Property(key)) = self
            .current_view()
            .board_config()
            .and_then(|c| c.group_by.clone())
        else {
            self.close_overlay(Some(window), cx);
            return;
        };
        if !trimmed.is_empty()
            && trimmed != old_val
            && let Some(schema) = self.document.property_schema_mut(&key)
        {
            let dup = schema
                .options
                .iter()
                .any(|o| o.value != old_val && o.value.eq_ignore_ascii_case(trimmed));
            if !dup {
                if let Some(opt) = schema.options.iter_mut().find(|o| o.value == old_val) {
                    opt.value = trimmed.to_owned();
                }
                // Migrate rows belonging to the renamed Select option.
                let col_key = ColumnKey::Property(key.clone());
                let affected: Vec<String> = self
                    .rows
                    .iter()
                    .filter(|r| {
                        r.cell_value(&col_key, Some(PropertyType::Select))
                            .as_plain_text()
                            == old_val
                    })
                    .map(|r| r.path.clone())
                    .collect();
                for path in affected {
                    cx.emit(DatabaseEvent::SetProperty {
                        path,
                        key: key.clone(),
                        value: CellValue::Text(trimmed.to_owned()),
                    });
                }
                if let Some(board_cfg) = self.current_view_mut().board_config_mut() {
                    for k in &mut board_cfg.collapsed_lanes {
                        if k == old_val {
                            *k = trimmed.to_owned();
                        }
                    }
                    for k in &mut board_cfg.hidden_lanes {
                        if k == old_val {
                            *k = trimmed.to_owned();
                        }
                    }
                }
                self.recompute_query();
                self.emit_schema_change(&key, cx);
            }
        }
        self.close_overlay(Some(window), cx);
    }

    pub(crate) fn commit_cell_edit(
        &mut self,
        raw: String,
        move_down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, col)) = self.table_mut().editing_cell.take() else {
            return;
        };
        match &col {
            ColumnKey::BuiltIn(BuiltInColumn::Title) => {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    let orig_name = Path::new(&path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default();
                    let orig_ext = Path::new(&path).extension().and_then(|s| s.to_str());
                    let new_name = match orig_ext {
                        Some(ext) if !ext.is_empty() => {
                            let suffix = format!(".{ext}");
                            if trimmed.len() > suffix.len()
                                && trimmed.get(trimmed.len() - suffix.len()..)
                                    .is_some_and(|tail| tail.eq_ignore_ascii_case(&suffix))
                            {
                                trimmed.to_owned()
                            } else {
                                format!("{trimmed}.{ext}")
                            }
                        }
                        _ => trimmed.to_owned(),
                    };
                    if new_name != orig_name {
                        cx.emit(DatabaseEvent::RenameFile {
                            path: path.clone(),
                            new_name,
                        });
                    }
                }
            }
            ColumnKey::Property(key) => {
                let ty = self.document.column_type(&col);
                let value = CellValue::parse_for_type(&raw, ty);
                cx.emit(DatabaseEvent::SetProperty {
                    path: path.clone(),
                    key: key.clone(),
                    value,
                });
            }
            _ => {}
        }
        if move_down {
            self.move_selection(1, 0, window, cx);
        } else {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_select_editor(
        &mut self,
        path: &str,
        key: &str,
        multi: bool,
        trigger_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_if_same_overlay(
            trigger_key,
            |o| matches!(o, ActiveOverlay::SelectEditor { .. }),
            Some(window),
            cx,
        ) {
            return;
        }
        self.option_search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_OPTION_SEARCH.get(), window, cx);
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        self.open_anchored_overlay(
            trigger_key,
            false,
            false,
            ActiveOverlay::SelectEditor {
                path: path.to_owned(),
                key: key.to_owned(),
                multi,
                editing_option: None,
            },
            cx,
        );
    }

    pub(crate) fn open_tags_editor(
        &mut self,
        paths: Vec<String>,
        trigger_key: &str,
        above: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        if self.close_if_same_overlay(
            trigger_key,
            |o| matches!(o, ActiveOverlay::TagsEditor { .. }),
            Some(window),
            cx,
        ) {
            return;
        }
        self.prepare_tags_search_input(window, cx);
        self.open_anchored_overlay(
            trigger_key,
            false,
            above,
            ActiveOverlay::TagsEditor { paths },
            cx,
        );
    }

    pub(crate) fn open_tags_editor_at(
        &mut self,
        paths: Vec<String>,
        pos: Point<Pixels>,
        anchor: Anchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        self.prepare_tags_search_input(window, cx);
        self.open_overlay_at(pos, anchor, ActiveOverlay::TagsEditor { paths }, cx);
    }

    fn prepare_tags_search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tag_create_color = 0;
        self.option_search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_TAG_SEARCH.get(), window, cx);
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
    }

    pub(crate) fn open_tag_manager(
        &mut self,
        trigger_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tag_manager_creating = false;
        self.tag_manager_renaming = None;
        self.tag_manager_coloring = None;
        self.tag_create_color = 0;
        self.option_search_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::tags::NEW_TAG_PLACEHOLDER.get(), window, cx);
            input.set_value(String::new(), window, cx);
        });
        self.toggle_anchored_overlay(trigger_key, true, ActiveOverlay::TagManager, cx);
    }

    pub(crate) fn commit_tag_manager_create(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = self.option_search_input.read(cx).value().trim().to_owned();
        if value.is_empty() || self.tags.iter().any(|tag| tag.name.eq_ignore_ascii_case(&value)) {
            return;
        }
        cx.emit(DatabaseEvent::CreateTag {
            paths: Vec::new(),
            name: value,
            color: self.tag_create_color,
        });
        self.tag_create_color = 0;
        self.tag_manager_creating = false;
        self.option_search_input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
        });
        cx.notify();
    }

    pub(crate) fn commit_tag_manager_rename(&mut self, cx: &mut Context<Self>) {
        let Some(tag_id) = self.tag_manager_renaming.clone() else {
            return;
        };
        let value = self.rename_input.read(cx).value().trim().to_owned();
        let unchanged = self
            .tags
            .iter()
            .find(|tag| tag.id == tag_id)
            .is_some_and(|tag| tag.name == value);
        if value.is_empty() || unchanged {
            self.tag_manager_renaming = None;
            cx.notify();
            return;
        }
        cx.emit(DatabaseEvent::RenameTag {
            tag_id,
            name: value,
        });
        self.tag_manager_renaming = None;
        cx.notify();
    }

    pub(crate) fn open_folder_editor(
        &mut self,
        paths: Vec<String>,
        trigger_key: &str,
        above: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        if self.close_if_same_overlay(
            trigger_key,
            |o| matches!(o, ActiveOverlay::FolderEditor { .. }),
            Some(window),
            cx,
        ) {
            return;
        }
        self.prepare_folder_search_input(window, cx);
        self.open_anchored_overlay(
            trigger_key,
            false,
            above,
            ActiveOverlay::FolderEditor { paths },
            cx,
        );
    }

    pub(crate) fn open_folder_editor_at(
        &mut self,
        paths: Vec<String>,
        pos: Point<Pixels>,
        anchor: Anchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        self.prepare_folder_search_input(window, cx);
        self.open_overlay_at(pos, anchor, ActiveOverlay::FolderEditor { paths }, cx);
    }

    fn prepare_folder_search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.option_search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_FOLDER_SEARCH.get(), window, cx);
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
    }

    pub(crate) fn open_date_editor(
        &mut self,
        path: &str,
        key: &str,
        trigger_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_if_same_overlay(
            trigger_key,
            |o| matches!(o, ActiveOverlay::DateEditor { .. }),
            Some(window),
            cx,
        ) {
            return;
        }
        let current = self
            .rows
            .iter()
            .find(|r| r.path == path)
            .and_then(|r| r.properties.get(key))
            .map(CellValue::as_plain_text)
            .unwrap_or_default();
        let today = Local::now().date_naive();
        let parsed = NaiveDate::parse_from_str(current.get(..10).unwrap_or(""), "%Y-%m-%d")
            .unwrap_or(today);
        self.date_input.update(cx, |input, cx| {
            input.set_value(current, window, cx);
            input.focus(window, cx);
        });
        self.open_anchored_overlay(
            trigger_key,
            false,
            false,
            ActiveOverlay::DateEditor {
                path: path.to_owned(),
                key: key.to_owned(),
                year: parsed.year(),
                month: parsed.month(),
            },
            cx,
        );
    }

    pub(crate) fn open_add_property_overlay(
        &mut self,
        trigger_key: &str,
        align_right: bool,
        insert_at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_if_same_overlay(
            trigger_key,
            |o| matches!(o, ActiveOverlay::AddProperty { .. }),
            Some(window),
            cx,
        ) {
            return;
        }
        self.prop_name_input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        self.open_anchored_overlay(
            trigger_key,
            align_right,
            false,
            ActiveOverlay::AddProperty {
                selected_type: PropertyType::Text,
                insert_at,
            },
            cx,
        );
    }

    pub(crate) fn toggle_select_option(
        &mut self,
        path: &str,
        key: &str,
        option: &str,
        multi: bool,
        current: &[String],
        cx: &mut Context<Self>,
    ) {
        let value = if multi {
            let mut next = current.to_vec();
            if let Some(pos) = next.iter().position(|v| v.eq_ignore_ascii_case(option)) {
                next.remove(pos);
            } else {
                next.push(option.to_owned());
            }
            if next.is_empty() {
                CellValue::Empty
            } else {
                CellValue::List(next)
            }
        } else {
            self.close_overlay(None, cx);
            CellValue::Text(option.to_owned())
        };
        cx.emit(DatabaseEvent::SetProperty {
            path: path.to_owned(),
            key: key.to_owned(),
            value,
        });
        cx.notify();
    }

    pub(crate) fn create_and_pick_select_option(
        &mut self,
        path: &str,
        key: &str,
        new_option: &str,
        multi: bool,
        current: &[String],
        cx: &mut Context<Self>,
    ) {
        let clean = new_option.trim();
        if clean.is_empty() {
            return;
        }
        if let Some(schema) = self.document.property_schema_mut(key) {
            if schema.ensure_option(clean) {
                self.emit_schema_change(key, cx);
            }
        }
        self.toggle_select_option(path, key, clean, multi, current, cx);
    }

    pub(crate) fn delete_schema_option(
        &mut self,
        key: &str,
        option: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(schema) = self.document.property_schema_mut(key) {
            schema.options.retain(|o| o.value != option);
            self.recompute_query();
            self.emit_schema_change(key, cx);
            cx.notify();
        }
    }

    pub(crate) fn set_schema_option_color(
        &mut self,
        key: &str,
        option: &str,
        color: u8,
        cx: &mut Context<Self>,
    ) {
        if let Some(schema) = self.document.property_schema_mut(key)
            && let Some(opt) = schema.options.iter_mut().find(|o| o.value == option)
        {
            opt.color = color;
            self.recompute_query();
            self.emit_schema_change(key, cx);
            cx.notify();
        }
    }

    pub(crate) fn rename_schema_option(
        &mut self,
        path: &str,
        key: &str,
        old_val: &str,
        new_val: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = new_val.trim();
        if !trimmed.is_empty()
            && trimmed != old_val
            && let Some(schema) = self.document.property_schema_mut(key)
        {
            let dup = schema
                .options
                .iter()
                .any(|o| o.value != old_val && o.value.eq_ignore_ascii_case(trimmed));
            if !dup {
                if let Some(opt) = schema.options.iter_mut().find(|o| o.value == old_val) {
                    opt.value = trimmed.to_owned();
                }
                if let Some(row) = self.rows.iter().find(|r| r.path == path)
                    && let Some(cur) = row.properties.get(key)
                {
                    match cur {
                        CellValue::Text(s) if s == old_val => {
                            cx.emit(DatabaseEvent::SetProperty {
                                path: path.to_owned(),
                                key: key.to_owned(),
                                value: CellValue::Text(trimmed.to_owned()),
                            });
                        }
                        CellValue::List(items) if items.iter().any(|x| x == old_val) => {
                            let next: Vec<String> = items
                                .iter()
                                .map(|x| {
                                    if x == old_val {
                                        trimmed.to_owned()
                                    } else {
                                        x.clone()
                                    }
                                })
                                .collect();
                            cx.emit(DatabaseEvent::SetProperty {
                                path: path.to_owned(),
                                key: key.to_owned(),
                                value: CellValue::List(next),
                            });
                        }
                        _ => {}
                    }
                }
                self.recompute_query();
                self.emit_schema_change(key, cx);
            }
        }
        if let ActiveOverlay::SelectEditor {
            editing_option, ..
        } = &mut self.overlay
        {
            *editing_option = None;
        }
        self.option_search_input
            .update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    pub(crate) fn rename_property_label(
        &mut self,
        key: &str,
        new_label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = new_label.trim();
        if let Some(schema) = self.document.property_schema_mut(key) {
            schema.label = if trimmed.is_empty() || trimmed == schema.key {
                None
            } else {
                Some(trimmed.to_owned())
            };
            self.recompute_query();
            self.emit_schema_change(key, cx);
        }
        self.close_overlay(Some(window), cx);
    }

    pub(crate) fn move_column_relative(
        &mut self,
        col: &ColumnKey,
        delta: isize,
        cx: &mut Context<Self>,
    ) {
        let Some(table) = self.current_view_mut().table_config_mut() else {
            return;
        };
        let cols = &mut table.columns;
        let Some(idx) = cols.iter().position(|c| &c.key == col) else {
            return;
        };
        if idx == 0 {
            return;
        }
        let target = (idx as isize + delta).clamp(1, cols.len().saturating_sub(1) as isize) as usize;
        if target != idx {
            cols.swap(idx, target);
            self.emit_document_change(cx);
            cx.notify();
        }
    }

    pub(crate) fn set_single_sort(
        &mut self,
        col: ColumnKey,
        descending: bool,
        cx: &mut Context<Self>,
    ) {
        self.current_view_mut().sorts = vec![model::SortRule {
            column: col,
            descending,
        }];
        self.recompute_query();
        self.emit_document_change(cx);
        self.close_overlay(None, cx);
    }

    pub(crate) fn open_add_files_overlay(
        &mut self,
        trigger_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_if_same_overlay(
            trigger_key,
            |o| *o == ActiveOverlay::AddFiles,
            Some(window),
            cx,
        ) {
            return;
        }
        self.file_picker_selected.clear();
        self.file_picker_folder_filter = None;
        self.file_picker_kind_filters.clear();
        self.file_picker_tag_filters.clear();
        self.file_picker_search_input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        self.open_anchored_overlay(trigger_key, true, false, ActiveOverlay::AddFiles, cx);
    }

    pub(crate) fn add_tracked_files<I, S>(&mut self, paths: I, cx: &mut Context<Self>) -> usize
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        if !self.document.source.is_manual() {
            return 0;
        }
        let added = self.document.source.add_files(paths);
        if added > 0 {
            self.document
                .sync_discovered_properties_with_project(&self.rows, &self.project_schemas);
            self.recompute_query();
            self.emit_document_change(cx);
            cx.notify();
        }
        added
    }

    pub(crate) fn remove_tracked_files(&mut self, paths: &[String], cx: &mut Context<Self>) -> usize {
        if !self.document.source.is_manual() {
            return 0;
        }
        let removed = self.document.source.remove_files(paths);
        if removed > 0 {
            for path in paths {
                self.selected_rows.remove(path);
                if let Some(table) = self.table_opt_mut()
                    && table
                        .selected_cell
                        .as_ref()
                        .is_some_and(|(p, _, _)| p == path)
                {
                    table.selected_cell = None;
                }
                if let Some(board) = self.board_opt_mut()
                    && board
                        .focused_card
                        .as_ref()
                        .is_some_and(|(p, _)| p == path)
                {
                    board.focused_card = None;
                }
            }
            self.recompute_query();
            self.emit_document_change(cx);
            cx.notify();
        }
        removed
    }

    pub(crate) fn set_source_mode(&mut self, mode: model::BaseSourceMode, cx: &mut Context<Self>) {
        if self.document.source.mode == mode {
            return;
        }
        self.document.source.mode = mode;
        self.selected_rows.clear();
        self.selection_anchor = None;
        self.document
            .sync_discovered_properties_with_project(&self.rows, &self.project_schemas);
        self.recompute_query();
        self.emit_document_change(cx);
        cx.notify();
    }

    pub(crate) fn convert_auto_to_manual(&mut self, cx: &mut Context<Self>) {
        let captured: Vec<String> = self
            .matched_rows
            .row_indices
            .iter()
            .filter_map(|&idx| self.rows.get(idx).map(|row| row.path.clone()))
            .collect();
        self.document.source.mode = model::BaseSourceMode::Manual;
        self.document.source.set_files(captured);
        self.selected_rows.clear();
        self.selection_anchor = None;
        self.document
            .sync_discovered_properties_with_project(&self.rows, &self.project_schemas);
        self.recompute_query();
        self.emit_document_change(cx);
        cx.notify();
    }

    pub(crate) fn set_source_folder(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        let normalized = folder
            .map(|f| f.trim().trim_matches(['/', '\\']).replace('\\', "/"))
            .filter(|f| !f.is_empty());
        if self.document.source.folder == normalized && self.document.source.mode.is_auto() {
            return;
        }
        self.document.source.mode = model::BaseSourceMode::Auto;
        self.document.source.folder = normalized;
        self.selected_rows.clear();
        self.selection_anchor = None;
        self.document
            .sync_discovered_properties_with_project(&self.rows, &self.project_schemas);
        self.recompute_query();
        self.emit_document_change(cx);
        cx.notify();
    }

    pub(crate) fn toggle_include_subfolders(&mut self, cx: &mut Context<Self>) {
        self.document.source.include_subfolders = !self.document.source.include_subfolders;
        self.document
            .sync_discovered_properties_with_project(&self.rows, &self.project_schemas);
        self.recompute_query();
        self.emit_document_change(cx);
        cx.notify();
    }

    pub(crate) fn open_new_note_overlay(
        &mut self,
        trigger_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_if_same_overlay(
            trigger_key,
            |o| *o == ActiveOverlay::NewNote,
            Some(window),
            cx,
        ) {
            return;
        }
        self.new_note_active = false;
        self.new_note_group = None;
        let default_folder = match &self.mode {
            PaneMode::Instant { default_folder, .. } => default_folder.clone(),
            PaneMode::File(_) => self.document.source.folder.clone(),
        }
        .unwrap_or_default();
        self.new_file_folder_input.update(cx, |input, cx| {
            input.set_value(default_folder, window, cx);
        });
        self.new_note_input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        let view_h = self.view_state.viewport_size().height;
        let above = view_h > px(0.)
            && self
                .anchors
                .borrow()
                .get(trigger_key)
                .is_some_and(|b| b.bottom() + px(260.) > view_h);
        self.open_anchored_overlay(trigger_key, true, above, ActiveOverlay::NewNote, cx);
    }

    pub(crate) fn submit_new_note(&mut self, title: String, cx: &mut Context<Self>) {
        let from_overlay = matches!(self.overlay, ActiveOverlay::NewNote);
        self.new_note_active = false;
        let group_val = self.new_note_group.take();
        if let Some(board) = self.board_opt_mut() {
            board.inline_new_lane = None;
        }
        if title.trim().is_empty() {
            cx.notify();
            return;
        }
        let view = self.current_view().clone();
        let properties = default_properties_for_new_row(
            &self.document,
            &view,
            group_val.as_deref(),
        );
        let folder = if from_overlay {
            let typed = self
                .new_file_folder_input
                .read(cx)
                .value()
                .trim()
                .trim_matches(['/', '\\'])
                .replace('\\', "/");
            (!typed.is_empty()).then_some(typed)
        } else {
            match &self.mode {
                PaneMode::Instant { default_folder, .. } => default_folder.clone(),
                PaneMode::File(_) => self.document.source.folder.clone(),
            }
        };
        let ext = if from_overlay {
            self.new_file_ext.to_owned()
        } else {
            "md".to_owned()
        };
        let open_in_reading_pane = if from_overlay {
            self.new_file_open_preview
        } else {
            false
        };
        cx.emit(DatabaseEvent::CreateFile {
            folder,
            title,
            ext,
            properties,
            open_in_reading_pane,
        });
        cx.notify();
    }

    pub(crate) fn toggle_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_open {
            self.close_find_bar(false, window, cx);
        } else {
            self.find_open = true;
            self.search_input.update(cx, |input, cx| {
                input.focus(window, cx);
            });
            cx.notify();
        }
    }

    pub(crate) fn close_find_bar(
        &mut self,
        clear_query: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.find_open = false;
        if clear_query && !self.search_query.is_empty() {
            self.search_query.clear();
            self.search_input.update(cx, |input, cx| {
                input.set_value(String::new(), window, cx);
            });
            self.recompute_query();
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn move_selection(
        &mut self,
        d_row: isize,
        d_col: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let flat_rows = self.visible_rows_flat();
        let cols = self.visible_table_columns();
        if flat_rows.is_empty() || cols.is_empty() {
            return;
        }
        let (cur_r, cur_c) = if let Some((path, col, group)) = &self.table().selected_cell {
            let r = flat_rows
                .iter()
                .position(|&(idx, key)| self.rows[idx].path == *path && key == group.as_ref())
                .unwrap_or(0);
            let c = cols.iter().position(|c| &c.key == col).unwrap_or(0);
            (r as isize, c as isize)
        } else {
            (0, 0)
        };
        let next_r = (cur_r + d_row).clamp(0, flat_rows.len() as isize - 1) as usize;
        let next_c = (cur_c + d_col).clamp(0, cols.len() as isize - 1) as usize;
        let (next_idx, next_group) = flat_rows[next_r];
        let next_path = self.rows[next_idx].path.clone();
        let next_group = SharedString::from(next_group.to_owned());
        let next_col = cols[next_c].key.clone();
        self.reveal_column(next_c);
        self.reveal_row(next_r, DbType::from_cx(cx));
        self.select_cell(next_path, next_col, next_group, window, cx);
    }

    pub(super) fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = ev.keystroke.key.as_str();
        let table_editing = self.table_opt().is_some_and(|t| t.editing_cell.is_some());

        if (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform) && key == "f" {
            cx.stop_propagation();
            self.find_open = true;
            self.search_input.update(cx, |input, cx| {
                input.focus(window, cx);
            });
            cx.notify();
            return;
        }

        if (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
            && key == "a"
            && !table_editing
            && self.overlay == ActiveOverlay::None
            && !self.new_note_active
            && !self.find_open
        {
            cx.stop_propagation();
            self.toggle_select_all_visible(cx);
            return;
        }

        if table_editing && key == "tab" {
            cx.stop_propagation();
            let val = self.cell_input.read(cx).value().to_string();
            self.commit_cell_edit(val, false, window, cx);
            let d = if ev.keystroke.modifiers.shift { -1 } else { 1 };
            self.move_selection(0, d, window, cx);
            return;
        }

        if key == "escape" {
            if self.table_opt().is_some() && self.cancel_column_drag(cx) {
                cx.stop_propagation();
                return;
            }
            if self.board_opt().is_some() && self.cancel_board_card_drag(cx) {
                cx.stop_propagation();
                return;
            }
            if let Some(table) = self.table_opt_mut()
                && table.editing_cell.is_some()
            {
                table.editing_cell = None;
                self.focus_handle.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.dropdown.is_some() {
                self.close_dropdown(cx);
                cx.stop_propagation();
                return;
            }
            if self.overlay != ActiveOverlay::None {
                self.close_overlay(Some(window), cx);
                cx.stop_propagation();
                return;
            }
            if self.new_note_active
                || self
                    .board_opt()
                    .is_some_and(|b| b.inline_new_lane.is_some())
            {
                self.cancel_inline_board_new_card(Some(window), cx);
                cx.stop_propagation();
                return;
            }
            if self.find_open {
                self.close_find_bar(false, window, cx);
                cx.stop_propagation();
                return;
            }
            if !self.selected_rows.is_empty() {
                self.clear_row_selection(cx);
                cx.stop_propagation();
                return;
            }
            if let Some(table) = self.table_opt_mut()
                && table.selected_cell.take().is_some()
            {
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if let Some(board) = self.board_opt_mut()
                && board.focused_card.take().is_some()
            {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        if table_editing || self.overlay != ActiveOverlay::None || self.new_note_active {
            return;
        }

        // Board-mode keyboard shortcuts
        if let Some(focused) = self.board_opt().and_then(|b| b.focused_card.clone()) {
            match key {
                "delete" => {
                    cx.stop_propagation();
                    let paths = if !self.selected_rows.is_empty() {
                        self.selected_paths_in_order()
                    } else {
                        vec![focused.0]
                    };
                    cx.emit(DatabaseEvent::DeleteFiles { paths });
                    return;
                }
                "enter" | "space" => {
                    cx.stop_propagation();
                    cx.emit(DatabaseEvent::OpenDocument {
                        path: focused.0,
                        in_reading_pane: true,
                    });
                    return;
                }
                "f2" => {
                    cx.stop_propagation();
                    self.start_renaming_file(
                        &focused.0,
                        SharedString::from(focused.1.as_protocol_str().to_owned()),
                        window,
                        cx,
                    );
                    return;
                }
                _ => return,
            }
        } else if self.table_opt().is_none() {
            if key == "delete" && !self.selected_rows.is_empty() {
                cx.stop_propagation();
                let paths = self.selected_paths_in_order();
                cx.emit(DatabaseEvent::DeleteFiles { paths });
            }
            return;
        }

        match key {
            "up" => {
                cx.stop_propagation();
                self.move_selection(-1, 0, window, cx);
            }
            "down" => {
                cx.stop_propagation();
                self.move_selection(1, 0, window, cx);
            }
            "left" => {
                cx.stop_propagation();
                self.move_selection(0, -1, window, cx);
            }
            "right" => {
                cx.stop_propagation();
                self.move_selection(0, 1, window, cx);
            }
            "tab" => {
                cx.stop_propagation();
                let d = if ev.keystroke.modifiers.shift { -1 } else { 1 };
                self.move_selection(0, d, window, cx);
            }
            "backspace" | "delete" => {
                if key == "delete" && !self.selected_rows.is_empty() {
                    cx.stop_propagation();
                    let paths = self.selected_paths_in_order();
                    cx.emit(DatabaseEvent::DeleteFiles { paths });
                    return;
                }
                if let Some((path, col, _)) = self.table().selected_cell.clone() {
                    cx.stop_propagation();
                    match &col {
                        ColumnKey::BuiltIn(BuiltInColumn::Title) if key == "delete" => {
                            cx.emit(DatabaseEvent::DeleteFiles { paths: vec![path] });
                        }
                        ColumnKey::Property(prop_key) => {
                            cx.emit(DatabaseEvent::SetProperty {
                                path,
                                key: prop_key.clone(),
                                value: CellValue::Empty,
                            });
                        }
                        ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                            cx.emit(DatabaseEvent::UpdateTags {
                                path,
                                next_tags: Vec::new(),
                            });
                        }
                        _ => {}
                    }
                }
            }
            "enter" | "f2" => {
                if let Some((path, col, group)) = self.table().selected_cell.clone() {
                    cx.stop_propagation();
                    let ty = self.document.column_type(&col);
                    let trigger_key = self.cell_anchor_key(&path, &col, group.as_ref());
                    match &col {
                        ColumnKey::BuiltIn(BuiltInColumn::Title) => {
                            if key == "f2" {
                                self.start_renaming_file(&path, group, window, cx);
                            } else {
                                cx.emit(DatabaseEvent::OpenDocument {
                                    path,
                                    in_reading_pane: true,
                                });
                            }
                        }
                        ColumnKey::BuiltIn(BuiltInColumn::Folder) => {
                            self.open_folder_editor(vec![path], &trigger_key, false, window, cx);
                        }
                        ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                            self.open_tags_editor(vec![path], &trigger_key, false, window, cx);
                        }
                        ColumnKey::Property(prop_key) => match ty {
                            PropertyType::Bool => {
                                let cur = self
                                    .rows
                                    .iter()
                                    .find(|r| r.path == path)
                                    .is_some_and(|r| {
                                        matches!(
                                            r.cell_value(&col, Some(ty)),
                                            CellValue::Bool(true)
                                        )
                                    });
                                cx.emit(DatabaseEvent::SetProperty {
                                    path,
                                    key: prop_key.clone(),
                                    value: CellValue::Bool(!cur),
                                });
                            }
                            PropertyType::Select => {
                                self.open_select_editor(
                                    &path, prop_key, false, &trigger_key, window, cx,
                                );
                            }
                            PropertyType::MultiSelect => {
                                self.open_select_editor(
                                    &path, prop_key, true, &trigger_key, window, cx,
                                );
                            }
                            PropertyType::Date => {
                                self.open_date_editor(&path, prop_key, &trigger_key, window, cx);
                            }
                            PropertyType::Text | PropertyType::Number | PropertyType::Url => {
                                self.start_editing_cell(&path, &col, window, cx);
                            }
                        },
                        _ => {}
                    }
                }
            }
            "space" => {
                if let Some((path, col, _)) = self.table().selected_cell.clone() {
                    cx.stop_propagation();
                    let ty = self.document.column_type(&col);
                    if let ColumnKey::Property(prop_key) = &col
                        && ty == PropertyType::Bool
                    {
                        let cur = self.rows.iter().find(|r| r.path == path).is_some_and(|r| {
                            matches!(r.cell_value(&col, Some(ty)), CellValue::Bool(true))
                        });
                        cx.emit(DatabaseEvent::SetProperty {
                            path,
                            key: prop_key.clone(),
                            value: CellValue::Bool(!cur),
                        });
                    } else {
                        cx.emit(DatabaseEvent::OpenDocument {
                            path,
                            in_reading_pane: true,
                        });
                    }
                }
            }
            _ => {
                if !ev.keystroke.modifiers.control
                    && !ev.keystroke.modifiers.alt
                    && !ev.keystroke.modifiers.platform
                    && let Some(ch) = ev.keystroke.key_char.as_deref()
                    && !ch.is_empty()
                    && !ch.chars().all(char::is_control)
                    && let Some((path, col, _)) = self.table().selected_cell.clone()
                {
                    let ty = self.document.column_type(&col);
                    if matches!(col, ColumnKey::Property(_))
                        && matches!(
                            ty,
                            PropertyType::Text | PropertyType::Number | PropertyType::Url
                        )
                    {
                        cx.stop_propagation();
                        self.start_editing_cell_with_initial(
                            &path,
                            &col,
                            Some(ch.to_owned()),
                            window,
                            cx,
                        );
                    }
                }
            }
        }
    }
}
