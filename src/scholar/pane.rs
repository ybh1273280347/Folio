//! GPUI workbench pane for lightweight academic resource search.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use chrono::Datelike;
use folio_scholar::{
    AutocompleteItem, BibtexVariants, LatexSourceStatus, Paper, RecentQuery, ScholarService,
    SearchFilter, SearchMode, SearchQuery, SortBy, bibtex_variants,
};
use gpui_kit::{
    assets::IconName,
    base::{ElementExt, SelectableText, StyledExt, TextSelection},
    component::{
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    prelude::FluentBuilder,
    *,
};

use crate::{
    i18n::{common as i18n_common, media as i18n_media, scholar as s},
    model::ScholarSettings,
    storage,
    theme::{self, Palette},
    translate::TranslatePopover,
    ui::{FolioDropdownMenuExt, FolioMenuItem, FolioTooltipExt, RADIUS, SPACING, with_folio_tooltip},
};

mod card;
mod overlays;

#[derive(Clone, Debug)]
pub enum ScholarPaneEvent {
    ImportPdf {
        paper: Arc<Paper>,
        custom_dir: bool,
    },
    ImportLatex {
        paper: Arc<Paper>,
        as_new_project: bool,
        custom_dir: bool,
    },
    OpenImportedFile {
        rel_path: String,
        split: bool,
    },
    WriteBibtexToProject {
        paper: Arc<Paper>,
        bibtex: String,
        target_bib: Option<String>,
    },
    OpenApiSettings,
}

#[derive(Clone)]
struct PreparedPaperCard {
    paper: Arc<Paper>,
    paper_key: SharedString,
    title: SharedString,
    authors_short: SharedString,
    authors_full: SharedString,
    hidden_authors: usize,
    meta_line: SharedString,
    tldr: Option<SharedString>,
    abstract_preview: Option<SharedString>,
    abstract_full: Option<SharedString>,
    abstract_truncated: bool,
    extras_line: Option<SharedString>,
    citations_label: Option<SharedString>,
    has_pdf: bool,
    has_latex: bool,
    web_url: Option<String>,
}

impl PreparedPaperCard {
    fn from_paper(paper: Paper) -> Self {
        let total_authors = paper.authors.len();
        let authors_full: SharedString = paper.authors.join(", ").into();
        let (authors_short, hidden_authors) = if total_authors <= 6 {
            (authors_full.clone(), 0)
        } else {
            (paper.authors[..6].join(", ").into(), total_authors - 6)
        };

        let mut meta_parts: Vec<String> = Vec::with_capacity(4);
        if let Some(date) = paper.published_date.as_deref() {
            meta_parts.push(date.get(0..7).unwrap_or(date).to_owned());
        } else if let Some(y) = paper.effective_year() {
            meta_parts.push(y.to_string());
        }
        if !paper.categories.is_empty() {
            let cats = paper
                .categories
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            meta_parts.push(cats);
        }
        if let Some(venue) = paper.display_venue() {
            meta_parts.push(venue.to_owned());
        }
        if let Some(arxiv) = paper.arxiv_id.as_deref() {
            let id_label = match paper.latest_version.as_deref() {
                Some(v) => format!("arXiv:{arxiv}{v}"),
                None => format!("arXiv:{arxiv}"),
            };
            meta_parts.push(id_label);
        }
        let meta_line: SharedString = meta_parts.join("  ·  ").into();

        let (abstract_preview, abstract_full, abstract_truncated) =
            if let Some(abs) = paper.abstract_text.as_deref() {
                let (preview, truncated) = truncate_chars(abs, 260);
                let full: SharedString = abs.to_owned().into();
                let preview_shared: SharedString = if truncated {
                    preview.into()
                } else {
                    full.clone()
                };
                (Some(preview_shared), Some(full), truncated)
            } else {
                (None, None, false)
            };

        let mut extras: Vec<String> = Vec::new();
        if let Some(doi) = paper.doi.as_deref() {
            extras.push(format!("DOI: {doi}"));
        }
        if let Some(comments) = paper.comments.as_deref() {
            extras.push(comments.to_owned());
        }
        let extras_line = (!extras.is_empty()).then(|| SharedString::from(extras.join("  ·  ")));

        let citations_label = paper
            .citation_count
            .map(|c| SharedString::from(format_citations(c)));
        let tldr = paper.tldr.as_deref().map(|t| SharedString::from(t.to_owned()));
        let has_pdf = paper.best_pdf_url().is_some();
        let has_latex = paper.latex_source_url().is_some();
        let web_url = paper.best_web_url();
        let paper_key: SharedString = paper.paper_key.clone().into();
        let title: SharedString = paper.title.clone().into();

        Self {
            paper: Arc::new(paper),
            paper_key,
            title,
            authors_short,
            authors_full,
            hidden_authors,
            meta_line,
            tldr,
            abstract_preview,
            abstract_full,
            abstract_truncated,
            extras_line,
            citations_label,
            has_pdf,
            has_latex,
            web_url,
        }
    }
}

#[derive(Clone, Debug)]
struct CiteModalState {
    paper: Arc<Paper>,
    paper_key: String,
    paper_title: String,
    variants: BibtexVariants,
    use_arxiv_variant: bool,
}

#[derive(Clone, Debug)]
struct BibWriteFeedback {
    paper_key: String,
    cite_key: String,
    target_path: String,
    already_exists: bool,
    created_file: bool,
}

#[derive(Clone, Debug)]
struct SelectionToolbarState {
    text: String,
    pill_anchor: Point<Pixels>,
    translate_anchor: Point<Pixels>,
    scroll_offset: Point<Pixels>,
}

const CS_CATEGORIES: &[(&str, Option<&str>)] = &[
    ("全部分类", None),
    ("CS 全部 (cs.*)", Some("cs.*")),
    ("人工智能 (cs.AI)", Some("cs.AI")),
    ("自然语言 (cs.CL)", Some("cs.CL")),
    ("计算机视觉 (cs.CV)", Some("cs.CV")),
    ("机器学习 (cs.LG)", Some("cs.LG")),
    ("软件工程 (cs.SE)", Some("cs.SE")),
    ("密码与安全 (cs.CR)", Some("cs.CR")),
    ("分布式系统 (cs.DC)", Some("cs.DC")),
    ("操作系统 (cs.OS)", Some("cs.OS")),
    ("体系结构 (cs.AR)", Some("cs.AR")),
    ("机器人 (cs.RO)", Some("cs.RO")),
    ("统计学习 (stat.ML)", Some("stat.ML")),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum YearFilter {
    Any,
    PastYear,
    Past3Years,
    Past5Years,
    Past10Years,
    Custom { from: Option<i32>, to: Option<i32> },
}

impl YearFilter {
    fn label(self) -> String {
        match self {
            Self::Any => s::FILTER_YEAR_ALL.get().to_owned(),
            Self::PastYear => s::FILTER_YEAR_1Y.get().to_owned(),
            Self::Past3Years => s::FILTER_YEAR_3Y.get().to_owned(),
            Self::Past5Years => s::FILTER_YEAR_5Y.get().to_owned(),
            Self::Past10Years => s::FILTER_YEAR_10Y.get().to_owned(),
            Self::Custom { from, to } => s::filter_year_custom_label(from, to),
        }
    }

    fn bounds(self) -> (Option<i32>, Option<i32>) {
        let now_year = chrono::Utc::now().year();
        match self {
            Self::Any => (None, None),
            Self::PastYear => (Some(now_year - 1), None),
            Self::Past3Years => (Some(now_year - 3), None),
            Self::Past5Years => (Some(now_year - 5), None),
            Self::Past10Years => (Some(now_year - 10), None),
            Self::Custom { from, to } => (from, to),
        }
    }
}

fn parse_custom_year_range(
    from_raw: &str,
    to_raw: &str,
    max_year: i32,
) -> Result<(Option<i32>, Option<i32>), &'static str> {
    let parse_one = |raw: &str| -> Result<Option<i32>, &'static str> {
        let s = raw.trim();
        if s.is_empty() {
            return Ok(None);
        }
        if s.len() != 4 || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid");
        }
        let y = s.parse::<i32>().map_err(|_| "invalid")?;
        if !(1900..=max_year).contains(&y) {
            return Err("invalid");
        }
        Ok(Some(y))
    };
    let mut from = parse_one(from_raw)?;
    let mut to = parse_one(to_raw)?;
    if let (Some(a), Some(b)) = (from, to)
        && a > b
    {
        from = Some(b);
        to = Some(a);
    }
    Ok((from, to))
}

const WARNING_AUTO_DISMISS: Duration = Duration::from_secs(6);

pub struct ScholarPane {
    service: Option<Arc<ScholarService>>,
    init_error: Option<String>,
    focus: FocusHandle,
    scroll: ScrollHandle,

    search_input: Entity<InputState>,
    cite_modal: Option<CiteModalState>,
    cite_scroll: ScrollHandle,

    mode: SearchMode,
    filter: SearchFilter,
    year_filter: YearFilter,
    year_popover_open: bool,
    year_popover_hovered: bool,
    year_from_input: Entity<InputState>,
    year_to_input: Entity<InputState>,
    year_input_error: Option<String>,
    active_query: String,

    autocomplete_items: Vec<AutocompleteItem>,
    autocomplete_open: bool,
    autocomplete_gen: u64,
    autocomplete_cancel: Option<Arc<AtomicBool>>,
    autocomplete_task: Task<()>,

    results: Vec<PreparedPaperCard>,
    total_hint: Option<usize>,
    searching_online: bool,
    enriching_metrics: bool,
    warning: Option<String>,
    warning_task: Task<()>,
    search_gen: u64,
    search_cancel: Option<Arc<AtomicBool>>,
    enrich_cancel: Option<Arc<AtomicBool>>,
    search_task: Task<()>,
    enrich_task: Task<()>,

    expanded_cards: HashSet<String>,
    expanded_authors: HashSet<String>,
    copied_bibtex: Option<(String, Instant)>,
    copied_cite_cmd: Option<(String, Instant)>,
    bib_write_feedback: Option<BibWriteFeedback>,
    has_active_project: bool,
    project_bib_files: Vec<String>,
    selected_bib_target: Option<String>,
    busy_downloads: HashSet<String>,
    refreshing_papers: HashSet<String>,

    /// Maps `paper_key` -> project-relative PDF path when already imported into the active project.
    imported_pdfs: HashMap<String, String>,
    /// Maps `paper_key` -> project-relative main `.tex` path when already imported into the active project.
    imported_latex: HashMap<String, String>,

    recent_queries: Vec<RecentQuery>,

    translate: TranslatePopover,
    selection_toolbar: Option<SelectionToolbarState>,
    selection_toolbar_hovered: bool,
    sel_press_origin: Option<Point<Pixels>>,
}

impl EventEmitter<ScholarPaneEvent> for ScholarPane {}

impl Focusable for ScholarPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ScholarPane {
    pub fn new(
        initial_settings: &ScholarSettings,
        shared_service: Option<Arc<ScholarService>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (service, init_error) = match shared_service {
            Some(svc) => (Some(svc), None),
            None => match storage::scholar_db_path()
                .map_err(|e| e.to_string())
                .and_then(|path| {
                    let key = (!initial_settings.s2_api_key.trim().is_empty())
                        .then(|| initial_settings.s2_api_key.clone());
                    ScholarService::open(path, key).map(Arc::new)
                }) {
                Ok(svc) => (Some(svc), None),
                Err(err) => (None, Some(err)),
            },
        };

        let recent_queries = service
            .as_ref()
            .and_then(|svc| svc.list_recent_queries(6).ok())
            .unwrap_or_default();

        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(s::SEARCH_PLACEHOLDER_LOCAL.get())
        });

        cx.subscribe_in(
            &search_input,
            window,
            |this, input, event: &InputEvent, _window, cx| match event {
                InputEvent::Change => {
                    let val = input.read(cx).value().to_string();
                    this.on_search_input_changed(val, cx);
                }
                InputEvent::PressEnter { .. } => {
                    let val = input.read(cx).value().to_string();
                    this.autocomplete_open = false;
                    this.execute_search(val, false, cx);
                }
                InputEvent::Blur => {
                    // Delay slightly so clicks on autocomplete items still fire cleanly.
                }
                _ => {}
            },
        )
        .detach();

        let year_from_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(s::FILTER_YEAR_FROM_PH.get())
        });
        let year_to_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(s::FILTER_YEAR_TO_PH.get())
        });
        for inp in [&year_from_input, &year_to_input] {
            cx.subscribe_in(inp, window, |this, _, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.apply_custom_year_range(cx);
                } else if matches!(event, InputEvent::Change) && this.year_input_error.is_some() {
                    this.year_input_error = None;
                    cx.notify();
                }
            })
            .detach();
        }

        Self {
            service,
            init_error,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            search_input,
            cite_modal: None,
            cite_scroll: ScrollHandle::new(),
            mode: SearchMode::Arxiv,
            filter: SearchFilter::default(),
            year_filter: YearFilter::Any,
            year_popover_open: false,
            year_popover_hovered: false,
            year_from_input,
            year_to_input,
            year_input_error: None,
            active_query: String::new(),
            autocomplete_items: Vec::new(),
            autocomplete_open: false,
            autocomplete_gen: 0,
            autocomplete_cancel: None,
            autocomplete_task: Task::ready(()),
            results: Vec::new(),
            total_hint: None,
            searching_online: false,
            enriching_metrics: false,
            warning: None,
            warning_task: Task::ready(()),
            search_gen: 0,
            search_cancel: None,
            enrich_cancel: None,
            search_task: Task::ready(()),
            enrich_task: Task::ready(()),
            expanded_cards: HashSet::new(),
            expanded_authors: HashSet::new(),
            copied_bibtex: None,
            copied_cite_cmd: None,
            bib_write_feedback: None,
            has_active_project: false,
            project_bib_files: Vec::new(),
            selected_bib_target: None,
            busy_downloads: HashSet::new(),
            refreshing_papers: HashSet::new(),
            imported_pdfs: HashMap::new(),
            imported_latex: HashMap::new(),
            recent_queries,
            translate: TranslatePopover::default(),
            selection_toolbar: None,
            selection_toolbar_hovered: false,
            sel_press_origin: None,
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn search_for(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| {
            input.set_value(query.clone(), window, cx);
            input.focus(window, cx);
        });
        self.autocomplete_open = false;
        self.execute_search(query, false, cx);
    }

    pub fn refresh_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match self.mode {
            SearchMode::Arxiv => s::SEARCH_PLACEHOLDER_LOCAL.get(),
            SearchMode::SemanticScholar => s::SEARCH_PLACEHOLDER_S2.get(),
        };
        self.search_input
            .update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        self.year_from_input.update(cx, |input, cx| {
            input.set_placeholder(s::FILTER_YEAR_FROM_PH.get(), window, cx)
        });
        self.year_to_input.update(cx, |input, cx| {
            input.set_placeholder(s::FILTER_YEAR_TO_PH.get(), window, cx)
        });
        cx.notify();
    }

    pub fn apply_settings(
        &mut self,
        settings: &ScholarSettings,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(svc) = &self.service {
            let key = (!settings.s2_api_key.trim().is_empty()).then(|| settings.s2_api_key.clone());
            svc.set_s2_api_key(key);
        }
        cx.notify();
    }

    pub fn set_imported_maps(
        &mut self,
        pdfs: HashMap<String, String>,
        latex: HashMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        self.imported_pdfs = pdfs;
        self.imported_latex = latex;
        cx.notify();
    }

    pub fn set_project_bib_context(
        &mut self,
        has_project: bool,
        bib_files: Vec<String>,
        preferred: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.has_active_project = has_project;
        self.project_bib_files = bib_files;
        let current_valid = self
            .selected_bib_target
            .as_ref()
            .is_some_and(|cur| self.project_bib_files.contains(cur));
        if !current_valid {
            self.selected_bib_target = preferred
                .filter(|p| self.project_bib_files.contains(p))
                .or_else(|| self.project_bib_files.first().cloned());
        }
        cx.notify();
    }

    pub fn notify_bib_write_result(
        &mut self,
        paper_key: String,
        cite_key: String,
        target_path: String,
        already_exists: bool,
        created_file: bool,
        cx: &mut Context<Self>,
    ) {
        self.selected_bib_target = Some(target_path.clone());
        self.bib_write_feedback = Some(BibWriteFeedback {
            paper_key,
            cite_key,
            target_path,
            already_exists,
            created_file,
        });
        cx.notify();
    }

    pub fn mark_download_busy(&mut self, paper_key: &str, busy: bool, cx: &mut Context<Self>) {
        if busy {
            self.busy_downloads.insert(paper_key.to_owned());
        } else {
            self.busy_downloads.remove(paper_key);
        }
        cx.notify();
    }

    pub fn mark_pdf_imported(&mut self, paper_key: String, rel_path: String, cx: &mut Context<Self>) {
        self.busy_downloads.remove(&paper_key);
        self.imported_pdfs.insert(paper_key, rel_path);
        cx.notify();
    }

    pub fn mark_latex_imported(
        &mut self,
        paper_key: String,
        main_tex_rel: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.busy_downloads.remove(&paper_key);
        if let Some(rel) = main_tex_rel {
            self.imported_latex.insert(paper_key, rel);
        }
        cx.notify();
    }

    pub fn mark_latex_pdf_only(&mut self, paper_key: &str, cx: &mut Context<Self>) {
        self.busy_downloads.remove(paper_key);
        for card in &mut self.results {
            if card.paper.paper_key == paper_key {
                let mut updated = (*card.paper).clone();
                updated.latex_source_status = LatexSourceStatus::PdfOnly;
                *card = PreparedPaperCard::from_paper(updated);
            }
        }
        cx.notify();
    }

    fn set_mode(&mut self, mode: SearchMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        if let Some(prev) = self.autocomplete_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.autocomplete_items.clear();
        self.autocomplete_open = false;
        let placeholder = match mode {
            SearchMode::Arxiv => s::SEARCH_PLACEHOLDER_LOCAL.get(),
            SearchMode::SemanticScholar => s::SEARCH_PLACEHOLDER_S2.get(),
        };
        self.search_input
            .update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        if !self.active_query.trim().is_empty() {
            let q = self.active_query.clone();
            self.execute_search(q, false, cx);
        } else {
            cx.notify();
        }
    }

    fn on_search_input_changed(&mut self, raw: String, cx: &mut Context<Self>) {
        if let Some(prev) = self.autocomplete_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        let trimmed = raw.trim().to_owned();
        if trimmed.chars().count() < 2 {
            self.autocomplete_items.clear();
            self.autocomplete_open = false;
            cx.notify();
            return;
        }
        let Some(svc) = self.service.clone() else {
            return;
        };
        self.autocomplete_gen = self.autocomplete_gen.wrapping_add(1);
        let seq = self.autocomplete_gen;
        let mode = self.mode;
        let cancel = Arc::new(AtomicBool::new(false));
        self.autocomplete_cancel = Some(Arc::clone(&cancel));

        self.autocomplete_task = cx.spawn(async move |this, cx| {
            let delay = match mode {
                SearchMode::Arxiv => Duration::from_millis(80),
                SearchMode::SemanticScholar => Duration::from_millis(240),
            };
            cx.background_executor().timer(delay).await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let cancel_bg = Arc::clone(&cancel);
            let items = cx
                .background_executor()
                .spawn(async move {
                    if cancel_bg.load(Ordering::Relaxed) {
                        return Vec::new();
                    }
                    match mode {
                        SearchMode::Arxiv => svc.autocomplete_local(&trimmed, 6).unwrap_or_default(),
                        SearchMode::SemanticScholar => svc
                            .autocomplete_s2_cancellable(&trimmed, 6, Some(cancel_bg.as_ref()))
                            .or_else(|_| {
                                if cancel_bg.load(Ordering::Relaxed) {
                                    Ok(Vec::new())
                                } else {
                                    svc.autocomplete_local(&trimmed, 6)
                                }
                            })
                            .unwrap_or_default(),
                    }
                })
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = this.update(cx, |pane, cx| {
                if pane.autocomplete_gen != seq {
                    return;
                }
                pane.autocomplete_open = !items.is_empty();
                pane.autocomplete_items = items;
                cx.notify();
            });
        });
    }

    fn select_autocomplete_item(
        &mut self,
        item: &AutocompleteItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.autocomplete_open = false;
        let target_query = item
            .arxiv_id
            .clone()
            .unwrap_or_else(|| item.title.clone());
        self.search_input
            .update(cx, |input, cx| input.set_value(target_query.clone(), window, cx));
        self.execute_search(target_query, false, cx);
    }

    fn set_warning(&mut self, msg: Option<String>, cx: &mut Context<Self>) {
        self.warning = msg.filter(|s| !s.trim().is_empty());
        if self.warning.is_some() {
            self.warning_task = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(WARNING_AUTO_DISMISS)
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    pane.warning = None;
                    cx.notify();
                });
            });
        } else {
            self.warning_task = Task::ready(());
        }
    }

    fn clear_warning(&mut self, cx: &mut Context<Self>) {
        if self.warning.is_none() {
            return;
        }
        self.warning = None;
        self.warning_task = Task::ready(());
        cx.notify();
    }

    fn execute_search(&mut self, raw: String, force_refresh: bool, cx: &mut Context<Self>) {
        if let Some(prev) = self.autocomplete_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        if let Some(prev) = self.search_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        if let Some(prev) = self.enrich_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }

        let trimmed = raw.trim().to_owned();
        self.active_query = trimmed.clone();
        self.enriching_metrics = false;
        self.search_gen = self.search_gen.wrapping_add(1);
        self.autocomplete_open = false;
        self.set_warning(None, cx);
        self.dismiss_selection_ui();

        if trimmed.is_empty() {
            self.results.clear();
            self.total_hint = None;
            self.searching_online = false;
            self.enriching_metrics = false;
            cx.notify();
            return;
        }
        let Some(svc) = self.service.clone() else {
            return;
        };

        let seq = self.search_gen;
        let mode = self.mode;
        let query = SearchQuery {
            text: trimmed.clone(),
            mode,
            filter: self.filter.clone(),
            limit: 20,
            force_refresh,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = Some(Arc::clone(&cancel));

        // Phase 1: Instant local / cached results + recent query persistence off the UI thread.
        let imm_svc = svc.clone();
        let imm_q = query.clone();
        let recent_text = trimmed.clone();
        let recent_cancel = Arc::clone(&cancel);
        self.search_task = cx.spawn(async move |this, cx| {
            let (immediate, recents) = cx
                .background_executor()
                .spawn(async move {
                    let imm = imm_svc.search_immediate(&imm_q).map(|out| {
                        let prepared: Vec<PreparedPaperCard> = out
                            .response
                            .papers
                            .into_iter()
                            .map(PreparedPaperCard::from_paper)
                            .collect();
                        (
                            prepared,
                            out.response.total_hint,
                            out.response.warning,
                            out.response.needs_online_supplement,
                            out.response.stale,
                            out.enrich_keys,
                        )
                    });
                    let recents = if recent_cancel.load(Ordering::Relaxed) {
                        None
                    } else {
                        Some(imm_svc.record_and_list_recent_queries(&recent_text, mode, 6))
                    };
                    (imm, recents)
                })
                .await;

            if cancel.load(Ordering::Relaxed) {
                return;
            }

            let mut need_online = force_refresh;
            let mut enrich_keys = Vec::new();
            let _ = this.update(cx, |pane, cx| {
                if pane.search_gen != seq {
                    return;
                }
                match immediate {
                    Ok((prepared, total_hint, warning, needs_supp, stale, keys)) => {
                        pane.results = prepared;
                        pane.total_hint = total_hint;
                        pane.set_warning(warning, cx);
                        need_online = force_refresh || needs_supp || stale;
                        enrich_keys = keys;
                        pane.searching_online = need_online;
                    }
                    Err(err) => {
                        pane.results.clear();
                        pane.total_hint = None;
                        pane.set_warning(Some(err), cx);
                        need_online = true;
                        pane.searching_online = true;
                    }
                }
                match recents {
                    Some(Ok(rows)) => pane.recent_queries = rows,
                    Some(Err(err)) => pane.set_warning(Some(err), cx),
                    None => {}
                }
                pane.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            });

            // If cache hit (no online refresh needed), enrich stale/missing citations right away.
            if !need_online && !enrich_keys.is_empty() && query.mode == SearchMode::Arxiv {
                let _ = this.update(cx, |pane, cx| {
                    if pane.search_gen == seq {
                        pane.trigger_batch_enrichment(enrich_keys.clone(), false, cx);
                    }
                });
            }

            if !need_online || cancel.load(Ordering::Relaxed) {
                return;
            }

            // Phase 2: Background online SWR refresh / live query (cancellable during pacing).
            let online_svc = svc.clone();
            let online_q = query.clone();
            let cancel_bg = Arc::clone(&cancel);
            let online = cx
                .background_executor()
                .spawn(async move {
                    let resp = online_svc
                        .search_online_cancellable(&online_q, Some(cancel_bg.as_ref()))?;
                    let new_enrich = if online_q.mode == SearchMode::Arxiv {
                        online_svc.pending_enrich_keys(&resp.papers, force_refresh)
                    } else {
                        Vec::new()
                    };
                    let prepared: Vec<PreparedPaperCard> = resp
                        .papers
                        .into_iter()
                        .map(PreparedPaperCard::from_paper)
                        .collect();
                    Ok::<_, String>((prepared, resp.total_hint, resp.warning, new_enrich))
                })
                .await;

            if cancel.load(Ordering::Relaxed) {
                return;
            }

            let _ = this.update(cx, |pane, cx| {
                if pane.search_gen != seq {
                    return;
                }
                pane.searching_online = false;
                match online {
                    Ok((prepared, total_hint, warning, new_enrich)) => {
                        if warning.is_none() || !prepared.is_empty() || pane.results.is_empty() {
                            pane.results = prepared;
                            pane.total_hint = total_hint;
                            if !new_enrich.is_empty() {
                                pane.trigger_batch_enrichment(new_enrich, force_refresh, cx);
                            }
                        }
                        if warning.is_some() {
                            pane.set_warning(warning, cx);
                        }
                    }
                    Err(err) => {
                        pane.set_warning(Some(err), cx);
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn trigger_batch_enrichment(
        &mut self,
        paper_keys: Vec<String>,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self.enrich_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        if paper_keys.is_empty() {
            return;
        }
        let Some(svc) = self.service.clone() else {
            return;
        };
        let seq = self.search_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.enrich_cancel = Some(Arc::clone(&cancel));
        self.enriching_metrics = true;
        self.enrich_task = cx.spawn(async move |this, cx| {
            // Short coalesce window so rapid filter tweaks don't fire wasted S2 batches.
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let cancel_bg = Arc::clone(&cancel);
            let result = cx
                .background_executor()
                .spawn(async move {
                    let updated = svc.enrich_metrics_batch_cancellable(
                        &paper_keys,
                        force,
                        Some(cancel_bg.as_ref()),
                    )?;
                    let map: HashMap<String, PreparedPaperCard> = updated
                        .into_iter()
                        .map(|p| {
                            let key = p.paper_key.clone();
                            (key, PreparedPaperCard::from_paper(p))
                        })
                        .collect();
                    Ok::<_, String>(map)
                })
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = this.update(cx, |pane, cx| {
                if pane.search_gen != seq {
                    return;
                }
                pane.enriching_metrics = false;
                match result {
                    Ok(mut map) => {
                        for item in &mut pane.results {
                            if let Some(fresh) = map.remove(item.paper.paper_key.as_str()) {
                                *item = fresh;
                            }
                        }
                    }
                    Err(err) if pane.warning.is_none() => pane.set_warning(Some(err), cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        });
    }

    fn force_refresh_single(&mut self, paper_key: String, cx: &mut Context<Self>) {
        let Some(svc) = self.service.clone() else {
            return;
        };
        if !self.refreshing_papers.insert(paper_key.clone()) {
            return;
        }
        let seq = self.search_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let key_bg = paper_key.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    svc.refresh_paper(&key_bg)
                        .map(|opt| opt.map(PreparedPaperCard::from_paper))
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.refreshing_papers.remove(&paper_key);
                if pane.search_gen == seq {
                    match res {
                        Ok(Some(fresh)) => {
                            for item in &mut pane.results {
                                if item.paper.paper_key == paper_key {
                                    *item = fresh.clone();
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(err) => pane.set_warning(Some(err), cx),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_bibtex(&mut self, paper_key: String, content: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(content));
        self.copied_bibtex = Some((paper_key.clone(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1800))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane
                    .copied_bibtex
                    .as_ref()
                    .is_some_and(|(k, t)| k == &paper_key && t.elapsed() >= Duration::from_millis(1700))
                {
                    pane.copied_bibtex = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn copy_cite_cmd(&mut self, cite_key: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(format!("\\cite{{{cite_key}}}")));
        self.copied_cite_cmd = Some((cite_key.clone(), Instant::now()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1800))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane
                    .copied_cite_cmd
                    .as_ref()
                    .is_some_and(|(k, t)| k == &cite_key && t.elapsed() >= Duration::from_millis(1700))
                {
                    pane.copied_cite_cmd = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_year_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.year_popover_open = !self.year_popover_open;
        self.year_popover_hovered = false;
        self.year_input_error = None;
        if self.year_popover_open {
            let from_text = self
                .filter
                .year_from
                .map(|y| y.to_string())
                .unwrap_or_default();
            let to_text = self
                .filter
                .year_to
                .map(|y| y.to_string())
                .unwrap_or_default();
            self.year_from_input
                .update(cx, |inp, cx| inp.set_value(from_text, window, cx));
            self.year_to_input
                .update(cx, |inp, cx| inp.set_value(to_text, window, cx));
        }
        cx.notify();
    }

    fn select_year_preset(&mut self, preset: YearFilter, cx: &mut Context<Self>) {
        let (from, to) = preset.bounds();
        self.year_filter = preset;
        self.filter.year_from = from;
        self.filter.year_to = to;
        self.year_popover_open = false;
        self.year_popover_hovered = false;
        self.year_input_error = None;
        self.rerun_active_query(false, cx);
    }

    fn apply_custom_year_range(&mut self, cx: &mut Context<Self>) {
        let from_raw = self.year_from_input.read(cx).value().to_string();
        let to_raw = self.year_to_input.read(cx).value().to_string();
        let max_year = chrono::Utc::now().year() + 1;
        match parse_custom_year_range(&from_raw, &to_raw, max_year) {
            Ok((None, None)) => self.select_year_preset(YearFilter::Any, cx),
            Ok((from, to)) => {
                self.year_filter = YearFilter::Custom { from, to };
                self.filter.year_from = from;
                self.filter.year_to = to;
                self.year_popover_open = false;
                self.year_popover_hovered = false;
                self.year_input_error = None;
                self.rerun_active_query(false, cx);
            }
            Err(_) => {
                self.year_input_error = Some(s::FILTER_YEAR_INVALID.get().to_owned());
                cx.notify();
            }
        }
    }

    fn rerun_active_query(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        if !self.active_query.trim().is_empty() {
            let q = self.active_query.clone();
            self.execute_search(q, force_refresh, cx);
        } else {
            cx.notify();
        }
    }

    fn open_cite_modal(&mut self, paper: Arc<Paper>, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_selection_ui();
        TextSelection::clear(window, cx);
        self.focus.focus(window, cx);
        self.cite_scroll.set_offset(point(px(0.), px(0.)));
        if self
            .bib_write_feedback
            .as_ref()
            .is_some_and(|f| f.paper_key != paper.paper_key)
        {
            self.bib_write_feedback = None;
        }
        self.cite_modal = Some(CiteModalState {
            paper_key: paper.paper_key.clone(),
            paper_title: paper.title.clone(),
            variants: bibtex_variants(&paper),
            use_arxiv_variant: false,
            paper,
        });
        cx.notify();
    }

    fn close_cite_modal(&mut self, cx: &mut Context<Self>) {
        if self.cite_modal.take().is_some() {
            cx.notify();
        }
    }

    fn dismiss_selection_ui(&mut self) {
        self.selection_toolbar = None;
        self.selection_toolbar_hovered = false;
        self.sel_press_origin = None;
        if self.translate.is_open() {
            self.translate.dismiss();
        }
    }
}

fn fg_alpha(hex: u32, alpha: f32) -> Rgba {
    let mut c = gpui_kit::rgb(hex);
    c.a = alpha;
    c
}

fn format_citations(n: i64) -> String {
    if n >= 1000 {
        let s = n.to_string();
        let mut out = String::with_capacity(s.len() + s.len() / 3);
        for (i, ch) in s.chars().rev().enumerate() {
            if i > 0 && i % 3 == 0 {
                out.push(',');
            }
            out.push(ch);
        }
        out.chars().rev().collect()
    } else {
        n.to_string()
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    let truncated = chars.next().is_some();
    if truncated {
        (format!("{collected}…"), true)
    } else {
        (collected, false)
    }
}

impl Render for ScholarPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self
            .selection_toolbar
            .as_ref()
            .is_some_and(|tb| tb.scroll_offset != self.scroll.offset())
        {
            self.selection_toolbar = None;
            self.selection_toolbar_hovered = false;
        }

        let palette = theme::palette();
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let border = fg_alpha(palette.border, if palette.is_dark() { 0.8 } else { 0.9 });
        let soft_bg = fg_alpha(palette.text, if palette.is_dark() { 0.055 } else { 0.04 });
        let hover_bg = gpui_kit::rgb(palette.hover);
        let chip_active_bg = fg_alpha(palette.accent, if palette.is_dark() { 0.2 } else { 0.12 });

        let search_focused = self.search_input.read(cx).focus_handle(cx).is_focused(window);
        let has_input = !self.search_input.read(cx).value().trim().is_empty();
        let has_query = !self.active_query.trim().is_empty();
        let ring_color = if search_focused {
            fg_alpha(palette.accent, 0.72)
        } else {
            border
        };

        let mode_label = match self.mode {
            SearchMode::Arxiv => s::MODE_ARXIV.get(),
            SearchMode::SemanticScholar => s::MODE_S2.get(),
        };
        let pane_entity = cx.entity();

        // 1. Top search bar with mode switcher + refresh + AI & Services shortcut.
        let mode_switcher = Button::new("scholar-mode-switch")
            .ghost()
            .compact()
            .h(px(28.))
            .px(SPACING.inset_compact)
            .rounded(RADIUS.chip)
            .text_size(px(12.))
            .text_color(accent)
            .bg(chip_active_bg)
            .label(mode_label)
            .folio_dropdown_menu({
                let entity = pane_entity.clone();
                let current_mode = self.mode;
                move |menu, _, _| {
                    let e1 = entity.clone();
                    let e2 = entity.clone();
                    menu.min_w(px(176.))
                        .item(
                            FolioMenuItem::new(s::MODE_ARXIV.get())
                                .icon(IconName::Library)
                                .checked(current_mode == SearchMode::Arxiv)
                                .on_click(move |_, window, cx| {
                                    e1.update(cx, |pane, cx| {
                                        pane.set_mode(SearchMode::Arxiv, window, cx)
                                    });
                                }),
                        )
                        .item(
                            FolioMenuItem::new(s::MODE_S2.get())
                                .icon(IconName::Globe)
                                .checked(current_mode == SearchMode::SemanticScholar)
                                .on_click(move |_, window, cx| {
                                    e2.update(cx, |pane, cx| {
                                        pane.set_mode(SearchMode::SemanticScholar, window, cx)
                                    });
                                }),
                        )
                }
            });

        let search_bar = crate::ui::focus_halo_shell(
            search_focused,
            fg_alpha(palette.accent, 0.14),
            RADIUS.card,
            div()
                .w_full()
                .h(px(40.))
                .px(SPACING.inline)
                .rounded(RADIUS.card)
                .bg(gpui_kit::rgb(palette.surface))
                .border_1()
                .border_color(ring_color)
                .flex()
                .items_center()
                .gap(SPACING.inline)
                .child(mode_switcher)
                .child(div().w(px(1.)).h(px(18.)).bg(border))
                .child(
                    crate::ui::icon(IconName::Search)
                        .size(px(15.))
                        .flex_shrink_0()
                        .text_color(muted),
                )
                .child(
                    Input::new(&self.search_input)
                        .appearance(false)
                        .bordered(false)
                        .flex_1()
                        .min_w_0()
                        .px(SPACING.none)
                        .py(SPACING.none)
                        .text_size(px(13.5))
                        .text_color(text),
                )
                .when(has_input, |bar| {
                    bar.child(
                        div()
                            .id("scholar-clear-search")
                            .size(px(22.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(muted)
                            .folio_tooltip("scholar-bar", s::TIP_CLEAR.get())
                            .hover(move |st| st.bg(hover_bg).text_color(text))
                            .on_click(cx.listener(|pane, _, window, cx| {
                                if let Some(prev) = pane.autocomplete_cancel.take() {
                                    prev.store(true, Ordering::Relaxed);
                                }
                                if let Some(prev) = pane.search_cancel.take() {
                                    prev.store(true, Ordering::Relaxed);
                                }
                                if let Some(prev) = pane.enrich_cancel.take() {
                                    prev.store(true, Ordering::Relaxed);
                                }
                                pane.search_input.update(cx, |input, cx| {
                                    input.set_value("", window, cx);
                                    input.focus(window, cx);
                                });
                                pane.autocomplete_items.clear();
                                pane.autocomplete_open = false;
                                pane.active_query.clear();
                                pane.results.clear();
                                pane.total_hint = None;
                                pane.searching_online = false;
                                pane.enriching_metrics = false;
                                pane.set_warning(None, cx);
                                cx.notify();
                            }))
                            .child(crate::ui::icon(IconName::Close).size(px(12.))),
                    )
                })
                .when(has_query, |bar| {
                    bar.child(with_folio_tooltip(
                        "scholar-refresh-search-tip",
                        "scholar-bar",
                        s::TIP_REFRESH_SEARCH.get(),
                        Button::new("scholar-refresh-search")
                            .ghost()
                            .compact()
                            .size(px(26.))
                            .rounded(RADIUS.chip)
                            .when(self.searching_online, |b| b.text_color(accent))
                            .icon(crate::ui::icon(IconName::RefreshCw).size(px(14.)))
                            .on_click(cx.listener(|pane, _, _, cx| {
                                if !pane.searching_online {
                                    pane.rerun_active_query(true, cx);
                                }
                            })),
                    ))
                })
                .child(with_folio_tooltip(
                    "scholar-settings-tip",
                    "scholar-bar",
                    s::TIP_OPEN_API_SETTINGS.get(),
                    Button::new("scholar-open-settings")
                        .ghost()
                        .compact()
                        .size(px(26.))
                        .rounded(RADIUS.chip)
                        .icon(crate::ui::icon(IconName::Settings).size(px(14.5)))
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(ScholarPaneEvent::OpenApiSettings);
                        })),
                )),
        )
        .w_full();

        // 2. Autocomplete popover (rendered directly under search bar when active).
        let autocomplete_panel = (self.autocomplete_open && !self.autocomplete_items.is_empty()).then(|| {
            let current_raw = self.search_input.read(cx).value().trim().to_owned();
            let items = self.autocomplete_items.clone();
            div()
                .w_full()
                .mt(SPACING.inline_tight)
                .p(SPACING.inline)
                .rounded(RADIUS.card)
                .bg(gpui_kit::rgb(palette.surface))
                .border_1()
                .border_color(border)
                .flex()
                .flex_col()
                .gap(SPACING.inline_tight)
                .child(
                    div()
                        .px(SPACING.inline)
                        .py(px(2.))
                        .text_size(px(11.5))
                        .font_semibold()
                        .text_color(muted)
                        .child(s::MATCHING_PAPERS.get()),
                )
                .children(items.into_iter().enumerate().map(|(idx, item)| {
                    let meta_line = match (item.authors_summary.is_empty(), item.year) {
                        (false, Some(y)) => format!("{} · {y}", item.authors_summary),
                        (false, None) => item.authors_summary.clone(),
                        (true, Some(y)) => y.to_string(),
                        (true, None) => item.arxiv_id.clone().unwrap_or_default(),
                    };
                    let item_click = item.clone();
                    div()
                        .id(SharedString::from(format!("scholar-ac-{idx}")))
                        .px(SPACING.inline)
                        .py(px(6.))
                        .rounded(RADIUS.control)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.stack)
                        .hover(move |st| st.bg(hover_bg))
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.select_autocomplete_item(&item_click, window, cx);
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .font_medium()
                                        .text_color(text)
                                        .text_ellipsis()
                                        .child(item.title),
                                )
                                .when(!meta_line.is_empty(), |col| {
                                    col.child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(muted)
                                            .text_ellipsis()
                                            .child(meta_line),
                                    )
                                }),
                        )
                        .when_some(item.citation_count, |row, cites| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(format_citations(cites)),
                            )
                        })
                }))
                .child(div().h(px(1.)).w_full().bg(border))
                .child(
                    div()
                        .id("scholar-ac-see-all")
                        .px(SPACING.inline)
                        .py(px(6.))
                        .rounded(RADIUS.control)
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .font_medium()
                        .text_color(accent)
                        .hover(move |st| st.bg(hover_bg))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.execute_search(current_raw.clone(), false, cx);
                        }))
                        .child(s::see_all_results(self.search_input.read(cx).value().trim())),
                )
        });

        // 3. Filter bar (shown when a query is active or results exist).
        let filter_bar = (has_query || !self.results.is_empty()).then(|| {
            self.render_filter_bar(palette, cx)
        });

        // 4. Main body: empty start screen OR results stream.
        let body: AnyElement = if let Some(err) = &self.init_error {
            div()
                .p(SPACING.inset_surface)
                .rounded(RADIUS.card)
                .bg(soft_bg)
                .text_size(px(13.))
                .text_color(gpui_kit::rgb(palette.danger))
                .child(format!("学术检索初始化失败：{err}"))
                .into_any_element()
        } else if !has_query && self.results.is_empty() {
            self.render_empty_state(palette, cx)
        } else if self.results.is_empty() {
            div()
                .py(SPACING.page)
                .flex()
                .flex_col()
                .items_center()
                .gap(SPACING.stack)
                .child(
                    div()
                        .text_size(px(13.5))
                        .text_color(muted)
                        .child(if self.searching_online {
                            s::STATUS_FETCHING_ONLINE.get()
                        } else {
                            s::NO_RESULTS.get()
                        }),
                )
                .into_any_element()
        } else {
            let cards: Vec<AnyElement> = self
                .results
                .iter()
                .enumerate()
                .map(|(idx, paper)| self.render_paper_card(idx, paper, palette, cx))
                .collect();
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .children(cards)
                .into_any_element()
        };

        div()
            .id("scholar-workbench-root")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(gpui_kit::rgb(palette.surface))
            .capture_any_mouse_down(cx.listener(|pane, event: &MouseDownEvent, _window, cx| {
                if event.button != MouseButton::Left {
                    return;
                }
                if pane.selection_toolbar_hovered
                    || pane.translate.is_hovered()
                    || pane.year_popover_hovered
                {
                    return;
                }
                let mut changed = false;
                if pane.year_popover_open {
                    pane.year_popover_open = false;
                    pane.year_input_error = None;
                    changed = true;
                }
                if pane.selection_toolbar.take().is_some() {
                    pane.selection_toolbar_hovered = false;
                    changed = true;
                }
                if pane.translate.is_open() {
                    pane.translate.dismiss();
                    changed = true;
                }
                if pane.cite_modal.is_none() {
                    pane.sel_press_origin = Some(event.position);
                } else {
                    pane.sel_press_origin = None;
                }
                if changed {
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|pane, event: &MouseUpEvent, window, cx| {
                if event.button != MouseButton::Left {
                    return;
                }
                let Some(start_pos) = pane.sel_press_origin.take() else {
                    return;
                };
                if pane.cite_modal.is_some() {
                    return;
                }
                let end_pos = event.position;
                let view = cx.entity().downgrade();
                window.defer(cx, move |window, cx| {
                    let selected = TextSelection::selected_text(window, cx);
                    let trimmed = selected.trim();
                    if trimmed.is_empty() {
                        return;
                    }
                    let _ = view.update(cx, |pane, cx| {
                        if pane.cite_modal.is_some() || pane.translate.is_hovered() {
                            return;
                        }
                        // Move focus away from the search input so Ctrl+C and Esc act on the selection.
                        pane.focus.focus(window, cx);
                        let mid_x = (start_pos.x + end_pos.x) * 0.5;
                        let top_y = start_pos.y.min(end_pos.y);
                        let bottom_y = start_pos.y.max(end_pos.y);
                        pane.selection_toolbar = Some(SelectionToolbarState {
                            text: trimmed.to_owned(),
                            pill_anchor: point(mid_x, top_y),
                            translate_anchor: point(start_pos.x.min(end_pos.x), bottom_y),
                            scroll_offset: pane.scroll.offset(),
                        });
                        cx.notify();
                    });
                });
            }))
            .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if pane.cite_modal.is_some() {
                        pane.close_cite_modal(cx);
                        cx.stop_propagation();
                    } else if pane.year_popover_open {
                        pane.year_popover_open = false;
                        pane.year_popover_hovered = false;
                        pane.year_input_error = None;
                        cx.notify();
                        cx.stop_propagation();
                    } else if pane.translate.is_open() {
                        pane.translate.dismiss();
                        cx.notify();
                        cx.stop_propagation();
                    } else if pane.selection_toolbar.take().is_some() {
                        pane.selection_toolbar_hovered = false;
                        TextSelection::clear(window, cx);
                        cx.notify();
                        cx.stop_propagation();
                    } else if pane.autocomplete_open {
                        pane.autocomplete_open = false;
                        cx.notify();
                        cx.stop_propagation();
                    }
                }
            }))
            .child(
                div()
                    .id("scholar-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .justify_center()
                            .px(SPACING.group)
                            .py(if has_query { SPACING.group } else { SPACING.page })
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .max_w(px(860.))
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.stack)
                                    .child(search_bar)
                                    .children(autocomplete_panel)
                                    .children(filter_bar)
                                    .when_some(self.warning.clone(), |col, warn| {
                                        col.child(
                                            div()
                                                .px(SPACING.inset)
                                                .py(px(6.))
                                                .rounded(RADIUS.control)
                                                .bg(fg_alpha(palette.danger, 0.08))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(SPACING.inline)
                                                .text_size(px(12.))
                                                .text_color(gpui_kit::rgb(palette.danger))
                                                .child(div().flex_1().min_w_0().child(warn))
                                                .child(
                                                    div()
                                                        .id("scholar-warning-close")
                                                        .size(px(20.))
                                                        .flex_shrink_0()
                                                        .rounded(RADIUS.chip)
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .cursor_pointer()
                                                        .text_color(fg_alpha(palette.danger, 0.72))
                                                        .hover(move |s| {
                                                            s.bg(fg_alpha(palette.danger, 0.14))
                                                                .text_color(gpui_kit::rgb(
                                                                    palette.danger,
                                                                ))
                                                        })
                                                        .folio_tooltip(
                                                            "scholar-warning",
                                                            crate::i18n::common::CLOSE.get(),
                                                        )
                                                        .on_click(cx.listener(|pane, _, _, cx| {
                                                            pane.clear_warning(cx);
                                                        }))
                                                        .child(
                                                            crate::ui::icon(IconName::Close)
                                                                .size(px(12.)),
                                                        ),
                                                ),
                                        )
                                    })
                                    .child(body),
                            ),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::ui::scrollbar_vertical(&self.scroll)),
            )
            .children(self.render_selection_toolbar(palette, cx))
            .children(self.translate.render(
                "scholar-translate",
                None,
                None,
                None,
                window,
                cx,
                |this| &mut this.translate,
            ))
            .when_some(self.cite_modal.clone(), |root, modal| {
                root.child(self.render_cite_modal(&modal, palette, cx))
            })
    }
}

impl ScholarPane {
    fn render_empty_state(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);

        let mut col = div()
            .w_full()
            .pt(SPACING.stack)
            .flex()
            .flex_col()
            .gap(SPACING.group);

        // Only render recent queries when data actually exists (UI_UX_DESIGN §1).
        if !self.recent_queries.is_empty() {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .px(SPACING.inline)
                            .text_size(px(12.))
                            .font_medium()
                            .text_color(muted)
                            .child(s::RECENT_SEARCHES.get()),
                    )
                    .children(self.recent_queries.iter().enumerate().map(|(idx, item)| {
                        let q_text = item.query.clone();
                        let q_mode = item.mode;
                        let mode_tag = match q_mode {
                            SearchMode::Arxiv => "arXiv",
                            SearchMode::SemanticScholar => "S2",
                        };
                        div()
                            .id(SharedString::from(format!("scholar-recent-{idx}")))
                            .h(px(32.))
                            .px(SPACING.inline)
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.stack)
                            .hover(move |st| st.bg(hover_bg))
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.mode = q_mode;
                                pane.search_input.update(cx, |input, cx| {
                                    input.set_value(q_text.clone(), window, cx);
                                });
                                pane.execute_search(q_text.clone(), false, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .min_w_0()
                                    .child(
                                        crate::ui::icon(IconName::Clock)
                                            .size(px(13.))
                                            .flex_shrink_0()
                                            .text_color(muted),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(text)
                                            .text_ellipsis()
                                            .child(item.query.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(mode_tag),
                            )
                    })),
            );
        }

        col.into_any_element()
    }

    fn render_filter_bar(&self, palette: Palette, cx: &mut Context<Self>) -> AnyElement {
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let soft_bg = fg_alpha(palette.text, if palette.is_dark() { 0.055 } else { 0.04 });
        let chip_active_bg = fg_alpha(palette.accent, if palette.is_dark() { 0.2 } else { 0.12 });
        let pane_entity = cx.entity();

        let cat_label = self
            .filter
            .category
            .as_deref()
            .unwrap_or(s::FILTER_CAT_ALL.get());
        let sort_label = match self.filter.sort_by {
            SortBy::Relevance => s::SORT_RELEVANCE.get(),
            SortBy::Newest => s::SORT_NEWEST.get(),
            SortBy::Citations => s::SORT_CITATIONS.get(),
        };

        let cat_btn = Button::new("scholar-filter-cat")
            .ghost()
            .compact()
            .h(px(26.))
            .px(SPACING.inset_compact)
            .rounded(RADIUS.chip)
            .bg(if self.filter.category.is_some() {
                chip_active_bg
            } else {
                soft_bg
            })
            .text_size(px(12.))
            .label(format!("{cat_label} ▾"))
            .folio_dropdown_menu({
                let entity = pane_entity.clone();
                let active_cat = self.filter.category.clone();
                move |mut menu, _, _| {
                    menu = menu.min_w(px(184.));
                    for (label, value) in CS_CATEGORIES {
                        let e = entity.clone();
                        let val = value.map(str::to_owned);
                        let checked = active_cat == val;
                        menu = menu.item(FolioMenuItem::new(*label).checked(checked).on_click(
                            move |_, _, cx| {
                                e.update(cx, |pane, cx| {
                                    pane.filter.category = val.clone();
                                    pane.rerun_active_query(false, cx);
                                });
                            },
                        ));
                    }
                    menu
                }
            });

        let year_label = self.year_filter.label();
        let year_active = self.year_filter != YearFilter::Any;
        let year_popover = self.year_popover_open.then(|| {
            let active = self.year_filter;
            let text_c = gpui_kit::rgb(palette.text);
            let hover_c = gpui_kit::rgb(palette.hover);
            let divider_c = palette.subtle_divider();
            let err_c = gpui_kit::rgb(if palette.is_dark() { 0xf87171 } else { 0xc53030 });
            let mut panel = div()
                .id("scholar-year-popover")
                .w(px(216.))
                .p(px(6.))
                .rounded(RADIUS.card)
                .bg(palette.elevated_surface())
                .border_1()
                .border_color(palette.card_border())
                .shadow(palette.popover_shadow())
                .flex()
                .flex_col()
                .gap(px(2.))
                .on_hover(cx.listener(|pane, hovered: &bool, _, _| {
                    pane.year_popover_hovered = *hovered;
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

            for preset in [
                YearFilter::Any,
                YearFilter::PastYear,
                YearFilter::Past3Years,
                YearFilter::Past5Years,
                YearFilter::Past10Years,
            ] {
                let checked = active == preset;
                panel = panel.child(
                    div()
                        .id(SharedString::from(format!("scholar-yr-preset-{preset:?}")))
                        .h(px(28.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.chip)
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(12.5))
                        .text_color(text_c)
                        .hover(move |st| st.bg(hover_c))
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.select_year_preset(preset, cx);
                        }))
                        .child(preset.label())
                        .when(checked, |row| {
                            row.child(
                                crate::ui::icon(IconName::Check)
                                    .size(px(13.))
                                    .text_color(accent),
                            )
                        }),
                );
            }

            panel = panel
                .child(div().my(px(4.)).h(px(1.)).w_full().bg(divider_c))
                .child(
                    div()
                        .px(SPACING.inset_compact)
                        .pt(px(2.))
                        .pb(px(4.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(muted)
                                .child(s::FILTER_YEAR_CUSTOM.get()),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(crate::ui::TextField::new(&self.year_from_input).compact()),
                                )
                                .child(div().text_size(px(12.)).text_color(muted).child("–"))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(crate::ui::TextField::new(&self.year_to_input).compact()),
                                )
                                .child(with_folio_tooltip(
                                    "scholar-year-apply-tip",
                                    "scholar-year-pop",
                                    s::FILTER_YEAR_APPLY.get(),
                                    Button::new("scholar-year-apply")
                                        .ghost()
                                        .compact()
                                        .size(px(26.))
                                        .rounded(RADIUS.chip)
                                        .bg(chip_active_bg)
                                        .text_color(accent)
                                        .icon(crate::ui::icon(IconName::Check).size(px(13.)))
                                        .on_click(cx.listener(|pane, _, _, cx| {
                                            pane.apply_custom_year_range(cx);
                                        })),
                                )),
                        )
                        .when_some(self.year_input_error.clone(), |col, err| {
                            col.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(err_c)
                                    .child(err),
                            )
                        }),
                );

            deferred(
                div()
                    .absolute()
                    .top(px(30.))
                    .left_0()
                    .child(panel),
            )
            .with_priority(20)
        });

        let year_btn = div()
            .id("scholar-year-wrap")
            .relative()
            .on_hover(cx.listener(|pane, hovered: &bool, _, _| {
                if pane.year_popover_open {
                    pane.year_popover_hovered = *hovered;
                }
            }))
            .child(
                Button::new("scholar-filter-year")
                    .ghost()
                    .compact()
                    .h(px(26.))
                    .px(SPACING.inset_compact)
                    .rounded(RADIUS.chip)
                    .bg(if year_active || self.year_popover_open {
                        chip_active_bg
                    } else {
                        soft_bg
                    })
                    .text_size(px(12.))
                    .label(format!("{year_label} ▾"))
                    .on_click(cx.listener(|pane, _, window, cx| {
                        pane.toggle_year_popover(window, cx);
                    })),
            )
            .children(year_popover);

        let sort_btn = Button::new("scholar-filter-sort")
            .ghost()
            .compact()
            .h(px(26.))
            .px(SPACING.inset_compact)
            .rounded(RADIUS.chip)
            .bg(soft_bg)
            .text_size(px(12.))
            .label(format!("{sort_label} ▾"))
            .folio_dropdown_menu({
                let entity = pane_entity.clone();
                let active = self.filter.sort_by;
                move |menu, _, _| {
                    let e1 = entity.clone();
                    let e2 = entity.clone();
                    let e3 = entity.clone();
                    menu.min_w(px(136.))
                        .item(
                            FolioMenuItem::new(s::SORT_RELEVANCE.get())
                                .checked(active == SortBy::Relevance)
                                .on_click(move |_, _, cx| {
                                    e1.update(cx, |pane, cx| {
                                        pane.filter.sort_by = SortBy::Relevance;
                                        pane.rerun_active_query(false, cx);
                                    });
                                }),
                        )
                        .item(
                            FolioMenuItem::new(s::SORT_NEWEST.get())
                                .checked(active == SortBy::Newest)
                                .on_click(move |_, _, cx| {
                                    e2.update(cx, |pane, cx| {
                                        pane.filter.sort_by = SortBy::Newest;
                                        pane.rerun_active_query(false, cx);
                                    });
                                }),
                        )
                        .item(
                            FolioMenuItem::new(s::SORT_CITATIONS.get())
                                .checked(active == SortBy::Citations)
                                .on_click(move |_, _, cx| {
                                    e3.update(cx, |pane, cx| {
                                        pane.filter.sort_by = SortBy::Citations;
                                        pane.rerun_active_query(false, cx);
                                    });
                                }),
                        )
                }
            });

        let pdf_toggle = Button::new("scholar-filter-pdf")
            .ghost()
            .compact()
            .h(px(26.))
            .px(SPACING.inset_compact)
            .rounded(RADIUS.chip)
            .bg(if self.filter.has_pdf_only {
                chip_active_bg
            } else {
                soft_bg
            })
            .text_size(px(12.))
            .when(self.filter.has_pdf_only, |b| b.text_color(accent))
            .label(s::FILTER_PDF_ONLY.get())
            .on_click(cx.listener(|pane, _, _, cx| {
                pane.filter.has_pdf_only = !pane.filter.has_pdf_only;
                pane.rerun_active_query(false, cx);
            }));

        let status_text = if self.searching_online {
            Some(s::STATUS_FETCHING_ONLINE.get().to_owned())
        } else if self.enriching_metrics {
            Some(s::STATUS_ENRICHING.get().to_owned())
        } else if !self.results.is_empty() {
            Some(s::results_count(self.results.len(), self.total_hint))
        } else {
            None
        };

        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline)
            .flex_wrap()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .flex_wrap()
                    .child(cat_btn)
                    .child(year_btn)
                    .child(sort_btn)
                    .child(pdf_toggle),
            )
            .when_some(status_text, |bar, label| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline_tight)
                        .text_size(px(12.))
                        .text_color(if self.searching_online || self.enriching_metrics {
                            accent
                        } else {
                            muted
                        })
                        .child(label),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod year_filter_tests {
    use super::parse_custom_year_range;

    #[test]
    fn parses_open_closed_swapped_and_invalid_year_ranges() {
        assert_eq!(parse_custom_year_range("", "", 2028), Ok((None, None)));
        assert_eq!(parse_custom_year_range("2018", "", 2028), Ok((Some(2018), None)));
        assert_eq!(parse_custom_year_range("", "2022", 2028), Ok((None, Some(2022))));
        assert_eq!(
            parse_custom_year_range("2018", "2024", 2028),
            Ok((Some(2018), Some(2024)))
        );
        // Reversed range auto-normalizes cleanly.
        assert_eq!(
            parse_custom_year_range("2025", "2019", 2028),
            Ok((Some(2019), Some(2025)))
        );
        assert!(parse_custom_year_range("20", "", 2028).is_err());
        assert!(parse_custom_year_range("abcd", "", 2028).is_err());
        assert!(parse_custom_year_range("1800", "", 2028).is_err());
    }
}
