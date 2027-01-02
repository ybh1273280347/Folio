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
        ActiveTheme as _,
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
    paper_key: String,
    paper_title: String,
    variants: BibtexVariants,
    use_arxiv_variant: bool,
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
enum YearPreset {
    Any,
    PastYear,
    Past3Years,
    Past5Years,
    Since2020,
}

impl YearPreset {
    fn label(self) -> &'static str {
        match self {
            Self::Any => s::FILTER_YEAR_ALL.get(),
            Self::PastYear => s::FILTER_YEAR_1Y.get(),
            Self::Past3Years => s::FILTER_YEAR_3Y.get(),
            Self::Past5Years => s::FILTER_YEAR_5Y.get(),
            Self::Since2020 => s::FILTER_YEAR_2020.get(),
        }
    }

    fn year_from(self) -> Option<i32> {
        let now_year = chrono::Utc::now().year();
        match self {
            Self::Any => None,
            Self::PastYear => Some(now_year - 1),
            Self::Past3Years => Some(now_year - 3),
            Self::Past5Years => Some(now_year - 5),
            Self::Since2020 => Some(2020),
        }
    }
}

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
    year_preset: YearPreset,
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
    search_gen: u64,
    search_cancel: Option<Arc<AtomicBool>>,
    enrich_cancel: Option<Arc<AtomicBool>>,
    search_task: Task<()>,
    enrich_task: Task<()>,

    expanded_cards: HashSet<String>,
    expanded_authors: HashSet<String>,
    copied_bibtex: Option<(String, Instant)>,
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (service, init_error) = match storage::scholar_db_path()
            .map_err(|e| e.to_string())
            .and_then(|path| {
                let key = (!initial_settings.s2_api_key.trim().is_empty())
                    .then(|| initial_settings.s2_api_key.clone());
                ScholarService::open(path, key).map(Arc::new)
            }) {
            Ok(svc) => (Some(svc), None),
            Err(err) => (None, Some(err)),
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
            year_preset: YearPreset::Any,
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
            search_gen: 0,
            search_cancel: None,
            enrich_cancel: None,
            search_task: Task::ready(()),
            enrich_task: Task::ready(()),
            expanded_cards: HashSet::new(),
            expanded_authors: HashSet::new(),
            copied_bibtex: None,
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

    pub fn service(&self) -> Option<Arc<ScholarService>> {
        self.service.clone()
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn refresh_locale(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match self.mode {
            SearchMode::Arxiv => s::SEARCH_PLACEHOLDER_LOCAL.get(),
            SearchMode::SemanticScholar => s::SEARCH_PLACEHOLDER_S2.get(),
        };
        self.search_input
            .update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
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
        if let Some(svc) = self.service.clone() {
            let key_bg = paper_key.to_owned();
            cx.background_executor()
                .spawn(async move {
                    let _ = svc.set_latex_source_status(&key_bg, LatexSourceStatus::PdfOnly);
                })
                .detach();
        }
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
        if trimmed.len() < 2 {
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
        self.autocomplete_open = false;
        self.warning = None;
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

        self.search_gen = self.search_gen.wrapping_add(1);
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
                    let recents = imm_svc.record_and_list_recent_queries(&recent_text, mode, 6).ok();
                    (imm, recents)
                })
                .await;

            if cancel.load(Ordering::Relaxed) {
                return;
            }

            let mut need_online = force_refresh;
            let mut enrich_keys = Vec::new();
            let _ = this.update(cx, |pane, cx| {
                if let Some(recents) = recents {
                    pane.recent_queries = recents;
                }
                if pane.search_gen != seq {
                    return;
                }
                match immediate {
                    Ok((prepared, total_hint, warning, needs_supp, stale, keys)) => {
                        pane.results = prepared;
                        pane.total_hint = total_hint;
                        pane.warning = warning;
                        need_online = force_refresh || needs_supp || stale;
                        enrich_keys = keys;
                        pane.searching_online = need_online;
                    }
                    Err(err) => {
                        pane.warning = Some(err);
                        pane.searching_online = false;
                    }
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
                        if !prepared.is_empty() || pane.results.is_empty() {
                            pane.results = prepared;
                            pane.total_hint = total_hint;
                            if !new_enrich.is_empty() {
                                pane.trigger_batch_enrichment(new_enrich, force_refresh, cx);
                            }
                        }
                        if warning.is_some() {
                            pane.warning = warning;
                        }
                    }
                    Err(err) => {
                        pane.warning = Some(err);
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
                if let Ok(mut map) = result
                    && !map.is_empty()
                {
                    for item in &mut pane.results {
                        if let Some(fresh) = map.remove(item.paper.paper_key.as_str()) {
                            *item = fresh;
                        }
                    }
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
                if let Ok(Some(fresh)) = res {
                    for item in &mut pane.results {
                        if item.paper.paper_key == paper_key {
                            *item = fresh.clone();
                        }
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

    fn rerun_active_query(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        if !self.active_query.trim().is_empty() {
            let q = self.active_query.clone();
            self.execute_search(q, force_refresh, cx);
        } else {
            cx.notify();
        }
    }

    fn open_cite_modal(&mut self, paper: &Paper, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_selection_ui();
        TextSelection::clear(window, cx);
        self.focus.focus(window, cx);
        self.cite_scroll.set_offset(point(px(0.), px(0.)));
        self.cite_modal = Some(CiteModalState {
            paper_key: paper.paper_key.clone(),
            paper_title: paper.title.clone(),
            variants: bibtex_variants(paper),
            use_arxiv_variant: false,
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
                                pane.warning = None;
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
                .flex()
                .flex_col()
                .gap(SPACING.stack)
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
                if pane.selection_toolbar_hovered || pane.translate.is_hovered() {
                    return;
                }
                let mut changed = false;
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
                            .flex()
                            .justify_center()
                            .px(SPACING.group)
                            .py(if has_query { SPACING.group } else { SPACING.page })
                            .child(
                                div()
                                    .w_full()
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
                                                .text_size(px(12.))
                                                .text_color(gpui_kit::rgb(palette.danger))
                                                .child(warn),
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

        let year_btn = Button::new("scholar-filter-year")
            .ghost()
            .compact()
            .h(px(26.))
            .px(SPACING.inset_compact)
            .rounded(RADIUS.chip)
            .bg(if self.year_preset != YearPreset::Any {
                chip_active_bg
            } else {
                soft_bg
            })
            .text_size(px(12.))
            .label(format!("{} ▾", self.year_preset.label()))
            .folio_dropdown_menu({
                let entity = pane_entity.clone();
                let active = self.year_preset;
                move |mut menu, _, _| {
                    menu = menu.min_w(px(140.));
                    for preset in [
                        YearPreset::Any,
                        YearPreset::PastYear,
                        YearPreset::Past3Years,
                        YearPreset::Past5Years,
                        YearPreset::Since2020,
                    ] {
                        let e = entity.clone();
                        menu = menu.item(
                            FolioMenuItem::new(preset.label())
                                .checked(active == preset)
                                .on_click(move |_, _, cx| {
                                    e.update(cx, |pane, cx| {
                                        pane.year_preset = preset;
                                        pane.filter.year_from = preset.year_from();
                                        pane.rerun_active_query(false, cx);
                                    });
                                }),
                        );
                    }
                    menu
                }
            });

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

    fn render_paper_card(
        &self,
        idx: usize,
        card_data: &PreparedPaperCard,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let paper = &card_data.paper;
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let border = fg_alpha(palette.border, if palette.is_dark() { 0.55 } else { 0.72 });
        let card_hover = fg_alpha(palette.text, if palette.is_dark() { 0.035 } else { 0.025 });
        let soft_bg = fg_alpha(palette.text, if palette.is_dark() { 0.06 } else { 0.045 });
        let chip_accent_bg = fg_alpha(palette.accent, if palette.is_dark() { 0.18 } else { 0.1 });
        let hover_bg = gpui_kit::rgb(palette.hover);

        let key = paper.paper_key.as_str();
        let expanded = self.expanded_cards.contains(key);
        let authors_expanded = self.expanded_authors.contains(key);
        let is_busy = self.busy_downloads.contains(key);
        let is_refreshing = self.refreshing_papers.contains(key);

        let imported_pdf_rel = self.imported_pdfs.get(key).cloned().or_else(|| {
            paper
                .arxiv_id
                .as_deref()
                .and_then(|id| self.imported_pdfs.get(id).cloned())
        });
        let imported_latex_rel = self.imported_latex.get(key).cloned().or_else(|| {
            paper
                .arxiv_id
                .as_deref()
                .and_then(|id| self.imported_latex.get(id).cloned())
        });
        let has_imported = imported_pdf_rel.is_some() || imported_latex_rel.is_some();

        let shown_authors = if authors_expanded {
            card_data.authors_full.clone()
        } else {
            card_data.authors_short.clone()
        };
        let hidden_authors = if authors_expanded {
            0
        } else {
            card_data.hidden_authors
        };

        let pane_entity = cx.entity();

        let mut card = div()
            .id(SharedString::from(format!("scholar-card-{idx}")))
            .w_full()
            .p(SPACING.inset_surface)
            .rounded(RADIUS.card)
            .border_1()
            .border_color(border)
            .flex()
            .flex_col()
            .gap(SPACING.inline)
            .hover(move |st| st.bg(card_hover));

        // Row 1: Title (selectable) + imported status dot
        let card_uid = format!("{}-{idx}-{}", self.search_gen, card_data.paper_key);
        card = card.child(
            div()
                .w_full()
                .flex()
                .items_start()
                .justify_between()
                .gap(SPACING.stack)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(15.))
                        .line_height(relative(1.4))
                        .font_semibold()
                        .text_color(text)
                        .cursor(CursorStyle::IBeam)
                        .child(
                            SelectableText::new(
                                SharedString::from(format!("scholar-title-text-{card_uid}")),
                                card_data.title.clone(),
                            )
                            .in_paint_order(),
                        ),
                )
                .when(has_imported, |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .pt(px(3.))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child(div().size(px(6.)).rounded_full().bg(gpui_kit::rgb(0x22c55e)))
                            .child(s::BADGE_IMPORTED.get()),
                    )
                }),
        );

        // Row 2: Authors (selectable, expandable if >6)
        if !shown_authors.is_empty() {
            let auth_key = card_data.paper_key.clone();
            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(SPACING.inline_tight)
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child(
                        div()
                            .cursor(CursorStyle::IBeam)
                            .child(
                                SelectableText::new(
                                    SharedString::from(format!(
                                        "scholar-authors-text-{card_uid}-{authors_expanded}"
                                    )),
                                    shown_authors,
                                )
                                .in_paint_order(),
                            ),
                    )
                    .when(hidden_authors > 0, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("scholar-more-auth-{idx}")))
                                .px(px(5.))
                                .rounded(RADIUS.chip)
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .text_color(accent)
                                .hover(move |st| st.bg(hover_bg))
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    pane.expanded_authors.insert(auth_key.to_string());
                                    cx.notify();
                                }))
                                .child(format!("+{hidden_authors}")),
                        )
                    }),
            );
        }

        // Row 3: Metadata line (selectable)
        if !card_data.meta_line.is_empty() {
            card = card.child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .cursor(CursorStyle::IBeam)
                    .child(
                        SelectableText::new(
                            SharedString::from(format!("scholar-meta-text-{card_uid}")),
                            card_data.meta_line.clone(),
                        )
                        .in_paint_order(),
                    ),
            );
        }

        // Row 4: TLDR (selectable, rendered on demand only when present)
        if let Some(tldr) = &card_data.tldr {
            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .flex_shrink_0()
                            .mt(px(2.))
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(chip_accent_bg)
                            .text_size(px(10.5))
                            .font_semibold()
                            .text_color(accent)
                            .child("TLDR"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .line_height(relative(1.48))
                            .text_color(text)
                            .cursor(CursorStyle::IBeam)
                            .child(
                                SelectableText::new(
                                    SharedString::from(format!("scholar-tldr-text-{card_uid}")),
                                    tldr.clone(),
                                )
                                .in_paint_order(),
                            ),
                    ),
            );
        }

        // Row 5: Abstract (selectable, 3-line preview, click link to expand/collapse in place)
        let has_extras = card_data.extras_line.is_some();
        if let Some(display_abs) = if expanded {
            card_data.abstract_full.clone()
        } else {
            card_data.abstract_preview.clone()
        } {
            let show_toggle = card_data.abstract_truncated || has_extras;
            let exp_key = card_data.paper_key.clone();
            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .w_full()
                            .text_size(px(12.5))
                            .line_height(relative(1.52))
                            .text_color(fg_alpha(palette.text, 0.86))
                            .cursor(CursorStyle::IBeam)
                            .child(
                                SelectableText::new(
                                    SharedString::from(format!(
                                        "scholar-abs-text-{card_uid}-{expanded}"
                                    )),
                                    display_abs,
                                )
                                .in_paint_order(),
                            ),
                    )
                    .when(show_toggle, |col| {
                        col.child(
                            div()
                                .id(SharedString::from(format!("scholar-expand-{idx}")))
                                .w(px(56.))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(accent)
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    if !pane.expanded_cards.remove(exp_key.as_ref()) {
                                        pane.expanded_cards.insert(exp_key.to_string());
                                    }
                                    cx.notify();
                                }))
                                .child(if expanded {
                                    s::BTN_COLLAPSE.get()
                                } else {
                                    s::BTN_EXPAND.get()
                                }),
                        )
                    }),
            );
        }

        // Expanded extra metadata (DOI, comments)
        if expanded
            && let Some(extras) = &card_data.extras_line
        {
            card = card.child(
                div()
                    .pt(px(2.))
                    .text_size(px(11.5))
                    .text_color(muted)
                    .cursor(CursorStyle::IBeam)
                    .child(
                        SelectableText::new(
                            SharedString::from(format!("scholar-extras-text-{card_uid}")),
                            extras.clone(),
                        )
                        .in_paint_order(),
                    ),
            );
        }

        // Row 6: Quick action bar
        let mut actions_left = div()
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .flex_wrap();

        // Citation badge ONLY when known (never show fake 0 before queried).
        if let Some(cites_label) = &card_data.citations_label {
            actions_left = actions_left.child(
                div()
                    .h(px(26.))
                    .px(SPACING.inline)
                    .rounded(RADIUS.chip)
                    .bg(soft_bg)
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .font_medium()
                    .text_color(text)
                    .child(
                        gpui_kit::component::Icon::empty()
                            .path("icons/folio-quote.svg")
                            .size(px(12.))
                            .text_color(muted),
                    )
                    .child(cites_label.clone()),
            );
        }

        // Quick action 1: Cite (opens BibTeX preview modal)
        let paper_for_cite = Arc::clone(paper);
        actions_left = actions_left.child(
            Button::new(SharedString::from(format!("scholar-cite-{idx}")))
                .ghost()
                .compact()
                .h(px(26.))
                .px(SPACING.inline)
                .rounded(RADIUS.chip)
                .bg(soft_bg)
                .text_size(px(12.))
                .icon(
                    gpui_kit::component::Icon::empty()
                        .path("icons/folio-quote.svg")
                        .size(px(12.)),
                )
                .label(s::BTN_CITE.get())
                .on_click(cx.listener(move |pane, _, window, cx| {
                    pane.open_cite_modal(&paper_for_cite, window, cx);
                })),
        );

        // Quick action 2: Import / Open PDF
        if let Some(rel_pdf) = imported_pdf_rel {
            let rel_open = rel_pdf.clone();
            let rel_split = rel_pdf.clone();
            actions_left = actions_left.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(
                        Button::new(SharedString::from(format!("scholar-open-pdf-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .px(SPACING.inline)
                            .rounded(RADIUS.chip)
                            .bg(chip_accent_bg)
                            .text_size(px(12.))
                            .text_color(accent)
                            .icon(crate::ui::icon(IconName::BookOpenText).size(px(12.5)))
                            .label(s::BTN_OPEN_PDF.get())
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ScholarPaneEvent::OpenImportedFile {
                                    rel_path: rel_open.clone(),
                                    split: false,
                                });
                            })),
                    )
                    .child(with_folio_tooltip(
                        SharedString::from(format!("scholar-split-pdf-tip-{idx}")),
                        "scholar-card",
                        s::BTN_OPEN_SPLIT.get(),
                        Button::new(SharedString::from(format!("scholar-split-pdf-{idx}")))
                            .ghost()
                            .compact()
                            .size(px(26.))
                            .rounded(RADIUS.chip)
                            .icon(crate::ui::icon(IconName::Columns2).size(px(13.)))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ScholarPaneEvent::OpenImportedFile {
                                    rel_path: rel_split.clone(),
                                    split: true,
                                });
                            })),
                    )),
            );
        } else if card_data.has_pdf {
            let p_default = Arc::clone(paper);
            let p_custom = Arc::clone(paper);
            let e = pane_entity.clone();
            actions_left = actions_left.child(
                div()
                    .flex()
                    .items_center()
                    .rounded(RADIUS.chip)
                    .bg(soft_bg)
                    .child(
                        Button::new(SharedString::from(format!("scholar-dl-pdf-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .px(SPACING.inline)
                            .rounded(RADIUS.chip)
                            .text_size(px(12.))
                            .icon(crate::ui::icon(IconName::FileDown).size(px(12.5)))
                            .label(if is_busy {
                                s::BTN_DOWNLOADING.get()
                            } else {
                                s::BTN_IMPORT_PDF.get()
                            })
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                if pane.busy_downloads.contains(&p_default.paper_key) {
                                    return;
                                }
                                cx.emit(ScholarPaneEvent::ImportPdf {
                                    paper: Arc::clone(&p_default),
                                    custom_dir: false,
                                });
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("scholar-pdf-menu-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .w(px(20.))
                            .rounded(RADIUS.chip)
                            .icon(crate::ui::icon(IconName::ChevronDown).size(px(11.)))
                            .folio_dropdown_menu(move |menu, _, _| {
                                let e1 = e.clone();
                                let p1 = Arc::clone(&p_custom);
                                menu.min_w(px(156.)).item(
                                    FolioMenuItem::new(s::BTN_IMPORT_PDF_TO.get())
                                        .icon(IconName::FolderOpen)
                                        .on_click(move |_, _, cx| {
                                            e1.update(cx, |_, cx| {
                                                cx.emit(ScholarPaneEvent::ImportPdf {
                                                    paper: Arc::clone(&p1),
                                                    custom_dir: true,
                                                });
                                            });
                                        }),
                                )
                            }),
                    ),
            );
        }

        // Quick action 3: Import / Open LaTeX source (only when arXiv & not known pdf_only)
        if let Some(rel_tex) = imported_latex_rel {
            actions_left = actions_left.child(
                Button::new(SharedString::from(format!("scholar-open-tex-{idx}")))
                    .ghost()
                    .compact()
                    .h(px(26.))
                    .px(SPACING.inline)
                    .rounded(RADIUS.chip)
                    .bg(chip_accent_bg)
                    .text_size(px(12.))
                    .text_color(accent)
                    .icon(crate::ui::icon(IconName::FileCode).size(px(12.5)))
                    .label(s::BTN_OPEN_LATEX.get())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ScholarPaneEvent::OpenImportedFile {
                            rel_path: rel_tex.clone(),
                            split: false,
                        });
                    })),
            );
        } else if card_data.has_latex {
            let p_default = Arc::clone(paper);
            let p_proj = Arc::clone(paper);
            let p_custom = Arc::clone(paper);
            let e = pane_entity.clone();
            actions_left = actions_left.child(
                div()
                    .flex()
                    .items_center()
                    .rounded(RADIUS.chip)
                    .bg(soft_bg)
                    .child(
                        Button::new(SharedString::from(format!("scholar-dl-tex-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .px(SPACING.inline)
                            .rounded(RADIUS.chip)
                            .text_size(px(12.))
                            .icon(crate::ui::icon(IconName::FileCode).size(px(12.5)))
                            .label(if is_busy {
                                s::BTN_DOWNLOADING.get()
                            } else {
                                s::BTN_IMPORT_LATEX.get()
                            })
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                if pane.busy_downloads.contains(&p_default.paper_key) {
                                    return;
                                }
                                cx.emit(ScholarPaneEvent::ImportLatex {
                                    paper: Arc::clone(&p_default),
                                    as_new_project: false,
                                    custom_dir: false,
                                });
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("scholar-tex-menu-{idx}")))
                            .ghost()
                            .compact()
                            .h(px(26.))
                            .w(px(20.))
                            .rounded(RADIUS.chip)
                            .icon(crate::ui::icon(IconName::ChevronDown).size(px(11.)))
                            .folio_dropdown_menu(move |menu, _, _| {
                                let e1 = e.clone();
                                let e2 = e.clone();
                                let p1 = Arc::clone(&p_proj);
                                let p2 = Arc::clone(&p_custom);
                                menu.min_w(px(196.))
                                    .item(
                                        FolioMenuItem::new(s::BTN_IMPORT_LATEX_PROJECT.get())
                                            .icon(IconName::FolderPlus)
                                            .on_click(move |_, _, cx| {
                                                e1.update(cx, |_, cx| {
                                                    cx.emit(ScholarPaneEvent::ImportLatex {
                                                        paper: Arc::clone(&p1),
                                                        as_new_project: true,
                                                        custom_dir: true,
                                                    });
                                                });
                                            }),
                                    )
                                    .item(
                                        FolioMenuItem::new(s::BTN_IMPORT_LATEX_TO.get())
                                            .icon(IconName::FolderOpen)
                                            .on_click(move |_, _, cx| {
                                                e2.update(cx, |_, cx| {
                                                    cx.emit(ScholarPaneEvent::ImportLatex {
                                                        paper: Arc::clone(&p2),
                                                        as_new_project: false,
                                                        custom_dir: true,
                                                    });
                                                });
                                            }),
                                    )
                            }),
                    ),
            );
        }

        // Right-aligned pure icon buttons + Tooltips (UI_UX_DESIGN §4)
        let mut actions_right = div().flex().items_center().gap(px(2.)).flex_shrink_0();
        if let Some(web_url) = card_data.web_url.clone() {
            actions_right = actions_right.child(with_folio_tooltip(
                SharedString::from(format!("scholar-ext-tip-{idx}")),
                "scholar-card",
                s::TIP_OPEN_BROWSER.get(),
                Button::new(SharedString::from(format!("scholar-ext-{idx}")))
                    .ghost()
                    .compact()
                    .size(px(26.))
                    .rounded(RADIUS.chip)
                    .icon(crate::ui::icon(IconName::ExternalLink).size(px(13.)))
                    .on_click(move |_, _, cx| {
                        cx.open_url(&web_url);
                    }),
            ));
        }
        let refresh_key = card_data.paper_key.clone();
        actions_right = actions_right.child(with_folio_tooltip(
            SharedString::from(format!("scholar-refresh-tip-{idx}")),
            "scholar-card",
            s::TIP_REFRESH_PAPER.get(),
            Button::new(SharedString::from(format!("scholar-refresh-{idx}")))
                .ghost()
                .compact()
                .size(px(26.))
                .rounded(RADIUS.chip)
                .when(is_refreshing, |b| b.text_color(accent))
                .icon(crate::ui::icon(IconName::RefreshCw).size(px(13.)))
                .on_click(cx.listener(move |pane, _, _, cx| {
                    pane.force_refresh_single(refresh_key.to_string(), cx);
                })),
        ));

        card = card.child(
            div()
                .w_full()
                .pt(px(2.))
                .flex()
                .items_center()
                .justify_between()
                .gap(SPACING.inline)
                .child(actions_left)
                .child(actions_right),
        );

        card.into_any_element()
    }

    fn render_selection_toolbar(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let sel = self.selection_toolbar.as_ref()?;
        let hover_bg = gpui_kit::rgb(palette.hover);
        let text_color = gpui_kit::rgb(palette.text);
        let translate_text = sel.text.clone();
        let copy_text = sel.text.clone();
        let translate_anchor = sel.translate_anchor;

        let pill = div()
            .id("scholar-sel-pill")
            .px(px(4.))
            .py(px(3.))
            .rounded(RADIUS.card)
            .bg(palette.elevated_surface())
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.popover_shadow())
            .flex()
            .items_center()
            .gap(px(2.))
            .occlude()
            .keep_text_selection("scholar-sel-keep")
            .on_hover(cx.listener(|pane, hovered: &bool, _, _| {
                pane.selection_toolbar_hovered = *hovered;
            }))
            .child(
                div()
                    .id("scholar-sel-translate")
                    .size(px(26.))
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .folio_tooltip("scholar-selection", i18n_media::TRANSLATE_TITLE.get())
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        pane.selection_toolbar = None;
                        pane.selection_toolbar_hovered = false;
                        TranslatePopover::open_and_translate(
                            pane,
                            translate_text.clone(),
                            Some(translate_anchor),
                            cx,
                            |this| &mut this.translate,
                        );
                    }))
                    .child(crate::ui::icon(IconName::Languages).size(px(14.))),
            )
            .child(
                div()
                    .id("scholar-sel-copy")
                    .size(px(26.))
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(text_color)
                    .hover(move |s| s.bg(hover_bg))
                    .folio_tooltip("scholar-selection", i18n_common::COPY.get())
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                        pane.selection_toolbar = None;
                        pane.selection_toolbar_hovered = false;
                        TextSelection::clear(window, cx);
                        cx.notify();
                    }))
                    .child(crate::ui::icon(IconName::Copy).size(px(13.5))),
            );

        let pos = point(
            (sel.pill_anchor.x - px(32.)).max(px(12.)),
            (sel.pill_anchor.y - px(40.)).max(px(8.)),
        );
        Some(
            deferred(
                anchored()
                    .position(pos)
                    .child(crate::ui::popover_enter(
                        pill,
                        "scholar-sel-pill-pop",
                        crate::ui::PopoverDirection::Up,
                    )),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn render_cite_modal(
        &self,
        modal: &CiteModalState,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = gpui_kit::rgb(palette.text);
        let muted = gpui_kit::rgb(palette.muted);
        let accent = gpui_kit::rgb(palette.accent);
        let border = fg_alpha(palette.border, if palette.is_dark() { 0.8 } else { 0.9 });
        let code_bg = fg_alpha(palette.text, if palette.is_dark() { 0.06 } else { 0.035 });
        let chip_active_bg = fg_alpha(palette.accent, if palette.is_dark() { 0.2 } else { 0.12 });
        let soft_bg = fg_alpha(palette.text, if palette.is_dark() { 0.07 } else { 0.05 });

        let has_alt = modal.variants.preferred_is_official
            && modal.variants.preferred != modal.variants.arxiv_or_generated;
        let bibtex_text = if has_alt && modal.use_arxiv_variant {
            modal.variants.arxiv_or_generated.clone()
        } else {
            modal.variants.preferred.clone()
        };
        let is_copied = self
            .copied_bibtex
            .as_ref()
            .is_some_and(|(k, _)| k == &modal.paper_key);

        let copy_key = modal.paper_key.clone();
        let copy_content = bibtex_text.clone();

        div()
            .id("scholar-cite-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .bg(hsla(0., 0., 0., if palette.is_dark() { 0.55 } else { 0.32 }))
            .flex()
            .items_center()
            .justify_center()
            .p(SPACING.group)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|pane, _, _, cx| {
                pane.close_cite_modal(cx);
            }))
            .child(
                div()
                    .id("scholar-cite-dialog")
                    .w_full()
                    .max_w(px(620.))
                    .p(SPACING.inset_surface)
                    .rounded(RADIUS.card)
                    .bg(gpui_kit::rgb(palette.surface))
                    .border_1()
                    .border_color(border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(SPACING.stack)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_semibold()
                                            .text_color(text)
                                            .child(s::CITE_MODAL_TITLE.get()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(muted)
                                            .text_ellipsis()
                                            .child(modal.paper_title.clone()),
                                    ),
                            )
                            .child(
                                Button::new("scholar-cite-close")
                                    .ghost()
                                    .compact()
                                    .size(px(26.))
                                    .rounded(RADIUS.chip)
                                    .icon(crate::ui::icon(IconName::Close).size(px(14.)))
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.close_cite_modal(cx);
                                    })),
                            ),
                    )
                    .when(has_alt, |col| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    Button::new("scholar-cite-var-official")
                                        .ghost()
                                        .compact()
                                        .h(px(26.))
                                        .px(SPACING.inset_compact)
                                        .rounded(RADIUS.chip)
                                        .bg(if !modal.use_arxiv_variant {
                                            chip_active_bg
                                        } else {
                                            soft_bg
                                        })
                                        .when(!modal.use_arxiv_variant, |b| b.text_color(accent))
                                        .text_size(px(12.))
                                        .label(s::CITE_VARIANT_OFFICIAL.get())
                                        .on_click(cx.listener(|pane, _, _, cx| {
                                            if let Some(m) = pane.cite_modal.as_mut() {
                                                m.use_arxiv_variant = false;
                                                cx.notify();
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("scholar-cite-var-arxiv")
                                        .ghost()
                                        .compact()
                                        .h(px(26.))
                                        .px(SPACING.inset_compact)
                                        .rounded(RADIUS.chip)
                                        .bg(if modal.use_arxiv_variant {
                                            chip_active_bg
                                        } else {
                                            soft_bg
                                        })
                                        .when(modal.use_arxiv_variant, |b| b.text_color(accent))
                                        .text_size(px(12.))
                                        .label(s::CITE_VARIANT_ARXIV.get())
                                        .on_click(cx.listener(|pane, _, _, cx| {
                                            if let Some(m) = pane.cite_modal.as_mut() {
                                                m.use_arxiv_variant = true;
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .max_h(px(280.))
                            .rounded(RADIUS.control)
                            .bg(code_bg)
                            .border_1()
                            .border_color(border)
                            .child(
                                div()
                                    .id("scholar-cite-bibtex-scroll")
                                    .w_full()
                                    .max_h(px(280.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.cite_scroll)
                                    .p(SPACING.inset)
                                    .text_size(px(12.5))
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_color(text)
                                    .cursor(CursorStyle::IBeam)
                                    .child(SelectableText::new(
                                        SharedString::from(format!(
                                            "scholar-cite-bibtex-{}-{}",
                                            modal.paper_key, modal.use_arxiv_variant
                                        )),
                                        bibtex_text,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("scholar-cite-copy")
                                    .ghost()
                                    .compact()
                                    .h(px(30.))
                                    .px(SPACING.inset)
                                    .rounded(RADIUS.control)
                                    .bg(if is_copied {
                                        fg_alpha(0x22c55e, 0.14)
                                    } else {
                                        chip_active_bg
                                    })
                                    .text_size(px(12.5))
                                    .text_color(if is_copied {
                                        gpui_kit::rgb(0x22c55e)
                                    } else {
                                        accent
                                    })
                                    .icon(
                                        crate::ui::icon(if is_copied {
                                            IconName::Check
                                        } else {
                                            IconName::Copy
                                        })
                                        .size(px(13.)),
                                    )
                                    .label(if is_copied {
                                        s::BTN_COPIED.get()
                                    } else {
                                        s::BTN_COPY_BIBTEX.get()
                                    })
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        pane.copy_bibtex(
                                            copy_key.clone(),
                                            copy_content.clone(),
                                            cx,
                                        );
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
