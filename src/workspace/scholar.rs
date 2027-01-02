//! Workspace coordination for the Scholar Search workbench tab and paper PDF / LaTeX imports.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use folio_properties::CellValue;
use folio_scholar::{
    LatexDownloadOutcome, LatexSourceStatus, Paper, ScholarService, download_latex_source,
    download_pdf,
};
use gpui_kit::*;

use super::Workspace;
use crate::{
    database::store as db_store,
    files::{self, FileKind, ProjectFile},
    i18n::scholar as s,
    model::ScholarSettings,
    scholar::{ScholarPane, ScholarPaneEvent},
    storage,
};

pub(super) struct ScholarView {
    service: Option<Arc<ScholarService>>,
    pane: Option<Entity<ScholarPane>>,
    open: bool,
    imported_gen: u64,
    imported_task: Task<()>,
}

impl Default for ScholarView {
    fn default() -> Self {
        Self {
            service: None,
            pane: None,
            open: false,
            imported_gen: 0,
            imported_task: Task::ready(()),
        }
    }
}

impl ScholarView {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) {
        self.open = false;
        self.imported_task = Task::ready(());
    }

    pub(super) fn render(&self) -> AnyElement {
        match &self.pane {
            Some(pane) => pane.clone().into_any_element(),
            None => div().size_full().into_any_element(),
        }
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        if let Some(pane) = &self.pane {
            pane.update(cx, |pane, cx| pane.refresh_locale(window, cx));
        }
    }

    pub(super) fn apply_settings(
        &self,
        settings: &ScholarSettings,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(svc) = &self.service {
            let key = (!settings.s2_api_key.trim().is_empty())
                .then(|| settings.s2_api_key.clone());
            svc.set_s2_api_key(key);
        }
        if let Some(pane) = &self.pane {
            pane.update(cx, |pane, cx| pane.apply_settings(settings, window, cx));
        }
    }
}

impl Workspace {
    pub(super) fn ensure_scholar_service(&mut self) -> Result<Arc<ScholarService>, String> {
        if let Some(svc) = &self.scholar.service {
            return Ok(Arc::clone(svc));
        }
        let path = storage::scholar_db_path().map_err(|e| e.to_string())?;
        let key = (!self.settings.scholar.s2_api_key.trim().is_empty())
            .then(|| self.settings.scholar.s2_api_key.clone());
        let svc = Arc::new(ScholarService::open(path, key)?);
        self.scholar.service = Some(Arc::clone(&svc));
        Ok(svc)
    }

    fn ensure_scholar_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ScholarPane> {
        if let Some(pane) = &self.scholar.pane {
            return pane.clone();
        }
        let shared_service = self.ensure_scholar_service().ok();
        let settings = self.settings.scholar.clone();
        let pane = cx.new(|cx| ScholarPane::new(&settings, shared_service, window, cx));
        cx.subscribe_in(&pane, window, |app, _, event: &ScholarPaneEvent, window, cx| {
            app.handle_scholar_event(event, window, cx);
        })
        .detach();
        self.scholar.pane = Some(pane.clone());
        self.sync_scholar_project_bibs(cx);
        pane
    }

    pub(super) fn open_scholar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trash.dismiss();
        self.cards.dismiss();
        self.graph.dismiss();
        self.database.dismiss();
        let pane = self.ensure_scholar_pane(window, cx);
        self.scholar.open = true;
        self.sync_scholar_project_bibs(cx);
        self.refresh_scholar_imported_map(cx);
        pane.update(cx, |pane, cx| pane.focus_search(window, cx));
        cx.notify();
    }

    pub(super) fn open_scholar_with_query(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_scholar(window, cx);
        if let Some(pane) = &self.scholar.pane {
            pane.update(cx, |pane, cx| pane.search_for(query, window, cx));
        }
    }

    pub(super) fn close_scholar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.scholar.open {
            return;
        }
        self.scholar.dismiss();
        if self.promote_first_reading_pane_if_tabs_empty(true, window, cx) {
            if let Err(error) = self.remember_session() {
                self.report(error, cx);
            }
        } else {
            self.focus_active_or_workspace(window, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_scholar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scholar.open {
            self.close_scholar(window, cx);
        } else {
            self.open_scholar(window, cx);
        }
    }

    /// Scan current project custom properties / folder names so Scholar cards reflect
    /// papers already imported into the active space. Defers work while Scholar is closed
    /// and runs SQLite + regex work off the GPUI UI thread when open.
    pub(super) fn sync_scholar_project_bibs(&self, cx: &mut Context<Self>) {
        let Some(pane) = &self.scholar.pane else {
            return;
        };
        let has_project = self.projects.directory().is_some();
        let bibs = if has_project {
            self.project_bib_files()
        } else {
            Vec::new()
        };
        let preferred = self.latex.last_bib_target.clone();
        pane.update(cx, |pane, cx| {
            pane.set_project_bib_context(has_project, bibs, preferred, cx);
        });
    }

    pub(super) fn refresh_scholar_imported_map(&mut self, cx: &mut Context<Self>) {
        self.sync_scholar_project_bibs(cx);
        self.scholar.imported_gen = self.scholar.imported_gen.wrapping_add(1);
        let seq = self.scholar.imported_gen;
        let Some(pane) = &self.scholar.pane else { return };
        pane.update(cx, |pane, cx| pane.set_imported_maps(HashMap::new(), HashMap::new(), cx));
        if !self.scholar.open {
            return;
        }

        let project_root = self.projects.directory().map(|project| project.root_path());
        let db_path = self.metadata_db_path().filter(|p| p.exists());
        // Deduplicate `.tex` parent folders before sending to background so we only run
        // arXiv-ID matching once per folder instead of once per `.tex` file.
        let mut seen_dirs: HashSet<String> = HashSet::new();
        let mut tex_dir_samples: Vec<(String, String)> = Vec::new();
        for file in self.tree.files() {
            if files::is_tex(Path::new(&file.path))
                && let Some(parent) = Path::new(&file.path).parent()
                && let Some(parent_name) = parent.file_name().and_then(|n| n.to_str())
                && seen_dirs.insert(parent.to_string_lossy().into_owned())
            {
                tex_dir_samples.push((parent_name.to_owned(), file.path.clone()));
            }
        }

        self.scholar.imported_task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    collect_scholar_imported_maps(
                        project_root.as_deref(),
                        db_path.as_deref(),
                        &tex_dir_samples,
                    )
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.scholar.imported_gen != seq {
                    return;
                }
                let (pdfs, latex) = match result {
                    Ok(maps) => maps,
                    Err(err) => return app.report(err, cx),
                };
                if let Some(pane) = &app.scholar.pane {
                    pane.update(cx, |pane, cx| pane.set_imported_maps(pdfs, latex, cx));
                }
            });
        });
    }

    fn handle_scholar_event(
        &mut self,
        event: &ScholarPaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ScholarPaneEvent::ImportPdf { paper, custom_dir } => {
                self.start_scholar_pdf_import(Arc::clone(paper), *custom_dir, window, cx);
            }
            ScholarPaneEvent::ImportLatex {
                paper,
                as_new_project,
                custom_dir,
            } => {
                self.start_scholar_latex_import(
                    Arc::clone(paper),
                    *as_new_project,
                    *custom_dir,
                    window,
                    cx,
                );
            }
            ScholarPaneEvent::OpenImportedFile { rel_path, split } => {
                let full = self.document_path(rel_path);
                if !full.is_file() {
                    self.report(crate::i18n::workspace::err_file_not_found(&full), cx);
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
            ScholarPaneEvent::WriteBibtexToProject {
                paper,
                bibtex,
                target_bib,
            } => {
                match self.write_bibtex_to_project(
                    target_bib.clone(),
                    bibtex,
                    paper.doi.as_deref(),
                    paper.arxiv_id.as_deref(),
                    &paper.title,
                    window,
                    cx,
                ) {
                    Ok(outcome) => {
                        if let Some(pane) = &self.scholar.pane {
                            pane.update(cx, |pane, cx| {
                                pane.notify_bib_write_result(
                                    paper.paper_key.clone(),
                                    outcome.key.clone(),
                                    outcome.path.clone(),
                                    outcome.already_exists,
                                    outcome.created_file,
                                    cx,
                                );
                            });
                        }
                    }
                    Err(err) => self.report(err, cx),
                }
            }
            ScholarPaneEvent::OpenApiSettings => {
                self.open_preferences(true, window, cx);
            }
        }
    }

    fn resolve_default_import_dir(&self) -> Option<PathBuf> {
        let project = self.projects.directory()?;
        let subdir = self
            .settings
            .scholar
            .default_import_dir
            .trim()
            .replace('\\', "/")
            .trim_matches('/')
            .to_owned();
        if subdir.is_empty() {
            Some(project.root_path())
        } else {
            Some(project.root_path().join(subdir))
        }
    }

    fn start_scholar_pdf_import(
        &mut self,
        paper: Arc<Paper>,
        custom_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if custom_dir || self.projects.directory().is_none() {
            let dialog = rfd::AsyncFileDialog::new()
                .set_parent(window)
                .set_title(s::BTN_IMPORT_PDF_TO.get());
            self.dialogs.set_native_open(true);
            cx.spawn_in(window, async move |this, cx| {
                let picked = dialog.pick_folder().await;
                let _ = this.update_in(cx, |app, window, cx| {
                    app.dialogs.set_native_open(false);
                    if let Some(folder) = picked {
                        app.run_scholar_pdf_download(paper, folder.path().to_path_buf(), window, cx);
                    }
                });
            })
            .detach();
        } else if let Some(dest) = self.resolve_default_import_dir() {
            self.run_scholar_pdf_download(paper, dest, window, cx);
        }
    }

    fn run_scholar_pdf_download(
        &mut self,
        paper: Arc<Paper>,
        dest_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paper_key = paper.paper_key.clone();
        let root = self.canonical_project_root();
        let transport = match self.ensure_scholar_service() {
            Ok(svc) => svc.transport(),
            Err(err) => {
                self.report(err, cx);
                return;
            }
        };

        if let Some(pane) = &self.scholar.pane {
            pane.update(cx, |pane, cx| pane.mark_download_busy(&paper_key, true, cx));
        }

        cx.spawn_in(window, async move |this, cx| {
            let paper_bg = Arc::clone(&paper);
            let dest_bg = dest_dir.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move { download_pdf(transport.as_ref(), &paper_bg, &dest_bg) })
                .await;

            let _ = this.update_in(cx, |app, window, cx| match outcome {
                Ok(downloaded) => {
                    if root != app.canonical_project_root() {
                        if let Some(pane) = &app.scholar.pane {
                            pane.update(cx, |pane, cx| pane.mark_download_busy(&paper_key, false, cx));
                        }
                        app.report(s::imported_pdf_notice(&downloaded.path.to_string_lossy()), cx);
                    } else if let Some(rel) = app.project_relative_path(&downloaded.path) {
                        if let Err(err) = app.register_imported_pdf_in_project(&paper, &rel, &downloaded.path, cx) {
                            if let Some(pane) = &app.scholar.pane {
                                pane.update(cx, |pane, cx| pane.mark_download_busy(&paper_key, false, cx));
                            }
                            app.report(s::registration_failed(&rel, &err), cx);
                            return;
                        }
                        if let Some(pane) = &app.scholar.pane {
                            pane.update(cx, |pane, cx| {
                                pane.mark_pdf_imported(paper_key.clone(), rel.clone(), cx);
                            });
                        }
                        app.report(s::imported_pdf_notice(&rel), cx);
                    } else {
                        if let Some(pane) = &app.scholar.pane {
                            pane.update(cx, |pane, cx| {
                                pane.mark_download_busy(&paper_key, false, cx);
                            });
                        }
                        app.report(
                            s::imported_pdf_notice(&downloaded.path.to_string_lossy()),
                            cx,
                        );
                        if let Err(err) = app.open_path(&downloaded.path, window, cx) {
                            app.report(err, cx);
                        }
                    }
                }
                Err(err) => {
                    if let Some(pane) = &app.scholar.pane {
                        pane.update(cx, |pane, cx| {
                            pane.mark_download_busy(&paper_key, false, cx);
                        });
                    }
                    app.report(err, cx);
                }
            });
        })
        .detach();
    }

    fn start_scholar_latex_import(
        &mut self,
        paper: Arc<Paper>,
        as_new_project: bool,
        custom_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if as_new_project || custom_dir || self.projects.directory().is_none() {
            let title = if as_new_project {
                s::BTN_IMPORT_LATEX_PROJECT.get()
            } else {
                s::BTN_IMPORT_LATEX_TO.get()
            };
            let dialog = rfd::AsyncFileDialog::new()
                .set_parent(window)
                .set_title(title);
            self.dialogs.set_native_open(true);
            cx.spawn_in(window, async move |this, cx| {
                let picked = dialog.pick_folder().await;
                let _ = this.update_in(cx, |app, window, cx| {
                    app.dialogs.set_native_open(false);
                    if let Some(folder) = picked {
                        app.run_scholar_latex_download(
                            paper,
                            folder.path().to_path_buf(),
                            as_new_project,
                            window,
                            cx,
                        );
                    }
                });
            })
            .detach();
        } else if let Some(dest) = self.resolve_default_import_dir() {
            self.run_scholar_latex_download(paper, dest, false, window, cx);
        }
    }

    fn run_scholar_latex_download(
        &mut self,
        paper: Arc<Paper>,
        dest_parent: PathBuf,
        as_new_project: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paper_key = paper.paper_key.clone();
        let root = self.canonical_project_root();
        let service = match self.ensure_scholar_service() {
            Ok(svc) => svc,
            Err(err) => {
                self.report(err, cx);
                return;
            }
        };

        if let Some(pane) = &self.scholar.pane {
            pane.update(cx, |pane, cx| pane.mark_download_busy(&paper_key, true, cx));
        }

        cx.spawn_in(window, async move |this, cx| {
            let paper_bg = Arc::clone(&paper);
            let dest_bg = dest_parent.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let result = download_latex_source(service.transport().as_ref(), &paper_bg, &dest_bg)?;
                    if result == LatexDownloadOutcome::PdfOnly {
                        service.set_latex_source_status(&paper_bg.paper_key, LatexSourceStatus::PdfOnly)?;
                    }
                    Ok::<_, String>(result)
                })
                .await;

            let _ = this.update_in(cx, |app, window, cx| match outcome {
                Ok(LatexDownloadOutcome::PdfOnly) => {
                    if let Some(pane) = &app.scholar.pane {
                        pane.update(cx, |pane, cx| pane.mark_latex_pdf_only(&paper_key, cx));
                    }
                    app.report(s::PDF_ONLY_NOTICE.get(), cx);
                }
                Ok(LatexDownloadOutcome::Extracted {
                    dir,
                    main_tex,
                    file_count,
                }) => {
                    if root != app.canonical_project_root() {
                        if let Some(pane) = &app.scholar.pane {
                            pane.update(cx, |pane, cx| pane.mark_download_busy(&paper_key, false, cx));
                        }
                        app.report(s::imported_latex_notice(&dir.to_string_lossy(), file_count), cx);
                    } else if as_new_project {
                        if let Some(pane) = &app.scholar.pane {
                            pane.update(cx, |pane, cx| {
                                pane.mark_download_busy(&paper_key, false, cx);
                            });
                        }
                        app.add_folder(&dir, window, cx);
                        if let Some(main) = main_tex
                            && let Some(rel) = app.project_relative_path(&main)
                        {
                            let file = ProjectFile {
                                kind: FileKind::for_open_path(&main),
                                path: rel,
                            };
                            let _ = app.open_file(&file, window, cx);
                        }
                        app.report(
                            s::imported_latex_notice(&dir.to_string_lossy(), file_count),
                            cx,
                        );
                    } else if let Some(rel_dir) = app.project_relative_path(&dir) {
                        let main_rel = match app.register_imported_latex_in_project(
                            &paper_key,
                            &rel_dir,
                            main_tex.as_deref(),
                            cx,
                        ) {
                            Ok(main_rel) => main_rel,
                            Err((rel, err)) => {
                                if let Some(pane) = &app.scholar.pane {
                                    pane.update(cx, |pane, cx| {
                                        pane.mark_download_busy(&paper_key, false, cx)
                                    });
                                }
                                app.report(s::registration_failed(&rel, &err), cx);
                                return;
                            }
                        };
                        if let Some(pane) = &app.scholar.pane {
                            pane.update(cx, |pane, cx| {
                                pane.mark_latex_imported(paper_key.clone(), main_rel.clone(), cx);
                            });
                        }
                        app.report(s::imported_latex_notice(&rel_dir, file_count), cx);
                    } else {
                        if let Some(pane) = &app.scholar.pane {
                            pane.update(cx, |pane, cx| {
                                pane.mark_download_busy(&paper_key, false, cx);
                            });
                        }
                        app.report(
                            s::imported_latex_notice(&dir.to_string_lossy(), file_count),
                            cx,
                        );
                        if let Some(main) = main_tex {
                            let _ = app.open_path(&main, window, cx);
                        }
                    }
                }
                Err(err) => {
                    if let Some(pane) = &app.scholar.pane {
                        pane.update(cx, |pane, cx| {
                            pane.mark_download_busy(&paper_key, false, cx);
                        });
                    }
                    app.report(err, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn project_relative_path(&self, full: &Path) -> Option<String> {
        let root = self.canonical_project_root()?;
        let canonical = dunce::canonicalize(full).unwrap_or_else(|_| full.to_path_buf());
        let rel = canonical.strip_prefix(&root).ok()?;
        Some(rel.to_string_lossy().replace('\\', "/"))
    }

    pub(super) fn register_imported_latex_in_project(
        &mut self,
        paper_key: &str,
        rel_dir: &str,
        main_tex: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> Result<Option<String>, (String, String)> {
        if let Some(project) = self.projects.directory() {
            let root = project.root_path();
            let _ = self.tree.reload_watched_listing(&root);
        }
        self.expand_ancestors(rel_dir);
        let main_rel = main_tex.and_then(|p| self.project_relative_path(p));
        self.mark_graph_dirty(cx);
        self.mark_database_dirty(cx);
        let registration = if let (Some(rel), Some(main), Some(db)) = (&main_rel, main_tex, self.metadata_db_path()) {
            db_store::set_non_md_properties(
                &db,
                rel,
                main,
                &[("scholar_paper_key", CellValue::Text(paper_key.to_owned()))],
            )
            .map_err(|err| (rel.clone(), err))
        } else {
            Ok(())
        };
        self.refresh_scholar_imported_map(cx);
        self.refresh_latex_index(cx);
        registration.map(|()| main_rel)
    }

    pub(super) fn register_imported_pdf_in_project(
        &mut self,
        paper: &Paper,
        rel_path: &str,
        full_path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let project = self.projects.directory().unwrap();
        let root = project.root_path();
        let file = ProjectFile {
            kind: FileKind::for_open_path(full_path),
            path: rel_path.to_owned(),
        };
        self.tree.insert_file(file);
        if let Some((parent, _)) = rel_path.rsplit_once('/') {
            self.documents.record_local_folder(&root, parent);
        }
        self.documents.record_local_tree_path(full_path);
        self.documents.record_local_write(full_path);
        self.expand_ancestors(rel_path);

        // Enrich project database custom properties so the paper shows up with full metadata
        // in Folio's Project Database view.
        let registration = {
            let db_path = self.metadata_db_path().unwrap();
            let mut props: Vec<(&str, CellValue)> = vec![(
                "scholar_paper_key",
                CellValue::Text(paper.paper_key.clone()),
            )];
            if let Some(arxiv) = paper.arxiv_id.as_deref() {
                props.push(("arxiv_id", CellValue::Text(arxiv.to_owned())));
            }
            if let Some(doi) = paper.doi.as_deref() {
                props.push(("doi", CellValue::Text(doi.to_owned())));
            }
            if let Some(venue) = paper.display_venue() {
                props.push(("venue", CellValue::Text(venue.to_owned())));
            }
            if let Some(year) = paper.effective_year() {
                props.push(("year", CellValue::Number(year as f64)));
            }
            if let Some(cites) = paper.citation_count {
                props.push(("citations", CellValue::Number(cites as f64)));
            }
            if !paper.title.is_empty() {
                props.push(("paper_title", CellValue::Text(paper.title.clone())));
            }
            if !paper.authors.is_empty() {
                props.push(("paper_authors", CellValue::Text(paper.authors.join(", "))));
            }
            db_store::set_non_md_properties(&db_path, rel_path, full_path, &props)
        };

        self.mark_graph_dirty(cx);
        self.mark_database_dirty(cx);
        self.schedule_rag_sync();
        self.refresh_scholar_imported_map(cx);
        self.refresh_latex_index(cx);
        registration
    }
}

pub(super) fn collect_scholar_imported_maps(
    project_root: Option<&Path>,
    db_path: Option<&Path>,
    tex_dir_samples: &[(String, String)],
) -> Result<(HashMap<String, String>, HashMap<String, String>), String> {
    let mut pdfs: HashMap<String, String> = HashMap::new();
    let mut latex: HashMap<String, String> = HashMap::new();

    if let Some(db_path) = db_path {
        let rows = db_store::load_custom_properties_by_keys(
            db_path,
            project_root,
            &["scholar_paper_key", "arxiv_id"],
        )?;
        for (rel_path, props) in rows {
            if let Some(CellValue::Text(key)) = props.get("scholar_paper_key") {
                if files::is_pdf(Path::new(&rel_path)) {
                    pdfs.entry(key.clone()).or_insert_with(|| rel_path.clone());
                } else if files::is_tex(Path::new(&rel_path)) {
                    latex.entry(key.clone()).or_insert_with(|| rel_path.clone());
                }
            }
            if let Some(CellValue::Text(arxiv)) = props.get("arxiv_id") {
                if files::is_pdf(Path::new(&rel_path)) {
                    pdfs.entry(arxiv.clone()).or_insert(rel_path);
                } else if files::is_tex(Path::new(&rel_path)) {
                    latex.entry(arxiv.clone()).or_insert(rel_path);
                }
            }
        }
    }

    for (parent_name, tex_path) in tex_dir_samples {
        if let Some(id_part) = parent_name.split('-').next()
            && let Some(arxiv) = folio_scholar::normalize_arxiv_id(id_part)
            && project_root.is_some_and(|root| root.join(tex_path).is_file())
        {
            latex.entry(arxiv).or_insert_with(|| tex_path.clone());
        }
    }

    Ok((pdfs, latex))
}

#[cfg(test)]
mod tests {
    use super::collect_scholar_imported_maps;
    use crate::database::store as db_store;
    use folio_properties::CellValue;

    #[test]
    fn imported_map_drops_trashed_and_missing_pdfs_and_restores_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("papers")).unwrap();
        let pdf_abs = root.join("papers/vaswani2017.pdf");
        std::fs::write(&pdf_abs, b"%PDF-1.4\n").unwrap();
        let db_path = root.join("metadata.sqlite3");

        db_store::set_non_md_properties(
            &db_path,
            "papers/vaswani2017.pdf",
            &pdf_abs,
            &[
                ("scholar_paper_key", CellValue::Text("arxiv:1706.03762".into())),
                ("arxiv_id", CellValue::Text("1706.03762".into())),
            ],
        )
        .unwrap();

        let (pdfs, _) = collect_scholar_imported_maps(Some(root), Some(&db_path), &[]).unwrap();
        assert_eq!(pdfs.get("arxiv:1706.03762").map(String::as_str), Some("papers/vaswani2017.pdf"));
        assert_eq!(pdfs.get("1706.03762").map(String::as_str), Some("papers/vaswani2017.pdf"));

        // Moving to trash re-keys properties under `:trash/<id>` and removes the file from disk.
        db_store::trash_properties(&db_path, "papers/vaswani2017.pdf", "t1").unwrap();
        std::fs::remove_file(&pdf_abs).unwrap();
        let (pdfs, _) = collect_scholar_imported_maps(Some(root), Some(&db_path), &[]).unwrap();
        assert!(pdfs.is_empty());

        // Restoring from trash brings back both file and property.
        std::fs::write(&pdf_abs, b"%PDF-1.4\n").unwrap();
        db_store::restore_trashed_properties(&db_path, "t1", "papers/vaswani2017.pdf").unwrap();
        let (pdfs, _) = collect_scholar_imported_maps(Some(root), Some(&db_path), &[]).unwrap();
        assert_eq!(pdfs.get("arxiv:1706.03762").map(String::as_str), Some("papers/vaswani2017.pdf"));

        // External deletion without trashing properties must also drop the stale entry.
        std::fs::remove_file(&pdf_abs).unwrap();
        let (pdfs, _) = collect_scholar_imported_maps(Some(root), Some(&db_path), &[]).unwrap();
        assert!(pdfs.is_empty());
    }
}
