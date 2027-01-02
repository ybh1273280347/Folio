//! Workspace coordination for the global knowledge graph tab, right-panel local graph,
//! and in-graph append-only link creation.

use super::{Workspace, panels::RightPanelView};
use crate::files::{self, FileKind, ProjectFile};
use crate::ui::{RADIUS, SPACING, with_folio_tooltip};
use gpui_kit::{assets::IconName, base::StyledExt, prelude::FluentBuilder, *};
use std::path::Path;
use crate::graph::{GraphPane, GraphPaneEvent, project::project_graph};
use std::sync::Arc;

/// Both graph panes render the same source data, but can refresh independently
/// when one of the panes is hidden.
pub(super) struct GraphViews {
    global: Entity<GraphPane>,
    local: Entity<GraphPane>,
    open: bool,
    global_dirty: bool,
    local_dirty: bool,
    refresh_pending: bool,
}

impl GraphViews {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let global = cx.new(|cx| GraphPane::new(window, cx));
        let local = cx.new(|cx| GraphPane::new_local(window, cx));
        for pane in [&global, &local] {
            cx.subscribe_in(pane, window, |app, _, event: &GraphPaneEvent, window, cx| {
                app.handle_graph_event(event, window, cx);
            })
            .detach();
        }
        Self { global, local, open: false, global_dirty: true, local_dirty: true, refresh_pending: false }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) {
        self.open = false;
    }

    pub(super) fn render_global(&self) -> AnyElement {
        self.global.clone().into_any_element()
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        for pane in [&self.global, &self.local] {
            pane.update(cx, |pane, cx| pane.refresh_locale(window, cx));
        }
    }
}

impl Workspace {
    pub(super) fn open_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trash.dismiss();
        self.cards.dismiss();
        self.database.dismiss();
        self.graph.open = true;
        let active = self.documents.active().to_owned();
        self.graph.global.update(cx, |pane, cx| {
            pane.set_active_document(&active, cx);
            pane.focus(window, cx);
        });
        if self.graph.global_dirty {
            self.refresh_graph_data(true, cx);
        }
        cx.notify();
    }

    pub(super) fn close_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.graph.open {
            return;
        }
        self.graph.dismiss();
        if self.promote_first_reading_pane_if_tabs_empty(true, window, cx) {
            if let Err(error) = self.remember_session() {
                self.report(error, cx);
            }
        } else {
            self.focus_active_or_workspace(window, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.graph.open {
            self.close_graph(window, cx);
        } else {
            self.open_graph(window, cx);
        }
    }

    pub(super) fn toggle_local_graph_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right_panel.is_showing(RightPanelView::Graph) {
            self.close_right_panel(window, cx);
        } else {
            self.open_right_panel(RightPanelView::Graph, window, cx);
        }
    }

    pub(super) fn focus_local_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.documents.active();
        self.graph.local.update(cx, |pane, cx| {
            pane.set_active_document(active, cx);
            pane.focus(window, cx);
        });
        if self.graph.local_dirty {
            self.refresh_graph_data(true, cx);
        }
    }

    pub(in crate::workspace) fn sync_graph_active_document(&mut self, path: &str, cx: &mut Context<Self>) {
        self.graph.global
            .update(cx, |pane, cx| pane.set_active_document(path, cx));
        self.graph.local
            .update(cx, |pane, cx| pane.set_active_document(path, cx));
    }

    pub(in crate::workspace) fn mark_graph_dirty(&mut self, cx: &mut Context<Self>) {
        self.mark_cards_dirty(cx);
        self.graph.global_dirty = true;
        self.graph.local_dirty = true;
        let local_visible = self.right_panel.is_showing(RightPanelView::Graph);
        if self.graph.refresh_pending || !(self.graph.open || local_visible) {
            return;
        }
        // A save or watcher batch can update several links and tags in the same turn.
        self.graph.refresh_pending = true;
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |app, cx| {
                app.graph.refresh_pending = false;
                app.refresh_graph_data(false, cx);
            });
        });
    }

    fn refresh_graph_data(&mut self, reset_fit: bool, cx: &mut Context<Self>) {
        let global = self.graph.open && self.graph.global_dirty;
        let local = self.right_panel.is_showing(RightPanelView::Graph) && self.graph.local_dirty;
        if !(global || local) {
            return;
        }
        if let Err(error) = self.ensure_project_canvas_links(cx) {
            self.report(error, cx);
            return;
        }
        let db_path = self.metadata_db_path();
        let loose_paths = if self.projects.directory().is_none() {
            self.documents.tabs()
        } else {
            &[]
        };
        let snapshot = match project_graph(
            db_path.as_deref(), self.tree.files(), self.tags.snapshot(), loose_paths,
        ) {
            Ok(snapshot) => Arc::new(snapshot),
            Err(error) => {
                self.report(error, cx);
                return;
            }
        };

        if global {
            self.graph.global.update(cx, |pane, cx| pane.set_snapshot(snapshot.clone(), reset_fit, cx));
            self.graph.global_dirty = false;
        }
        if local {
            self.graph.local.update(cx, |pane, cx| pane.set_snapshot(snapshot, reset_fit, cx));
            self.graph.local_dirty = false;
        }
    }

    pub(super) fn reset_graph_after_project_switch(&mut self, cx: &mut Context<Self>) {
        self.reset_cards_after_project_switch(cx);
        self.graph.dismiss();
        self.invalidate_canvas_link_backfill();
        self.graph.global.update(cx, |pane, cx| pane.clear(cx));
        self.graph.local.update(cx, |pane, cx| pane.clear(cx));
        let active = self.documents.active().to_owned();
        self.sync_graph_active_document(&active, cx);
        self.mark_graph_dirty(cx);
    }

    fn reindex_graph(&mut self, cx: &mut Context<Self>) {
        self.invalidate_canvas_link_backfill();
        self.sync_project_markdown_links(cx);
        self.mark_graph_dirty(cx);
    }

    fn handle_graph_event(
        &mut self,
        event: &GraphPaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GraphPaneEvent::OpenFile { rel_path, split } => {
                let full = self.document_path(rel_path);
                if !full.is_file() {
                    self.report(crate::i18n::workspace::err_file_not_found(&full), cx);
                    self.mark_graph_dirty(cx);
                    return;
                }
                if !files::is_relevant(&full) {
                    self.report(crate::i18n::workspace::err_unsupported_open(&full), cx);
                    return;
                }
                let file = ProjectFile {
                    kind: FileKind::for_open_path(&full),
                    path: rel_path.clone(),
                };
                if *split && files::is_relevant(Path::new(&file.path)) {
                    self.open_reading_pane(&file, window, cx);
                } else if let Err(error) = self.open_file(&file, window, cx) {
                    self.report(error, cx);
                }
            }
            GraphPaneEvent::OpenSourceLocation {
                source_rel,
                label,
                line,
                node_id,
                split,
            } => {
                self.open_graph_source_location(
                    source_rel,
                    label,
                    *line,
                    node_id.as_deref(),
                    *split,
                    window,
                    cx,
                );
            }
            GraphPaneEvent::CreateMarkdown { rel_path } => {
                let Some(project) = self.projects.directory() else {
                    return;
                };
                let root = project.root_path();
                let normalized = rel_path.trim().replace('\\', "/");
                if normalized.is_empty()
                    || Path::new(&normalized)
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_)))
                {
                    return;
                }
                let target_rel = if files::is_markdown(&normalized) {
                    normalized
                } else {
                    format!("{normalized}.md")
                };
                let full = root.join(&target_rel);
                if !full.exists() {
                    if let Some(parent) = full.parent()
                        && let Err(error) = std::fs::create_dir_all(parent)
                    {
                        self.report(error.to_string(), cx);
                        return;
                    }
                    let title = full
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Untitled".to_owned());
                    if let Err(error) = std::fs::write(&full, format!("# {title}\n\n")) {
                        self.report(error.to_string(), cx);
                        return;
                    }
                }
                let file = ProjectFile {
                    kind: FileKind::for_open_path(&full),
                    path: target_rel.clone(),
                };
                self.tree.insert_file(file.clone());
                if let Some((parent, _)) = target_rel.rsplit_once('/') {
                    self.documents.record_local_folder(&root, parent);
                }
                self.documents.record_local_tree_path(&full);
                self.documents.record_local_write(&full);
                self.expand_ancestors(&target_rel);
                self.sync_project_markdown_links(cx);
                self.mark_graph_dirty(cx);
                self.mark_database_dirty(cx);
                self.schedule_rag_sync();
                if let Err(error) = self.open_file(&file, window, cx) {
                    self.report(error, cx);
                }
            }
            GraphPaneEvent::AppendLink {
                source_rel,
                target_rel,
                target_title,
            } => {
                self.append_markdown_link_from_graph(source_rel, target_rel, target_title, window, cx);
            }
            GraphPaneEvent::CopyLink {
                markdown_link,
                title,
            } => {
                cx.write_to_clipboard(ClipboardItem::new_string(markdown_link.clone()));
                self.report(crate::i18n::graph::copied_link_notice(title), cx);
            }
            GraphPaneEvent::RevealInTree { rel_path } => {
                self.reveal_file_in_tree(rel_path, cx);
            }
            GraphPaneEvent::RefreshRequested => {
                self.reindex_graph(cx);
            }
        }
    }

    fn append_markdown_link_from_graph(
        &mut self,
        source_rel: &str,
        target_rel: &str,
        target_title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let url = crate::markdown::links::format_root_link_url(target_rel);
        let entry = format!("- [{target_title}]({url})");
        let source_name = Path::new(source_rel)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| source_rel.to_owned());

        let append_entry = |current: &str| -> String {
            let mut next = current.to_owned();
            if !next.is_empty() && !next.ends_with('\n') {
                next.push('\n');
            }
            next.push_str(&entry);
            next.push('\n');
            next
        };

        if let Some(buffer) = self.documents.open_buffer(source_rel) {
            let was_dirty = buffer.is_dirty();
            let next_text = append_entry(buffer.text());
            self.edit_document(source_rel, next_text, cx);
            self.sync_markdown_panes(source_rel, window, cx);
            if !was_dirty {
                match self.save_file(source_rel, false, cx) {
                    Ok(true) => {
                        self.report(
                            crate::i18n::graph::appended_link_notice(&source_name, target_title, true),
                            cx,
                        );
                    }
                    Ok(false) => {
                        self.report(
                            crate::i18n::graph::appended_link_notice(&source_name, target_title, false),
                            cx,
                        );
                    }
                    Err(error) => self.report(error, cx),
                }
            } else {
                self.report(
                    crate::i18n::graph::appended_link_notice(&source_name, target_title, false),
                    cx,
                );
            }
            return;
        }

        let Some(project) = self.projects.directory() else {
            return;
        };
        let root = project.root_path();
        let disk = match files::read_document(&root, source_rel) {
            Ok(doc) => doc,
            Err(error) => {
                self.report(error, cx);
                return;
            }
        };
        let next_text = append_entry(&disk.text);
        match files::save_document(&root, source_rel, &next_text, &disk.revision) {
            Ok(Ok(saved)) => {
                self.documents.record_local_write(&root.join(source_rel));
                self.sync_markdown_links_from_text(source_rel, &saved.text, cx);
                self.schedule_rag_sync();
                self.report(
                    crate::i18n::graph::appended_link_notice(&source_name, target_title, true),
                    cx,
                );
            }
            Ok(Err(_disk)) => {
                self.report(crate::i18n::graph::ERR_APPEND_CONFLICT.get(), cx);
            }
            Err(error) => self.report(error, cx),
        }
    }

    pub(super) fn render_local_graph_panel(&self, _window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.settings.theme.palette;
        let chrome_bg = gpui_kit::rgb(palette.surface);
        let title_size = (f32::from(self.settings.interface_font_size) - 1.0).max(11.0);
        let active = self.documents.active();
        let header_title = if active.is_empty() {
            crate::i18n::graph::LOCAL_PANEL_TITLE.get().to_owned()
        } else {
            Path::new(active)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| crate::i18n::graph::LOCAL_PANEL_TITLE.get().to_owned())
        };
        let depth = self.graph.local.read(cx).focus_depth();
        let has_target = self.graph.local.read(cx).has_local_target();

        let header = div()
            .h(px(crate::ui::PANE_HEADER_HEIGHT))
            .px(SPACING.inset_compact)
            .flex_shrink_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline_tight)
            .bg(chrome_bg)
            .border_b_1()
            .border_color(gpui_kit::rgb(palette.divider))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .min_w_0()
                    .child(with_folio_tooltip(
                        "local-graph-back-to-hub-tip",
                        "right-panel-header",
                        crate::i18n::common::BACK_TO_HUB.get(),
                        crate::ui::panel_toolbar_button("local-graph-back-to-hub", palette, cx)
                            .icon(crate::ui::icon(IconName::ChevronLeft).size(px(15.)))
                            .accessibility_label(crate::i18n::common::BACK_TO_HUB.get())
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.open_right_panel(RightPanelView::Hub, window, cx);
                            })),
                    ))
                    .child(
                        crate::ui::icon(IconName::ChartNetwork)
                            .w(px(15.))
                            .h(px(15.))
                            .flex_shrink_0()
                            .text_color(gpui_kit::rgb(palette.accent)),
                    )
                    .child(
                        div()
                            .text_size(px(title_size))
                            .font_medium()
                            .text_color(gpui_kit::rgb(palette.text))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(header_title),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .flex_shrink_0()
                    .when(has_target, |row| {
                        row.child(
                            div()
                                .id("local-graph-hop-1")
                                .h(px(22.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(11.))
                                .when(depth == 1, |el| {
                                    el.bg(gpui_kit::rgb(palette.selection))
                                        .font_medium()
                                        .text_color(gpui_kit::rgb(palette.text))
                                })
                                .when(depth != 1, |el| {
                                    el.text_color(gpui_kit::rgb(palette.muted))
                                        .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                })
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.graph.local.update(cx, |pane, cx| pane.set_focus_depth(1, cx));
                                }))
                                .child(crate::i18n::graph::HOP_1.get()),
                        )
                        .child(
                            div()
                                .id("local-graph-hop-2")
                                .h(px(22.))
                                .px(SPACING.inset_compact)
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(11.))
                                .when(depth == 2, |el| {
                                    el.bg(gpui_kit::rgb(palette.selection))
                                        .font_medium()
                                        .text_color(gpui_kit::rgb(palette.text))
                                })
                                .when(depth != 2, |el| {
                                    el.text_color(gpui_kit::rgb(palette.muted))
                                        .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                })
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.graph.local.update(cx, |pane, cx| pane.set_focus_depth(2, cx));
                                }))
                                .child(crate::i18n::graph::HOP_2.get()),
                        )
                    })
                    .child(with_folio_tooltip(
                        "local-graph-refresh-tip",
                        "right-panel-header",
                        crate::i18n::graph::TOOLTIP_REFRESH.get(),
                        crate::ui::panel_toolbar_button("local-graph-refresh", palette, cx)
                            .icon(crate::ui::icon(IconName::RefreshCw).size(px(14.)))
                            .accessibility_label(crate::i18n::graph::TOOLTIP_REFRESH.get())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.reindex_graph(cx);
                            })),
                    ))
                    .child(with_folio_tooltip(
                        "local-graph-open-global-tip",
                        "right-panel-header",
                        crate::i18n::graph::TOOLTIP_EXPAND_GLOBAL_GRAPH.get(),
                        crate::ui::panel_toolbar_button("local-graph-open-global", palette, cx)
                            .icon(crate::ui::icon(IconName::ExternalLink).size(px(14.)))
                            .accessibility_label(
                                crate::i18n::graph::TOOLTIP_EXPAND_GLOBAL_GRAPH.get(),
                            )
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.open_graph(window, cx);
                            })),
                    ))
                    .child(with_folio_tooltip(
                        "local-graph-maximize-tip",
                        "right-panel-header",
                        crate::i18n::ai::MAXIMIZE_RESTORE.get(),
                        crate::ui::panel_toolbar_button("local-graph-maximize", palette, cx)
                            .icon(crate::ui::icon(IconName::Maximize2).size(px(15.)))
                            .accessibility_label(crate::i18n::ai::MAXIMIZE_RESTORE.get())
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.right_panel.toggle_maximized();
                                cx.notify();
                            })),
                    )),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(self.graph.local.clone()),
            )
            .into_any_element()
    }
}
