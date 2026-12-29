//! Workspace coordination for `.base` tabs, instant folder/project database views,
//! property write-back, and path relocation.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui_kit::*;

use folio_properties::{CellValue, FrontMatterValue, PropertySchema};
use super::Workspace;
use crate::{
    database::{
        DatabaseEvent, DatabasePane,
        model::{BaseDocument, DocumentRow, title_from_rel_path},
        store,
    },
    files::{self, FileKind, ProjectFile},
    markdown::frontmatter::{build_new_markdown_with_frontmatter, remove_property_in_markdown, set_property_in_markdown},
    storage,
};

#[derive(Default)]
pub(super) struct DatabaseViews {
    instant: Option<Entity<DatabasePane>>,
    fullscreen: Option<Entity<DatabasePane>>,
    open: bool,
    scope_key: String,
    rows_current: bool,
    full_rescan_needed: bool,
    dirty_paths: BTreeSet<String>,
    backlinks_dirty: bool,
    refresh_pending: bool,
    scan_epoch: u64,
    scan_task: Option<Task<()>>,
    rows: Arc<Vec<DocumentRow>>,
    schemas: Vec<PropertySchema>,
    schemas_loaded: bool,
}

impl DatabaseViews {
    pub(super) fn invalidate_rows(&mut self) {
        // Reject an older scan even during the debounce before its replacement starts.
        self.scan_epoch = self.scan_epoch.wrapping_add(1);
        self.rows_current = false;
        self.full_rescan_needed = true;
        self.dirty_paths.clear();
        self.backlinks_dirty = false;
    }

    pub(super) fn mark_file_dirty(&mut self, path: &str) {
        self.dirty_paths.insert(path.replace('\\', "/"));
    }

    fn needs_refresh(&self) -> bool {
        !self.rows_current || self.full_rescan_needed || !self.dirty_paths.is_empty() || self.backlinks_dirty
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn is_fullscreen(&self) -> bool {
        self.fullscreen.is_some()
    }

    pub(super) fn is_fullscreen_pane(&self, pane: &Entity<DatabasePane>) -> bool {
        self.fullscreen
            .as_ref()
            .is_some_and(|active| active.entity_id() == pane.entity_id())
    }

    pub(super) fn fullscreen_has_escape_target(&self, cx: &App) -> bool {
        self.fullscreen
            .as_ref()
            .is_some_and(|pane| pane.read(cx).has_escape_target())
    }

    pub(super) fn close_fullscreen(&mut self, cx: &mut App) {
        if let Some(pane) = self.fullscreen.take() {
            pane.update(cx, |pane, cx| pane.set_fullscreen(false, cx));
        }
    }

    pub(super) fn detach_fullscreen_if(&mut self, pane: &Entity<DatabasePane>, cx: &mut App) {
        if self.is_fullscreen_pane(pane) {
            self.close_fullscreen(cx);
        }
    }

    pub(super) fn dismiss(&mut self) {
        self.open = false;
    }

    pub(super) fn render_instant(&self) -> Option<AnyElement> {
        self.instant
            .as_ref()
            .filter(|pane| !self.is_fullscreen_pane(pane))
            .map(|pane| pane.clone().into_any_element())
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        if let Some(pane) = &self.instant {
            pane.update(cx, |pane, cx| pane.refresh_locale(window, cx));
        }
    }
}

impl Workspace {
    pub(in crate::workspace) fn mark_database_dirty(&mut self, cx: &mut Context<Self>) {
        self.database.invalidate_rows();
        self.schedule_database_refresh(cx);
    }

    pub(in crate::workspace) fn mark_database_file_dirty(&mut self, path: &str, cx: &mut Context<Self>) {
        self.database.mark_file_dirty(path);
        self.schedule_database_refresh(cx);
    }

    pub(in crate::workspace) fn mark_database_backlinks_dirty(&mut self, cx: &mut Context<Self>) {
        self.database.backlinks_dirty = true;
        self.schedule_database_refresh(cx);
    }

    pub(super) fn schedule_database_refresh(&mut self, cx: &mut Context<Self>) {
        if self.database.refresh_pending
            || !self.database.needs_refresh()
            || (!self.database.open && !self.documents.has_base_panes())
        {
            return;
        }
        self.database.refresh_pending = true;
        let workspace = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |app, cx| {
                app.database.refresh_pending = false;
                if app.database.needs_refresh()
                    && (app.database.open || app.documents.has_base_panes())
                {
                    app.refresh_database_data(cx);
                }
            });
        });
    }

    pub(in crate::workspace) fn project_property_schemas(&self) -> Vec<PropertySchema> {
        self.database.schemas.clone()
    }

    pub(in crate::workspace) fn ensure_project_property_schemas_loaded(&mut self, cx: &mut Context<Self>) {
        if !self.database.schemas_loaded {
            match self.load_project_property_schemas() {
                Ok(schemas) => {
                    self.database.schemas = schemas;
                    self.database.schemas_loaded = true;
                }
                Err(error) => self.report(error, cx),
            }
        }
    }

    fn load_project_property_schemas(&self) -> Result<Vec<PropertySchema>, String> {
        let Some(project) = self.projects.directory() else {
            return Ok(Vec::new());
        };
        let root = project.root_path();
        let mut by_key: BTreeMap<_, _> = store::load_project_schemas(&root)?.into_iter()
            .map(|schema| (schema.key.clone(), schema)).collect();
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
                .open_buffer(&rel)
                .map(|buf| buf.text().to_owned())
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
        store::upsert_project_schemas(&root, &newly_seeded)?;
        Ok(by_key.into_values().collect())
    }

    pub(in crate::workspace) fn upsert_project_property_schema(
        &mut self,
        schema: PropertySchema,
        cx: &mut Context<Self>,
    ) {
        self.ensure_project_property_schemas_loaded(cx);
        if !self.database.schemas_loaded || self.database.schemas.contains(&schema) {
            return;
        }
        if let Some(project) = self.projects.directory()
            && let Err(error) = store::upsert_project_schemas(&project.root_path(), std::slice::from_ref(&schema))
        {
            self.report(error, cx);
            return;
        }
        if let Some(existing) = self.database.schemas.iter_mut().find(|s| s.key == schema.key) {
            *existing = schema.clone();
        } else {
            self.database.schemas.push(schema.clone());
        }
        if let Some(pane) = &self.database.instant {
            pane.update(cx, |pane, cx| pane.apply_project_schema(&schema, cx));
        }
        self.documents.apply_base_schema(&schema, cx);
        self.documents.notify_markdown_panes(cx);
        cx.notify();
    }

    pub(in crate::workspace) fn refresh_database_data(&mut self, cx: &mut Context<Self>) {
        self.ensure_project_property_schemas_loaded(cx);
        if self.database.rows_current && !self.database.full_rescan_needed {
            if let Err(error) = self.apply_incremental_database_updates() {
                self.report(error, cx);
                return;
            }
            self.publish_all_database_panes(cx);
            return;
        }

        // Publish existing rows immediately while full workspace scan runs off the UI thread.
        self.publish_all_database_panes(cx);
        let Some((root, db_path, files, live_drafts, tags)) = self.prepare_database_scan_inputs(cx) else {
            return;
        };
        self.database.scan_epoch = self.database.scan_epoch.wrapping_add(1);
        let epoch = self.database.scan_epoch;
        // The scan already includes these changes. Replay only edits made after capture.
        self.database.dirty_paths.clear();
        self.database.backlinks_dirty = false;
        let scan = cx.background_executor().spawn(async move {
            store::scan_workspace(&root, &db_path, &files, &live_drafts, &tags)
        });
        self.database.scan_task = Some(cx.spawn(async move |this, cx| {
            let result = scan.await;
            let _ = this.update(cx, |app, cx| {
                if app.database.scan_epoch != epoch {
                    return;
                }
                match result {
                    Ok(rows) => {
                        app.database.rows = Arc::new(rows);
                        app.database.rows_current = true;
                        app.database.full_rescan_needed = false;
                        if let Err(error) = app.apply_incremental_database_updates() {
                            app.report(error, cx);
                            return;
                        }
                        app.publish_all_database_panes(cx);
                        cx.notify();
                    }
                    Err(error) => app.report(error, cx),
                }
            });
        }));
    }

    fn publish_all_database_panes(&self, cx: &mut Context<Self>) {
        if let Some(pane) = self.database.instant.as_ref().filter(|_| self.database.open) {
            self.publish_database_snapshot(pane, cx);
        }
        self.publish_base_panes(cx);
    }

    fn prepare_database_scan_inputs(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(PathBuf, PathBuf, Vec<ProjectFile>, BTreeMap<String, String>, crate::tags::Snapshot)> {
        let live_drafts: BTreeMap<String, String> = self
            .documents
            .live_drafts()
            .filter(|(path, _)| files::is_markdown(path))
            .map(|(path, text)| (path.replace('\\', "/"), text.to_owned()))
            .collect();
        let tags = self.tags.snapshot().clone();
        if let Some(project) = self.projects.directory() {
            let root = project.root_path();
            let db_path = storage::project_metadata_path(&root);
            return Some((root, db_path, self.tree.files().to_vec(), live_drafts, tags));
        }
        let loose_db = match storage::loose_metadata_path() {
            Ok(db) => db,
            Err(error) => {
                self.report(error, cx);
                return None;
            }
        };
        let loose_files: Vec<ProjectFile> = self
            .documents
            .tabs()
            .iter()
            .chain(self.documents.reading_panes())
            .filter(|path| self.documents.open_buffer(path).is_none_or(|buf| !buf.is_deleted()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|path| ProjectFile {
                path: path.clone(),
                kind: FileKind::for_open_path(Path::new(path)),
            })
            .collect();
        Some((PathBuf::new(), loose_db, loose_files, live_drafts, tags))
    }

    fn apply_incremental_database_updates(&mut self) -> Result<(), String> {
        if self.database.dirty_paths.is_empty() && !self.database.backlinks_dirty {
            return Ok(());
        }
        let (root, db_path) = match self.projects.directory() {
            Some(project) => {
                let root = project.root_path();
                let db = storage::project_metadata_path(&root);
                (root, db)
            }
            None => (
                PathBuf::new(),
                storage::loose_metadata_path().map_err(|e| e.to_string())?,
            ),
        };
        let tags = self.tags.snapshot();
        let mut next_rows = (*self.database.rows).clone();
        for rel in &self.database.dirty_paths {
            let existing_pos = next_rows
                .iter()
                .position(|r| r.path == *rel || r.path.replace('\\', "/") == *rel);
            let file = self
                .tree
                .files()
                .iter()
                .find(|f| f.path == *rel || f.path.replace('\\', "/") == *rel)
                .cloned()
                .or_else(|| {
                    existing_pos.map(|idx| ProjectFile {
                        path: next_rows[idx].path.clone(),
                        kind: next_rows[idx].kind,
                    })
                });
            let Some(file) = file else {
                continue;
            };
            if file.kind == FileKind::Base {
                continue;
            }
            let live_draft = self
                .documents
                .open_key_for_row(rel)
                .and_then(|key| self.documents.open_buffer(key))
                .filter(|_| files::is_markdown(&file.path))
                .and_then(|buf| buf.live_draft_text());
            let existing_backlinks = existing_pos.map(|idx| next_rows[idx].backlinks);
            let updated = store::scan_single_file(
                &root,
                &db_path,
                &file,
                live_draft,
                tags,
                existing_backlinks,
            )?;
            if let Some(idx) = existing_pos {
                next_rows[idx] = updated;
            } else {
                next_rows.push(updated);
            }
        }
        if self.database.backlinks_dirty {
            store::refresh_backlink_counts(&db_path, &mut next_rows)?;
        }
        self.database.rows = Arc::new(next_rows);
        self.database.dirty_paths.clear();
        self.database.backlinks_dirty = false;
        Ok(())
    }

    pub(super) fn publish_database_snapshot(&self, pane: &Entity<DatabasePane>, cx: &mut Context<Self>) {
        pane.update(cx, |pane, cx| {
            pane.set_snapshot(
                self.database.rows.clone(),
                self.tags.snapshot().tags.clone(),
                self.database.schemas.clone(),
                self.tree.folders().to_vec(),
                cx,
            );
        });
    }

    pub(in crate::workspace) fn scan_database_rows(&self) -> Result<Vec<DocumentRow>, String> {
        let live_drafts = self.documents.live_drafts()
            .filter(|(path, _)| files::is_markdown(path))
            .map(|(path, text)| (path.replace('\\', "/"), text))
            .collect();
        let tags = self.tags.snapshot();
        if let Some(project) = self.projects.directory() {
            let root = project.root_path();
            return store::scan_workspace(
                &root,
                &storage::project_metadata_path(&root),
                self.tree.files(),
                &live_drafts,
                tags,
            );
        }

        // Absolute file keys make Path::join independent of the current directory.
        let loose_db = storage::loose_metadata_path().map_err(|e| e.to_string())?;
        let loose_files: Vec<ProjectFile> = self
            .documents
            .tabs()
            .iter()
            .chain(self.documents.reading_panes())
            .filter(|path| self.documents.open_buffer(path).is_none_or(|buf| !buf.is_deleted()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|path| ProjectFile {
                path: path.clone(),
                kind: FileKind::for_open_path(Path::new(path)),
            })
            .collect();
        store::scan_workspace(Path::new(""), &loose_db, &loose_files, &live_drafts, tags)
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

        let saved = self.projects.directory()
            .map_or(Ok(None), |project| store::load_instant_view(&project.root_path(), &scope_key));
        let doc = match saved {
            Ok(doc) => doc.unwrap_or_else(|| BaseDocument::default_for_folder(normalized_folder.as_deref())),
            Err(error) => {
                self.report(error, cx);
                return;
            }
        };

        self.trash.dismiss();
        self.graph.dismiss();
        self.database.open = true;
        self.database.scope_key = scope_key.clone();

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
            cx.subscribe_in(&pane, window, move |app, pane, event: &DatabaseEvent, window, cx| {
                app.handle_database_event(event, None, Some(&pane), window, cx);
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
        if let Some(instant) = self.database.instant.clone() {
            self.database.detach_fullscreen_if(&instant, cx);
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

    pub(super) fn close_database_fullscreen(&mut self, cx: &mut Context<Self>) {
        if self.database.is_fullscreen() {
            self.database.close_fullscreen(cx);
            cx.notify();
        }
    }

    pub(super) fn toggle_database_fullscreen(
        &mut self,
        pane: Entity<DatabasePane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.database.is_fullscreen_pane(&pane) {
            self.database.close_fullscreen(cx);
        } else {
            self.close_image_lightbox(window, cx);
            self.close_table_lightbox(window, cx);
            self.database.close_fullscreen(cx);
            pane.update(cx, |p, cx| {
                p.set_fullscreen(true, cx);
                p.focus(window, cx);
            });
            self.database.fullscreen = Some(pane);
        }
        cx.notify();
    }

    pub(super) fn render_database_fullscreen(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pane = self.database.fullscreen.clone()?;
        let palette = crate::theme::palette();
        let backdrop = if palette.is_dark() {
            rgba(0x09090bcc)
        } else {
            rgba(0x18181bb3)
        };
        let card = div()
            .id("db-fullscreen-card")
            .size_full()
            .overflow_hidden()
            .rounded(crate::ui::RADIUS.dialog)
            .bg(crate::theme::color(palette.surface))
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(pane);

        Some(
            div()
                .id("db-fullscreen-stage")
                .occlude()
                .absolute()
                .inset_0()
                .overflow_hidden()
                .bg(backdrop)
                .px(px(28.))
                .py(px(24.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, _, cx| {
                        app.close_database_fullscreen(cx);
                    }),
                )
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(card)
                .into_any_element(),
        )
    }

    pub(super) fn reset_database_after_project_switch(&mut self, cx: &mut Context<Self>) {
        self.database.close_fullscreen(cx);
        self.database.dismiss();
        self.database.scope_key.clear();
        self.database.instant = None;
        self.database.invalidate_rows();
        self.database.scan_task = None;
        self.database.rows = Arc::default();
        self.database.schemas.clear();
        self.database.schemas_loaded = false;
        if self.documents.has_base_panes() {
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
            DatabaseEvent::SchemaChanged(schema) => self.upsert_project_property_schema(schema.clone(), cx),
            DatabaseEvent::BaseJsonChanged(next_text) => {
                if let Some(file) = source_file
                    && source_pane.is_some_and(|pane| pane.read(cx).is_current_draft(next_text))
                {
                    self.edit_base_document(file, next_text.clone(), cx);
                }
            }
            DatabaseEvent::InstantDocumentChanged { scope_key, json } => {
                if let Some(project) = self.projects.directory()
                    && let Err(error) = store::save_instant_view(&project.root_path(), scope_key, json)
                {
                    self.report(error, cx);
                }
            }
            DatabaseEvent::SaveInstantAsBase {
                suggested_name,
                folder,
                json: Ok(json),
            } => {
                if let Err(error) =
                    self.save_instant_database_as_file(suggested_name, folder.as_deref(), json, window, cx)
                {
                    self.report(error, cx);
                }
            }
            DatabaseEvent::SaveInstantAsBase { json: Err(error), .. } => self.report(error, cx),
            DatabaseEvent::SetProperty { path, key, value } => {
                if let Err(error) = self.apply_database_property_changes(path, &[(key, value.clone())], cx) {
                    self.report(error, cx);
                }
            }
            DatabaseEvent::UpdateTags { path, next_tags } => {
                if let Err(error) = self.apply_database_tags_write(path, next_tags, cx) {
                    self.report(crate::i18n::tags::err_save_tags(&error), cx);
                }
            }
            DatabaseEvent::BatchUpdateTag {
                paths,
                tag_id,
                add,
            } => {
                self.change_tags(
                    crate::tags::Change::Assign {
                        tag: tag_id,
                        paths,
                        add: *add,
                    },
                    cx,
                );
            }
            DatabaseEvent::CreateTag { paths, name, color } => {
                self.change_tags(
                    crate::tags::Change::Create {
                        name,
                        paths,
                        color: *color,
                    },
                    cx,
                );
            }
            DatabaseEvent::RenameTag { tag_id, name } => {
                self.change_tags(
                    crate::tags::Change::Rename {
                        tag: tag_id,
                        name,
                    },
                    cx,
                );
            }
            DatabaseEvent::SetTagColor { tag_id, color } => {
                self.change_tags(
                    crate::tags::Change::Color {
                        tag: tag_id,
                        color: *color,
                    },
                    cx,
                );
            }
            DatabaseEvent::DeleteTag { tag_id, name } => {
                self.delete_tag(tag_id.clone(), name.clone(), cx);
            }
            DatabaseEvent::OpenDocument {
                path,
                in_reading_pane,
            } => {
                self.database.close_fullscreen(cx);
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
                if self.projects.directory().is_some() {
                    self.delete_files(paths.clone(), window, cx);
                } else {
                    self.report(crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(), cx);
                }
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
                self.database.invalidate_rows();
                self.refresh_database_data(cx);
            }
            DatabaseEvent::SyncPdfMetadata => {
                self.sync_pdf_metadata_to_database(None, cx);
            }
            DatabaseEvent::ToggleFullscreen => {
                if let Some(pane) = source_pane.cloned() {
                    self.toggle_database_fullscreen(pane, window, cx);
                }
            }
            DatabaseEvent::Focus => {
                self.documents.clear_reading_focus();
            }
        }
        cx.notify();
    }

    /// Read embedded PDF `/Info` metadata (`Title`, `Author`, `Subject`, `Keywords`) into
    /// empty custom database properties without modifying any PDF file on disk.
    pub(super) fn sync_pdf_metadata_to_database(
        &mut self,
        only_paths: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.directory() else {
            self.report(crate::i18n::workspace::ERR_SELECT_PROJECT_FOLDER.get(), cx);
            return;
        };
        let root = project.root_path();
        let db_path = storage::project_metadata_path(&root);
        let target_set: Option<BTreeSet<String>> = only_paths.map(|paths| {
            paths
                .into_iter()
                .map(|p| p.replace('\\', "/"))
                .collect()
        });

        // Snapshot existing non-empty property keys per PDF so manual edits are never overwritten.
        let existing_by_path: BTreeMap<String, BTreeSet<String>> = self
            .database
            .rows
            .iter()
            .filter(|row| row.kind == FileKind::Pdf)
            .map(|row| {
                let populated: BTreeSet<String> = row
                    .properties
                    .iter()
                    .filter(|(_, val)| !val.is_empty())
                    .map(|(k, _)| k.clone())
                    .collect();
                (row.path.replace('\\', "/"), populated)
            })
            .collect();

        let pdf_rel_paths: Vec<String> = if let Some(filter) = target_set {
            filter.into_iter().collect()
        } else {
            self.database
                .rows
                .iter()
                .filter(|row| row.kind == FileKind::Pdf)
                .map(|row| row.path.replace('\\', "/"))
                .collect()
        };
        if pdf_rel_paths.is_empty() {
            self.report(crate::i18n::media::PDF_DB_SYNC_EMPTY.get(), cx);
            return;
        }

        let existing_schemas: BTreeSet<String> = self
            .database
            .schemas
            .iter()
            .map(|s| s.key.clone())
            .collect();

        let task: Task<Result<(usize, usize, Vec<PropertySchema>), String>> =
            cx.background_executor().spawn(async move {
                let mut updated_pdfs = 0usize;
                let mut updated_fields = 0usize;
                let mut added_keys = BTreeSet::new();

                for rel in pdf_rel_paths {
                    let full = root.join(&rel);
                    let Ok(bytes) = fs::read(&full) else {
                        continue;
                    };
                    let Ok(info) = folio_pdf::ops::inspect_info(&bytes, None) else {
                        continue;
                    };
                    let populated = existing_by_path.get(&rel);
                    let candidates = [
                        ("title", info.metadata.title.trim()),
                        ("author", info.metadata.author.trim()),
                        ("subject", info.metadata.subject.trim()),
                        ("keywords", info.metadata.keywords.trim()),
                    ];
                    let mut changes: Vec<(&str, CellValue)> = Vec::new();
                    for (key, value) in candidates {
                        if value.is_empty() {
                            continue;
                        }
                        if populated.is_some_and(|set| set.contains(key)) {
                            continue;
                        }
                        changes.push((key, CellValue::Text(value.to_owned())));
                        if !existing_schemas.contains(key) {
                            added_keys.insert(key.to_owned());
                        }
                    }
                    if changes.is_empty() {
                        continue;
                    }
                    store::set_non_md_properties(&db_path, &rel, &changes)?;
                    updated_pdfs += 1;
                    updated_fields += changes.len();
                }

                let new_schemas: Vec<PropertySchema> = added_keys
                    .into_iter()
                    .map(|key| PropertySchema::new(key, folio_properties::PropertyType::Text))
                    .collect();
                if !new_schemas.is_empty() {
                    store::upsert_project_schemas(&root, &new_schemas)?;
                }
                Ok((updated_pdfs, updated_fields, new_schemas))
            });

        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |app, cx| match result {
                Ok((0, _, _)) => {
                    app.report(crate::i18n::media::PDF_DB_SYNC_EMPTY.get(), cx);
                }
                Ok((pdfs, fields, new_schemas)) => {
                    for schema in new_schemas {
                        if !app.database.schemas.iter().any(|s| s.key == schema.key) {
                            app.database.schemas.push(schema);
                        }
                    }
                    app.database.invalidate_rows();
                    app.refresh_database_data(cx);
                    app.report(crate::i18n::media::pdf_db_synced_summary(pdfs, fields), cx);
                }
                Err(error) => {
                    app.report(error, cx);
                }
            });
        })
        .detach();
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
        let root = project.root_path();
        let file = files::create_unique_base_in(&root, folder, suggested_name, json)?;
        self.tree.insert_file(file.clone());
        self.documents.record_local_tree_path(&root.join(&file.path));
        self.expand_ancestors(&file.path);
        self.database.dismiss();
        self.mark_database_dirty(cx);
        self.schedule_rag_sync();
        self.open_file(&file, window, cx)
    }

    pub(in crate::workspace) fn apply_database_property_changes(
        &mut self,
        path: &str,
        changes: &[(&str, CellValue)],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if changes.is_empty() {
            return Ok(());
        }
        let rel_path = path.replace('\\', "/");
        let root = self
            .projects
            .directory()
            .map(crate::model::Project::root_path);

        if files::is_markdown(&rel_path) {
            let update = |text: &str| {
                let mut next = None;
                for (key, value) in changes {
                    let current = next.as_deref().unwrap_or(text);
                    let changed = match value.to_frontmatter() {
                        Some(fm) => set_property_in_markdown(current, key, &fm),
                        None => remove_property_in_markdown(current, key),
                    };
                    if changed.is_some() {
                        next = changed;
                    }
                }
                next
            };
            let open = self
                .documents
                .open_key_for_row(&rel_path)
                .map(str::to_owned);
            if let Some(key) = open {
                let buffer = self.documents.open_buffer(&key).expect("open document was just selected");
                if buffer.is_deleted() || buffer.conflict().is_some() {
                    return Err(crate::i18n::tags::ERR_ANN_DOC_CONFLICT.get().to_owned());
                }
                if let Some(next_text) = update(buffer.text()) {
                    self.edit_markdown_draft(&key, next_text, cx);
                } else {
                    return Ok(());
                }
            } else {
                let disk = self
                    .read_workspace_document(&rel_path)
                    .map_err(|e| e.to_string())?;
                if let Some(next_text) = update(&disk.text) {
                    let saved = self
                        .save_workspace_document(&rel_path, &next_text, &disk.revision)
                        .map_err(|e| e.to_string())?;
                    if saved.is_err() {
                        return Err(crate::i18n::tags::ERR_ANN_DISK_CHANGED.get().to_owned());
                    }
                } else {
                    return Ok(());
                }
            }
        } else {
            let (full, db_path) = if let Some(root) = &root {
                (files::project_path(root, &rel_path).map_err(|e| e.to_string())?, storage::project_metadata_path(root))
            } else {
                (PathBuf::from(&rel_path), storage::loose_metadata_path().map_err(|e| e.to_string())?)
            };
            if !full.is_file() {
                return Err(crate::i18n::workspace::err_file_not_found(&full));
            }
            store::set_non_md_properties(&db_path, &rel_path, changes)?;
            self.documents.keep_document(&rel_path);
        }

        self.mark_database_file_dirty(&rel_path, cx);
        Ok(())
    }

    pub(in crate::workspace) fn apply_database_tags_write(
        &mut self,
        path: &str,
        next_tags: &[String],
        cx: &mut Context<Self>,
    ) -> crate::tags::Result<()> {
        if let Some(snapshot) = self.tag_store()?.sync_file_tags(path, next_tags)? {
            self.publish_tag_edit(snapshot, &[path.to_owned()], cx);
        }
        Ok(())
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
        let root = project.root_path();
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
        let raw_ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        let trimmed_title = title.trim();
        let sanitize = |s: &str| -> String {
            s.trim()
                .chars()
                .map(|ch| if ch == '/' || ch == '\\' || "<>:\"|?*".contains(ch) { '_' } else { ch })
                .collect()
        };
        let clean_ext = if raw_ext.is_empty() {
            "md".to_owned()
        } else {
            raw_ext
        };
        let suffix = format!(".{clean_ext}");
        let without_ext = if trimmed_title.len() > suffix.len()
            && trimmed_title
                .get(trimmed_title.len() - suffix.len()..)
                .is_some_and(|tail| tail.eq_ignore_ascii_case(&suffix))
        {
            &trimmed_title[..trimmed_title.len() - suffix.len()]
        } else {
            trimmed_title
        };
        let clean_title = sanitize(without_ext);
        let stem = if clean_title.is_empty() {
            "Untitled".to_owned()
        } else {
            clean_title
        };
        let folder = normalized_folder.as_deref();
        let make_name = |n| match n {
            None => format!("{stem}.{clean_ext}"),
            Some(num) => format!("{stem} {num}.{clean_ext}"),
        };
        let file = match clean_ext.as_str() {
            "canvas" => super::documents::create_canvas_in(&root, folder, make_name)?,
            "base" => super::documents::create_base_in(&root, folder, make_name)?,
            _ => files::create_untitled_in(&root, folder, make_name)?,
        };
        if clean_ext == "md" {
            let display_title = title_from_rel_path(&file.path);
            let content = build_new_markdown_with_frontmatter(&display_title, properties);
            fs::write(files::project_path(&root, &file.path)?, content)?;
        }
        let full = root.join(&file.path);
        self.tree.insert_file(file.clone());
        if let Some(dir) = normalized_folder.as_deref() {
            self.documents.record_local_folder(&root, dir);
        }
        self.documents.record_local_tree_path(&full);
        self.documents.record_local_write(&full);
        self.expand_ancestors(&file.path);
        self.mark_graph_dirty(cx);
        self.mark_database_dirty(cx);
        if files::is_tex(Path::new(&file.path)) {
            self.build.invalidate_compile_target();
        }
        self.schedule_rag_sync();
        if clean_ext != "md" && !properties.is_empty() {
            let changes: Vec<_> = properties.iter()
                .map(|(key, value)| (key.as_str(), CellValue::from_frontmatter(value)))
                .collect();
            store::set_non_md_properties(&storage::project_metadata_path(&root), &file.path, &changes)
                .map_err(io::Error::other)?;
        }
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
        let db = match self.projects.directory() {
            Some(project) => Ok(storage::project_metadata_path(&project.root_path())),
            None => storage::loose_metadata_path().map_err(|error| error.to_string()),
        };
        if let Err(error) = db.and_then(|db| store::relocate_paths(&db, moves, is_folder)) {
            self.report(error, cx);
        }
        self.mark_database_dirty(cx);
    }

}
