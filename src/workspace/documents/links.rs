//! Markdown link resolution and navigation into a tab or a reading pane.

use super::{PaneKey, Workspace};
use crate::files::{self, FileKind, ProjectFile};
use gpui_kit::*;
use std::{collections::{BTreeMap, BTreeSet}, io, path::Path};
use crate::markdown::links::{self as md_links, MarkdownLinkTarget, classify_markdown_link};
use crate::model::InternalLinkOpenTarget;

impl Workspace {
    pub(in crate::workspace) fn sync_markdown_links_from_text(
        &mut self,
        rel_path: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if !files::is_markdown(rel_path) {
            return;
        }
        let Some(db_path) = self.metadata_db_path() else {
            return;
        };
        let full = self.document_path(rel_path);
        if let Err(error) = md_links::sync_markdown_links(&db_path, rel_path, text, &full) {
            self.report(error, cx);
        }
        self.mark_database_backlinks_dirty(cx);
        self.mark_graph_dirty(cx);
    }

    pub(in crate::workspace) fn sync_project_markdown_links(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.projects.directory() else {
            return;
        };
        let Some(db_path) = self.metadata_db_path() else {
            return;
        };
        let root = project.root_path();
        let md_paths: Vec<String> = self
            .tree
            .files()
            .iter()
            .filter(|f| files::is_markdown(&f.path))
            .map(|f| f.path.clone())
            .collect();
        if let Err(error) = md_links::sync_project_markdown_links(&db_path, &root, &md_paths) {
            self.report(error, cx);
        }
        self.mark_database_backlinks_dirty(cx);
        self.refresh_active_markdown_backlinks(cx);
    }

    pub(in crate::workspace) fn remove_markdown_links_index(
        &mut self,
        rel_path: &str,
        cx: &mut Context<Self>,
    ) {
        if !files::is_markdown(rel_path) {
            return;
        }
        if let Some(db_path) = self.metadata_db_path()
            && let Err(error) = md_links::remove_markdown_links(&db_path, rel_path)
        {
            self.report(error, cx);
        }
        self.mark_database_backlinks_dirty(cx);
        self.mark_graph_dirty(cx);
    }

    pub(in crate::workspace) fn refresh_active_backlinks(&mut self, cx: &mut Context<Self>) {
        self.refresh_active_canvas_backlinks();
        self.refresh_active_markdown_backlinks(cx);
    }

    pub(in crate::workspace) fn refresh_active_markdown_backlinks(&mut self, cx: &mut Context<Self>) {
        self.documents.markdown_backlink_task = None;
        self.documents.active_markdown_backlinks.clear();
        if self.documents.active.is_empty() {
            return;
        }
        let Some(db_path) = self.metadata_db_path() else {
            return;
        };
        if self.projects.directory().is_some() {
            let active = self.documents.active.clone();
            // Restoring tabs can request several refreshes in one frame. Only
            // start the query for the tab that survives session restoration.
            self.documents.markdown_backlink_task = Some(cx.spawn(async move |this, cx| {
                let result = cx.background_executor().spawn(async move {
                    md_links::backlinks_for(&db_path, &active)
                }).await;
                let _ = this.update(cx, |app, cx| {
                    match result {
                        Ok(mut links) if !links.is_empty() => {
                            let sources: std::collections::HashSet<_> = app.tree.files().iter()
                                .map(|f| f.path.as_str()).collect();
                            links.retain(|link| sources.contains(link.source_path.as_str()));
                            app.documents.active_markdown_backlinks = links;
                        }
                        Ok(_) => {}
                        Err(error) => app.report(error, cx),
                    }
                    cx.notify();
                });
            }));
            return;
        }
        let mut source_exists = BTreeMap::new();
        let links = match md_links::backlinks_for(&db_path, &self.documents.active) {
            Ok(links) => links,
            Err(error) => {
                self.report(error, cx);
                Vec::new()
            }
        };
        self.documents.active_markdown_backlinks = links.into_iter().filter(|link| {
            *source_exists.entry(link.source_path.clone())
                .or_insert_with(|| self.document_path(&link.source_path).is_file())
        }).collect();
    }

    pub(in crate::workspace) fn open_markdown_backlink(
        &mut self,
        backlink: &md_links::MarkdownBacklink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = self.document_path(&backlink.source_path);
        if !full.is_file() {
            self.remove_markdown_links_index(&backlink.source_path, cx);
            self.refresh_active_markdown_backlinks(cx);
            self.report(crate::i18n::workspace::err_file_not_found(&full), cx);
            return;
        }
        if !files::is_relevant(&full) {
            self.remove_markdown_links_index(&backlink.source_path, cx);
            self.refresh_active_markdown_backlinks(cx);
            self.report(crate::i18n::workspace::err_unsupported_open(&full), cx);
            return;
        }
        let file = ProjectFile {
            kind: FileKind::for_open_path(&full),
            path: backlink.source_path.clone(),
        };
        let use_split = self.settings.internal_link_open_target == InternalLinkOpenTarget::SplitPane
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
        if let Some(md) = self.documents.markdown_panes.get(&pane_key).cloned() {
            md.update(cx, |pane, cx| {
                let label = backlink.label.trim();
                if label.is_empty() {
                    pane.jump_to_search_hit(Some(backlink.line), None, None, window, cx);
                } else {
                    // A cold document may still be displaying its first-paint preview.
                    pane.jump_to_canvas_quote(label, 0, None, Some(backlink.line), window, cx);
                }
            });
        }
        cx.notify();
    }

    pub(in crate::workspace) fn open_graph_source_location(
        &mut self,
        source_rel: &str,
        label: &str,
        line: Option<usize>,
        node_id: Option<&str>,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = self.document_path(source_rel);
        if !full.is_file() {
            self.report(crate::i18n::workspace::err_file_not_found(&full), cx);
            self.mark_graph_dirty(cx);
            return;
        }
        if !files::is_relevant(&full) {
            self.report(crate::i18n::workspace::err_unsupported_open(&full), cx);
            self.mark_graph_dirty(cx);
            return;
        }
        let file = ProjectFile {
            kind: FileKind::for_open_path(&full),
            path: source_rel.to_owned(),
        };
        let pane_key = if split && files::is_relevant(Path::new(&file.path)) {
            let Some(key) = self.open_reading_pane(&file, window, cx) else {
                return;
            };
            key
        } else {
            if let Err(error) = self.open_file(&file, window, cx) {
                self.report(error, cx);
                return;
            }
            PaneKey::tab(&file.path)
        };
        if let Some(md) = self.documents.markdown_panes.get(&pane_key).cloned() {
            let trimmed = label.trim().to_owned();
            md.update(cx, |pane, cx| {
                if trimmed.is_empty() {
                    pane.jump_to_search_hit(line, None, None, window, cx);
                } else {
                    pane.jump_to_canvas_quote(&trimmed, 0, None, line, window, cx);
                }
            });
        } else if let Some(node_id) = node_id
            && let Some(canvas_pane) = self.documents.canvas_panes.get(&pane_key).cloned()
        {
            let target_id = node_id.to_owned();
            canvas_pane.update(cx, |pane, cx| {
                pane.focus_node(&target_id, window, cx);
            });
        }
        cx.notify();
    }

    /// Automatically refactors project-internal Markdown links and image paths after an
    /// in-app file or folder rename/move. Updates both inbound references and outbound
    /// relative paths of moved Markdown documents.
    pub(in crate::workspace) fn relocate_markdown_links(
        &mut self,
        moves: &[(String, String)],
        is_folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if moves.is_empty() {
            return;
        }
        self.mark_graph_dirty(cx);
        let Some(project) = self.projects.directory() else {
            for (old, new) in moves {
                self.remove_markdown_links_index(old, cx);
                if files::is_markdown(new) {
                    match files::read_document_at(Path::new(new)) {
                        Ok(disk) => self.sync_markdown_links_from_text(new, &disk.text, cx),
                        Err(error) => self.report(error, cx),
                    }
                }
            }
            self.refresh_active_markdown_backlinks(cx);
            return;
        };
        let root = project.root_path();
        let Some(db_path) = self.metadata_db_path() else {
            return;
        };

        let mut candidates = BTreeSet::new();
        match md_links::sources_referencing_moves(&db_path, moves, is_folder) {
            Ok(sources) => {
                for src in sources {
                    let current = md_links::remap_rel_path_compat(&src, moves, is_folder)
                        .unwrap_or(src);
                    if files::is_markdown(&current) {
                        candidates.insert(current);
                    }
                }
            }
            Err(error) => self.report(error, cx),
        }
        for file in self.tree.files() {
            // During initial indexing, inbound sources may not be in SQLite yet.
            if file.kind == FileKind::Markdown
                && (self.projects.link_task.is_some()
                    || md_links::reverse_remap_rel_path(&file.path, moves, is_folder).is_some())
            {
                candidates.insert(file.path.clone());
            }
        }
        for (path, buffer) in self.documents.open_buffers() {
            if files::is_markdown(path) && buffer.is_dirty() {
                candidates.insert(path.to_owned());
            }
        }

        if let Err(error) = md_links::remove_relocated_sources(&db_path, moves, is_folder) {
            self.report(error, cx);
        }

        let mut updated_files = 0usize;
        let mut updated_links = 0usize;
        let mut conflict_files = Vec::new();

        for current_path in candidates {
            let moved_from = md_links::reverse_remap_rel_path(&current_path, moves, is_folder);
            let old_source = moved_from.as_deref().unwrap_or(&current_path);
            let full = self.document_path(&current_path);

            if let Some(buffer) = self.documents.open_buffer(&current_path) {
                if let Some((next_text, count)) = md_links::rewrite_markdown_links(
                    buffer.text(),
                    old_source,
                    &current_path,
                    moves,
                    is_folder,
                ) {
                    self.edit_document(&current_path, next_text, cx);
                    self.sync_markdown_panes(&current_path, window, cx);
                    updated_files += 1;
                    updated_links += count;
                }
                // Moving changes the base of the saved links immediately. The rewritten
                // draft becomes visible in backlinks only after a successful save.
                if moved_from.is_some() {
                    match files::read_document(&root, &current_path) {
                        Ok(disk) => self.sync_markdown_links_from_text(&current_path, &disk.text, cx),
                        Err(error) => self.report(error, cx),
                    }
                }
                continue;
            }

            // Auto-refactoring a closed document must preserve its bytes outside the links.
            let text = match files::project_path(&root, &current_path)
                .and_then(std::fs::read_to_string)
            {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => {
                    self.report(format!("{}: {error}", full.display()), cx);
                    continue;
                }
            };
            let Some((next_text, count)) = md_links::rewrite_markdown_links(
                &text,
                old_source,
                &current_path,
                moves,
                is_folder,
            ) else {
                if moved_from.is_some() {
                    self.sync_markdown_links_from_text(&current_path, &text, cx);
                }
                continue;
            };
            let revision = files::sha256_hex(text.as_bytes());
            match files::save_document(&root, &current_path, &next_text, &revision) {
                Ok(Ok(saved)) => {
                    self.sync_markdown_links_from_text(&current_path, &saved.text, cx);
                    if files::is_card_markdown_path(&current_path) {
                        self.mark_cards_dirty(cx);
                    }
                    updated_files += 1;
                    updated_links += count;
                }
                Ok(Err(disk)) => {
                    self.sync_markdown_links_from_text(&current_path, &disk.text, cx);
                    conflict_files.push(current_path);
                }
                Err(error) => self.report(error, cx),
            }
        }

        if updated_links > 0 {
            self.schedule_rag_sync();
            let message = if conflict_files.is_empty() {
                crate::i18n::workspace::report_relocated_markdown_links(
                    updated_files,
                    updated_links,
                )
            } else {
                crate::i18n::workspace::report_relocated_markdown_links_with_conflicts(
                    updated_files,
                    updated_links,
                    conflict_files.len(),
                )
            };
            self.report(message, cx);
        } else if let Some(first) = conflict_files.first() {
            self.report(
                crate::i18n::workspace::report_relocated_markdown_links_conflict(first),
                cx,
            );
        }
        self.refresh_active_markdown_backlinks(cx);
    }

    fn open_internal_link_file(
        &mut self,
        file: &ProjectFile,
        anchor: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        if self.settings.internal_link_open_target == InternalLinkOpenTarget::SplitPane
            && files::is_relevant(Path::new(&file.path))
        {
            if let Some(pane_key) = self.open_reading_pane(file, window, cx) {
                if let Some(pane) = self.documents.markdown_panes.get(&pane_key).cloned() {
                    pane.update(cx, |pane, cx| pane.focus(window, cx));
                }
                self.jump_markdown_anchor(&pane_key, anchor, window, cx);
            }
            return Ok(());
        }
        self.open_file(file, window, cx)?;
        self.jump_markdown_anchor(&PaneKey::tab(&file.path), anchor, window, cx);
        Ok(())
    }

    pub(in crate::workspace) fn open_markdown_link(
        &mut self,
        source_file: &Path,
        raw_url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace_root = self.projects.directory()
            .map(crate::model::Project::root_path);
        let (candidate, anchor) = match classify_markdown_link(source_file, workspace_root.as_deref(), raw_url) {
            MarkdownLinkTarget::External(url) => {
                cx.open_url(&url);
                return;
            }
            MarkdownLinkTarget::Local { path, anchor } => (path, anchor),
            MarkdownLinkTarget::Invalid(message) => {
                self.report(message, cx);
                return;
            }
        };
        self.open_local_link(&candidate, anchor.as_deref(), window, cx);
    }

    pub(in crate::workspace) fn open_local_link(
        &mut self,
        candidate: &Path,
        anchor: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(resolved) = dunce::canonicalize(candidate) else {
            self.report(
                crate::i18n::workspace::err_link_target_not_found(candidate),
                cx,
            );
            return;
        };
        if resolved.is_dir() {
            self.open_local_externally(&resolved, None, cx);
            return;
        }
        if let Some(canonical_root) = self.canonical_project_root()
            && let Ok(relative) = resolved.strip_prefix(&canonical_root)
            && files::is_relevant(&resolved)
        {
            let key = relative.to_string_lossy().replace('\\', "/");
            let file = ProjectFile {
                kind: FileKind::for_open_path(&resolved),
                path: key,
            };
            if let Err(error) =
                self.open_internal_link_file(&file, anchor, window, cx)
            {
                self.report(error, cx);
            }
            return;
        }
        if files::is_relevant(&resolved) {
            match self.prepare_standalone_file(&resolved).and_then(|file| {
                self.open_internal_link_file(&file, anchor, window, cx)
            }) {
                Ok(()) => self.refresh_tags(cx),
                Err(error) => self.report(error, cx),
            }
            return;
        }
        self.open_local_externally(&resolved, anchor, cx);
    }

    pub(in crate::workspace) fn open_local_externally(
        &mut self,
        path: &Path,
        fragment: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        match local_file_url(path, fragment) {
            Ok(url) => cx.open_url(url.as_str()),
            Err(()) if path.is_dir() => {
                self.report(crate::i18n::workspace::err_open_dir(path), cx);
            }
            Err(()) => self.report(crate::i18n::workspace::err_open_file(path), cx),
        }
    }

    fn jump_markdown_anchor(
        &mut self,
        key: &PaneKey,
        anchor: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor) = anchor.filter(|a| !a.is_empty()) else {
            return;
        };
        if !files::is_markdown(&key.path) {
            return;
        }
        if let Some(pane) = self.documents.markdown_panes.get(key).cloned() {
            pane.update(cx, |pane, cx| pane.navigate_to_anchor(anchor, window, cx));
        }
    }
}

fn local_file_url(path: &Path, fragment: Option<&str>) -> Result<url::Url, ()> {
    if path.is_dir() {
        return url::Url::from_directory_path(path);
    }
    let mut url = url::Url::from_file_path(path).map_err(|()| ())?;
    if let Some(fragment) = fragment.filter(|fragment| !fragment.is_empty()) {
        url.set_fragment(Some(&files::percent_decode(fragment)));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::{classify_markdown_link, local_file_url, MarkdownLinkTarget};
    use std::path::PathBuf;

    #[test]
    fn classify_markdown_link_handles_http_relative_and_windows_paths() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let source = docs.join("intro.md");
        std::fs::write(&source, "# Intro").unwrap();
        std::fs::write(root.join("guide.md"), "# Guide").unwrap();

        assert_eq!(
            classify_markdown_link(&source, Some(root), "https://example.com/a?b=1"),
            MarkdownLinkTarget::External("https://example.com/a?b=1".to_owned())
        );
        assert_eq!(
            classify_markdown_link(&source, Some(root), "mailto:test@example.com"),
            MarkdownLinkTarget::External("mailto:test@example.com".to_owned())
        );
        assert_eq!(
            classify_markdown_link(&source, Some(root), "../guide.md#快速%20开始"),
            MarkdownLinkTarget::Local {
                path: docs.join("../guide.md"),
                anchor: Some("快速%20开始".to_owned()),
            }
        );
        assert_eq!(
            classify_markdown_link(&source, Some(root), "/guide.md"),
            MarkdownLinkTarget::Local {
                path: root.join("guide.md"),
                anchor: None,
            }
        );
        assert_eq!(
            classify_markdown_link(&source, Some(root), r"C:\notes\my%20file.md"),
            MarkdownLinkTarget::Local {
                path: PathBuf::from(r"C:\notes\my file.md"),
                anchor: None,
            }
        );
    }

    #[test]
    fn local_file_url_preserves_percent_decoded_fragments() {
        let path = std::env::temp_dir().join("folio-report.docx");
        let url = local_file_url(&path, Some("section%202")).expect("file url");

        assert!(url.as_str().starts_with("file:///"));
        assert_eq!(url.fragment(), Some("section%202"));
    }
}
