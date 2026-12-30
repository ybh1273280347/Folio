//! Workspace tag store access, snapshot & Markdown frontmatter sync, filtering, and edit actions.

use super::*;

impl Workspace {
    pub(in crate::workspace) fn tag_store(&self) -> io::Result<Store> {
        match self.projects.directory() {
            Some(project) => Ok(Store::project(&project.root_path())),
            None => Store::loose(),
        }
    }

    /// Only the latest scan for this workspace can publish or write back.
    /// Dropped GPUI tasks may finish probing, but they cannot change the store.
    pub(in crate::workspace) fn refresh_tags(&mut self, cx: &mut Context<Self>) {
        let store = match self.tag_store() {
            Ok(store) => store,
            Err(error) => {
                self.report(crate::i18n::tags::err_load_tags(&error), cx);
                return;
            }
        };
        let visible = if self.projects.directory().is_some() {
            self.tree.files()
                .iter()
                .map(|file| file.path.clone())
                .collect::<Vec<_>>()
        } else {
            self.documents.tabs()
                .iter()
                .chain(self.documents.reading_panes())
                .cloned()
                .collect()
        };
        let source = store.clone();
        let scan = cx.background_spawn(async move { source.scan(&visible) });
        self.tags.scan = Some(cx.spawn(async move |this, cx| {
            let result = scan.await;
            let _ = this.update(cx, |app, cx| {
                match result.and_then(|scan| store.apply_scan(scan)) {
                    Ok(snapshot) => app.use_tag_snapshot(snapshot, cx),
                    Err(error) => app.report(crate::i18n::tags::err_refresh_tags(&error), cx),
                }
            });
        }));
    }

    pub(in crate::workspace) fn relocate_tags(
        &mut self,
        moves: &[(String, String)],
        folder: bool,
        cx: &mut Context<Self>,
    ) {
        if moves.is_empty() {
            return;
        }
        self.tags.scan = None;
        match self
            .tag_store()
            .map_err(Into::into)
            .and_then(|store| store.relocate(moves, folder))
        {
            Ok(snapshot) => self.use_tag_snapshot(snapshot, cx),
            Err(error) => {
                self.report(crate::i18n::tags::err_moved_tags_not_updated(&error), cx);
                self.refresh_tags(cx);
            }
        }
    }

    pub(super) fn use_tag_snapshot(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        for path in snapshot.assigned.keys() {
            self.documents.keep_document(path);
        }
        self.tags.snapshot = snapshot;
        self.tags.revision += 1;
        self.mark_graph_dirty(cx);
        self.mark_database_dirty(cx);
        if self.projects.directory().is_none() {
            // Tagged loose files remain discoverable after closing their tabs.
            let paths: Vec<_> = self
                .tags
                .snapshot
                .assigned
                .keys()
                .chain(self.tags.snapshot.missing.iter().map(|(_, path)| path))
                .map(PathBuf::from)
                .collect();
            for path in paths {
                let parent = path.parent().expect("tagged loose file has a parent");
                if parent.is_dir()
                    && let Err(error) = self.watch_standalone_parent(parent)
                {
                    self.report(crate::i18n::tags::err_watch_loose_dir(&error), cx);
                }
            }
        }
        if !self.tags.filter.is_empty() {
            self.tags
                .filter
                .retain(|filter| self.tags.snapshot.tags.iter().any(|tag| &tag.id == filter));
            self.prune_tag_selection(cx);
        }
        if let Some(renaming) = &self.tags.renaming
            && !self.tags.snapshot.tags.iter().any(|tag| &tag.id == renaming)
        {
            self.tags.renaming = None;
        }
        if let Some(coloring) = &self.tags.coloring
            && !self.tags.snapshot.tags.iter().any(|tag| &tag.id == coloring)
        {
            self.tags.coloring = None;
        }
        if let Mode::Recover(id) = &self.tags.mode
            && !self
                .tags
                .snapshot
                .missing
                .iter()
                .any(|(missing, _)| missing == id)
        {
            self.tags.mode = Mode::Browse;
        }
        cx.notify();
    }

    pub(in crate::workspace) fn change_tags(&mut self, change: Change<'_>, cx: &mut Context<Self>) -> bool {
        let affected_md: Vec<String> = match change {
            Change::Create { paths, .. } | Change::Assign { paths, .. } => paths
                .iter()
                .filter(|path| files::is_markdown(path))
                .cloned()
                .collect(),
            Change::Rename { tag, .. } | Change::Delete(tag) => self
                .tags
                .snapshot
                .assigned
                .iter()
                .filter(|(path, ids)| {
                    files::is_markdown(path) && ids.iter().any(|id| id == tag)
                })
                .map(|(path, _)| path.clone())
                .collect(),
            Change::Color { .. } | Change::Rebind { .. } => Vec::new(),
        };
        match self
            .tag_store()
            .map_err(Into::into)
            .and_then(|store| store.change(change))
        {
            Ok(snapshot) => {
                self.publish_tag_edit(snapshot, &affected_md, cx);
                true
            }
            Err(error) => {
                self.report(crate::i18n::tags::err_save_tags(&error), cx);
                false
            }
        }
    }

    pub(in crate::workspace) fn publish_tag_edit(
        &mut self,
        snapshot: Snapshot,
        affected: &[String],
        cx: &mut Context<Self>,
    ) {
        let previous = std::mem::take(&mut self.tags.snapshot);
        self.use_tag_snapshot(snapshot, cx);
        self.sync_markdown_frontmatter_tags(affected, &previous, cx);
    }

    /// Sync YAML Front Matter `tags` from a Markdown file into Folio's SQLite tag store.
    pub(in crate::workspace) fn sync_tags_from_markdown_text(
        &mut self,
        path: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if !files::is_markdown(path) {
            return;
        }
        let Some(tag_names) = crate::markdown::frontmatter::extract_tags(text) else {
            return;
        };
        match self.tag_store().map_err(Into::into).and_then(|store| store.sync_file_tags(path, &tag_names)) {
            Ok(Some(snapshot)) => self.use_tag_snapshot(snapshot, cx),
            Ok(None) => {}
            Err(error) => self.report(crate::i18n::tags::err_save_tags(&error), cx),
        }
    }

    /// Write tag changes to Markdown front matter through the shared draft or versioned disk save.
    pub(super) fn sync_markdown_frontmatter_tags(
        &mut self,
        paths: &[String],
        previous: &Snapshot,
        cx: &mut Context<Self>,
    ) {
        let paths: Vec<_> = paths
            .iter()
            .filter(|path| files::is_markdown(path))
            .collect();
        if paths.is_empty() {
            return;
        }
        let names_for = |snapshot: &Snapshot| {
            let names_by_id: HashMap<_, _> = snapshot.tags.iter()
                .map(|tag| (&tag.id, &tag.name))
                .collect();
            paths.iter().map(|path| {
                snapshot
                    .assigned
                    .get(*path)
                    .into_iter()
                    .flatten()
                    .map(|id| names_by_id[id].to_string())
                    .collect::<Vec<_>>()
            }).collect::<Vec<_>>()
        };
        let before = names_for(previous);
        let after = names_for(&self.tags.snapshot);

        for (path, (before, after)) in paths.into_iter().zip(before.into_iter().zip(after)) {
            if before == after {
                continue;
            }
            let update = |text: &str| crate::markdown::frontmatter::update_tags_in_markdown(text, &before, &after);
            if let Some(buffer) = self.documents.open_buffer(path) {
                if let Some(next_text) = update(buffer.text()) {
                    self.edit_markdown_draft(path, next_text, cx);
                    cx.notify();
                }
                continue;
            }
            let disk = match self.read_workspace_document(path) {
                Ok(disk) => disk,
                Err(error) => {
                    self.report(crate::i18n::tags::err_save_tags(&format_args!("{path}: {error}")), cx);
                    continue;
                }
            };
            let Some(next_text) = update(&disk.text) else {
                continue;
            };
            let saved = self.save_workspace_document(path, &next_text, &disk.revision, cx);
            match saved {
                Ok(Ok(_)) => {}
                Ok(Err(_)) => {
                    let error = crate::i18n::tags::ERR_ANN_DISK_CHANGED.get();
                    self.report(crate::i18n::tags::err_save_tags(&format_args!("{path}: {error}")), cx);
                }
                Err(error) => {
                    self.report(crate::i18n::tags::err_save_tags(&format_args!("{path}: {error}")), cx);
                }
            }
        }
    }

    pub(super) fn toggle_tag_filter(&mut self, tag: String, cx: &mut Context<Self>) {
        if let Some(pos) = self.tags.filter.iter().position(|id| id == &tag) {
            self.tags.filter.remove(pos);
        } else {
            self.tags.filter.push(tag);
        }
        self.tags.revision += 1;
        self.apply_tree_filter(cx);
        cx.notify();
    }

    pub(super) fn clear_tag_filter(&mut self, cx: &mut Context<Self>) {
        if self.tags.filter.is_empty() {
            return;
        }
        self.tags.filter.clear();
        self.tags.revision += 1;
        self.apply_tree_filter(cx);
        cx.notify();
    }

    pub(super) fn show_tag_panel(
        &mut self,
        mode: Mode,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = !matches!(mode, Mode::Browse);
        let placeholder = match &mode {
            Mode::Edit { .. } => crate::i18n::tags::EDIT_TAG_PLACEHOLDER.get(),
            Mode::Browse => crate::i18n::tags::NEW_TAG_PLACEHOLDER.get(),
            Mode::Recover(_) => crate::i18n::common::SEARCH_ELLIPSIS.get(),
        };
        let was_edit = matches!(self.tags.mode, Mode::Edit { .. });
        self.tags.open = true;
        self.tags.mode = mode;
        self.tags.editor_open = matches!(self.tags.mode, Mode::Edit { .. });
        if !was_edit {
            self.tags.editor_presence.snap(false);
        }
        self.tags.creating = false;
        self.tags.renaming = None;
        self.tags.coloring = None;
        self.tags.create_color = 0;
        self.tags.edit_index = 0;
        self.tags.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(value.to_owned(), window, cx);
        });
        if !self.tags.is_editing() {
            self.tree.scroll_to_tags();
        }
        if focus {
            let input = self.tags.input.clone();
            window.defer(cx, move |window, cx| {
                input.update(cx, |input, cx| input.focus(window, cx))
            });
        }
        cx.notify();
    }

    pub(in crate::workspace) fn edit_file_tags(
        &mut self,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !paths.is_empty() {
            self.show_tag_panel(
                Mode::Edit {
                    paths,
                    origin: EditOrigin::FileTree,
                },
                "",
                window,
                cx,
            );
        }
    }

    pub(in crate::workspace) fn edit_folder_tags(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths: Vec<_> = self
            .tree.files()
            .iter()
            .filter(|file| Path::new(&file.path).starts_with(folder))
            .map(|file| file.path.clone())
            .collect();
        if paths.is_empty() {
            self.report(crate::i18n::tags::ERR_NO_SUPPORTED_FILES_IN_FOLDER.get(), cx);
            return;
        }
        self.show_tag_panel(
            Mode::Edit {
                paths,
                origin: EditOrigin::Folder(folder.to_owned()),
            },
            "",
            window,
            cx,
        );
    }

    pub(in crate::workspace) fn edit_tags_from_tree(
        &mut self,
        _: &EditTags,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tree.selected_files().is_empty() {
            self.edit_file_tags(self.tree.selected_files().iter().cloned().collect(), window, cx);
        } else if let Some(folder) = self.tree.focused_folder().map(str::to_owned) {
            self.edit_folder_tags(&folder, window, cx);
        } else if self.documents.tabs().iter().any(|tab| tab == self.documents.active())
            || self.tree.files().iter().any(|file| file.path == self.documents.active())
        {
            self.edit_file_tags(vec![self.documents.active().to_owned()], window, cx);
        }
    }

    pub(in crate::workspace) fn close_tag_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Mode::Edit { origin: EditOrigin::Markdown(focus), .. } = &self.tags.mode {
            if let Some(focus) = focus {
                focus.focus(window, cx);
            }
        } else if self.tags.is_editing() {
            self.tree.focus(window, cx);
        }
        if matches!(self.tags.mode, Mode::Edit { .. }) {
            self.tags.editor_open = false;
        } else {
            self.tags.open = false;
        }
        self.tags.creating = false;
        self.tags.renaming = None;
        self.tags.coloring = None;
        self.tags.edit_index = 0;
        cx.notify();
    }

    pub(in crate::workspace) fn pick_markdown_tags(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.documents.open_buffer(&path).expect("tag picker owns an open Markdown document");
        if crate::markdown::frontmatter::extract_tags(draft.text()).is_some() {
            self.show_tag_panel(
                Mode::Edit {
                    paths: vec![path],
                    origin: EditOrigin::Markdown(window.focused(cx)),
                },
                "",
                window,
                cx,
            );
        }
    }

    pub(in crate::workspace) fn handle_tag_keys(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tags.is_editing() {
            match key {
                "escape" => {
                    self.close_tag_panel(window, cx);
                    return true;
                }
                "up" => {
                    self.move_tag_edit_selection(-1, cx);
                    return true;
                }
                "down" => {
                    self.move_tag_edit_selection(1, cx);
                    return true;
                }
                _ => return false,
            }
        }
        if self.tags.open && key == "escape" {
            if self.tags.creating {
                self.cancel_tag_create(window, cx);
                return true;
            }
            if self.tags.renaming.is_some() {
                self.cancel_tag_rename(cx);
                return true;
            }
            if self.tags.coloring.is_some() {
                self.tags.coloring = None;
                cx.notify();
                return true;
            }
        }
        false
    }

    pub(super) fn move_tag_edit_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Mode::Edit { paths, .. } = &self.tags.mode else {
            return;
        };
        let input = self.tags.input.read(cx).value().trim().to_owned();
        let counts = self.tag_edit_counts(paths);
        let len = self.edit_candidates(&counts, paths.len(), &input).len();
        if len == 0 {
            self.tags.edit_index = 0;
            return;
        }
        let current = self.tags.edit_index.min(len - 1) as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        self.tags.edit_index = next;
        cx.notify();
    }

    pub(super) fn tag_edit_counts(&self, paths: &[String]) -> HashMap<&str, usize> {
        let mut counts = HashMap::new();
        // Visit the selected files' memberships once for both chips and candidates.
        for ids in paths.iter().filter_map(|path| self.tags.snapshot.assigned.get(path)) {
            for id in ids {
                *counts.entry(id.as_str()).or_insert(0) += 1;
            }
        }
        counts
    }

    pub(super) fn edit_candidates(
        &self,
        counts: &HashMap<&str, usize>,
        total: usize,
        input: &str,
    ) -> Vec<EditCandidate> {
        let query = tags::name_key(input);
        // In Properties, only offer tags absent from the current draft, including unsaved edits.
        let draft_tags = if let Mode::Edit { paths, origin: EditOrigin::Markdown(_), .. } = &self.tags.mode {
            let draft = self.documents.open_buffer(&paths[0]).expect("tag picker owns an open Markdown document");
            crate::markdown::frontmatter::extract_tags(draft.text()).map(|names| {
                names.into_iter().map(|name| tags::name_key(&name)).collect::<std::collections::HashSet<_>>()
            })
        } else {
            None
        };
        let mut out = Vec::new();
        let mut assigned = Vec::new();
        let mut exact = draft_tags.as_ref().is_some_and(|tags| tags.contains(&query));
        for tag in &self.tags.snapshot.tags {
            let name = tags::name_key(&tag.name);
            exact |= name == query;
            if !name.contains(&query) || draft_tags.as_ref().is_some_and(|tags| tags.contains(&name)) {
                continue;
            }
            let count = if draft_tags.is_some() {
                0
            } else {
                counts.get(tag.id.as_str()).copied().unwrap_or(0)
            };
            let candidate = EditCandidate::Tag {
                id: tag.id.clone(),
                name: tag.name.clone(),
                color: tag.color,
                count,
                total,
            };
            if count < total {
                out.push(candidate);
            } else {
                assigned.push(candidate);
            }
        }
        if !query.is_empty() && !exact {
            out.insert(0, EditCandidate::CreateAndAdd(input.to_owned()));
        }
        out.extend(assigned);
        out
    }

    pub(super) fn activate_edit_candidate(
        &mut self,
        candidate: &EditCandidate,
        clear_input: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Mode::Edit { paths, origin } = &self.tags.mode else {
            return;
        };
        let from_markdown = matches!(origin, EditOrigin::Markdown(_));
        let paths = paths.clone();
        let ok = match candidate {
            EditCandidate::CreateAndAdd(name) => self.change_tags(
                Change::Create {
                    name,
                    paths: &paths,
                    color: self.tags.create_color,
                },
                cx,
            ),
            EditCandidate::Tag {
                id,
                name,
                ..
            } if from_markdown && self.tags.snapshot.has(&paths[0], id) => {
                // An unsaved YAML removal leaves SQLite membership intact until save.
                let path = &paths[0];
                let draft = self.documents.open_buffer(path).expect("tag picker owns an open Markdown document");
                if let Some(text) = crate::markdown::frontmatter::update_tags_in_markdown(
                    draft.text(),
                    &[],
                    std::slice::from_ref(name),
                ) {
                    self.edit_markdown_draft(path, text, cx);
                    cx.notify();
                }
                true
            }
            EditCandidate::Tag {
                id,
                count,
                total,
                ..
            } => self.change_tags(
                Change::Assign {
                    tag: id,
                    paths: &paths,
                    add: *count < *total,
                },
                cx,
            ),
        };
        if ok && (clear_input || matches!(candidate, EditCandidate::CreateAndAdd(_))) {
            self.tags.create_color = 0;
            self.tags.edit_index = 0;
            self.tags
                .input
                .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        }
    }

    pub(super) fn start_tag_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tags.renaming = None;
        self.tags.coloring = None;
        self.tags.creating = true;
        self.tags.create_color = 0;
        self.tags.input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::tags::NEW_TAG_PLACEHOLDER.get(), window, cx);
            input.set_value(String::new(), window, cx);
        });
        let input = self.tags.input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |input, cx| input.focus(window, cx))
        });
        cx.notify();
    }

    pub(super) fn cancel_tag_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tags.creating = false;
        self.tags.create_color = 0;
        self.tags
            .input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        cx.notify();
    }

    pub(super) fn create_browse_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.tags.input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.cancel_tag_create(window, cx);
            return;
        }
        if self.change_tags(
            Change::Create {
                name: &name,
                paths: &[],
                color: self.tags.create_color,
            },
            cx,
        ) {
            self.cancel_tag_create(window, cx);
        }
    }

    pub(super) fn start_tag_rename(
        &mut self,
        id: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tags.creating = false;
        self.tags.coloring = None;
        self.tags.renaming = Some(id);
        self.tags
            .rename_input
            .update(cx, |input, cx| input.set_value(name.to_owned(), window, cx));
        let rename_input = self.tags.rename_input.clone();
        window.defer(cx, move |window, cx| {
            rename_input.update(cx, |input, cx| input.focus(window, cx))
        });
        cx.notify();
    }

    pub(super) fn commit_tag_rename(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(tag_id) = self.tags.renaming.clone() else {
            return;
        };
        let value = self.tags.rename_input.read(cx).value().trim().to_owned();
        if value.is_empty() {
            self.cancel_tag_rename(cx);
            return;
        }
        let unchanged = self
            .tags
            .snapshot
            .tags
            .iter()
            .find(|tag| tag.id == tag_id)
            .is_some_and(|tag| tag.name == value);
        if unchanged {
            self.cancel_tag_rename(cx);
            return;
        }
        if self.change_tags(
            Change::Rename {
                tag: &tag_id,
                name: &value,
            },
            cx,
        ) {
            self.cancel_tag_rename(cx);
        }
    }

    pub(super) fn cancel_tag_rename(&mut self, cx: &mut Context<Self>) {
        self.tags.renaming = None;
        cx.notify();
    }

    pub(super) fn toggle_tag_colors(&mut self, id: String, cx: &mut Context<Self>) {
        self.tags.creating = false;
        self.tags.renaming = None;
        if self.tags.coloring.as_ref() == Some(&id) {
            self.tags.coloring = None;
        } else {
            self.tags.coloring = Some(id);
        }
        cx.notify();
    }

    pub(super) fn submit_tag_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tags.open {
            return;
        }
        let value = self.tags.input.read(cx).value().trim().to_owned();
        match &self.tags.mode {
            Mode::Browse => {
                if self.tags.creating {
                    self.create_browse_tag(window, cx);
                }
            }
            Mode::Edit { paths, .. } => {
                let counts = self.tag_edit_counts(paths);
                let candidates = self.edit_candidates(&counts, paths.len(), &value);
                let index = if candidates.is_empty() {
                    return;
                } else {
                    self.tags.edit_index.min(candidates.len() - 1)
                };
                self.activate_edit_candidate(
                    &candidates[index],
                    !value.is_empty(),
                    window,
                    cx,
                );
            }
            Mode::Recover(_) => {}
        }
    }

    pub(in crate::workspace) fn delete_tag(
        &mut self,
        id: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let retry_id = id.clone();
        if self.ask(
            Dialog::DeleteTag,
            crate::i18n::tags::dialog_delete_tag_title(&name),
            crate::i18n::tags::DIALOG_DELETE_TAG_BODY.get().into(),
            DialogButtons::Confirm(crate::i18n::tags::DIALOG_DELETE_TAG_CONFIRM.get().into()),
            cx,
            move |app, _, cx| app.delete_tag(retry_id, name, cx),
        ) == Some(rfd::MessageDialogResult::Ok)
        {
            self.change_tags(Change::Delete(&id), cx);
        }
    }

    pub(super) fn assign_tag(&mut self, tag: &str, add: bool, cx: &mut Context<Self>) {
        if let Mode::Edit { paths, .. } = &self.tags.mode {
            let paths = paths.clone();
            self.change_tags(
                Change::Assign {
                    tag,
                    paths: &paths,
                    add,
                },
                cx,
            );
        }
    }
}
