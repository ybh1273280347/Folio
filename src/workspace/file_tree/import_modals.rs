//! On-demand lightweight modals for importing materials from URLs and academic repositories.

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use folio_properties::CellValue;
use folio_scholar::{
    LatexDownloadOutcome, LatexSourceStatus, NativeHttpTransport, Paper, QueryIntent, SearchMode,
    SearchQuery, classify_query, download_latex_source, download_pdf, suggest_latex_dirname,
    suggest_pdf_filename,
};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};

use crate::{
    database::store as db_store,
    files::{self, FileKind, ProjectFile},
    i18n::{common as i18n_common, scholar as i18n_scholar, workspace as i18n_ws},
    ui::{FolioTooltipExt, RADIUS, SPACING, TextField},
    workspace::Workspace,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ImportModalKind {
    Url,
    Scholar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScholarImportFormat {
    Pdf,
    Latex,
}

pub(super) struct ImportModalState {
    open: bool,
    kind: Option<ImportModalKind>,
    presence: crate::ui::MotionPresence,
    target_folder: Option<String>,
    busy: bool,
    error: Option<String>,
    request_gen: u64,
    cancel: Arc<AtomicBool>,
    // URL import inputs
    url_input: Entity<InputState>,
    url_filename_input: Entity<InputState>,
    // Scholar import inputs & resolved state
    scholar_id_input: Entity<InputState>,
    scholar_lookup_busy: bool,
    scholar_non_exact_hint: bool,
    scholar_resolved_query: String,
    scholar_paper: Option<Arc<Paper>>,
    scholar_format: ScholarImportFormat,
    scholar_existing_pdf: Option<String>,
    scholar_existing_latex: Option<String>,
}

impl ImportModalState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let url_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_ws::IMPORT_URL_PLACEHOLDER.get())
        });
        let url_filename_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_ws::IMPORT_URL_FILENAME_PLACEHOLDER.get())
        });
        let scholar_id_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(i18n_ws::IMPORT_SCHOLAR_ID_PLACEHOLDER.get())
        });

        cx.subscribe_in(&url_input, window, |app, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    app.tree.import_modal.error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. }
                    if app.tree.import_modal.open
                        && app.tree.import_modal.kind == Some(ImportModalKind::Url) =>
                {
                    app.submit_url_import(window, cx);
                }
                _ => {}
            }
        })
        .detach();

        cx.subscribe_in(
            &url_filename_input,
            window,
            |app, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    app.tree.import_modal.error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. }
                    if app.tree.import_modal.open
                        && app.tree.import_modal.kind == Some(ImportModalKind::Url) =>
                {
                    app.submit_url_import(window, cx);
                }
                _ => {}
            },
        )
        .detach();

        cx.subscribe_in(
            &scholar_id_input,
            window,
            |app, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let current = input.read(cx).value().trim().to_owned();
                    let modal = &mut app.tree.import_modal;
                    modal.error = None;
                    modal.scholar_non_exact_hint = false;
                    if current != modal.scholar_resolved_query {
                        modal.clear_scholar_result();
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. }
                    if app.tree.import_modal.open
                        && app.tree.import_modal.kind == Some(ImportModalKind::Scholar) =>
                {
                    let current = input.read(cx).value().trim().to_owned();
                    let modal = &app.tree.import_modal;
                    if modal.scholar_paper.is_some()
                        && !current.is_empty()
                        && current == modal.scholar_resolved_query
                        && !modal.busy
                        && !modal.scholar_lookup_busy
                    {
                        app.submit_scholar_import(window, cx);
                    } else {
                        app.lookup_scholar_paper(window, cx);
                    }
                }
                _ => {}
            },
        )
        .detach();

        Self {
            open: false,
            kind: None,
            presence: crate::ui::MotionPresence::default(),
            target_folder: None,
            busy: false,
            error: None,
            request_gen: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            url_input,
            url_filename_input,
            scholar_id_input,
            scholar_lookup_busy: false,
            scholar_non_exact_hint: false,
            scholar_resolved_query: String::new(),
            scholar_paper: None,
            scholar_format: ScholarImportFormat::Pdf,
            scholar_existing_pdf: None,
            scholar_existing_latex: None,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) {
        if self.open {
            self.open = false;
            self.busy = false;
            self.scholar_lookup_busy = false;
            self.cancel.store(true, Ordering::Relaxed);
            self.request_gen = self.request_gen.wrapping_add(1);
        }
    }

    fn clear_scholar_result(&mut self) {
        self.scholar_resolved_query.clear();
        self.scholar_paper = None;
        self.scholar_existing_pdf = None;
        self.scholar_existing_latex = None;
        self.scholar_format = ScholarImportFormat::Pdf;
    }

    fn reset_for_open(&mut self, kind: ImportModalKind, folder: Option<String>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.request_gen = self.request_gen.wrapping_add(1);
        self.kind = Some(kind);
        self.open = true;
        self.target_folder = folder
            .map(|f| f.trim().trim_matches(['/', '\\']).replace('\\', "/"))
            .filter(|f| !f.is_empty());
        self.busy = false;
        self.scholar_lookup_busy = false;
        self.error = None;
        self.scholar_non_exact_hint = false;
        self.clear_scholar_result();
    }

    fn target_folder_label(&self) -> String {
        match self.target_folder.as_deref() {
            Some(dir) if !dir.is_empty() => dir.to_owned(),
            _ => i18n_ws::IMPORT_TARGET_ROOT.get().to_owned(),
        }
    }
}

impl Workspace {
    pub(in crate::workspace) fn open_url_import_modal(
        &mut self,
        folder: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let retry_folder = folder.clone();
        match self.ensure_creatable_workspace(window, cx, move |app, window, cx| {
            app.open_url_import_modal(retry_folder, window, cx);
        }) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                self.report(error, cx);
                return;
            }
        }
        self.tree
            .import_modal
            .reset_for_open(ImportModalKind::Url, folder);
        self.tree.import_modal.url_input.update(cx, |input, cx| {
            input.set_placeholder(i18n_ws::IMPORT_URL_PLACEHOLDER.get(), window, cx);
            input.set_value(String::new(), window, cx);
        });
        self.tree
            .import_modal
            .url_filename_input
            .update(cx, |input, cx| {
                input.set_placeholder(i18n_ws::IMPORT_URL_FILENAME_PLACEHOLDER.get(), window, cx);
                input.set_value(String::new(), window, cx);
            });
        let input = self.tree.import_modal.url_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |input, cx| input.focus(window, cx));
        });
        cx.notify();
    }

    pub(in crate::workspace) fn open_scholar_import_modal(
        &mut self,
        folder: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let retry_folder = folder.clone();
        match self.ensure_creatable_workspace(window, cx, move |app, window, cx| {
            app.open_scholar_import_modal(retry_folder, window, cx);
        }) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                self.report(error, cx);
                return;
            }
        }
        self.tree
            .import_modal
            .reset_for_open(ImportModalKind::Scholar, folder);
        self.tree
            .import_modal
            .scholar_id_input
            .update(cx, |input, cx| {
                input.set_placeholder(i18n_ws::IMPORT_SCHOLAR_ID_PLACEHOLDER.get(), window, cx);
                input.set_value(String::new(), window, cx);
            });
        let input = self.tree.import_modal.scholar_id_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |input, cx| input.focus(window, cx));
        });
        cx.notify();
    }

    fn submit_url_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree.import_modal.busy {
            return;
        }
        let raw_url = self
            .tree
            .import_modal
            .url_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if raw_url.is_empty() {
            self.tree.import_modal.error = Some(i18n_ws::ERR_IMPORT_URL_INVALID.get().to_owned());
            cx.notify();
            return;
        }
        let custom_name = self
            .tree
            .import_modal
            .url_filename_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let custom_name = (!custom_name.is_empty()).then_some(custom_name);
        let Some(project) = self.projects.directory() else {
            self.tree.import_modal.error =
                Some(i18n_ws::ERR_SELECT_PROJECT_FOLDER.get().to_owned());
            cx.notify();
            return;
        };
        let project_root = project.root_path();
        let canonical_root = self.canonical_project_root();
        let target_folder = self.tree.import_modal.target_folder.clone();
        let transport: Arc<dyn folio_scholar::HttpTransport> = self
            .ensure_scholar_service()
            .map(|svc| svc.transport())
            .unwrap_or_else(|_| Arc::new(NativeHttpTransport));

        self.tree.import_modal.busy = true;
        self.tree.import_modal.error = None;
        self.tree.import_modal.request_gen = self.tree.import_modal.request_gen.wrapping_add(1);
        let req_gen = self.tree.import_modal.request_gen;
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    files::download_url_to_project(
                        transport.as_ref(),
                        &raw_url,
                        &project_root,
                        target_folder.as_deref(),
                        custom_name.as_deref(),
                    )
                })
                .await;

            let _ = this.update_in(cx, |app, window, cx| {
                let same_gen = app.tree.import_modal.request_gen == req_gen;
                if same_gen {
                    app.tree.import_modal.busy = false;
                }
                match outcome {
                    Ok(imported) => {
                        if canonical_root != app.canonical_project_root() {
                            if same_gen {
                                app.tree.import_modal.open = false;
                            }
                            app.report(
                                i18n_ws::report_imported_url(
                                    &imported.full_path.to_string_lossy(),
                                ),
                                cx,
                            );
                            cx.notify();
                            return;
                        }
                        app.trash.dismiss();
                        app.tree.insert_file(imported.file.clone());
                        if let Some((parent, _)) = imported.file.path.rsplit_once('/')
                            && let Some(project) = app.projects.directory()
                        {
                            app.documents
                                .record_local_folder(&project.root_path(), parent);
                        }
                        app.documents.record_local_tree_path(&imported.full_path);
                        app.documents.record_local_write(&imported.full_path);
                        app.expand_ancestors(&imported.file.path);
                        if files::is_card_markdown_path(&imported.file.path) {
                            app.mark_cards_dirty(cx);
                        }
                        app.mark_graph_dirty(cx);
                        app.mark_database_dirty(cx);
                        if files::is_tex(Path::new(&imported.file.path)) {
                            app.build.invalidate_compile_target();
                        }
                        app.schedule_rag_sync();
                        app.tree.focused_file = Some(imported.file.path.clone());
                        app.tree.focused_folder = None;
                        app.tree.selected_files.clear();
                        app.tree.selected_files.insert(imported.file.path.clone());
                        if same_gen {
                            app.tree.import_modal.open = false;
                        }
                        if let Err(err) = app.open_file(&imported.file, window, cx) {
                            app.report(err, cx);
                        }
                        app.report(i18n_ws::report_imported_url(&imported.file.path), cx);
                        cx.notify();
                    }
                    Err(err) => {
                        if same_gen && app.tree.import_modal.open {
                            app.tree.import_modal.error = Some(err);
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn lookup_scholar_paper(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree.import_modal.busy {
            return;
        }
        let raw = self
            .tree
            .import_modal
            .scholar_id_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        match classify_query(&raw) {
            QueryIntent::Empty => {
                self.tree.import_modal.error =
                    Some(i18n_ws::IMPORT_SCHOLAR_EXACT_ID_HINT.get().to_owned());
                self.tree.import_modal.scholar_non_exact_hint = false;
                self.tree.import_modal.clear_scholar_result();
                cx.notify();
                return;
            }
            QueryIntent::TitleOrKeywords(_) => {
                self.tree.import_modal.error = None;
                self.tree.import_modal.scholar_non_exact_hint = true;
                self.tree.import_modal.clear_scholar_result();
                cx.notify();
                return;
            }
            QueryIntent::ExactId(_) => {}
        }

        let service = match self.ensure_scholar_service() {
            Ok(svc) => svc,
            Err(err) => {
                self.tree.import_modal.error = Some(err);
                cx.notify();
                return;
            }
        };

        self.tree.import_modal.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.tree.import_modal.cancel = Arc::clone(&cancel);
        self.tree.import_modal.request_gen = self.tree.import_modal.request_gen.wrapping_add(1);
        let req_gen = self.tree.import_modal.request_gen;
        self.tree.import_modal.scholar_lookup_busy = true;
        self.tree.import_modal.error = None;
        self.tree.import_modal.scholar_non_exact_hint = false;
        let db_path = self.metadata_db_path().filter(|p| p.exists());
        let query_text = raw.clone();
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let query = SearchQuery {
                        text: query_text.clone(),
                        mode: SearchMode::Arxiv,
                        limit: 1,
                        ..Default::default()
                    };
                    let imm = service.search_immediate(&query)?;
                    let mut paper = imm.response.papers.into_iter().next();
                    let mut warning = imm.response.warning;
                    if paper.is_none() || imm.response.needs_online_supplement {
                        match service.search_online_cancellable(&query, Some(&cancel)) {
                            Ok(online) => {
                                if let Some(found) = online.papers.into_iter().next() {
                                    paper = Some(found);
                                }
                                if warning.is_none() {
                                    warning = online.warning;
                                }
                            }
                            Err(err) => {
                                if paper.is_none() {
                                    return Err(err);
                                }
                            }
                        }
                    }
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(None);
                    }
                    let Some(paper) = paper else {
                        return Err(warning.unwrap_or_else(|| {
                            i18n_ws::IMPORT_SCHOLAR_NOT_FOUND.get().to_owned()
                        }));
                    };
                    let (existing_pdf, existing_latex) =
                        find_existing_paper_in_db(db_path.as_deref(), &paper);
                    Ok(Some((Arc::new(paper), existing_pdf, existing_latex)))
                })
                .await;

            let _ = this.update_in(cx, |app, _window, cx| {
                if app.tree.import_modal.request_gen != req_gen || !app.tree.import_modal.open {
                    return;
                }
                app.tree.import_modal.scholar_lookup_busy = false;
                match result {
                    Ok(Some((paper, existing_pdf, existing_latex))) => {
                        let default_format = if paper.best_pdf_url().is_some() {
                            ScholarImportFormat::Pdf
                        } else if paper.latex_source_url().is_some() {
                            ScholarImportFormat::Latex
                        } else {
                            ScholarImportFormat::Pdf
                        };
                        app.tree.import_modal.scholar_resolved_query = raw;
                        app.tree.import_modal.scholar_paper = Some(paper);
                        app.tree.import_modal.scholar_format = default_format;
                        app.tree.import_modal.scholar_existing_pdf = existing_pdf;
                        app.tree.import_modal.scholar_existing_latex = existing_latex;
                        app.tree.import_modal.error = None;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        app.tree.import_modal.clear_scholar_result();
                        app.tree.import_modal.error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_scholar_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree.import_modal.busy || self.tree.import_modal.scholar_lookup_busy {
            return;
        }
        let Some(paper) = self.tree.import_modal.scholar_paper.clone() else {
            self.lookup_scholar_paper(window, cx);
            return;
        };
        let format = self.tree.import_modal.scholar_format;
        match format {
            ScholarImportFormat::Pdf if paper.best_pdf_url().is_none() => {
                self.tree.import_modal.error = Some(i18n_ws::IMPORT_SCHOLAR_NO_PDF.get().to_owned());
                cx.notify();
                return;
            }
            ScholarImportFormat::Latex if paper.latex_source_url().is_none() => {
                let msg = if paper.latex_source_status == LatexSourceStatus::PdfOnly {
                    i18n_ws::IMPORT_SCHOLAR_LATEX_PDF_ONLY.get()
                } else {
                    i18n_ws::IMPORT_SCHOLAR_LATEX_ARXIV_ONLY.get()
                };
                self.tree.import_modal.error = Some(msg.to_owned());
                cx.notify();
                return;
            }
            _ => {}
        }

        let Some(project) = self.projects.directory() else {
            self.tree.import_modal.error =
                Some(i18n_ws::ERR_SELECT_PROJECT_FOLDER.get().to_owned());
            cx.notify();
            return;
        };
        let root = project.root_path();
        let canonical_root = self.canonical_project_root();
        let folder = self.tree.import_modal.target_folder.as_deref().unwrap_or("");
        let dest_dir = match files::project_path(&root, if folder.is_empty() { "." } else { folder }) {
            Ok(dir) if dir.is_dir() => dir,
            Ok(_) => {
                self.tree.import_modal.error =
                    Some(i18n_ws::ERR_SELECT_PROJECT_FOLDER.get().to_owned());
                cx.notify();
                return;
            }
            Err(err) => {
                self.tree.import_modal.error = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        let service = match self.ensure_scholar_service() {
            Ok(svc) => svc,
            Err(err) => {
                self.tree.import_modal.error = Some(err);
                cx.notify();
                return;
            }
        };

        self.tree.import_modal.busy = true;
        self.tree.import_modal.error = None;
        self.tree.import_modal.request_gen = self.tree.import_modal.request_gen.wrapping_add(1);
        let req_gen = self.tree.import_modal.request_gen;
        cx.notify();

        match format {
            ScholarImportFormat::Pdf => {
                cx.spawn_in(window, async move |this, cx| {
                    let paper_bg = Arc::clone(&paper);
                    let transport = service.transport();
                    let outcome = cx
                        .background_executor()
                        .spawn(async move {
                            download_pdf(transport.as_ref(), &paper_bg, &dest_dir)
                        })
                        .await;

                    let _ = this.update_in(cx, |app, window, cx| {
                        let same_gen = app.tree.import_modal.request_gen == req_gen;
                        if same_gen {
                            app.tree.import_modal.busy = false;
                        }
                        match outcome {
                            Ok(downloaded) => {
                                if canonical_root != app.canonical_project_root() {
                                    if same_gen {
                                        app.tree.import_modal.open = false;
                                    }
                                    app.report(
                                        i18n_scholar::imported_pdf_notice(
                                            &downloaded.path.to_string_lossy(),
                                        ),
                                        cx,
                                    );
                                    cx.notify();
                                    return;
                                }
                                let Some(rel) = app.project_relative_path(&downloaded.path) else {
                                    if same_gen {
                                        app.tree.import_modal.open = false;
                                    }
                                    app.report(
                                        i18n_scholar::imported_pdf_notice(
                                            &downloaded.path.to_string_lossy(),
                                        ),
                                        cx,
                                    );
                                    cx.notify();
                                    return;
                                };
                                app.trash.dismiss();
                                if let Err(err) = app.register_imported_pdf_in_project(
                                    &paper,
                                    &rel,
                                    &downloaded.path,
                                    cx,
                                ) {
                                    if same_gen {
                                        app.tree.import_modal.open = false;
                                    }
                                    app.report(i18n_scholar::registration_failed(&rel, &err), cx);
                                    cx.notify();
                                    return;
                                }
                                app.refresh_scholar_imported_map(cx);
                                app.tree.focused_file = Some(rel.clone());
                                app.tree.focused_folder = None;
                                app.tree.selected_files.clear();
                                app.tree.selected_files.insert(rel.clone());
                                if same_gen {
                                    app.tree.import_modal.open = false;
                                }
                                let file = ProjectFile {
                                    kind: FileKind::for_open_path(&downloaded.path),
                                    path: rel.clone(),
                                };
                                if let Err(err) = app.open_file(&file, window, cx) {
                                    app.report(err, cx);
                                }
                                app.report(i18n_scholar::imported_pdf_notice(&rel), cx);
                                cx.notify();
                            }
                            Err(err) => {
                                if same_gen && app.tree.import_modal.open {
                                    app.tree.import_modal.error = Some(err);
                                    cx.notify();
                                }
                            }
                        }
                    });
                })
                .detach();
            }
            ScholarImportFormat::Latex => {
                cx.spawn_in(window, async move |this, cx| {
                    let paper_bg = Arc::clone(&paper);
                    let outcome = cx
                        .background_executor()
                        .spawn(async move {
                            let res = download_latex_source(
                                service.transport().as_ref(),
                                &paper_bg,
                                &dest_dir,
                            )?;
                            if res == LatexDownloadOutcome::PdfOnly {
                                service.set_latex_source_status(
                                    &paper_bg.paper_key,
                                    LatexSourceStatus::PdfOnly,
                                )?;
                            }
                            Ok::<_, String>(res)
                        })
                        .await;

                    let _ = this.update_in(cx, |app, window, cx| {
                        let same_gen = app.tree.import_modal.request_gen == req_gen;
                        if same_gen {
                            app.tree.import_modal.busy = false;
                        }
                        match outcome {
                            Ok(LatexDownloadOutcome::PdfOnly) => {
                                if same_gen && app.tree.import_modal.open {
                                    if let Some(current) = app.tree.import_modal.scholar_paper.as_ref()
                                    {
                                        let mut updated = (**current).clone();
                                        updated.latex_source_status = LatexSourceStatus::PdfOnly;
                                        let has_pdf = updated.best_pdf_url().is_some();
                                        app.tree.import_modal.scholar_paper = Some(Arc::new(updated));
                                        if has_pdf {
                                            app.tree.import_modal.scholar_format =
                                                ScholarImportFormat::Pdf;
                                        }
                                    }
                                    app.tree.import_modal.error =
                                        Some(i18n_scholar::PDF_ONLY_NOTICE.get().to_owned());
                                    cx.notify();
                                }
                            }
                            Ok(LatexDownloadOutcome::Extracted {
                                dir,
                                main_tex,
                                file_count,
                            }) => {
                                if canonical_root != app.canonical_project_root() {
                                    if same_gen {
                                        app.tree.import_modal.open = false;
                                    }
                                    app.report(
                                        i18n_scholar::imported_latex_notice(
                                            &dir.to_string_lossy(),
                                            file_count,
                                        ),
                                        cx,
                                    );
                                    cx.notify();
                                    return;
                                }
                                let Some(rel_dir) = app.project_relative_path(&dir) else {
                                    if same_gen {
                                        app.tree.import_modal.open = false;
                                    }
                                    app.report(
                                        i18n_scholar::imported_latex_notice(
                                            &dir.to_string_lossy(),
                                            file_count,
                                        ),
                                        cx,
                                    );
                                    cx.notify();
                                    return;
                                };
                                app.trash.dismiss();
                                let main_rel = match app.register_imported_latex_in_project(
                                    &paper.paper_key,
                                    &rel_dir,
                                    main_tex.as_deref(),
                                    cx,
                                ) {
                                    Ok(main_rel) => main_rel,
                                    Err((rel, err)) => {
                                        if same_gen {
                                            app.tree.import_modal.open = false;
                                        }
                                        app.report(
                                            i18n_scholar::registration_failed(&rel, &err),
                                            cx,
                                        );
                                        cx.notify();
                                        return;
                                    }
                                };
                                app.refresh_scholar_imported_map(cx);
                                if same_gen {
                                    app.tree.import_modal.open = false;
                                }
                                if let Some(ref rel) = main_rel {
                                    app.expand_ancestors(rel);
                                    app.tree.focused_file = Some(rel.clone());
                                    app.tree.focused_folder = None;
                                    app.tree.selected_files.clear();
                                    app.tree.selected_files.insert(rel.clone());
                                    let file = ProjectFile {
                                        kind: FileKind::for_open_path(Path::new(rel)),
                                        path: rel.clone(),
                                    };
                                    if let Err(err) = app.open_file(&file, window, cx) {
                                        app.report(err, cx);
                                    }
                                } else {
                                    app.tree.focused_folder = Some(rel_dir.clone());
                                    app.tree.focused_file = None;
                                }
                                app.report(
                                    i18n_scholar::imported_latex_notice(&rel_dir, file_count),
                                    cx,
                                );
                                cx.notify();
                            }
                            Err(err) => {
                                if same_gen && app.tree.import_modal.open {
                                    app.tree.import_modal.error = Some(err);
                                    cx.notify();
                                }
                            }
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub(in crate::workspace) fn render_import_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.tree.import_modal.open;
        let kind = self.tree.import_modal.kind?;
        if !self.tree.import_modal.presence.should_render(open) {
            self.tree.import_modal.kind = None;
            return None;
        }
        if cx.reduce_motion() {
            self.tree.import_modal.presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.tree.import_modal.presence,
            open,
            crate::ui::motion::MODAL,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.tree.import_modal.kind = None;
            return None;
        }

        let card = match kind {
            ImportModalKind::Url => self.render_url_import_card(open, cx),
            ImportModalKind::Scholar => self.render_scholar_import_card(open, cx),
        };
        Some(
            crate::ui::modal_presence_shell("import-modal-backdrop", card, open, sample)
                .into_any_element(),
        )
    }

    fn render_import_target_chip(&self) -> AnyElement {
        let palette = crate::theme::palette();
        let label = self.tree.import_modal.target_folder_label();
        div()
            .flex()
            .items_center()
            .gap(SPACING.inline_tight)
            .px(SPACING.inline)
            .py(px(3.))
            .rounded(RADIUS.chip)
            .bg(gpui_kit::rgb(palette.surface))
            .border_1()
            .border_color(palette.card_border())
            .text_xs()
            .text_color(gpui_kit::rgb(palette.muted))
            .max_w_full()
            .child(crate::ui::icon(IconName::Folder).size(px(12.)).flex_shrink_0())
            .child(
                div()
                    .min_w_0()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(label),
            )
            .into_any_element()
    }

    fn render_url_import_card(&self, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let modal = &self.tree.import_modal;
        let busy = modal.busy;
        let has_url = !modal.url_input.read(cx).value().trim().is_empty();
        let can_submit = open && !busy && has_url;
        let error = modal.error.clone();

        div()
            .w(px(460.))
            .p(SPACING.inset)
            .rounded(RADIUS.dialog)
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .bg(palette.elevated_surface())
            .flex()
            .flex_col()
            .gap(SPACING.group_tight)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .min_w_0()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .child(i18n_ws::MODAL_IMPORT_URL_TITLE.get()),
                            )
                            .child(self.render_import_target_chip()),
                    )
                    .child(
                        crate::ui::control("close-url-import-modal", IconName::Close)
                            .folio_tooltip("import-modal", i18n_common::CLOSE.get())
                            .when(open, |ctrl| {
                                ctrl.on_click(cx.listener(|app, _, _, cx| {
                                    app.tree.import_modal.dismiss();
                                    cx.notify();
                                }))
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .child(TextField::new(&modal.url_input))
                    .child(TextField::new(&modal.url_filename_input)),
            )
            .when_some(error, |card, msg| {
                card.child(render_inline_error(msg, palette))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(SPACING.stack)
                    .child(
                        crate::ui::button_secondary("cancel-url-import", i18n_common::CANCEL.get())
                            .when(open, |btn| {
                                btn.on_click(cx.listener(|app, _, _, cx| {
                                    app.tree.import_modal.dismiss();
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(
                        crate::ui::button_primary(
                            "confirm-url-import",
                            if busy {
                                i18n_ws::IMPORT_IMPORTING.get()
                            } else {
                                i18n_ws::IMPORT_BTN.get()
                            },
                        )
                        .when(!can_submit, |btn| btn.opacity(0.45))
                        .when(can_submit, |btn| {
                            btn.on_click(cx.listener(|app, _, window, cx| {
                                app.submit_url_import(window, cx);
                            }))
                        }),
                    ),
            )
            .into_any_element()
    }

    fn render_scholar_import_card(&self, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let modal = &self.tree.import_modal;
        let busy = modal.busy;
        let lookup_busy = modal.scholar_lookup_busy;
        let raw_query = modal.scholar_id_input.read(cx).value().trim().to_owned();
        let can_lookup = open && !busy && !lookup_busy && !raw_query.is_empty();
        let paper = modal.scholar_paper.clone();
        let selected_format = modal.scholar_format;
        let non_exact = modal.scholar_non_exact_hint;
        let error = modal.error.clone();
        let existing_path = match selected_format {
            ScholarImportFormat::Pdf => modal.scholar_existing_pdf.clone(),
            ScholarImportFormat::Latex => modal.scholar_existing_latex.clone(),
        };

        let format_available = paper.as_ref().is_some_and(|p| match selected_format {
            ScholarImportFormat::Pdf => p.best_pdf_url().is_some(),
            ScholarImportFormat::Latex => p.latex_source_url().is_some(),
        });
        let can_import = open && !busy && !lookup_busy && format_available;

        div()
            .w(px(500.))
            .p(SPACING.inset)
            .rounded(RADIUS.dialog)
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .bg(palette.elevated_surface())
            .flex()
            .flex_col()
            .gap(SPACING.group_tight)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .min_w_0()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .child(i18n_ws::MODAL_IMPORT_SCHOLAR_TITLE.get()),
                            )
                            .child(self.render_import_target_chip()),
                    )
                    .child(
                        crate::ui::control("close-scholar-import-modal", IconName::Close)
                            .folio_tooltip("import-modal", i18n_common::CLOSE.get())
                            .when(open, |ctrl| {
                                ctrl.on_click(cx.listener(|app, _, _, cx| {
                                    app.tree.import_modal.dismiss();
                                    cx.notify();
                                }))
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().flex_1().min_w_0().child(TextField::new(&modal.scholar_id_input)))
                    .child(
                        crate::ui::control_sized(
                            "scholar-import-locate",
                            if lookup_busy {
                                IconName::RefreshCw
                            } else {
                                IconName::Search
                            },
                            30.,
                            15.,
                        )
                        .folio_tooltip(
                            "import-modal",
                            if lookup_busy {
                                i18n_ws::IMPORT_SCHOLAR_LOOKING_UP.get()
                            } else {
                                i18n_ws::IMPORT_SCHOLAR_LOOKUP.get()
                            },
                        )
                        .when(!can_lookup, |btn| btn.opacity(0.4))
                        .when(can_lookup, |btn| {
                            btn.on_click(cx.listener(|app, _, window, cx| {
                                app.lookup_scholar_paper(window, cx);
                            }))
                        }),
                    ),
            )
            .when(non_exact, |card| {
                let query_for_search = raw_query.clone();
                card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .text_xs()
                        .text_color(gpui_kit::rgb(palette.muted))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .min_w_0()
                                .child(
                                    div()
                                        .size(px(6.))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(gpui_kit::rgb(palette.danger)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .child(i18n_ws::IMPORT_SCHOLAR_EXACT_ID_HINT.get()),
                                ),
                        )
                        .child(
                            div()
                                .id("scholar-import-open-search")
                                .flex_shrink_0()
                                .px(SPACING.inline)
                                .py(px(2.))
                                .rounded(RADIUS.chip)
                                .cursor_pointer()
                                .text_color(gpui_kit::rgb(palette.accent))
                                .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.tree.import_modal.dismiss();
                                    app.open_scholar_with_query(
                                        query_for_search.clone(),
                                        window,
                                        cx,
                                    );
                                }))
                                .child(i18n_ws::IMPORT_SCHOLAR_OPEN_SEARCH.get()),
                        ),
                )
            })
            .when_some(paper, |card, paper| {
                let mut meta_parts = Vec::with_capacity(4);
                let authors = paper.short_authors();
                if !authors.is_empty() {
                    meta_parts.push(authors);
                }
                if let Some(year) = paper.effective_year() {
                    meta_parts.push(year.to_string());
                }
                if let Some(venue) = paper.display_venue() {
                    meta_parts.push(venue.to_owned());
                }
                if let Some(arxiv) = paper.arxiv_id.as_deref() {
                    meta_parts.push(format!("arXiv:{arxiv}"));
                } else if let Some(doi) = paper.doi.as_deref() {
                    meta_parts.push(format!("DOI:{doi}"));
                }
                let meta_line = meta_parts.join(" · ");

                let has_pdf = paper.best_pdf_url().is_some();
                let has_latex = paper.latex_source_url().is_some();
                let pdf_sub = if has_pdf {
                    suggest_pdf_filename(&paper)
                } else {
                    i18n_ws::IMPORT_SCHOLAR_NO_PDF.get().to_owned()
                };
                let latex_sub = if has_latex {
                    suggest_latex_dirname(&paper)
                } else if paper.latex_source_status == LatexSourceStatus::PdfOnly {
                    i18n_ws::IMPORT_SCHOLAR_LATEX_PDF_ONLY.get().to_owned()
                } else {
                    i18n_ws::IMPORT_SCHOLAR_LATEX_ARXIV_ONLY.get().to_owned()
                };

                card.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACING.stack)
                        .child(
                            div()
                                .p(SPACING.inset)
                                .rounded(RADIUS.card)
                                .bg(gpui_kit::rgb(palette.surface))
                                .border_1()
                                .border_color(palette.card_border())
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .child(
                                    div()
                                        .flex()
                                        .items_start()
                                        .justify_between()
                                        .gap(SPACING.inline)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .font_semibold()
                                                .text_color(gpui_kit::rgb(palette.text))
                                                .child(paper.title.clone()),
                                        )
                                        .when_some(existing_path.clone(), |row, rel| {
                                            row.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(SPACING.inline_tight)
                                                    .text_xs()
                                                    .text_color(gpui_kit::rgb(palette.muted))
                                                    .child(
                                                        crate::ui::icon(IconName::Check)
                                                            .size(px(12.))
                                                            .text_color(gpui_kit::rgb(palette.accent)),
                                                    )
                                                    .child(i18n_ws::IMPORT_SCHOLAR_ALREADY_IN_PROJECT.get())
                                                    .child(
                                                        crate::ui::control_sized(
                                                            "scholar-import-open-existing",
                                                            IconName::ExternalLink,
                                                            22.,
                                                            12.,
                                                        )
                                                        .folio_tooltip("import-modal", rel.clone())
                                                        .on_click(cx.listener(move |app, _, window, cx| {
                                                            app.tree.import_modal.dismiss();
                                                            let file = ProjectFile {
                                                                kind: FileKind::for_open_path(Path::new(&rel)),
                                                                path: rel.clone(),
                                                            };
                                                            if let Err(err) = app.open_file(&file, window, cx) {
                                                                app.report(err, cx);
                                                            }
                                                            cx.notify();
                                                        })),
                                                    ),
                                            )
                                        }),
                                )
                                .when(!meta_line.is_empty(), |box_el| {
                                    box_el.child(
                                        div()
                                            .text_xs()
                                            .text_color(gpui_kit::rgb(palette.muted))
                                            .child(meta_line),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_stretch()
                                .gap(SPACING.stack)
                                .child(render_format_card(
                                    "scholar-format-pdf",
                                    IconName::FileText,
                                    i18n_ws::IMPORT_SCHOLAR_FORMAT_PDF.get(),
                                    pdf_sub,
                                    has_pdf,
                                    selected_format == ScholarImportFormat::Pdf,
                                    palette,
                                    cx.listener(|app, _, _, cx| {
                                        app.tree.import_modal.scholar_format =
                                            ScholarImportFormat::Pdf;
                                        app.tree.import_modal.error = None;
                                        cx.notify();
                                    }),
                                ))
                                .child(render_format_card(
                                    "scholar-format-latex",
                                    IconName::Code,
                                    i18n_ws::IMPORT_SCHOLAR_FORMAT_LATEX.get(),
                                    latex_sub,
                                    has_latex,
                                    selected_format == ScholarImportFormat::Latex,
                                    palette,
                                    cx.listener(|app, _, _, cx| {
                                        app.tree.import_modal.scholar_format =
                                            ScholarImportFormat::Latex;
                                        app.tree.import_modal.error = None;
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
            })
            .when_some(error, |card, msg| {
                card.child(render_inline_error(msg, palette))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(SPACING.stack)
                    .child(
                        crate::ui::button_secondary(
                            "cancel-scholar-import",
                            i18n_common::CANCEL.get(),
                        )
                        .when(open, |btn| {
                            btn.on_click(cx.listener(|app, _, _, cx| {
                                app.tree.import_modal.dismiss();
                                cx.notify();
                            }))
                        }),
                    )
                    .child(
                        crate::ui::button_primary(
                            "confirm-scholar-import",
                            if busy {
                                i18n_ws::IMPORT_IMPORTING.get()
                            } else {
                                i18n_ws::IMPORT_BTN.get()
                            },
                        )
                        .when(!can_import, |btn| btn.opacity(0.45))
                        .when(can_import, |btn| {
                            btn.on_click(cx.listener(|app, _, window, cx| {
                                app.submit_scholar_import(window, cx);
                            }))
                        }),
                    ),
            )
            .into_any_element()
    }
}

fn render_inline_error(message: String, palette: crate::theme::Palette) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(SPACING.inline)
        .text_xs()
        .text_color(gpui_kit::rgb(palette.danger))
        .child(
            div()
                .size(px(6.))
                .rounded_full()
                .flex_shrink_0()
                .bg(gpui_kit::rgb(palette.danger)),
        )
        .child(div().flex_1().min_w_0().child(message))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_format_card(
    id: &'static str,
    icon: IconName,
    title: &'static str,
    subtitle: String,
    enabled: bool,
    selected: bool,
    palette: crate::theme::Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let selected_bg = palette.accent_alpha(if palette.is_dark() { 0.16 } else { 0.08 });
    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .p(SPACING.inset_compact)
        .rounded(RADIUS.control)
        .border_1()
        .border_color(if selected && enabled {
            gpui_kit::rgb(palette.accent)
        } else {
            palette.card_border()
        })
        .bg(if selected && enabled {
            selected_bg
        } else {
            gpui_kit::rgb(palette.surface)
        })
        .flex()
        .flex_col()
        .gap(SPACING.inline_tight)
        .when(enabled, |card| {
            card.cursor_pointer()
                .hover(move |s| s.bg(if selected { selected_bg } else { gpui_kit::rgb(palette.hover) }))
                .on_click(on_click)
        })
        .when(!enabled, |card| card.opacity(0.45))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACING.inline_tight)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .child(
                            crate::ui::icon(icon)
                                .size(px(14.))
                                .text_color(gpui_kit::rgb(if selected && enabled {
                                    palette.accent
                                } else {
                                    palette.text
                                })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(gpui_kit::rgb(palette.text))
                                .child(title),
                        ),
                )
                .when(selected && enabled, |row| {
                    row.child(
                        crate::ui::icon(IconName::Check)
                            .size(px(12.))
                            .text_color(gpui_kit::rgb(palette.accent)),
                    )
                }),
        )
        .child(
            div()
                .text_xs()
                .text_color(gpui_kit::rgb(palette.muted))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(subtitle),
        )
        .into_any_element()
}

fn find_existing_paper_in_db(
    db_path: Option<&Path>,
    paper: &Paper,
) -> (Option<String>, Option<String>) {
    let Some(db_path) = db_path else {
        return (None, None);
    };
    let Ok(rows) =
        db_store::load_custom_properties_by_keys(db_path, &["scholar_paper_key", "arxiv_id"])
    else {
        return (None, None);
    };
    let mut existing_pdf = None;
    let mut existing_latex = None;
    for (rel_path, props) in rows {
        let key_match = matches!(
            props.get("scholar_paper_key"),
            Some(CellValue::Text(k)) if k == &paper.paper_key
        );
        let arxiv_match = paper.arxiv_id.as_deref().is_some_and(|aid| {
            matches!(props.get("arxiv_id"), Some(CellValue::Text(a)) if a == aid)
        });
        if !key_match && !arxiv_match {
            continue;
        }
        if files::is_pdf(Path::new(&rel_path)) {
            existing_pdf.get_or_insert(rel_path);
        } else if files::is_tex(Path::new(&rel_path)) {
            existing_latex.get_or_insert(rel_path);
        }
    }
    (existing_pdf, existing_latex)
}
