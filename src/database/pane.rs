//! GPUI database pane (`.base` file tabs and instant workspace/folder views).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use chrono::{Datelike, Local, NaiveDate};
use gpui::{EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, Render, ScrollHandle, Window};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    model::{
        BaseDocument, BaseView, BuiltInColumn, CellValue, ColumnKey, DocumentRow, FilterValue,
        PropertyType, ViewKind,
    },
    query::{QueryResult, default_properties_for_new_row, execute_query},
};
use crate::{
    i18n::database as i18n_db,
    markdown::frontmatter::FrontMatterValue,
    tags::Snapshot as TagSnapshot,
    theme::palette as active_palette,
    ui::{FolioDropdownMenuExt, FolioMenuItem},
};

#[derive(Clone, Debug)]
pub enum DatabaseEvent {
    BaseJsonChanged(String),
    SaveInstantAsBase {
        suggested_name: String,
        folder: Option<String>,
        json: String,
    },
    InstantDocumentChanged {
        scope_key: String,
        json: String,
    },
    SetProperty {
        path: String,
        key: String,
        value: CellValue,
    },
    UpdateTags {
        path: String,
        next_tags: Vec<String>,
    },
    OpenDocument {
        path: String,
        in_reading_pane: bool,
    },
    CreateNote {
        folder: Option<String>,
        title: String,
        properties: Vec<(String, FrontMatterValue)>,
        open_in_reading_pane: bool,
    },
    RequestRefresh,
    Focus,
    Notice(String),
}

impl EventEmitter<DatabaseEvent> for DatabasePane {}

#[derive(Clone, Debug)]
pub(crate) enum PaneMode {
    File(PathBuf),
    Instant {
        scope_key: String,
        scope_label: String,
        default_folder: Option<String>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ActiveOverlay {
    #[default]
    None,
    Filter,
    Sort,
    Group,
    Columns,
    AddProperty {
        selected_type: PropertyType,
    },
    ColumnMenu(ColumnKey),
    StatMenu(ColumnKey),
    SelectEditor {
        path: String,
        key: String,
        multi: bool,
    },
    TagsEditor {
        path: String,
    },
    DateEditor {
        path: String,
        key: String,
        year: i32,
        month: u32,
    },
    KanbanGroupField,
    KanbanCardFields,
    KanbanAddGroup,
}

pub struct DatabasePane {
    pub(crate) mode: PaneMode,
    pub(crate) document: BaseDocument,
    pub(crate) last_synced_json: String,
    pub(crate) parse_error: Option<String>,
    pub(crate) rows: Arc<Vec<DocumentRow>>,
    pub(crate) tag_snapshot: TagSnapshot,
    pub(crate) query_result: QueryResult,
    pub(crate) search_input: Entity<InputState>,
    pub(crate) search_query: String,
    pub(crate) table_scroll: ScrollHandle,
    pub(crate) hx: f32,
    pub(crate) selected_cell: Option<(String, ColumnKey)>,
    pub(crate) editing_cell: Option<(String, ColumnKey)>,
    pub(crate) cell_input: Entity<InputState>,
    pub(crate) option_search_input: Entity<InputState>,
    pub(crate) date_input: Entity<InputState>,
    pub(crate) prop_name_input: Entity<InputState>,
    pub(crate) filter_value_input: Entity<InputState>,
    pub(crate) filter_editing_idx: Option<usize>,
    pub(crate) new_note_active: bool,
    pub(crate) new_note_group: Option<String>,
    pub(crate) new_note_input: Entity<InputState>,
    pub(crate) col_resize: Option<(ColumnKey, f32, f32)>,
    pub(crate) overlay: ActiveOverlay,
    pub(crate) focus_handle: FocusHandle,
}

impl Focusable for DatabasePane {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DatabasePane {
    pub fn new_file(
        initial_json: &str,
        file_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (document, parse_error) = match BaseDocument::from_json(initial_json) {
            Ok(doc) => (doc, None),
            Err(err) => (BaseDocument::default(), Some(err)),
        };
        let mut pane = Self::build(
            PaneMode::File(file_path),
            document,
            initial_json.to_owned(),
            parse_error,
            window,
            cx,
        );
        pane.recompute_query();
        pane
    }

    pub fn new_instant(
        scope_key: String,
        scope_label: String,
        default_folder: Option<String>,
        doc: BaseDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let json = doc.to_json().unwrap_or_default();
        let mut pane = Self::build(
            PaneMode::Instant {
                scope_key,
                scope_label,
                default_folder,
            },
            doc,
            json,
            None,
            window,
            cx,
        );
        pane.recompute_query();
        pane
    }

    fn build(
        mode: PaneMode,
        document: BaseDocument,
        last_synced_json: String,
        parse_error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::SEARCH_PLACEHOLDER.get())
        });
        cx.subscribe(&search_input, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                this.recompute_query();
                cx.notify();
            }
        })
        .detach();

        let cell_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::PLACEHOLDER_TEXT_EDIT.get())
        });
        cx.subscribe_in(&cell_input, window, |this, state, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => {
                    let val = state.read(cx).value().to_string();
                    this.commit_cell_edit(val, true, window, cx);
                }
                InputEvent::Blur => {
                    if this.editing_cell.is_some() {
                        let val = state.read(cx).value().to_string();
                        this.commit_cell_edit(val, false, window, cx);
                    }
                }
                _ => {}
            }
        })
        .detach();

        let option_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::PLACEHOLDER_OPTION_SEARCH.get())
        });
        cx.subscribe(&option_search_input, |_this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        let date_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::PLACEHOLDER_DATE.get())
        });
        cx.subscribe_in(&date_input, window, |this, state, event: &InputEvent, _window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let ActiveOverlay::DateEditor { path, key, .. } = &this.overlay
            {
                let raw = state.read(cx).value().trim().to_owned();
                let value = if raw.is_empty() {
                    CellValue::Empty
                } else {
                    CellValue::Date(raw)
                };
                cx.emit(DatabaseEvent::SetProperty {
                    path: path.clone(),
                    key: key.clone(),
                    value,
                });
                this.overlay = ActiveOverlay::None;
                cx.notify();
            }
        })
        .detach();

        let prop_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::PLACEHOLDER_PROP_NAME.get())
        });
        cx.subscribe_in(&prop_name_input, window, |this, state, event: &InputEvent, _window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let ActiveOverlay::AddProperty { selected_type } = this.overlay
            {
                let name = state.read(cx).value().trim().to_owned();
                this.add_property_schema(&name, selected_type, cx);
                this.overlay = ActiveOverlay::None;
                cx.notify();
            }
        })
        .detach();

        let filter_value_input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&filter_value_input, window, |this, state, event: &InputEvent, _window, cx| {
            match event {
                InputEvent::Change => {
                    if let Some(idx) = this.filter_editing_idx {
                        let raw = state.read(cx).value().to_string();
                        if let Some(cond) = this
                            .document
                            .active_view_mut()
                            .filters
                            .conditions
                            .get_mut(idx)
                        {
                            cond.value = FilterValue::Text(raw);
                        }
                        this.recompute_query();
                        this.emit_document_change(cx);
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    this.filter_editing_idx = None;
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();

        let new_note_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::PLACEHOLDER_NOTE_TITLE.get())
        });
        cx.subscribe_in(&new_note_input, window, |this, state, event: &InputEvent, _window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && this.new_note_active {
                let title = state.read(cx).value().trim().to_owned();
                this.submit_new_note(title, cx);
            }
        })
        .detach();

        Self {
            mode,
            document,
            last_synced_json,
            parse_error,
            rows: Arc::new(Vec::new()),
            tag_snapshot: TagSnapshot::default(),
            query_result: QueryResult::default(),
            search_input,
            search_query: String::new(),
            table_scroll: ScrollHandle::new(),
            hx: 0.0,
            selected_cell: None,
            editing_cell: None,
            cell_input,
            option_search_input,
            date_input,
            prop_name_input,
            filter_value_input,
            filter_editing_idx: None,
            new_note_active: false,
            new_note_group: None,
            new_note_input,
            col_resize: None,
            overlay: ActiveOverlay::None,
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn set_instant_scope(
        &mut self,
        scope_key: String,
        scope_label: String,
        default_folder: Option<String>,
        doc: BaseDocument,
        cx: &mut Context<Self>,
    ) {
        self.mode = PaneMode::Instant {
            scope_key,
            scope_label,
            default_folder,
        };
        self.last_synced_json = doc.to_json().unwrap_or_default();
        self.document = doc;
        self.parse_error = None;
        self.overlay = ActiveOverlay::None;
        self.editing_cell = None;
        self.selected_cell = None;
        self.document.sync_discovered_properties(&self.rows);
        self.recompute_query();
        cx.notify();
    }

    pub fn set_rows(
        &mut self,
        rows: Arc<Vec<DocumentRow>>,
        tags: TagSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.rows = rows;
        self.tag_snapshot = tags;
        if self.parse_error.is_none() {
            self.document.sync_discovered_properties(&self.rows);
            self.recompute_query();
        }
        cx.notify();
    }

    pub fn sync_json(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.last_synced_json == text {
            return;
        }
        self.last_synced_json = text.to_owned();
        match BaseDocument::from_json(text) {
            Ok(mut doc) => {
                doc.sync_discovered_properties(&self.rows);
                self.document = doc;
                self.parse_error = None;
                self.recompute_query();
            }
            Err(err) => {
                self.parse_error = Some(err);
            }
        }
        cx.notify();
    }

    pub fn file_path(&self) -> Option<&Path> {
        match &self.mode {
            PaneMode::File(path) => Some(path.as_path()),
            PaneMode::Instant { .. } => None,
        }
    }

    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let PaneMode::File(current) = &mut self.mode {
            *current = path;
            cx.notify();
        }
    }

    pub fn document(&self) -> &BaseDocument {
        &self.document
    }

    pub fn is_current_draft(&self, text: &str) -> bool {
        self.last_synced_json == text
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus_handle.focus(window, cx);
    }

    pub fn refresh_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::SEARCH_PLACEHOLDER.get(), window, cx);
        });
        self.cell_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_TEXT_EDIT.get(), window, cx);
        });
        self.prop_name_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_PROP_NAME.get(), window, cx);
        });
        self.new_note_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_NOTE_TITLE.get(), window, cx);
        });
        cx.notify();
    }

    pub(crate) fn recompute_query(&mut self) {
        let view = self.document.active_view().clone();
        self.query_result = execute_query(&self.rows, &self.document, &view, &self.search_query);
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

    pub(crate) fn select_cell(
        &mut self,
        path: String,
        col: ColumnKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_cell = Some((path, col));
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn start_editing_cell(
        &mut self,
        path: &str,
        col: &ColumnKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !col.is_writable() || matches!(col, ColumnKey::BuiltIn(BuiltInColumn::Tags)) {
            return;
        }
        let ty = self.document.column_type(col);
        let initial = self
            .rows
            .iter()
            .find(|r| r.path == path)
            .map(|r| r.cell_value(col, Some(ty)).as_plain_text())
            .unwrap_or_default();
        self.editing_cell = Some((path.to_owned(), col.clone()));
        self.cell_input.update(cx, |input, cx| {
            input.set_value(initial, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn commit_cell_edit(
        &mut self,
        raw: String,
        move_down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, col)) = self.editing_cell.take() else {
            return;
        };
        if let ColumnKey::Property(key) = &col {
            let ty = self.document.column_type(&col);
            let value = CellValue::parse_for_type(&raw, ty);
            cx.emit(DatabaseEvent::SetProperty {
                path: path.clone(),
                key: key.clone(),
                value,
            });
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.option_search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_OPTION_SEARCH.get(), window, cx);
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        self.overlay = ActiveOverlay::SelectEditor {
            path: path.to_owned(),
            key: key.to_owned(),
            multi,
        };
        cx.notify();
    }

    pub(crate) fn open_tags_editor(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.option_search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_TAG_SEARCH.get(), window, cx);
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        self.overlay = ActiveOverlay::TagsEditor {
            path: path.to_owned(),
        };
        cx.notify();
    }

    pub(crate) fn open_date_editor(
        &mut self,
        path: &str,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        self.overlay = ActiveOverlay::DateEditor {
            path: path.to_owned(),
            key: key.to_owned(),
            year: parsed.year(),
            month: parsed.month(),
        };
        cx.notify();
    }

    pub(crate) fn open_add_property_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prop_name_input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        self.overlay = ActiveOverlay::AddProperty {
            selected_type: PropertyType::Text,
        };
        cx.notify();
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
            self.overlay = ActiveOverlay::None;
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
                self.emit_document_change(cx);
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
        self.document.active_view_mut().sorts = vec![super::model::SortRule {
            column: col,
            descending,
        }];
        self.recompute_query();
        self.emit_document_change(cx);
        self.overlay = ActiveOverlay::None;
        cx.notify();
    }

    pub(crate) fn start_new_note_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_note_active = true;
        self.new_note_group = None;
        self.new_note_input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn submit_new_note(&mut self, title: String, cx: &mut Context<Self>) {
        self.new_note_active = false;
        let group_val = self.new_note_group.take();
        if title.trim().is_empty() {
            cx.notify();
            return;
        }
        let view = self.document.active_view().clone();
        let properties = default_properties_for_new_row(
            &self.document,
            &view,
            group_val.as_deref(),
        );
        let folder = match &self.mode {
            PaneMode::Instant { default_folder, .. } => default_folder.clone(),
            PaneMode::File(_) => self.document.source.folder.clone(),
        };
        cx.emit(DatabaseEvent::CreateNote {
            folder,
            title,
            properties,
            open_in_reading_pane: true,
        });
        cx.notify();
    }

    fn move_selection(
        &mut self,
        d_row: isize,
        d_col: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let flat_rows = self.visible_row_indices_flat();
        let cols = self.visible_table_columns();
        if flat_rows.is_empty() || cols.is_empty() {
            return;
        }
        let (cur_r, cur_c) = if let Some((ref path, ref col)) = self.selected_cell {
            let r = flat_rows
                .iter()
                .position(|&idx| self.rows[idx].path == *path)
                .unwrap_or(0);
            let c = cols.iter().position(|c| &c.key == col).unwrap_or(0);
            (r as isize, c as isize)
        } else {
            (0, 0)
        };
        let next_r = (cur_r + d_row).clamp(0, flat_rows.len() as isize - 1) as usize;
        let next_c = (cur_c + d_col).clamp(0, cols.len() as isize - 1) as usize;
        let next_path = self.rows[flat_rows[next_r]].path.clone();
        let next_col = cols[next_c].key.clone();
        self.select_cell(next_path, next_col, window, cx);
    }

    fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = ev.keystroke.key.as_str();
        if key == "escape" {
            if self.editing_cell.is_some() {
                self.editing_cell = None;
                self.focus_handle.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.overlay != ActiveOverlay::None {
                self.overlay = ActiveOverlay::None;
                self.focus_handle.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.new_note_active {
                self.new_note_active = false;
                self.new_note_group = None;
                self.focus_handle.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.selected_cell.take().is_some() {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        if self.editing_cell.is_some()
            || self.overlay != ActiveOverlay::None
            || self.new_note_active
            || self.document.active_view().kind != ViewKind::Table
        {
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
            "enter" | "f2" => {
                if let Some((path, col)) = self.selected_cell.clone() {
                    cx.stop_propagation();
                    let ty = self.document.column_type(&col);
                    match &col {
                        ColumnKey::BuiltIn(BuiltInColumn::Title) => {
                            cx.emit(DatabaseEvent::OpenDocument {
                                path,
                                in_reading_pane: true,
                            });
                        }
                        ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                            self.open_tags_editor(&path, window, cx);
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
                                self.open_select_editor(&path, prop_key, false, window, cx);
                            }
                            PropertyType::MultiSelect => {
                                self.open_select_editor(&path, prop_key, true, window, cx);
                            }
                            PropertyType::Date => {
                                self.open_date_editor(&path, prop_key, window, cx);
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
                if let Some((path, col)) = self.selected_cell.clone() {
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
            _ => {}
        }
    }

    fn add_view(&mut self, kind: ViewKind, cx: &mut Context<Self>) {
        let n = self.document.views.len() + 1;
        let id = format!("view-{n}");
        let view = match kind {
            ViewKind::Table => BaseView::new_table(id.clone(), format!("{} {n}", i18n_db::VIEW_TABLE.get())),
            ViewKind::Kanban => {
                let mut v = BaseView::new_kanban(id.clone(), format!("{} {n}", i18n_db::VIEW_KANBAN.get()));
                v.kanban_group_by = super::model::default_kanban_group_column(&self.document.properties);
                v
            }
        };
        self.document.views.push(view);
        self.document.active_view_id = Some(id);
        self.document.sync_discovered_properties(&self.rows);
        self.recompute_query();
        self.emit_document_change(cx);
        cx.notify();
    }

    fn delete_active_view(&mut self, cx: &mut Context<Self>) {
        if self.document.views.len() <= 1 {
            return;
        }
        let active_id = self.document.active_view().id.clone();
        self.document.views.retain(|v| v.id != active_id);
        self.document.active_view_id = self.document.views.first().map(|v| v.id.clone());
        self.recompute_query();
        self.emit_document_change(cx);
        cx.notify();
    }
}

impl Render for DatabasePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = active_palette();
        let bg = gpui_kit::rgb(palette.surface);
        let panel_bg = gpui_kit::rgb(palette.background);
        let border = gpui_kit::rgb(palette.border);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let active_bg = gpui_kit::rgb(palette.selection);

        if let Some(error) = &self.parse_error {
            return div()
                .size_full()
                .bg(bg)
                .p_6()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .max_w(px(520.))
                        .p_4()
                        .rounded(px(8.))
                        .bg(panel_bg)
                        .border_1()
                        .border_color(border)
                        .text_size(px(13.))
                        .text_color(text_color)
                        .child(format!("{}{error}", i18n_db::PARSE_ERROR_PREFIX.get())),
                )
                .into_any_element();
        }

        let instant_banner = if let PaneMode::Instant {
            scope_label,
            default_folder,
            ..
        } = &self.mode
        {
            let label = scope_label.clone();
            let folder = default_folder.clone();
            let json = self.document.to_json().unwrap_or_default();
            Some(
                div()
                    .px_3()
                    .py_1()
                    .bg(panel_bg)
                    .border_b_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(format!("{}{label}", i18n_db::INSTANT_BANNER_PREFIX.get())),
                    )
                    .child(
                        Button::new("save-instant-base")
                            .ghost()
                            .compact()
                            .with_size(px(13.))
                            .label(i18n_db::BTN_SAVE_AS_BASE.get())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(DatabaseEvent::SaveInstantAsBase {
                                    suggested_name: label.clone(),
                                    folder: folder.clone(),
                                    json: json.clone(),
                                });
                            })),
                    ),
            )
        } else {
            None
        };

        let active_view = self.document.active_view().clone();
        let filter_count = active_view.filters.conditions.len();
        let sort_count = active_view.sorts.len();
        let can_delete_view = self.document.views.len() > 1;
        let entity = cx.entity();

        // View switcher strip
        let mut view_strip = div().flex().items_center().gap_1();
        for (idx, view) in self.document.views.iter().enumerate() {
            let is_active = view.id == active_view.id;
            let vid = view.id.clone();
            let icon_name = match view.kind {
                ViewKind::Table => IconName::Table2,
                ViewKind::Kanban => IconName::LayoutGrid,
            };
            view_strip = view_strip.child(
                div()
                    .id(SharedString::from(format!("db-view-tab-{idx}")))
                    .h(px(26.))
                    .px_2p5()
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .when(is_active, |d| {
                        d.bg(active_bg).font_medium().text_color(text_color)
                    })
                    .when(!is_active, |d| {
                        d.text_color(muted).hover(move |s| s.bg(hover_bg).text_color(text_color))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.document.active_view_id = Some(vid.clone());
                        this.overlay = ActiveOverlay::None;
                        this.recompute_query();
                        this.emit_document_change(cx);
                        cx.notify();
                    }))
                    .child(crate::ui::icon(icon_name).size(px(13.)))
                    .child(view.name.clone()),
            );
        }

        let add_view_app = entity.clone();
        let del_view_app = entity.clone();
        view_strip = view_strip.child(
            Button::new("db-add-view")
                .ghost()
                .compact()
                .with_size(px(12.))
                .label(i18n_db::BTN_ADD_VIEW.get())
                .folio_dropdown_menu(move |menu, _, _| {
                    let add_t = add_view_app.clone();
                    let add_k = add_view_app.clone();
                    let del = del_view_app.clone();
                    let mut menu = menu
                        .min_w(px(164.))
                        .item(
                            FolioMenuItem::new(i18n_db::BTN_ADD_VIEW_TABLE.get())
                                .icon(IconName::Table2)
                                .on_click(move |_, _, cx| {
                                    add_t.update(cx, |this, cx| this.add_view(ViewKind::Table, cx));
                                }),
                        )
                        .item(
                            FolioMenuItem::new(i18n_db::BTN_ADD_VIEW_KANBAN.get())
                                .icon(IconName::LayoutGrid)
                                .on_click(move |_, _, cx| {
                                    add_k.update(cx, |this, cx| this.add_view(ViewKind::Kanban, cx));
                                }),
                        );
                    if can_delete_view {
                        menu = menu.separator().item(
                            FolioMenuItem::new(i18n_db::BTN_DELETE_VIEW.get())
                                .icon(IconName::Trash)
                                .danger()
                                .on_click(move |_, _, cx| {
                                    del.update(cx, |this, cx| this.delete_active_view(cx));
                                }),
                        );
                    }
                    menu
                }),
        );

        let filter_label = if filter_count > 0 {
            format!("{} ({filter_count})", i18n_db::BTN_FILTER.get())
        } else {
            i18n_db::BTN_FILTER.get().to_owned()
        };
        let sort_label = if sort_count > 0 {
            format!("{} ({sort_count})", i18n_db::BTN_SORT.get())
        } else {
            i18n_db::BTN_SORT.get().to_owned()
        };

        let toolbar = div()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(view_strip)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(div().w(px(180.)).child(Input::new(&self.search_input)))
                    .child(
                        Button::new("db-btn-filter")
                            .ghost()
                            .compact()
                            .with_size(px(12.))
                            .when(filter_count > 0, |b| b.bg(active_bg))
                            .label(filter_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::Filter;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("db-btn-sort")
                            .ghost()
                            .compact()
                            .with_size(px(12.))
                            .when(sort_count > 0, |b| b.bg(active_bg))
                            .label(sort_label)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = ActiveOverlay::Sort;
                                cx.notify();
                            })),
                    )
                    .when(active_view.kind == ViewKind::Table, |d| {
                        d.child(
                            Button::new("db-btn-group")
                                .ghost()
                                .compact()
                                .with_size(px(12.))
                                .when(active_view.group_by.is_some(), |b| b.bg(active_bg))
                                .label(i18n_db::BTN_GROUP.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.overlay = ActiveOverlay::Group;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("db-btn-columns")
                                .ghost()
                                .compact()
                                .with_size(px(12.))
                                .label(i18n_db::BTN_COLUMNS.get())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.overlay = ActiveOverlay::Columns;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("db-btn-new-note")
                            .ghost()
                            .compact()
                            .with_size(px(12.))
                            .icon(crate::ui::icon(IconName::Plus).size(px(13.)))
                            .label(i18n_db::BTN_NEW_NOTE.get())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_new_note_inline(window, cx);
                            })),
                    )
                    .child(
                        Button::new("db-refresh")
                            .ghost()
                            .compact()
                            .with_size(px(13.))
                            .icon(crate::ui::icon(IconName::RefreshCw).size(px(13.)))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(DatabaseEvent::RequestRefresh);
                            })),
                    ),
            );

        let content = match active_view.kind {
            ViewKind::Table => self.render_table_view(window, cx),
            ViewKind::Kanban => div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(muted)
                .child(i18n_db::VIEW_KANBAN.get())
                .into_any_element(),
        };

        let overlay = self.render_cell_overlay(window, cx);

        div()
            .id("database-pane-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(bg)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(DatabaseEvent::Focus)),
            )
            .when_some(instant_banner, |root, banner| root.child(banner))
            .child(toolbar)
            .child(content)
            .when_some(overlay, |root, modal| root.child(modal))
            .into_any_element()
    }
}
