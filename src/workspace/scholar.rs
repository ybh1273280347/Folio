//! Workspace coordination for the Scholar Search workbench tab and paper PDF / LaTeX imports.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use folio_properties::CellValue;
use folio_scholar::{
    LatexDownloadOutcome, NativeHttpTransport, Paper, download_latex_source, download_pdf,
};
use gpui_kit::*;

use super::Workspace;
use crate::{
    database::store as db_store,
    files::{self, FileKind, ProjectFile},
    i18n::scholar as s,
    model::ScholarSettings,
    scholar::{ScholarPane, ScholarPaneEvent},
};

pub(super) struct ScholarView {
    pane: Entity<ScholarPane>,
    open: bool,
}

impl ScholarView {
    pub(super) fn new(
        settings: &ScholarSettings,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let pane = cx.new(|cx| ScholarPane::new(settings, window, cx));
        cx.subscribe_in(&pane, window, |app, _, event: &ScholarPaneEvent, window, cx| {
            app.handle_scholar_event(event, window, cx);
        })
        .detach();
        Self { pane, open: false }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) {
        self.open = false;
    }

    pub(super) fn render(&self) -> AnyElement {
        self.pane.clone().into_any_element()
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        self.pane
            .update(cx, |pane, cx| pane.refresh_locale(window, cx));
    }

    pub(super) fn apply_settings(
        &self,
        settings: &ScholarSettings,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.pane
            .update(cx, |pane, cx| pane.apply_settings(settings, window, cx));
    }
}

impl Workspace {
    pub(super) fn open_scholar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trash.dismiss();
        self.cards.dismiss();
        self.graph.dismiss();
        self.database.dismiss();
        self.scholar.open = true;
        self.refresh_scholar_imported_map(cx);
        self.scholar
            .pane
            .update(cx, |pane, cx| pane.focus_search(window, cx));
        cx.notify();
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
    /// papers already imported into the active space.
    pub(super) fn refresh_scholar_imported_map(&mut self, cx: &mut Context<Self>) {
        let mut pdfs: HashMap<String, String> = HashMap::new();
        let mut latex: HashMap<String, String> = HashMap::new();

        if let Some(db_path) = self.metadata_db_path()
            && db_path.exists()
            && let Some(rows) = db_store::load_all_custom_properties(&db_path)
        {
            for (rel_path, props) in rows {
                if let Some(CellValue::Text(key)) = props.get("scholar_paper_key") {
                    if files::is_pdf(Path::new(&rel_path)) {
                        pdfs.insert(key.clone(), rel_path.clone());
                    } else if files::is_tex(Path::new(&rel_path)) {
                        latex.insert(key.clone(), rel_path.clone());
                    }
                }
                if let Some(CellValue::Text(arxiv)) = props.get("arxiv_id")
                    && files::is_pdf(Path::new(&rel_path))
                {
                    pdfs.entry(arxiv.clone()).or_insert_with(|| rel_path.clone());
                }
            }
        }

        // Also detect already-imported LaTeX folders by arXiv ID prefix in the file tree.
        for file in self.tree.files() {
            if files::is_tex(Path::new(&file.path))
                && let Some(parent_name) = Path::new(&file.path)
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                && let Some(id_part) = parent_name.split('-').next()
                && let Some(arxiv) = folio_scholar::normalize_arxiv_id(id_part)
            {
                latex
                    .entry(format!("arxiv:{arxiv}"))
                    .or_insert_with(|| file.path.clone());
            }
        }

        self.scholar
            .pane
            .update(cx, |pane, cx| pane.set_imported_maps(pdfs, latex, cx));
    }

    fn handle_scholar_event(
        &mut self,
        event: &ScholarPaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ScholarPaneEvent::ImportPdf { paper, custom_dir } => {
                self.start_scholar_pdf_import(paper.clone(), *custom_dir, window, cx);
            }
            ScholarPaneEvent::ImportLatex {
                paper,
                as_new_project,
                custom_dir,
            } => {
                self.start_scholar_latex_import(
                    paper.clone(),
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
            ScholarPaneEvent::SaveSettings {
                s2_api_key,
                default_import_dir,
                snapshot_path,
            } => {
                self.settings.scholar.s2_api_key = s2_api_key.clone();
                self.settings.scholar.default_import_dir = default_import_dir.clone();
                self.settings.scholar.snapshot_path = snapshot_path.clone();
                self.persist_settings(cx);
            }
            ScholarPaneEvent::PickSnapshotFile => {
                let dialog = rfd::AsyncFileDialog::new()
                    .set_parent(window)
                    .set_title(s::SETTINGS_SNAPSHOT_LABEL.get())
                    .add_filter("arXiv JSONL Snapshot", &["json", "jsonl"]);
                self.dialogs.set_native_open(true);
                cx.spawn_in(window, async move |this, cx| {
                    let picked = dialog.pick_file().await;
                    let _ = this.update_in(cx, |app, _, cx| {
                        app.dialogs.set_native_open(false);
                        if let Some(file) = picked {
                            let path = file.path().to_path_buf();
                            app.scholar
                                .pane
                                .update(cx, |pane, cx| pane.start_snapshot_import(path, cx));
                        }
                    });
                })
                .detach();
            }
            ScholarPaneEvent::Notify(message) => {
                self.report(message, cx);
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
        paper: Paper,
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
        paper: Paper,
        dest_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paper_key = paper.paper_key.clone();
        let transport: Arc<dyn folio_scholar::HttpTransport> = self
            .scholar
            .pane
            .read(cx)
            .service()
            .map(|svc| svc.transport())
            .unwrap_or_else(|| Arc::new(NativeHttpTransport));

        self.scholar
            .pane
            .update(cx, |pane, cx| pane.mark_download_busy(&paper_key, true, cx));

        cx.spawn_in(window, async move |this, cx| {
            let paper_bg = paper.clone();
            let dest_bg = dest_dir.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move { download_pdf(transport.as_ref(), &paper_bg, &dest_bg) })
                .await;

            let _ = this.update_in(cx, |app, window, cx| match outcome {
                Ok(downloaded) => {
                    if let Some(rel) = app.project_relative_path(&downloaded.path) {
                        app.register_imported_pdf_in_project(&paper, &rel, &downloaded.path, cx);
                        app.scholar.pane.update(cx, |pane, cx| {
                            pane.mark_pdf_imported(paper_key.clone(), rel.clone(), cx);
                        });
                        app.report(s::imported_pdf_notice(&rel), cx);
                    } else {
                        app.scholar.pane.update(cx, |pane, cx| {
                            pane.mark_download_busy(&paper_key, false, cx);
                        });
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
                    app.scholar.pane.update(cx, |pane, cx| {
                        pane.mark_download_busy(&paper_key, false, cx);
                    });
                    app.report(err, cx);
                }
            });
        })
        .detach();
    }

    fn start_scholar_latex_import(
        &mut self,
        paper: Paper,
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
        paper: Paper,
        dest_parent: PathBuf,
        as_new_project: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paper_key = paper.paper_key.clone();
        let transport: Arc<dyn folio_scholar::HttpTransport> = self
            .scholar
            .pane
            .read(cx)
            .service()
            .map(|svc| svc.transport())
            .unwrap_or_else(|| Arc::new(NativeHttpTransport));

        self.scholar
            .pane
            .update(cx, |pane, cx| pane.mark_download_busy(&paper_key, true, cx));

        cx.spawn_in(window, async move |this, cx| {
            let paper_bg = paper.clone();
            let dest_bg = dest_parent.clone();
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    download_latex_source(transport.as_ref(), &paper_bg, &dest_bg)
                })
                .await;

            let _ = this.update_in(cx, |app, window, cx| match outcome {
                Ok(LatexDownloadOutcome::PdfOnly) => {
                    app.scholar
                        .pane
                        .update(cx, |pane, cx| pane.mark_latex_pdf_only(&paper_key, cx));
                    app.report(s::PDF_ONLY_NOTICE.get(), cx);
                }
                Ok(LatexDownloadOutcome::Extracted {
                    dir,
                    main_tex,
                    file_count,
                }) => {
                    if as_new_project {
                        app.scholar.pane.update(cx, |pane, cx| {
                            pane.mark_download_busy(&paper_key, false, cx);
                        });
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
                        if let Some(project) = app.projects.directory() {
                            let root = project.root_path();
                            let _ = app.tree.reload_watched_listing(&root);
                        }
                        app.expand_ancestors(&rel_dir);
                        let main_rel = main_tex
                            .as_deref()
                            .and_then(|p| app.project_relative_path(p));
                        app.mark_graph_dirty(cx);
                        app.mark_database_dirty(cx);
                        app.refresh_latex_index(cx);
                        app.scholar.pane.update(cx, |pane, cx| {
                            pane.mark_latex_imported(paper_key.clone(), main_rel.clone(), cx);
                        });
                        app.report(s::imported_latex_notice(&rel_dir, file_count), cx);
                    } else {
                        app.scholar.pane.update(cx, |pane, cx| {
                            pane.mark_download_busy(&paper_key, false, cx);
                        });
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
                    app.scholar.pane.update(cx, |pane, cx| {
                        pane.mark_download_busy(&paper_key, false, cx);
                    });
                    app.report(err, cx);
                }
            });
        })
        .detach();
    }

    fn project_relative_path(&self, full: &Path) -> Option<String> {
        let root = self.canonical_project_root()?;
        let canonical = dunce::canonicalize(full).unwrap_or_else(|_| full.to_path_buf());
        let rel = canonical.strip_prefix(&root).ok()?;
        Some(rel.to_string_lossy().replace('\\', "/"))
    }

    fn register_imported_pdf_in_project(
        &mut self,
        paper: &Paper,
        rel_path: &str,
        full_path: &Path,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.directory() else {
            return;
        };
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
        if let Some(db_path) = self.metadata_db_path() {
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
            let _ = db_store::set_non_md_properties(&db_path, rel_path, full_path, &props);
        }

        self.mark_graph_dirty(cx);
        self.mark_database_dirty(cx);
        self.schedule_rag_sync();
    }
}
