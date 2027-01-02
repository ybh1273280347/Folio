//! Document pane mounting, event subscriptions, standalone prep, drag-drop opening, and teardown.

use super::*;

pub(in crate::workspace) struct QuestionPopover {
    pub(in crate::workspace) question: crate::ai::Question,
    pub(in crate::workspace) anchor: Point<Pixels>,
    pub(in crate::workspace) editing: bool,
}

impl Workspace {
    pub(in crate::workspace) fn prune_stale_editing_question(&mut self, cx: &mut Context<Self>) {
        let Some(popover) = &self.question else {
            return;
        };
        if !popover.editing {
            return;
        }
        let still_exists = self
            .ai
            .read(cx)
            .questions(cx)
            .is_some_and(|items| items.iter().any(|q| q.id == popover.question.id));
        if !still_exists {
            self.question = None;
            cx.notify();
        }
    }

    pub(super) fn active_questions(&self, cx: &App) -> Rc<Vec<crate::ai::Question>> {
        let mut questions = self.ai.read(cx).questions(cx).unwrap_or_default();
        if let Some(popover) = &self.question && !popover.editing {
            Rc::make_mut(&mut questions).push(popover.question.clone());
        }
        questions
    }

    fn has_any_source_questions(&self, cx: &App) -> bool {
        self.active_questions(cx)
            .iter()
            .any(|q| matches!(q.source, crate::ai::QuestionSource::Source { .. }))
    }

    fn sync_editor_question_highlights(
        path: &Path,
        text: &str,
        collection: &RangeDecorationCollection,
        questions: &[crate::ai::Question],
        cx: &mut App,
    ) {
        let color = crate::ai::question_highlight_color();
        let decorations = questions
            .iter()
            .filter_map(|q| {
                let crate::ai::QuestionSource::Source {
                    path: q_path,
                    occurrence,
                    ..
                } = &q.source
                else {
                    return None;
                };
                if q_path != path {
                    return None;
                }
                let range = crate::ai::find_source_question_range(text, &q.text, *occurrence)?;
                Some(
                    RangeDecoration::new(range)
                        .with_style(RangeDecorationStyle::Fill)
                        .with_color(color),
                )
            })
            .collect();
        collection.set(decorations, cx);
    }

    pub(in crate::workspace) fn sync_questions(&self, cx: &mut Context<Self>) {
        let questions = self.active_questions(cx);
        for pane in self.documents.markdown_panes.values() {
            pane.update(cx, |pane, cx| pane.set_questions(questions.clone(), cx));
        }
        for pane in self.documents.pdf_panes.values() {
            pane.update(cx, |pane, cx| pane.set_questions(questions.clone(), cx));
        }
        for (key, doc) in &self.documents.open {
            Self::sync_editor_question_highlights(
                &doc.path,
                doc.buffer.text(),
                &doc.question_highlight,
                &questions,
                cx,
            );
            if let Some((_, subs)) = self.documents.reading_editors.get(key) {
                Self::sync_editor_question_highlights(
                    &doc.path,
                    doc.buffer.text(),
                    &subs.question_highlight,
                    &questions,
                    cx,
                );
            }
        }
    }

    pub(super) fn ask_question(
        &mut self,
        question: crate::ai::Question,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editing = self
            .ai
            .read(cx)
            .questions(cx)
            .is_some_and(|items| items.iter().any(|q| q.id == question.id));
        self.question_input.update(cx, |input, cx| {
            input.set_value(question.annotation.clone(), window, cx);
            input.focus(window, cx);
        });
        self.question = Some(QuestionPopover {
            question,
            anchor,
            editing,
        });
        self.sync_questions(cx);
        cx.notify();
    }

    pub(in crate::workspace) fn confirm_question(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let annotation = self.question_input.read(cx).value().trim().to_owned();
        if self.question.as_ref().is_some_and(|p| p.editing) && annotation.is_empty() {
            return;
        }
        let Some(mut popover) = self.question.take() else {
            return;
        };
        popover.question.annotation = annotation;
        self.sync_questions(cx);
        if !popover.editing {
            self.open_right_panel(crate::workspace::RightPanelView::Ai, window, cx);
        }
        self.ai.update(cx, |pane, cx| {
            pane.attach_question(popover.question, window, cx)
        });
        self.focus_active_or_workspace(window, cx);
        cx.notify();
    }

    pub(in crate::workspace) fn cancel_question(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.question.take().is_some() {
            self.sync_questions(cx);
            self.focus_active_or_workspace(window, cx);
            cx.notify();
        }
    }

    pub(in crate::workspace) fn remove_editing_question(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(popover) = self.question.take() else {
            return;
        };
        self.ai
            .update(cx, |pane, cx| pane.remove_question(&popover.question.id, cx));
        self.sync_questions(cx);
        self.focus_active_or_workspace(window, cx);
        cx.notify();
    }

    pub(super) fn html_root_dir(&self, full: &Path) -> PathBuf {
        self.projects.directory()
            .map(Project::root_path)
            .unwrap_or_else(|| {
                full.parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."))
            })
    }

    pub(super) fn add_html_pane(
        &mut self,
        key: PaneKey,
        file_path: PathBuf,
        root_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_reading = key.role == PaneRole::Reading;
        let pane = cx.new(|cx| HtmlPane::new(file_path, root_dir, is_reading, cx));
        let close_key = key.path.clone();
        cx.subscribe_in(
            &pane,
            window,
            move |app, pane, event: &HtmlPaneEvent, window, cx| match event {
                HtmlPaneEvent::Close => {
                    if app.documents.html_panes.get(&PaneKey::reading(&close_key)) == Some(pane) {
                        app.close_reading_pane(&close_key, window, cx);
                    } else {
                        app.close_tab(&close_key, window, cx);
                    }
                }
                HtmlPaneEvent::OpenExternal(url) => {
                    cx.open_url(url);
                }
            },
        )
        .detach();
        self.documents.html_panes.insert(key, pane);
    }

    pub(super) fn release_html_pane(&mut self, key: &PaneKey, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.documents.html_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(in crate::workspace) fn release_all_html_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (_, pane) in std::mem::take(&mut self.documents.html_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(super) fn add_drawio_pane(
        &mut self,
        key: PaneKey,
        file_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_reading = key.role == PaneRole::Reading;
        let pane = cx.new(|cx| DrawioPane::new(file_path, is_reading, cx));
        let close_key = key.path.clone();
        cx.subscribe_in(
            &pane,
            window,
            move |app, pane, event: &DrawioPaneEvent, window, cx| match event {
                DrawioPaneEvent::Close => {
                    if app.documents.drawio_panes.get(&PaneKey::reading(&close_key)) == Some(pane) {
                        app.close_reading_pane(&close_key, window, cx);
                    } else {
                        app.close_tab(&close_key, window, cx);
                    }
                }
                DrawioPaneEvent::OpenExternal(url) => cx.open_url(url),
                DrawioPaneEvent::Notice(message) => app.report(message.clone(), cx),
                DrawioPaneEvent::Error(message) => app.report(message.clone(), cx),
                DrawioPaneEvent::ToolResult { request_id, result } => {
                    app.drawio_tool_result(request_id, result.clone(), cx)
                }
            },
        )
        .detach();
        self.documents.drawio_panes.insert(key, pane);
    }

    pub(super) fn release_drawio_pane(&mut self, key: &PaneKey, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.documents.drawio_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(in crate::workspace) fn release_all_drawio_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (_, pane) in std::mem::take(&mut self.documents.drawio_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(super) fn release_pdf_pane(&mut self, key: &PaneKey, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.documents.pdf_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(in crate::workspace) fn release_all_pdf_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (_, pane) in std::mem::take(&mut self.documents.pdf_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
    }

    pub(in crate::workspace) fn new_pdf_pane(
        &self,
        path: PathBuf,
        default_two_page: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<PdfPane> {
        let pane = cx.new(|cx| PdfPane::new(path, self.math.clone(), default_two_page, window, cx));
        if let Some(questions) = self.ai.read(cx).questions(cx) {
            pane.update(cx, |pane, cx| pane.set_questions(questions, cx));
        }
        cx.subscribe_in(&pane, window, |app, pane, event: &PdfPaneEvent, window, cx| match event {
            PdfPaneEvent::AskAi(question, anchor) => {
                app.ask_question(question.clone(), *anchor, window, cx);
            }
            PdfPaneEvent::SendToCanvas {
                path,
                annotation_id,
                page_1based,
                quote,
                rects,
            } => {
                app.send_pdf_annotation_to_canvas(
                    path,
                    *annotation_id,
                    *page_1based,
                    quote.clone(),
                    rects,
                    window,
                    cx,
                );
            }
            PdfPaneEvent::OpenCanvasBacklink(link) => {
                app.open_canvas_backlink(link, window, cx);
            }
            PdfPaneEvent::MarksSaved { path, items } => {
                app.sync_document_annotations(path, items, cx);
                app.schedule_rag_sync();
            }
            PdfPaneEvent::EditModeChanged => cx.notify(),
            PdfPaneEvent::TextSaved(path) => {
                app.documents.record_local_write(path);
                for other in app.documents.pdf_panes.values() {
                    if other != pane && other.read(cx).path() == path {
                        other.update(cx, |pane, cx| pane.reload_from_disk(cx));
                    }
                }
                app.mark_database_dirty(cx);
                app.schedule_rag_sync();
            }
            PdfPaneEvent::SaveFailed(error) => app.report(error, cx),
            PdfPaneEvent::DoubleClicked { page, x_pt, y_pt } => {
                app.synctex_inverse(&pane, *page, *x_pt, *y_pt, window, cx);
            }
        })
        .detach();
        pane
    }

    pub(in crate::workspace) fn document_path(&self, key: &str) -> PathBuf {
        self.projects.directory()
            .map(|project| project.root_path().join(key))
            .unwrap_or_else(|| PathBuf::from(key))
    }

    pub(super) fn ask_ai_from_source_editor(
        &mut self,
        editor: &Entity<EditorState>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (text, range, anchor) = {
            let ed = editor.read(cx);
            let range = ed.selected_range();
            let anchor = ed
                .range_to_bounds(&(range.start..range.start))
                .or_else(|| ed.range_to_bounds(&(range.end..range.end)))
                .map(|b| b.origin)
                .unwrap_or_else(|| window.mouse_position());
            (ed.value().to_string(), range, anchor)
        };
        let Some(question) = crate::ai::source_question_from_selection(&text, range.clone(), path)
        else {
            return false;
        };
        editor.update(cx, |ed, cx| {
            let end = ed.text().offset_to_position(range.end);
            ed.set_cursor_position(end, window, cx);
        });
        self.ask_question(question, anchor, window, cx);
        true
    }

    pub(in crate::workspace) fn ask_ai_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (path, role) = self.documents.focused_reading_document()
            .map(|path| (path.to_owned(), PaneRole::Reading))
            .unwrap_or_else(|| (self.documents.active.clone(), PaneRole::Tab));
        if path.is_empty() {
            return;
        }
        let full = self.document_path(&path);
        if let Some(md_pane) = self.documents.markdown_panes.get(&PaneKey::new(&path, role)).cloned() {
            if md_pane.update(cx, |pane, cx| pane.ask_ai_question_from_selection(window, cx)) {
                return;
            }
        } else {
            let editor = match role {
                PaneRole::Tab => self.documents.open.get(&path).map(|document| document.editor.clone()),
                PaneRole::Reading => self.documents.reading_editors.get(&path).map(|(editor, _)| editor.clone()),
            };
            if let Some(editor) = editor
                && self.ask_ai_from_source_editor(&editor, full.clone(), window, cx)
            {
                return;
            }
        }
        let source = full
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| crate::i18n::workspace::SOURCE_LABEL.get().to_owned());
        self.open_ai_with_selection(source, Some(full), String::new(), window, cx);
    }

    pub(super) fn release_document_pane(&mut self, key: &PaneKey, window: &mut Window, cx: &mut Context<Self>) {
        self.release_pdf_pane(key, window, cx);
        self.release_html_pane(key, window, cx);
        self.release_drawio_pane(key, window, cx);
        if let Some(pane) = self.documents.image_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
        if let Some(pane) = self.documents.markdown_panes.remove(key) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
        self.documents.canvas_panes.remove(key);
        if let Some(pane) = self.documents.base_panes.remove(key) {
            self.database.detach_fullscreen_if(&pane, cx);
        }
        if key.role == PaneRole::Reading {
            self.documents.reading_editors.remove(&key.path);
        }
        if let Some(bar) = self.documents.code_find_bars.remove(key) {
            bar.update(cx, |bar, cx| bar.dismiss_silently(cx));
        }
    }

    /// The file tree calls this only after moving the file to trash succeeds.
    pub(in crate::workspace) fn detach_removed_document(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.loose_files.contains(path) {
            match storage::update_loose_files(|paths| { paths.remove(path); }) {
                Ok(paths) => self.projects.loose_files = paths,
                Err(error) => self.report(error, cx),
            }
        }
        self.documents.open.remove(path);
        for role in [PaneRole::Tab, PaneRole::Reading] {
            self.release_document_pane(&PaneKey::new(path, role), window, cx);
        }
        self.documents.reading_panes.retain(|pane| pane != path);
        self.documents.reading_pane_initial_widths.remove(path);
        self.documents.tabs.retain(|tab| tab != path);
        self.documents.recent_tabs.retain(|tab| tab != path);
        self.documents.tab_reorder.clear_for_path(path);
        self.documents.canvas_changed.remove(path);
        self.documents.base_changed.remove(path);
        self.documents.clear_reading_focus_for(path);
        if files::is_canvas(path) {
            self.refresh_active_canvas_backlinks();
            self.push_canvas_backlinks_to_open_panes(cx);
        }
        self.mark_database_dirty(cx);
    }

    pub(in crate::workspace) fn refresh_all_files(&mut self, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        // Manual refresh reconciles all drafts, regardless of watcher event filtering.
        self.documents.document_watch.invalidate_tree();
        self.documents.document_watch.changed_at = None;
        self.refresh_files(window, cx)
    }

    pub(in crate::workspace) fn clear_open_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_more_open = false;
        self.tab_selection.reset();
        self.documents.tab_reorder.reset();
        self.documents.tab_reorder.anchors.borrow_mut().clear();
        self.release_all_pdf_panes(window, cx);
        self.release_all_html_panes(window, cx);
        self.release_all_drawio_panes(window, cx);
        for (_, pane) in std::mem::take(&mut self.documents.image_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
        self.documents.open.clear();
        self.documents.reading_editors.clear();
        self.documents.code_find_bars.clear();
        self.documents.tabs.clear();
        self.documents.recent_tabs.clear();
        self.documents.active.clear();
        self.documents.reading_panes.clear();
        self.documents.reading_pane_initial_widths.clear();
        for (_, pane) in std::mem::take(&mut self.documents.markdown_panes) {
            pane.update(cx, |pane, cx| pane.release(window, cx));
        }
        self.documents.canvas_panes.clear();
        self.documents.canvas_index = Default::default();
        self.database.close_fullscreen(cx);
        self.documents.base_panes.clear();
        self.documents.clear_reading_focus();
        self.documents.canvas_changed.clear();
        self.documents.base_changed.clear();
    }

    pub(in crate::workspace) fn prepare_standalone_file(&mut self, path: &Path) -> io::Result<ProjectFile> {
        let full = dunce::canonicalize(path)?;
        if !full.is_file() || !files::is_relevant(&full) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::workspace::ERR_SELECT_SUPPORTED_LOCAL_FILE.get(),
            ));
        }
        self.watch_standalone_parent(full.parent().expect("canonical file has a parent"))?;
        let key = full.to_string_lossy().into_owned();
        Ok(ProjectFile {
            kind: FileKind::for_open_path(&full),
            path: key,
        })
    }

    pub(in crate::workspace) fn watch_standalone_parent(&mut self, parent: &Path) -> io::Result<()> {
        if self.documents.document_watch.transport.is_none() {
            self.documents.document_watch = DocumentWatch::new(None)?;
        }
        if !self.documents.document_watch.parents.contains(parent) {
            self.documents.document_watch.transport
                .as_mut()
                .expect("independent files have a watcher")
                .0
                .watch(parent, RecursiveMode::NonRecursive)
                .map_err(io::Error::other)?;
            self.documents.document_watch.parents.insert(parent.to_owned());
        }
        Ok(())
    }

    pub(in crate::workspace) fn open_standalone_file(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let file = self.prepare_standalone_file(path)?;
        self.open_file(&file, window, cx)
    }

    pub(super) fn resolve_dropped_files(
        &mut self,
        dragged: &crate::terminal::DraggedPaths,
        split_only: bool,
        cx: &mut Context<Self>,
    ) -> Vec<ProjectFile> {
        // A mixed selection contributes only supported files to the reading panes.
        let paths = dragged.0.iter().filter(|path| {
            !split_only || files::is_relevant(path)
        });
        if let Some(source_project) = dragged.1.as_deref() {
            let Some(project) = self.projects.directory() else {
                self.report(crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(), cx);
                return Vec::new();
            };
            if project.id != source_project {
                self.report(crate::i18n::workspace::ERR_SOURCE_PROJECT_CHANGED.get(), cx);
                return Vec::new();
            }
            let root = project.root_path();
            let mut resolved = Vec::new();
            for path in paths {
                // Tree drags construct paths by joining the same project root to the file key.
                let Ok(relative) = path.strip_prefix(&root) else {
                    self.report(crate::i18n::workspace::ERR_SOURCE_NOT_IN_PROJECT.get(), cx);
                    continue;
                };
                if !path.is_file() {
                    self.report(crate::i18n::workspace::err_file_not_found(path), cx);
                    continue;
                }
                resolved.push(ProjectFile {
                    kind: FileKind::for_open_path(path),
                    path: relative.to_string_lossy().replace('\\', "/"),
                });
            }
            return resolved;
        }
        let mut resolved = Vec::new();
        for path in paths {
            match self.prepare_standalone_file(path) {
                Ok(file) => resolved.push(file),
                Err(error) => self.report(error, cx),
            }
        }
        resolved
    }

    pub(in crate::workspace) fn drop_files_to_main_tab(
        &mut self,
        dragged: &crate::terminal::DraggedPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = self.resolve_dropped_files(dragged, false, cx);
        for file in &files {
            if let Err(error) = self.open_file(file, window, cx) {
                self.report(error, cx);
            }
        }
    }

    pub(in crate::workspace) fn drop_files_to_split_pane(
        &mut self,
        dragged: &crate::terminal::DraggedPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.zen_mode {
            self.drop_files_to_main_tab(dragged, window, cx);
            return;
        }
        let files = self.resolve_dropped_files(dragged, true, cx);
        for file in &files {
            self.open_reading_pane(file, window, cx);
        }
    }

    pub(super) fn subscribe_editor(
        &mut self,
        path: String,
        role: PaneRole,
        editor: &Entity<EditorState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(editor, window, move |app, state, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Focus => {
                    app.documents.focused_markdown = None;
                    app.documents.focused_reading_editor = (role == PaneRole::Reading).then(|| path.clone());
                }
                InputEvent::PressEnter { shift: false, secondary: false } => {
                    if app.latex_try_smart_enter(&path, &state, window, cx) {
                        cx.notify();
                    }
                }
                InputEvent::Change => {
                    let text = state.read(cx).text();
                    if text == app.documents.open[&path].buffer.text() {
                        return;
                    }
                    app.latex.dismiss_hover_preview();
                    app.edit_document(&path, text.to_string(), cx);
                    if files::is_tex(Path::new(&path)) {
                        app.schedule_latex_fold_sync(state.clone(), cx);
                    }
                    let document = &app.documents.open[&path];
                    let peer = match role {
                        PaneRole::Tab => app.documents.reading_editors.get(&path).map(|(editor, _)| editor),
                        PaneRole::Reading => Some(&document.editor),
                    };
                    // Publish to the peer before the next input event. set_value is silent.
                    if let Some(peer) = peer {
                        peer.update(cx, |editor, cx| editor.set_value(document.buffer.text(), window, cx));
                    }
                    if app.has_any_source_questions(cx) {
                        app.sync_questions(cx);
                    }
                    cx.notify();
                }
                _ => {}
            }
        })
    }
    pub(in crate::workspace) fn open_file(
        &mut self,
        file: &ProjectFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        self.open_file_with_focus(file, true, window, cx)
    }

    pub(in crate::workspace) fn open_file_with_focus(
        &mut self,
        file: &ProjectFile,
        focus_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        self.tree.cancel_pending_selection(cx);
        self.trash.dismiss();
        self.cards.dismiss();
        self.graph.dismiss();
        self.database.dismiss();
        self.scholar.dismiss();
        self.documents.clear_reading_focus();
        let tab = PaneKey::tab(&file.path);
        self.mount_document_pane(&tab, window, cx)?;
        if let Err(error) = self.projects.record_loose_file(&file.path) {
            self.report(error, cx);
        }
        if !self.documents.tabs.contains(&file.path) {
            self.documents.tabs.push(file.path.clone());
        }
        self.documents.active = file.path.clone();
        self.documents.touch_recent_tab(&file.path);
        self.sync_graph_active_document(&file.path, cx);
        if self.projects.directory().is_none() {
            self.mark_graph_dirty(cx);
            self.mark_database_dirty(cx);
        }
        self.refresh_active_backlinks(cx);
        if focus_editor {
            if let Some(pane) = self.documents.markdown_panes.get(&tab) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(pane) = self.documents.canvas_panes.get(&tab) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(pane) = self.documents.base_panes.get(&tab) {
                pane.update(cx, |pane, cx| pane.focus(window, cx));
            } else if let Some(document) = self.documents.open.get(&file.path) {
                document.editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
        }
        if let Err(error) = self.remember_session() {
            self.report(error, cx);
        }
        cx.notify();
        Ok(())
    }

    pub(in crate::workspace) fn open_kb_location(
        &mut self,
        rel_path: &str,
        page_1based: Option<usize>,
        hit: Option<&SearchHit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(canonical_root) = self.canonical_project_root() else {
            return;
        };
        let clean = rel_path.strip_suffix("#annotations").unwrap_or(rel_path);
        let abs = canonical_root.join(clean.replace('/', "\\"));
        let Ok(resolved) = dunce::canonicalize(&abs) else {
            self.report(crate::i18n::workspace::err_file_not_found(&abs), cx);
            return;
        };
        if !resolved.is_file() || !files::is_relevant(&resolved) {
            self.report(crate::i18n::workspace::err_unsupported_open(&resolved), cx);
            return;
        }
        let Ok(relative) = resolved.strip_prefix(&canonical_root) else {
            return;
        };
        if self.right_panel.is_maximized() {
            self.right_panel.restore_size();
        }
        let key_path = relative.to_string_lossy().replace('\\', "/");
        let file = ProjectFile {
            kind: FileKind::for_open_path(&resolved),
            path: key_path.clone(),
        };
        if let Err(error) = self.open_file(&file, window, cx) {
            self.report(error, cx);
            return;
        }
        let pane_key = PaneKey::tab(&key_path);
        if let Some(page) = page_1based
            && let Some(pdf) = self.documents.pdf_panes.get(&pane_key).cloned()
        {
            pdf.update(cx, |pane, cx| pane.jump_to_page(page, cx));
        } else if let Some(hit) = hit {
            if let Some(md) = self.documents.markdown_panes.get(&pane_key) {
                md.update(cx, |pane, cx| pane.jump_to_kb_hit(hit, window, cx));
            } else if let Some(line) = hit.line_start {
                self.jump_to_document_hit(&key_path, line, hit, window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn jump_to_document_line(
        &mut self,
        path: &str,
        line_1based: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.documents.open.get_mut(path) else {
            return;
        };
        let line0 = line_1based.saturating_sub(1);
        let mut highlight_range = None;
        document.editor.update(cx, |editor, cx| {
            let text = editor.value().to_string();
            highlight_range = files::line_byte_range(&text, line0);
            let Some(range) = &highlight_range else {
                return;
            };
            let point = editor.text().offset_to_point(range.start);
            editor.set_cursor_position(editor.text().offset_to_position(range.start), window, cx);
            if let Some(line_height) = editor.line_height() {
                let row = editor
                    .display_map()
                    .buffer_pos_to_display_pos(BufferPoint::new(point.row, point.column))
                    .row;
                let mut offset = editor.scroll_offset();
                offset.y = editor.input_bounds().size.height * 0.25 - line_height * row;
                editor.set_scroll_offset(offset, cx);
            }
            editor.focus(window, cx);
        });
        if let Some(range) = highlight_range {
            document.line_highlight.set(
                vec![RangeDecoration::new(range)
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(gpui_kit::base::Theme::global(cx).tokens.colors.selection)],
                cx,
            );
            let key = path.to_owned();
            document.line_highlight_timer = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1400))
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if let Some(doc) = app.documents.open.get(&key) {
                        doc.line_highlight.clear(cx);
                    }
                });
            });
        }
    }

    pub(in crate::workspace) fn locate_source_question(
        &mut self,
        path: &Path,
        text: &str,
        occurrence: usize,
        start_line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(resolved) = dunce::canonicalize(path) else {
            self.report(crate::i18n::workspace::err_file_not_found(path), cx);
            return;
        };
        let key_path = if let Some(canonical_root) = self.canonical_project_root()
            && let Ok(relative) = resolved.strip_prefix(&canonical_root)
        {
            relative.to_string_lossy().replace('\\', "/")
        } else {
            resolved.to_string_lossy().into_owned()
        };
        let file = ProjectFile {
            kind: FileKind::for_open_path(&resolved),
            path: key_path.clone(),
        };
        if let Err(error) = self.open_file(&file, window, cx) {
            self.report(error, cx);
            return;
        }
        if let Some(md) = self.documents.markdown_panes.get(&PaneKey::tab(&key_path)).cloned() {
            md.update(cx, |pane, cx| {
                pane.locate_source_question(text, occurrence, start_line, window, cx);
            });
            cx.notify();
            return;
        }
        let matched = self
            .documents
            .open
            .get(&key_path)
            .and_then(|doc| crate::ai::find_source_question_range(doc.buffer.text(), text, occurrence));
        if let Some(range) = matched {
            if let Some(document) = self.documents.open.get_mut(&key_path) {
                document.editor.update(cx, |editor, cx| {
                    let point = editor.text().offset_to_point(range.start);
                    editor.set_cursor_position(editor.text().offset_to_position(range.start), window, cx);
                    if let Some(line_height) = editor.line_height() {
                        let row = editor
                            .display_map()
                            .buffer_pos_to_display_pos(BufferPoint::new(point.row, point.column))
                            .row;
                        let mut offset = editor.scroll_offset();
                        offset.y = editor.input_bounds().size.height * 0.25 - line_height * row;
                        editor.set_scroll_offset(offset, cx);
                    }
                    editor.focus(window, cx);
                });
                document.line_highlight.set(
                    vec![RangeDecoration::new(range)
                        .with_style(RangeDecorationStyle::Fill)
                        .with_color(gpui_kit::base::Theme::global(cx).tokens.colors.selection)],
                    cx,
                );
                let key = key_path.clone();
                document.line_highlight_timer = cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1400))
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if let Some(doc) = app.documents.open.get(&key) {
                            doc.line_highlight.clear(cx);
                        }
                    });
                });
            }
        } else {
            self.jump_to_document_line(&key_path, start_line.unwrap_or(1), window, cx);
        }
        cx.notify();
    }

    /// Open a project-relative (or standalone) source file and jump to `line_1based` with flash highlight.
    pub(in crate::workspace) fn open_source_at_line(
        &mut self,
        rel_or_abs_path: &str,
        line_1based: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key_path = if let Some(canonical_root) = self.canonical_project_root() {
            let candidate = canonical_root.join(rel_or_abs_path.replace('/', "\\"));
            let Ok(resolved) = dunce::canonicalize(&candidate) else {
                self.report(crate::i18n::workspace::err_file_not_found(&candidate), cx);
                return;
            };
            if !resolved.is_file() || !files::is_relevant(&resolved) {
                self.report(crate::i18n::workspace::err_unsupported_open(&resolved), cx);
                return;
            }
            let Ok(relative) = resolved.strip_prefix(&canonical_root) else {
                return;
            };
            relative.to_string_lossy().replace('\\', "/")
        } else {
            // Loose standalone file mode.
            let active = self.documents.active();
            let base = Path::new(active)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            let candidate = if Path::new(rel_or_abs_path).is_absolute() {
                PathBuf::from(rel_or_abs_path)
            } else {
                base.join(rel_or_abs_path.replace('/', "\\"))
            };
            let Ok(resolved) = dunce::canonicalize(&candidate) else {
                self.report(crate::i18n::workspace::err_file_not_found(&candidate), cx);
                return;
            };
            resolved.to_string_lossy().into_owned()
        };

        let resolved_abs = self.document_path(&key_path);
        let file = ProjectFile {
            kind: FileKind::for_open_path(&resolved_abs),
            path: key_path.clone(),
        };
        if let Err(error) = self.open_file(&file, window, cx) {
            self.report(error, cx);
            return;
        }
        self.jump_to_document_line(&key_path, line_1based.max(1) as usize, window, cx);
        cx.notify();
    }

    /// Return `(active_tab_path, 1-based line, 1-based column)` for the active text editor, if any.
    pub(in crate::workspace) fn active_text_cursor(&self, cx: &App) -> Option<(String, u32, u32)> {
        let active = self.documents.active();
        if active.is_empty() {
            return None;
        }
        let doc = self.documents.open.get(active)?;
        let ed = doc.editor.read(cx);
        let offset = ed.selected_range().start;
        let pt = ed.text().offset_to_point(offset);
        Some((active.to_owned(), pt.row as u32 + 1, pt.column as u32 + 1))
    }

    /// Return `(active_tab_path, start_line, end_line, start_col)` (all 1-based inclusive)
    /// for the active text editor selection, enabling multi-line SyncTeX forward highlight.
    pub(in crate::workspace) fn active_text_line_range(
        &self,
        cx: &App,
    ) -> Option<(String, u32, u32, u32)> {
        let active = self.documents.active();
        if active.is_empty() {
            return None;
        }
        let doc = self.documents.open.get(active)?;
        let ed = doc.editor.read(cx);
        let range = ed.selected_range();
        let start_pt = ed.text().offset_to_point(range.start);
        let end_offset = if range.end > range.start {
            range.end.saturating_sub(1)
        } else {
            range.end
        };
        let end_pt = ed.text().offset_to_point(end_offset);
        Some((
            active.to_owned(),
            start_pt.row as u32 + 1,
            end_pt.row as u32 + 1,
            start_pt.column as u32 + 1,
        ))
    }

    pub(super) fn jump_to_document_hit(
        &mut self,
        path: &str,
        line_1based: usize,
        hit: &SearchHit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.documents.open.get_mut(path) else {
            return;
        };
        let line0 = line_1based.saturating_sub(1);
        let mut highlight_range = None;
        document.editor.update(cx, |editor, cx| {
            let text = editor.value().to_string();
            highlight_range = hit.source_keyword(&text)
                .or_else(|| files::line_byte_range(&text, line0));
            let Some(range) = &highlight_range else {
                return;
            };
            let point = editor.text().offset_to_point(range.start);
            editor.set_cursor_position(editor.text().offset_to_position(range.start), window, cx);
            if let Some(line_height) = editor.line_height() {
                let row = editor
                    .display_map()
                    .buffer_pos_to_display_pos(BufferPoint::new(point.row, point.column))
                    .row;
                let mut offset = editor.scroll_offset();
                offset.y = editor.input_bounds().size.height * 0.25 - line_height * row;
                editor.set_scroll_offset(offset, cx);
            }
        });
        if let Some(range) = highlight_range {
            document.line_highlight.set(
                vec![RangeDecoration::new(range)
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(gpui_kit::base::Theme::global(cx).tokens.colors.selection)],
                cx,
            );
            let key = path.to_owned();
            document.line_highlight_timer = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1400))
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if let Some(doc) = app.documents.open.get(&key) {
                        doc.line_highlight.clear(cx);
                    }
                });
            });
        }
    }

    pub(super) fn mount_viewer_pane(
        &mut self,
        key: &PaneKey,
        kind: FileKind,
        full: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            FileKind::Pdf if !self.documents.pdf_panes.contains_key(key) => {
                let pane = self.new_pdf_pane(full, self.settings.pdf_default_two_page, window, cx);
                let links = self.canvas_backlinks_for_source(&key.path, cx);
                pane.update(cx, |pane, cx| pane.set_canvas_backlinks(links, cx));
                self.documents.pdf_panes.insert(key.clone(), pane);
            }
            FileKind::Html if !self.documents.html_panes.contains_key(key) => {
                let root = self.html_root_dir(&full);
                self.add_html_pane(key.clone(), full, root, window, cx);
            }
            FileKind::Drawio if !self.documents.drawio_panes.contains_key(key) => {
                self.add_drawio_pane(key.clone(), full, window, cx);
            }
            FileKind::Image if !self.documents.image_panes.contains_key(key) => {
                self.documents.image_panes.insert(
                    key.clone(), cx.new(|cx| crate::image::ImagePane::new(full, cx)),
                );
            }
            _ => {}
        }
    }

    pub(super) fn mount_document_pane(
        &mut self,
        key: &PaneKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let path = &key.path;
        let full = self.document_path(path);
        let kind = FileKind::for_open_path(Path::new(path));
        if !kind.is_text() {
            self.mount_viewer_pane(key, kind, full, window, cx);
            return Ok(());
        }
        let language = files::editor_language(Path::new(path), kind);
        let show_lines = self.settings.show_line_numbers;
        let new_editor = |window: &mut Window, cx: &mut Context<EditorState>| {
            let editor = EditorState::new(window, cx)
                .language(language)
                .searchable(false)
                .line_number(show_lines)
                .folding(language == "latex")
                .context_menu(false);
            if language == "plaintext" {
                editor.tab_size(gpui_kit::component::input::TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
            } else {
                editor
            }
        };
        if !self.documents.open.contains_key(path) {
            let disk = if self.projects.directory().is_some() {
                files::read_document(
                    &self.projects.directory().expect("project was checked").root_path(),
                    path,
                )?
            } else {
                files::read_document_at(&full)?
            };
            if self.projects.directory().is_none() {
                self.sync_markdown_links_from_text(path, &disk.text, cx);
            }
            if kind == FileKind::Markdown {
                self.sync_tags_from_markdown_text(path, &disk.text, cx);
            }
            let editor = cx.new(|cx| {
                new_editor(window, cx).default_value(if kind == FileKind::Text {
                    disk.text.clone()
                } else {
                    String::new()
                })
            });
            let line_highlight = editor.update(cx, |editor, cx| {
                editor.create_range_decorations_collection(Vec::new(), cx)
            });
            let question_highlight = editor.update(cx, |editor, cx| {
                editor.create_range_decorations_collection(Vec::new(), cx)
            });
            self.attach_latex_editor(path, &editor, cx);
            let bracket_highlight = crate::ui::attach_editor_bracket_highlight(&editor, window, cx);
            let question_observe = cx.observe(&editor, |app, _, cx| {
                if app.has_any_source_questions(cx) {
                    cx.notify();
                }
            });
            let subscription = self.subscribe_editor(path.clone(), PaneRole::Tab, &editor, window, cx);
            let questions = self.active_questions(cx);
            Self::sync_editor_question_highlights(
                &full,
                &disk.text,
                &question_highlight,
                &questions,
                cx,
            );
            let mut buffer = DocumentBuffer::from_disk(disk);
            buffer.bind_history_path(&full);
            self.documents.open.insert(
                path.clone(),
                OpenDocument {
                    path: full.clone(),
                    buffer,
                    editor,
                    line_highlight,
                    question_highlight,
                    line_highlight_timer: Task::ready(()),
                    last_edit: Instant::now(),
                    subscription,
                    _question_observe: question_observe,
                    _bracket_highlight: bracket_highlight,
                },
            );
        }
        if kind == FileKind::Markdown
            && !self.documents.markdown_panes.contains_key(key)
        {
            self.add_markdown_pane(path, key.role == PaneRole::Reading, window, cx);
        }
        if kind == FileKind::Canvas && !self.documents.canvas_panes.contains_key(key) {
            self.add_canvas_pane(path, key.role == PaneRole::Reading, window, cx);
        }
        if kind == FileKind::Base && !self.documents.base_panes.contains_key(key) {
            self.add_base_pane(path, key.role == PaneRole::Reading, window, cx);
        }
        if kind == FileKind::Text
            && key.role == PaneRole::Reading
            && !self.documents.reading_editors.contains_key(path)
        {
            let text = self.documents.open[path].buffer.text().to_owned();
            let doc_path = self.documents.open[path].path.clone();
            let editor = cx.new(|cx| new_editor(window, cx).default_value(text.clone()));
            let question_highlight = editor.update(cx, |editor, cx| {
                editor.create_range_decorations_collection(Vec::new(), cx)
            });
            self.attach_latex_editor(path, &editor, cx);
            let brackets = crate::ui::attach_editor_bracket_highlight(&editor, window, cx);
            let question_observe = cx.observe(&editor, |app, _, cx| {
                if app.has_any_source_questions(cx) {
                    cx.notify();
                }
            });
            let subscription = self.subscribe_editor(path.clone(), PaneRole::Reading, &editor, window, cx);
            let questions = self.active_questions(cx);
            Self::sync_editor_question_highlights(
                &doc_path,
                &text,
                &question_highlight,
                &questions,
                cx,
            );
            self.documents.reading_editors.insert(
                path.clone(),
                (
                    editor,
                    ReadingEditorSubs {
                        _input: subscription,
                        _brackets: brackets,
                        question_highlight,
                        _question_observe: question_observe,
                    },
                ),
            );
        }
        Ok(())
    }

    pub(super) fn add_canvas_pane(
        &mut self,
        path: &str,
        reading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.documents.open.get_mut(path).unwrap().buffer.canvas_draft();
        let full = self.documents.open[path].path.clone();
        let math = self.math.clone();
        let card_resolver = Self::card_content_resolver(cx.weak_entity());
        let use_handwritten = self.settings.card_use_handwritten_font;
        let markdown_font = self.settings.markdown_font.clone();
        let pane = cx.new(|cx| {
            CanvasPane::new(draft, full, math, window, cx)
                .with_card_resolver(card_resolver)
                .with_card_appearance(use_handwritten, markdown_font)
        });
        cx.subscribe_in(&pane, window, move |app, pane, event: &CanvasEvent, window, cx| {
            let full = pane.read(cx).file_path().to_path_buf();
            let Some(file) = app
                .documents
                .open
                .iter()
                .find(|(_, doc)| doc.path == full)
                .map(|(k, _)| k.clone())
            else {
                return;
            };
            match event {
                CanvasEvent::Change(next) => {
                    if pane.read(cx).is_current_draft(next) {
                        app.edit_canvas_document(&file, next.clone(), cx);
                    }
                }
                CanvasEvent::Focus => {
                    app.documents.clear_reading_focus();
                }
                CanvasEvent::FilesChanged => {
                    if let Err(error) = app.refresh_files(window, cx) {
                        app.report(error, cx);
                    }
                }
                CanvasEvent::Notice(message) => {
                    app.report(message.clone(), cx);
                }
                CanvasEvent::JumpToAnchor {
                    anchor,
                    fallback_file,
                    fallback_subpath,
                } => {
                    app.jump_from_canvas_anchor(
                        &full,
                        anchor.as_ref(),
                        fallback_file.as_deref(),
                        fallback_subpath.as_deref(),
                        window,
                        cx,
                    );
                }
                CanvasEvent::OpenExternalUrl(url) => {
                    cx.open_url(url);
                }
                CanvasEvent::DropExcerpt { drag, world_pos } => {
                    let mut anchor = drag.anchor.clone();
                    let rel_path = if let Some(root) = app.canonical_project_root()
                        && let Ok(canon_src) = dunce::canonicalize(&drag.source_full_path)
                        && let Ok(rel) = canon_src.strip_prefix(&root)
                    {
                        rel.to_string_lossy().replace('\\', "/")
                    } else {
                        drag.source_full_path.to_string_lossy().replace('\\', "/")
                    };
                    anchor.set_target_path(rel_path);
                    let note = if anchor.excerpt_text().is_some() {
                        String::new()
                    } else {
                        drag.preview.clone()
                    };
                    if let Err(error) = pane.update(cx, |pane, cx| {
                        pane.add_anchor_node(note, anchor, Some(*world_pos), cx)
                    }) {
                        app.report(error, cx);
                        return;
                    }
                    let canvas_name = full
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file.clone());
                    app.report(crate::i18n::canvas::toast_added_to_canvas(&canvas_name), cx);
                }
                CanvasEvent::RequestNotePicker { world_pos } => {
                    app.open_canvas_note_picker(&file, *world_pos, window, cx);
                }
                CanvasEvent::RequestNewCard { world_pos } => {
                    app.create_and_insert_card_in_canvas(&file, *world_pos, window, cx);
                }
                CanvasEvent::SaveCardNote(edit) => {
                    match app.save_card_edit(edit, window, cx) {
                        Ok(()) => pane.update(cx, |pane, cx| pane.commit_sticky_card_edit(false, window, cx)),
                        Err(error) => app.report(error, cx),
                    }
                }
                CanvasEvent::RequestDocumentLinkPicker { element_id } => {
                    app.open_canvas_document_link_picker(&file, *element_id, window, cx);
                }
            }
            cx.notify();
        })
        .detach();
        self.documents.canvas_panes.insert(
            PaneKey::new(path, if reading { PaneRole::Reading } else { PaneRole::Tab }),
            pane,
        );
        let saved = self.documents.open[path].buffer.saved_canvas();
        self.sync_saved_canvas(path, &saved, cx);
    }

    pub(super) fn add_base_pane(
        &mut self,
        path: &str,
        reading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.documents.open[path].buffer.text().to_owned();
        let full = self.documents.open[path].path.clone();
        let pane = cx.new(|cx| DatabasePane::new_file(&text, full, window, cx));
        self.subscribe_base_pane(&pane, window, cx);
        self.ensure_project_property_schemas_loaded(cx);
        self.publish_database_snapshot(&pane, cx);
        self.documents.base_panes.insert(
            PaneKey::new(path, if reading { PaneRole::Reading } else { PaneRole::Tab }),
            pane,
        );
        self.schedule_database_refresh(cx);
    }

    pub(super) fn add_markdown_pane(
        &mut self,
        path: &str,
        reading: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Restored and newly opened tabs and reading panes all typeset the mounted document here.
        self.ensure_project_property_schemas_loaded(cx);
        let text = self.documents.open[path].buffer.text().to_owned();
        let full = self.documents.open[path].path.clone();
        let project_root = self.projects.directory().map(Project::root_path);
        let settings = self.settings.clone();
        let math = self.math.clone();
        let workspace = cx.weak_entity();
        let card_resolver = Self::card_content_resolver(cx.weak_entity());
        let tag_workspace = cx.weak_entity();
        let schema_list_ws = cx.weak_entity();
        let schema_upsert_ws = cx.weak_entity();
        let pane = cx.new(|cx| {
            MarkdownPane::new(text, full, settings, math, reading, window, cx)
                .with_project_files(project_root, Box::new(move |cx| {
                    // Completion uses the same file listing as the sidebar.
                    workspace.upgrade().map_or(&[], |app| app.read(cx).tree.files())
                }))
                .with_card_resolver(card_resolver)
                .with_tag_colors(std::sync::Arc::new(move |tag_name, cx| {
                    let app = tag_workspace.upgrade()?;
                    let key = crate::tags::name_key(tag_name);
                    let tags = &app.read(cx).tags.snapshot().tags;
                    // Store snapshots order tags by the same normalized name key.
                    let index = tags
                        .binary_search_by(|tag| crate::tags::name_key(&tag.name).cmp(&key))
                        .ok()?;
                    let (_, bg, fg) = crate::ui::TAG_COLORS
                        .get(tags[index].color as usize)
                        .copied()
                        .unwrap_or(crate::ui::TAG_COLORS[0]);
                    Some((bg, fg))
                }))
                .with_property_schemas(crate::markdown::frontmatter::PropertySchemaBridge {
                    list: std::sync::Arc::new(move |cx| {
                        schema_list_ws
                            .upgrade()
                            .map(|app| app.read(cx).project_property_schemas())
                            .unwrap_or_default()
                    }),
                    upsert: std::sync::Arc::new(move |schema, cx| {
                        let ws = schema_upsert_ws.clone();
                        cx.defer(move |cx| {
                            let _ = ws.update(cx, |app, cx| {
                                app.upsert_project_property_schema(schema, cx);
                            });
                        });
                    }),
                })
        });
        if self.has_visible_background() {
            pane.update(cx, |pane, cx| pane.set_backdrop_visible(true, cx));
        }
        if self.zen_mode {
            pane.update(cx, |pane, cx| pane.set_zen_mode(true, cx));
        }
        if let Some(questions) = self.ai.read(cx).questions(cx) {
            pane.update(cx, |pane, cx| pane.set_questions(questions, cx));
        }
        cx.subscribe_in(&pane, window, move |app, pane, event: &MarkdownEvent, window, cx| {
            // Resolve identity from the live pane; a rename keeps this subscription alive.
            let full = pane.read(cx).path().to_path_buf();
            let file = app.documents.open.iter().find(|(_, doc)| doc.path == full)
                .expect("Markdown pane owns open document").0.clone();
            let peer_role = if reading { PaneRole::Tab } else { PaneRole::Reading };
            match event {
                MarkdownEvent::RenameTitle { title, focus_editor } => {
                    let name = format!("{title}.md");
                    if title.is_empty() {
                        app.report(crate::i18n::workspace::ERR_EMPTY_TITLE.get(), cx);
                    } else if let Err(error) = app.rename_document(&file, &name, window, cx) {
                        app.report(error, cx);
                    } else if *focus_editor {
                        pane.update(cx, |pane, cx| pane.focus(window, cx));
                    }
                }

                MarkdownEvent::FootnoteEditFailed => {
                    app.report(crate::i18n::markdown::FOOTNOTE_EDIT_FAILED.get(), cx);
                }
                MarkdownEvent::Change(text) => {
                    let prev_state = app
                        .documents
                        .open
                        .get(&file)
                        .map(|d| (d.buffer.is_dirty(), d.buffer.unused.is_some()));
                    app.edit_document(&file, text.clone(), cx);
                    if let Some(peer) = app.documents.markdown_panes.get(&PaneKey::new(&file, peer_role)) {
                        peer.update(cx, |pane, cx| pane.sync(text, None, window, cx));
                    }
                    let next_state = app
                        .documents
                        .open
                        .get(&file)
                        .map(|d| (d.buffer.is_dirty(), d.buffer.unused.is_some()));
                    if prev_state == next_state {
                        return;
                    }
                }
                MarkdownEvent::ChangeSnapshot(snapshot) => {
                    let prev_state = app
                        .documents
                        .open
                        .get(&file)
                        .map(|d| (d.buffer.is_dirty(), d.buffer.unused.is_some()));
                    app.edit_document_snapshot(&file, snapshot.clone(), cx);
                    if let Some(peer) = app.documents.markdown_panes.get(&PaneKey::new(&file, peer_role)) {
                        peer.update(cx, |pane, cx| pane.sync_snapshot(snapshot.clone(), window, cx));
                    }
                    let next_state = app
                        .documents
                        .open
                        .get(&file)
                        .map(|d| (d.buffer.is_dirty(), d.buffer.unused.is_some()));
                    if prev_state == next_state {
                        return;
                    }
                }
                MarkdownEvent::PickTags => {
                    app.pick_markdown_tags(file, window, cx);
                }
                MarkdownEvent::DeleteAnnotation(id) => {
                    let result = dunce::canonicalize(&full).map_err(Failure::from)
                        .and_then(|path| app.delete_document_annotation(&path, *id, window, cx));
                    if let Err(error) = result {
                        app.report(error.0["error"]["message"].as_str().expect("annotation error message"), cx);
                    }
                }
                MarkdownEvent::SetAnnotationPinned { id, pinned } => {
                    let result = (|| -> Result<(), Failure> {
                        let mut items = annotations::try_load_annotations(&full)?;
                        let item = items.iter_mut().find(|item| item.id == *id).ok_or_else(|| {
                            Failure::new("annotation_not_found", crate::i18n::tags::ERR_ANN_ID_NOT_FOUND.get())
                        })?;
                        item.pinned = *pinned;
                        annotations::save_annotations(&full, &items)?;
                        app.sync_document_annotations(&full, &items, cx);
                        Ok(())
                    })();
                    if let Err(error) = result {
                        app.report(error.0["error"]["message"].as_str().expect("annotation error message"), cx);
                    }
                }
                MarkdownEvent::Focus => {
                    let next_markdown = reading.then(|| file.clone());
                    if app.documents.focused_reading_editor.is_none()
                        && app.documents.focused_markdown == next_markdown
                    {
                        return;
                    }
                    app.documents.focused_reading_editor = None;
                    app.documents.focused_markdown = next_markdown;
                }
                MarkdownEvent::Zoom(size) => {
                    let mut settings = app.settings.clone();
                    settings.markdown_font_size = *size;
                    app.apply_settings(settings, window, cx);
                }
                MarkdownEvent::OpenLink(url) => {
                    app.open_markdown_link(&full, url, window, cx);
                }
                MarkdownEvent::Question(question, anchor) => {
                    app.ask_question(question.clone(), *anchor, window, cx);
                }
                MarkdownEvent::AskAi(text) => {
                    let source = full
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file.clone());
                    app.open_ai_with_selection(source, Some(full.clone()), text.clone(), window, cx);
                }
                MarkdownEvent::SendToCanvas {
                    quote,
                    occurrence,
                    heading_path,
                    line_hint,
                } => {
                    app.send_markdown_selection_to_canvas(
                        &file,
                        quote.clone(),
                        *occurrence,
                        heading_path.clone(),
                        *line_hint,
                        window,
                        cx,
                    );
                }
                MarkdownEvent::OpenCanvasBacklink(link) => {
                    app.open_canvas_backlink(link, window, cx);
                }
                MarkdownEvent::FilesChanged => {
                    if let Err(error) = app.refresh_files(window, cx) {
                        app.report(error, cx);
                    }
                }
                MarkdownEvent::UpdateTextColorPresets(presets) => {
                    let mut settings = app.settings.clone();
                    settings.text_color_presets.clone_from(presets);
                    app.apply_settings(settings, window, cx);
                }
                MarkdownEvent::OpenMermaidLightbox { tree, image } => {
                    app.open_svg_lightbox(tree.clone(), image.clone(), window, cx);
                }
                MarkdownEvent::OpenImageLightbox { doc_dir, uri } => {
                    app.open_image_lightbox(doc_dir.clone(), uri.clone(), window, cx);
                }
                MarkdownEvent::TablePasteMismatch => {
                    app.report(crate::i18n::markdown::TABLE_PASTE_MISMATCH.get(), cx);
                }
                MarkdownEvent::OpenTableLightbox { markdown } => {
                    app.open_table_lightbox(markdown.clone(), window, cx);
                }
                MarkdownEvent::RunCodeBlock(code) => {
                    app.run_code_in_terminal(code.as_ref(), window, cx);
                }
                MarkdownEvent::SaveCardNote(edit) => {
                    match app.save_card_edit(edit, window, cx) {
                        Ok(()) => pane.update(cx, |pane, cx| pane.commit_card_embed_edit(false, window, cx)),
                        Err(error) => app.report(error, cx),
                    }
                }
                MarkdownEvent::CreateCardEmbed { initial_text } => {
                    app.create_and_embed_card_in_markdown(&pane, initial_text, window, cx);
                }
            }
            cx.notify();
        })
        .detach();
        let links = self.canvas_backlinks_for_source(path, cx);
        pane.update(cx, |pane, cx| pane.set_canvas_backlinks(links, cx));
        self.documents.markdown_panes.insert(
            PaneKey::new(path, if reading { PaneRole::Reading } else { PaneRole::Tab }),
            pane,
        );
    }
}
