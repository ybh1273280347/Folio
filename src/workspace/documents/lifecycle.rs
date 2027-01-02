//! External file-watch polling, document rename/move, and cross-module reference relocation.

use super::*;

impl Workspace {
    pub(in crate::workspace) fn poll_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for path in std::mem::take(&mut self.documents.canvas_changed) {
            self.sync_canvas_panes(&path, cx);
        }
        for path in std::mem::take(&mut self.documents.base_changed) {
            self.sync_base_panes(&path, cx);
        }
        let events: Vec<_> = self.documents.document_watch.transport
            .iter()
            .flat_map(|(_, receiver)| receiver.try_iter())
            .collect();
        for event in events {
            match event {
                Ok(event) if !matches!(event.kind, notify::EventKind::Access(_)) => {
                    let directory_event = matches!(
                        event.kind,
                        notify::EventKind::Create(notify::event::CreateKind::Folder)
                            | notify::EventKind::Remove(notify::event::RemoveKind::Folder)
                    );
                    let tree = matches!(
                        event.kind,
                        notify::EventKind::Create(_)
                            | notify::EventKind::Remove(_)
                            | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
                    );
                    let root = self.projects.directory().map(Project::root_path);
                    let paths: Vec<_> = event
                        .paths
                        .into_iter()
                        .filter(|path| {
                            if let Some(root) = &root {
                                path.strip_prefix(root).is_ok_and(|relative| {
                                    !relative.components().any(|part| {
                                        files::EXCLUDED_DIRECTORIES
                                            .iter()
                                            .any(|name| part.as_os_str() == *name)
                                    })
                                    && (directory_event || files::is_relevant(path)
                                        || self.documents.open.values().any(|document| document.path == *path)
                                        || path.is_dir()
                                        || (tree && self.tree.folders().iter().any(|folder| root.join(folder) == *path)))
                                })
                            } else {
                                (tree && files::is_relevant(path) && path.parent().is_some_and(|parent| self.documents.document_watch.parents.contains(parent)))
                                    || self.documents.open
                                        .values()
                                        .any(|document| document.path == *path)
                                        || self.documents.pdf_panes.keys().any(|key| {
                                            Path::new(&key.path) == path
                                        })
                                        || self.documents.html_panes.values().any(|pane| {
                                            pane.read(cx).file_path() == *path
                                        })
                                        || self.documents.drawio_panes.values().any(|pane| {
                                            pane.read(cx).file_path() == *path
                                        })
                                        || self.documents.image_panes.values().any(|pane| {
                                            pane.read(cx).file_path() == *path
                                        })
                            }
                        })
                        .collect();
                    if !paths.is_empty() {
                        self.documents.document_watch.paths.extend(paths);
                        self.documents.document_watch.tree |= tree;
                        self.documents.document_watch.changed_at = Some(Instant::now());
                    }
                }
                Ok(_) => {}
                Err(error) => self.report(error, cx),
            }
        }
        if self.documents.document_watch.changed_at
            .is_some_and(|time| time.elapsed() >= Duration::from_millis(200))
        {
            self.documents.document_watch.changed_at = None;
            if let Err(error) = self.reconcile_files(false, window, cx) {
                self.report(error, cx);
            }
        }
        // Autosave only idle, conflict-free drafts. Manual saves and builds share this revision path.
        if !self.tree.name_dialog_open() && !self.dialogs.is_open() {
            let paths: Vec<_> = self.documents.open
                .iter()
                .filter(|(_, document)| {
                    document.buffer.is_dirty()
                        && !document.buffer.is_deleted()
                        && document.buffer.conflict().is_none()
                        && document.last_edit.elapsed() >= Duration::from_millis(800)
                })
                .map(|(path, _)| path.clone())
                .collect();
            for path in paths {
                if let Err(error) = self.save_with_mode(&path, super::SaveMode::Auto, cx) {
                    self.documents.open
                        .get_mut(&path)
                        .expect("autosave document exists")
                        .last_edit = Instant::now();
                    self.report(error, cx);
                }
            }
        }
    }

    pub(super) fn recycle_unused_document(
        &mut self, path: &str, batch: &mut Option<String>, cx: &mut Context<Self>,
    ) -> bool {
        let Some(buffer) = self.documents.open_buffer(path) else { return false };
        let Some(stamp) = &buffer.unused else { return false };
        let Some(project) = self.projects.directory() else { return false };
        if project.main_file == path || !buffer.text().is_empty() || buffer.is_dirty()
            || buffer.is_deleted() || buffer.conflict().is_some()
        {
            return false;
        }
        let batch = batch.get_or_insert_with(|| uuid::Uuid::new_v4().to_string());
        match crate::trash::put_unused(&project.id, &project.root_path(), path, batch, stamp) {
            Ok(Some(entry)) => {
                let removed_full = project.root_path().join(path);
                self.trash.record_deleted(entry);
                self.tree.forget_recycled_file(path);
                if files::is_card_markdown_path(path) {
                    self.mark_cards_dirty(cx);
                }
                self.documents.record_local_tree_path(&removed_full);
                self.mark_graph_dirty(cx);
                self.mark_database_dirty(cx);
                true
            }
            Ok(None) => false,
            Err(error) => {
                self.report(error, cx);
                false
            }
        }
    }

    pub(in crate::workspace) fn recycle_unused_on_departure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unused: Vec<_> = self.documents.open_buffers()
            .filter(|(_, buffer)| buffer.unused.is_some())
            .map(|(path, _)| path.to_owned()).collect();
        let mut batch = None;
        for path in unused {
            if self.recycle_unused_document(&path, &mut batch, cx) {
                self.detach_removed_document(&path, window, cx);
            }
        }
        if batch.is_some() {
            self.documents.select_last_tab_if_closed();
            if let Err(error) = self.remember_session() {
                self.report(error, cx);
            }
        }
    }

    pub(in crate::workspace) fn rename_document(&mut self, key: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) -> io::Result<()> {
        let old = self.document_path(key);
        if old.file_name().unwrap() == name { return Ok(()); }
        let parent = old.parent().unwrap();
        let new_kind = files::relevant_kind(Path::new(name)).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                crate::i18n::workspace::ERR_INVALID_FILENAME_EXT.get(),
            )
        })?;
        if !new_kind.is_text() && self.documents.open.get(key).is_some_and(|doc| doc.buffer.is_dirty()) {
            return Err(io::Error::other(crate::i18n::workspace::ERR_SAVE_DRAFT_BEFORE_FORMAT_CHANGE.get()));
        }
        if new_kind.is_text() && !FileKind::for_open_path(&old).is_text()
            && (self.documents.tabs.iter().any(|tab| tab == key) || self.documents.reading_panes.iter().any(|pane| pane == key))
        {
            // An open viewer may hold binary content that the destination editor cannot read.
            files::read_document_at(&old)?;
        }
        files::rename_file(parent, &old.file_name().unwrap().to_string_lossy(), name)?;
        let full = parent.join(name);
        let renamed = if let Some(workspace) = self.projects.directory() {
            full.strip_prefix(workspace.root_path()).expect("same workspace").to_string_lossy().replace('\\', "/")
        } else { full.to_string_lossy().into_owned() };
        self.relocate_file_state(key, &renamed, window, cx);
        let annotation_result = crate::annotations::relocate_annotations(&old, &full);
        let relocated = [(key.to_owned(), renamed.clone())];
        if self.projects.directory().is_some() {
            self.tree.apply_file_rename(key, &renamed, new_kind);
            if files::is_card_markdown_path(key) || files::is_card_markdown_path(&renamed) {
                self.mark_cards_dirty(cx);
            }
            self.documents.record_local_tree_path(&old);
            self.documents.record_local_tree_path(&full);
            self.mark_graph_dirty(cx);
            if files::is_tex(Path::new(key)) || files::is_tex(Path::new(&renamed)) {
                self.build.invalidate_compile_target();
            }
        }
        self.relocate_document_references(&relocated, false, window, cx);
        if self.projects.directory().is_some() {
            self.projects.save()?;
        }
        self.remember_session()?;
        cx.notify();
        if new_kind.is_text() {
            let open_roles = [
                (PaneRole::Tab, self.documents.tabs.contains(&renamed)),
                (PaneRole::Reading, self.documents.reading_panes.contains(&renamed)),
            ];
            for (role, open) in open_roles {
                if open {
                    self.mount_document_pane(&PaneKey::new(&renamed, role), window, cx)?;
                }
            }
        }
        annotation_result
    }

    /// Coordinate file moves from both the tree and database without reloading live drafts.
    pub(in crate::workspace) fn move_project_document_files<'a>(
        &mut self,
        root: &Path,
        sources: impl IntoIterator<Item = &'a str>,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let plan = files::plan_project_file_moves(root, sources, folder)?;
        let mut relocated = Vec::new();
        // A late filesystem or sidecar error must not hide earlier successful moves.
        let result = plan.into_iter().try_for_each(|item| {
            item.apply()?;
            self.relocate_file_state(&item.old_key, &item.new_key, window, cx);
            self.expand_ancestors(&item.new_key);
            let (source, target) = item.paths();
            let annotation_result = annotations::relocate_annotations(source, target);
            relocated.push((item.old_key, item.new_key));
            annotation_result
        });
        if !folder.is_empty() {
            self.tree.insert_folder(folder);
            self.documents.record_local_folder(root, folder);
        }
        self.tree.apply_file_moves(&relocated);
        for (old_key, new_key) in &relocated {
            self.documents.record_local_tree_path(&root.join(old_key));
            self.documents.record_local_tree_path(&root.join(new_key));
        }
        // Even a late error must not discard the identities already moved on disk.
        self.relocate_document_references(&relocated, false, window, cx);
        if !relocated.is_empty() {
            if relocated.iter().any(|(from, to)| files::is_card_markdown_path(from) || files::is_card_markdown_path(to)) {
                self.mark_cards_dirty(cx);
            }
            self.mark_graph_dirty(cx);
            if relocated
                .iter()
                .any(|(old, new)| files::is_tex(Path::new(old)) || files::is_tex(Path::new(new)))
            {
                self.build.invalidate_compile_target();
            }
        }
        self.projects.save()?;
        self.remember_session()?;
        cx.notify();
        result
    }

    /// Update feature-owned references for paths that have already moved on disk.
    pub(in crate::workspace) fn relocate_document_references(
        &mut self,
        moves: &[(String, String)],
        is_folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.documents.history.as_ref().is_some_and(|h| files::remap_project_path(&h.path,moves,is_folder).is_some()) {
            self.documents.history = None;
        }
        if let Err(error) = storage::relocate_history(self.projects.directory().map(|p| p.id.as_str()), moves, is_folder) {
            self.report(format!("历史路径更新失败：{error}"), cx);
        }
        self.relocate_tags(moves, is_folder, cx);
        self.relocate_rag_paths(moves, is_folder, cx);
        self.relocate_canvas_links(moves, is_folder, cx);
        self.relocate_markdown_links(moves, is_folder, window, cx);
        self.relocate_database_properties(moves, is_folder, cx);
        self.refresh_scholar_imported_map(cx);
        self.refresh_latex_index(cx);
    }

    /// Re-key the open descendants, including drafts whose backing file was deleted.
    pub(in crate::workspace) fn relocate_folder_documents(&mut self, old: &str, renamed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let keys: BTreeSet<_> = self.tree.files().iter().map(|file| &file.path)
            .chain(self.documents.tracked_paths())
            .filter_map(|key| {
                if key == old { return None; }
                files::remap_project_path_by(key, std::iter::once((old, renamed)), true, str::eq)
                    .map(|target| (key.clone(), target))
            }).collect();
        for (key, target) in keys {
            self.relocate_file_state(&key, &target, window, cx);
        }
        self.documents
            .document_watch
            .invalidate_stale_paths_on_folder_move();
    }

    fn relocate_file_state(&mut self, key: &str, renamed: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.projects.loose_files.contains(key) {
            match storage::update_loose_files(|paths| {
                if paths.remove(key) { paths.insert(renamed.to_owned()); }
            }) {
                Ok(paths) => self.projects.loose_files = paths,
                Err(error) => self.report(error, cx),
            }
        }
        self.relocate_document(key, renamed, window, cx);
        self.tree.relocate_file(key, renamed);
        self.projects.relocate_main_file(key, renamed);
    }

    // Keep live buffers and Markdown panes: moving a file must not reload unsaved edits.
    fn relocate_document(&mut self, key: &str, renamed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let full = self.document_path(renamed);
        let old_kind = FileKind::for_open_path(Path::new(key));
        let new_kind = FileKind::for_open_path(Path::new(renamed));
        let renamed = renamed.to_owned();
        if let Some(mut document) = self.documents.open.remove(key)
            && new_kind.is_text()
        {
            document.buffer.unused = None;
            document.buffer.bind_history_path(&full);
            document.path = full.clone();
            if matches!(old_kind, FileKind::Markdown | FileKind::Canvas | FileKind::Base)
                && new_kind == FileKind::Text
            {
                // The dormant code editor must start from the live Markdown or canvas draft.
                document.reload_editors(None, window, cx);
            }
            let language = files::editor_language(Path::new(&renamed), new_kind);
            if document.editor.read(cx).language_name().as_ref() != language {
                document.editor.update(cx, |editor, cx| editor.set_highlighter(language, cx));
            }
            document.subscription = self.subscribe_editor(renamed.clone(), PaneRole::Tab, &document.editor, window, cx);
            self.documents.open.insert(renamed.clone(), document);
        }
        if let Some((editor, mut subs)) = self.documents.reading_editors.remove(key)
            && new_kind == FileKind::Text
        {
            let language = files::editor_language(Path::new(&renamed), new_kind);
            if editor.read(cx).language_name().as_ref() != language {
                editor.update(cx, |editor, cx| editor.set_highlighter(language, cx));
            }
            subs._input = self.subscribe_editor(renamed.clone(), PaneRole::Reading, &editor, window, cx);
            self.documents
                .reading_editors
                .insert(renamed.clone(), (editor, subs));
        }
        for role in [PaneRole::Tab, PaneRole::Reading] {
            let old_key = PaneKey::new(key, role);
            let new_key = PaneKey::new(&renamed, role);
            if let Some(pane) = self.documents.markdown_panes.remove(&old_key)
                && new_kind == FileKind::Markdown
            {
                pane.update(cx, |pane, cx| pane.set_path(full.clone(), window, cx));
                self.documents.markdown_panes.insert(new_key.clone(), pane);
            }
            if let Some(pane) = self.documents.canvas_panes.remove(&old_key)
                && new_kind == FileKind::Canvas
            {
                pane.update(cx, |pane, cx| pane.set_path(full.clone(), cx));
                self.documents.canvas_panes.insert(new_key.clone(), pane);
            }
            if let Some(pane) = self.documents.base_panes.remove(&old_key)
                && new_kind == FileKind::Base
            {
                pane.update(cx, |pane, cx| pane.set_path(full.clone(), window, cx));
                self.documents.base_panes.insert(new_key.clone(), pane);
            }
            if let Some(pane) = self.documents.image_panes.remove(&old_key)
                && new_kind == FileKind::Image
            {
                pane.update(cx, |pane, cx| pane.set_path(full.clone(), cx));
                self.documents.image_panes.insert(new_key.clone(), pane);
            }
            if let Some(bar) = self.documents.code_find_bars.remove(&old_key)
                && new_kind == FileKind::Text
            {
                self.documents.code_find_bars.insert(new_key.clone(), bar);
            }
            let remount = (role == PaneRole::Tab && self.documents.tabs.iter().any(|tab| tab == key))
                || (role == PaneRole::Reading && self.documents.reading_panes.iter().any(|pane| pane == key));
            self.release_pdf_pane(&old_key, window, cx);
            self.release_html_pane(&old_key, window, cx);
            self.release_drawio_pane(&old_key, window, cx);
            if remount && !new_kind.is_text() {
                // Native viewers are path-bound, so release them before mounting the moved file.
                self.mount_viewer_pane(&new_key, new_kind, full.clone(), window, cx);
            }
        }
        for path in self.documents.tabs.iter_mut().chain(self.documents.reading_panes.iter_mut()) {
            if path == key { *path = renamed.clone(); }
        }
        for path in &mut self.documents.recent_tabs {
            if path == key { *path = renamed.clone(); }
        }
        self.documents.tab_reorder.clear_for_path(key);
        if self.documents.active == key {
            self.documents.active = renamed.clone();
            self.sync_graph_active_document(&renamed, cx);
        }
        if self.documents.focused_markdown.as_deref() == Some(key) {
            self.documents.focused_markdown = (new_kind == FileKind::Markdown).then(|| renamed.clone());
        }
        if self.documents.focused_reading_editor.as_deref() == Some(key) {
            self.documents.focused_reading_editor = (new_kind == FileKind::Text).then(|| renamed.clone());
        }
        if let Some(width) = self.documents.reading_pane_initial_widths.remove(key) {
            self.documents.reading_pane_initial_widths.insert(renamed.clone(), width);
        }
        if self.documents.canvas_changed.remove(key) {
            self.documents.canvas_changed.insert(renamed.clone());
        }
        if self.documents.base_changed.remove(key) {
            self.documents.base_changed.insert(renamed.clone());
        }
    }

}
