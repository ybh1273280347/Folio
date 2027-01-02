//! Window composition, actions and orchestration across Workspace submodules.
mod appearance;
mod build;
mod cards;
mod chrome;
mod database;
mod dialogs;
mod documents;
mod file_tree;
mod graph;
mod latex;
mod layout;
mod panels;
mod pdf_tools;
mod projects;
mod scholar;
mod tags;
mod tools;
mod trash;

pub use chrome::bind_shortcuts;
use chrome::{BuildLogResizeDrag, RightPanelResizeDrag, SidebarResizeDrag, card_resize_handle};

use build::{Build, BuildPanelVisibility};
use cards::CardViews;
use database::DatabaseViews;
use dialogs::{Dialog, DialogButtons, Dialogs};
use documents::{Documents, QuestionPopover};
use file_tree::FileTree;
use graph::GraphViews;
use panels::{RagSyncState, RightPanel, RightPanelView};
use projects::{ProjectMenu, Projects};
use scholar::ScholarView;
use trash::TrashView;
use crate::ai::{AiPane, AiPaneEvent};
use gpui_kit::component::Sizable;
use crate::theme::color as rgb;
use crate::math::MathRenderer;
use crate::preferences::Preferences;
use crate::terminal::{TerminalPane, TerminalPaneEvent};
use crate::{
    files::{self, FileKind, ProjectFile},
    model::{AppSettings, Engine, TERMINAL_PANEL_WIDTH, WorkspaceLocation},
};
use crate::ui::{
    FolioDropdownMenuExt, FolioMenuItem, FolioTooltipExt, PANEL_RADIUS, RADIUS,
    SharedSelectionIndicator, SPACING, with_folio_tooltip,
};
use gpui_kit::{
    assets::IconName,
    base::{Easing, Transition, transition_with_status},
    component::{
        button::{Button, ButtonVariants},
        progress::Progress,
        resizable::{HandleEdge, h_resizable, resizable_panel, resize_handle},
    },
    prelude::FluentBuilder,
    *,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

actions!(
    folio,
    [
        Save,
        SaveAll,
        OpenProject,
        OpenFile,
        Compile,
        SyncTexForward,
        LatexFindReferences,
        LatexRenameSymbol,
        LatexBold,
        LatexEmph,
        LatexInlineMath,
        ToggleSidebar,
        ToggleAi,
        AskAi,
        ToggleTerminal,
        ToggleZen,
        FindFile,
        CloseTab,
        CopyFileTreeItem,
        CutFileTreeItem,
        DuplicateFileTreeItem,
        RenameFileTreeItem,
        CopyFilePath,
        PasteToFileTree,
        EditTags,
        DeleteFileTreeItem,
        UndoFileDelete,
        Dismiss
    ]
);
const MUTED: u32 = 0x787774;
const SIDEBAR_MIN_WIDTH: f32 = 170.0;
const SIDEBAR_MAX_WIDTH: f32 = 520.0;
const SIDEBAR_COLLAPSE_THRESHOLD: f32 = 110.0;
const RIGHT_PANEL_COLLAPSE_OFFSET: f32 = SIDEBAR_MIN_WIDTH - SIDEBAR_COLLAPSE_THRESHOLD;
const SIDEBAR_PEEK_OPEN_DELAY_MS: u64 = folio_ui::PEEK_OPEN_DELAY_MS;
const SIDEBAR_PEEK_CLOSE_DELAY_MS: u64 = folio_ui::PEEK_LEAVE_GRACE_MS;
const NETWORK_REAP_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy)]
struct SidebarDragState {
    start_x: f32,
    start_w: f32,
    will_collapse: bool,
}

#[derive(Clone, Copy)]
struct ZenSnapshot {
    sidebar_open: bool,
    right_panel_open: bool,
    right_panel_maximized: bool,
    build_panels: BuildPanelVisibility,
    was_fullscreen: bool,
}

pub struct Workspace {
    tool_requests: tools::ToolRequests,
    rag_sync: RagSyncState,
    projects: Projects,
    tab_selection: SharedSelectionIndicator<String>,
    tab_more_open: bool,
    tab_more_presence: std::cell::RefCell<crate::ui::MotionPresence>,
    tab_more_scroll: ScrollHandle,
    project_menu: ProjectMenu,
    settings: AppSettings,
    saved_settings: AppSettings,
    settings_modified: Option<std::time::SystemTime>,
    backdrop: appearance::Backdrop,
    preferences: Option<Entity<Preferences>>,
    preferences_sub: Option<Subscription>,
    preferences_close_sub: Option<Subscription>,
    preferences_presence: crate::ui::MotionPresence,
    math: Entity<MathRenderer>,
    show_preferences: bool,
    tags: tags::TagPanel,
    tree: FileTree,
    trash: TrashView,
    cards: CardViews,
    graph: GraphViews,
    database: DatabaseViews,
    scholar: ScholarView,
    documents: Documents,
    latex: crate::latex::LatexSession,
    window_handle: AnyWindowHandle,
    build: Build,
    zen_mode: bool,
    zen_snapshot: Option<ZenSnapshot>,
    terminal: Entity<TerminalPane>,
    ai: Entity<AiPane>,
    question_input: Entity<gpui_kit::component::input::TextareaState>,
    question: Option<QuestionPopover>,
    right_panel: RightPanel,
    sidebar_drag: Option<SidebarDragState>,
    sidebar_collapse_from_w: Option<f32>,
    right_panel_drag: Option<SidebarDragState>,
    right_panel_collapse_from_w: Option<f32>,
    sidebar_peek_open: bool,
    sidebar_peek_trigger_hovered: bool,
    sidebar_peek_bridge_hovered: bool,
    sidebar_peek_panel_hovered: bool,
    sidebar_peek_close_scheduled: bool,
    sidebar_peek_locked_cached: bool,
    sidebar_peek_timer: Task<()>,
    sidebar_peek_presence: crate::ui::MotionPresence,
    log_drag: Option<(f32, f32)>,
    resize_save_task: Task<()>,
    session_flush_in_flight: std::sync::Arc<std::sync::atomic::AtomicBool>,
    last_network_reap: Instant,
    notice: Option<String>,
    notice_until: Option<Instant>,
    notice_open: bool,
    notice_presence: crate::ui::MotionPresence,
    focus: FocusHandle,
    close_requested: bool,
    dialogs: Dialogs,
    pdf_tools: pdf_tools::PdfToolsState,
    image_lightbox: Option<(Entity<crate::image::ImageLightbox>, Subscription)>,
    table_lightbox: Option<(Entity<crate::markdown::TableLightbox>, Subscription)>,
    editor_zoom_hud: crate::ui::ZoomHud,
    _tick: Task<()>,
    _history_escape: Subscription,
}

impl Workspace {
    pub fn new(settings: AppSettings, arguments: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let external_files = !arguments.is_empty() && arguments.iter().all(|path| path.is_file() && files::is_relevant(path));
        let (projects, initial_location) = Projects::load(external_files);
        let math = cx.new(MathRenderer::new);
        math.update(cx, |renderer, cx| renderer.set_appearance(&settings, cx));
        cx.subscribe(&math, |_, _, _: &crate::math::MathReady, cx| {
            cx.notify();
        })
        .detach();
        let terminal = cx.new(|cx| TerminalPane::new(settings.terminal.clone(), settings.theme.palette, cx));
        cx.subscribe_in(&terminal, window, |app, _, event: &TerminalPaneEvent, window, cx| {
            match event {
                TerminalPaneEvent::BackToHub => {
                    app.open_right_panel(RightPanelView::Hub, window, cx);
                    return;
                }
                TerminalPaneEvent::ToggleMaximize => {
                    app.right_panel.toggle_maximized();
                }
            }
            cx.notify();
        })
        .detach();
        let initial_dir = dirs::home_dir().expect("user home");
        let ai = cx.new(|cx| AiPane::new(initial_dir, settings.clone(), math.clone(), window, cx));
        use gpui_kit::component::input::{InputEvent, TextareaState};
        let question_input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 5).submit_on_enter(true)
            .placeholder(crate::i18n::ai::ASK_SELECTION.get()));
        cx.subscribe_in(&question_input, window, |app, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { shift: false, .. } => app.confirm_question(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        }).detach();
        cx.subscribe_in(&ai, window, |app, _, event: &AiPaneEvent, window, cx| match event {
            AiPaneEvent::ReviewTurn {
                session,
                turn,
                root,
                focus_path,
            } => {
                if let Err(error) =
                    app.review_turn(&root, &session, &turn, focus_path.as_deref(), cx)
                {
                    app.report(error, cx);
                }
            }
            AiPaneEvent::UndoTurn {
                session,
                turn,
                root,
            } => {
                if let Err(error) = app.request_undo_turn(&root, &session, &turn, window, cx) {
                    app.report(error, cx);
                }
            }
            AiPaneEvent::QuestionsChanged => {
                app.prune_stale_editing_question(cx);
                app.sync_questions(cx);
            }
            AiPaneEvent::LocateQuestion(question) => {
                use crate::{ai::QuestionSource, canvas::KnowledgeAnchor};
                match &question.source {
                    QuestionSource::Markdown { path, occurrence } => {
                        let anchor = KnowledgeAnchor::MarkdownQuote {
                            path: path.to_string_lossy().into_owned(),
                            occurrence: *occurrence,
                            quote: question.text.clone(),
                            heading_path: vec![],
                            line_hint: None,
                        };
                        app.jump_from_canvas_anchor(path, Some(&anchor), None, None, window, cx);
                    }
                    QuestionSource::Pdf { path, page } => {
                        let anchor = KnowledgeAnchor::PdfPage {
                            path: path.to_string_lossy().into_owned(),
                            page: *page,
                            quote: Some(question.text.clone()),
                        };
                        app.jump_from_canvas_anchor(path, Some(&anchor), None, None, window, cx);
                    }
                    QuestionSource::Source {
                        path,
                        occurrence,
                        start_line,
                        ..
                    } => {
                        app.locate_source_question(
                            path,
                            &question.text,
                            *occurrence,
                            *start_line,
                            window,
                            cx,
                        );
                    }
                    QuestionSource::Answer { .. } => unreachable!("answer navigation stays in the chat"),
                }
            }
            AiPaneEvent::WorkspaceTool(request) => app.dispatch_workspace_tool(request, window, cx),
            AiPaneEvent::UndoTags(items) => app.undo_tag_confirmations(items, cx),
            AiPaneEvent::OpenFile(path) => {
                app.open_path_from_ai(path, window, cx);
            }
            AiPaneEvent::OpenLink(path, anchor) => {
                app.open_local_link(path, anchor.as_deref(), window, cx);
            }
            AiPaneEvent::BackToHub => {
                app.open_right_panel(RightPanelView::Hub, window, cx);
            }
            AiPaneEvent::ToggleMaximize => {
                app.right_panel.toggle_maximized();
                cx.notify();
            }
            AiPaneEvent::OpenMermaidLightbox { tree, image } => {
                app.open_svg_lightbox(tree.clone(), image.clone(), window, cx);
            }
            AiPaneEvent::OpenTableLightbox { markdown } => {
                app.open_table_lightbox(markdown.clone(), window, cx);
            }
        })
        .detach();
        let tree = FileTree::new(window, cx);
        let trash = TrashView::new(window, cx);
        let cards = CardViews::new(math.clone(), &settings, window, cx);
        let graph = GraphViews::new(window, cx);
        let database = DatabaseViews::default();
        let scholar = ScholarView::new(&settings.scholar, window, cx);
        let project_menu = ProjectMenu::new(window, cx);
        let right_panel = RightPanel::new(window, cx);
        let tags = tags::TagPanel::new(window, cx);
        let entity = cx.entity();
        window.on_window_should_close(cx, move |window, cx| {
            entity.update(cx, |app, cx| app.request_close(window, cx))
        });
        let tick = cx.spawn_in(window, async move |this, cx| {
            let mut interval = Duration::from_millis(100);
            loop {
                cx.background_executor().timer(interval).await;
                let mut next = Duration::from_millis(500);
                if this
                    .update_in(cx, |app, window, cx| {
                        app.poll(window, cx);
                        next = app.poll_interval();
                    })
                    .is_err()
                {
                    break;
                }
                interval = next;
            }
        });
        let this = cx.entity().downgrade();
        let workspace_window = window.window_handle();
        // Handle Escape for overlays before their focused inputs consume it.
        let history_escape = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() == workspace_window
                && event.keystroke.modifiers.number_of_modifiers() == 0
            {
                let key = event.keystroke.key.as_str();
                if matches!(key, "escape" | "up" | "down") {
                    let _ = this.update(cx, |app, cx| {
                        if key == "escape" && app.latex.rename.take().is_some() {
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        if key == "escape" && app.latex.references.take().is_some() {
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        if key == "escape" && app.question.take().is_some() {
                            app.sync_questions(cx);
                            app.focus_active_or_workspace(window, cx);
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        if key == "escape" && app.cancel_tab_drag(cx) {
                            cx.stop_propagation();
                            return;
                        }
                        if (app.image_lightbox.is_some() || app.table_lightbox.is_some())
                            && crate::ui::has_open_context_menu()
                        {
                            return;
                        }
                        if key == "escape" && app.table_lightbox.is_some() {
                            app.close_table_lightbox(window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        if key == "escape" && app.image_lightbox.is_some() {
                            app.close_image_lightbox(window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        if key == "escape" && app.pdf_tools.is_open() {
                            app.pdf_tools.dismiss();
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        if key == "escape"
                            && app.database.is_fullscreen()
                            && !app.show_preferences
                            && !app.dialogs.blocks_workspace()
                            && !app.tree.name_dialog_open()
                            && !crate::ui::has_open_context_menu()
                            && !app.database.fullscreen_has_escape_target(cx)
                        {
                            app.close_database_fullscreen(cx);
                            cx.stop_propagation();
                            return;
                        }
                        if key == "escape" && app.close_revision_menu(window, cx) {
                            cx.stop_propagation();
                            return;
                        }
                        if key == "escape" && app.is_project_menu_open() {
                            app.close_project_menu(cx);
                            cx.stop_propagation();
                            return;
                        }
                        if app.handle_tag_keys(key, window, cx) {
                            cx.stop_propagation();
                            return;
                        }
                        app.handle_right_panel_keys(key, window, cx);
                    });
                }
            }
        });
        cx.on_app_quit(|_, _| {
            let _ = crate::storage::flush_pending_workspace_sessions();
            crate::storage::close_all_metadata_dbs();
            folio_history::close_all();
            crate::rag::client::shutdown_managed_servers();
            async {}
        })
        .detach();
        let mut app = Self {
            tool_requests: tools::ToolRequests::default(),
            rag_sync: RagSyncState::default(),
            projects,
            tab_selection: SharedSelectionIndicator::default(),
            tab_more_open: false,
            tab_more_presence: std::cell::RefCell::new(crate::ui::MotionPresence::default()),
            tab_more_scroll: ScrollHandle::new(),
            project_menu,
            saved_settings: settings.clone(),
            settings_modified: None,
            settings,
            backdrop: appearance::Backdrop::default(),
            preferences: None,
            preferences_sub: None,
            preferences_close_sub: None,
            preferences_presence: crate::ui::MotionPresence::default(),
            math,
            show_preferences: false,
            tags,
            tree,
            trash,
            cards,
            graph,
            database,
            scholar,
            documents: Documents::default(),
            latex: crate::latex::LatexSession::default(),
            window_handle: window.window_handle(),
            build: Build::default(),
            zen_mode: false,
            zen_snapshot: None,
            terminal,
            ai,
            question_input,
            question: None,
            right_panel,
            sidebar_drag: None,
            sidebar_collapse_from_w: None,
            right_panel_drag: None,
            right_panel_collapse_from_w: None,
            sidebar_peek_open: false,
            sidebar_peek_trigger_hovered: false,
            sidebar_peek_bridge_hovered: false,
            sidebar_peek_panel_hovered: false,
            sidebar_peek_close_scheduled: false,
            sidebar_peek_locked_cached: false,
            sidebar_peek_timer: Task::ready(()),
            sidebar_peek_presence: crate::ui::MotionPresence::default(),
            log_drag: None,
            resize_save_task: Task::ready(()),
            session_flush_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            last_network_reap: Instant::now(),
            notice: None,
            notice_until: None,
            notice_open: false,
            notice_presence: crate::ui::MotionPresence::default(),
            focus: cx.focus_handle(),
            close_requested: false,
            dialogs: Dialogs::default(),
            pdf_tools: pdf_tools::PdfToolsState::default(),
            image_lightbox: None,
            table_lightbox: None,
            editor_zoom_hud: crate::ui::ZoomHud::default(),
            _tick: tick,
            _history_escape: history_escape,
        };
        let result = match initial_location {
            WorkspaceLocation::Default => app.select_project("__folio_default", window, cx),
            WorkspaceLocation::Project(id) => app.select_project(&id, window, cx),
            WorkspaceLocation::LooseFiles => app.select_loose_files(window, cx),
        };
        if let Err(error) = result {
            app.report(error, cx);
        }
        if !arguments.is_empty() {
            app.open_paths(arguments, true, window, cx);
        }
        app.focus.focus(window, cx);
        app
    }

    fn is_sidebar_open(&self) -> bool {
        self.settings.sidebar_open
    }

    fn schedule_resize_save(&mut self, cx: &mut Context<Self>) {
        self.resize_save_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |app, cx| {
                app.persist_settings(cx);
            });
        });
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.dismiss_sidebar_peek(cx);
        self.settings.sidebar_open = !self.settings.sidebar_open;
        if !self.settings.sidebar_open {
            self.tree.dismiss_overlays();
            self.trash.dismiss();
        }
        self.persist_settings(cx);
        cx.notify();
    }

    pub(super) fn toggle_tab_more(&mut self, cx: &mut Context<Self>) {
        self.tab_more_open = !self.tab_more_open;
        if self.tab_more_open {
            self.tab_more_scroll.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    pub(super) fn close_tab_more(&mut self, cx: &mut Context<Self>) {
        if self.tab_more_open {
            self.tab_more_open = false;
            cx.notify();
        }
    }

    fn can_peek_sidebar(&self) -> bool {
        !self.settings.sidebar_open
            && !self.zen_mode
            && !self.documents.has_active_webview()
    }

    fn sidebar_peek_locked(&self, window: &Window, cx: &App) -> bool {
        self.is_project_menu_open()
            || self.trash.is_open()
            || crate::ui::has_open_context_menu()
            || gpui_kit::base::GlobalState::is_in_deferred_context(cx)
            || self.tree.is_peek_locked(window, cx)
    }

    fn is_sidebar_peek_hovered(&self) -> bool {
        self.sidebar_peek_trigger_hovered
            || self.sidebar_peek_bridge_hovered
            || self.sidebar_peek_panel_hovered
    }

    pub(super) fn dismiss_sidebar_peek(&mut self, cx: &mut Context<Self>) {
        let was_open = self.sidebar_peek_open;
        self.sidebar_peek_open = false;
        self.sidebar_peek_trigger_hovered = false;
        self.sidebar_peek_bridge_hovered = false;
        self.sidebar_peek_panel_hovered = false;
        self.sidebar_peek_close_scheduled = false;
        self.sidebar_peek_timer = Task::ready(());
        if was_open {
            cx.notify();
        }
    }

    pub(super) fn on_sidebar_peek_trigger_hover(
        &mut self,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_peek_trigger_hovered = hovered;
        if hovered {
            if !self.can_peek_sidebar() {
                return;
            }
            self.sidebar_peek_close_scheduled = false;
            if self.sidebar_peek_open {
                self.sidebar_peek_timer = Task::ready(());
                crate::ui::hide_window_tooltip(window, cx);
                return;
            }
            if crate::ui::is_instant_hover_modifier(window.modifiers()) {
                self.sidebar_peek_timer = Task::ready(());
                self.sidebar_peek_open = true;
                crate::ui::hide_window_tooltip(window, cx);
                cx.notify();
                return;
            }
            self.sidebar_peek_timer = cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(SIDEBAR_PEEK_OPEN_DELAY_MS))
                    .await;
                let _ = this.update_in(cx, |app, window, cx| {
                    if app.sidebar_peek_trigger_hovered && app.can_peek_sidebar() {
                        app.sidebar_peek_open = true;
                        crate::ui::hide_window_tooltip(window, cx);
                        cx.notify();
                    }
                });
            });
        } else if self.sidebar_peek_open {
            if !self.is_sidebar_peek_hovered() {
                self.schedule_sidebar_peek_close(cx);
            }
        } else {
            self.sidebar_peek_timer = Task::ready(());
        }
    }

    fn flush_pending_sidebar_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_peek_trigger_hovered && !self.sidebar_peek_open && self.can_peek_sidebar() {
            self.sidebar_peek_close_scheduled = false;
            self.sidebar_peek_timer = Task::ready(());
            self.sidebar_peek_open = true;
            crate::ui::hide_window_tooltip(window, cx);
            cx.notify();
        }
    }

    fn on_sidebar_peek_bridge_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.sidebar_peek_bridge_hovered = hovered;
        if hovered {
            self.sidebar_peek_close_scheduled = false;
            self.sidebar_peek_timer = Task::ready(());
        } else if self.sidebar_peek_open && !self.is_sidebar_peek_hovered() {
            self.schedule_sidebar_peek_close(cx);
        }
    }

    fn on_sidebar_peek_panel_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.sidebar_peek_panel_hovered = hovered;
        if hovered {
            self.sidebar_peek_close_scheduled = false;
            self.sidebar_peek_timer = Task::ready(());
        } else if self.sidebar_peek_open && !self.is_sidebar_peek_hovered() {
            self.schedule_sidebar_peek_close(cx);
        }
    }

    fn schedule_sidebar_peek_close(&mut self, cx: &mut Context<Self>) {
        self.sidebar_peek_close_scheduled = true;
        self.sidebar_peek_timer = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SIDEBAR_PEEK_CLOSE_DELAY_MS))
                .await;
            let _ = this.update(cx, |app, cx| {
                app.sidebar_peek_close_scheduled = false;
                if !app.sidebar_peek_open || app.is_sidebar_peek_hovered() {
                    return;
                }
                if app.sidebar_peek_locked_cached || crate::ui::has_open_context_menu() {
                    return;
                }
                app.sidebar_peek_open = false;
                cx.notify();
            });
        });
    }

    fn finish_sidebar_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.sidebar_drag.take() else {
            return;
        };
        if drag.will_collapse {
            self.sidebar_collapse_from_w = Some(SIDEBAR_MIN_WIDTH);
            self.settings.sidebar_width = drag.start_w;
            self.settings.sidebar_open = false;
            self.dismiss_sidebar_peek(cx);
            self.persist_settings(cx);
            cx.notify();
        }
    }

    fn finish_right_panel_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.right_panel_drag.take() else {
            return;
        };
        if drag.will_collapse {
            self.right_panel_collapse_from_w = Some(*TERMINAL_PANEL_WIDTH.start());
            self.settings.terminal.panel_width = drag.start_w;
            self.close_right_panel(window, cx);
            self.persist_settings(cx);
        }
    }

    fn focus_active_or_workspace(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_document_tab(self.documents.active(), window, cx) {
            self.focus.focus(window, cx);
        }
    }

    fn toggle_zen_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.zen_mode {
            let snapshot = ZenSnapshot {
                sidebar_open: self.settings.sidebar_open,
                right_panel_open: self.right_panel.is_open(),
                right_panel_maximized: self.right_panel.is_maximized(),
                build_panels: self.build.panel_visibility(),
                was_fullscreen: window.is_fullscreen(),
            };
            self.zen_snapshot = Some(snapshot);
            self.zen_mode = true;
            self.close_project_menu(cx);
            self.trash.dismiss();
            self.dismiss_sidebar_peek(cx);
            self.settings.sidebar_open = false;
            self.suspend_right_panel(cx);
            self.build.set_panel_visibility(BuildPanelVisibility::default());
            self.notice_open = false;
            self.notice_until = None;
            if !window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            self.documents.set_zen_mode(self.zen_mode, cx);
            if snapshot.right_panel_open || !self.focus.contains_focused(window, cx) {
                self.focus_active_or_workspace(window, cx);
            }
            cx.notify();
            return;
        }

        self.zen_mode = false;
        if let Some(snapshot) = self.zen_snapshot.take() {
            self.settings.sidebar_open = snapshot.sidebar_open;
            self.build.set_panel_visibility(snapshot.build_panels);
            if snapshot.right_panel_open {
                self.resume_right_panel(snapshot.right_panel_maximized, window, cx);
            } else if self.right_panel.is_open() {
                self.close_right_panel(window, cx);
            }
            if window.is_fullscreen() != snapshot.was_fullscreen {
                window.toggle_fullscreen();
            }
        }
        self.documents.set_zen_mode(self.zen_mode, cx);
        if !self.focus.contains_focused(window, cx) {
            self.focus_active_or_workspace(window, cx);
        }
        cx.notify();
    }

    fn open_path_from_ai(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(resolved) = dunce::canonicalize(path) else {
            self.report(crate::i18n::workspace::err_file_not_found(path), cx);
            return;
        };
        if resolved.is_dir() {
            self.open_local_externally(&resolved, None, cx);
            return;
        }
        if !resolved.is_file() {
            self.report(crate::i18n::workspace::err_unsupported_open(&resolved), cx);
            return;
        }
        if !files::is_relevant(&resolved) {
            self.open_local_externally(&resolved, None, cx);
            return;
        }
        if let Some(canonical_root) = self.canonical_project_root()
            && let Ok(relative) = resolved.strip_prefix(&canonical_root)
        {
            let key = relative.to_string_lossy().replace('\\', "/");
            let file = ProjectFile {
                kind: FileKind::for_open_path(&resolved),
                path: key,
            };
            if let Err(error) = self.open_file(&file, window, cx) {
                self.report(error, cx);
            }
            return;
        }
        if let Err(error) = self.open_standalone_file(&resolved, window, cx) {
            self.report(error, cx);
        }
    }

    fn report(&mut self, error: impl std::fmt::Display, cx: &mut Context<Self>) {
        self.notice = Some(error.to_string());
        self.notice_until = Some(Instant::now() + Duration::from_millis(2000));
        self.notice_open = true;
        cx.notify();
    }
    fn export_pdf(&mut self, source: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(crate::i18n::workspace::DIALOG_EXPORT_PDF.get())
            .set_file_name(
                source
                    .file_name()
                    .expect("PDF has filename")
                    .to_string_lossy(),
            )
            .add_filter("PDF", &["pdf"]);
        self.dialogs.set_native_open(true);
        let app_entity = cx.entity();
        window
            .spawn(cx, async move |cx| {
                let result = if let Some(destination) = dialog.save_file().await {
                    std::fs::copy(&source, destination.path()).map(|_| ())
                } else {
                    Ok(())
                };
                let _ = app_entity.update(cx, |app, cx| {
                    app.dialogs.set_native_open(false);
                    if let Err(error) = result {
                        app.report(error, cx);
                    }
                });
            })
            .detach();
    }
    fn confirm_drafts(
        &mut self,
        cx: &mut Context<Self>,
        retry: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> bool {
        if !self.documents.has_unsaved_drafts()
            && !self.dialogs.has_response(Dialog::Drafts)
        {
            return true;
        }
        match self.ask(
            Dialog::Drafts,
            crate::i18n::workspace::DIALOG_UNSAVED_ALL_TITLE.get().into(),
            String::new(),
            DialogButtons::SaveDiscardCancel,
            cx,
            retry,
        ) {
            Some(rfd::MessageDialogResult::Yes) => self.save_all(cx),
            Some(rfd::MessageDialogResult::No) => true,
            _ => false,
        }
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.confirm_drafts(cx, |app, window, cx| {
            if app.request_close(window, cx) {
                window.remove_window();
            }
        }) {
            return false;
        }
        if self.build.is_running() {
            // Let the build worker terminate latexmk's child process tree before exit.
            self.build.cancel();
            self.close_requested = true;
            return false;
        }
        self.recycle_unused_on_departure(window, cx);
        self.cancel_rag_sync();
        let _ = crate::storage::flush_pending_workspace_sessions();
        crate::storage::close_all_metadata_dbs();
        folio_history::close_all();
        crate::rag::client::shutdown_managed_servers();
        self.release_all_html_panes(window, cx);
        self.release_all_drawio_panes(window, cx);
        true
    }

    fn poll_interval(&self) -> Duration {
        let fast = self.build.is_busy()
            || self.rag_sync.has_fast_poll_work()
            || self.notice_until.is_some()
            || self.documents.has_fast_poll_work()
            || crate::storage::has_pending_workspace_sessions();
        if fast {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(500)
        }
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::storage::should_flush_workspace_sessions()
            && !self
                .session_flush_in_flight
                .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            let in_flight = self.session_flush_in_flight.clone();
            cx.background_spawn(async move {
                let _ = crate::storage::flush_pending_workspace_sessions();
                in_flight.store(false, std::sync::atomic::Ordering::Release);
            })
            .detach();
        }
        match self.projects.sync_loose_files() {
            Ok(true) => cx.notify(),
            Ok(false) => {}
            Err(error) => self.report(error, cx),
        }
        #[cfg(windows)]
        if let Some(path) = self.projects.file_events.iter()
            .find_map(|(path, event)| event.requested().then(|| path.clone()))
        {
            window.activate_window();
            if self.documents.tabs().contains(&path) && self.projects.loose_files.contains(&path) {
                self.activate_tab(&path, window, cx);
            } else if let Err(error) = self.open_standalone_file(Path::new(&path), window, cx) {
                self.report(error, cx);
            }
        }
        if let Err(error) = self.sync_preferences(window, cx) {
            self.report(error, cx);
        }
        if self.last_network_reap.elapsed() >= NETWORK_REAP_INTERVAL {
            self.last_network_reap = Instant::now();
            cx.background_spawn(async {
                #[cfg(windows)]
                crate::http::reap_idle_sessions();
                crate::rag::client::reap_idle_servers();
                crate::storage::reap_idle_metadata_connections();
                folio_history::reap_idle();
            })
            .detach();
        }
        self.poll_trash(cx);
        self.poll_rag(cx);
        if self
            .notice_until
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.notice_open = false;
            self.notice_until = None;
            cx.notify();
        }
        self.poll_documents(window, cx);
        if self.poll_build(window, cx) {
            return;
        }
        self.documents.poll_web_panes(window, cx);
    }

    fn render_work_area_drop_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let dark = palette.is_dark();
        let accent = gpui_kit::rgb(palette.accent);
        let can_split = !self.zen_mode && self.tree.dragged_files_can_split();
        let bounds = self.tree.work_area_drop_bounds();
        if !can_split {
            bounds.lock().expect("work area drop bounds").split = None;
        }
        let bounds_main = bounds.clone();
        let main_zone = div()
            .id("work-area-drop-main")
            .relative()
            .flex_1()
            .h_full()
            .drag_over::<crate::terminal::DraggedPaths>(move |style, _, _, _| {
                let style = style
                    .bg(accent.opacity(if dark { 0.18 } else { 0.13 }))
                    .border_color(accent.opacity(if dark { 0.55 } else { 0.45 }));
                if can_split {
                    style.border_r_2()
                } else {
                    style.border_2()
                }
            })
            .on_drop(cx.listener(|app, dragged: &crate::terminal::DraggedPaths, window, cx| {
                app.drop_files_to_main_tab(dragged, window, cx);
            }))
            .child(
                canvas(
                    move |area, _, _| {
                        bounds_main.lock().expect("work area drop bounds").main = Some(area);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        let split_zone = can_split.then(|| {
            let bounds_split = bounds.clone();
            div()
                .id("work-area-drop-split")
                .relative()
                .flex_1()
                .h_full()
                .drag_over::<crate::terminal::DraggedPaths>(move |style, _, _, _| {
                    style
                        .bg(accent.opacity(if dark { 0.22 } else { 0.16 }))
                        .border_l_2()
                        .border_color(accent.opacity(if dark { 0.65 } else { 0.55 }))
                })
                .on_drop(cx.listener(|app, dragged: &crate::terminal::DraggedPaths, window, cx| {
                    app.drop_files_to_split_pane(dragged, window, cx);
                }))
                .child(
                    canvas(
                        move |area, _, _| {
                            bounds_split.lock().expect("work area drop bounds").split = Some(area);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
        });
        div()
            .id("work-area-drop-overlay")
            .absolute()
            .inset_0()
            .flex()
            .size_full()
            .child(main_zone)
            .when_some(split_zone, |overlay, split| overlay.child(split))
            .into_any_element()
    }
}

fn button(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Stateful<Div> {
    crate::ui::button(id, text)
}
