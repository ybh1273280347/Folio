//! GPUI database pane (`.base` file tabs and instant workspace/folder views).

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{EventEmitter, FocusHandle, Focusable, MouseButton, Render, Window};
use gpui_kit::{
    assets::IconName,
    component::{
        Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};

use super::{
    model::{BaseDocument, CellValue, DocumentRow},
    query::{QueryResult, execute_query},
};
use crate::{
    i18n::database as i18n_db,
    markdown::frontmatter::FrontMatterValue,
    tags::Snapshot as TagSnapshot,
    theme::palette as active_palette,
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
            let before_props = self.document.properties.clone();
            self.document.sync_discovered_properties(&self.rows);
            if self.document.properties != before_props {
                // Keep schema in sync without forcing disk dirty unless user edits view/schema.
            }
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
}

impl Render for DatabasePane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = active_palette();
        let bg = gpui_kit::rgb(palette.surface);
        let panel_bg = gpui_kit::rgb(palette.background);
        let border = gpui_kit::rgb(palette.border);
        let text_color = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);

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

        let summary = i18n_db::row_count_summary(
            self.query_result.filtered_rows,
            self.query_result.total_rows,
        );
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
                    .py_1p5()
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
                            .with_size(px(14.))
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

        let mut rows_preview = div().flex_1().min_h_0().p_3().flex().flex_col().gap_1();
        for group in &self.query_result.groups {
            for &row_idx in group.row_indices.iter().take(100) {
                let row = &self.rows[row_idx];
                let path = row.path.clone();
                let open_path = path.clone();
                rows_preview = rows_preview.child(
                    div()
                        .id(SharedString::from(format!("db-preview-row-{path}")))
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .hover(|s| s.bg(panel_bg))
                        .on_click(cx.listener(move |_, ev: &gpui::ClickEvent, _, cx| {
                            cx.emit(DatabaseEvent::OpenDocument {
                                path: open_path.clone(),
                                in_reading_pane: ev.click_count() < 2,
                            });
                        }))
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(text_color)
                                .child(row.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(muted)
                                .child(row.path.clone()),
                        ),
                );
            }
        }

        div()
            .id("database-pane-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(bg)
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(DatabaseEvent::Focus)),
            )
            .when_some(instant_banner, |root, banner| root.child(banner))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(220.)).child(Input::new(&self.search_input)))
                    .child(div().text_size(px(12.)).text_color(muted).child(summary))
                    .child(
                        Button::new("db-refresh")
                            .ghost()
                            .compact()
                            .with_size(px(14.))
                            .icon(crate::ui::icon(IconName::RefreshCw).size(px(14.)))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(DatabaseEvent::RequestRefresh);
                            })),
                    ),
            )
            .child(rows_preview)
            .into_any_element()
    }
}
