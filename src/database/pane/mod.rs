//! GPUI database pane (.base file tabs and instant workspace/folder views).

mod actions;
mod render;
mod types;

pub use types::DatabaseEvent;
pub(crate) use types::{
    ActiveDropdown, ActiveOverlay, ColumnDragState, ColumnDropSettle, DatabaseRowDrag,
    DatabaseRowDragPreview, DbType, DropdownItem, PaneMode,
};

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    Anchor, Bounds, EventEmitter, FocusHandle, Focusable, Pixels, Point, ScrollHandle, Size,
    Window,
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};

use folio_properties::{CellValue, PropertySchema};
use super::{
    model::{BaseDocument, ColumnKey, DocumentRow, FilterValue},
    query::{ColumnQuickFilter, MultiFilterMode, QueryResult},
};
use crate::{i18n::database as i18n_db, tags::Tag};

impl EventEmitter<DatabaseEvent> for DatabasePane {}

pub struct DatabasePane {
    pub(crate) mode: PaneMode,
    pub(crate) document: BaseDocument,
    pub(crate) last_synced_json: String,
    pub(crate) parse_error: Option<String>,
    pub(crate) rows: Arc<Vec<DocumentRow>>,
    pub(crate) rows_current: bool,
    pub(crate) missing_files: Vec<String>,
    pub(crate) project_folders: Vec<String>,
    pub(crate) project_schemas: Vec<PropertySchema>,
    pub(crate) tags: Vec<Tag>,
    pub(crate) tag_create_color: u8,
    pub(crate) tag_manager_creating: bool,
    pub(crate) tag_manager_renaming: Option<String>,
    pub(crate) tag_manager_coloring: Option<String>,
    pub(crate) query_result: QueryResult,
    pub(crate) quick_filters: BTreeMap<ColumnKey, ColumnQuickFilter>,
    pub(crate) quick_filter_multi_modes: BTreeMap<ColumnKey, MultiFilterMode>,
    pub(crate) quick_filter_search: String,
    pub(crate) quick_filter_search_input: Entity<InputState>,
    pub(crate) quick_filter_others_expanded: bool,
    pub(crate) quick_filter_others_fold: Option<crate::ui::FoldClip>,
    pub(crate) quick_filter_text_input: Entity<InputState>,
    pub(crate) quick_filter_min_input: Entity<InputState>,
    pub(crate) quick_filter_max_input: Entity<InputState>,
    pub(crate) title_input: Entity<InputState>,
    pub(crate) search_input: Entity<InputState>,
    pub(crate) search_query: String,
    pub(crate) find_open: bool,
    pub(crate) group_folds: BTreeMap<String, crate::ui::FoldClip>,
    pub(crate) table_scroll: ScrollHandle,
    pub(crate) selected_cell_scroll: ScrollHandle,
    pub(crate) hscroll: super::table_view::TableHScrollHandle,
    // A file can appear in several groups, each with its own focus and editor position.
    pub(crate) selected_cell: Option<(String, ColumnKey, SharedString)>,
    pub(crate) selected_rows: std::collections::BTreeSet<String>,
    pub(crate) selection_anchor: Option<(String, SharedString)>,
    pub(crate) editing_cell: Option<(String, ColumnKey)>,
    pub(crate) cell_input: Entity<InputState>,
    pub(crate) option_search_input: Entity<InputState>,
    pub(crate) rename_input: Entity<InputState>,
    pub(crate) date_input: Entity<InputState>,
    pub(crate) prop_name_input: Entity<InputState>,
    pub(crate) filter_value_input: Entity<InputState>,
    pub(crate) filter_editing_idx: Option<usize>,
    pub(crate) new_note_active: bool,
    pub(crate) new_note_group: Option<String>,
    pub(crate) new_note_input: Entity<InputState>,
    pub(crate) new_file_ext: &'static str,
    pub(crate) new_file_folder_input: Entity<InputState>,
    pub(crate) new_file_open_preview: bool,
    pub(crate) file_picker_search_input: Entity<InputState>,
    pub(crate) file_picker_selected: std::collections::BTreeSet<String>,
    pub(crate) file_picker_folder_filter: Option<String>,
    pub(crate) file_picker_kind_filters: std::collections::BTreeSet<super::model::DocumentKind>,
    pub(crate) file_picker_tag_filters: std::collections::BTreeSet<String>,
    pub(crate) file_picker_scroll: ScrollHandle,
    pub(crate) source_folder_scroll: ScrollHandle,
    pub(crate) col_resize: Option<(ColumnKey, f32, f32)>,
    pub(crate) col_resize_hover: Option<ColumnKey>,
    pub(crate) col_drag: Option<ColumnDragState>,
    pub(crate) col_drop_settle: Option<ColumnDropSettle>,
    pub(crate) col_ripple: RefCell<folio_ui::RippleField<ColumnKey>>,
    pub(crate) col_drop_indicator: RefCell<folio_ui::DropIndicatorMotion>,
    pub(crate) table_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) suppress_next_th_click: bool,
    pub(crate) col_insert_hover: Option<usize>,
    pub(crate) dragged_paths: Vec<String>,
    pub(crate) batch_untrack_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(crate) batch_move_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(crate) batch_trash_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(crate) overlay: ActiveOverlay,
    pub(crate) overlay_anchor: Option<(Point<Pixels>, Anchor)>,
    pub(crate) overlay_trigger_key: Option<SharedString>,
    pub(crate) overlay_seq: usize,
    pub(crate) dropdown: Option<ActiveDropdown>,
    pub(crate) dropdown_seq: usize,
    pub(crate) anchors: Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
    pub(crate) anchor_seen: Rc<RefCell<HashMap<SharedString, u64>>>,
    pub(crate) anchor_gen: u64,
    pub(crate) viewport_size: Rc<Cell<Size<Pixels>>>,
    pub(crate) pane_width: Rc<Cell<f32>>,
    pub(crate) last_measured_view_w: f32,
    pub(crate) last_measured_pane_w: f32,
    pub(crate) fullscreen: bool,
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
        let initial_title = match &mode {
            PaneMode::File(path) => path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| i18n_db::TAB_TITLE.get())
                .to_owned(),
            PaneMode::Instant { scope_label, .. } => scope_label.clone(),
        };
        let title_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(i18n_db::TAB_TITLE.get())
                .default_value(initial_title)
        });
        cx.subscribe_in(&title_input, window, |this, input, event: &InputEvent, _, cx| {
            if !matches!(this.mode, PaneMode::File(_)) {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => {
                    cx.emit(DatabaseEvent::RenameTitle {
                        title: input.read(cx).value().trim().to_owned(),
                        focus_table: true,
                    });
                }
                InputEvent::Blur => {
                    let title = input.read(cx).value().trim().to_owned();
                    let current = this.document_title();
                    if title != current {
                        cx.emit(DatabaseEvent::RenameTitle {
                            title,
                            focus_table: false,
                        });
                    }
                }
                _ => {}
            }
        })
        .detach();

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
        cx.subscribe_in(&option_search_input, window, |this, state, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    let query = state.read(cx).value().trim().to_owned();
                    if query.is_empty() {
                        return;
                    }
                    match this.overlay.clone() {
                        ActiveOverlay::SelectEditor {
                            path,
                            key,
                            multi,
                            editing_option: None,
                        } => {
                            let row = this.rows.iter().find(|r| r.path == path);
                            let current: Vec<String> = row
                                .and_then(|r| r.properties.get(&key))
                                .map(|val| match val {
                                    CellValue::List(items) => items.clone(),
                                    CellValue::Empty => Vec::new(),
                                    other => {
                                        let s = other.as_plain_text();
                                        if s.is_empty() { Vec::new() } else { vec![s] }
                                    }
                                })
                                .unwrap_or_default();
                            let existing = this
                                .document
                                .property_schema(&key)
                                .and_then(|s| {
                                    s.options
                                        .iter()
                                        .find(|o| o.value.eq_ignore_ascii_case(&query))
                                        .map(|o| o.value.clone())
                                });
                            if let Some(opt) = existing {
                                this.toggle_select_option(&path, &key, &opt, multi, &current, cx);
                            } else {
                                this.create_and_pick_select_option(
                                    &path, &key, &query, multi, &current, cx,
                                );
                            }
                            state.update(cx, |i, cx| i.set_value(String::new(), window, cx));
                        }
                        ActiveOverlay::TagsEditor { paths } => {
                            let matched = this
                                .tags
                                .iter()
                                .find(|t| t.name.eq_ignore_ascii_case(&query))
                                .cloned();
                            if let Some(tag) = matched {
                                let total = paths.len();
                                let count = paths
                                    .iter()
                                    .filter(|p| {
                                        this.rows
                                            .iter()
                                            .find(|r| r.path == **p)
                                            .is_some_and(|r| {
                                                r.tags.iter().any(|t| t.eq_ignore_ascii_case(&tag.name))
                                            })
                                    })
                                    .count();
                                cx.emit(DatabaseEvent::BatchUpdateTag {
                                    paths,
                                    tag_id: tag.id,
                                    add: count < total,
                                });
                            } else {
                                cx.emit(DatabaseEvent::CreateTag {
                                    paths,
                                    name: query,
                                    color: this.tag_create_color,
                                });
                                this.tag_create_color = 0;
                            }
                            state.update(cx, |i, cx| i.set_value(String::new(), window, cx));
                            cx.notify();
                        }
                        ActiveOverlay::TagManager => {
                            if this.tag_manager_creating {
                                this.commit_tag_manager_create(window, cx);
                            }
                        }
                        ActiveOverlay::FolderEditor { paths } => {
                            let target = query.trim().trim_matches(['/', '\\']).replace('\\', "/");
                            cx.emit(DatabaseEvent::MoveFiles {
                                paths,
                                target_folder: target,
                            });
                            this.selected_rows.clear();
                            this.selection_anchor = None;
                            this.close_overlay(Some(window), cx);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        })
        .detach();

        let rename_input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&rename_input, window, |this, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let raw = state.read(cx).value().trim().to_owned();
                match this.overlay.clone() {
                    ActiveOverlay::SelectEditor {
                        path,
                        key,
                        editing_option: Some(old_val),
                        ..
                    } => {
                        this.rename_schema_option(&path, &key, &old_val, &raw, window, cx);
                    }
                    ActiveOverlay::ColumnMenu {
                        col: ColumnKey::Property(key),
                        renaming: true,
                    } => {
                        this.rename_property_label(&key, &raw, window, cx);
                    }
                    ActiveOverlay::TagManager => {
                        this.commit_tag_manager_rename(cx);
                    }
                    _ => {}
                }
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
                && let ActiveOverlay::AddProperty {
                    selected_type,
                    insert_at,
                } = this.overlay
            {
                let name = state.read(cx).value().trim().to_owned();
                this.add_property_schema(&name, selected_type, insert_at, cx);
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
            if matches!(event, InputEvent::PressEnter { .. })
                && (this.new_note_active || matches!(this.overlay, ActiveOverlay::NewNote))
            {
                let title = state.read(cx).value().trim().to_owned();
                this.submit_new_note(title, cx);
                this.close_overlay(None, cx);
            }
        })
        .detach();

        let new_file_folder_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::PLACEHOLDER_FOLDER_PATH.get())
        });
        cx.subscribe_in(&new_file_folder_input, window, |this, _state, event: &InputEvent, _window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && matches!(this.overlay, ActiveOverlay::NewNote)
            {
                let title = this.new_note_input.read(cx).value().trim().to_owned();
                if !title.is_empty() {
                    this.submit_new_note(title, cx);
                    this.close_overlay(None, cx);
                }
            }
        })
        .detach();

        let quick_filter_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::QF_OPTION_SEARCH.get())
        });
        cx.subscribe(&quick_filter_search_input, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.quick_filter_search = state.read(cx).value().to_string();
                cx.notify();
            }
        })
        .detach();

        let quick_filter_text_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::QF_TEXT_PLACEHOLDER.get())
        });
        cx.subscribe(&quick_filter_text_input, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let ActiveOverlay::ColumnMenu { col, renaming: false } = &this.overlay
            {
                let col = col.clone();
                let contains = state.read(cx).value().to_string();
                let next = ColumnQuickFilter::Text { contains };
                if next.is_empty() {
                    this.quick_filters.remove(&col);
                } else {
                    this.quick_filters.insert(col, next);
                }
                this.recompute_query();
                cx.notify();
            }
        })
        .detach();

        let quick_filter_min_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::QF_MIN_PLACEHOLDER.get())
        });
        cx.subscribe(&quick_filter_min_input, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let ActiveOverlay::ColumnMenu { col, renaming: false } = &this.overlay
            {
                let col = col.clone();
                let min = state.read(cx).value().trim().parse::<f64>().ok();
                let max = match this.quick_filters.get(&col) {
                    Some(ColumnQuickFilter::NumberRange { max, .. }) => *max,
                    _ => None,
                };
                let next = ColumnQuickFilter::NumberRange { min, max };
                if next.is_empty() {
                    this.quick_filters.remove(&col);
                } else {
                    this.quick_filters.insert(col, next);
                }
                this.recompute_query();
                cx.notify();
            }
        })
        .detach();

        let quick_filter_max_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::QF_MAX_PLACEHOLDER.get())
        });
        cx.subscribe(&quick_filter_max_input, |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let ActiveOverlay::ColumnMenu { col, renaming: false } = &this.overlay
            {
                let col = col.clone();
                let max = state.read(cx).value().trim().parse::<f64>().ok();
                let min = match this.quick_filters.get(&col) {
                    Some(ColumnQuickFilter::NumberRange { min, .. }) => *min,
                    _ => None,
                };
                let next = ColumnQuickFilter::NumberRange { min, max };
                if next.is_empty() {
                    this.quick_filters.remove(&col);
                } else {
                    this.quick_filters.insert(col, next);
                }
                this.recompute_query();
                cx.notify();
            }
        })
        .detach();

        let file_picker_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_db::PICKER_SEARCH_PLACEHOLDER.get())
        });
        cx.subscribe(&file_picker_search_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();

        Self {
            mode,
            document,
            last_synced_json,
            parse_error,
            rows: Arc::new(Vec::new()),
            rows_current: false,
            missing_files: Vec::new(),
            project_folders: Vec::new(),
            project_schemas: Vec::new(),
            tags: Vec::new(),
            tag_create_color: 0,
            tag_manager_creating: false,
            tag_manager_renaming: None,
            tag_manager_coloring: None,
            query_result: QueryResult::default(),
            quick_filters: BTreeMap::new(),
            quick_filter_multi_modes: BTreeMap::new(),
            quick_filter_search: String::new(),
            quick_filter_search_input,
            quick_filter_others_expanded: false,
            quick_filter_others_fold: None,
            quick_filter_text_input,
            quick_filter_min_input,
            quick_filter_max_input,
            title_input,
            search_input,
            search_query: String::new(),
            find_open: false,
            group_folds: BTreeMap::new(),
            table_scroll: ScrollHandle::new(),
            selected_cell_scroll: ScrollHandle::new(),
            hscroll: super::table_view::TableHScrollHandle::new(),
            selected_cell: None,
            selected_rows: std::collections::BTreeSet::new(),
            selection_anchor: None,
            editing_cell: None,
            cell_input,
            option_search_input,
            rename_input,
            date_input,
            prop_name_input,
            filter_value_input,
            filter_editing_idx: None,
            new_note_active: false,
            new_note_group: None,
            new_note_input,
            new_file_ext: "md",
            new_file_folder_input,
            new_file_open_preview: false,
            file_picker_search_input,
            file_picker_selected: std::collections::BTreeSet::new(),
            file_picker_folder_filter: None,
            file_picker_kind_filters: std::collections::BTreeSet::new(),
            file_picker_tag_filters: std::collections::BTreeSet::new(),
            file_picker_scroll: ScrollHandle::new(),
            source_folder_scroll: ScrollHandle::new(),
            col_resize: None,
            col_resize_hover: None,
            col_drag: None,
            col_drop_settle: None,
            col_ripple: RefCell::new(folio_ui::RippleField::new(folio_ui::RipplePreset::Card)),
            col_drop_indicator: RefCell::new(folio_ui::DropIndicatorMotion::new()),
            table_bounds: Rc::new(Cell::new(Bounds::default())),
            suppress_next_th_click: false,
            col_insert_hover: None,
            dragged_paths: Vec::new(),
            batch_untrack_bounds: Arc::new(Mutex::new(None)),
            batch_move_bounds: Arc::new(Mutex::new(None)),
            batch_trash_bounds: Arc::new(Mutex::new(None)),
            overlay: ActiveOverlay::None,
            overlay_anchor: None,
            overlay_trigger_key: None,
            overlay_seq: 0,
            dropdown: None,
            dropdown_seq: 0,
            anchors: Rc::new(RefCell::new(HashMap::new())),
            anchor_seen: Rc::new(RefCell::new(HashMap::new())),
            anchor_gen: 0,
            viewport_size: Rc::new(Cell::new(Size::default())),
            pane_width: Rc::new(Cell::new(0.0)),
            last_measured_view_w: 0.0,
            last_measured_pane_w: 0.0,
            fullscreen: false,
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn set_fullscreen(&mut self, fullscreen: bool, cx: &mut Context<Self>) {
        if self.fullscreen == fullscreen {
            return;
        }
        self.fullscreen = fullscreen;
        self.close_overlay(None, cx);
        cx.notify();
    }

    /// True while the pane has an active popover, inline edit, search bar, column drag,
    /// or row selection that should consume `Escape` before closing fullscreen.
    pub fn has_escape_target(&self) -> bool {
        self.col_drag.is_some()
            || self.editing_cell.is_some()
            || self.dropdown.is_some()
            || self.overlay != ActiveOverlay::None
            || self.new_note_active
            || self.find_open
            || !self.selected_rows.is_empty()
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
        self.selected_rows.clear();
        self.selection_anchor = None;
        self.document
            .sync_discovered_properties_with_project(&self.rows, &self.project_schemas);
        self.recompute_query();
        cx.notify();
    }

    pub fn set_snapshot(
        &mut self,
        rows: Arc<Vec<DocumentRow>>,
        rows_current: bool,
        tags: Vec<Tag>,
        schemas: Vec<PropertySchema>,
        folders: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let query_changed = !Arc::ptr_eq(&self.rows, &rows)
            || self.rows_current != rows_current || self.project_schemas != schemas;
        self.rows_current = rows_current;
        if query_changed {
            self.dragged_paths.clear();
        }
        self.rows = rows;
        self.tags = tags;
        self.project_schemas = schemas;
        self.project_folders = folders;
        if query_changed && rows_current && (!self.selected_rows.is_empty()
            || !self.file_picker_selected.is_empty() || self.selection_anchor.is_some()) {
            let live: std::collections::HashSet<&str> =
                self.rows.iter().map(|r| r.path.as_str()).collect();
            self.selected_rows.retain(|p| live.contains(p.as_str()));
            self.file_picker_selected.retain(|p| live.contains(p.as_str()));
            if let Some((anchor, _)) = &self.selection_anchor
                && !live.contains(anchor.as_str())
            {
                self.selection_anchor = None;
            }
        }
        if query_changed && self.parse_error.is_none() {
            self.document
                .sync_discovered_properties_with_project(&self.rows, &self.project_schemas);
            self.recompute_query();
        }
        cx.notify();
    }

    pub fn apply_project_schema(&mut self, schema: &PropertySchema, cx: &mut Context<Self>) {
        if let Some(existing) = self.project_schemas.iter_mut().find(|s| s.key == schema.key) {
            *existing = schema.clone();
        } else {
            self.project_schemas.push(schema.clone());
        }
        if self.parse_error.is_none() && self.document.apply_project_schema(schema) {
            self.recompute_query();
            cx.notify();
        }
    }

    pub fn sync_json(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.last_synced_json == text {
            return;
        }
        self.last_synced_json = text.to_owned();
        self.dragged_paths.clear();
        match BaseDocument::from_json(text) {
            Ok(mut doc) => {
                doc.sync_discovered_properties_with_project(&self.rows, &self.project_schemas);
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

    pub fn set_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let PaneMode::File(current) = &mut self.mode {
            *current = path;
            self.sync_title_input(window, cx);
            cx.notify();
        }
    }

    pub fn sync_title_input(&self, window: &mut Window, cx: &mut App) {
        let title = self.document_title();
        self.title_input.update(cx, |input, cx| {
            input.set_value(title, window, cx);
        });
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
        self.new_file_folder_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PLACEHOLDER_FOLDER_PATH.get(), window, cx);
        });
        self.file_picker_search_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_db::PICKER_SEARCH_PLACEHOLDER.get(), window, cx);
        });
        cx.notify();
    }

    pub(super) fn document_title(&self) -> String {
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
