//! High-level thread-safe scholar service with SWR caching, in-flight request coalescing,
//! progressive S2 citation enrichment, and dual search modes (arXiv + Semantic Scholar).

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use chrono::Datelike;
use sha2::{Digest, Sha256};

use crate::{
    http::{HttpTransport, NativeHttpTransport},
    identifiers::{PaperId, QueryIntent, classify_query},
    model::{
        AutocompleteItem, LatexSourceStatus, MetricsSource, Paper, RecentQuery, SearchMode,
        SearchQuery, SearchResponse, StoreStats,
    },
    providers::{
        arxiv::ArxivClient,
        s2::{S2Client, S2Error},
    },
    store::{CachedQuery, ScholarStore, matches_filter, unix_now},
    title_match::normalize_title,
};

/// Freshness TTLs (seconds).
pub const QUERY_FRESH_TTL_SECS: i64 = 24 * 3600;
pub const QUERY_STALE_TTL_SECS: i64 = 7 * 24 * 3600;
pub const META_FRESH_TTL_SECS: i64 = 30 * 24 * 3600;
pub const METRICS_FRESH_TTL_SECS: i64 = 7 * 24 * 3600;
pub const METRICS_RECENT_PAPER_TTL_SECS: i64 = 3 * 24 * 3600;
pub const BACKOFF_RATE_LIMIT_SECS: i64 = 5 * 60;
pub const BACKOFF_TRANSIENT_SECS: i64 = 2 * 60;

/// Singleflight coalescer: concurrent callers for the same key share one in-flight execution.
struct Singleflight<T> {
    inflight: Mutex<HashMap<String, Arc<InFlightSlot<T>>>>,
}

struct InFlightSlot<T> {
    state: Mutex<Option<Result<T, String>>>,
    cvar: Condvar,
}

impl<T: Clone> Singleflight<T> {
    fn new() -> Self {
        Self {
            inflight: Mutex::new(HashMap::new()),
        }
    }

    fn execute(&self, key: &str, work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let (slot, is_leader) = {
            let mut map = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = map.get(key) {
                (existing.clone(), false)
            } else {
                let slot = Arc::new(InFlightSlot {
                    state: Mutex::new(None),
                    cvar: Condvar::new(),
                });
                map.insert(key.to_owned(), slot.clone());
                (slot, true)
            }
        };

        if is_leader {
            let outcome = work();
            {
                let mut state = slot.state.lock().unwrap_or_else(|e| e.into_inner());
                *state = Some(outcome.clone());
                slot.cvar.notify_all();
            }
            let mut map = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(key);
            outcome
        } else {
            let mut state = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            while state.is_none() {
                state = slot.cvar.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            state
                .clone()
                .expect("singleflight leader populated result")
        }
    }
}

/// Immediate search output returned to the UI along with background-work hints.
#[derive(Clone, Debug, Default)]
pub struct ImmediateSearchOutcome {
    pub response: SearchResponse,
    /// Paper keys in `response.papers` whose citation/venue metrics are missing or stale
    /// and eligible for batched S2 enrichment.
    pub enrich_keys: Vec<String>,
}

/// Headless scholar service shared across workspace tabs, import flows, and future AI tools.
/// Uses a dedicated read-only WAL connection alongside the writer connection so concurrent
/// autocomplete / cache reads never stall behind background batch writes.
pub struct ScholarService {
    store: Mutex<ScholarStore>,
    read_store: Option<Mutex<ScholarStore>>,
    transport: Arc<dyn HttpTransport>,
    arxiv: ArxivClient,
    s2: S2Client,
    s2_api_key: RwLock<Option<String>>,
    query_flight: Singleflight<SearchResponse>,
    metrics_flight: Singleflight<Vec<Paper>>,
}

impl ScholarService {
    pub fn open(db_path: impl AsRef<Path>, s2_api_key: Option<String>) -> Result<Self, String> {
        let store = ScholarStore::open(db_path)?;
        Ok(Self::with_transport(
            store,
            Arc::new(NativeHttpTransport),
            s2_api_key,
            true,
        ))
    }

    pub fn with_transport(
        store: ScholarStore,
        transport: Arc<dyn HttpTransport>,
        s2_api_key: Option<String>,
        enforce_pacing: bool,
    ) -> Self {
        let cleaned_key = s2_api_key
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty());
        let read_store = ScholarStore::open_readonly(store.path()).ok().map(Mutex::new);
        Self {
            store: Mutex::new(store),
            read_store,
            transport,
            arxiv: ArxivClient::new(enforce_pacing),
            s2: S2Client::new(enforce_pacing),
            s2_api_key: RwLock::new(cleaned_key),
            query_flight: Singleflight::new(),
            metrics_flight: Singleflight::new(),
        }
    }

    fn reader(&self) -> std::sync::MutexGuard<'_, ScholarStore> {
        self.read_store
            .as_ref()
            .unwrap_or(&self.store)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_s2_api_key(&self, key: Option<String>) {
        let cleaned = key.map(|k| k.trim().to_owned()).filter(|k| !k.is_empty());
        *self.s2_api_key.write().unwrap_or_else(|e| e.into_inner()) = cleaned;
    }

    pub fn has_s2_api_key(&self) -> bool {
        self.s2_api_key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    fn current_s2_key(&self) -> Option<String> {
        self.s2_api_key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn transport(&self) -> Arc<dyn HttpTransport> {
        self.transport.clone()
    }

    pub fn stats(&self) -> Result<StoreStats, String> {
        self.reader().stats()
    }

    pub fn get_paper(&self, paper_key: &str) -> Result<Option<Paper>, String> {
        self.reader().get_by_key(paper_key)
    }

    pub fn set_latex_source_status(
        &self,
        paper_key: &str,
        status: LatexSourceStatus,
    ) -> Result<(), String> {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_latex_source_status(paper_key, status)
    }

    pub fn list_recent_queries(&self, limit: usize) -> Result<Vec<RecentQuery>, String> {
        self.reader().list_recent_queries(limit)
    }

    pub fn record_recent_query(&self, query: &str, mode: SearchMode) {
        let _ = self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_recent_query(query, mode, unix_now());
    }

    /// Record a recent query and return the updated recent list in one background operation.
    pub fn record_and_list_recent_queries(
        &self,
        query: &str,
        mode: SearchMode,
        limit: usize,
    ) -> Result<Vec<RecentQuery>, String> {
        let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let _ = store.record_recent_query(query, mode, unix_now());
        store.list_recent_queries(limit)
    }

    /// Instant local SQLite autocomplete (zero network calls; uses read-only WAL connection).
    pub fn autocomplete_local(
        &self,
        raw_query: &str,
        limit: usize,
    ) -> Result<Vec<AutocompleteItem>, String> {
        self.reader().autocomplete_local(raw_query, limit)
    }

    /// Direct Semantic Scholar autocomplete (used when user switches to S2 mode).
    pub fn autocomplete_s2(
        &self,
        raw_query: &str,
        limit: usize,
    ) -> Result<Vec<AutocompleteItem>, String> {
        self.autocomplete_s2_cancellable(raw_query, limit, None)
    }

    /// Cancellable Semantic Scholar autocomplete that aborts without consuming rate-limit budget.
    pub fn autocomplete_s2_cancellable(
        &self,
        raw_query: &str,
        limit: usize,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<AutocompleteItem>, String> {
        let key = self.current_s2_key();
        self.s2
            .autocomplete_cancellable(self.transport.as_ref(), raw_query, key.as_deref(), limit, cancel)
            .map_err(|e| e.to_string())
    }

    /// Fast cache/local-first search (SWR phase 1). Never blocks on network I/O or background writes.
    pub fn search_immediate(&self, query: &SearchQuery) -> Result<ImmediateSearchOutcome, String> {
        let now = unix_now();
        let intent = classify_query(&query.text);
        if intent == QueryIntent::Empty {
            return Ok(ImmediateSearchOutcome::default());
        }

        let store = self.reader();
        let qkey = make_query_key(query);

        // 1. Exact ID lookup works identically in both modes.
        if let QueryIntent::ExactId(id) = intent {
            if let Some(paper) = store.get_by_id(&id)? {
                let meta_stale =
                    query.force_refresh || is_meta_stale(&paper, now);
                let enrich_keys = if needs_metrics_enrichment(&paper, now, query.force_refresh) {
                    vec![paper.paper_key.clone()]
                } else {
                    Vec::new()
                };
                return Ok(ImmediateSearchOutcome {
                    response: SearchResponse {
                        papers: vec![paper],
                        stale: meta_stale,
                        needs_online_supplement: meta_stale,
                        total_hint: Some(1),
                        warning: None,
                    },
                    enrich_keys,
                });
            }
            return Ok(ImmediateSearchOutcome {
                response: SearchResponse {
                    papers: Vec::new(),
                    stale: true,
                    needs_online_supplement: true,
                    total_hint: None,
                    warning: None,
                },
                enrich_keys: Vec::new(),
            });
        }

        // 2. Check query_cache for this exact mode + query + filter.
        if let Some(cached) = store.get_query_cache(&qkey)?
            && now <= cached.stale_until
        {
            let papers = store.get_many_by_keys(&cached.paper_keys)?;
            if !papers.is_empty() {
                let stale = query.force_refresh || now > cached.expires_at;
                let enrich_keys = select_enrich_keys(&papers, now, query.force_refresh);
                return Ok(ImmediateSearchOutcome {
                    response: SearchResponse {
                        papers,
                        stale,
                        needs_online_supplement: stale,
                        total_hint: cached.total_hint,
                        warning: None,
                    },
                    enrich_keys,
                });
            }
        }

        // 3. Cache miss: show matching locally cached papers as an instant soft preview
        //    while Phase 2 fetches live results from arXiv / Semantic Scholar (standard SWR).
        match query.mode {
            SearchMode::Arxiv => {
                let papers = store.search_local(&query.text, &query.filter, query.limit)?;
                Ok(ImmediateSearchOutcome {
                    response: SearchResponse {
                        papers,
                        stale: true,
                        needs_online_supplement: true,
                        total_hint: None,
                        warning: None,
                    },
                    // Wait for live arXiv results to land before firing one S2 citation batch.
                    enrich_keys: Vec::new(),
                })
            }
            SearchMode::SemanticScholar => {
                // In S2 mode, show matching local papers immediately as soft preview while S2 fetches.
                let papers = store.search_local(&query.text, &query.filter, query.limit.min(10))?;
                Ok(ImmediateSearchOutcome {
                    response: SearchResponse {
                        papers,
                        stale: true,
                        needs_online_supplement: true,
                        total_hint: None,
                        warning: None,
                    },
                    // S2 online search will bring fresh metrics in a single call.
                    enrich_keys: Vec::new(),
                })
            }
        }
    }

    /// Online SWR refresh / supplement (phase 2), coalesced via Singleflight.
    /// On network or rate-limit failure, preserves cached results and returns a warning instead of wiping data.
    pub fn search_online(&self, query: &SearchQuery) -> Result<SearchResponse, String> {
        self.search_online_cancellable(query, None)
    }

    /// Cancellable online SWR refresh that aborts during pacing without burning rate-limit slots.
    pub fn search_online_cancellable(
        &self,
        query: &SearchQuery,
        cancel: Option<&AtomicBool>,
    ) -> Result<SearchResponse, String> {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Ok(SearchResponse::default());
        }
        let intent = classify_query(&query.text);
        if intent == QueryIntent::Empty {
            return Ok(SearchResponse::default());
        }
        let qkey = make_query_key(query);
        self.query_flight
            .execute(&qkey, || self.execute_online_search(query, &intent, &qkey, cancel))
    }

    fn execute_online_search(
        &self,
        query: &SearchQuery,
        intent: &QueryIntent,
        qkey: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<SearchResponse, String> {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Ok(SearchResponse::default());
        }
        let now = unix_now();
        let api_key = self.current_s2_key();

        // Exact ID path: lookup directly from arXiv and/or S2.
        if let QueryIntent::ExactId(id) = intent {
            let mut fetched = Vec::new();
            let mut warning = None;

            match id {
                PaperId::Arxiv(arxiv_id) => {
                    match self.arxiv.lookup_ids_cancellable(
                        self.transport.as_ref(),
                        &[arxiv_id.clone()],
                        cancel,
                    ) {
                        Ok(mut list) => fetched.append(&mut list),
                        Err(e) if e == "cancelled" => return Ok(SearchResponse::default()),
                        Err(e) => warning = Some(e),
                    }
                    // In S2 mode or when arXiv lookup missed, also query S2 directly for immediate metrics.
                    if query.mode == SearchMode::SemanticScholar || fetched.is_empty() {
                        match self.s2.lookup_batch_cancellable(
                            self.transport.as_ref(),
                            &[id.clone()],
                            api_key.as_deref(),
                            cancel,
                        ) {
                            Ok(rows) => {
                                if let Some(Some(p)) = rows.into_iter().next() {
                                    fetched.push(p);
                                }
                            }
                            Err(S2Error::Cancelled) => return Ok(SearchResponse::default()),
                            Err(e) => {
                                if warning.is_none() {
                                    warning = Some(e.to_string());
                                }
                            }
                        }
                    }
                }
                PaperId::Doi(_) | PaperId::S2(_) => {
                    match self.s2.lookup_batch_cancellable(
                        self.transport.as_ref(),
                        &[id.clone()],
                        api_key.as_deref(),
                        cancel,
                    ) {
                        Ok(rows) => {
                            if let Some(Some(p)) = rows.into_iter().next() {
                                fetched.push(p);
                            }
                        }
                        Err(S2Error::Cancelled) => return Ok(SearchResponse::default()),
                        Err(e) => warning = Some(e.to_string()),
                    }
                }
            }

            let merged = {
                let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
                let saved = store.upsert_papers(&fetched)?;
                if let Some(existing) = store.get_by_id(id)? {
                    vec![existing]
                } else {
                    saved
                }
            };
            return Ok(SearchResponse {
                total_hint: Some(merged.len()),
                papers: merged,
                stale: false,
                needs_online_supplement: false,
                warning,
            });
        }

        // Title / keyword search path.
        match query.mode {
            SearchMode::Arxiv => {
                let online_res = self.arxiv.search_cancellable(
                    self.transport.as_ref(),
                    &query.text,
                    &query.filter,
                    query.limit,
                    cancel,
                );
                if matches!(&online_res, Err(e) if e == "cancelled") {
                    return Ok(SearchResponse::default());
                }
                let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
                match online_res {
                    Ok(online_papers) => {
                        let merged_online = store.upsert_papers(&online_papers)?;
                        // Re-run local ranking so exact/near-exact title matches rise to the top.
                        let mut combined =
                            store.search_local(&query.text, &query.filter, query.limit)?;
                        let mut seen: HashSet<String> =
                            combined.iter().map(|p| p.paper_key.clone()).collect();
                        for paper in merged_online {
                            if combined.len() >= query.limit {
                                break;
                            }
                            if matches_filter(&paper, &query.filter)
                                && seen.insert(paper.paper_key.clone())
                            {
                                combined.push(paper);
                            }
                        }
                        let keys: Vec<String> =
                            combined.iter().map(|p| p.paper_key.clone()).collect();
                        let _ = store.put_query_cache(&CachedQuery {
                            query_key: qkey.to_owned(),
                            paper_keys: keys,
                            total_hint: Some(combined.len()),
                            fetched_at: now,
                            expires_at: now + QUERY_FRESH_TTL_SECS,
                            stale_until: now + QUERY_STALE_TTL_SECS,
                        });
                        Ok(SearchResponse {
                            total_hint: Some(combined.len()),
                            papers: combined,
                            stale: false,
                            needs_online_supplement: false,
                            warning: None,
                        })
                    }
                    Err(err) => {
                        // Preserve existing query cache or local matches on failure.
                        let fallback = if let Some(cached) = store.get_query_cache(qkey)? {
                            store.get_many_by_keys(&cached.paper_keys)?
                        } else {
                            store.search_local(&query.text, &query.filter, query.limit)?
                        };
                        Ok(SearchResponse {
                            total_hint: Some(fallback.len()),
                            papers: fallback,
                            stale: true,
                            needs_online_supplement: false,
                            warning: Some(err),
                        })
                    }
                }
            }
            SearchMode::SemanticScholar => {
                let s2_res = self.s2.search_cancellable(
                    self.transport.as_ref(),
                    &query.text,
                    &query.filter,
                    api_key.as_deref(),
                    query.limit,
                    cancel,
                );
                if matches!(s2_res, Err(S2Error::Cancelled)) {
                    return Ok(SearchResponse::default());
                }
                let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
                match s2_res {
                    Ok(output) => {
                        let merged = store.upsert_papers(&output.papers)?;
                        let keys: Vec<String> =
                            merged.iter().map(|p| p.paper_key.clone()).collect();
                        let _ = store.put_query_cache(&CachedQuery {
                            query_key: qkey.to_owned(),
                            paper_keys: keys,
                            total_hint: output.total,
                            fetched_at: now,
                            expires_at: now + QUERY_FRESH_TTL_SECS,
                            stale_until: now + QUERY_STALE_TTL_SECS,
                        });
                        Ok(SearchResponse {
                            papers: merged,
                            stale: false,
                            needs_online_supplement: false,
                            total_hint: output.total,
                            warning: None,
                        })
                    }
                    Err(err) => {
                        // Fall back to existing query cache or local matches on S2 failure/429.
                        let fallback = if let Some(cached) = store.get_query_cache(qkey)? {
                            store.get_many_by_keys(&cached.paper_keys)?
                        } else {
                            store.search_local(&query.text, &query.filter, query.limit)?
                        };
                        Ok(SearchResponse {
                            total_hint: Some(fallback.len()),
                            papers: fallback,
                            stale: true,
                            needs_online_supplement: false,
                            warning: Some(err.to_string()),
                        })
                    }
                }
            }
        }
    }

    /// Batched progressive citation/venue enrichment for currently visible papers (max 100/call).
    /// Coalesced via Singleflight; preserves old cache and records backoff on failure/429.
    pub fn enrich_metrics_batch(
        &self,
        paper_keys: &[String],
        force: bool,
    ) -> Result<Vec<Paper>, String> {
        self.enrich_metrics_batch_cancellable(paper_keys, force, None)
    }

    pub fn enrich_metrics_batch_cancellable(
        &self,
        paper_keys: &[String],
        force: bool,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<Paper>, String> {
        if paper_keys.is_empty() || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Ok(Vec::new());
        }
        let now = unix_now();

        // Filter to eligible papers using the read-only WAL connection.
        let targets: Vec<(String, PaperId)> = {
            let store = self.reader();
            let papers = store.get_many_by_keys(paper_keys)?;
            papers
                .into_iter()
                .filter(|p| needs_metrics_enrichment(p, now, force))
                .filter_map(|p| paper_to_s2_id(&p).map(|id| (p.paper_key, id)))
                .take(100)
                .collect()
        };

        if targets.is_empty() {
            return Ok(Vec::new());
        }

        let mut sorted_keys: Vec<String> = targets.iter().map(|(k, _)| k.clone()).collect();
        sorted_keys.sort();
        let flight_key = format!("s2-batch:{}", sha256_short(&sorted_keys.join(",")));

        self.metrics_flight.execute(&flight_key, || {
            let api_key = self.current_s2_key();
            let ids: Vec<PaperId> = targets.iter().map(|(_, id)| id.clone()).collect();
            let target_keys: Vec<String> = targets.iter().map(|(k, _)| k.clone()).collect();

            match self.s2.lookup_batch_cancellable(
                self.transport.as_ref(),
                &ids,
                api_key.as_deref(),
                cancel,
            ) {
                Ok(rows) => {
                    let entries: Vec<(String, Option<Paper>)> =
                        target_keys.into_iter().zip(rows).collect();
                    let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
                    store.apply_metrics_enrichment_batch(
                        &entries,
                        unix_now(),
                        MetricsSource::SemanticScholar,
                    )
                }
                Err(S2Error::Cancelled) => Ok(Vec::new()),
                Err(err) => {
                    let backoff = match err {
                        S2Error::RateLimited(_) => BACKOFF_RATE_LIMIT_SECS,
                        _ => BACKOFF_TRANSIENT_SECS,
                    };
                    let store = self.store.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = store.record_metrics_backoff(
                        &target_keys,
                        unix_now() + backoff,
                        &err.to_string(),
                    );
                    Err(err.to_string())
                }
            }
        })
    }

    /// Select up to 20 visible papers that still need S2 citation/venue enrichment.
    pub fn pending_enrich_keys(&self, papers: &[Paper], force: bool) -> Vec<String> {
        select_enrich_keys(papers, unix_now(), force)
    }

    /// Explicitly force-refresh one paper's arXiv metadata (if arXiv) and S2 metrics.
    pub fn refresh_paper(&self, paper_key: &str) -> Result<Option<Paper>, String> {
        let existing = self.get_paper(paper_key)?;
        let Some(paper) = existing else {
            return Ok(None);
        };

        if let Some(arxiv_id) = paper.arxiv_id.as_deref()
            && let Ok(list) = self
                .arxiv
                .lookup_ids(self.transport.as_ref(), &[arxiv_id.to_owned()])
            && !list.is_empty()
        {
            let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            let _ = store.upsert_papers(&list);
        }

        let _ = self.enrich_metrics_batch(&[paper_key.to_owned()], true);
        self.get_paper(paper_key)
    }
}

fn paper_to_s2_id(paper: &Paper) -> Option<PaperId> {
    if let Some(arxiv) = paper.arxiv_id.as_deref() {
        return Some(PaperId::Arxiv(arxiv.to_owned()));
    }
    if let Some(doi) = paper.doi.as_deref() {
        return Some(PaperId::Doi(doi.to_owned()));
    }
    paper
        .s2_id
        .as_deref()
        .map(|id| PaperId::S2(id.to_owned()))
}

fn is_meta_stale(paper: &Paper, now: i64) -> bool {
    paper.meta_fetched_at == 0 || now.saturating_sub(paper.meta_fetched_at) >= META_FRESH_TTL_SECS
}

fn needs_metrics_enrichment(paper: &Paper, now: i64, force: bool) -> bool {
    if paper_to_s2_id(paper).is_none() {
        return false;
    }
    if force {
        return true;
    }
    if paper.metrics_retry_after > now {
        return false;
    }
    if paper.metrics_fetched_at == 0 {
        return true;
    }
    let current_year = chrono::Utc::now().year();
    let ttl = if paper.effective_year().is_some_and(|y| current_year - y <= 1) {
        METRICS_RECENT_PAPER_TTL_SECS
    } else {
        METRICS_FRESH_TTL_SECS
    };
    now.saturating_sub(paper.metrics_fetched_at) >= ttl
}

fn select_enrich_keys(papers: &[Paper], now: i64, force: bool) -> Vec<String> {
    papers
        .iter()
        .take(20)
        .filter(|p| needs_metrics_enrichment(p, now, force))
        .map(|p| p.paper_key.clone())
        .collect()
}

fn make_query_key(query: &SearchQuery) -> String {
    let norm = normalize_title(&query.text);
    let raw = format!(
        "{:?}|{}|{:?}|{:?}|{:?}|{}|{:?}|{}",
        query.mode,
        norm,
        query.filter.category,
        query.filter.year_from,
        query.filter.year_to,
        query.filter.has_pdf_only,
        query.filter.sort_by,
        query.limit
    );
    sha256_short(&raw)
}

fn sha256_short(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpError, HttpRequest, HttpResponse};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::tempdir;

    struct MockTransport {
        s2_calls: AtomicUsize,
        s2_status: u16,
        s2_body: Vec<u8>,
        arxiv_body: Vec<u8>,
    }

    impl HttpTransport for MockTransport {
        fn send(&self, req: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            if req.url.contains("semanticscholar.org") {
                self.s2_calls.fetch_add(1, Ordering::SeqCst);
                Ok(HttpResponse {
                    status: self.s2_status,
                    final_url: req.url.to_owned(),
                    content_type: "application/json".into(),
                    body: self.s2_body.clone(),
                })
            } else {
                Ok(HttpResponse {
                    status: 200,
                    final_url: req.url.to_owned(),
                    content_type: "application/atom+xml".into(),
                    body: self.arxiv_body.clone(),
                })
            }
        }
    }

    #[test]
    fn swr_enrichment_preserves_old_cache_on_rate_limit() {
        let dir = tempdir().unwrap();
        let mut store = ScholarStore::open(dir.path().join("scholar.sqlite3")).unwrap();
        store
            .upsert_paper(&Paper {
                paper_key: "arxiv:1706.03762".into(),
                arxiv_id: Some("1706.03762".into()),
                title: "Attention Is All You Need".into(),
                normalized_title: normalize_title("Attention Is All You Need"),
                citation_count: Some(99_000),
                metrics_fetched_at: 100, // expired
                ..Default::default()
            })
            .unwrap();

        let mock = Arc::new(MockTransport {
            s2_calls: AtomicUsize::new(0),
            s2_status: 429,
            s2_body: b"{}".to_vec(),
            arxiv_body: Vec::new(),
        });
        let svc = ScholarService::with_transport(store, mock.clone(), None, false);

        // Immediate search returns old cached citation count and flags paper for enrichment.
        let imm = svc
            .search_immediate(&SearchQuery {
                text: "1706.03762".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(imm.response.papers.len(), 1);
        assert_eq!(imm.response.papers[0].citation_count, Some(99_000));
        assert_eq!(imm.enrich_keys, vec!["arxiv:1706.03762"]);

        // Enrichment hits 429 -> returns Err, keeps old 99_000 count, sets backoff.
        assert!(svc.enrich_metrics_batch(&imm.enrich_keys, false).is_err());
        let after = svc.get_paper("arxiv:1706.03762").unwrap().unwrap();
        assert_eq!(after.citation_count, Some(99_000));
        assert!(after.metrics_retry_after > unix_now());

        // Subsequent non-forced call during backoff skips network completely.
        let skipped = svc
            .enrich_metrics_batch(&["arxiv:1706.03762".into()], false)
            .unwrap();
        assert!(skipped.is_empty());
        assert_eq!(mock.s2_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn direct_s2_search_caches_papers_and_query() {
        let dir = tempdir().unwrap();
        let store = ScholarStore::open(dir.path().join("scholar.sqlite3")).unwrap();
        let s2_json = br#"{
            "total": 1,
            "data": [{
                "paperId": "204e3073870fae3d05bcbc2f6a8e263d9b72e776",
                "externalIds": {"ArXiv": "1706.03762"},
                "title": "Attention is All you Need",
                "authors": [{"name": "Ashish Vaswani"}],
                "year": 2017,
                "venue": "NeurIPS",
                "citationCount": 142310
            }]
        }"#;
        let mock = Arc::new(MockTransport {
            s2_calls: AtomicUsize::new(0),
            s2_status: 200,
            s2_body: s2_json.to_vec(),
            arxiv_body: Vec::new(),
        });
        let svc = ScholarService::with_transport(store, mock, Some("test-key".into()), false);
        let q = SearchQuery {
            text: "Attention is all you need".into(),
            mode: SearchMode::SemanticScholar,
            ..Default::default()
        };
        let online = svc.search_online(&q).unwrap();
        assert_eq!(online.papers.len(), 1);
        assert_eq!(online.papers[0].citation_count, Some(142_310));

        // Second immediate search hits fresh query_cache with zero stale flag!
        let cached = svc.search_immediate(&q).unwrap();
        assert!(!cached.response.stale);
        assert_eq!(cached.response.papers.len(), 1);
        assert_eq!(cached.response.papers[0].paper_key, "arxiv:1706.03762");
    }

    #[test]
    fn arxiv_mode_uses_standard_swr_cache_miss_then_hit() {
        let dir = tempdir().unwrap();
        let store = ScholarStore::open(dir.path().join("scholar.sqlite3")).unwrap();
        let arxiv_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
        <feed xmlns="http://www.w3.org/2005/Atom" xmlns:arxiv="http://arxiv.org/schemas/atom">
          <entry>
            <id>http://arxiv.org/abs/1706.03762v7</id>
            <updated>2023-08-02T00:00:00Z</updated>
            <published>2017-06-12T17:57:34Z</published>
            <title>Attention Is All You Need</title>
            <summary>Transformer architecture.</summary>
            <author><name>Ashish Vaswani</name></author>
            <category term="cs.CL"/>
          </entry>
        </feed>"#;
        let mock = Arc::new(MockTransport {
            s2_calls: AtomicUsize::new(0),
            s2_status: 200,
            s2_body: b"[]".to_vec(),
            arxiv_body: arxiv_xml.to_vec(),
        });
        let svc = ScholarService::with_transport(store, mock, None, false);
        let q = SearchQuery {
            text: "Attention Is All You Need".into(),
            mode: SearchMode::Arxiv,
            ..Default::default()
        };

        // Cache miss -> automatically requests live arXiv search.
        let miss = svc.search_immediate(&q).unwrap();
        assert!(miss.response.needs_online_supplement);
        assert!(miss.response.stale);

        let live = svc.search_online(&q).unwrap();
        assert!(!live.stale);
        assert_eq!(live.papers.len(), 1);
        assert_eq!(live.papers[0].paper_key, "arxiv:1706.03762");

        // Subsequent search hits fresh query_cache with zero online request needed.
        let hit = svc.search_immediate(&q).unwrap();
        assert!(!hit.response.stale);
        assert!(!hit.response.needs_online_supplement);
        assert_eq!(hit.response.papers.len(), 1);
    }

    #[test]
    fn cancelled_requests_abort_without_hitting_transport() {
        let dir = tempdir().unwrap();
        let store = ScholarStore::open(dir.path().join("scholar-cancel.sqlite3")).unwrap();
        let mock = Arc::new(MockTransport {
            s2_calls: AtomicUsize::new(0),
            s2_status: 200,
            s2_body: b"{}".to_vec(),
            arxiv_body: Vec::new(),
        });
        let svc = ScholarService::with_transport(store, mock.clone(), None, true);
        let cancel = AtomicBool::new(true);

        let resp = svc
            .search_online_cancellable(
                &SearchQuery {
                    text: "attention".into(),
                    mode: SearchMode::SemanticScholar,
                    ..Default::default()
                },
                Some(&cancel),
            )
            .unwrap();
        assert!(resp.papers.is_empty());
        assert!(
            svc.autocomplete_s2_cancellable("att", 5, Some(&cancel))
                .is_err()
        );
        assert_eq!(mock.s2_calls.load(Ordering::SeqCst), 0);
    }
}
