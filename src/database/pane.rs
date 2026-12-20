//! GPUI database pane (`.base` file tabs and instant workspace/folder views).

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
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
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    model::{
        BaseDocument, BuiltInColumn, CellValue, ColumnKey, DocumentRow, FilterValue,
        PropertySchema, PropertyType, RowHeight,
    },
    query::{
        ColumnQuickFilter, MultiFilterMode, QueryResult, default_properties_for_new_row,
        execute_query,
    },
};
use crate::{
    i18n::database as i18n_db,
    markdown::frontmatter::FrontMatterValue,
    tags::Tag,
    theme::palette as active_palette,
    ui::{RADIUS, popover_enter, SPACING},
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
    SchemaChanged(PropertySchema),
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
    BatchUpdateTag {
        paths: Vec<String>,
        tag_id: String,
        add: bool,
    },
    CreateTag {
        paths: Vec<String>,
        name: String,
        color: u8,
    },
    RenameTag {
        tag_id: String,
        name: String,
    },
    SetTagColor {
        tag_id: String,
        color: u8,
    },
    DeleteTag {
        tag_id: String,
        name: String,
    },
    OpenDocument {
        path: String,
        in_reading_pane: bool,
    },
    CreateFile {
        folder: Option<String>,
        title: String,
        ext: String,
        properties: Vec<(String, FrontMatterValue)>,
        open_in_reading_pane: bool,
    },
    RenameFile {
        path: String,
        new_name: String,
    },
    MoveFiles {
        paths: Vec<String>,
        target_folder: String,
    },
    DeleteFiles {
        paths: Vec<String>,
    },
    RenameTitle {
        title: String,
        focus_table: bool,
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
    AddProperty {
        selected_type: PropertyType,
        insert_at: Option<usize>,
    },
    NewNote,
    ColumnMenu {
        col: ColumnKey,
        renaming: bool,
    },
    StatMenu(ColumnKey),
    SelectEditor {
        path: String,
        key: String,
        multi: bool,
        editing_option: Option<String>,
    },
    TagsEditor {
        paths: Vec<String>,
    },
    TagManager,
    FolderEditor {
        paths: Vec<String>,
    },
    RowMenu {
        path: String,
        group: SharedString,
    },
    DateEditor {
        path: String,
        key: String,
        year: i32,
        month: u32,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct ColumnDragState {
    pub col: ColumnKey,
    pub from_visible_idx: usize,
    pub start_x: f32,
    pub current_x: f32,
    pub follower: folio_ui::PointerFollower,
    pub grab_offset_x: f32,
    pub col_width: f32,
    pub header_top: f32,
    pub started_at: Option<std::time::Instant>,
    pub active: bool,
    pub outside: bool,
    pub target_slot: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct ColumnDropSettle {
    pub col: ColumnKey,
    pub col_idx: usize,
    pub release_x: f32,
    pub header_top: f32,
    pub col_width: f32,
    pub started_at: std::time::Instant,
}

#[derive(Clone, Debug)]
pub(crate) struct DatabaseRowDrag {
    pub(crate) paths: Vec<String>,
}

pub(crate) struct DatabaseRowDragPreview {
    pub(crate) count: usize,
    pub(crate) path: String,
    pub(crate) title: String,
    pub(crate) offset: Point<Pixels>,
    pub(crate) move_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(crate) trash_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
}

impl Render for DatabaseRowDragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = active_palette();
        let ui_font = ComponentTheme::global(cx).font_family.clone();
        let db_type = DbType::from_cx(cx);
        let mouse = window.mouse_position();
        let over_move = self
            .move_bounds
            .lock()
            .expect("batch move bounds")
            .is_some_and(|b| b.contains(&mouse));
        let over_trash = self
            .trash_bounds
            .lock()
            .expect("batch trash bounds")
            .is_some_and(|b| b.contains(&mouse));
        let (hint, is_danger) = if over_trash {
            (Some(i18n_db::DRAG_TRASH.get()), true)
        } else if over_move {
            (Some(i18n_db::DRAG_MOVE_FOLDER.get()), false)
        } else {
            (None, false)
        };
        let shadow_strength = if palette.is_dark() { 2.0 } else { 1.0 };

        div().child(
            div()
                .relative()
                .left(self.offset.x + px(7.))
                .top(self.offset.y + px(6.))
                .flex()
                .flex_col()
                .items_start()
                .gap(SPACING.inline_tight)
                .font_family(ui_font)
                .text_size(px(db_type.meta))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .h(px(24.))
                        .px(SPACING.inset_compact)
                        .max_w(px(240.))
                        .rounded(RADIUS.control)
                        .border_1()
                        .border_color(palette.paper_border())
                        .bg(palette.paper_surface())
                        .text_color(gpui_kit::rgb(palette.text))
                        .shadow(vec![
                            BoxShadow::new(
                                px(0.),
                                px(3.),
                                hsla(0., 0., 0., 0.10 * shadow_strength),
                            )
                            .blur_radius(px(12.)),
                            BoxShadow::new(
                                px(0.),
                                px(1.),
                                hsla(0., 0., 0., 0.08 * shadow_strength),
                            )
                            .blur_radius(px(3.)),
                        ])
                        .child(
                            div()
                                .flex_shrink_0()
                                .child(crate::ui::file_icon(&self.path, false, false)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_ellipsis()
                                .child(self.title.clone()),
                        )
                        .when(self.count > 1, |chip| {
                            chip.child(
                                div()
                                    .flex_shrink_0()
                                    .rounded(RADIUS.chip)
                                    .px(SPACING.inline_tight)
                                    .bg(gpui_kit::rgb(palette.text).opacity(0.07))
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .child(self.count.to_string()),
                            )
                        }),
                )
                .when_some(hint, |preview, hint| {
                    preview.child(
                        div()
                            .max_w(px(160.))
                            .text_ellipsis()
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .bg(palette.paper_surface())
                            .border_1()
                            .border_color(if is_danger {
                                gpui_kit::rgb(palette.danger).opacity(0.35)
                            } else {
                                gpui_kit::rgb(palette.accent).opacity(0.35)
                            })
                            .text_color(gpui_kit::rgb(if is_danger {
                                palette.danger
                            } else {
                                palette.accent
                            }))
                            .child(hint),
                    )
                }),
        )
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DropdownItem {
    pub label: String,
    pub icon: Option<IconName>,
    pub pill_color: Option<u8>,
    pub pill_prefix: Option<&'static str>,
    pub checked: bool,
}

pub(crate) struct ActiveDropdown {
    pub pos: Point<Pixels>,
    pub corner: Anchor,
    pub width: f32,
    pub trigger_key: SharedString,
    pub seq: usize,
    pub keep_open: bool,
    pub items: Vec<DropdownItem>,
    pub on_pick: Rc<dyn Fn(&mut DatabasePane, usize, &mut Window, &mut Context<DatabasePane>)>,
}

pub struct DatabasePane {
    pub(crate) mode: PaneMode,
    pub(crate) document: BaseDocument,
    pub(crate) last_synced_json: String,
    pub(crate) parse_error: Option<String>,
    pub(crate) rows: Arc<Vec<DocumentRow>>,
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
    pub(crate) hx: f32,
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
    pub(crate) col_resize: Option<(ColumnKey, f32, f32)>,
    pub(crate) col_resize_hover: Option<ColumnKey>,
    pub(crate) col_drag: Option<ColumnDragState>,
    pub(crate) col_drop_settle: Option<ColumnDropSettle>,
    pub(crate) col_ripple: RefCell<folio_ui::RippleField<ColumnKey>>,
    pub(crate) col_drop_indicator: RefCell<folio_ui::DropIndicatorMotion>,
    pub(crate) table_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) suppress_next_th_click: bool,
    pub(crate) col_insert_hover: Option<usize>,
    pub(crate) hscroll_drag: Option<(f32, f32, f32, f32)>,
    pub(crate) dragging_rows: Arc<AtomicBool>,
    pub(crate) batch_move_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(crate) batch_trash_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(crate) overlay: ActiveOverlay,
    pub(crate) overlay_anchor: Option<(Point<Pixels>, Anchor)>,
    pub(crate) overlay_trigger_key: Option<SharedString>,
    pub(crate) overlay_seq: usize,
    pub(crate) dropdown: Option<ActiveDropdown>,
    pub(crate) dropdown_seq: usize,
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

        Self {
            mode,
            document,
            last_synced_json,
            parse_error,
            rows: Arc::new(Vec::new()),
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
            hx: 0.0,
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
            col_resize: None,
            col_resize_hover: None,
            col_drag: None,
            col_drop_settle: None,
            col_ripple: RefCell::new(folio_ui::RippleField::new(folio_ui::RipplePreset::Card)),
            col_drop_indicator: RefCell::new(folio_ui::DropIndicatorMotion::new()),
            table_bounds: Rc::new(Cell::new(Bounds::default())),
            suppress_next_th_click: false,
            col_insert_hover: None,
            hscroll_drag: None,
            dragging_rows: Arc::new(AtomicBool::new(false)),
            batch_move_bounds: Arc::new(Mutex::new(None)),
            batch_trash_bounds: Arc::new(Mutex::new(None)),
            overlay: ActiveOverlay::None,
            overlay_anchor: None,
            overlay_trigger_key: None,
            overlay_seq: 0,
            dropdown: None,
            dropdown_seq: 0,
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
        tags: Vec<Tag>,
        schemas: Vec<PropertySchema>,
        folders: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let query_changed = !Arc::ptr_eq(&self.rows, &rows) || self.project_schemas != schemas;
        self.rows = rows;
        self.tags = tags;
        self.project_schemas = schemas;
        self.project_folders = folders;
        if query_changed && (!self.selected_rows.is_empty() || self.selection_anchor.is_some()) {
            let live: std::collections::HashSet<&str> =
                self.rows.iter().map(|r| r.path.as_str()).collect();
            self.selected_rows.retain(|p| live.contains(p.as_str()));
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
        super::query::sort_folders_by_lca(set)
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
        self.query_result = execute_query(
            &self.rows,
            &self.document,
            self.document.active_view(),
            &self.search_query,
            &self.quick_filters,
        );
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
                min.map(super::model::format_number).unwrap_or_default(),
                max.map(super::model::format_number).unwrap_or_default(),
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
        let changed = self
            .selected_cell
            .as_ref()
            .is_none_or(|(p, c, g)| p != &path || c != &col || g != &group);
        self.selected_cell = Some((path, col, group));
        if changed {
            self.selected_cell_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn clear_selected_cell(&mut self, cx: &mut Context<Self>) {
        if self.selected_cell.take().is_some() {
            self.selected_cell_scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }
    }

    pub(crate) fn cell_anchor_key(path: &str, col: &ColumnKey, group: &str) -> String {
        format!("cell:{group:?}:{path}:{}", col.as_str())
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
        self.editing_cell = Some((path.to_owned(), col.clone()));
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
        let col = ColumnKey::BuiltIn(BuiltInColumn::Title);
        self.selected_cell = Some((path.to_owned(), col.clone(), group));
        self.editing_cell = Some((path.to_owned(), col));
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
        let cols = &mut self.document.active_view_mut().columns;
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
        self.document.active_view_mut().sorts = vec![super::model::SortRule {
            column: col,
            descending,
        }];
        self.recompute_query();
        self.emit_document_change(cx);
        self.close_overlay(None, cx);
    }

    pub(crate) fn open_new_note_overlay(
        &mut self,
        trigger_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let view_h = self.viewport_size.get().height;
        let above = view_h > px(0.)
            && self
                .anchors
                .borrow()
                .get(trigger_key)
                .is_some_and(|b| b.bottom() + px(260.) > view_h);
        self.open_anchored_overlay(trigger_key, false, above, ActiveOverlay::NewNote, cx);
    }

    pub(crate) fn submit_new_note(&mut self, title: String, cx: &mut Context<Self>) {
        let from_overlay = matches!(self.overlay, ActiveOverlay::NewNote);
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
        let (cur_r, cur_c) = if let Some((path, col, group)) = &self.selected_cell {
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

        if (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
            && key == "a"
            && self.editing_cell.is_none()
            && self.overlay == ActiveOverlay::None
            && !self.new_note_active
            && !self.find_open
        {
            cx.stop_propagation();
            self.toggle_select_all_visible(cx);
            return;
        }

        if self.editing_cell.is_some() && key == "tab" {
            cx.stop_propagation();
            let val = self.cell_input.read(cx).value().to_string();
            self.commit_cell_edit(val, false, window, cx);
            let d = if ev.keystroke.modifiers.shift { -1 } else { 1 };
            self.move_selection(0, d, window, cx);
            return;
        }

        if key == "escape" {
            if self.cancel_column_drag(cx) {
                cx.stop_propagation();
                return;
            }
            if self.editing_cell.is_some() {
                self.editing_cell = None;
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
            if !self.selected_rows.is_empty() {
                self.clear_row_selection(cx);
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
            "backspace" | "delete" => {
                if key == "delete" && !self.selected_rows.is_empty() {
                    cx.stop_propagation();
                    let paths = self.selected_paths_in_order();
                    cx.emit(DatabaseEvent::DeleteFiles { paths });
                    return;
                }
                if let Some((path, col, _)) = self.selected_cell.clone() {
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
                if let Some((path, col, group)) = self.selected_cell.clone() {
                    cx.stop_propagation();
                    let ty = self.document.column_type(&col);
                    let trigger_key = Self::cell_anchor_key(&path, &col, group.as_ref());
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
                if let Some((path, col, _)) = self.selected_cell.clone() {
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
                    && let Some((path, col, _)) = self.selected_cell.clone()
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
        if !cx.has_active_drag() {
            self.dragging_rows.store(false, Ordering::Relaxed);
        }
        let is_dragging_rows = cx.has_active_drag() && self.dragging_rows.load(Ordering::Relaxed);
        let palette = active_palette();
        let db_type = DbType::from_cx(cx);
        let ui_font = ComponentTheme::global(cx).font_family.clone();
        let bg = gpui_kit::rgb(palette.surface);
        let header_surface = palette.paper_header();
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
                .p(SPACING.group)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .max_w(px(520.))
                        .p(SPACING.inset_surface)
                        .rounded(RADIUS.card)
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
        let h_pad = if ultra_compact {
            SPACING.inset
        } else {
            SPACING.inset_surface
        };

        let active_view = self.document.active_view().clone();
        let hidden_count = active_view.columns.iter().filter(|c| c.hidden).count();
        let filter_count = active_view.filters.conditions.len();
        let sort_count = active_view.sorts.len();
        let has_group = active_view.group_by.is_some();
        let quick_filter_count = self.quick_filters.len();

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
                    .px(SPACING.inset)
                    .rounded(RADIUS.control)
                    .bg(palette.paper_surface())
                    .border_1()
                    .border_color(palette.paper_border())
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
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
            .pt(SPACING.stack)
            .pb(SPACING.stack_tight)
            .bg(header_surface)
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.stack)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .size(px(28.))
                            .flex_shrink_0()
                            .rounded(RADIUS.chip)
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
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(if is_instant {
                                div()
                                    .min_w_0()
                                    .text_size(px(db_type.title))
                                    .font_semibold()
                                    .text_color(text_color)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(header_title)
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        Input::new(&self.title_input)
                                            .appearance(false)
                                            .bordered(false)
                                            .w_full()
                                            .px(SPACING.none)
                                            .py(SPACING.none)
                                            .text_size(px(db_type.title))
                                            .font_semibold()
                                            .text_color(text_color),
                                    )
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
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
                    .gap(SPACING.inline)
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
                .px(SPACING.inset_compact)
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .gap(SPACING.inline)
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
                            .px(SPACING.inline_tight)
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
            .border_color(palette.subtle_divider())
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline)
            .child(
                div()
                    .id("db-btn-new-note")
                    .relative()
                    .h(px(26.))
                    .px(if ultra_compact {
                        SPACING.inset_compact
                    } else {
                        SPACING.inset
                    })
                    .rounded(RADIUS.control)
                    .bg(palette.accent_alpha(0.11))
                    .border_1()
                    .border_color(palette.accent_alpha(0.18))
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .text_size(px(db_type.header))
                    .font_medium()
                    .text_color(accent)
                    .hover(move |s| s.bg(palette.accent_alpha(0.17)))
                    .active(move |s| s.bg(palette.accent_alpha(0.22)))
                    .child(self.anchor_marker("db-btn-new-note"))
                    .child(crate::ui::icon(IconName::Plus).size(px(13.)).text_color(accent))
                    .when(!ultra_compact, |d| d.child(i18n_db::BTN_NEW_NOTE.get()))
                    .tooltip(|w, cx| crate::ui::tooltip(i18n_db::BTN_NEW_NOTE.get(), w, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_new_note_overlay("db-btn-new-note", window, cx);
                    })),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .when(quick_filter_count > 0, |bar| {
                        bar.child(
                            div()
                                .id("db-btn-clear-quick-filters")
                                .h(px(24.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .bg(palette.accent_alpha(0.11))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .text_color(accent)
                                .hover(move |s| s.bg(palette.accent_alpha(0.17)))
                                .tooltip(|w, cx| {
                                    crate::ui::tooltip(i18n_db::QF_CLEAR_ALL_TOOLTIP.get(), w, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.quick_filters.clear();
                                    this.recompute_query();
                                    cx.notify();
                                }))
                                .child(
                                    crate::ui::icon(IconName::SlidersHorizontal)
                                        .size(px(11.5))
                                        .text_color(accent),
                                )
                                .child(format!("{quick_filter_count}"))
                                .child(crate::ui::icon(IconName::X).size(px(11.)).text_color(accent)),
                        )
                    })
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
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(14.))
                            .mx(SPACING.inline_tight)
                            .bg(divider),
                    )
                    .child(
                        div()
                            .id("db-btn-search")
                            .size(px(26.))
                            .rounded(RADIUS.chip)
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

        // 3. Table Content + Floating Find Bar + Floating Batch Bar
        let table_content = self.render_table_view(window, cx);
        let find_bar = self.render_floating_find_bar(db_type, cx);
        let batch_bar = (!self.selected_rows.is_empty()).then(|| {
            let selected_paths = self.selected_paths_in_order();
            let count = selected_paths.len();
            let move_paths = selected_paths.clone();
            let tag_paths = selected_paths.clone();
            let delete_paths = selected_paths;
            let dark = palette.is_dark();
            let danger = gpui_kit::rgb(palette.danger);
            let hover_bg = gpui_kit::rgb(palette.hover);
            let shadow = vec![
                gpui::BoxShadow::new(
                    px(0.),
                    px(6.),
                    gpui::hsla(0., 0., 0., if dark { 0.35 } else { 0.10 }),
                )
                .blur_radius(px(16.)),
            ];
            div()
                .absolute()
                .bottom(SPACING.inset_surface)
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("db-batch-bar")
                        .rounded(RADIUS.card)
                        .bg(palette.paper_surface())
                        .border_1()
                        .border_color(palette.paper_border())
                        .shadow(shadow)
                        .px(SPACING.inset)
                        .py(SPACING.stack_tight)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px(SPACING.inline_tight)
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .text_color(text_color)
                                .child(i18n_db::selected_count(count)),
                        )
                        .child(div().w(px(1.)).h(px(16.)).bg(gpui_kit::rgb(palette.divider)))
                        .child(
                            div()
                                .id("db-batch-move")
                                .relative()
                                .h(px(if is_dragging_rows { 38. } else { 26. }))
                                .px(if is_dragging_rows {
                                    SPACING.inset_surface
                                } else {
                                    SPACING.inset
                                })
                                .rounded(RADIUS.chip)
                                .bg(if is_dragging_rows {
                                    palette.accent_alpha(0.14)
                                } else {
                                    accent
                                })
                                .text_color(if is_dragging_rows {
                                    accent
                                } else {
                                    gpui_kit::rgb(palette.on_accent)
                                })
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .when(is_dragging_rows, |d| {
                                    d.border_1().border_color(accent)
                                })
                                .when(!is_dragging_rows, |d| {
                                    d.hover(|s| s.opacity(0.90)).active(|s| s.opacity(0.82))
                                })
                                .drag_over::<DatabaseRowDrag>(move |style, _, _, _| {
                                    style.bg(palette.accent_alpha(0.24))
                                })
                                .child({
                                    let bounds = self.batch_move_bounds.clone();
                                    canvas(
                                        move |area, _, _| {
                                            *bounds.lock().expect("batch move bounds") = Some(area);
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .size_full()
                                })
                                .child(self.anchor_marker("db-batch-move"))
                                .child(
                                    crate::ui::icon(IconName::Folder)
                                        .size(px(if is_dragging_rows { 14. } else { 12.5 }))
                                        .text_color(if is_dragging_rows {
                                            accent
                                        } else {
                                            gpui_kit::rgb(palette.on_accent)
                                        }),
                                )
                                .child(i18n_db::BTN_BATCH_MOVE.get())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_folder_editor(
                                        move_paths.clone(),
                                        "db-batch-move",
                                        true,
                                        window,
                                        cx,
                                    );
                                }))
                                .on_drop(cx.listener(
                                    move |this, dragged: &DatabaseRowDrag, window, cx| {
                                        this.dragging_rows.store(false, Ordering::Relaxed);
                                        this.open_folder_editor(
                                            dragged.paths.clone(),
                                            "db-batch-move",
                                            true,
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                        )
                        .child(
                            div()
                                .id("db-batch-tags")
                                .relative()
                                .h(px(26.))
                                .px(SPACING.inset)
                                .rounded(RADIUS.chip)
                                .border_1()
                                .border_color(palette.paper_border())
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .text_color(text_color)
                                .hover(move |s| s.bg(hover_bg))
                                .child(self.anchor_marker("db-batch-tags"))
                                .child(
                                    crate::ui::icon(IconName::Tag)
                                        .size(px(12.5))
                                        .text_color(text_color),
                                )
                                .child(i18n_db::BTN_BATCH_TAGS.get())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_tags_editor(
                                        tag_paths.clone(),
                                        "db-batch-tags",
                                        true,
                                        window,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            div()
                                .id("db-batch-delete")
                                .relative()
                                .h(px(if is_dragging_rows { 38. } else { 26. }))
                                .px(if is_dragging_rows {
                                    SPACING.inset_surface
                                } else {
                                    SPACING.inset
                                })
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .cursor_pointer()
                                .text_size(px(db_type.meta))
                                .font_medium()
                                .text_color(danger)
                                .when(is_dragging_rows, |d| {
                                    d.bg(palette.danger_surface())
                                        .border_1()
                                        .border_color(danger)
                                })
                                .when(!is_dragging_rows, |d| {
                                    d.hover(move |s| s.bg(palette.danger_surface()))
                                })
                                .drag_over::<DatabaseRowDrag>(move |style, _, _, _| {
                                    style.bg(danger.opacity(0.20))
                                })
                                .child({
                                    let bounds = self.batch_trash_bounds.clone();
                                    canvas(
                                        move |area, _, _| {
                                            *bounds.lock().expect("batch trash bounds") = Some(area);
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .size_full()
                                })
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(DatabaseEvent::DeleteFiles {
                                        paths: delete_paths.clone(),
                                    });
                                }))
                                .on_drop(cx.listener(
                                    move |this, dragged: &DatabaseRowDrag, _, cx| {
                                        this.dragging_rows.store(false, Ordering::Relaxed);
                                        cx.emit(DatabaseEvent::DeleteFiles {
                                            paths: dragged.paths.clone(),
                                        });
                                    },
                                ))
                                .child(
                                    crate::ui::icon(IconName::Trash)
                                        .size(px(if is_dragging_rows { 14. } else { 12.5 }))
                                        .text_color(danger),
                                )
                                .child(i18n_db::BTN_BATCH_DELETE.get()),
                        )
                        .child(div().w(px(1.)).h(px(16.)).bg(gpui_kit::rgb(palette.divider)))
                        .child(
                            div()
                                .id("db-batch-clear")
                                .size(px(24.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(muted)
                                .hover(move |s| s.bg(hover_bg).text_color(text_color))
                                .tooltip(|w, cx| {
                                    crate::ui::tooltip(i18n_db::BTN_CLEAR_SELECTION.get(), w, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.clear_row_selection(cx);
                                }))
                                .child(crate::ui::icon(IconName::X).size(px(13.))),
                        ),
                )
                .into_any_element()
        });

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

        // 5. Nested Dropdown Overlay (priority above popover)
        let dropdown = self.render_dropdown(window, cx).map(|(pos, corner, seq, card)| {
            deferred(
                anchored()
                    .position(pos)
                    .anchor(corner)
                    .snap_to_window_with_margin(px(8.))
                    .child(popover_enter(
                        div().child(card),
                        ("db-drop-anim", seq),
                        crate::ui::PopoverDirection::Down,
                    )),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY + 1)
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
                    .when_some(find_bar, |container, bar| container.child(bar))
                    .when_some(batch_bar, |container, bar| container.child(bar)),
            )
            .when_some(overlay, |root, modal| root.child(modal))
            .when_some(dropdown, |root, drop| root.child(drop))
            .into_any_element()
    }
}
