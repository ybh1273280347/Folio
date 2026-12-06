//! GPUI database pane (`.base` file tabs and instant workspace/folder views).

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use chrono::{Datelike, Local, NaiveDate};
use gpui::{
    Anchor, Bounds, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, Pixels,
    Point, Render, ScrollHandle, Size, Window, canvas, point,
};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        Theme as ComponentTheme,
        input::{InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    model::{
        BaseDocument, BuiltInColumn, CellValue, ColumnKey, DocumentRow, FilterValue,
        PropertyType, RowHeight,
    },
    query::{QueryResult, default_properties_for_new_row, execute_query},
};
use crate::{
    i18n::database as i18n_db,
    markdown::frontmatter::FrontMatterValue,
    tags::Snapshot as TagSnapshot,
    theme::palette as active_palette,
    ui::popover_enter,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct DbType {
    pub title: f32,
    pub body: f32,
    pub header: f32,
    pub meta: f32,
    pub pill: f32,
    pub header_h: f32,
    pub footer_h: f32,
    pub group_h: f32,
    pub ui_size: f32,
}

impl DbType {
    pub fn from_cx(cx: &App) -> Self {
        let ui_size = f32::from(ComponentTheme::global(cx).font_size).clamp(12.0, 20.0);
        Self {
            title: (ui_size + 5.0).max(18.0),
            body: ui_size,
            header: (ui_size - 1.0).max(11.5),
            meta: (ui_size - 1.5).max(11.0),
            pill: (ui_size - 1.5).max(11.0),
            header_h: (ui_size * 2.45).max(34.0),
            footer_h: (ui_size * 2.25).max(31.0),
            group_h: (ui_size * 2.45).max(34.0),
            ui_size,
        }
    }

    pub fn row_h(self, height: RowHeight) -> f32 {
        match height {
            RowHeight::Compact => (self.ui_size * 2.25).max(32.0),
            RowHeight::Standard => (self.ui_size * 2.65).max(38.0),
            RowHeight::Comfortable => (self.ui_size * 3.25).max(46.0),
        }
    }
}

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
    RowHeight,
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
    pub(crate) find_open: bool,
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
    pub(crate) col_resize_hover: Option<ColumnKey>,
    pub(crate) hscroll_drag: Option<(f32, f32, f32, f32)>,
    pub(crate) overlay: ActiveOverlay,
    pub(crate) overlay_anchor: Option<(Point<Pixels>, Anchor)>,
    pub(crate) overlay_trigger_key: Option<SharedString>,
    pub(crate) overlay_seq: usize,
    pub(crate) anchors: Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
    pub(crate) viewport_size: Rc<Cell<Size<Pixels>>>,
    pub(crate) pane_width: Rc<Cell<f32>>,
    pub(crate) last_measured_view_w: f32,
    pub(crate) last_measured_pane_w: f32,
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
        cx.subscribe(&option_search_input, |_, _, event: &InputEvent, cx| {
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
                this.close_overlay(None, cx);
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
                this.close_overlay(None, cx);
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
            find_open: false,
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
            col_resize_hover: None,
            hscroll_drag: None,
            overlay: ActiveOverlay::None,
            overlay_anchor: None,
            overlay_trigger_key: None,
            overlay_seq: 0,
            anchors: Rc::new(RefCell::new(HashMap::new())),
            viewport_size: Rc::new(Cell::new(Size::default())),
            pane_width: Rc::new(Cell::new(0.0)),
            last_measured_view_w: 0.0,
            last_measured_pane_w: 0.0,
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
        self.overlay_anchor = None;
        self.overlay_trigger_key = None;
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
        self.date_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_DATE.get(), window, cx);
        });
        self.new_note_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_NOTE_TITLE.get(), window, cx);
        });
        cx.notify();
    }

    pub(crate) fn anchor_marker(&self, key: impl Into<SharedString>) -> AnyElement {
        let record = self.anchors.clone();
        let key: SharedString = key.into();
        canvas(
            move |bounds, _, _| {
                record.borrow_mut().insert(key.clone(), bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    pub(crate) fn toggle_anchored_overlay(
        &mut self,
        trigger_key: &str,
        align_right: bool,
        next: ActiveOverlay,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != ActiveOverlay::None
            && self.overlay_trigger_key.as_deref() == Some(trigger_key)
        {
            self.close_overlay(None, cx);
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
        cx.notify();
    }

    pub(crate) fn close_overlay(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.overlay = ActiveOverlay::None;
        self.overlay_anchor = None;
        self.overlay_trigger_key = None;
        self.filter_editing_idx = None;
        if let Some(window) = window {
            self.focus_handle.focus(window, cx);
        }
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

    pub(crate) fn cell_anchor_key(path: &str, col: &ColumnKey) -> String {
        format!("cell:{path}:{}", col.as_str())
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
        trigger_key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resolved_key = trigger_key
            .unwrap_or_else(|| Self::cell_anchor_key(path, &ColumnKey::Property(key.to_owned())));
        self.option_search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_OPTION_SEARCH.get(), window, cx);
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        self.open_anchored_overlay(
            &resolved_key,
            false,
            false,
            ActiveOverlay::SelectEditor {
                path: path.to_owned(),
                key: key.to_owned(),
                multi,
            },
            cx,
        );
    }

    pub(crate) fn open_tags_editor(
        &mut self,
        path: &str,
        trigger_key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resolved_key = trigger_key
            .unwrap_or_else(|| Self::cell_anchor_key(path, &ColumnKey::BuiltIn(BuiltInColumn::Tags)));
        self.option_search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_TAG_SEARCH.get(), window, cx);
            input.set_value(String::new(), window, cx);
            input.focus(window, cx);
        });
        self.open_anchored_overlay(
            &resolved_key,
            false,
            false,
            ActiveOverlay::TagsEditor {
                path: path.to_owned(),
            },
            cx,
        );
    }

    pub(crate) fn open_date_editor(
        &mut self,
        path: &str,
        key: &str,
        trigger_key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resolved_key = trigger_key
            .unwrap_or_else(|| Self::cell_anchor_key(path, &ColumnKey::Property(key.to_owned())));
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
            &resolved_key,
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        self.close_overlay(None, cx);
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
        self.reveal_column(next_c);
        self.select_cell(next_path, next_col, window, cx);
    }

    fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = ev.keystroke.key.as_str();
        if (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform) && key == "f" {
            cx.stop_propagation();
            self.find_open = true;
            self.search_input.update(cx, |input, cx| {
                input.focus(window, cx);
            });
            cx.notify();
            return;
        }

        if key == "escape" {
            if self.editing_cell.is_some() {
                self.editing_cell = None;
                self.focus_handle.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.overlay != ActiveOverlay::None {
                self.close_overlay(Some(window), cx);
                cx.stop_propagation();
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
            if self.find_open {
                self.close_find_bar(false, window, cx);
                cx.stop_propagation();
                return;
            }
            if self.selected_cell.take().is_some() {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        if self.editing_cell.is_some() || self.overlay != ActiveOverlay::None || self.new_note_active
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
                            self.open_tags_editor(&path, None, window, cx);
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
                                self.open_select_editor(&path, prop_key, false, None, window, cx);
                            }
                            PropertyType::MultiSelect => {
                                self.open_select_editor(&path, prop_key, true, None, window, cx);
                            }
                            PropertyType::Date => {
                                self.open_date_editor(&path, prop_key, None, window, cx);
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

    fn document_title(&self) -> String {
        match &self.mode {
            PaneMode::File(path) => path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| i18n_db::TAB_TITLE.get())
                .to_owned(),
            PaneMode::Instant { scope_label, .. } => scope_label.clone(),
        }
    }
}

impl Render for DatabasePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let ui_font = ComponentTheme::global(cx).font_family.clone();
        let bg = gpui_kit::rgb(palette.surface);
        let header_surface = palette.paper_header();
        let subtle_border = palette.subtle_border();
        let divider = palette.divider();
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let hover_bg = palette.paper_hover();

        if let Some(error) = &self.parse_error {
            return div()
                .size_full()
                .font_family(ui_font)
                .bg(bg)
                .p_6()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .max_w(px(520.))
                        .p_4()
                        .rounded(px(10.))
                        .bg(header_surface)
                        .border_1()
                        .border_color(palette.card_border())
                        .shadow(palette.card_shadow())
                        .text_size(px(db_type.body))
                        .text_color(text_color)
                        .child(format!("{}{error}", i18n_db::PARSE_ERROR_PREFIX.get())),
                )
                .into_any_element();
        }

        let measured_pane_w = self.pane_width.get();
        let compact = measured_pane_w > 1.0 && measured_pane_w < 680.0;
        let ultra_compact = measured_pane_w > 1.0 && measured_pane_w < 430.0;
        let h_pad = if ultra_compact { px(10.) } else { px(16.) };

        let active_view = self.document.active_view().clone();
        let hidden_count = active_view.columns.iter().filter(|c| c.hidden).count();
        let filter_count = active_view.filters.conditions.len();
        let sort_count = active_view.sorts.len();
        let has_group = active_view.group_by.is_some();
        let has_custom_height = active_view.row_height != RowHeight::Standard;

        // 1. Folio Page Header
        let is_instant = matches!(self.mode, PaneMode::Instant { .. });
        let header_title = self.document_title();
        let count_text = i18n_db::doc_count_label(
            self.query_result.filtered_rows,
            self.query_result.total_rows,
        );

        let save_base_btn = if let PaneMode::Instant {
            scope_label,
            default_folder,
            ..
        } = &self.mode
        {
            let suggested_name = scope_label.clone();
            let folder = default_folder.clone();
            let json = self.document.to_json().unwrap_or_default();
            Some(
                div()
                    .id("save-instant-base")
                    .h(px(26.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .bg(palette.paper_surface())
                    .border_1()
                    .border_color(palette.paper_border())
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .text_size(px(db_type.meta))
                    .font_medium()
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DatabaseEvent::SaveInstantAsBase {
                            suggested_name: suggested_name.clone(),
                            folder: folder.clone(),
                            json: json.clone(),
                        });
                    }))
                    .child(
                        crate::ui::icon(IconName::Table2)
                            .size(px(12.5))
                            .text_color(accent),
                    )
                    .when(!ultra_compact, |d| d.child(i18n_db::BTN_SAVE_AS_BASE.get()))
                    .tooltip(|w, cx| crate::ui::tooltip(i18n_db::BTN_SAVE_AS_BASE.get(), w, cx)),
            )
        } else {
            None
        };

        let header_bar = div()
            .w_full()
            .flex_shrink_0()
            .px(h_pad)
            .pt(px(12.))
            .pb(px(8.))
            .bg(header_surface)
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size(px(28.))
                            .flex_shrink_0()
                            .rounded(px(7.))
                            .bg(palette.accent_alpha(0.11))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                crate::ui::icon(if is_instant {
                                    IconName::Folder
                                } else {
                                    IconName::Table2
                                })
                                .size(px(14.5))
                                .text_color(accent),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(db_type.title))
                                    .font_semibold()
                                    .text_color(text_color)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(header_title),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .h(px(20.))
                                    .px(px(7.))
                                    .rounded_full()
                                    .bg(palette.paper_surface())
                                    .border_1()
                                    .border_color(subtle_border)
                                    .flex()
                                    .items_center()
                                    .text_size(px(db_type.meta))
                                    .text_color(muted)
                                    .child(count_text),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when_some(save_base_btn, |d, btn| d.child(btn))
                    .child(
                        crate::ui::control_sized("db-refresh", IconName::RefreshCw, 26., 13.5)
                            .tooltip(|w, cx| crate::ui::tooltip(i18n_db::BTN_REFRESH.get(), w, cx))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(DatabaseEvent::RequestRefresh);
                            })),
                    ),
            );

        // 2. Responsive Single-Line Toolbar
        let tool_btn = |id: &'static str,
                        icon_name: IconName,
                        label_text: &'static str,
                        active: bool,
                        badge: Option<usize>,
                        overlay_kind: ActiveOverlay,
                        cx: &mut Context<Self>| {
            let open_here = self.overlay != ActiveOverlay::None
                && self.overlay_trigger_key.as_deref() == Some(id);
            let highlighted = active || open_here;
            let text_fg = if highlighted { accent } else { muted };
            div()
                .id(id)
                .relative()
                .h(px(26.))
                .px(if compact { px(7.) } else { px(8.) })
                .rounded(px(6.))
                .flex()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .text_size(px(db_type.header))
                .when(highlighted, |d| d.bg(palette.accent_alpha(0.11)).font_medium())
                .when(!highlighted, |d| {
                    d.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)).text_color(text_color))
                })
                .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                .text_color(text_fg)
                .child(self.anchor_marker(id))
                .child(crate::ui::icon(icon_name).size(px(13.)).text_color(text_fg))
                .when(!compact, |d| d.child(label_text))
                .when_some(badge.filter(|&n| n > 0), |d, n| {
                    d.child(
                        div()
                            .h(px(15.))
                            .min_w(px(15.))
                            .px(px(4.))
                            .rounded_full()
                            .bg(palette.accent_alpha(0.16))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.5))
                            .font_medium()
                            .text_color(accent)
                            .child(format!("{n}")),
                    )
                })
                .tooltip(move |w, cx| crate::ui::tooltip(label_text, w, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_anchored_overlay(id, true, overlay_kind.clone(), cx);
                }))
        };

        let find_active = self.find_open || !self.search_query.is_empty();
        let toolbar = div()
            .w_full()
            .h(px(38.))
            .flex_shrink_0()
            .px(h_pad)
            .bg(header_surface)
            .border_b_1()
            .border_color(subtle_border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .id("db-btn-new-note")
                    .h(px(26.))
                    .px(if ultra_compact { px(8.) } else { px(10.) })
                    .rounded(px(6.))
                    .bg(palette.accent_alpha(0.11))
                    .border_1()
                    .border_color(palette.accent_alpha(0.18))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .cursor_pointer()
                    .text_size(px(db_type.header))
                    .font_medium()
                    .text_color(accent)
                    .hover(move |s| s.bg(palette.accent_alpha(0.17)))
                    .active(move |s| s.bg(palette.accent_alpha(0.22)))
                    .child(crate::ui::icon(IconName::Plus).size(px(13.)).text_color(accent))
                    .when(!ultra_compact, |d| d.child(i18n_db::BTN_NEW_NOTE.get()))
                    .tooltip(|w, cx| crate::ui::tooltip(i18n_db::BTN_NEW_NOTE.get(), w, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.start_new_note_inline(window, cx);
                    })),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .child(tool_btn(
                        "db-btn-columns",
                        IconName::Columns2,
                        i18n_db::BTN_COLUMNS.get(),
                        hidden_count > 0,
                        Some(hidden_count),
                        ActiveOverlay::Columns,
                        cx,
                    ))
                    .child(tool_btn(
                        "db-btn-filter",
                        IconName::SlidersHorizontal,
                        i18n_db::BTN_FILTER.get(),
                        filter_count > 0,
                        Some(filter_count),
                        ActiveOverlay::Filter,
                        cx,
                    ))
                    .child(tool_btn(
                        "db-btn-group",
                        IconName::ListTree,
                        i18n_db::BTN_GROUP.get(),
                        has_group,
                        None,
                        ActiveOverlay::Group,
                        cx,
                    ))
                    .child(tool_btn(
                        "db-btn-sort",
                        IconName::ArrowDown,
                        i18n_db::BTN_SORT.get(),
                        sort_count > 0,
                        Some(sort_count),
                        ActiveOverlay::Sort,
                        cx,
                    ))
                    .child(tool_btn(
                        "db-btn-height",
                        IconName::List,
                        i18n_db::BTN_ROW_HEIGHT.get(),
                        has_custom_height,
                        None,
                        ActiveOverlay::RowHeight,
                        cx,
                    ))
                    .child(div().w(px(1.)).h(px(14.)).mx(px(3.)).bg(divider))
                    .child(
                        div()
                            .id("db-btn-search")
                            .size(px(26.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(find_active, |d| d.bg(palette.accent_alpha(0.11)))
                            .when(!find_active, |d| {
                                d.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                            })
                            .active(move |s| s.bg(gpui_kit::rgb(palette.pressed)))
                            .child(
                                crate::ui::icon(IconName::Search)
                                    .size(px(13.5))
                                    .text_color(if find_active { accent } else { muted }),
                            )
                            .tooltip(|w, cx| {
                                crate::ui::tooltip(i18n_db::BTN_SEARCH_TOOLTIP.get(), w, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.toggle_find_bar(window, cx);
                            })),
                    ),
            );

        // 3. Table Content + Floating Find Bar
        let table_content = self.render_table_view(window, cx);
        let find_bar = self.render_floating_find_bar(db_type, cx);

        // 4. Anchored Popover Overlay
        let overlay = self.render_cell_overlay(window, cx).map(|card| {
            let (pos, corner) = self
                .overlay_anchor
                .unwrap_or((point(px(160.), px(96.)), Anchor::TopLeft));
            deferred(
                anchored()
                    .position(pos)
                    .anchor(corner)
                    .snap_to_window_with_margin(px(8.))
                    .child(popover_enter(
                        div().child(card),
                        ("db-pop-anim", self.overlay_seq),
                        crate::ui::PopoverDirection::Down,
                    )),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY)
            .into_any_element()
        });

        let pane_width_cell = self.pane_width.clone();
        let last_pane_w = self.last_measured_pane_w;
        let weak_pane = cx.weak_entity();
        let measure_root = canvas(
            move |bounds, window, cx| {
                let w = f32::from(bounds.size.width);
                pane_width_cell.set(w);
                if w > 1.0 && (w - last_pane_w).abs() > 1.0 {
                    let weak = weak_pane.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            this.last_measured_pane_w = w;
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();

        div()
            .id("database-pane-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .font_family(ui_font)
            .bg(bg)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(DatabaseEvent::Focus)),
            )
            .child(measure_root)
            .child(header_bar)
            .child(toolbar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(table_content)
                    .when_some(find_bar, |container, bar| container.child(bar)),
            )
            .when_some(overlay, |root, modal| root.child(modal))
            .into_any_element()
    }
}
