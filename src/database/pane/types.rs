//! Database pane events, overlay states, typography metrics, and drag preview types.

use std::{
    collections::HashSet,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{Anchor, Bounds, Pixels, Point, Render, Size, Window};
use gpui_kit::{
    assets::IconName,
    component::Theme as ComponentTheme,
    prelude::FluentBuilder,
    *,
};

use super::DatabasePane;
use folio_properties::{CellValue, FrontMatterValue, PropertySchema, PropertyType};
use crate::{
    database::model::{ColumnKey, RowHeight, ViewLayout},
    i18n::database as i18n_db,
    theme::palette as active_palette,
    ui::{RADIUS, SPACING},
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
        json: Result<String, String>,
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
    DropProjectPaths {
        paths: Vec<PathBuf>,
        source_project: Option<String>,
    },
    DropProjectFolder {
        folder: String,
        source_project: String,
    },
    PruneMissingFiles(Vec<String>),
    RequestRefresh,
    ToggleFullscreen,
    Focus,
}

pub(crate) enum PaneMode {
    File(PathBuf),
    Instant {
        scope_key: String,
        scope_label: String,
        default_folder: Option<String>,
    },
}

/// Active per-view UI state owned by [`DatabasePane`]. Adding future views extends
/// this enum cleanly without polluting shared pane state.
pub(crate) enum ViewState {
    Table(crate::database::table_view::TableViewState),
    Board(crate::database::board_view::BoardViewState),
    Unknown { kind: String },
}

impl ViewState {
    pub(crate) fn new_table() -> Self {
        Self::Table(crate::database::table_view::TableViewState::new())
    }

    pub(crate) fn new_board() -> Self {
        Self::Board(crate::database::board_view::BoardViewState::new())
    }

    pub(crate) fn for_layout(layout: &ViewLayout) -> Self {
        match layout {
            ViewLayout::Table(_) => Self::new_table(),
            ViewLayout::Board(_) => Self::new_board(),
            ViewLayout::Unknown { kind, .. } => Self::Unknown { kind: kind.clone() },
        }
    }

    pub(crate) fn matches_layout(&self, layout: &ViewLayout) -> bool {
        matches!(
            (self, layout),
            (Self::Table(_), ViewLayout::Table(_))
                | (Self::Board(_), ViewLayout::Board(_))
                | (Self::Unknown { .. }, ViewLayout::Unknown { .. })
        )
    }

    pub(crate) fn as_table(&self) -> &crate::database::table_view::TableViewState {
        match self {
            Self::Table(table) => table,
            _ => panic!("expected Table view state"),
        }
    }

    pub(crate) fn as_table_mut(&mut self) -> &mut crate::database::table_view::TableViewState {
        match self {
            Self::Table(table) => table,
            _ => panic!("expected Table view state"),
        }
    }

    pub(crate) fn as_table_opt(&self) -> Option<&crate::database::table_view::TableViewState> {
        match self {
            Self::Table(table) => Some(table),
            _ => None,
        }
    }

    pub(crate) fn as_table_opt_mut(
        &mut self,
    ) -> Option<&mut crate::database::table_view::TableViewState> {
        match self {
            Self::Table(table) => Some(table),
            _ => None,
        }
    }

    pub(crate) fn as_board(&self) -> Option<&crate::database::board_view::BoardViewState> {
        match self {
            Self::Board(board) => Some(board),
            _ => None,
        }
    }

    pub(crate) fn as_board_mut(
        &mut self,
    ) -> Option<&mut crate::database::board_view::BoardViewState> {
        match self {
            Self::Board(board) => Some(board),
            _ => None,
        }
    }

    pub(crate) fn has_escape_target(&self) -> bool {
        match self {
            Self::Table(table) => table.has_escape_target(),
            Self::Board(board) => board.has_escape_target(),
            Self::Unknown { .. } => false,
        }
    }

    pub(crate) fn clear_transient_interactions(&mut self) {
        match self {
            Self::Table(table) => table.clear_transient_interactions(),
            Self::Board(board) => board.clear_transient_interactions(),
            Self::Unknown { .. } => {}
        }
    }

    pub(crate) fn clear_selection_and_edits(&mut self) {
        match self {
            Self::Table(table) => table.clear_selection_and_edits(),
            Self::Board(board) => board.clear_selection_and_edits(),
            Self::Unknown { .. } => {}
        }
    }

    pub(crate) fn prune_stale_targets(&mut self, live_paths: &HashSet<&str>) {
        match self {
            Self::Table(table) => table.prune_stale_targets(live_paths),
            Self::Board(board) => board.prune_stale_targets(live_paths),
            Self::Unknown { .. } => {}
        }
    }

    pub(crate) fn viewport_size(&self) -> Size<Pixels> {
        match self {
            Self::Table(table) => table.viewport_size.get(),
            Self::Board(board) => board.viewport_size.get(),
            Self::Unknown { .. } => Size::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ActiveOverlay {
    #[default]
    None,
    SourceConfig,
    AddFiles,
    AddView,
    ViewMenu {
        view_id: String,
        renaming: bool,
    },
    BoardLaneMenu {
        lane_key: String,
        option_value: Option<String>,
        renaming: bool,
    },
    BoardAddLane,
    RenameFile {
        path: String,
    },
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
    pub(crate) owner: gpui::EntityId,
    pub(crate) count: usize,
}

pub(crate) struct DatabaseRowDragPreview {
    pub(crate) count: usize,
    pub(crate) path: String,
    pub(crate) title: String,
    pub(crate) offset: Point<Pixels>,
    pub(crate) untrack_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(crate) move_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
    pub(crate) trash_bounds: Arc<Mutex<Option<Bounds<Pixels>>>>,
}

impl Render for DatabaseRowDragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = active_palette();
        let ui_font = ComponentTheme::global(cx).font_family.clone();
        let db_type = DbType::from_cx(cx);
        let mouse = window.mouse_position();
        let over_untrack = self
            .untrack_bounds
            .lock()
            .expect("batch untrack bounds")
            .is_some_and(|b| b.contains(&mouse));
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
        } else if over_untrack {
            (Some(i18n_db::DRAG_UNTRACK.get()), false)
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
