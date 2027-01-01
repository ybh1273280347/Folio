//! Foreground build jobs, batch sequencing, logs and the published PDF preview.

mod log;
mod revision;

use crate::{build::{BuildResult, BuildStatus, compiler}, markdown::MarkdownPane, model::Engine, pdf::PdfPane};
use crate::ui::{RADIUS, SPACING, SharedSelectionIndicator, with_folio_tooltip};
use folio_latex_core::Diagnostic;
use folio_latex_core::synctex::SyncTexContext;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, assets::IconName, div, prelude::FluentBuilder, px,
};
use std::{
    collections::VecDeque,
    io,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc},
    time::{Duration, Instant},
};

enum BuildEvent {
    Log(String),
    Finished(io::Result<BuildResult>),
}

struct RunningBuild {
    started: Instant,
    cancelled: Arc<AtomicBool>,
    events: mpsc::Receiver<BuildEvent>,
    // GPUI must keep painting the capture until publication, even after its tab closes.
    capture: Option<Entity<MarkdownPane>>,
}

struct Batch {
    remaining: VecDeque<String>,
    waiting: Option<(String, Instant)>,
    logs: String,
    failed: bool,
}

struct BuildCompletion {
    preview: Option<PathBuf>,
    error: Option<io::Error>,
    next_target: Option<String>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct BuildPanelVisibility {
    pub(super) preview: bool,
    pub(super) logs: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CompileTargetKey {
    active: String,
    project_id: Option<String>,
    project_root: PathBuf,
    configured_main: String,
    listing_revision: u64,
    source_version: u64,
}

pub(super) struct Build {
    running: Option<RunningBuild>,
    batch: Option<Batch>,
    status: BuildStatus,
    target: String,
    duration: Duration,
    logs: String,
    diagnostics: Vec<Diagnostic>,
    synctex: Option<SyncTexContext>,
    pages_written: Option<u32>,
    conference_template: Option<String>,
    last_engine: Option<Engine>,
    last_main_file: Option<String>,
    show_raw_log: bool,
    log_copied_gen: u64,
    log_copied: bool,
    log_tab_selection: SharedSelectionIndicator<bool>,
    source_version: u64,
    compile_target_cache: std::cell::RefCell<Option<(CompileTargetKey, Option<String>)>>,
    // A failed or cancelled job leaves the last successful artifact visible.
    preview: Option<Entity<PdfPane>>,
    preview_tables_unmarked: bool,
    revision_menu: Option<revision::Menu>,
    revision_scan: Option<gpui_kit::Task<()>>,
    panels: BuildPanelVisibility,
}

impl Default for Build {
    fn default() -> Self {
        Self {
            running: None,
            batch: None,
            status: BuildStatus::Idle,
            target: String::new(),
            duration: Duration::ZERO,
            logs: String::new(),
            diagnostics: Vec::new(),
            synctex: None,
            pages_written: None,
            conference_template: None,
            last_engine: None,
            last_main_file: None,
            show_raw_log: false,
            log_copied_gen: 0,
            log_copied: false,
            log_tab_selection: SharedSelectionIndicator::default(),
            source_version: 0,
            compile_target_cache: std::cell::RefCell::new(None),
            preview: None,
            preview_tables_unmarked: false,
            revision_menu: None,
            revision_scan: None,
            panels: BuildPanelVisibility::default(),
        }
    }
}

impl Build {
    pub(super) fn invalidate_compile_target(&self) {
        self.compile_target_cache.borrow_mut().take();
    }
    pub(super) fn preview(&self) -> Option<&Entity<PdfPane>> {
        self.preview.as_ref()
    }

    pub(super) fn panel_visibility(&self) -> BuildPanelVisibility {
        self.panels
    }

    pub(super) fn set_panel_visibility(&mut self, visibility: BuildPanelVisibility) {
        self.panels = visibility;
    }

    pub(super) fn toggle_preview(&mut self) {
        self.panels.preview = !self.panels.preview;
    }

    pub(super) fn toggle_logs(&mut self) {
        self.panels.logs = !self.panels.logs;
    }

    pub(super) fn is_running(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn is_busy(&self) -> bool {
        self.is_running() || self.batch.is_some()
    }

    pub(super) fn is_batch(&self) -> bool {
        self.batch.is_some()
    }

    fn is_cancelling(&self) -> bool {
        self.running.as_ref().is_some_and(|running| running.cancelled.load(Ordering::Relaxed))
    }

    pub(super) fn capture(&self) -> Option<&Entity<MarkdownPane>> {
        self.running.as_ref()?.capture.as_ref()
    }

    fn clear_result(&mut self) {
        self.logs.clear();
        self.diagnostics.clear();
        self.status = BuildStatus::Idle;
    }

    pub(super) fn synctex(&self) -> Option<&SyncTexContext> {
        self.synctex.as_ref()
    }

    pub(super) fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    fn begin_batch(&mut self, targets: Vec<String>) -> String {
        let mut remaining = VecDeque::from(targets);
        let first = remaining.pop_front().expect("batch contains at least one target");
        self.batch = Some(Batch { remaining, waiting: None, logs: String::new(), failed: false });
        first
    }

    fn abort_batch(&mut self) {
        self.batch = None;
    }

    fn wait_for_paint(&mut self, target: String) {
        // Markdown export reads the mounted pane's layout after it has painted.
        self.batch.as_mut().expect("batch exists").waiting = Some((target, Instant::now()));
    }

    fn take_ready_target(&mut self) -> Option<String> {
        let waiting = &mut self.batch.as_mut()?.waiting;
        if waiting.as_ref()?.1.elapsed() < Duration::from_millis(250) {
            return None;
        }
        waiting.take().map(|(target, _)| target)
    }

    /// The current job remains registered until its worker acknowledges cancellation.
    pub(super) fn cancel(&mut self) {
        if let Some(running) = &self.running {
            running.cancelled.store(true, Ordering::Relaxed);
            if let Some(batch) = &mut self.batch {
                batch.remaining.clear();
            }
        } else if self.batch.take().is_some() {
            self.status = BuildStatus::Cancelled;
        }
    }

    fn start(
        &mut self,
        target: String,
        source_version: u64,
        capture: Option<Entity<MarkdownPane>>,
    ) -> (Arc<AtomicBool>, mpsc::Sender<BuildEvent>) {
        let (sender, events) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.running = Some(RunningBuild {
            started: Instant::now(),
            cancelled: cancelled.clone(),
            events,
            capture,
        });
        self.target = target;
        self.source_version = source_version;
        self.duration = Duration::ZERO;
        self.clear_result();
        (cancelled, sender)
    }

    fn poll(&mut self) -> Option<BuildCompletion> {
        let running = self.running.as_ref()?;
        self.duration = running.started.elapsed();
        let result = loop {
            match running.events.try_recv().ok()? {
                BuildEvent::Log(text) => self.logs.push_str(&text),
                BuildEvent::Finished(result) => break result,
            }
        };
        self.running = None;
        let (preview, error) = match result {
            Ok(result) => {
                self.status = result.status;
                self.duration = self.duration.max(result.elapsed);
                self.logs = result.log;
                self.diagnostics = result.diagnostics;
                if result.preview.is_some() {
                    self.preview_tables_unmarked = self.diagnostics.iter().any(|diag| {
                        diag.code.as_deref() == Some(folio_latex_core::diagnostics::CODE_DIFF_TABLES)
                    });
                    self.synctex = result.synctex;
                }
                if result.pages_written.is_some() {
                    self.pages_written = result.pages_written;
                }
                if result.conference_template.is_some() {
                    self.conference_template = result.conference_template;
                }
                if result.engine.is_some() {
                    self.last_engine = result.engine;
                }
                if result.main_file.is_some() {
                    self.last_main_file = result.main_file;
                }
                if !self.diagnostics.is_empty() && self.status == BuildStatus::Failed {
                    self.show_raw_log = false;
                }
                (result.preview, None)
            }
            Err(error) => {
                self.status = BuildStatus::Failed;
                self.logs.push_str(&format!("\n{error}\n"));
                self.diagnostics.push(Diagnostic::new(
                    None,
                    None,
                    folio_latex_core::DiagnosticLevel::Error,
                    error.to_string(),
                ));
                self.show_raw_log = false;
                (None, Some(error))
            }
        };

        let mut next_target = None;
        if let Some(batch) = &mut self.batch {
            batch.logs.push_str(&format!("\n===== {} =====\n{}\n", self.target, self.logs));
            batch.failed |= self.status == BuildStatus::Failed;
            if self.status != BuildStatus::Cancelled {
                next_target = batch.remaining.pop_front();
            }
            if next_target.is_none() {
                self.logs = std::mem::take(&mut batch.logs);
                if batch.failed {
                    self.status = BuildStatus::Failed;
                }
                self.batch = None;
            }
        }
        Some(BuildCompletion { preview, error, next_target })
    }

    pub(super) fn failed(&self) -> bool {
        self.status == BuildStatus::Failed
    }

    pub(super) fn target(&self) -> &str {
        &self.target
    }

    pub(super) fn status_label(&self, _source_version: u64) -> String {
        let seconds = self.duration.as_secs_f32();
        if self.is_running() {
            let status = if self.is_cancelling() {
                crate::i18n::workspace::STATUS_STOPPING.get()
            } else {
                crate::i18n::workspace::STATUS_BUILDING.get()
            };
            return format!("{status} · {seconds:.1}s");
        }
        match self.status {
            BuildStatus::Failed => {
                let errors = self
                    .diagnostics
                    .iter()
                    .filter(|d| d.level == folio_latex_core::DiagnosticLevel::Error)
                    .count();
                if errors > 0 {
                    match crate::i18n::locale() {
                        crate::i18n::Locale::ZhCn => format!("{errors} 个错误"),
                        crate::i18n::Locale::En => format!("{errors}E"),
                    }
                } else {
                    crate::i18n::workspace::status_failed_secs(seconds)
                }
            }
            BuildStatus::Idle | BuildStatus::Success | BuildStatus::Cancelled => String::new(),
        }
    }

    pub(super) fn compile_tooltip(&self, target: &str, source_version: u64) -> String {
        let base = crate::i18n::workspace::tooltip_compile_target(target);
        if self.status == BuildStatus::Cancelled {
            return format!(
                "{base} ({})",
                crate::i18n::workspace::status_cancelled_secs(self.duration.as_secs_f32())
            );
        }
        if self.status != BuildStatus::Success {
            return base;
        }
        let seconds = self.duration.as_secs_f32();
        let mut details = vec![format!("✓ {seconds:.1}s")];
        if let Some(pages) = self.pages_written {
            details.push(match crate::i18n::locale() {
                crate::i18n::Locale::ZhCn => format!("{pages} 页"),
                crate::i18n::Locale::En => format!("{pages}p"),
            });
        }
        if let Some(venue) = &self.conference_template {
            details.push(venue.clone());
        }
        if let Some(engine) = self.last_engine {
            details.push(engine.display_name().to_string());
        }
        if source_version != self.source_version {
            details.push(
                crate::i18n::workspace::STATUS_NEEDS_REBUILD
                    .get()
                    .trim_start_matches(" · ")
                    .to_string(),
            );
        }
        format!("{base} ({})", details.join(" · "))
    }

    pub(super) fn reset_workspace(&mut self, window: &mut Window, cx: &mut App) {
        self.revision_menu = None;
        self.revision_scan = None;
        self.clear_result();
        self.synctex = None;
        self.pages_written = None;
        self.conference_template = None;
        self.last_engine = None;
        self.last_main_file = None;
        self.release_preview(window, cx);
        self.panels.preview = false;
    }

    fn release_preview(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(pane) = self.preview.take() {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(super) fn sync_preview_visibility(&self, unobscured: bool, window: &mut Window, cx: &mut App) {
        if let Some(pane) = &self.preview {
            pane.update(cx, |pane, cx| pane.set_visible(self.panels.preview && unobscured, window, cx));
        }
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        if let Some(pane) = &self.preview {
            pane.update(cx, |pane, cx| pane.refresh_locale(window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_a_batch_waits_for_the_worker_and_skips_remaining_targets() {
        let mut build = Build::default();
        let first = build.begin_batch(vec!["chapter.tex".into(), "notes.md".into()]);
        let (cancelled, sender) = build.start(first, 0, None);

        build.cancel();
        assert!(cancelled.load(Ordering::Relaxed));
        assert!(build.is_running());
        assert!(build.poll().is_none());

        sender.send(BuildEvent::Finished(Ok(BuildResult::plain(
            BuildStatus::Cancelled,
            Duration::ZERO,
            "stopped".into(),
            None,
        )))).unwrap();
        let completion = build.poll().unwrap();
        assert!(completion.next_target.is_none());
        assert!(!build.is_busy());
        assert_eq!(build.status, BuildStatus::Cancelled);
        assert!(build.logs.contains("stopped"));
    }
}

use super::{Workspace, Compile, SyncTexForward, MUTED, button, rgb};
use gpui_kit::base::StyledExt;
use gpui_kit::component::{Sizable, button::{Button, ButtonVariants}};
use crate::{files::{self, FileKind}, model::Project, storage};
use sha2::Digest;
use std::{collections::BTreeSet, path::Path, thread};

impl Workspace {
    pub(super) fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let active_tab_bg = if palette.is_dark() {
            gpui_kit::rgb(palette.selection)
        } else {
            gpui_kit::rgb(palette.hover)
        };
        let preview_tab = |title: &'static str| {
            div()
                .h(px(crate::ui::TAB_HEIGHT))
                .px(SPACING.inset)
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .bg(active_tab_bg)
                .text_size(px(12.5))
                .font_medium()
                .text_color(gpui_kit::rgb(palette.text))
                .child(crate::ui::icon(IconName::FileText).size(px(14.)))
                .child(title)
                .child(with_folio_tooltip(
                    "close-build-preview-tip",
                    "build-preview-bar",
                    crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get(),
                    Button::new("close-build-preview")
                        .ghost()
                        .compact()
                        .with_size(px(16.))
                        .w(px(18.))
                        .h(px(18.))
                        .flex_shrink_0()
                        .icon(crate::ui::icon(IconName::Close).size(px(12.)))
                        .accessibility_label(crate::i18n::workspace::TOOLTIP_CLOSE_TAB.get())
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.build.panels.preview = false;
                            cx.notify();
                        })),
                ))
        };
        if let Some(pane) = &self.build.preview {
            let path = pane.read(cx).path().to_owned();
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    // Keep header transparent so outer `canvas_card`'s rounded surface
                    // shows through cleanly without rectangular corner bleed.
                    div()
                        .h(px(crate::ui::PANE_HEADER_HEIGHT))
                        .px(SPACING.inset_compact)
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .border_b_1()
                        .border_color(gpui_kit::rgb(palette.divider))
                        .child(preview_tab(if self.build.preview_tables_unmarked {
                            crate::i18n::workspace::TEX_DIFF_UNMARKED_TABLES.get()
                        } else if path.to_string_lossy().ends_with("-diff.pdf") {
                            crate::i18n::workspace::TEX_DIFF_PREVIEW.get()
                        } else {
                            crate::i18n::workspace::COMPILE_PREVIEW_TITLE.get()
                        }))
                        .child(div().flex_1())
                        .when(self.build.synctex().is_some(), |bar| {
                            bar.child(with_folio_tooltip(
                                "synctex-forward-tip",
                                "build-preview-bar",
                                crate::i18n::workspace::ACTION_SYNCTEX_FORWARD.get(),
                                crate::ui::control("synctex-forward-btn", IconName::CircleDot)
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.synctex_forward(&SyncTexForward, window, cx)
                                    })),
                            ))
                        })
                        .child(
                            button(
                                "export-build-pdf",
                                crate::i18n::workspace::EXPORT_BTN.get(),
                            )
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.export_pdf(path.clone(), window, cx)
                            })),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .rounded_br(px(crate::ui::PANEL_RADIUS))
                        .overflow_hidden()
                        .child(pane.clone()),
                )
                .into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .rounded_r(px(crate::ui::PANEL_RADIUS))
            .overflow_hidden()
            .child(
                div()
                    .h(px(crate::ui::PANE_HEADER_HEIGHT))
                    .px(SPACING.inset_compact)
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .border_b_1()
                    .border_color(gpui_kit::rgb(palette.divider))
                    .child(preview_tab(crate::i18n::workspace::PREVIEW_TITLE.get())),
            )
            .child(
                div()
                    .flex_1()
                    .rounded_br(px(crate::ui::PANEL_RADIUS))
                    .bg(gpui_kit::rgb(palette.background))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(SPACING.group_tight)
                    .text_color(rgb(MUTED))
                    .child(if self.build.is_busy() {
                        crate::i18n::workspace::STATUS_COMPILING.get()
                    } else {
                        crate::i18n::workspace::STATUS_COMPILE_IDLE.get()
                    }),
            )
            .into_any_element()
    }

    pub(super) fn render_build_log(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let clipboard_context = if self.build.diagnostics.is_empty() {
            String::new()
        } else {
            let root = self
                .projects
                .directory()
                .map(Project::root_path)
                .or_else(|| {
                    let active = self.documents.active();
                    (!active.is_empty())
                        .then(|| self.document_path(active))
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                })
                .unwrap_or_default();
            let main_file = self
                .build
                .last_main_file
                .as_deref()
                .unwrap_or(&self.build.target);
            let engine = self
                .build
                .last_engine
                .unwrap_or(Engine::default())
                .to_latex_core();
            folio_latex_core::diagnostics::format_context_for_clipboard(
                &root,
                main_file,
                engine,
                &self.build.diagnostics,
            )
        };

        let app = cx.entity();
        let app_raw = app.clone();
        let app_open = app.clone();
        let app_engine = app.clone();
        let app_escape = app.clone();
        let app_copy = app.clone();

        log::panel(
            log::LogPanelData {
                logs: self.build.logs.clone(),
                diagnostics: self.build.diagnostics.clone(),
                clipboard_context,
                show_raw_log: self.build.show_raw_log,
                copied_recently: self.build.log_copied,
                tab_selection: self.build.log_tab_selection.clone(),
                terminal_font: crate::model::monospace_family(&self.settings.terminal.font_family)
                    .to_owned()
                    .into(),
            },
            log::LogPanelCallbacks {
                on_close: Rc::new(move |_, _, cx| {
                    app.update(cx, |app, cx| {
                        app.build.panels.logs = false;
                        cx.notify();
                    });
                }),
                on_select_raw: Rc::new(move |raw, _, cx| {
                    app_raw.update(cx, |app, cx| {
                        app.build.show_raw_log = raw;
                        cx.notify();
                    });
                }),
                on_copy: Rc::new(move |payload, _, cx| {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(payload));
                    app_copy.update(cx, |app, cx| {
                        app.build.log_copied = true;
                        app.build.log_copied_gen = app.build.log_copied_gen.wrapping_add(1);
                        let token = app.build.log_copied_gen;
                        cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(1200))
                                .await;
                            let _ = this.update(cx, |app, cx| {
                                if app.build.log_copied_gen == token {
                                    app.build.log_copied = false;
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                        cx.notify();
                    });
                }),
                on_open_location: Rc::new(move |file, line, window, cx| {
                    app_open.update(cx, |app, cx| {
                        app.open_source_at_line(&file, line, window, cx);
                    });
                }),
                on_switch_engine: Rc::new(move |engine, window, cx| {
                    app_engine.update(cx, |app, cx| {
                        app.set_engine(engine, cx);
                        app.compile(&Compile, window, cx);
                    });
                }),
                on_enable_shell_escape: Rc::new(move |window, cx| {
                    app_escape.update(cx, |app, cx| {
                        app.enable_shell_escape(cx);
                        app.compile(&Compile, window, cx);
                    });
                }),
            },
            window,
            cx,
        )
    }

    pub(super) fn clean_rebuild(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.build.is_busy() {
            return;
        }
        if let (Some(project), Ok(data_dir)) = (self.projects.directory(), storage::data_directory()) {
            let build_root = data_dir.join("builds");
            let _ = compiler::clean_tex_work_dir(&build_root, &project.id);
        }
        self.compile(&Compile, window, cx);
    }

    pub(super) fn publish_build_preview(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(existing) = &self.build.preview {
            if existing.read(cx).path() == path.as_path()
                && existing.update(cx, |pane, cx| pane.reload_from_disk(cx))
            {
                return;
            }
        }
        self.build.release_preview(window, cx);
        self.build.preview = Some(self.new_pdf_pane(path, false, window, cx));
    }

    pub(super) fn synctex_forward(
        &mut self,
        _: &SyncTexForward,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((active_path, start_line, end_line, col)) = self.active_text_line_range(cx) else {
            return;
        };
        let rel_path = if self.projects.directory().is_some() {
            active_path
        } else {
            Path::new(&active_path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(active_path)
        };
        self.run_synctex_forward(&rel_path, start_line, end_line, col, cx);
    }

    pub(super) fn synctex_forward_for_editor(
        &mut self,
        path: &Path,
        editor: &Entity<gpui_kit::component::input::EditorState>,
        cx: &mut Context<Self>,
    ) {
        use gpui_kit::component::input::RopeExt as _;
        let (start_line, end_line, col) = {
            let ed = editor.read(cx);
            let range = ed.selected_range();
            let start_pt = ed.text().offset_to_point(range.start);
            let end_offset = if range.end > range.start {
                range.end.saturating_sub(1)
            } else {
                range.end
            };
            let end_pt = ed.text().offset_to_point(end_offset);
            (
                start_pt.row as u32 + 1,
                end_pt.row as u32 + 1,
                start_pt.column as u32 + 1,
            )
        };
        let rel_path = if let Some(root) = self.canonical_project_root() {
            let resolved = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            resolved
                .strip_prefix(&root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"))
        } else {
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned())
        };
        self.run_synctex_forward(&rel_path, start_line, end_line, col, cx);
    }

    fn run_synctex_forward(
        &mut self,
        rel_path: &str,
        start_line: u32,
        end_line: u32,
        col: u32,
        cx: &mut Context<Self>,
    ) {
        let Some(ctx) = self.build.synctex().cloned() else {
            self.report(crate::i18n::workspace::ERR_SYNCTEX_NOT_READY.get(), cx);
            return;
        };
        match folio_latex_core::synctex::forward_search_lines(
            &ctx,
            rel_path,
            start_line,
            end_line,
            col,
        ) {
            Ok(targets) if !targets.is_empty() => {
                let page = targets[0].page as usize;
                let rects: Vec<(f64, f64, f64, f64)> = targets
                    .into_iter()
                    .filter(|t| t.page as usize == page)
                    .map(|t| (t.x, t.y, t.width, t.height))
                    .collect();
                self.build.panels.preview = true;
                if let Some(preview) = &self.build.preview {
                    preview.update(cx, |pane, cx| {
                        pane.flash_synctex_rects(page, rects, cx);
                    });
                }
                cx.notify();
            }
            Ok(_) => self.report(crate::i18n::workspace::ERR_SYNCTEX_NO_MATCH.get(), cx),
            Err(err) => self.report(err, cx),
        }
    }

    pub(super) fn synctex_inverse(
        &mut self,
        pane: &Entity<PdfPane>,
        page: usize,
        x_pt: f64,
        y_pt: f64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Only trigger inverse SyncTeX inside the compiled build preview pane;
        // never hijack double-clicks in standalone PDF reading tabs.
        let is_build_preview = self
            .build
            .preview()
            .is_some_and(|preview| preview.entity_id() == pane.entity_id());
        if !is_build_preview {
            return;
        }
        let Some(ctx) = self.build.synctex().cloned() else {
            return;
        };
        match folio_latex_core::synctex::inverse_search(&ctx, page as u32, x_pt, y_pt) {
            Ok(target) => {
                self.open_source_at_line(&target.path, target.line, window, cx);
            }
            Err(err) => {
                self.report(err, cx);
            }
        }
    }

    /// Returns true when a cancelled build has settled and the window can exit.
    pub(super) fn poll_build(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // Keep the duration current even during quiet compiler phases.
        if self.build.is_running() {
            cx.notify();
        }
        if let Some(completed) = self.build.poll() {
            if self.close_requested {
                self.recycle_unused_on_departure(window, cx);
                self.release_all_html_panes(window, cx);
                self.release_all_drawio_panes(window, cx);
                window.remove_window();
                cx.quit();
                return true;
            }
            if let Some(path) = completed.preview {
                self.publish_build_preview(path, window, cx);
            }
            if let Some(error) = completed.error {
                self.report(error, cx);
            }
            self.build.panels.logs = self.build.failed();
            self.sync_latex_diagnostics_to_open_editors(cx);
            self.refresh_latex_index(cx);
            if let Some(target) = completed.next_target {
                self.prepare_batch_target(target, window, cx);
            }
        }
        if let Some(target) = self.build.take_ready_target() {
            self.start_build(target, None, cx);
        }
        false
    }
    pub(super) fn compile_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.build.is_busy() {
            return;
        }
        let targets: Vec<_> = self
            .tree.selected_files()
            .iter()
            .filter(|path| {
                files::is_tex(Path::new(path))
                    || files::is_markdown(path)
                    || files::document_kind(Path::new(path)) == Some(FileKind::Image)
            })
            .cloned()
            .collect();
        if targets.is_empty() {
            self.report(crate::i18n::workspace::ERR_SELECT_COMPILE_FILE.get(), cx);
            return;
        }
        let mut outputs = BTreeSet::new();
        if targets.iter().any(|target| {
            !outputs.insert(
                Path::new(target)
                    .with_extension("pdf")
                    .to_string_lossy()
                    .to_lowercase(),
            )
        }) {
            self.report(crate::i18n::workspace::ERR_SAME_PDF_OUTPUT.get(), cx);
            return;
        }
        if !self.save_all(cx) {
            return;
        }
        let target = self.build.begin_batch(targets);
        self.prepare_batch_target(target, window, cx);
    }

    fn prepare_batch_target(&mut self, target: String, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.tree.files().iter().find(|file| file.path == target).cloned();
        let result = file
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    crate::i18n::workspace::ERR_COMPILE_TARGET_MISSING.get(),
                )
            })
            .and_then(|file| self.open_file(&file, window, cx));
        if let Err(error) = result {
            self.build.abort_batch();
            self.report(error, cx);
            return;
        }
        self.build.wait_for_paint(target);
        cx.notify();
    }

    pub(super) fn compile_target(&self) -> Option<String> {
        let focused = self.documents.focused_markdown().unwrap_or(self.documents.active());
        if files::is_markdown(focused)
            || (self.documents.focused_markdown().is_none()
                && files::document_kind(Path::new(self.documents.active())) == Some(FileKind::Image))
            || (self.projects.active_id().is_none()
                && files::is_tex(Path::new(self.documents.active())))
        {
            return Some(focused.to_owned());
        }
        let project = self.projects.directory()?;
        let active = self.documents.active();
        let open_tex = files::is_tex(Path::new(active)).then_some(active);
        let key = CompileTargetKey {
            active: active.to_owned(),
            project_id: self.projects.active_id().map(str::to_owned),
            project_root: project.root_path(),
            configured_main: project.main_file.clone(),
            listing_revision: self.tree.listing_revision,
            source_version: if open_tex.is_some() {
                self.documents.source_version()
            } else {
                0
            },
        };
        if let Some((cached_key, cached_target)) = self.build.compile_target_cache.borrow().as_ref()
            && *cached_key == key
        {
            return cached_target.clone();
        }
        let candidates: Vec<String> = self
            .tree
            .files()
            .iter()
            .filter(|f| files::is_tex(Path::new(&f.path)))
            .map(|f| f.path.clone())
            .collect();
        let configured = (!project.main_file.is_empty()).then_some(project.main_file.as_str());
        let resolved = folio_latex_core::root::resolve_compile_root(
            &key.project_root,
            open_tex,
            configured,
            &candidates,
        )
        .or_else(|| configured.map(str::to_owned));
        *self.build.compile_target_cache.borrow_mut() = Some((key, resolved.clone()));
        resolved
    }

    pub(super) fn compile(&mut self, _: &Compile, _: &mut Window, cx: &mut Context<Self>) {
        if self.build.is_busy() {
            self.build.cancel();
            cx.notify();
            return;
        }
        // Match the original app: a focused Markdown split overrides the active
        // tab; other files use the resolved TeX entry point.
        let Some(target) = self.compile_target() else {
            self.report(crate::i18n::workspace::ERR_SELECT_MAIN_TEX.get(), cx);
            return;
        };
        self.start_build(target, None, cx);
    }

    fn pick_tex_revision(&mut self, target: String, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.document_path(&target);
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(crate::i18n::workspace::TEX_DIFF_PICK.get())
            .add_filter("LaTeX", &["tex"]);
        self.dialogs.set_native_open(true);
        cx.spawn_in(window, async move |this, cx| {
            let file = dialog.pick_file().await;
            let _ = this.update_in(cx, |app, _, cx| {
                app.dialogs.set_native_open(false);
                if let Some(file) = file {
                    if file.path() == current {
                        app.report(crate::i18n::workspace::TEX_DIFF_SAME.get(), cx);
                    } else if !app.build.is_busy() && app.document_path(&target) == current {
                        app.start_build(target, Some(compiler::Revision::File(file.path().to_owned())), cx);
                    }
                }
            });
        }).detach();
    }

    pub(super) fn start_build(&mut self, target: String, revision: Option<compiler::Revision>, cx: &mut Context<Self>) {
        let mut project = self.projects.directory().cloned().unwrap_or_else(|| {
            let source = PathBuf::from(&target);
            let root = source.parent().expect("standalone document has a parent");
            // The synthetic compile context only supplies latexmk's working directory;
            // it is never stored in the user's project list.
            let hash = sha2::Sha256::digest(source.as_os_str().to_string_lossy().as_bytes());
            let id = hash
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            Project {
                id: format!("standalone-{id}"),
                name: source
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                folder: root.to_string_lossy().into_owned(),
                main_file: source
                    .file_name()
                    .expect("standalone document has a name")
                    .to_string_lossy()
                    .into_owned(),
                engine: Engine::default(),
                shell_escape: false,
                document_engines: Default::default(),
            }
        });
        if !self.save_all(cx) {
            self.build.abort_batch();
            return;
        }
        let mut build_root = match storage::data_directory() {
            Ok(path) => path.join("builds"),
            Err(error) => {
                self.build.abort_batch();
                self.report(error, cx);
                return;
            }
        };
        if self.build.is_batch() {
            use sha2::{Digest, Sha256};
            // Different directories can contain TeX sources with the same stem;
            // their latexmk work files must not share an output directory.
            let hash: String = Sha256::digest(target.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            build_root = build_root.join(format!("batch-{hash}"));
        }
        let kind = FileKind::for_open_path(Path::new(&target));
        let markdown = (kind == FileKind::Markdown).then(|| target.clone());
        let is_image = kind == FileKind::Image;
        if markdown.is_none() && !is_image && self.projects.directory().is_some() {
            project.main_file = target.clone();
        }
        let capture = markdown.as_ref().map(|file| {
            self.documents.markdown_export_pane(file).clone()
        });
        let (cancelled, sender) = self.build.start(target.clone(), self.documents.source_version(), capture.clone());
        self.build.panels.preview = true;
        self.notice = None;
        if let Some((file, pane)) = markdown.zip(capture) {
            let root = project.root_path();
            let source = root.join(&file);
            let request = crate::markdown::pdf::ExportRequest {
                destination: source.with_extension("pdf"),
                root,
                source,
                preview: build_root.join(&project.id).join("preview.pdf"),
                cancelled,
                complete: Box::new(move |result| {
                    let _ = sender.send(BuildEvent::Finished(result));
                }),
                started: Instant::now(),
            };
            pane.update(cx, |pane, cx| pane.export_pdf(request, cx));
        } else if is_image {
            let root = project.root_path();
            let source = root.join(&target);
            let destination = source.with_extension("pdf");
            let preview = build_root.join(&project.id).join("preview.pdf");
            let started = Instant::now();
            thread::spawn(move || {
                let result = crate::image::export_image_to_pdf(
                    Some(&root),
                    &source,
                    &destination,
                    &preview,
                    cancelled,
                    started,
                );
                let _ = sender.send(BuildEvent::Finished(result));
            });
        } else {
            thread::spawn(move || {
                let log_sender = sender.clone();
                let on_log = move |line: &str| {
                    let _ = log_sender.send(BuildEvent::Log(line.to_owned()));
                };
                let old = match &revision {
                    Some(compiler::Revision::File(path)) => Some(path.clone()),
                    _ => None,
                };
                let mut result = compiler::compile_tex(&project, &build_root, cancelled, on_log, revision);
                if let (Ok(outcome), Some(old)) = (&mut result, old)
                    && outcome.status == BuildStatus::Success
                    && let Err(error) = revision::remember(project.root_path().join(&project.main_file), old)
                {
                    outcome.log.push_str(&format!("\n{} {error}\n", crate::i18n::workspace::TEX_DIFF_RECENT.get()));
                }
                let _ = sender.send(BuildEvent::Finished(result));
            });
        }
        cx.notify();
    }
}
