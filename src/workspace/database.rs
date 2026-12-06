//! Workspace coordination for `.base` tabs, instant folder/project database views,
//! bidirectional property write-back, and path relocation.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::*;

use super::Workspace;
use crate::{
    database::{
        DatabaseEvent, DatabasePane,
        model::{
            BaseDocument, CellValue, DocumentRow, PropertySchema, folder_from_rel_path,
            title_from_rel_path,
        },
        store,
    },
    files::{self, FileKind, ProjectFile},
    markdown::frontmatter::{FrontMatterValue, build_new_markdown_with_frontmatter, remove_property_in_markdown, set_property_in_markdown},
    storage,
};

#[derive(Default)]
pub(super) struct DatabaseViews {
    instant: Option<Entity<DatabasePane>>,
    open: bool,
    scope_key: String,
    dirty: bool,
    refresh_pending: bool,
    rows: Arc<Vec<DocumentRow>>,
    schemas: Vec<PropertySchema>,
    schemas_loaded: bool,
}

impl DatabaseViews {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) {
        self.open = false;
    }

    pub(super) fn render_instant(&self) -> Option<AnyElement> {
        self.instant
            .as_ref()
            .map(|pane| pane.clone().into_any_element())
    }

    pub(super) fn cached_rows(&self) -> Arc<Vec<DocumentRow>> {
        self.rows.clone()
    }

    pub(super) fn cached_schemas(&self) -> Vec<PropertySchema> {
        self.schemas.clone()
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        if let Some(pane) = &self.instant {
            pane.update(cx, |pane, cx| pane.refresh_locale(window, cx));
        }
    }
}

impl Workspace {
    pub(in crate::workspace) fn collect_live_markdown_drafts(&self) -> BTreeMap<String, String> {
        self.documents
            .open_buffers()
            .filter(|(path, _)| files::is_markdown(path))
            .map(|(path, buffer)| (path.replace('\\', "/"), buffer.text().to_owned()))
            .collect()
    }

    pub(in crate::workspace) fn mark_database_dirty(&mut self, cx: &mut Context<Self>) {
        self.database.dirty = true;
        if self.database.refresh_pending
            || (!self.database.open && self.documents.base_panes.is_empty())
        {
            return;
        }
        self.database.refresh_pending = true;
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |app, cx| {
                app.database.refresh_pending = false;
                app.refresh_database_data(cx);
            });
        });
    }

    pub(in crate::workspace) fn project_property_schemas(&self) -> Vec<PropertySchema> {
        self.database.schemas.clone()
    }

    pub(in crate::workspace) fn ensure_project_property_schemas_loaded(&mut self) {
        if !self.database.schemas_loaded {
            self.reload_project_property_schemas();
        }
    }

    pub(in crate::workspace) fn reload_project_property_schemas(&mut self) {
        let Some(project) = self.projects.directory() else {
            self.database.schemas.clear();
            self.database.schemas_loaded = true;
            return;
        };
        let root = Path::new(&project.folder);
        let mut by_key: BTreeMap<String, PropertySchema> = BTreeMap::new();
        if let Ok(stored) = store::load_project_schemas(root) {
            for s in stored {
                by_key.insert(s.key.clone(), s);
            }
        }
        let mut newly_seeded = Vec::new();
        let base_files: Vec<String> = self
            .tree
            .files()
            .iter()
            .filter(|f| f.kind == FileKind::Base)
            .map(|f| f.path.clone())
            .collect();
        for rel in base_files {
            let text = self
                .documents
                .open_buffers()
                .find(|(p, _)| *p == rel.as_str())
                .map(|(_, buf)| buf.text().to_owned())
                .or_else(|| fs::read_to_string(root.join(&rel)).ok());
            let Some(json) = text else {
                continue;
            };
            let Ok(doc) = BaseDocument::from_json(&json) else {
                continue;
            };
            for schema in doc.properties {
                if !by_key.contains_key(&schema.key) {
                    newly_seeded.push(schema.clone());
                    by_key.insert(schema.key.clone(), schema);
                }
            }
        }
        if !newly_seeded.is_empty() {
            let _ = store::upsert_project_schemas(root, &newly_seeded);
        }
        self.database.schemas = by_key.into_values().collect();
        self.database.schemas_loaded = true;
    }

    pub(in crate::workspace) fn upsert_project_property_schema(
        &mut self,
        schema: PropertySchema,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = self
            .database
            .schemas
            .iter_mut()
            .find(|s| s.key == schema.key)
        {
            if *existing == schema {
                return;
            }
            *existing = schema.clone();
        } else {
            self.database.schemas.push(schema.clone());
        }
        self.database.schemas_loaded = true;
        if let Some(project) = self.projects.directory() {
            let _ = store::upsert_project_schema(Path::new(&project.folder), &schema);
        }
        if let Some(pane) = &self.database.instant {
            pane.update(cx, |pane, cx| pane.apply_project_schema(&schema, cx));
        }
        for pane in self.documents.base_panes.values() {
            pane.update(cx, |pane, cx| pane.apply_project_schema(&schema, cx));
        }
        self.documents.notify_markdown_panes(cx);
        cx.notify();
    }

    fn sync_project_schemas_from_document(&mut self, doc: &BaseDocument, cx: &mut Context<Self>) {
        if !self.database.schemas_loaded {
            self.reload_project_property_schemas();
        }
        let mut changed = Vec::new();
        for schema in &doc.properties {
            if let Some(existing) = self
                .database
                .schemas
                .iter_mut()
                .find(|s| s.key == schema.key)
            {
                if existing != schema {
                    *existing = schema.clone();
                    changed.push(schema.clone());
                }
            } else {
                self.database.schemas.push(schema.clone());
                changed.push(schema.clone());
            }
        }
        if changed.is_empty() {
            return;
        }
        if let Some(project) = self.projects.directory() {
            let _ = store::upsert_project_schemas(Path::new(&project.folder), &changed);
        }
        for schema in &changed {
            if let Some(pane) = &self.database.instant {
                pane.update(cx, |pane, cx| pane.apply_project_schema(schema, cx));
            }
            for pane in self.documents.base_panes.values() {
                pane.update(cx, |pane, cx| pane.apply_project_schema(schema, cx));
            }
        }
        self.documents.notify_markdown_panes(cx);
    }

    pub(in crate::workspace) fn refresh_database_data(&mut self, cx: &mut Context<Self>) {
        if !self.database.schemas_loaded {
            self.reload_project_property_schemas();
        }
        if !self.database.dirty && !self.database.rows.is_empty() {
            self.push_rows_to_database_panes(cx);
            return;
        }
        let rows = match self.scan_database_rows() {
            Ok(rows) => Arc::new(rows),
            Err(error) => {
                self.report(error, cx);
                return;
            }
        };
        self.database.rows = rows;
        self.database.dirty = false;
        self.push_rows_to_database_panes(cx);
    }

    fn push_rows_to_database_panes(&self, cx: &mut Context<Self>) {
        let rows = self.database.rows.clone();
        let tags = self.tags.snapshot().clone();
        let schemas = self.database.schemas.clone();
        let folders = self.tree.folders().to_vec();
        if let Some(pane) = &self.database.instant {
            pane.update(cx, |pane, cx| {
                pane.set_project_schemas(schemas.clone(), cx);
                pane.set_project_folders(folders.clone(), cx);
                pane.set_rows(rows.clone(), tags.clone(), cx);
            });
        }
        for pane in self.documents.base_panes.values() {
            pane.update(cx, |pane, cx| {
                pane.set_project_schemas(schemas.clone(), cx);
                pane.set_project_folders(folders.clone(), cx);
                pane.set_rows(rows.clone(), tags.clone(), cx);
            });
        }
    }

    pub(in crate::workspace) fn scan_database_rows(&self) -> Result<Vec<DocumentRow>, String> {
        let live_drafts = self.collect_live_markdown_drafts();
        let tags = self.tags.snapshot();
        if let Some(project) = self.projects.directory() {
            return store::scan_workspace(
                Path::new(&project.folder),
                self.tree.files(),
                &live_drafts,
                tags,
            );
        }

        // Loose files mode: synthesize rows from open tabs & loose metadata DB.
        let loose_db = storage::loose_metadata_path().map_err(|e| e.to_string())?;
        let loose_files: Vec<ProjectFile> = self
            .documents
            .tabs()
            .iter()
            .map(|path| ProjectFile {
                path: path.clone(),
                kind: FileKind::for_open_path(Path::new(path)),
            })
            .collect();
        let mut rows = Vec::with_capacity(loose_files.len());
        let tag_names_by_id: std::collections::HashMap<&str, &str> = tags
            .tags
            .iter()
            .map(|t| (t.id.as_str(), t.name.as_str()))
            .collect();
        let _ = loose_db;
        for file in loose_files {
            if file.kind == FileKind::Base {
                continue;
            }
            let properties = if file.kind == FileKind::Markdown {
                let text = live_drafts
                    .get(&file.path.replace('\\', "/"))
                    .cloned()
                    .or_else(|| fs::read_to_string(&file.path).ok())
                    .unwrap_or_default();
                let mut map = BTreeMap::new();
                for entry in crate::markdown::frontmatter::extract_properties(&text) {
                    if entry.key.eq_ignore_ascii_case("tags")
                        || matches!(entry.value, FrontMatterValue::Raw(_))
                    {
                        continue;
                    }
                    let cell = CellValue::from_frontmatter(&entry.value, None);
                    if !cell.is_empty() {
                        map.insert(entry.key, cell);
                    }
                }
                map
            } else {
                BTreeMap::new()
            };
            let row_tags = tags
                .assigned
                .get(&file.path)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| tag_names_by_id.get(id.as_str()).map(|s| (*s).to_owned()))
                        .collect()
                })
                .unwrap_or_default();
            rows.push(DocumentRow {
                title: title_from_rel_path(&file.path),
                folder: folder_from_rel_path(&file.path),
                kind: file.kind,
                modified_ms: 0,
                tags: row_tags,
                backlinks: 0,
                properties,
                path: file.path,
            });
        }
        Ok(rows)
    }

    pub(super) fn open_instant_folder_database(
        &mut self,
        folder: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let normalized_folder = folder
            .map(|f| f.trim().trim_matches(['/', '\\']).replace('\\', "/"))
            .filter(|f| !f.is_empty());
        let scope_key = format!("folder:{}", normalized_folder.as_deref().unwrap_or(""));
        let scope_label = crate::i18n::database::instant_folder_scope(normalized_folder.as_deref());

        let doc = self
            .projects
            .directory()
            .and_then(|project| {
                store::load_instant_view(Path::new(&project.folder), &scope_key)
                    .ok()
                    .flatten()
            })
            .unwrap_or_else(|| BaseDocument::default_for_folder(normalized_folder.as_deref()));

        self.trash.dismiss();
        self.graph.dismiss();
        self.database.open = true;
        self.database.scope_key = scope_key.clone();
        self.database.dirty = true;

        if let Some(pane) = self.database.instant.clone() {
            pane.update(cx, |pane, cx| {
                pane.set_instant_scope(
                    scope_key,
                    scope_label,
                    normalized_folder,
                    doc,
                    cx,
                );
                pane.focus(window, cx);
            });
        } else {
            let pane = cx.new(|cx| {
                DatabasePane::new_instant(scope_key, scope_label, normalized_folder, doc, window, cx)
            });
            cx.subscribe_in(&pane, window, move |app, _, event: &DatabaseEvent, window, cx| {
                app.handle_database_event(event, None, None, window, cx);
            })
            .detach();
            pane.update(cx, |pane, cx| pane.focus(window, cx));
            self.database.instant = Some(pane);
        }

        self.refresh_database_data(cx);
        cx.notify();
    }

    pub(super) fn toggle_project_database(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.database.open && self.database.scope_key == "folder:" {
            self.close_database(window, cx);
        } else {
            self.open_instant_folder_database(None, window, cx);
        }
    }

    pub(super) fn close_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.database.open {
            return;
        }
        self.database.dismiss();
        if self.promote_first_reading_pane_if_tabs_empty(true, window, cx) {
            if let Err(error) = self.remember_session() {
                self.report(error, cx);
            }
        } else {
            self.focus_active_or_workspace(window, cx);
        }
        cx.notify();
    }

    pub(super) fn reset_database_after_project_switch(&mut self, cx: &mut Context<Self>) {
        self.database.dismiss();
        self.database.scope_key.clear();
        self.database.rows = Arc::new(Vec::new());
        self.database.dirty = true;
        self.database.schemas_loaded = false;
        self.reload_project_property_schemas();
        if let Some(pane) = &self.database.instant {
            let tags = self.tags.snapshot().clone();
            let rows = self.database.rows.clone();
            let schemas = self.database.schemas.clone();
            let folders = self.tree.folders().to_vec();
            pane.update(cx, |pane, cx| {
                pane.set_project_schemas(schemas, cx);
                pane.set_project_folders(folders, cx);
                pane.set_rows(rows, tags, cx);
            });
        }
        if !self.documents.base_panes.is_empty() {
            self.refresh_database_data(cx);
        }
    }

    pub(in crate::workspace) fn subscribe_base_pane(
        &self,
        pane: &Entity<DatabasePane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(pane, window, move |app, pane, event: &DatabaseEvent, window, cx| {
            let Some(full) = pane.read(cx).file_path().map(Path::to_path_buf) else {
                app.handle_database_event(event, None, Some(&pane), window, cx);
                return;
            };
            let source_key = app.documents.path_for_full_path(&full);
            app.handle_database_event(event, source_key.as_deref(), Some(&pane), window, cx);
        })
        .detach();
    }

    fn handle_database_event(
        &mut self,
        event: &DatabaseEvent,
        source_file: Option<&str>,
        source_pane: Option<&Entity<DatabasePane>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DatabaseEvent::BaseJsonChanged(next_text) => {
                if let Ok(doc) = BaseDocument::from_json(next_text) {
                    self.sync_project_schemas_from_document(&doc, cx);
                }
                if let Some(file) = source_file
                    && self
                        .documents
                        .base_pane(file)
                        .is_some_and(|pane| pane.read(cx).is_current_draft(next_text))
                {
                    self.edit_base_document(file, next_text.clone(), cx);
                }
            }
            DatabaseEvent::InstantDocumentChanged { scope_key, json } => {
                if let Some(project) = self.projects.directory()
                    && let Ok(doc) = BaseDocument::from_json(json)
                {
                    let _ = store::save_instant_view(Path::new(&project.folder), scope_key, &doc);
                    self.sync_project_schemas_from_document(&doc, cx);
                }
            }
            DatabaseEvent::SaveInstantAsBase {
                suggested_name,
                folder,
                json,
            } => {
                if let Err(error) =
                    self.save_instant_database_as_file(suggested_name, folder.as_deref(), json, window, cx)
                {
                    self.report(error, cx);
                }
            }
            DatabaseEvent::SetProperty { path, key, value } => {
                if let Err(error) = self.apply_database_property_write(path, key, value, cx) {
                    self.report(error, cx);
                }
            }
            DatabaseEvent::UpdateTags { path, next_tags } => {
                self.apply_database_tags_write(path, next_tags, cx);
            }
            DatabaseEvent::OpenDocument {
                path,
                in_reading_pane,
            } => {
                self.open_document_from_database(path, *in_reading_pane, window, cx);
            }
            DatabaseEvent::CreateFile {
                folder,
                title,
                ext,
                properties,
                open_in_reading_pane,
            } => {
                if let Err(error) = self.create_file_from_database(
                    folder.as_deref(),
                    title,
                    ext,
                    properties,
                    *open_in_reading_pane,
                    window,
                    cx,
                ) {
                    self.report(error, cx);
                }
            }
            DatabaseEvent::RenameFile { path, new_name } => {
                if let Err(error) = self.rename_document(path, new_name, window, cx) {
                    self.report(error, cx);
                }
            }
            DatabaseEvent::MoveFiles {
                paths,
                target_folder,
            } => {
                if let Err(error) = self.move_project_files(paths, target_folder, window, cx) {
                    self.report(error, cx);
                }
            }
            DatabaseEvent::DeleteFiles { paths } => {
                self.delete_files(paths.clone(), window, cx);
            }
            DatabaseEvent::RenameTitle { title, focus_table } => {
                if let Some(file) = source_file {
                    let name = format!("{title}.base");
                    if title.is_empty() {
                        self.report(crate::i18n::workspace::ERR_EMPTY_TITLE.get(), cx);
                        if let Some(pane) = source_pane {
                            pane.update(cx, |pane, cx| pane.sync_title_input(window, cx));
                        }
                    } else if let Err(error) = self.rename_document(file, &name, window, cx) {
                        self.report(error, cx);
                        if let Some(pane) = source_pane {
                            pane.update(cx, |pane, cx| pane.sync_title_input(window, cx));
                        }
                    } else if *focus_table && let Some(pane) = source_pane {
                        pane.update(cx, |pane, cx| pane.focus(window, cx));
                    }
                }
            }
            DatabaseEvent::RequestRefresh => {
                self.database.dirty = true;
                self.refresh_database_data(cx);
            }
            DatabaseEvent::Focus => {
                self.documents.clear_reading_focus();
            }
        }
        cx.notify();
    }

    fn save_instant_database_as_file(
        &mut self,
        suggested_name: &str,
        folder: Option<&str>,
        json: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let Some(project) = self.projects.directory() else {
            return Err(io::Error::other(
                crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(),
            ));
        };
        let root = PathBuf::from(&project.folder);
        let file = files::create_unique_base_in(&root, folder, suggested_name, json)?;
        self.tree.reload_files(&root)?;
        self.expand_ancestors(&file.path);
        self.database.dismiss();
        self.mark_database_dirty(cx);
        self.open_file(&file, window, cx)
    }

    pub(in crate::workspace) fn apply_database_property_write(
        &mut self,
        path: &str,
        key: &str,
        value: &CellValue,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let rel_path = path.replace('\\', "/");
        let root = self
            .projects
            .directory()
            .map(|project| PathBuf::from(&project.folder));

        if files::is_markdown(&rel_path) {
            let fm_opt = value.to_frontmatter();
            let update = |text: &str| match &fm_opt {
                Some(fm) => set_property_in_markdown(text, key, fm),
                None => remove_property_in_markdown(text, key),
            };
            let open_key = self
                .documents
                .open_buffers()
                .find(|(k, _)| k.replace('\\', "/") == rel_path)
                .map(|(k, _)| k.to_owned());
            if let Some(open_key) = open_key {
                let current_text = self
                    .documents
                    .open_buffer(&open_key)
                    .expect("open key exists")
                    .text()
                    .to_owned();
                if let Some(next_text) = update(&current_text) {
                    self.edit_document(&open_key, next_text);
                }
            } else {
                let disk = if let Some(root) = &root {
                    files::read_document(root, &rel_path)
                } else {
                    files::read_document_at(Path::new(&rel_path))
                }
                .map_err(|e| e.to_string())?;
                if let Some(next_text) = update(&disk.text) {
                    let saved = if let Some(root) = &root {
                        files::save_document(root, &rel_path, &next_text, &disk.revision)
                    } else {
                        files::save_document_at(Path::new(&rel_path), &next_text, &disk.revision)
                    }
                    .map_err(|e| e.to_string())?;
                    if saved.is_err() {
                        return Err(crate::i18n::tags::ERR_ANN_DISK_CHANGED.get().to_owned());
                    }
                }
            }
        } else {
            let val_opt = (!value.is_empty()).then_some(value);
            if let Some(root) = &root {
                store::set_non_md_property(root, &rel_path, key, val_opt)?;
            } else {
                let loose_db = storage::loose_metadata_path().map_err(|e| e.to_string())?;
                store::set_non_md_property_with_db(&loose_db, &rel_path, key, val_opt)?;
            }
        }

        self.mark_database_dirty(cx);
        Ok(())
    }

    fn apply_database_tags_write(
        &mut self,
        path: &str,
        next_tags: &[String],
        cx: &mut Context<Self>,
    ) {
        let store_res = self
            .tag_store()
            .map_err(Into::into)
            .and_then(|tag_store| tag_store.sync_file_tags(path, next_tags));
        match store_res {
            Ok(Some(snapshot)) => {
                self.publish_tag_edit(snapshot, &[path.to_owned()], cx);
                self.mark_database_dirty(cx);
            }
            Ok(None) => {}
            Err(error) => {
                self.report(crate::i18n::tags::err_save_tags(&error), cx);
            }
        }
    }

    fn open_document_from_database(
        &mut self,
        path: &str,
        in_reading_pane: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = self
            .tree
            .files()
            .iter()
            .find(|f| f.path == path || f.path.replace('\\', "/") == path)
            .cloned()
            .unwrap_or_else(|| ProjectFile {
                path: path.to_owned(),
                kind: FileKind::for_open_path(Path::new(path)),
            });
        if in_reading_pane {
            self.open_reading_pane(&file, window, cx);
        } else {
            self.database.dismiss();
            if let Err(error) = self.open_file(&file, window, cx) {
                self.report(error, cx);
            }
        }
    }

    fn create_file_from_database(
        &mut self,
        folder: Option<&str>,
        title: &str,
        ext: &str,
        properties: &[(String, FrontMatterValue)],
        open_in_reading_pane: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let Some(project) = self.projects.directory() else {
            return Err(io::Error::other(
                crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(),
            ));
        };
        let root = PathBuf::from(&project.folder);
        let normalized_folder = folder
            .map(|f| f.trim().trim_matches(['/', '\\']).replace('\\', "/"))
            .filter(|f| !f.is_empty());
        if let Some(dir) = normalized_folder.as_deref() {
            match files::create_folder(&root, dir) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        let clean_ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        let clean_ext = if clean_ext.is_empty() {
            "md".to_owned()
        } else {
            clean_ext
        };
        let suffix = format!(".{clean_ext}");
        let trimmed_title = title.trim();
        let without_ext = if trimmed_title.len() > suffix.len()
            && trimmed_title[trimmed_title.len() - suffix.len()..].eq_ignore_ascii_case(&suffix)
        {
            &trimmed_title[..trimmed_title.len() - suffix.len()]
        } else {
            trimmed_title
        };
        let clean_title: String = without_ext
            .trim()
            .chars()
            .map(|ch| if ch == '/' || ch == '\\' || "<>:\"|?*".contains(ch) { '_' } else { ch })
            .collect();
        let stem = if clean_title.is_empty() {
            "Untitled".to_owned()
        } else {
            clean_title
        };
        let file = files::create_untitled_in(&root, normalized_folder.as_deref(), |n| match n {
            None => format!("{stem}.{clean_ext}"),
            Some(num) => format!("{stem} {num}.{clean_ext}"),
        })?;
        let display_title = title_from_rel_path(&file.path);
        match clean_ext.as_str() {
            "md" => {
                let content = build_new_markdown_with_frontmatter(&display_title, properties);
                if let Ok(full) = files::project_path(&root, &file.path) {
                    fs::write(full, content)?;
                }
            }
            "canvas" => {
                if let Ok(full) = files::project_path(&root, &file.path) {
                    fs::write(full, "{\n  \"nodes\": [],\n  \"edges\": []\n}\n")?;
                }
            }
            "base" => {
                if let Ok(full) = files::project_path(&root, &file.path)
                    && let Ok(json) =
                        BaseDocument::default_for_folder(normalized_folder.as_deref()).to_json()
                {
                    fs::write(full, json)?;
                }
            }
            _ => {}
        }
        if clean_ext != "md" && !properties.is_empty() {
            for (key, fm_val) in properties {
                let cell_val = CellValue::from_frontmatter(fm_val, None);
                if !cell_val.is_empty() {
                    let _ = store::set_non_md_property(&root, &file.path, key, Some(&cell_val));
                }
            }
        }
        self.tree.reload_files(&root)?;
        self.expand_ancestors(&file.path);
        self.mark_graph_dirty(cx);
        self.mark_database_dirty(cx);
        if open_in_reading_pane {
            self.open_reading_pane(&file, window, cx);
        }
        Ok(())
    }

    pub(super) fn relocate_database_properties(
        &mut self,
        moves: &[(String, String)],
        is_folder: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = self.projects.directory() {
            let root = PathBuf::from(&project.folder);
            if let Err(error) = store::relocate_paths(&root, moves, is_folder) {
                self.report(error, cx);
            }
        }
        self.mark_database_dirty(cx);
    }

    pub(super) fn delete_database_properties_for_purged(
        &mut self,
        paths: &[String],
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = self.projects.directory() {
            let root = PathBuf::from(&project.folder);
            if let Err(error) = store::delete_paths(&root, paths) {
                self.report(error, cx);
            }
        }
        self.mark_database_dirty(cx);
    }
}
