//! Window composition, actions and orchestration across Workspace submodules.
mod appearance;
mod build;
mod database;
mod dialogs;
mod documents;
mod file_tree;
mod graph;
mod panels;
mod projects;
mod tags;
mod tools;
mod trash;
use build::{Build, BuildPanelVisibility};
use database::DatabaseViews;
use dialogs::{Dialog, DialogButtons, Dialogs};
use documents::Documents;
use file_tree::FileTree;
use graph::GraphViews;
use panels::{RagSyncState, RightPanel, RightPanelView};
use projects::{ProjectMenu, Projects};
use trash::TrashView;
use crate::ai::{AiPane, AiPaneEvent};
use gpui_kit::component::Sizable;
use crate::theme::color as rgb;
use crate::math::MathRenderer;
use crate::preferences::Preferences;
use crate::terminal::{TerminalPane, TerminalPaneEvent};
use crate::{
    files::{self, FileKind, ProjectFile},
    model::{AppSettings, Engine, Project, TERMINAL_PANEL_WIDTH, WorkspaceLocation},
};
use crate::ui::{
    FolioContextMenuExt, FolioDropdownMenuExt, FolioMenuItem, PANEL_RADIUS, RADIUS, SharedSelectionIndicator, SPACING,
};
use gpui_kit::{
    assets::IconName,
    base::{Easing, ResizeHandleState, Transition, transition, transition_with_status},
    component::{
        ActiveTheme as _,
        button::{Button, ButtonVariants},
        progress::Progress,
        resizable::{HandleEdge, h_resizable, resizable_panel, resize_handle},
    },
    prelude::FluentBuilder,
    *,
};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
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
        ToggleSidebar,
        ToggleAi,
        AskAi,
        ToggleTerminal,
        ToggleZen,
        FindFile,
        CloseTab,
        CopyFilePath,
        PasteToFileTree,
        EditTags,
        DeleteFileTreeItem,
        UndoFileDelete,
        Dismiss
    ]
);
const MUTED: u32 = 0x787774;
pub(super) const RAIL_WIDTH: f32 = 40.0;
const SIDEBAR_MIN_WIDTH: f32 = 170.0;
const SIDEBAR_MAX_WIDTH: f32 = 520.0;
const SIDEBAR_COLLAPSE_THRESHOLD: f32 = 110.0;
const RIGHT_PANEL_COLLAPSE_OFFSET: f32 = SIDEBAR_MIN_WIDTH - SIDEBAR_COLLAPSE_THRESHOLD;
const SIDEBAR_PEEK_OPEN_DELAY_MS: u64 = 70;
const SIDEBAR_PEEK_CLOSE_DELAY_MS: u64 = 130;
const NETWORK_REAP_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy)]
struct SidebarDragState {
    start_x: f32,
    start_w: f32,
    will_collapse: bool,
}

fn card_resize_handle<T: 'static, E: 'static + Render>(
    id: impl Into<ElementId>,
    axis: Axis,
    zen_mode: bool,
) -> gpui_kit::base::ResizeHandle<T, E> {
    if zen_mode {
        return resize_handle(id, axis);
    }
    // Rounded cards already carry their own hairline border, and the handle's
    // full-height divider line would otherwise run straight past the rounded
    // corners. Keep only the drag pill while engaged, and draw nothing at rest.
    let appearance: gpui_kit::base::ResizeHandleRenderer = Rc::new(|handle, window, cx| {
        let state = handle.state();
        if matches!(state, ResizeHandleState::Idle) {
            return Some(Empty.into_any_element());
        }
        let axis = handle.axis();
        let (target_length, target_opacity) = match state {
            ResizeHandleState::Idle => (px(0.), 0.),
            ResizeHandleState::Hovered => (px(20.), 0.35),
            ResizeHandleState::Pressed => (px(28.), 0.6),
            ResizeHandleState::Dragging => (px(44.), 0.9),
        };
        let motion = cx.theme().motion_tokens();
        let policy = Transition::new(motion.duration_fast).easing(motion.easing_move.clone());
        let length = transition(
            "resizable-handle-indicator-length",
            target_length,
            policy.clone(),
            window,
            cx,
        );
        let opacity = transition(
            "resizable-handle-indicator-opacity",
            target_opacity,
            policy,
            window,
            cx,
        )
        .clamp(0., 1.);
        let band = div().flex_none().flex().map(|band| match axis {
            Axis::Horizontal => band.w(px(1.)).h_full().items_center(),
            _ => band.h(px(1.)).w_full().items_start().justify_center(),
        });
        Some(
            band.when(length > px(0.5), |band| {
                let pill = div()
                    .flex_none()
                    .rounded(cx.theme().radius_full())
                    .bg(cx.theme().muted_foreground)
                    .opacity(opacity)
                    .map(|pill| match axis {
                        Axis::Horizontal => pill
                            .w(px(3.))
                            .h(length)
                            .ml((px(3.) - px(1.)) * -0.5),
                        _ => pill
                            .h(px(3.))
                            .w(length)
                            .mt((px(3.) - px(1.)) * -0.5),
                    });
                band.child(match handle.edge() {
                    Some(_) => deferred(pill).into_any_element(),
                    None => pill.into_any_element(),
                })
            })
            .into_any_element(),
        )
    });
    gpui_kit::base::resize_handle(id, axis).with_appearance(appearance)
}

#[derive(Clone)]
struct SidebarResizeDrag;

impl Render for SidebarResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone)]
struct RightPanelResizeDrag;

impl Render for RightPanelResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone)]
struct BuildLogResizeDrag;

impl Render for BuildLogResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub fn bind_shortcuts(settings: &AppSettings, cx: &mut App) {
    let mut bindings = vec![
        KeyBinding::new("ctrl-c", gpui_kit::component::input::Copy, Some("FolioPdf")),
        KeyBinding::new("ctrl-c", CopyFilePath, Some("FolioFileTree")),
        KeyBinding::new("ctrl-v", PasteToFileTree, Some("FolioFileTree")),
        KeyBinding::new("alt-t", EditTags, Some("FolioFileTree")),
        KeyBinding::new("delete", DeleteFileTreeItem, Some("FolioFileTree")),
        KeyBinding::new("ctrl-z", UndoFileDelete, Some("FolioFileTree")),
        KeyBinding::new("escape", Dismiss, Some("!GpuiXterm")),
    ];
    fn push_key<A: Action>(
        bindings: &mut Vec<KeyBinding>,
        key: String,
        action: A,
        ctx: Option<&'static str>,
    ) {
        let trimmed = key.trim().to_owned();
        if !trimmed.is_empty() {
            let static_key: &'static str = Box::leak(trimmed.into_boxed_str());
            // GPUI evaluates the negation across the complete focus context stack.
            // Workspace shortcuts must not steal control sequences from a TUI.
            bindings.push(KeyBinding::new(static_key, action, ctx.or(Some("!GpuiXterm"))));
        }
    }
    push_key(&mut bindings, settings.key_for("save"), Save, None);
    push_key(&mut bindings, settings.key_for("save_all"), SaveAll, None);
    push_key(
        &mut bindings,
        settings.key_for("open_project"),
        OpenProject,
        None,
    );
    push_key(&mut bindings, settings.key_for("open_file"), OpenFile, None);
    push_key(&mut bindings, settings.key_for("compile"), Compile, None);
    push_key(
        &mut bindings,
        settings.key_for("toggle_sidebar"),
        ToggleSidebar,
        None,
    );
    push_key(&mut bindings, settings.key_for("find_file"), FindFile, None);
    push_key(&mut bindings, settings.key_for("close_tab"), CloseTab, None);
    // Panel shortcuts remain available inside terminal TUIs, unlike document-editing shortcuts.
    push_key(&mut bindings, settings.key_for("toggle_ai"), ToggleAi, Some("FolioWorkspace"));
    push_key(&mut bindings, settings.key_for("ask_ai"), AskAi, None);
    push_key(&mut bindings, settings.key_for("toggle_terminal"), ToggleTerminal, Some("FolioWorkspace"));
    push_key(&mut bindings, settings.key_for("toggle_zen"), ToggleZen, Some("FolioWorkspace"));
    push_key(
        &mut bindings,
        settings.key_for("toggle_source"),
        crate::markdown::ToggleSource,
        None,
    );
    push_key(
        &mut bindings,
        settings.key_for("md_bold"),
        markdown_editor::ToggleBold,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_italic"),
        markdown_editor::ToggleItalic,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_underline"),
        markdown_editor::ToggleUnderline,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_strikethrough"),
        markdown_editor::ToggleStrikethrough,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_code"),
        markdown_editor::ToggleCode,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_highlight"),
        markdown_editor::ToggleHighlight,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_link"),
        markdown_editor::EditLink,
        Some("BlockEditor"),
    );
    push_key(
        &mut bindings,
        settings.key_for("md_find"),
        crate::markdown::FindInDocument,
        Some("FolioMarkdownVisual"),
    );
    bindings.push(KeyBinding::new(
        "ctrl-h",
        crate::markdown::ReplaceInDocument,
        Some("FolioMarkdownVisual"),
    ));
    cx.bind_keys(bindings);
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
    project_selection: SharedSelectionIndicator<String>,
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
    graph: GraphViews,
    database: DatabaseViews,
    documents: Documents,
    window_handle: AnyWindowHandle,
    build: Build,
    zen_mode: bool,
    zen_snapshot: Option<ZenSnapshot>,
    terminal: Entity<TerminalPane>,
    ai: Entity<AiPane>,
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
    log_drag: Option<(f32, f32)>,
    resize_save_task: Task<()>,
    last_network_reap: Instant,
    notice: Option<String>,
    notice_until: Option<Instant>,
    notice_open: bool,
    notice_presence: crate::ui::MotionPresence,
    focus: FocusHandle,
    close_requested: bool,
    dialogs: Dialogs,
    image_lightbox: Option<(Entity<crate::image::ImageLightbox>, Subscription)>,
    editor_zoom_hud: crate::ui::ZoomHud,
    _tick: Task<()>,
    _history_escape: Subscription,
}

impl Workspace {
    pub fn new(settings: AppSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (projects, initial_location) = Projects::load();
        let math = cx.new(MathRenderer::new);
        math.update(cx, |renderer, cx| renderer.set_appearance(&settings, cx));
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
        cx.subscribe_in(&ai, window, |app, _, event: &AiPaneEvent, window, cx| match event {
            AiPaneEvent::WorkspaceTool(request) => app.dispatch_workspace_tool(request, window, cx),
            AiPaneEvent::UndoTags(items) => app.undo_tag_confirmations(items, cx),
            AiPaneEvent::OpenFile(path) => {
                app.open_path_from_ai(path, window, cx);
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
        })
        .detach();
        let tree = FileTree::new(window, cx);
        let trash = TrashView::new(window, cx);
        let graph = GraphViews::new(window, cx);
        let database = DatabaseViews::default();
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
                        if app.image_lightbox.is_some() && crate::ui::has_open_context_menu() {
                            return;
                        }
                        if key == "escape" && app.image_lightbox.is_some() {
                            app.close_image_lightbox(window, cx);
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
            crate::rag::client::shutdown_managed_servers();
            async {}
        })
        .detach();
        let mut app = Self {
            tool_requests: tools::ToolRequests::default(),
            rag_sync: RagSyncState::default(),
            projects,
            project_selection: SharedSelectionIndicator::default(),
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
            graph,
            database,
            documents: Documents::default(),
            window_handle: window.window_handle(),
            build: Build::default(),
            zen_mode: false,
            zen_snapshot: None,
            terminal,
            ai,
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
            log_drag: None,
            resize_save_task: Task::ready(()),
            last_network_reap: Instant::now(),
            notice: None,
            notice_until: None,
            notice_open: false,
            notice_presence: crate::ui::MotionPresence::default(),
            focus: cx.focus_handle(),
            close_requested: false,
            dialogs: Dialogs::default(),
            image_lightbox: None,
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
        let arguments: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
        // Windows launches a fresh process for the first GPUI Jump List task.
        #[cfg(windows)]
        let arguments = if arguments == [Path::new("--dock-action"), Path::new("0")] {
            Vec::new()
        } else {
            arguments
        };
        if !arguments.is_empty() {
            app.open_paths(arguments, window, cx);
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
            && !self.trash.is_open()
            && !self.documents.has_active_webview()
    }

    fn sidebar_peek_locked(&self, window: &Window, cx: &App) -> bool {
        crate::ui::has_open_context_menu() || self.tree.is_peek_locked(window, cx)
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

    pub(super) fn on_sidebar_peek_trigger_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.sidebar_peek_trigger_hovered = hovered;
        if hovered {
            if !self.can_peek_sidebar() {
                return;
            }
            self.sidebar_peek_close_scheduled = false;
            if self.sidebar_peek_open {
                self.sidebar_peek_timer = Task::ready(());
                return;
            }
            self.sidebar_peek_timer = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(SIDEBAR_PEEK_OPEN_DELAY_MS))
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.sidebar_peek_trigger_hovered && app.can_peek_sidebar() {
                        app.sidebar_peek_open = true;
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
        self.flush_all_markdown_panes(cx);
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
        self.cancel_rag_sync();
        crate::rag::client::shutdown_managed_servers();
        self.release_all_html_panes(window, cx);
        self.release_all_drawio_panes(window, cx);
        true
    }

    fn poll_interval(&self) -> Duration {
        let fast = self.build.is_busy()
            || self.rag_sync.has_fast_poll_work()
            || self.notice_until.is_some()
            || self.documents.has_fast_poll_work();
        if fast {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(500)
        }
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.sync_preferences(window, cx) {
            self.report(error, cx);
        }
        if self.last_network_reap.elapsed() >= NETWORK_REAP_INTERVAL {
            self.last_network_reap = Instant::now();
            cx.background_spawn(async {
                #[cfg(windows)]
                crate::http::reap_idle_sessions();
                crate::rag::client::reap_idle_servers();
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

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.show_preferences
            && self.preferences_presence.resting_closed()
            && self.preferences.is_some()
        {
            self.preferences = None;
            self.preferences_sub = None;
            self.preferences_close_sub = None;
        }
        if !self.notice_open && self.notice_presence.resting_closed() && self.notice.is_some() {
            self.notice = None;
        }
        // New sessions follow the active workspace; live shells retain their cwd.
        let directory = self.terminal_directory();
        self.terminal.update(cx, |pane, _| pane.set_directory(directory.clone()));
        let active_file = self.focused_attached_file();
        let project_name = self.active_project_name();
        self.ai.update(cx, |pane, cx| {
            pane.set_directory(directory, cx);
            pane.set_project_name(project_name, cx);
            pane.set_active_file(active_file, cx);
        });
        let exports: Vec<_> = self
            .build
            .capture()
            .into_iter()
            .filter_map(|pane| pane.read(cx).export_element())
            .collect();
        let trash_open = self.trash.is_open();
        let graph_open = self.graph.is_open();
        let database_open = self.database.is_open();
        let modal_open = trash_open || graph_open || database_open || self.show_preferences
            || self.is_project_menu_open()
            || self.tags.is_editing()
            || self.tree.name_dialog_open()
            || self.dialogs.blocks_workspace()
            || self.image_lightbox.is_some();
        let right_panel_visible = self.right_panel.is_open();
        let maximized = right_panel_visible && self.right_panel.is_maximized();
        let has_active_drag = cx.has_active_drag();
        self.tree.sync_drag_state(has_active_drag);
        let dragging_files = self.tree.is_dragging_files(has_active_drag);
        let show_work_area_drop = dragging_files && !modal_open && !maximized;
        if dragging_files && !show_work_area_drop {
            self.tree.clear_work_area_drop_bounds();
        }
        // Native WebView2 child windows sit above GPUI and would intercept the drop.
        self.documents.sync_pane_visibility(
            self.zen_mode, trash_open || graph_open || database_open, modal_open || show_work_area_drop, window, cx,
        );
        self.build.sync_preview_visibility(!self.zen_mode && !trash_open && !graph_open && !database_open, window, cx);
        let engine = self.projects.directory().map(|project| project.engine);
        let engine_app = cx.entity();
        let main_app = cx.entity();
        let main_label = self.projects.directory()
            .map(|project| project.main_file.clone())
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| crate::i18n::workspace::SELECT_MAIN_FILE.get().into());
        let main_files: Vec<_> = self
            .tree.files()
            .iter()
            .filter(|file| files::is_tex(Path::new(&file.path)))
            .map(|file| file.path.clone())
            .collect();
        if self.sidebar_drag.is_some() && !cx.has_active_drag() {
            self.finish_sidebar_drag(cx);
        }
        if self.right_panel_drag.is_some() && !cx.has_active_drag() {
            self.finish_right_panel_drag(window, cx);
        }
        let peek_locked = self.sidebar_peek_locked(window, cx);
        self.sidebar_peek_locked_cached = peek_locked;
        if self.sidebar_peek_open {
            if !self.can_peek_sidebar() {
                self.dismiss_sidebar_peek(cx);
            } else if !self.is_sidebar_peek_hovered()
                && !peek_locked
                && !self.sidebar_peek_close_scheduled
            {
                self.schedule_sidebar_peek_close(cx);
            }
        }
        let resize_app = cx.entity();
        let sidebar_visible = self.is_sidebar_open();
        let sidebar_will_collapse = self.sidebar_drag.is_some_and(|drag| drag.will_collapse);
        let right_will_collapse = self.right_panel_drag.is_some_and(|drag| drag.will_collapse);
        let sidebar_target_w = self
            .settings
            .sidebar_width
            .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
        let right_target_w = self.settings.terminal.panel_width;
        // Drag-to-collapse continues the user's closing gesture immediately;
        // button toggles ease into the first frames so the document doesn't jump.
        let sidebar_policy = if !sidebar_visible && self.sidebar_collapse_from_w.is_some() {
            Transition::new(Duration::from_millis(180)).easing(Easing::EaseOut)
        } else {
            Transition::new(Duration::from_millis(240)).easing(Easing::Ease)
        };
        let right_policy = if !right_panel_visible && self.right_panel.snaps_closed() {
            Transition::new(Duration::from_millis(0)).easing(Easing::Ease)
        } else if !right_panel_visible && self.right_panel_collapse_from_w.is_some() {
            Transition::new(Duration::from_millis(180)).easing(Easing::EaseOut)
        } else {
            let right_duration_ms = (200.0 + right_target_w * 0.16).clamp(240.0, 320.0) as u64;
            Transition::new(Duration::from_millis(right_duration_ms)).easing(Easing::Ease)
        };

        let sidebar_progress = transition_with_status(
            "workspace-left-sidebar-motion",
            if sidebar_visible { 1.0_f32 } else { 0.0_f32 },
            sidebar_policy,
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0);
        if sidebar_visible || sidebar_progress <= 0.001 {
            self.sidebar_collapse_from_w = None;
        }
        let sidebar_rendered = sidebar_visible || sidebar_progress > 0.001;
        let sidebar_anim_w = if !sidebar_visible {
            self.sidebar_collapse_from_w.unwrap_or(sidebar_target_w)
        } else {
            sidebar_target_w
        };
        let sidebar_now_w = sidebar_anim_w * sidebar_progress;
        let sidebar_opacity = if sidebar_will_collapse {
            0.45
        } else if !sidebar_visible && self.sidebar_collapse_from_w.is_some() {
            0.45 * sidebar_progress
        } else {
            1.0
        };

        let peek_policy = Transition::new(Duration::from_millis(140)).easing(Easing::EaseOut);
        let peek_active = !sidebar_rendered && self.sidebar_peek_open && self.can_peek_sidebar();
        let peek_progress = transition_with_status(
            "workspace-left-sidebar-peek-motion",
            if peek_active { 1.0_f32 } else { 0.0_f32 },
            peek_policy,
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0);
        let peek_rendered = !sidebar_rendered && (peek_active || peek_progress > 0.001);

        let right_progress = transition_with_status(
            "workspace-right-panel-motion",
            if right_panel_visible {
                1.0_f32
            } else {
                0.0_f32
            },
            right_policy,
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0);
        if right_panel_visible || right_progress <= 0.001 {
            self.right_panel_collapse_from_w = None;
        }
        let right_rendered = right_panel_visible || right_progress > 0.001;
        let right_anim_w = if !right_panel_visible {
            self.right_panel_collapse_from_w.unwrap_or(right_target_w)
        } else {
            right_target_w
        };
        let right_now_w = if right_panel_visible && self.right_panel.is_maximized() {
            0.0
        } else {
            right_anim_w * right_progress
        };
        let right_drag_opacity = if right_will_collapse {
            0.45
        } else if !right_panel_visible && self.right_panel_collapse_from_w.is_some() {
            0.45 * right_progress
        } else {
            1.0
        };
        let log_open = self.build.panel_visibility().logs;
        let log_target_w = self.settings.log_width.clamp(220., 700.);
        let log_progress =
            crate::ui::sample_drawer("workspace-build-log-motion", log_open, window, cx);
        let log_rendered = log_open || log_progress > 0.001;
        let log_w = log_target_w * crate::ui::motion::resize_curve(log_progress);
        let rail_w = if self.zen_mode { 0.0 } else { RAIL_WIDTH };
        let area_width = (f32::from(window.viewport_size().width)
            - rail_w
            - right_now_w
            - sidebar_now_w
            - log_w
            // Three shell gutters: sidebar trailing, right panel leading, and outer right.
            - if self.zen_mode {
                0.
            } else {
                f32::from(SPACING.inline_tight) * 3.
            })
            .max(200.0);
        let mut work_area = h_resizable("work-area")
            .on_resize(move |state, _, cx| {
                let sizes = state.read(cx).sizes();
                if sizes.len() >= 2 {
                    let ratio = f32::from(sizes[0]) / (f32::from(sizes[0]) + f32::from(sizes[1]));
                    resize_app.update(cx, |app, cx| {
                        app.settings.editor_ratio = ratio;
                        app.persist_settings(cx);
                    });
                }
            })
            .child(
                resizable_panel()
                    .size(px(area_width * self.settings.editor_ratio))
                    .child(self.render_editor(window, cx)),
            );
        if self.build.panel_visibility().preview {
            work_area = work_area.child(
                resizable_panel()
                    .size(px(area_width * (1. - self.settings.editor_ratio)))
                    .child(div().relative().size_full().child(self.render_preview(cx))),
            );
        }
        if !self.zen_mode {
            for path in self.documents.reading_panes() {
                let mut panel = resizable_panel();
                if let Some(width) = self.documents.reading_pane_initial_width(path) {
                    panel = panel.size(px(width.min((area_width - 100.0).max(280.0))));
                }
                work_area =
                    work_area.child(panel.child(self.render_reading_pane(path, cx)));
            }
        }
        let label = if self.build.is_busy() {
            crate::i18n::workspace::BTN_STOP_BUILD.get()
        } else {
            crate::i18n::workspace::BTN_COMPILE_BUILD.get()
        };
        let status = self.build.status_label(self.documents.source_version());
        let log_drawer = log_rendered.then(|| {
            let drag_app = cx.entity();
            crate::ui::horizontal_drawer(
                crate::ui::DrawerSide::Right,
                log_open,
                log_progress,
                log_target_w,
                self.render_build_log(window, cx),
            )
            .when(log_open && log_progress >= 0.999, |drawer| {
                drawer.child(
                    resize_handle("build-log-resize", Axis::Horizontal)
                        .inside(HandleEdge::Leading)
                        .on_drag(BuildLogResizeDrag, move |_, _, window, cx| {
                            let start_x = f32::from(window.mouse_position().x);
                            drag_app.update(cx, |app, _| {
                                app.log_drag = Some((
                                    start_x,
                                    app.settings.log_width.clamp(220., 700.),
                                ));
                            });
                            cx.new(|_| BuildLogResizeDrag)
                        }),
                )
            })
        });
        let work_with_logs = div()
            .id("work-with-logs")
            .relative()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_drag_move(cx.listener(
                |app, event: &DragMoveEvent<BuildLogResizeDrag>, _, cx| {
                    let Some((start_x, start_w)) = app.log_drag else {
                        return;
                    };
                    let delta = f32::from(event.event.position.x) - start_x;
                    let next_w = (start_w - delta).clamp(220., 700.).round();
                    if (app.settings.log_width - next_w).abs() >= 1.0 {
                        app.settings.log_width = next_w;
                        app.schedule_resize_save(cx);
                        cx.notify();
                    }
                },
            ))
            .child(
                div()
                    .id("work-area-drop-host")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .child(work_area)
                    .when(show_work_area_drop, |host| {
                        host.child(self.render_work_area_drop_overlay(cx))
                    }),
            )
            .children(log_drawer);
        let palette = self.settings.theme.palette;
        let shell_canvas = palette.island_canvas();
        let shell_hover = palette.island_shell_hover();
        let shell_active = palette.island_shell_active();
        if self.zen_mode {
            self.project_selection.reset();
        }
        let shell_text = gpui_kit::rgb(palette.text);
        let titlebar_control = |id, icon, box_size, icon_size| {
            crate::ui::control_sized_with_hover(id, icon, box_size, icon_size, move |s| {
                s.bg(shell_hover).text_color(shell_text)
            })
        };
        let zen_mode = self.zen_mode;
        let canvas_card = move |content: AnyElement| -> AnyElement {
            div()
                .relative()
                .size_full()
                .min_w_0()
                .min_h_0()
                .bg(gpui_kit::rgb(palette.surface))
                .when(!zen_mode, |card| {
                    card.rounded(px(PANEL_RADIUS))
                        .overflow_hidden()
                        .shadow(vec![
                            BoxShadow::new(
                                px(0.),
                                px(1.),
                                hsla(0., 0., 0., if palette.is_dark() { 0.22 } else { 0.04 }),
                            )
                            .blur_radius(px(3.)),
                        ])
                })
                .child(content)
                .when(!zen_mode, |card| {
                    card.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(PANEL_RADIUS))
                            .border_1()
                            .border_color(gpui_kit::rgb(palette.border)),
                    )
                })
                .into_any_element()
        };
        let main_canvas = canvas_card(
            div()
                .relative()
                .size_full()
                .min_w_0()
                .min_h_0()
                // Paint once at work-area coordinates so text panes share the same crop as they scroll.
                .children(self.render_backdrop(cx))
                .child(work_with_logs)
                .into_any_element(),
        );
        let right_panel_content = right_rendered
            .then(|| canvas_card(self.render_right_panel(window, cx)));

        let editor_with_terminal: AnyElement = if maximized {
            div()
                .flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .children(right_panel_content)
                .into_any_element()
        } else {
            div()
                .id("editor-with-right-panel")
                .relative()
                .flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .on_drag_move(cx.listener(
                    |app, event: &DragMoveEvent<RightPanelResizeDrag>, _, cx| {
                        let Some(drag) = app.right_panel_drag.as_mut() else {
                            return;
                        };
                        let delta = f32::from(event.event.position.x) - drag.start_x;
                        let raw_w = drag.start_w - delta;
                        let min_w = *TERMINAL_PANEL_WIDTH.start();
                        let max_w = *TERMINAL_PANEL_WIDTH.end();
                        let collapse_threshold = min_w - RIGHT_PANEL_COLLAPSE_OFFSET;
                        if raw_w < collapse_threshold {
                            let changed = !drag.will_collapse;
                            drag.will_collapse = true;
                            if (app.settings.terminal.panel_width - min_w).abs() >= 1.0 {
                                app.settings.terminal.panel_width = min_w;
                                cx.notify();
                            } else if changed {
                                cx.notify();
                            }
                        } else {
                            let was_collapsing = drag.will_collapse;
                            drag.will_collapse = false;
                            let next_w = raw_w.clamp(min_w, max_w).round();
                            if (app.settings.terminal.panel_width - next_w).abs() >= 1.0 {
                                app.settings.terminal.panel_width = next_w;
                                app.schedule_resize_save(cx);
                                cx.notify();
                            } else if was_collapsing {
                                cx.notify();
                            }
                        }
                    },
                ))
                .on_drop(cx.listener(|app, _: &RightPanelResizeDrag, window, cx| {
                    app.finish_right_panel_drag(window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(main_canvas),
                )
                .when(right_rendered, |row| {
                    row.child(
                        div()
                            .relative()
                            .w(px(right_now_w))
                            .h_full()
                            .flex_shrink_0()
                            .when(right_progress < 0.999, |p| p.overflow_hidden())
                            .when(right_drag_opacity < 0.999, |p| p.opacity(right_drag_opacity))
                            .child(
                                div()
                                    .relative()
                                    .w(px(right_anim_w))
                                    .h_full()
                                    .when(!zen_mode, |wrap| wrap.pl(SPACING.inline_tight))
                                    .when(
                                        !right_will_collapse
                                            && self.right_panel_collapse_from_w.is_none(),
                                        |p| p.opacity(0.6 + 0.4 * right_progress),
                                    )
                                    .children(right_panel_content),
                            )
                            .when(right_panel_visible && right_progress >= 0.999, |panel| {
                                let drag_app = cx.entity();
                                panel.child(
                                    card_resize_handle("right-panel-resize", Axis::Horizontal, zen_mode)
                                        .inside(HandleEdge::Leading)
                                        .on_drag(RightPanelResizeDrag, move |_, _, window, cx| {
                                            let start_x = f32::from(window.mouse_position().x);
                                            drag_app.update(cx, |app, _| {
                                                app.right_panel_drag = Some(SidebarDragState {
                                                    start_x,
                                                    start_w: app
                                                        .settings
                                                        .terminal
                                                        .panel_width
                                                        .clamp(
                                                            *TERMINAL_PANEL_WIDTH.start(),
                                                            *TERMINAL_PANEL_WIDTH.end(),
                                                        ),
                                                    will_collapse: false,
                                                });
                                            });
                                            cx.new(|_| RightPanelResizeDrag)
                                        }),
                                )
                            }),
                    )
                })
                .into_any_element()
        };
        let mut app = div()
            .children(exports)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(shell_canvas)
            .text_color(rgb(0x37352f))
            .text_size(px(14.))
            .font_family(crate::ui::sans_font(&self.settings.interface_font))
            .track_focus(&self.focus)
            .key_context("FolioWorkspace")
            .on_action(cx.listener(|app, _: &ToggleAi, window, cx| {
                if app.show_preferences {
                    cx.propagate();
                    return;
                }
                app.toggle_right_shortcut(RightPanelView::Ai, window, cx);
            }))
            .on_action(cx.listener(|app, _: &AskAi, window, cx| {
                if app.show_preferences
                    || app.dialogs.blocks_workspace()
                    || app.tree.name_dialog_open()
                {
                    cx.propagate();
                    return;
                }
                app.ask_ai_active(window, cx);
            }))
            .on_action(cx.listener(|app, _: &ToggleTerminal, window, cx| {
                if app.show_preferences {
                    cx.propagate();
                    return;
                }
                app.toggle_right_shortcut(RightPanelView::Terminal, window, cx);
            }))
            .on_action(cx.listener(|app, _: &ToggleZen, window, cx| {
                if app.show_preferences
                    || app.dialogs.blocks_workspace()
                    || app.tree.name_dialog_open()
                    || app.image_lightbox.is_some()
                {
                    cx.propagate();
                    return;
                }
                app.toggle_zen_mode(window, cx);
            }))
            .on_action(cx.listener(Self::save_active))
            .on_action(cx.listener(Self::add_project))
            .on_action(
                cx.listener(|app, _: &OpenFile, window, cx| app.open_file_dialog(window, cx)),
            )
            .on_action(cx.listener(Self::compile))
            .on_action(cx.listener(Self::find_file))
            .on_action(cx.listener(|app, _: &Dismiss, window, cx| {
                app.close_preferences();
                app.close_image_lightbox(window, cx);
                app.close_project_menu(cx);
                app.documents.clear_pending_canvas_insert();
                app.tree.dismiss_overlays();
                cx.notify();
            }))
            .on_action(cx.listener(|app, _: &SaveAll, _, cx| {
                app.save_all(cx);
            }))
            .on_action(cx.listener(|app, _: &CloseTab, window, cx| {
                if app.trash.is_open() {
                    app.close_trash(window, cx);
                    return;
                }
                if app.graph.is_open() {
                    app.close_graph(window, cx);
                    return;
                }
                let path = app.documents.active().to_owned();
                app.close_tab(&path, window, cx);
            }))
            .on_action(cx.listener(|app, _: &ToggleSidebar, _, cx| {
                app.toggle_sidebar(cx);
            }))
            .when(!self.zen_mode, |app| {
                let project_menu_open = self.is_project_menu_open();
                let viewport_w = f32::from(window.viewport_size().width);
                let max_pills = if viewport_w >= 1150.0 {
                    4
                } else if viewport_w >= 880.0 {
                    3
                } else if viewport_w >= 660.0 {
                    2
                } else {
                    1
                };
                let mut recent_projects: Vec<Project> = self
                    .projects
                    .recent_projects(max_pills)
                    .into_iter()
                    .cloned()
                    .collect();
                if let Some(active_id) = self.projects.active_id()
                    && !recent_projects.iter().any(|p| p.id == active_id)
                    && let Some(active) = self
                        .projects
                        .registered()
                        .iter()
                        .find(|p| p.id == active_id)
                        .cloned()
                {
                    if recent_projects.len() >= max_pills && !recent_projects.is_empty() {
                        recent_projects.pop();
                    }
                    recent_projects.push(active);
                }
                // Recency chooses membership. Registration order keeps the slots stable.
                recent_projects.sort_by_key(|project| {
                    self.projects.registered().iter().position(|entry| entry.id == project.id)
                });
                let active_project_id = if trash_open {
                    None
                } else {
                    self.projects.active_id().map(str::to_owned)
                };
                if active_project_id.is_none() {
                    self.project_selection.reset();
                }
                let pill_text = shell_text;
                let pill_muted = gpui_kit::rgb(palette.muted);
                let panels = self.build.panel_visibility();
                let preview_open = panels.preview;
                let logs_open = panels.logs;
                let build_failed = self.build.failed();

                let project_pills_area = if recent_projects.is_empty() {
                    div()
                        .id("top-add-project")
                        .h(px(28.))
                        .px(SPACING.inset)
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .text_color(pill_muted)
                        .hover(move |s| s.bg(shell_hover).text_color(pill_text))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.add_project(&OpenProject, window, cx);
                        }))
                        .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                        .child(crate::i18n::workspace::ADD_LOCAL_PROJECT.get())
                        .into_any_element()
                } else {
                    let app_entity = cx.entity();
                    let project_selection = self.project_selection.clone();
                    let selection_layer = active_project_id.clone().map(|selected| {
                        let visible_projects: Vec<_> =
                            recent_projects.iter().map(|project| project.id.clone()).collect();
                        let dark = palette.is_dark();
                        let mut layer = project_selection
                            .layer(selected, shell_active)
                            .radius(RADIUS.chip)
                            .animated(false)
                            .scope(visible_projects);
                        if !dark {
                            layer = layer.shadow(
                                BoxShadow::new(px(0.), px(1.), hsla(0., 0., 0., 0.06))
                                    .blur_radius(px(2.)),
                            );
                        }
                        layer
                    });
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .children(selection_layer)
                        .children(recent_projects.into_iter().map(|project| {
                            let id = project.id.clone();
                            let rename_id = id.clone();
                            let remove_id = id.clone();
                            let name = project.name.clone();
                            let rename_name = name.clone();
                            let root = project.root_path();
                            let app = app_entity.clone();
                            let is_active = active_project_id.as_deref() == Some(id.as_str());
                            let project_selection = project_selection.clone();
                            div()
                                .id(SharedString::from(format!("top-project-{id}")))
                                .relative()
                                .h(px(28.))
                                .px(SPACING.inset)
                                .max_w(px(156.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(12.5))
                                .text_ellipsis()
                                .when(is_active, |pill| {
                                    pill.text_color(pill_text)
                                        .child(project_selection.marker())
                                })
                                .when(!is_active, |pill| {
                                    pill.text_color(pill_muted)
                                        .hover(move |s| s.bg(shell_hover).text_color(pill_text))
                                })
                                .child(name)
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.close_project_menu(cx);
                                    app.trash.dismiss();
                                    app.switch_project(&id, window, cx);
                                }))
                                .folio_context_menu(move |menu, _, _| {
                                    let root = root.clone();
                                    let name = rename_name.clone();
                                    let id = rename_id.clone();
                                    let app = app.clone();
                                    let remove_app = app.clone();
                                    let remove_id = remove_id.clone();
                                    menu.min_w(px(164.))
                                        .item(
                                            FolioMenuItem::new(
                                                crate::i18n::workspace::MENU_REVEAL_IN_FILE_MANAGER
                                                    .get(),
                                            )
                                            .icon(IconName::FolderOpen)
                                            .on_click(move |_, _, cx| cx.reveal_path(&root)),
                                        )
                                        .item(
                                            FolioMenuItem::new(
                                                crate::i18n::workspace::MENU_RENAME_PROJECT.get(),
                                            )
                                            .icon(IconName::PencilLine)
                                            .on_click(move |_, window, cx| {
                                                app.update(cx, |app, cx| {
                                                    app.start_rename_project(
                                                        id.clone(),
                                                        &name,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                        )
                                        .separator()
                                        .item(
                                            FolioMenuItem::new(
                                                crate::i18n::workspace::MENU_REMOVE_PROJECT.get(),
                                            )
                                            .icon(IconName::Trash)
                                            .danger()
                                            .on_click(move |_, window, cx| {
                                                remove_app.update(cx, |app, cx| {
                                                    app.remove_project(&remove_id, window, cx)
                                                });
                                            }),
                                        )
                                })
                        }))
                        .into_any_element()
                };

                app.child(
                    div()
                        .flex()
                        .h(px(crate::ui::TITLEBAR_HEIGHT))
                    .flex_shrink_0()
                    .items_center()
                    .pl(SPACING.none)
                    .gap(SPACING.inline)
                    .bg(shell_canvas)
                    .child(
                        div()
                            .id("project-menu-trigger")
                            .w(px(RAIL_WIDTH))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(project_menu_open, |btn| btn.bg(shell_active))
                            .hover(move |s| s.bg(shell_hover))
                            .tooltip(|window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(
                                    crate::i18n::workspace::TOOLTIP_PROJECT_SWITCHER.get(),
                                )
                                .build(window, cx)
                            })
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.toggle_project_menu(window, cx);
                            }))
                            .child(
                                div()
                                    .font_family("Georgia")
                                    .italic()
                                    .text_size(px(22.))
                                    .line_height(relative(1.))
                                    .child("ƒ"),
                            ),
                    )
                    .child(project_pills_area)
                    .child(
                        div()
                            .id("window-drag")
                            .flex_1()
                            .min_w(px(48.))
                            .h_full()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .text_color(rgb(MUTED))
                            .text_xs()
                            .window_control_area(WindowControlArea::Drag),
                    )
                    .when(self.compile_target().is_some(), |header| {
                        header.child(
                            button("compile", label)
                                .h(px(28.))
                                .px(SPACING.inset_compact)
                                .text_size(px(12.5))
                                .text_color(rgb(0x4b7b59))
                                .tooltip({
                                    let target = self
                                        .compile_target()
                                        .unwrap_or_else(|| crate::i18n::workspace::MAIN_FILE_FALLBACK.get())
                                        .to_owned();
                                    move |window, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(
                                            crate::i18n::workspace::tooltip_compile_target(&target),
                                        )
                                        .build(window, cx)
                                    }
                                })
                                .on_click(cx.listener(|app, _, window, cx| {
                                    app.compile(&Compile, window, cx)
                                })),
                        )
                    })
                    .when(self.projects.active_id().is_some(), |header| {
                        header.child(
                            Button::new("compile-settings")
                                .ghost()
                                .compact()
                                .with_size(px(16.))
                                .w(px(28.))
                                .h(px(28.))
                                .rounded(RADIUS.chip)
                                .icon(crate::ui::icon(IconName::SlidersHorizontal).size(px(15.)))
                                .tooltip(crate::i18n::workspace::TOOLTIP_BUILD_SETTINGS.get())
                                .folio_dropdown_menu(move |menu, _, _| {
                                    let menu =
                                        [Engine::Xelatex, Engine::Pdflatex, Engine::Lualatex]
                                            .into_iter()
                                            .fold(
                                                menu.min_w(px(176.)).label(
                                                    crate::i18n::workspace::LABEL_COMPILE_ENGINE.get(),
                                                ),
                                                |menu, choice| {
                                                    let app = engine_app.clone();
                                                    menu.item(
                                                        FolioMenuItem::new(format!("{choice:?}"))
                                                            .checked(engine == Some(choice))
                                                            .on_click(move |_, _, cx| {
                                                                app.update(cx, |app, cx| {
                                                                    app.set_engine(choice, cx)
                                                                })
                                                            }),
                                                    )
                                                },
                                            );
                                    main_files.iter().fold(
                                        menu.separator().label(
                                            crate::i18n::workspace::LABEL_MAIN_FILE.get(),
                                        ),
                                        |menu, file| {
                                            let app = main_app.clone();
                                            let file = file.clone();
                                            menu.item(
                                                FolioMenuItem::new(file.clone())
                                                    .checked(file == main_label)
                                                    .on_click(move |_, _, cx| {
                                                        app.update(cx, |app, cx| {
                                                            app.set_main_file(&file, cx);
                                                        })
                                                    }),
                                            )
                                        },
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_shrink_0()
                            .gap(SPACING.inline_tight)
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .when(self.build.is_running(), |status| {
                                status
                                    .w(px(140.))
                                    .text_color(rgb(crate::ui::MAIN_TEX_COLOR))
                            })
                            .child(status)
                            .when(self.build.is_running(), |status| {
                                // latexmk has no reliable percentage; show activity without inventing one.
                                status.child(
                                    Progress::new("build-progress")
                                        .loading(true)
                                        .accessibility_label(
                                            crate::i18n::workspace::STATUS_BUILDING.get(),
                                        )
                                        .color(rgb(crate::ui::MAIN_TEX_COLOR))
                                        .h(px(3.)),
                                )
                            }),
                    )
                    .child(
                        titlebar_control("top-toggle-preview", IconName::Columns2, 28., 15.)
                            .when(preview_open, |c| {
                                c.bg(shell_active)
                                    .text_color(shell_text)
                            })
                            .tooltip(move |window, cx| {
                                let label = if preview_open {
                                    format!(
                                        "{} ({})",
                                        crate::i18n::right_panel::ACTION_PDF_PREVIEW.get(),
                                        crate::i18n::right_panel::BADGE_OPENED.get()
                                    )
                                } else {
                                    crate::i18n::right_panel::ACTION_PDF_PREVIEW.get().to_owned()
                                };
                                gpui_kit::component::tooltip::Tooltip::new(label).build(window, cx)
                            })
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.build.toggle_preview();
                                cx.notify();
                            })),
                    )
                    .child(
                        titlebar_control("top-toggle-logs", IconName::ListTree, 28., 15.)
                            .relative()
                            .when(logs_open, |c| {
                                c.bg(shell_active)
                                    .text_color(shell_text)
                            })
                            .when(build_failed && !logs_open, |c| {
                                c.text_color(gpui_kit::rgb(palette.danger)).child(
                                    div()
                                        .absolute()
                                        .top(px(5.))
                                        .right(px(5.))
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(gpui_kit::rgb(palette.danger)),
                                )
                            })
                            .tooltip(move |window, cx| {
                                let label = if logs_open {
                                    format!(
                                        "{} ({})",
                                        crate::i18n::right_panel::ACTION_BUILD_LOGS.get(),
                                        crate::i18n::right_panel::BADGE_EXPANDED.get()
                                    )
                                } else if build_failed {
                                    format!(
                                        "{} ({})",
                                        crate::i18n::right_panel::ACTION_BUILD_LOGS.get(),
                                        crate::i18n::right_panel::BADGE_BUILD_FAILED.get()
                                    )
                                } else {
                                    crate::i18n::right_panel::ACTION_BUILD_LOGS.get().to_owned()
                                };
                                gpui_kit::component::tooltip::Tooltip::new(label).build(window, cx)
                            })
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.build.toggle_logs();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(14.))
                            .mx(SPACING.inline_tight)
                            .bg(gpui_kit::rgb(palette.divider)),
                    )
                    .child(
                        titlebar_control("toggle-right-panel", IconName::PanelRightOpen, 28., 15.)
                            .when(right_panel_visible, |c| {
                                c.bg(shell_active)
                                    .text_color(shell_text)
                            })
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(if right_panel_visible {
                                    crate::i18n::workspace::TOOLTIP_COLLAPSE_RIGHT_HUB.get()
                                } else {
                                    crate::i18n::workspace::TOOLTIP_EXPAND_RIGHT_HUB.get()
                                })
                                .build(window, cx)
                            })
                            .on_click(cx.listener(|app, _, window, cx| {
                                if app.right_panel.is_open() {
                                    app.close_right_panel(window, cx);
                                } else {
                                    app.open_right_panel(RightPanelView::Hub, window, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .h_full()
                            .flex_shrink_0()
                            .child(
                                titlebar_control("minimize", IconName::Minus, 40., 14.)
                                    .w(px(40.))
                                    .h_full()
                                    .rounded_none()
                                    .window_control_area(WindowControlArea::Min),
                            )
                            .child(
                                titlebar_control("maximize", IconName::Maximize2, 40., 14.)
                                    .w(px(40.))
                                    .h_full()
                                    .rounded_none()
                                    .window_control_area(WindowControlArea::Max),
                            )
                            .child(
                                crate::ui::control_sized_base("close-window", IconName::Close, 40., 14.)
                                    .w(px(40.))
                                    .h_full()
                                    .rounded_none()
                                    .hover(|s| s.bg(rgb(0xdf5151)).text_color(crate::theme::on_accent()))
                                    .active(|s| s.bg(rgb(0xb92d2d)).text_color(crate::theme::on_accent()))
                                    .window_control_area(WindowControlArea::Close),
                            ),
                    ),
                )
            })
            .child(
                // Constrain the resize group to the space below the title bar.
                div().flex_1().min_h_0().overflow_hidden().child({
                    let main_content = if trash_open {
                        canvas_card(self.render_editor(window, cx))
                    } else {
                        editor_with_terminal
                    };
                    div()
                        .id("workspace-body")
                        .relative()
                        .flex()
                        .size_full()
                        .min_w_0()
                        .min_h_0()
                        .on_drag_move(cx.listener(
                            |app, event: &DragMoveEvent<SidebarResizeDrag>, _, cx| {
                                let Some(drag) = app.sidebar_drag.as_mut() else {
                                    return;
                                };
                                let delta = f32::from(event.event.position.x) - drag.start_x;
                                let raw_w = drag.start_w + delta;
                                if raw_w < SIDEBAR_COLLAPSE_THRESHOLD {
                                    let changed = !drag.will_collapse;
                                    drag.will_collapse = true;
                                    if (app.settings.sidebar_width - SIDEBAR_MIN_WIDTH).abs() >= 1.0 {
                                        app.settings.sidebar_width = SIDEBAR_MIN_WIDTH;
                                        cx.notify();
                                    } else if changed {
                                        cx.notify();
                                    }
                                } else {
                                    let was_collapsing = drag.will_collapse;
                                    drag.will_collapse = false;
                                    let next_w = raw_w
                                        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
                                        .round();
                                    if (app.settings.sidebar_width - next_w).abs() >= 1.0 {
                                        app.settings.sidebar_width = next_w;
                                        app.schedule_resize_save(cx);
                                        cx.notify();
                                    } else if was_collapsing {
                                        cx.notify();
                                    }
                                }
                            },
                        ))
                        .on_drop(cx.listener(|app, _: &SidebarResizeDrag, _, cx| {
                            app.finish_sidebar_drag(cx);
                        }))
                        .when(!zen_mode, |row| {
                            row.child(self.render_activity_rail(window, cx))
                        })
                        .when(sidebar_rendered, |row| {
                            row.child(
                                div()
                                    .relative()
                                    .w(px(sidebar_now_w))
                                    .h_full()
                                    .flex_shrink_0()
                                    .when(sidebar_progress < 0.999, |p| p.overflow_hidden())
                                    .when(!zen_mode, |p| p.pb(SPACING.inline_tight))
                                    .when(sidebar_opacity < 0.999, |p| p.opacity(sidebar_opacity))
                                    .child(
                                        div()
                                            .relative()
                                            .w(px(sidebar_anim_w))
                                            .h_full()
                                            .left(px(-sidebar_anim_w * (1.0 - sidebar_progress)))
                                            .when(!zen_mode, |inner| inner.pr(SPACING.inline_tight))
                                            .child(canvas_card(self.render_sidebar(window, cx))),
                                    )
                                    .when(
                                        sidebar_visible && sidebar_progress >= 0.999,
                                        |panel| {
                                            let drag_app = cx.entity();
                                            panel.child(
                                                card_resize_handle(
                                                    "sidebar-resize",
                                                    Axis::Horizontal,
                                                    zen_mode,
                                                )
                                                .inside(HandleEdge::Trailing)
                                                    .on_drag(
                                                        SidebarResizeDrag,
                                                        move |_, _, window, cx| {
                                                            let start_x = f32::from(
                                                                window.mouse_position().x,
                                                            );
                                                            drag_app.update(cx, |app, _| {
                                                                app.sidebar_drag =
                                                                    Some(SidebarDragState {
                                                                        start_x,
                                                                        start_w: app
                                                                            .settings
                                                                            .sidebar_width
                                                                            .clamp(
                                                                                SIDEBAR_MIN_WIDTH,
                                                                                SIDEBAR_MAX_WIDTH,
                                                                            ),
                                                                        will_collapse: false,
                                                                    });
                                                            });
                                                            cx.new(|_| SidebarResizeDrag)
                                                        },
                                                    ),
                                            )
                                        },
                                    ),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .min_h_0()
                                .when(!zen_mode, |host| {
                                    host.pr(SPACING.inline_tight).pb(SPACING.inline_tight)
                                })
                                .child(main_content),
                        )
                        .when(peek_rendered, |row| {
                            let mut peek_bg: Hsla = gpui_kit::rgb(palette.surface).into();
                            if palette.is_dark() {
                                peek_bg.l = (peek_bg.l + 0.04).min(1.0);
                                peek_bg.a = 0.91;
                            } else {
                                peek_bg.l = (peek_bg.l + 0.03).min(1.0);
                                peek_bg.a = 0.93;
                            }
                            let peek_border = if palette.is_dark() {
                                hsla(0., 0., 1., 0.12)
                            } else {
                                hsla(0., 0., 0., 0.09)
                            };
                            let slide = -10.0 * (1.0 - peek_progress);
                            row.child(
                                div()
                                    .id("sidebar-peek-overlay")
                                    .absolute()
                                    .top_0()
                                    .bottom(SPACING.inline_tight)
                                    .left(px(
                                        RAIL_WIDTH - f32::from(SPACING.inline_tight) + slide,
                                    ))
                                    .w(px(sidebar_target_w + f32::from(SPACING.inline_tight)))
                                    .pl(SPACING.inline_tight)
                                    .opacity(peek_progress)
                                    .on_hover(cx.listener(|app, hovered, _, cx| {
                                        app.on_sidebar_peek_bridge_hover(*hovered, cx);
                                    }))
                                    .child(
                                        div()
                                            .id("sidebar-peek-card")
                                            .relative()
                                            .size_full()
                                            .min_w_0()
                                            .min_h_0()
                                            .bg(peek_bg)
                                            .rounded(px(PANEL_RADIUS))
                                            .border_1()
                                            .border_color(peek_border)
                                            .overflow_hidden()
                                            .occlude()
                                            .on_hover(cx.listener(|app, hovered, _, cx| {
                                                app.on_sidebar_peek_panel_hover(*hovered, cx);
                                            }))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_scroll(|_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .shadow(vec![
                                                BoxShadow::new(
                                                    px(0.),
                                                    px(8.),
                                                    hsla(
                                                        0.,
                                                        0.,
                                                        0.,
                                                        if palette.is_dark() { 0.30 } else { 0.09 },
                                                    ),
                                                )
                                                .blur_radius(px(20.)),
                                                BoxShadow::new(
                                                    px(0.),
                                                    px(2.),
                                                    hsla(
                                                        0.,
                                                        0.,
                                                        0.,
                                                        if palette.is_dark() { 0.16 } else { 0.04 },
                                                    ),
                                                )
                                                .blur_radius(px(4.)),
                                            ])
                                            .child(self.render_sidebar(window, cx)),
                                    ),
                            )
                        })
                }),
            )
            .when(self.tags.editor_visible(), |app| app.child(self.render_tag_editor(window, cx)))
            .children(self.render_notice(window, cx))
            .when(
                self.zen_mode
                    && !right_panel_visible
                    && !self.documents.active_markdown_search_open(cx),
                |app| {
                    let palette = crate::theme::palette();
                    let shortcut =
                        AppSettings::format_key_badge(&self.settings.key_for("toggle_zen"));
                    app.child(
                        div()
                            .id("zen-exit-pill")
                            .absolute()
                            .top(SPACING.stack)
                            .right(SPACING.inset)
                            .h(px(26.))
                            .px(SPACING.inset)
                            .rounded_full()
                            .bg(gpui_kit::rgb(palette.surface))
                            .border_1()
                            .border_color(gpui_kit::rgb(palette.border))
                            .shadow_sm()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_xs()
                            .text_color(gpui_kit::rgb(palette.muted))
                            .opacity(0.28)
                            .hover(move |s| {
                                s.opacity(1.0)
                                    .bg(gpui_kit::rgb(palette.hover))
                                    .text_color(gpui_kit::rgb(palette.text))
                            })
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.toggle_zen_mode(window, cx);
                            }))
                            .child(crate::ui::icon(IconName::Close).size(px(12.)))
                            .child(crate::i18n::workspace::exit_zen_label(&shortcut)),
                    )
                },
            );
        app = app.children(self.render_name_dialog(window, cx));
        app = app.children(self.render_preferences_overlay(window, cx));
        app.children(self.render_project_menu_popover(window, cx))
            .when_some(self.render_dialog(window, cx), |app, dialog| {
                app.child(deferred(dialog).with_priority(10))
            })
            .when_some(self.render_canvas_target_picker(window, cx), |app, picker| {
                app.child(deferred(picker).with_priority(10))
            })
            .when_some(self.image_lightbox.as_ref(), |app, (lightbox, _)| {
                app.child(deferred(lightbox.clone()).with_priority(20))
            })
    }
}

impl Workspace {
    fn render_preferences_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.show_preferences;
        if !self.preferences_presence.should_render(open) {
            return None;
        }
        let preferences = self.preferences.clone()?;
        if cx.reduce_motion() {
            self.preferences_presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.preferences_presence,
            open,
            crate::ui::motion::LARGE_MODAL,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.preferences = None;
            self.preferences_sub = None;
            self.preferences_close_sub = None;
            return None;
        }
        let palette = crate::theme::palette();
        let card = div()
            .id("preferences-modal-card")
            .w(px(925.))
            .h(px(650.))
            .max_w(relative(0.86))
            .max_h(relative(0.84))
            .rounded(RADIUS.dialog)
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .bg(rgb(palette.background))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("preferences-content")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .rounded(RADIUS.dialog)
                    .child(preferences),
            );
        let shell = crate::ui::modal_presence_shell("preferences-overlay", card, open, sample)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .when(open, |shell| {
                shell.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, _, cx| {
                        app.close_preferences();
                        cx.notify();
                    }),
                )
            });
        Some(deferred(shell).with_priority(10).into_any_element())
    }

    fn render_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.notice_open;
        let notice = self.notice.clone()?;
        if !self.notice_presence.should_render(open) {
            return None;
        }
        if cx.reduce_motion() {
            self.notice_presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.notice_presence,
            open,
            crate::ui::motion::TOAST,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            return None;
        }
        let rise = 12.0 * (1.0 - sample.geometry);
        Some(
            div()
                .id("notice-toast")
                .absolute()
                .bottom(SPACING.section - px(rise))
                .right(SPACING.inset - px(rise))
                .max_w(px(360.))
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .pl(SPACING.inset)
                .pr(SPACING.inline)
                .py(SPACING.stack_tight)
                .rounded(RADIUS.card)
                .bg(rgb(0xfffaf0))
                .border_1()
                .border_color(rgb(0xf0dec0))
                .shadow_md()
                .text_xs()
                .text_color(rgb(0x5c4628))
                .opacity(sample.opacity)
                .child(div().flex_1().min_w_0().child(notice))
                .child(
                    crate::ui::control("dismiss-notice", IconName::Close)
                        .size(px(20.))
                        .when(open, |control| {
                            control.on_click(cx.listener(|app, _, _, cx| {
                                app.notice_open = false;
                                app.notice_until = None;
                                cx.notify();
                            }))
                        }),
                )
                .into_any_element(),
        )
    }

    fn show_lightbox(
        &mut self,
        lightbox: Entity<crate::image::ImageLightbox>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_image_lightbox(window, cx);
        let subscription = cx.subscribe_in(
            &lightbox,
            window,
            |app, _, _: &crate::image::LightboxClose, window, cx| {
                app.close_image_lightbox(window, cx);
            },
        );
        self.image_lightbox = Some((lightbox, subscription));
        cx.notify();
    }

    pub(super) fn open_svg_lightbox(
        &mut self,
        tree: Arc<usvg::Tree>,
        image: std::sync::Arc<RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lightbox = cx.new(|cx| crate::image::ImageLightbox::new_svg(tree, image, window, cx));
        self.show_lightbox(lightbox, window, cx);
    }

    pub(super) fn open_image_lightbox(
        &mut self,
        doc_dir: PathBuf,
        uri: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lightbox =
            cx.new(|cx| crate::image::ImageLightbox::new_markdown_image(doc_dir, uri, window, cx));
        self.show_lightbox(lightbox, window, cx);
    }

    fn close_image_lightbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((lightbox, _)) = self.image_lightbox.take() {
            lightbox.update(cx, |view, cx| view.release(window, cx));
            cx.notify();
        }
    }
}
