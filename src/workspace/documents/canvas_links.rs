//! Bidirectional navigation, backlink indexing, and path relocation for `.canvas` files.

use super::{PaneKey, Workspace};
use crate::{files::{self, FileKind, ProjectFile}, storage, theme::color as rgb, ui::{RADIUS, SPACING}};
use gpui_kit::{assets::IconName, prelude::FluentBuilder, *};
use std::{collections::BTreeSet, io, path::Path};
use crate::canvas::{CanvasBacklink, KnowledgeAnchor, index as canvas_index};
use folio_canvas::{Scene, SceneFile};

impl Workspace {
    pub(super) fn sync_saved_canvas(
        &mut self, path: &str, draft: &crate::canvas::CanvasDraft, cx: &mut Context<Self>,
    ) {
        let Some(db) = self.metadata_db_path() else { return };
        match self.documents.canvas_index.sync(&db, path, draft.links()) {
            Ok(false) => return,
            Ok(true) => {}
            Err(error) => {
                self.documents.canvas_index = Default::default();
                self.invalidate_canvas_link_backfill();
                self.report(error, cx);
            }
        }
        self.refresh_active_canvas_backlinks();
        self.push_canvas_backlinks_to_open_panes(cx);
        self.mark_database_backlinks_dirty(cx);
        self.mark_graph_dirty(cx);
    }

    pub(in crate::workspace) fn invalidate_canvas_link_backfill(&mut self) {
        self.documents.canvas_links_indexed = false;
    }

    pub(in crate::workspace) fn sync_canvas_index_from_text(
        &mut self, rel_path: &str, text: &str, cx: &mut Context<Self>,
    ) {
        if !files::is_canvas(rel_path) {
            return;
        }
        let Some(db_path) = self.metadata_db_path() else {
            return;
        };
        // The backlink index reflects the persisted canvas, including external edits.
        let result = match SceneFile::parse(text) {
            Ok(doc) => canvas_index::sync_canvas_links(&db_path, rel_path, &doc),
            Err(_) => canvas_index::remove_canvas_links(&db_path, rel_path),
        };
        if let Err(error) = result {
            self.invalidate_canvas_link_backfill();
            self.report(error, cx);
        }
        self.refresh_active_canvas_backlinks();
        self.push_canvas_backlinks_to_open_panes(cx);
        self.mark_database_backlinks_dirty(cx);
        self.mark_graph_dirty(cx);
    }

    /// Backfills canvases once per project visit. Saves and the file watcher maintain the index afterward.
    pub(in crate::workspace) fn ensure_project_canvas_links(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.documents.canvas_links_indexed {
            return Ok(());
        }
        let Some(project) = self.projects.directory() else {
            return Ok(());
        };
        let root = project.root_path();
        let db_path = storage::project_metadata_path(&root);
        for file in self.tree.files().iter().filter(|f| f.kind == FileKind::Canvas) {
            match files::read_document(&root, &file.path) {
                Ok(disk) => match SceneFile::parse(&disk.text) {
                    Ok(doc) => canvas_index::sync_canvas_links(&db_path, &file.path, &doc)?,
                    Err(_) => canvas_index::remove_canvas_links(&db_path, &file.path)?,
                },
                Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) => {
                    canvas_index::remove_canvas_links(&db_path, &file.path)?;
                }
                Err(error) => return Err(format!("{}: {error}", root.join(&file.path).display())),
            }
        }
        self.documents.canvas_links_indexed = true;
        self.refresh_active_canvas_backlinks();
        self.push_canvas_backlinks_to_open_panes(cx);
        self.mark_database_backlinks_dirty(cx);
        Ok(())
    }

    pub(in crate::workspace) fn remove_canvas_index(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        if !files::is_canvas(rel_path) {
            return;
        }
        if let Some(db_path) = self.metadata_db_path()
            && let Err(error) = canvas_index::remove_canvas_links(&db_path, rel_path)
        {
            self.invalidate_canvas_link_backfill();
            self.report(error, cx);
        }
        self.refresh_active_canvas_backlinks();
        self.push_canvas_backlinks_to_open_panes(cx);
        self.mark_database_backlinks_dirty(cx);
        self.mark_graph_dirty(cx);
    }

    pub(in crate::workspace) fn refresh_active_canvas_backlinks(&mut self) {
        if self.documents.active.is_empty() || files::is_canvas(&self.documents.active) {
            self.documents.active_canvas_backlinks.clear();
            return;
        }
        let Some(db_path) = self.metadata_db_path() else {
            self.documents.active_canvas_backlinks.clear();
            return;
        };
        let entries = canvas_index::backlinks_for(&db_path, &self.documents.active);
        let mut live = Vec::with_capacity(entries.len());
        let mut stale = std::collections::BTreeSet::new();
        for link in entries {
            if self.document_path(&link.canvas_path).is_file() {
                live.push(link);
            } else {
                stale.insert(link.canvas_path);
            }
        }
        for path in stale {
            let _ = canvas_index::remove_canvas_links(&db_path, &path);
        }
        self.documents.active_canvas_backlinks = live;
    }

    pub(in crate::workspace) fn push_canvas_backlinks_to_open_panes(
        &self,
        cx: &mut Context<Self>,
    ) {
        let Some(db_path) = self.metadata_db_path() else {
            return;
        };
        let targets: BTreeSet<_> = self.documents.pdf_panes.keys()
            .chain(self.documents.markdown_panes.keys())
            .map(|key| key.path.as_str())
            .collect();
        if targets.is_empty() {
            return;
        }
        let links = canvas_index::backlinks_for_targets(&db_path, targets);
        for (key, pane) in &self.documents.pdf_panes {
            let entries = links.get(key.path.as_str()).cloned().unwrap_or_default();
            pane.update(cx, |pane, cx| pane.set_canvas_backlinks(entries, cx));
        }
        for (key, pane) in &self.documents.markdown_panes {
            let entries = links.get(key.path.as_str()).cloned().unwrap_or_default();
            pane.update(cx, |pane, cx| pane.set_canvas_backlinks(entries, cx));
        }
    }

    pub(super) fn canvas_backlinks_for_source(
        &mut self,
        path: &str,
        cx: &mut Context<Self>,
    ) -> Vec<CanvasBacklink> {
        let Some(db_path) = self.metadata_db_path() else {
            return Vec::new();
        };
        let links = canvas_index::backlinks_for(&db_path, path);
        // Legacy rows lack either the Markdown ordinal or the entire anchor reference.
        if !self.documents.canvas_links_indexed
            && self.projects.directory().is_some()
            && links.iter().any(|link| {
                link.anchor_ref.starts_with("md_quote:")
                    || (link.anchor_ref.is_empty()
                        && matches!(link.anchor_kind.as_str(), "quote" | "pdf-ann"))
            })
        {
            match self.ensure_project_canvas_links(cx) {
                Ok(()) => return canvas_index::backlinks_for(&db_path, path),
                Err(error) => self.report(error, cx),
            }
        }
        links
    }

    pub(in crate::workspace) fn open_canvas_backlink(
        &mut self,
        backlink: &CanvasBacklink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = self.document_path(&backlink.canvas_path);
        if !full.is_file() {
            self.remove_canvas_index(&backlink.canvas_path, cx);
            self.report(crate::i18n::workspace::err_file_not_found(&full), cx);
            return;
        }
        if !files::is_relevant(&full) {
            self.remove_canvas_index(&backlink.canvas_path, cx);
            self.report(crate::i18n::workspace::err_unsupported_open(&full), cx);
            return;
        }
        // If this canvas is already open side-by-side in a reading split, focus it in place
        // instead of replacing the source document tab.
        if !self.zen_mode && let Some(pane) = self
            .documents
            .canvas_panes
            .get(&PaneKey::reading(&backlink.canvas_path))
            .filter(|_| self.documents.reading_panes.contains(&backlink.canvas_path))
            .cloned()
        {
            let node_id = backlink.node_id.clone();
            pane.update(cx, |pane, cx| pane.focus_node(&node_id, window, cx));
            return;
        }
        let file = ProjectFile {
            kind: FileKind::for_open_path(&full),
            path: backlink.canvas_path.clone(),
        };
        if let Err(error) = self.open_file(&file, window, cx) {
            self.report(error, cx);
            return;
        }
        if let Some(pane) = self
            .documents
            .canvas_panes
            .get(&PaneKey::tab(&backlink.canvas_path))
            .cloned()
        {
            let node_id = backlink.node_id.clone();
            pane.update(cx, |pane, cx| pane.focus_node(&node_id, window, cx));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::workspace) fn send_markdown_selection_to_canvas(
        &mut self,
        source_path: &str,
        quote: String,
        occurrence: usize,
        heading_path: Vec<String>,
        line_hint: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview: String = quote.lines().next().unwrap_or("").chars().take(120).collect();
        let norm_source = source_path.replace('\\', "/");
        let anchor = KnowledgeAnchor::MarkdownQuote {
            path: norm_source.clone(),
            quote,
            occurrence,
            heading_path,
            line_hint,
        };
        let source_folder = Path::new(&norm_source)
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .filter(|s| !s.is_empty());
        let default_stem = Path::new(&norm_source)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("notes");
        self.dispatch_anchor_to_canvas(preview, anchor, source_folder, default_stem, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::workspace) fn send_pdf_annotation_to_canvas(
        &mut self,
        pdf_full_path: &Path,
        annotation_id: u64,
        page_1based: usize,
        quote: String,
        rects: &[crate::annotations::AnnotationRect],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rel_pdf = if let Some(root) = self.canonical_project_root()
            && let Ok(canon_pdf) = dunce::canonicalize(pdf_full_path)
            && let Ok(rel) = canon_pdf.strip_prefix(&root)
        {
            rel.to_string_lossy().replace('\\', "/")
        } else {
            pdf_full_path.to_string_lossy().into_owned()
        };
        let preview = if quote.trim().is_empty() {
            crate::i18n::canvas::pdf_page_annotation_preview(page_1based)
        } else {
            quote.lines().next().unwrap_or("").chars().take(120).collect()
        };
        let norm_rects = rects
            .iter()
            .map(|r| crate::canvas::anchor::NormalizedRect {
                x: r.x,
                y: r.y,
                w: r.w,
                h: r.h,
            })
            .collect();
        let anchor = KnowledgeAnchor::PdfAnnotation {
            path: rel_pdf.clone(),
            annotation_id,
            page: page_1based,
            quote,
            rects: norm_rects,
        };
        let source_folder = if !Path::new(&rel_pdf).is_absolute() {
            Path::new(&rel_pdf)
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        let default_stem = Path::new(&rel_pdf)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("notes");
        self.dispatch_anchor_to_canvas(preview, anchor, source_folder, default_stem, window, cx);
    }

    fn dispatch_anchor_to_canvas(
        &mut self,
        preview: String,
        anchor: KnowledgeAnchor,
        source_folder: Option<String>,
        default_stem: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open_split) = self
            .documents
            .reading_panes
            .iter()
            .rev()
            .find(|p| files::is_canvas(p))
            .cloned()
        {
            self.insert_anchor_into_canvas(&open_split, preview, anchor, window, cx);
            return;
        }

        let default_name = format!("{default_stem}.canvas");
        let name_input = cx.new(|cx| {
            let mut state = gpui_kit::component::input::InputState::new(window, cx)
                .placeholder(crate::i18n::canvas::PICKER_NEW_PLACEHOLDER.get());
            state.set_value(default_name, window, cx);
            state.focus(window, cx);
            state
        });
        let submit_sub = cx.subscribe_in(
            &name_input,
            window,
            |app, _, event: &gpui_kit::component::input::InputEvent, window, cx| {
                if matches!(event, gpui_kit::component::input::InputEvent::PressEnter { .. }) {
                    app.create_and_insert_pending_canvas(window, cx);
                }
            },
        );
        if self.documents.pending_canvas_insert.is_none() {
            self.documents.canvas_picker_presence.snap(false);
        }
        self.documents.pending_canvas_insert = Some(super::PendingCanvasInsert {
            preview,
            anchor,
            source_folder,
            name_input,
            _submit_sub: submit_sub,
        });
        self.documents.canvas_picker_open = true;
        cx.notify();
    }

    fn insert_anchor_into_canvas(
        &mut self,
        target_canvas: &str,
        preview: String,
        anchor: KnowledgeAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = self.document_path(target_canvas);
        let file = ProjectFile {
            kind: FileKind::for_open_path(&full),
            path: target_canvas.to_owned(),
        };
        let target_key = if self.documents.tabs.contains(&file.path)
            && self.documents.active == file.path
        {
            PaneKey::tab(&file.path)
        } else {
            self.open_reading_pane(&file, window, cx);
            PaneKey::reading(&file.path)
        };
        let Some(canvas_pane) = self.documents.canvas_panes.get(&target_key).cloned() else {
            return;
        };
        let node_note = if anchor.excerpt_text().is_some() {
            String::new()
        } else {
            preview
        };
        if let Err(error) = canvas_pane.update(cx, |pane, cx| {
            pane.add_anchor_node(node_note, anchor, None, cx)
        }) {
            self.report(error, cx);
            return;
        }
        let canvas_name = Path::new(&file.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| file.path.clone());
        self.report(crate::i18n::canvas::toast_added_to_canvas(&canvas_name), cx);
    }

    pub(in crate::workspace) fn create_and_insert_pending_canvas(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.documents.pending_canvas_insert.as_ref() else {
            return;
        };
        let raw_name = pending.name_input.read(cx).value().to_string();
        let source_folder = pending.source_folder.clone();
        let Some(project) = self.projects.directory() else {
            return;
        };
        let root = project.root_path();
        let created = match files::create_named_canvas_in(&root, source_folder.as_deref(), &raw_name)
        {
            Ok(file) => file,
            Err(err) => {
                self.report(err.to_string(), cx);
                return;
            }
        };
        self.tree.insert_file(created.clone());
        self.documents.record_local_tree_path(&root.join(&created.path));
        self.mark_graph_dirty(cx);
        self.mark_database_dirty(cx);
        let Some(pending) = self.documents.pending_canvas_insert.take() else {
            return;
        };
        self.insert_anchor_into_canvas(&created.path, pending.preview, pending.anchor, window, cx);
        cx.notify();
    }

    pub(in crate::workspace) fn render_canvas_target_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.documents.canvas_picker_open;
        if self.documents.pending_canvas_insert.is_none() {
            return None;
        }
        if !self.documents.canvas_picker_presence.should_render(open) {
            self.documents.pending_canvas_insert = None;
            return None;
        }
        if cx.reduce_motion() {
            self.documents.canvas_picker_presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.documents.canvas_picker_presence,
            open,
            crate::ui::motion::MODAL,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.documents.pending_canvas_insert = None;
            return None;
        }
        let pending = self.documents.pending_canvas_insert.as_ref()?;
        let palette = crate::theme::palette();
        let source_folder = pending.source_folder.as_deref();

        let mut canvases: Vec<(String, bool, bool)> = self
            .tree
            .files()
            .iter()
            .filter(|f| f.kind == FileKind::Canvas)
            .map(|f| {
                let is_open = self.documents.tabs.contains(&f.path);
                let same_dir = source_folder.is_some_and(|dir| {
                    Path::new(&f.path)
                        .parent()
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .as_deref()
                        == Some(dir)
                });
                (f.path.clone(), is_open, same_dir)
            })
            .collect();
        canvases.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });

        let has_canvases = !canvases.is_empty();
        let list_scroll = window
            .use_keyed_state(("canvas-picker-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let mut inner_list = div()
            .id("canvas-picker-list")
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .max_h(px(220.))
            .overflow_y_scroll()
            .track_scroll(&list_scroll)
            .pr(px(16.));

        for (idx, (path, is_open, _)) in canvases.into_iter().enumerate() {
            let target_path = path.clone();
            inner_list = inner_list.child(
                div()
                    .id(("canvas-picker-item", idx))
                    .px(SPACING.inset)
                    .py(SPACING.stack_tight)
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(palette.hover)))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if let Some(pending) = app.documents.pending_canvas_insert.take() {
                            app.insert_anchor_into_canvas(
                                &target_path,
                                pending.preview,
                                pending.anchor,
                                window,
                                cx,
                            );
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .flex_1()
                            .min_w_0()
                            .child(
                                crate::ui::icon(IconName::LayoutGrid)
                                    .size(px(14.))
                                    .text_color(rgb(palette.accent)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .overflow_hidden()
                                    .text_size(px(13.))
                                    .text_color(rgb(palette.text))
                                    .child(path),
                            ),
                    )
                    .when(is_open, |row| {
                        row.child(
                            div()
                                .px(SPACING.inset_compact)
                                .py(SPACING.inline_tight)
                                .rounded(RADIUS.chip)
                                .bg(rgb(palette.selection))
                                .text_xs()
                                .text_color(rgb(palette.accent))
                                .child(crate::i18n::canvas::PICKER_OPEN_TAB_BADGE.get()),
                        )
                    }),
            );
        }
        let list = div()
            .relative()
            .child(inner_list)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::ui::scrollbar_vertical(&list_scroll)),
            );

        let card = div()
            .id("canvas-target-picker-card")
            .w(px(420.))
            // Dialog radius 20 with 12px padding keeps inner rows at 8 (20 - 12 = 8).
            .p(SPACING.inset)
            .rounded(RADIUS.dialog)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .child(crate::i18n::canvas::PICKER_TITLE.get()),
                    )
                    .child(
                        crate::ui::control_sized("canvas-picker-close", IconName::Close, 24., 13.)
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.documents.canvas_picker_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .when(has_canvases, |card| card.child(list))
            .child(
                div()
                    .when(has_canvases, |row| {
                        row.pt(SPACING.stack)
                            .border_t_1()
                            .border_color(palette.divider())
                    })
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        div().flex_1().min_w_0().child(
                            crate::ui::TextField::new(&pending.name_input)
                                .compact()
                                .text_size(px(13.)),
                        ),
                    )
                    .child(
                        crate::ui::button_primary(
                            "canvas-picker-create",
                            crate::i18n::canvas::PICKER_BTN_CREATE_AND_ADD.get(),
                        )
                        .h(px(28.))
                        .text_size(px(13.))
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.create_and_insert_pending_canvas(window, cx);
                        })),
                    ),
            );

        Some(
            crate::ui::modal_presence_shell("canvas-target-picker-backdrop", card, open, sample)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(open, |shell| {
                    shell.on_click(cx.listener(|app, _, _, cx| {
                        app.documents.canvas_picker_open = false;
                        cx.notify();
                    }))
                })
                .into_any_element(),
        )
    }

    pub(in crate::workspace) fn jump_from_canvas_anchor(
        &mut self,
        canvas_full_path: &Path,
        anchor: Option<&KnowledgeAnchor>,
        fallback_file: Option<&str>,
        fallback_subpath: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(raw_target) = anchor
            .map(KnowledgeAnchor::target_path)
            .or(fallback_file)
            .filter(|p| !p.trim().is_empty())
        else {
            return;
        };

        let workspace_root = self
            .projects
            .directory()
            .map(crate::model::Project::root_path);
        let candidate = {
            let p = Path::new(raw_target);
            if p.is_absolute() {
                p.to_path_buf()
            } else if let Some(root) = &workspace_root {
                let from_root = root.join(raw_target.replace('/', "\\"));
                if from_root.exists() {
                    from_root
                } else {
                    canvas_full_path
                        .parent()
                        .unwrap_or(root)
                        .join(raw_target.replace('/', "\\"))
                }
            } else {
                canvas_full_path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(raw_target.replace('/', "\\"))
            }
        };

        let Ok(resolved) = dunce::canonicalize(&candidate) else {
            self.report(crate::i18n::workspace::err_link_target_not_found(&candidate), cx);
            return;
        };
        let external_fragment = fallback_subpath
            .map(|subpath| subpath.trim_start_matches('#'))
            .filter(|subpath| !subpath.is_empty());
        if resolved.is_dir() {
            self.open_local_externally(&resolved, None, cx);
            return;
        }
        if !resolved.is_file() {
            self.report(crate::i18n::workspace::err_unsupported_open(&resolved), cx);
            return;
        }
        if !files::is_relevant(&resolved) {
            self.open_local_externally(&resolved, external_fragment, cx);
            return;
        }

        let file = if let Some(root) = &workspace_root
            && let Ok(canonical_root) = dunce::canonicalize(root)
            && let Ok(relative) = resolved.strip_prefix(&canonical_root)
        {
            ProjectFile {
                kind: FileKind::for_open_path(&resolved),
                path: relative.to_string_lossy().replace('\\', "/"),
            }
        } else {
            match self.prepare_standalone_file(&resolved) {
                Ok(f) => f,
                Err(error) => {
                    self.report(error, cx);
                    return;
                }
            }
        };

        // Determine target pane key: open in reading pane if settings prefer split pane and supported.
        let use_split = self.settings.internal_link_open_target
            == crate::model::InternalLinkOpenTarget::SplitPane
            && files::is_relevant(Path::new(&file.path));
        let pane_key = if use_split {
            let Some(pane_key) = self.open_reading_pane(&file, window, cx) else {
                return;
            };
            pane_key
        } else {
            if let Err(error) = self.open_file(&file, window, cx) {
                self.report(error, cx);
                return;
            }
            PaneKey::tab(&file.path)
        };

        match anchor {
            Some(KnowledgeAnchor::MarkdownFile { .. }) => {}
            Some(KnowledgeAnchor::MarkdownHeading {
                heading,
                heading_path,
                line_hint,
                ..
            }) => {
                let target_heading = if !heading.trim().is_empty() {
                    Some(heading.as_str())
                } else {
                    heading_path.last().map(String::as_str)
                };
                if let Some(md) = self.documents.markdown_panes.get(&pane_key).cloned() {
                    md.update(cx, |pane, cx| {
                        if let Some(h) = target_heading {
                            pane.navigate_to_anchor(h, window, cx);
                        } else if let Some(line) = line_hint {
                            pane.jump_to_search_hit(Some(*line), None, None, window, cx);
                        }
                    });
                }
            }
            Some(KnowledgeAnchor::MarkdownQuote {
                quote,
                occurrence,
                heading_path,
                line_hint,
                ..
            }) => {
                let fallback_heading = heading_path.last().map(String::as_str);
                if let Some(md) = self.documents.markdown_panes.get(&pane_key).cloned() {
                    let exact = md.update(cx, |pane, cx| {
                        pane.jump_to_canvas_quote(
                            quote,
                            *occurrence,
                            fallback_heading,
                            *line_hint,
                            window,
                            cx,
                        )
                    });
                    if !exact {
                        self.report("原文片段已变更，已定位到所在章节。", cx);
                    }
                }
            }
            Some(KnowledgeAnchor::PdfPage { page, .. })
            | Some(KnowledgeAnchor::PdfAnnotation { page, .. }) => {
                if let Some(pdf) = self.documents.pdf_panes.get(&pane_key).cloned() {
                    pdf.update(cx, |pane, cx| pane.jump_to_page(*page, cx));
                }
            }
            Some(KnowledgeAnchor::KbChunk {
                line_start,
                page,
                heading,
                snippet,
                ..
            }) => {
                if let Some(page) = page
                    && let Some(pdf) = self.documents.pdf_panes.get(&pane_key).cloned()
                {
                    pdf.update(cx, |pane, cx| pane.jump_to_page(*page, cx));
                } else if let Some(md) = self.documents.markdown_panes.get(&pane_key).cloned() {
                    let clean_heading = heading
                        .as_deref()
                        .and_then(|h| h.rsplit(" > ").next())
                        .map(folio_rag::snippet::clean_heading_text);
                    md.update(cx, |pane, cx| {
                        pane.jump_to_search_hit(
                            *line_start,
                            clean_heading.as_deref(),
                            snippet.as_deref(),
                            window,
                            cx,
                        );
                    });
                }
            }
            None => {
                if let Some(sub) = fallback_subpath.map(|s| s.trim_start_matches('#')) {
                    if let Some(page_num) = sub
                        .strip_prefix("page=")
                        .and_then(|n| n.parse::<usize>().ok())
                        && let Some(pdf) = self.documents.pdf_panes.get(&pane_key).cloned()
                    {
                        pdf.update(cx, |pane, cx| pane.jump_to_page(page_num, cx));
                    } else if let Some(md) = self.documents.markdown_panes.get(&pane_key).cloned() {
                        md.update(cx, |pane, cx| pane.navigate_to_anchor(sub, window, cx));
                    }
                }
            }
        }
        self.refresh_active_canvas_backlinks();
        cx.notify();
    }

    pub(in crate::workspace) fn relocate_canvas_links(
        &mut self,
        moves: &[(String, String)],
        is_folder: bool,
        cx: &mut Context<Self>,
    ) {
        if moves.is_empty() {
            return;
        }
        if let Some(db_path) = self.metadata_db_path()
            && let Err(error) = canvas_index::relocate_canvas_paths(&db_path, moves, is_folder)
        {
            self.report(error, cx);
        }
        // One buffer can have two views. Patch its current draft once and let the
        // normal buffer synchronization update the other view.
        let open_canvases: BTreeSet<_> = self.documents.canvas_panes.keys().map(|key| key.path.clone()).collect();
        for path in &open_canvases {
            self.sync_canvas_panes(path, cx);
            let mut changed = None;
            for (key, pane) in &self.documents.canvas_panes {
                if key.path == *path {
                    let next = pane.update(cx, |pane, cx| pane.relocate_paths(moves, is_folder, cx));
                    changed = changed.or(next);
                }
            }
            if let Some(draft) = changed {
                self.edit_canvas_document(path, draft, cx);
            }
        }
        if let Some(project) = self.projects.directory() {
            let root = project.root_path();
            let canvas_files: Vec<String> = self
                .tree
                .files()
                .iter()
                .filter(|f| f.kind == FileKind::Canvas && !open_canvases.contains(&f.path))
                .map(|f| f.path.clone())
                .collect();
            for rel_path in canvas_files {
                if let Ok(disk) = files::read_document(&root, &rel_path)
                    && let Ok(mut doc) = SceneFile::parse(&disk.text)
                {
                    let mut scene = Scene::from_elements(doc.elements);
                    let changed = scene.relocate_paths(moves, is_folder);
                    doc.elements = scene.into_elements();
                    if changed && let Ok(next_text) = doc.to_json_pretty() {
                        match files::save_document(&root, &rel_path, &next_text, &disk.revision) {
                            Ok(Ok(saved)) => {
                                self.sync_canvas_index_from_text(&rel_path, &saved.text, cx)
                            }
                            Ok(Err(_)) => self.report(
                                format!("画布文件已被外部修改，未更新引用：{rel_path}"),
                                cx,
                            ),
                            Err(error) => self.report(error, cx),
                        }
                    }
                }
            }
        }
        self.refresh_active_canvas_backlinks();
        self.push_canvas_backlinks_to_open_panes(cx);
    }

    pub(in crate::workspace) fn open_canvas_note_picker(
        &mut self,
        canvas_path: &str,
        world_pos: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_canvas_note_picker_inner(canvas_path, world_pos, None, window, cx);
    }

    pub(in crate::workspace) fn open_canvas_document_link_picker(
        &mut self,
        canvas_path: &str,
        element_id: folio_canvas::ElementId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_canvas_note_picker_inner(canvas_path, (0.0, 0.0), Some(element_id), window, cx);
    }

    fn open_canvas_note_picker_inner(
        &mut self,
        canvas_path: &str,
        world_pos: (f32, f32),
        attach_to_element: Option<folio_canvas::ElementId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query_input = cx.new(|cx| {
            let st = gpui_kit::component::input::InputState::new(window, cx)
                .placeholder("搜索项目中的 Markdown 或 PDF 笔记…");
            st.focus(window, cx);
            st
        });
        let query_sub = cx.subscribe_in(
            &query_input,
            window,
            |app, _, event: &gpui_kit::component::input::InputEvent, window, cx| {
                if matches!(event, gpui_kit::component::input::InputEvent::Change) {
                    cx.notify();
                } else if matches!(event, gpui_kit::component::input::InputEvent::PressEnter { .. }) {
                    app.insert_first_matching_canvas_note(window, cx);
                }
            },
        );
        if self.documents.pending_canvas_note_pick.is_none() {
            self.documents.canvas_note_picker_presence.snap(false);
        }
        self.documents.pending_canvas_note_pick = Some(super::PendingCanvasNotePick {
            canvas_path: canvas_path.to_owned(),
            world_pos,
            attach_to_element,
            query_input,
            _query_sub: query_sub,
        });
        self.documents.canvas_note_picker_open = true;
        cx.notify();
    }

    fn filtered_canvas_note_candidates(&self, query: &str) -> Vec<(String, FileKind, Option<String>)> {
        let q = query.trim().to_lowercase();
        let mut items: Vec<(String, FileKind, Option<String>)> = self
            .tree
            .files()
            .iter()
            .filter(|f| matches!(f.kind, FileKind::Markdown | FileKind::Pdf))
            .filter_map(|f| {
                let is_card = files::is_card_markdown_path(&f.path);
                let card_preview = is_card
                    .then(|| self.resolve_card_document(&f.path))
                    .flatten()
                    .map(|doc| {
                        let fallback = Path::new(&f.path)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .map(|s| s.strip_suffix(".card").unwrap_or(s))
                            .unwrap_or(&f.path);
                        crate::cards::card_preview_title(&doc.body, fallback)
                    });
                let matches = q.is_empty()
                    || f.path.to_lowercase().contains(&q)
                    || card_preview
                        .as_deref()
                        .is_some_and(|title| title.to_lowercase().contains(&q));
                matches.then(|| (f.path.clone(), f.kind, card_preview))
            })
            .collect();
        items.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        items
    }

    fn insert_picked_note_into_canvas(
        &mut self,
        canvas_path: &str,
        world_pos: (f32, f32),
        attach_to_element: Option<folio_canvas::ElementId>,
        note_path: String,
        kind: FileKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let card_doc = (attach_to_element.is_none() && files::is_card_markdown_path(&note_path))
            .then(|| self.resolve_card_document(&note_path))
            .flatten();
        let anchor = match kind {
            FileKind::Pdf => KnowledgeAnchor::PdfPage {
                path: note_path.clone(),
                page: 1,
                quote: None,
            },
            _ => KnowledgeAnchor::MarkdownFile {
                path: note_path.clone(),
            },
        };
        if let Some(pane) = self.documents.canvas_pane(canvas_path).cloned() {
            pane.update(cx, |pane, cx| {
                if let Some(element_id) = attach_to_element {
                    pane.set_element_link(
                        element_id,
                        Some(folio_canvas::ElementLink::document(anchor)),
                        cx,
                    );
                } else if let Some(card) = card_doc {
                    if let Err(error) = pane.add_card_node(card, world_pos, false, window, cx) {
                        cx.emit(crate::canvas::CanvasEvent::Notice(error));
                    }
                } else {
                    if let Err(error) = pane.add_anchor_node(String::new(), anchor, Some(world_pos), cx) {
                        cx.emit(crate::canvas::CanvasEvent::Notice(error));
                    }
                }
            });
        }
        self.documents.canvas_note_picker_open = false;
        cx.notify();
    }

    fn insert_first_matching_canvas_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.documents.pending_canvas_note_pick.as_ref() else {
            return;
        };
        let query = pending.query_input.read(cx).value().to_string();
        let canvas_path = pending.canvas_path.clone();
        let world_pos = pending.world_pos;
        let attach_to = pending.attach_to_element;
        if let Some((path, kind, _)) = self.filtered_canvas_note_candidates(&query).into_iter().next() {
            self.insert_picked_note_into_canvas(&canvas_path, world_pos, attach_to, path, kind, window, cx);
        }
    }

    pub(in crate::workspace) fn render_canvas_note_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.documents.canvas_note_picker_open;
        if self.documents.pending_canvas_note_pick.is_none() {
            return None;
        }
        if !self.documents.canvas_note_picker_presence.should_render(open) {
            self.documents.pending_canvas_note_pick = None;
            return None;
        }
        if cx.reduce_motion() {
            self.documents.canvas_note_picker_presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.documents.canvas_note_picker_presence,
            open,
            crate::ui::motion::MODAL,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.documents.pending_canvas_note_pick = None;
            return None;
        }
        let pending = self.documents.pending_canvas_note_pick.as_ref()?;
        let query = pending.query_input.read(cx).value().to_string();
        let canvas_path = pending.canvas_path.clone();
        let world_pos = pending.world_pos;
        let attach_to = pending.attach_to_element;
        let query_input = pending.query_input.clone();
        let candidates = self.filtered_canvas_note_candidates(&query);
        let palette = crate::theme::palette();

        let list_scroll = window
            .use_keyed_state(("canvas-note-picker-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();

        let mut inner_list = div()
            .id("canvas-note-picker-list")
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .max_h(px(280.))
            .overflow_y_scroll()
            .track_scroll(&list_scroll)
            .pr(px(14.));

        if candidates.is_empty() {
            inner_list = inner_list.child(
                div()
                    .py(SPACING.inset_surface)
                    .text_center()
                    .text_xs()
                    .text_color(rgb(palette.muted))
                    .child("当前项目中没有匹配的 Markdown 或 PDF 笔记"),
            );
        } else {
            for (idx, (note_path, kind, card_preview)) in candidates.into_iter().enumerate() {
                let target_canvas = canvas_path.clone();
                let picked_path = note_path.clone();
                let is_card = files::is_card_markdown_path(&note_path);
                let icon_name = if is_card {
                    IconName::StickyNote
                } else {
                    IconName::FileText
                };
                let badge = if kind == FileKind::Pdf {
                    "PDF"
                } else if is_card {
                    crate::i18n::cards::CANVAS_PICKER_BADGE.get()
                } else {
                    "MD"
                };
                let display_label = card_preview.unwrap_or(note_path);
                inner_list = inner_list.child(
                    div()
                        .id(("canvas-note-pick-item", idx))
                        .px(SPACING.inset)
                        .py(SPACING.stack_tight)
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(palette.hover)))
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.insert_picked_note_into_canvas(
                                &target_canvas,
                                world_pos,
                                attach_to,
                                picked_path.clone(),
                                kind,
                                window,
                                cx,
                            );
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .flex_1()
                                .min_w_0()
                                .child(
                                    crate::ui::icon(icon_name)
                                        .size(px(13.5))
                                        .text_color(rgb(palette.accent)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(13.))
                                        .text_color(rgb(palette.text))
                                        .child(display_label),
                                ),
                        )
                        .child(
                            div()
                                .px(SPACING.inset_compact)
                                .py(px(1.))
                                .rounded(RADIUS.chip)
                                .bg(rgb(palette.selection))
                                .text_xs()
                                .text_color(rgb(palette.accent))
                                .child(badge),
                        ),
                );
            }
        }

        let create_card_canvas = canvas_path.clone();
        let create_card_btn = attach_to.is_none().then(|| {
            div()
                .id("canvas-note-picker-create-card")
                .mt(SPACING.inline_tight)
                .px(SPACING.inset)
                .py(SPACING.stack_tight)
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .cursor_pointer()
                .text_color(rgb(palette.accent))
                .hover(|s| s.bg(rgb(palette.hover)))
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.documents.canvas_note_picker_open = false;
                    app.create_and_insert_card_in_canvas(
                        &create_card_canvas,
                        world_pos,
                        window,
                        cx,
                    );
                }))
                .child(crate::ui::icon(IconName::Plus).size(px(13.5)))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(crate::i18n::canvas::PICKER_NEW_CARD.get()),
                )
        });

        let card = div()
            .id("canvas-note-picker-card")
            .w(px(440.))
            .p(SPACING.inset)
            .rounded(RADIUS.dialog)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text))
                            .child(if attach_to.is_some() {
                                "选择要挂载的项目文档"
                            } else {
                                "引用笔记到画布"
                            }),
                    )
                    .child(
                        crate::ui::control_sized("canvas-note-picker-close", IconName::Close, 24., 13.)
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.documents.canvas_note_picker_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                crate::ui::TextField::new(&query_input)
                    .compact()
                    .text_size(px(13.)),
            )
            .child(
                div()
                    .relative()
                    .child(inner_list)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical(&list_scroll)),
                    ),
            )
            .when_some(create_card_btn, |el, btn| {
                el.child(div().border_t_1().border_color(palette.divider()).child(btn))
            });

        Some(
            crate::ui::modal_presence_shell("canvas-note-picker-backdrop", card, open, sample)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(open, |shell| {
                    shell.on_click(cx.listener(|app, _, _, cx| {
                        app.documents.canvas_note_picker_open = false;
                        cx.notify();
                    }))
                })
                .into_any_element(),
        )
    }
}
