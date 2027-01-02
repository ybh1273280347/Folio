//! SQLite persistence layer (WAL + FTS5 word & trigram indexes), local cache search,
//! and SWR query cache.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};

use crate::{
    identifiers::{PaperId, canonical_paper_key, normalize_arxiv_id, normalize_doi},
    model::{
        AutocompleteItem, LatexSourceStatus, MetricsSource, Paper, RecentQuery, SearchFilter,
        SearchMode, SortBy, StoreStats,
    },
    title_match::{
        PreparedTitleQuery, TitleScoreScratch, build_fts_relaxed_query, build_fts_token_query,
        build_fts_trigram_query, normalize_title, tokenize,
    },
};

macro_rules! paper_cols {
    () => {
        "paper_key, arxiv_id, doi, s2_id, title, normalized_title, \
         authors_json, abstract_text, categories, published_date, year, updated_date, \
         latest_version, journal_ref, comments, venue, citation_count, influential_citation_count, \
         tldr, s2_bibtex, url, pdf_url, open_access_pdf_url, latex_source_status, \
         meta_fetched_at, metrics_fetched_at, metrics_source, metrics_retry_after, last_error"
    };
}

macro_rules! ac_cols {
    () => {
        "paper_key, arxiv_id, title, authors_json, published_date, year, citation_count"
    };
}

macro_rules! ac_cols_p {
    () => {
        "p.paper_key, p.arxiv_id, p.title, p.authors_json, p.published_date, p.year, p.citation_count"
    };
}

macro_rules! light_cols {
    () => {
        "id, normalized_title, authors_text, published_date, citation_count"
    };
}

macro_rules! light_cols_p {
    () => {
        "p.id, p.normalized_title, p.authors_text, p.published_date, p.citation_count"
    };
}

const SQL_SELECT_BY_KEY: &str = concat!("SELECT ", paper_cols!(), " FROM papers WHERE paper_key = ?1");
const SQL_SELECT_BY_ARXIV: &str = concat!("SELECT ", paper_cols!(), " FROM papers WHERE arxiv_id = ?1 LIMIT 1");
const SQL_SELECT_BY_DOI: &str = concat!("SELECT ", paper_cols!(), " FROM papers WHERE doi = ?1 LIMIT 1");
const SQL_SELECT_BY_S2: &str = concat!("SELECT ", paper_cols!(), " FROM papers WHERE s2_id = ?1 LIMIT 1");
const SQL_SELECT_BY_NORM_TITLE: &str = concat!(
    "SELECT ",
    paper_cols!(),
    " FROM papers WHERE normalized_title = ?1 ORDER BY COALESCE(citation_count, -1) DESC LIMIT ?2"
);
const SQL_SELECT_MANY_BY_KEYS: &str = concat!(
    "SELECT ",
    paper_cols!(),
    " FROM papers WHERE paper_key IN (SELECT value FROM json_each(?1))"
);
const SQL_SELECT_MANY_BY_IDS: &str = concat!(
    "SELECT id, ",
    paper_cols!(),
    " FROM papers WHERE id IN (SELECT value FROM json_each(?1))"
);
const SQL_AC_BY_ARXIV: &str = concat!("SELECT ", ac_cols!(), " FROM papers WHERE arxiv_id = ?1 LIMIT 1");
const SQL_AC_BY_DOI: &str = concat!("SELECT ", ac_cols!(), " FROM papers WHERE doi = ?1 LIMIT 1");
const SQL_AC_PREFIX: &str = concat!(
    "SELECT ",
    ac_cols!(),
    " FROM (SELECT ",
    ac_cols!(),
    " FROM papers WHERE normalized_title >= ?1 AND normalized_title < ?2 LIMIT 256) \
     ORDER BY COALESCE(citation_count, -1) DESC, published_date DESC LIMIT ?3"
);
const SQL_AC_FTS: &str = concat!(
    "SELECT ",
    ac_cols_p!(),
    " FROM papers_fts JOIN papers p ON p.id = papers_fts.rowid \
     WHERE papers_fts MATCH ?1 ORDER BY bm25(papers_fts, 2.0, 0.5) LIMIT ?2"
);
const SQL_LIGHT_EXACT: &str = concat!(
    "SELECT ",
    light_cols!(),
    " FROM papers WHERE normalized_title = ?1 \
     AND (?3 IS NULL OR COALESCE(year, CAST(substr(published_date, 1, 4) AS INTEGER)) >= ?3) \
     AND (?4 IS NULL OR COALESCE(year, CAST(substr(published_date, 1, 4) AS INTEGER)) <= ?4) \
     AND (?5 = 0 OR COALESCE(pdf_url, '') != '' OR COALESCE(open_access_pdf_url, '') != '' OR arxiv_id IS NOT NULL) \
     AND (?6 IS NULL OR instr(' ' || lower(categories) || ' ', ?6) > 0) \
     ORDER BY COALESCE(citation_count, -1) DESC LIMIT ?2"
);
const SQL_LIGHT_PREFIX: &str = concat!(
    "SELECT ",
    light_cols!(),
    " FROM papers WHERE normalized_title >= ?1 AND normalized_title < ?2 \
     AND (?4 IS NULL OR COALESCE(year, CAST(substr(published_date, 1, 4) AS INTEGER)) >= ?4) \
     AND (?5 IS NULL OR COALESCE(year, CAST(substr(published_date, 1, 4) AS INTEGER)) <= ?5) \
     AND (?6 = 0 OR COALESCE(pdf_url, '') != '' OR COALESCE(open_access_pdf_url, '') != '' OR arxiv_id IS NOT NULL) \
     AND (?7 IS NULL OR instr(' ' || lower(categories) || ' ', ?7) > 0) \
     LIMIT ?3"
);
const SQL_LIGHT_FTS: &str = concat!(
    "SELECT ",
    light_cols_p!(),
    ", bm25(papers_fts, 2.5, 0.5) AS rank \
     FROM papers_fts JOIN papers p ON p.id = papers_fts.rowid \
     WHERE papers_fts MATCH ?1 \
     AND (?3 IS NULL OR COALESCE(p.year, CAST(substr(p.published_date, 1, 4) AS INTEGER)) >= ?3) \
     AND (?4 IS NULL OR COALESCE(p.year, CAST(substr(p.published_date, 1, 4) AS INTEGER)) <= ?4) \
     AND (?5 = 0 OR COALESCE(p.pdf_url, '') != '' OR COALESCE(p.open_access_pdf_url, '') != '' OR p.arxiv_id IS NOT NULL) \
     AND (?6 IS NULL OR instr(' ' || lower(p.categories) || ' ', ?6) > 0) \
     ORDER BY rank LIMIT ?2"
);
const SQL_LIGHT_TRIGRAM: &str = concat!(
    "SELECT ",
    light_cols_p!(),
    " FROM papers_trigram_fts JOIN papers p ON p.id = papers_trigram_fts.rowid \
     WHERE papers_trigram_fts MATCH ?1 \
     AND (?3 IS NULL OR COALESCE(p.year, CAST(substr(p.published_date, 1, 4) AS INTEGER)) >= ?3) \
     AND (?4 IS NULL OR COALESCE(p.year, CAST(substr(p.published_date, 1, 4) AS INTEGER)) <= ?4) \
     AND (?5 = 0 OR COALESCE(p.pdf_url, '') != '' OR COALESCE(p.open_access_pdf_url, '') != '' OR p.arxiv_id IS NOT NULL) \
     AND (?6 IS NULL OR instr(' ' || lower(p.categories) || ' ', ?6) > 0) \
     LIMIT ?2"
);
const SQL_UPDATE_PAPER: &str = "UPDATE papers SET \
    arxiv_id = ?1, doi = ?2, s2_id = ?3, title = ?4, normalized_title = ?5, \
    authors_json = ?6, authors_text = ?7, abstract_text = ?8, categories = ?9, \
    published_date = ?10, year = ?11, updated_date = ?12, latest_version = ?13, \
    journal_ref = ?14, comments = ?15, venue = ?16, citation_count = ?17, \
    influential_citation_count = ?18, tldr = ?19, s2_bibtex = ?20, url = ?21, \
    pdf_url = ?22, open_access_pdf_url = ?23, latex_source_status = ?24, \
    meta_fetched_at = ?25, metrics_fetched_at = ?26, metrics_source = ?27, \
    metrics_retry_after = ?28, last_error = ?29 \
    WHERE paper_key = ?30";
const SQL_INSERT_PAPER: &str = "INSERT INTO papers ( \
    paper_key, arxiv_id, doi, s2_id, title, normalized_title, \
    authors_json, authors_text, abstract_text, categories, \
    published_date, year, updated_date, latest_version, \
    journal_ref, comments, venue, citation_count, \
    influential_citation_count, tldr, s2_bibtex, url, \
    pdf_url, open_access_pdf_url, latex_source_status, \
    meta_fetched_at, metrics_fetched_at, metrics_source, \
    metrics_retry_after, last_error \
) VALUES ( \
    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, \
    ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, \
    ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30 \
)";
const SQL_MARK_METRICS_CHECKED: &str = "UPDATE papers SET metrics_fetched_at = ?1, \
    metrics_source = COALESCE(metrics_source, ?2), metrics_retry_after = 0, last_error = NULL \
    WHERE paper_key = ?3";
const SQL_RECORD_METRICS_BACKOFF: &str =
    "UPDATE papers SET metrics_retry_after = ?1, last_error = ?2 WHERE paper_key = ?3";

/// Cached query result list stored in `query_cache`.
#[derive(Clone, Debug)]
pub struct CachedQuery {
    pub query_key: String,
    pub paper_keys: Vec<String>,
    pub total_hint: Option<usize>,
    pub fetched_at: i64,
    pub expires_at: i64,
    pub stale_until: i64,
}

/// Persistent SQLite store for academic paper metadata and search cache.
pub struct ScholarStore {
    path: PathBuf,
    conn: Connection,
}

impl ScholarStore {
    /// Open (or create) the SQLite database at `path` and initialize its schema.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create scholar db directory: {e}"))?;
        }
        let conn = Connection::open(&path)
            .map_err(|e| format!("failed to open scholar db {}: {e}", path.display()))?;
        configure_connection(&conn)?;
        init_schema(&conn)?;
        Ok(Self { path, conn })
    }

    /// Open an existing SQLite database in read-only WAL mode so concurrent reads
    /// (`autocomplete_local`, `search_immediate`, `list_recent_queries`) never block on writes.
    pub fn open_readonly(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        let conn = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| format!("failed to open scholar db read-only {}: {e}", path.display()))?;
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(|e| e.to_string())?;
        let _ = conn.pragma_update(None, "query_only", true);
        let _ = conn.pragma_update(None, "temp_store", "MEMORY");
        let _ = conn.pragma_update(None, "cache_size", -16_000i64);
        Ok(Self { path, conn })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn stats(&self) -> Result<StoreStats, String> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT COUNT(*) FROM papers")
            .map_err(|e| e.to_string())?;
        let paper_count: i64 = stmt
            .query_row([], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        Ok(StoreStats {
            paper_count: paper_count.max(0) as u64,
        })
    }

    /// Look up a single paper by canonical `paper_key`.
    pub fn get_by_key(&self, paper_key: &str) -> Result<Option<Paper>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(SQL_SELECT_BY_KEY)
            .map_err(|e| e.to_string())?;
        stmt.query_row(params![paper_key], row_to_paper)
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Look up a paper by any normalized identifier (`arxiv_id`, `doi`, or `s2_id`).
    pub fn get_by_id(&self, id: &PaperId) -> Result<Option<Paper>, String> {
        let (sql, val) = match id {
            PaperId::Arxiv(v) => (SQL_SELECT_BY_ARXIV, v.as_str()),
            PaperId::Doi(v) => (SQL_SELECT_BY_DOI, v.as_str()),
            PaperId::S2(v) => (SQL_SELECT_BY_S2, v.as_str()),
        };
        let mut stmt = self.conn.prepare_cached(sql).map_err(|e| e.to_string())?;
        stmt.query_row(params![val], row_to_paper)
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Look up papers matching an exact normalized title.
    pub fn get_by_normalized_title(
        &self,
        normalized: &str,
        limit: usize,
    ) -> Result<Vec<Paper>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(SQL_SELECT_BY_NORM_TITLE)
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![normalized, limit as i64], row_to_paper)
            .map_err(|e| e.to_string())?;
        collect_rows(rows)
    }

    /// Load a batch of papers by `paper_key`, preserving input order and dropping missing keys.
    pub fn get_many_by_keys(&self, keys: &[String]) -> Result<Vec<Paper>, String> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let keys_json = serde_json::to_string(keys).map_err(|e| e.to_string())?;
        let mut stmt = self
            .conn
            .prepare_cached(SQL_SELECT_MANY_BY_KEYS)
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![keys_json], row_to_paper)
            .map_err(|e| e.to_string())?;
        let mut out_map: HashMap<String, Paper> = HashMap::with_capacity(keys.len());
        for item in rows {
            let paper = item.map_err(|e| e.to_string())?;
            out_map.insert(paper.paper_key.clone(), paper);
        }
        let mut ordered = Vec::with_capacity(out_map.len());
        let mut seen = HashSet::with_capacity(keys.len());
        for key in keys {
            if seen.insert(key.as_str())
                && let Some(p) = out_map.remove(key)
            {
                ordered.push(p);
            }
        }
        Ok(ordered)
    }

    fn get_many_by_ids(&self, ids: &[i64]) -> Result<Vec<Paper>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids_json = serde_json::to_string(ids).map_err(|e| e.to_string())?;
        let mut stmt = self
            .conn
            .prepare_cached(SQL_SELECT_MANY_BY_IDS)
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![ids_json], |row| {
                let id: i64 = row.get(0)?;
                let paper = row_to_paper_offset(row, 1)?;
                Ok((id, paper))
            })
            .map_err(|e| e.to_string())?;
        let mut by_id: HashMap<i64, Paper> = HashMap::with_capacity(ids.len());
        for item in rows {
            let (id, paper) = item.map_err(|e| e.to_string())?;
            by_id.insert(id, paper);
        }
        let mut ordered = Vec::with_capacity(by_id.len());
        for id in ids {
            if let Some(p) = by_id.remove(id) {
                ordered.push(p);
            }
        }
        Ok(ordered)
    }

    /// Upsert a paper with non-destructive merge: preserves existing metrics when refreshing
    /// arXiv metadata, and preserves arXiv details when enriching from S2.
    pub fn upsert_paper(&mut self, incoming: &Paper) -> Result<Paper, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let merged = upsert_paper_in_tx(&tx, None, incoming)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(merged)
    }

    /// Upsert multiple papers inside a single SQLite transaction.
    pub fn upsert_papers(&mut self, papers: &[Paper]) -> Result<Vec<Paper>, String> {
        if papers.is_empty() {
            return Ok(Vec::new());
        }
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let mut merged = Vec::with_capacity(papers.len());
        for paper in papers {
            merged.push(upsert_paper_in_tx(&tx, None, paper)?);
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(merged)
    }

    /// Apply a full Semantic Scholar metrics enrichment batch (both updated papers and
    /// unindexed `None` entries) inside a single SQLite transaction.
    pub fn apply_metrics_enrichment_batch(
        &mut self,
        entries: &[(String, Option<Paper>)],
        checked_at: i64,
        source: MetricsSource,
    ) -> Result<Vec<Paper>, String> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let mut updated = Vec::with_capacity(entries.len());
        let mut missing_keys: Vec<&str> = Vec::new();
        for (orig_key, maybe_paper) in entries {
            if let Some(paper) = maybe_paper {
                updated.push(upsert_paper_in_tx(&tx, Some(orig_key.as_str()), paper)?);
            } else {
                missing_keys.push(orig_key.as_str());
            }
        }
        if !missing_keys.is_empty() {
            let mut stmt = tx
                .prepare_cached(SQL_MARK_METRICS_CHECKED)
                .map_err(|e| e.to_string())?;
            for key in missing_keys {
                stmt.execute(params![checked_at, source.as_str(), key])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(updated)
    }

    /// Update only the LaTeX source availability status for a paper.
    pub fn set_latex_source_status(
        &self,
        paper_key: &str,
        status: LatexSourceStatus,
    ) -> Result<(), String> {
        let mut stmt = self
            .conn
            .prepare_cached("UPDATE papers SET latex_source_status = ?1 WHERE paper_key = ?2")
            .map_err(|e| e.to_string())?;
        stmt.execute(params![status.as_str(), paper_key])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Record metrics backoff / error without clobbering existing cached metrics.
    pub fn record_metrics_backoff(
        &self,
        paper_keys: &[String],
        retry_after: i64,
        error: &str,
    ) -> Result<(), String> {
        if paper_keys.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare_cached(SQL_RECORD_METRICS_BACKOFF)
                .map_err(|e| e.to_string())?;
            for key in paper_keys {
                stmt.execute(params![retry_after, error, key])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Mark papers as checked on S2 even when S2 returned `null` (not indexed), so we don't
    /// keep re-querying them until TTL expires.
    pub fn mark_metrics_checked(
        &self,
        paper_keys: &[String],
        checked_at: i64,
        source: MetricsSource,
    ) -> Result<(), String> {
        if paper_keys.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare_cached(SQL_MARK_METRICS_CHECKED)
                .map_err(|e| e.to_string())?;
            for key in paper_keys {
                stmt.execute(params![checked_at, source.as_str(), key])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Instant local autocomplete (exact ID -> bounded normalized title prefix -> FTS5 token prefix).
    /// Queries only the 7 lightweight columns needed to construct `AutocompleteItem`.
    pub fn autocomplete_local(
        &self,
        raw_query: &str,
        limit: usize,
    ) -> Result<Vec<AutocompleteItem>, String> {
        let trimmed = raw_query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let mut results: Vec<AutocompleteItem> = Vec::with_capacity(limit);
        let mut seen: HashSet<String> = HashSet::with_capacity(limit * 2);

        // 1. Exact ID lookup if input looks like an arXiv ID or DOI.
        if let Some(arxiv) = normalize_arxiv_id(trimmed) {
            let mut stmt = self
                .conn
                .prepare_cached(SQL_AC_BY_ARXIV)
                .map_err(|e| e.to_string())?;
            if let Some(item) = stmt
                .query_row(params![arxiv], row_to_autocomplete_item)
                .optional()
                .map_err(|e| e.to_string())?
            {
                seen.insert(item.paper_key.clone());
                results.push(item);
            }
        } else if let Some(doi) = normalize_doi(trimmed) {
            let mut stmt = self
                .conn
                .prepare_cached(SQL_AC_BY_DOI)
                .map_err(|e| e.to_string())?;
            if let Some(item) = stmt
                .query_row(params![doi], row_to_autocomplete_item)
                .optional()
                .map_err(|e| e.to_string())?
            {
                seen.insert(item.paper_key.clone());
                results.push(item);
            }
        }

        // 2. Bounded prefix match on indexed `normalized_title` (avoids scanning & sorting
        //    thousands of rows on 2-char prefixes).
        let normalized = normalize_title(trimmed);
        if results.len() < limit && normalized.len() >= 2 {
            let prefix_end = format!("{normalized}\u{10ffff}");
            let mut stmt = self
                .conn
                .prepare_cached(SQL_AC_PREFIX)
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(
                    params![normalized, prefix_end, (limit * 3) as i64],
                    row_to_autocomplete_item,
                )
                .map_err(|e| e.to_string())?;
            for item in collect_rows(rows)? {
                if seen.insert(item.paper_key.clone()) {
                    results.push(item);
                    if results.len() >= limit {
                        break;
                    }
                }
            }
        }

        // 3. FTS5 word-prefix fallback when prefix didn't fill the list.
        if results.len() < limit {
            let tokens = tokenize(trimmed);
            if let Some(fts_q) = build_fts_token_query(&tokens, true) {
                let mut stmt = self
                    .conn
                    .prepare_cached(SQL_AC_FTS)
                    .map_err(|e| e.to_string())?;
                if let Ok(rows) =
                    stmt.query_map(params![fts_q, (limit * 3) as i64], row_to_autocomplete_item)
                    && let Ok(items) = collect_rows(rows)
                {
                    for item in items {
                        if seen.insert(item.paper_key.clone()) {
                            results.push(item);
                            if results.len() >= limit {
                                break;
                            }
                        }
                    }
                }
            }
        }

        results.truncate(limit);
        Ok(results)
    }

    /// Two-phase local title & similarity search:
    /// Phase 1 recalls and scores lightweight columns only (skipping abstracts, BibTeX, and
    /// `authors_json` parsing), running trigram fallback only when word recall is sparse.
    /// Phase 2 hydrates full `Paper` rows solely for the winning Top-`limit` IDs.
    pub fn search_local(
        &self,
        raw_query: &str,
        filter: &SearchFilter,
        limit: usize,
    ) -> Result<Vec<Paper>, String> {
        let trimmed = raw_query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let normalized = normalize_title(trimmed);
        let tokens = tokenize(trimmed);
        let recall_cap = (limit * 5).clamp(60, 200);
        let sql_filter = SqlFilterParams::from_filter(filter);

        let mut candidates: HashMap<i64, (LightCandidate, f64)> = HashMap::with_capacity(recall_cap);

        // Stage 1: Exact normalized title match.
        {
            let mut stmt = self
                .conn
                .prepare_cached(SQL_LIGHT_EXACT)
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(
                    params![
                        normalized,
                        10i64,
                        sql_filter.year_from,
                        sql_filter.year_to,
                        sql_filter.has_pdf_only,
                        sql_filter.cat_needle.as_deref(),
                    ],
                    row_to_light_candidate,
                )
                .map_err(|e| e.to_string())?;
            for cand in collect_rows(rows)? {
                candidates.insert(cand.id, (cand, 2.0));
            }
        }

        // Stage 2: Prefix match on normalized_title (with SQL filter pushdown).
        if normalized.len() >= 3 {
            let prefix_end = format!("{normalized}\u{10ffff}");
            let mut stmt = self
                .conn
                .prepare_cached(SQL_LIGHT_PREFIX)
                .map_err(|e| e.to_string())?;
            if let Ok(rows) = stmt.query_map(
                params![
                    normalized,
                    prefix_end,
                    recall_cap as i64,
                    sql_filter.year_from,
                    sql_filter.year_to,
                    sql_filter.has_pdf_only,
                    sql_filter.cat_needle.as_deref(),
                ],
                row_to_light_candidate,
            ) && let Ok(list) = collect_rows(rows)
            {
                for cand in list {
                    candidates
                        .entry(cand.id)
                        .and_modify(|(_, boost)| *boost = boost.max(1.5))
                        .or_insert((cand, 1.5));
                }
            }
        }

        // Stage 3: FTS5 unicode61 AND query (title weighted 2.5x over authors).
        if let Some(fts_q) = build_fts_token_query(&tokens, true) {
            self.collect_fts_light_candidates(
                &fts_q,
                recall_cap,
                1.2,
                &sql_filter,
                &mut candidates,
            )?;
        }

        // Stage 4: FTS5 trigram recall only when earlier stages didn't reach `limit`
        // (avoids expensive multi-trigram posting-list intersection on normal searches).
        if candidates.len() < limit
            && let Some(tri_q) = build_fts_trigram_query(&normalized)
        {
            let mut stmt = self
                .conn
                .prepare_cached(SQL_LIGHT_TRIGRAM)
                .map_err(|e| e.to_string())?;
            if let Ok(rows) = stmt.query_map(
                params![
                    tri_q,
                    recall_cap as i64,
                    sql_filter.year_from,
                    sql_filter.year_to,
                    sql_filter.has_pdf_only,
                    sql_filter.cat_needle.as_deref(),
                ],
                row_to_light_candidate,
            ) && let Ok(list) = collect_rows(rows)
            {
                for cand in list {
                    candidates
                        .entry(cand.id)
                        .and_modify(|(_, boost)| *boost = boost.max(1.1))
                        .or_insert((cand, 1.1));
                }
            }
        }

        // Stage 5: Relaxed OR recall when AND + trigram returned sparse results (e.g. approximate title).
        if candidates.len() < limit
            && tokens.len() >= 2
            && let Some(or_q) = build_fts_relaxed_query(&tokens)
        {
            self.collect_fts_light_candidates(
                &or_q,
                recall_cap,
                0.4,
                &sql_filter,
                &mut candidates,
            )?;
        }

        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        let prepared = PreparedTitleQuery::new(&normalized, &tokens);
        let mut scratch = TitleScoreScratch::default();
        let compute_edit_distance = matches!(filter.sort_by, SortBy::Relevance);
        let mut authors_lower = String::new();

        let mut scored: Vec<(LightCandidate, f64)> = Vec::with_capacity(candidates.len());
        for (cand, fts_boost) in candidates.into_values() {
            authors_lower.clear();
            authors_lower.push_str(&cand.authors_text);
            authors_lower.make_ascii_lowercase();
            let score = prepared.score_candidate(
                &cand.normalized_title,
                &authors_lower,
                fts_boost,
                cand.citation_count,
                compute_edit_distance,
                &mut scratch,
            );
            scored.push((cand, score));
        }

        match filter.sort_by {
            SortBy::Relevance => {
                scored.sort_by(|a, b| {
                    b.1.partial_cmp(&a.1)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| {
                            b.0.citation_count
                                .unwrap_or(-1)
                                .cmp(&a.0.citation_count.unwrap_or(-1))
                        })
                });
            }
            SortBy::Newest => {
                scored.sort_by(|a, b| {
                    b.0.published_date
                        .as_deref()
                        .unwrap_or("")
                        .cmp(a.0.published_date.as_deref().unwrap_or(""))
                        .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
                });
            }
            SortBy::Citations => {
                scored.sort_by(|a, b| {
                    b.0.citation_count
                        .unwrap_or(-1)
                        .cmp(&a.0.citation_count.unwrap_or(-1))
                        .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
                });
            }
        }

        let top_ids: Vec<i64> = scored.into_iter().take(limit).map(|(c, _)| c.id).collect();
        self.get_many_by_ids(&top_ids)
    }

    fn collect_fts_light_candidates(
        &self,
        fts_query: &str,
        limit: usize,
        max_boost: f64,
        sql_filter: &SqlFilterParams,
        out: &mut HashMap<i64, (LightCandidate, f64)>,
    ) -> Result<(), String> {
        let mut stmt = self
            .conn
            .prepare_cached(SQL_LIGHT_FTS)
            .map_err(|e| e.to_string())?;
        let Ok(rows) = stmt.query_map(
            params![
                fts_query,
                limit as i64,
                sql_filter.year_from,
                sql_filter.year_to,
                sql_filter.has_pdf_only,
                sql_filter.cat_needle.as_deref(),
            ],
            |row| {
                let cand = row_to_light_candidate(row)?;
                // `light_cols_p!` has 5 columns (0..=4), so `bm25(...) AS rank` is at index 5.
                let rank: f64 = row.get(5)?;
                Ok((cand, rank))
            },
        ) else {
            return Ok(());
        };
        for item in rows.flatten() {
            let (cand, rank) = item;
            // FTS5 bm25 returns negative scores where more negative = better match.
            let boost = (max_boost * (1.0 - (1.0 / (1.0 + (-rank).max(0.0))))).max(0.1);
            out.entry(cand.id)
                .and_modify(|(_, existing)| *existing = existing.max(boost))
                .or_insert((cand, boost));
        }
        Ok(())
    }

    /// Read a cached query entry by key.
    pub fn get_query_cache(&self, query_key: &str) -> Result<Option<CachedQuery>, String> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT query_key, paper_keys_json, total_hint, fetched_at, expires_at, stale_until \
                 FROM query_cache WHERE query_key = ?1",
            )
            .map_err(|e| e.to_string())?;
        stmt.query_row(params![query_key], |row| {
            let keys_json: String = row.get(1)?;
            let paper_keys: Vec<String> = serde_json::from_str(&keys_json).unwrap_or_default();
            let total_hint: Option<i64> = row.get(2)?;
            Ok(CachedQuery {
                query_key: row.get(0)?,
                paper_keys,
                total_hint: total_hint.and_then(|n| usize::try_from(n).ok()),
                fetched_at: row.get(3)?,
                expires_at: row.get(4)?,
                stale_until: row.get(5)?,
            })
        })
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Write or replace a query cache entry.
    pub fn put_query_cache(&self, entry: &CachedQuery) -> Result<(), String> {
        let keys_json = serde_json::to_string(&entry.paper_keys).map_err(|e| e.to_string())?;
        let mut stmt = self
            .conn
            .prepare_cached(
                "INSERT OR REPLACE INTO query_cache \
                 (query_key, paper_keys_json, total_hint, fetched_at, expires_at, stale_until) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(|e| e.to_string())?;
        stmt.execute(params![
            entry.query_key,
            keys_json,
            entry.total_hint.map(|n| n as i64),
            entry.fetched_at,
            entry.expires_at,
            entry.stale_until,
        ])
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Record a recent search query (keeping the most recent 12) in a single transaction.
    /// Queries on the same search engine with identical text (case-insensitive, trimmed)
    /// are merged into a single entry keeping the latest query text and timestamp.
    pub fn record_recent_query(&self, query: &str, mode: SearchMode, now: i64) -> Result<(), String> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let mode_str = match mode {
            SearchMode::Arxiv => "arxiv",
            SearchMode::SemanticScholar => "s2",
        };
        let norm_key = trimmed.to_lowercase();
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        {
            let mut to_remove: Vec<(String, String)> = Vec::new();
            {
                let mut stmt = tx
                    .prepare_cached("SELECT query, mode FROM recent_queries")
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                    .map_err(|e| e.to_string())?;
                for row in rows {
                    let (existing_q, existing_mode) = row.map_err(|e| e.to_string())?;
                    let parsed_mode = parse_recent_mode(&existing_mode);
                    if parsed_mode == mode && existing_q.trim().to_lowercase() == norm_key {
                        to_remove.push((existing_q, existing_mode));
                    }
                }
            }
            if !to_remove.is_empty() {
                let mut del = tx
                    .prepare_cached("DELETE FROM recent_queries WHERE query = ?1 AND mode = ?2")
                    .map_err(|e| e.to_string())?;
                for (old_q, old_mode) in to_remove {
                    del.execute(params![old_q, old_mode])
                        .map_err(|e| e.to_string())?;
                }
            }
            let mut ins = tx
                .prepare_cached(
                    "INSERT INTO recent_queries (query, mode, used_at) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(query, mode) DO UPDATE SET used_at = excluded.used_at",
                )
                .map_err(|e| e.to_string())?;
            ins.execute(params![trimmed, mode_str, now])
                .map_err(|e| e.to_string())?;
            let mut trim = tx
                .prepare_cached(
                    "DELETE FROM recent_queries WHERE rowid NOT IN \
                     (SELECT rowid FROM recent_queries ORDER BY used_at DESC LIMIT 12)",
                )
                .map_err(|e| e.to_string())?;
            trim.execute([]).map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_recent_queries(&self, limit: usize) -> Result<Vec<RecentQuery>, String> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT query, mode, used_at FROM recent_queries ORDER BY used_at DESC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                let mode_str: String = row.get(1)?;
                let mode = parse_recent_mode(&mode_str);
                Ok(RecentQuery {
                    query: row.get(0)?,
                    mode,
                    used_at: row.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let all = collect_rows(rows)?;
        let mut seen: HashSet<(SearchMode, String)> = HashSet::new();
        let mut deduped = Vec::with_capacity(limit.min(all.len()));
        for item in all {
            let key = (item.mode, item.query.trim().to_lowercase());
            if seen.insert(key) {
                deduped.push(item);
                if deduped.len() >= limit {
                    break;
                }
            }
        }
        Ok(deduped)
    }
}

/// Apply category, year, and PDF filters to a candidate paper.
pub fn matches_filter(paper: &Paper, filter: &SearchFilter) -> bool {
    if let Some(cat) = filter.category.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(prefix) = cat.strip_suffix(".*") {
            let dot_prefix = format!("{prefix}.");
            if !paper.categories.iter().any(|c| c.starts_with(&dot_prefix)) {
                return false;
            }
        } else if !paper.categories.iter().any(|c| c.eq_ignore_ascii_case(cat)) {
            return false;
        }
    }
    if filter.year_from.is_some() || filter.year_to.is_some() {
        let Some(year) = paper.effective_year() else {
            return false;
        };
        if let Some(from) = filter.year_from
            && year < from
        {
            return false;
        }
        if let Some(to) = filter.year_to
            && year > to
        {
            return false;
        }
    }
    if filter.has_pdf_only && paper.best_pdf_url().is_none() {
        return false;
    }
    true
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

struct SqlFilterParams {
    year_from: Option<i32>,
    year_to: Option<i32>,
    has_pdf_only: i64,
    cat_needle: Option<String>,
}

impl SqlFilterParams {
    fn from_filter(filter: &SearchFilter) -> Self {
        let cat_needle = filter
            .category
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|cat| {
                if let Some(prefix) = cat.strip_suffix(".*") {
                    format!(" {}.", prefix.to_ascii_lowercase())
                } else {
                    format!(" {} ", cat.to_ascii_lowercase())
                }
            });
        Self {
            year_from: filter.year_from,
            year_to: filter.year_to,
            has_pdf_only: i64::from(filter.has_pdf_only),
            cat_needle,
        }
    }
}

struct LightCandidate {
    id: i64,
    normalized_title: String,
    authors_text: String,
    published_date: Option<String>,
    citation_count: Option<i64>,
}

fn row_to_light_candidate(row: &Row<'_>) -> rusqlite::Result<LightCandidate> {
    Ok(LightCandidate {
        id: row.get(0)?,
        normalized_title: row.get(1)?,
        authors_text: row.get(2)?,
        published_date: row.get(3)?,
        citation_count: row.get(4)?,
    })
}

fn row_to_autocomplete_item(row: &Row<'_>) -> rusqlite::Result<AutocompleteItem> {
    let paper_key: String = row.get(0)?;
    let arxiv_id: Option<String> = row.get(1)?;
    let title: String = row.get(2)?;
    let authors_json: String = row.get(3)?;
    let published_date: Option<String> = row.get(4)?;
    let year: Option<i32> = row.get(5)?;
    let citation_count: Option<i64> = row.get(6)?;

    let authors: Vec<String> = serde_json::from_str(&authors_json).unwrap_or_default();
    let authors_summary = match authors.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first, second] => format!("{first}, {second}"),
        [first, ..] => format!("{first} et al."),
    };
    let effective_year = year.or_else(|| {
        published_date
            .as_deref()
            .and_then(|d| d.get(0..4))
            .and_then(|y| y.parse::<i32>().ok())
    });

    Ok(AutocompleteItem {
        paper_key,
        arxiv_id,
        title,
        authors_summary,
        year: effective_year,
        citation_count,
        from_cache: true,
    })
}

fn row_to_paper(row: &Row<'_>) -> rusqlite::Result<Paper> {
    row_to_paper_offset(row, 0)
}

fn row_to_paper_offset(row: &Row<'_>, off: usize) -> rusqlite::Result<Paper> {
    let authors_json: String = row.get(off + 6)?;
    let authors: Vec<String> = serde_json::from_str(&authors_json).unwrap_or_default();
    let categories_raw: String = row.get(off + 8)?;
    let categories: Vec<String> = categories_raw
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let latex_raw: String = row.get(off + 23)?;
    let source_raw: Option<String> = row.get(off + 26)?;
    Ok(Paper {
        paper_key: row.get(off)?,
        arxiv_id: row.get(off + 1)?,
        doi: row.get(off + 2)?,
        s2_id: row.get(off + 3)?,
        title: row.get(off + 4)?,
        normalized_title: row.get(off + 5)?,
        authors,
        abstract_text: row.get(off + 7)?,
        categories,
        published_date: row.get(off + 9)?,
        year: row.get(off + 10)?,
        updated_date: row.get(off + 11)?,
        latest_version: row.get(off + 12)?,
        journal_ref: row.get(off + 13)?,
        comments: row.get(off + 14)?,
        venue: row.get(off + 15)?,
        citation_count: row.get(off + 16)?,
        influential_citation_count: row.get(off + 17)?,
        tldr: row.get(off + 18)?,
        s2_bibtex: row.get(off + 19)?,
        url: row.get(off + 20)?,
        pdf_url: row.get(off + 21)?,
        open_access_pdf_url: row.get(off + 22)?,
        latex_source_status: LatexSourceStatus::from_str(&latex_raw),
        meta_fetched_at: row.get(off + 24)?,
        metrics_fetched_at: row.get(off + 25)?,
        metrics_source: source_raw.as_deref().and_then(MetricsSource::from_str),
        metrics_retry_after: row.get(off + 27)?,
        last_error: row.get(off + 28)?,
    })
}

fn collect_rows<T>(
    rows: rusqlite::MappedRows<'_, impl FnMut(&Row<'_>) -> rusqlite::Result<T>>,
) -> Result<Vec<T>, String> {
    let mut out = Vec::new();
    for item in rows {
        out.push(item.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

fn find_existing_paper_in_tx(
    tx: &rusqlite::Transaction<'_>,
    preferred_key: Option<&str>,
    incoming: &Paper,
) -> Result<Option<Paper>, String> {
    if let Some(pref) = preferred_key.filter(|k| !k.is_empty()) {
        let mut stmt = tx
            .prepare_cached(SQL_SELECT_BY_KEY)
            .map_err(|e| e.to_string())?;
        if let Some(p) = stmt
            .query_row(params![pref], row_to_paper)
            .optional()
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(p));
        }
    }
    if !incoming.paper_key.is_empty() && preferred_key != Some(incoming.paper_key.as_str()) {
        let mut stmt = tx
            .prepare_cached(SQL_SELECT_BY_KEY)
            .map_err(|e| e.to_string())?;
        if let Some(p) = stmt
            .query_row(params![incoming.paper_key], row_to_paper)
            .optional()
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(p));
        }
    }
    if let Some(arxiv) = incoming.arxiv_id.as_deref() {
        let mut stmt = tx
            .prepare_cached(SQL_SELECT_BY_ARXIV)
            .map_err(|e| e.to_string())?;
        if let Some(p) = stmt
            .query_row(params![arxiv], row_to_paper)
            .optional()
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(p));
        }
    }
    if let Some(doi) = incoming.doi.as_deref() {
        let mut stmt = tx
            .prepare_cached(SQL_SELECT_BY_DOI)
            .map_err(|e| e.to_string())?;
        if let Some(p) = stmt
            .query_row(params![doi], row_to_paper)
            .optional()
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(p));
        }
    }
    if let Some(s2) = incoming.s2_id.as_deref() {
        let mut stmt = tx
            .prepare_cached(SQL_SELECT_BY_S2)
            .map_err(|e| e.to_string())?;
        if let Some(p) = stmt
            .query_row(params![s2], row_to_paper)
            .optional()
            .map_err(|e| e.to_string())?
        {
            return Ok(Some(p));
        }
    }
    Ok(None)
}

fn merge_paper(existing: Option<Paper>, incoming: &Paper) -> Paper {
    let Some(mut base) = existing else {
        let mut p = incoming.clone();
        if p.normalized_title.is_empty() {
            p.normalized_title = normalize_title(&p.title);
        }
        if p.paper_key.is_empty() {
            p.paper_key = canonical_paper_key(
                p.arxiv_id.as_deref(),
                p.doi.as_deref(),
                p.s2_id.as_deref(),
            )
            .unwrap_or_else(|| format!("title:{}", p.normalized_title));
        }
        return p;
    };

    if base.arxiv_id.is_none() && incoming.arxiv_id.is_some() {
        base.arxiv_id = incoming.arxiv_id.clone();
    }
    if base.doi.is_none() && incoming.doi.is_some() {
        base.doi = incoming.doi.clone();
    }
    if incoming.s2_id.is_some() {
        base.s2_id = incoming.s2_id.clone();
    }
    if !incoming.title.trim().is_empty()
        && (base.title.is_empty() || incoming.meta_fetched_at >= base.meta_fetched_at)
    {
        base.title = incoming.title.clone();
        base.normalized_title = if incoming.normalized_title.is_empty() {
            normalize_title(&incoming.title)
        } else {
            incoming.normalized_title.clone()
        };
    }
    if !incoming.authors.is_empty()
        && (base.authors.is_empty() || incoming.meta_fetched_at >= base.meta_fetched_at)
    {
        base.authors = incoming.authors.clone();
    }
    if incoming
        .abstract_text
        .as_deref()
        .is_some_and(|s| !s.is_empty())
        && (base.abstract_text.is_none() || incoming.meta_fetched_at >= base.meta_fetched_at)
    {
        base.abstract_text = incoming.abstract_text.clone();
    }
    if !incoming.categories.is_empty() {
        base.categories = incoming.categories.clone();
    }
    if incoming.published_date.is_some()
        && (base.published_date.is_none() || incoming.meta_fetched_at >= base.meta_fetched_at)
    {
        base.published_date = incoming.published_date.clone();
    }
    if incoming.year.is_some() {
        base.year = incoming.year;
    }
    if incoming.updated_date.as_deref().unwrap_or("") >= base.updated_date.as_deref().unwrap_or("")
        && incoming.updated_date.is_some()
    {
        base.updated_date = incoming.updated_date.clone();
    }
    if incoming.latest_version.is_some() {
        base.latest_version = incoming.latest_version.clone();
    }
    if incoming.journal_ref.is_some() {
        base.journal_ref = incoming.journal_ref.clone();
    }
    if incoming.comments.is_some() {
        base.comments = incoming.comments.clone();
    }
    if incoming.venue.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        base.venue = incoming.venue.clone();
    }
    if incoming.citation_count.is_some() {
        base.citation_count = incoming.citation_count;
    }
    if incoming.influential_citation_count.is_some() {
        base.influential_citation_count = incoming.influential_citation_count;
    }
    if incoming.tldr.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        base.tldr = incoming.tldr.clone();
    }
    if incoming
        .s2_bibtex
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        base.s2_bibtex = incoming.s2_bibtex.clone();
    }
    if incoming.url.is_some() && base.url.is_none() {
        base.url = incoming.url.clone();
    }
    if incoming.pdf_url.is_some() {
        base.pdf_url = incoming.pdf_url.clone();
    }
    if incoming.open_access_pdf_url.is_some() {
        base.open_access_pdf_url = incoming.open_access_pdf_url.clone();
    }
    if incoming.latex_source_status != LatexSourceStatus::Unknown {
        base.latex_source_status = incoming.latex_source_status;
    }
    if incoming.meta_fetched_at > base.meta_fetched_at {
        base.meta_fetched_at = incoming.meta_fetched_at;
    }
    if incoming.metrics_fetched_at > base.metrics_fetched_at {
        base.metrics_fetched_at = incoming.metrics_fetched_at;
        base.metrics_source = incoming.metrics_source.or(base.metrics_source);
        base.metrics_retry_after = 0;
        base.last_error = None;
    }
    base
}

fn upsert_paper_in_tx(
    tx: &rusqlite::Transaction<'_>,
    preferred_key: Option<&str>,
    incoming: &Paper,
) -> Result<Paper, String> {
    let existing = find_existing_paper_in_tx(tx, preferred_key, incoming)?;
    let existing_key = existing.as_ref().map(|p| p.paper_key.clone());
    let merged = merge_paper(existing, incoming);
    let authors_json = serde_json::to_string(&merged.authors).map_err(|e| e.to_string())?;
    let authors_text = merged.authors.join(" ");
    let categories = merged.categories.join(" ");

    if let Some(key) = existing_key {
        let mut stmt = tx
            .prepare_cached(SQL_UPDATE_PAPER)
            .map_err(|e| e.to_string())?;
        stmt.execute(params![
            merged.arxiv_id,
            merged.doi,
            merged.s2_id,
            merged.title,
            merged.normalized_title,
            authors_json,
            authors_text,
            merged.abstract_text,
            categories,
            merged.published_date,
            merged.year,
            merged.updated_date,
            merged.latest_version,
            merged.journal_ref,
            merged.comments,
            merged.venue,
            merged.citation_count,
            merged.influential_citation_count,
            merged.tldr,
            merged.s2_bibtex,
            merged.url,
            merged.pdf_url,
            merged.open_access_pdf_url,
            merged.latex_source_status.as_str(),
            merged.meta_fetched_at,
            merged.metrics_fetched_at,
            merged.metrics_source.map(MetricsSource::as_str),
            merged.metrics_retry_after,
            merged.last_error,
            key,
        ])
        .map_err(|e| e.to_string())?;
    } else {
        let mut stmt = tx
            .prepare_cached(SQL_INSERT_PAPER)
            .map_err(|e| e.to_string())?;
        stmt.execute(params![
            merged.paper_key,
            merged.arxiv_id,
            merged.doi,
            merged.s2_id,
            merged.title,
            merged.normalized_title,
            authors_json,
            authors_text,
            merged.abstract_text,
            categories,
            merged.published_date,
            merged.year,
            merged.updated_date,
            merged.latest_version,
            merged.journal_ref,
            merged.comments,
            merged.venue,
            merged.citation_count,
            merged.influential_citation_count,
            merged.tldr,
            merged.s2_bibtex,
            merged.url,
            merged.pdf_url,
            merged.open_access_pdf_url,
            merged.latex_source_status.as_str(),
            merged.meta_fetched_at,
            merged.metrics_fetched_at,
            merged.metrics_source.map(MetricsSource::as_str),
            merged.metrics_retry_after,
            merged.last_error,
        ])
        .map_err(|e| e.to_string())?;
    }
    Ok(merged)
}

fn configure_connection(conn: &Connection) -> Result<(), String> {
    conn.busy_timeout(Duration::from_millis(5000))
        .map_err(|e| e.to_string())?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    let _ = conn.pragma_update(None, "temp_store", "MEMORY");
    let _ = conn.pragma_update(None, "cache_size", -32_000i64); // ~32 MB page cache
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS papers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            paper_key TEXT NOT NULL UNIQUE,
            arxiv_id TEXT,
            doi TEXT,
            s2_id TEXT,
            title TEXT NOT NULL,
            normalized_title TEXT NOT NULL,
            authors_json TEXT NOT NULL DEFAULT '[]',
            authors_text TEXT NOT NULL DEFAULT '',
            abstract_text TEXT,
            categories TEXT NOT NULL DEFAULT '',
            published_date TEXT,
            year INTEGER,
            updated_date TEXT,
            latest_version TEXT,
            journal_ref TEXT,
            comments TEXT,
            venue TEXT,
            citation_count INTEGER,
            influential_citation_count INTEGER,
            tldr TEXT,
            s2_bibtex TEXT,
            url TEXT,
            pdf_url TEXT,
            open_access_pdf_url TEXT,
            latex_source_status TEXT NOT NULL DEFAULT 'unknown',
            meta_fetched_at INTEGER NOT NULL DEFAULT 0,
            metrics_fetched_at INTEGER NOT NULL DEFAULT 0,
            metrics_source TEXT,
            metrics_retry_after INTEGER NOT NULL DEFAULT 0,
            last_error TEXT
        );

        CREATE INDEX IF NOT EXISTS idx_papers_arxiv_id ON papers(arxiv_id);
        CREATE INDEX IF NOT EXISTS idx_papers_doi ON papers(doi);
        CREATE INDEX IF NOT EXISTS idx_papers_s2_id ON papers(s2_id);
        CREATE INDEX IF NOT EXISTS idx_papers_norm_title ON papers(normalized_title);
        CREATE INDEX IF NOT EXISTS idx_papers_year ON papers(year);

        CREATE VIRTUAL TABLE IF NOT EXISTS papers_fts USING fts5(
            title,
            authors_text,
            content='papers',
            content_rowid='id',
            tokenize='unicode61 remove_diacritics 2'
        );

        CREATE VIRTUAL TABLE IF NOT EXISTS papers_trigram_fts USING fts5(
            normalized_title,
            content='papers',
            content_rowid='id',
            tokenize='trigram'
        );

        CREATE TRIGGER IF NOT EXISTS papers_ai AFTER INSERT ON papers BEGIN
            INSERT INTO papers_fts(rowid, title, authors_text)
            VALUES (new.id, new.title, new.authors_text);
            INSERT INTO papers_trigram_fts(rowid, normalized_title)
            VALUES (new.id, new.normalized_title);
        END;

        CREATE TRIGGER IF NOT EXISTS papers_ad AFTER DELETE ON papers BEGIN
            INSERT INTO papers_fts(papers_fts, rowid, title, authors_text)
            VALUES('delete', old.id, old.title, old.authors_text);
            INSERT INTO papers_trigram_fts(papers_trigram_fts, rowid, normalized_title)
            VALUES('delete', old.id, old.normalized_title);
        END;

        CREATE TRIGGER IF NOT EXISTS papers_au_fts AFTER UPDATE OF title, authors_text ON papers
        WHEN old.title IS NOT new.title OR old.authors_text IS NOT new.authors_text BEGIN
            INSERT INTO papers_fts(papers_fts, rowid, title, authors_text)
            VALUES('delete', old.id, old.title, old.authors_text);
            INSERT INTO papers_fts(rowid, title, authors_text)
            VALUES (new.id, new.title, new.authors_text);
        END;

        CREATE TRIGGER IF NOT EXISTS papers_au_tri AFTER UPDATE OF normalized_title ON papers
        WHEN old.normalized_title IS NOT new.normalized_title BEGIN
            INSERT INTO papers_trigram_fts(papers_trigram_fts, rowid, normalized_title)
            VALUES('delete', old.id, old.normalized_title);
            INSERT INTO papers_trigram_fts(rowid, normalized_title)
            VALUES (new.id, new.normalized_title);
        END;

        CREATE TABLE IF NOT EXISTS query_cache (
            query_key TEXT PRIMARY KEY,
            paper_keys_json TEXT NOT NULL,
            total_hint INTEGER,
            fetched_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL,
            stale_until INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS recent_queries (
            query TEXT NOT NULL,
            mode TEXT NOT NULL,
            used_at INTEGER NOT NULL,
            PRIMARY KEY (query, mode)
        );",
    )
    .map_err(|e| format!("failed to initialize scholar schema: {e}"))?;
    upgrade_fts_update_triggers(conn)?;
    normalize_recent_queries(conn)
}

/// Upgrade pre-existing FTS update triggers that lacked `WHEN` guards so metrics-only
/// updates no longer delete and re-insert unchanged FTS5 / trigram entries.
fn upgrade_fts_update_triggers(conn: &Connection) -> Result<(), String> {
    let fts_sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'papers_au_fts'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if fts_sql.as_deref().is_some_and(|s| !s.contains("WHEN")) {
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS papers_au_fts;
             CREATE TRIGGER papers_au_fts AFTER UPDATE OF title, authors_text ON papers
             WHEN old.title IS NOT new.title OR old.authors_text IS NOT new.authors_text BEGIN
                 INSERT INTO papers_fts(papers_fts, rowid, title, authors_text)
                 VALUES('delete', old.id, old.title, old.authors_text);
                 INSERT INTO papers_fts(rowid, title, authors_text)
                 VALUES (new.id, new.title, new.authors_text);
             END;",
        )
        .map_err(|e| e.to_string())?;
    }

    let tri_sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'papers_au_tri'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if tri_sql.as_deref().is_some_and(|s| !s.contains("WHEN")) {
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS papers_au_tri;
             CREATE TRIGGER papers_au_tri AFTER UPDATE OF normalized_title ON papers
             WHEN old.normalized_title IS NOT new.normalized_title BEGIN
                 INSERT INTO papers_trigram_fts(papers_trigram_fts, rowid, normalized_title)
                 VALUES('delete', old.id, old.normalized_title);
                 INSERT INTO papers_trigram_fts(rowid, normalized_title)
                 VALUES (new.id, new.normalized_title);
             END;",
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn parse_recent_mode(raw: &str) -> SearchMode {
    match raw {
        "s2" => SearchMode::SemanticScholar,
        _ => SearchMode::Arxiv,
    }
}

fn normalize_recent_queries(conn: &Connection) -> Result<(), String> {
    let rows: Vec<(String, String, i64)> = {
        let mut stmt = conn
            .prepare("SELECT query, mode, used_at FROM recent_queries ORDER BY used_at DESC")
            .map_err(|e| e.to_string())?;
        let iter = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        collect_rows(iter)?
    };
    let mut seen: HashSet<(SearchMode, String)> = HashSet::new();
    let mut cleaned: Vec<(String, &'static str, i64)> = Vec::new();
    let mut needs_rewrite = false;
    for (q, mode_str, used_at) in rows {
        let trimmed = q.trim().to_owned();
        let mode = parse_recent_mode(&mode_str);
        let canonical_mode = match mode {
            SearchMode::Arxiv => "arxiv",
            SearchMode::SemanticScholar => "s2",
        };
        if trimmed.is_empty() || trimmed != q || canonical_mode != mode_str {
            needs_rewrite = true;
        }
        if trimmed.is_empty() {
            continue;
        }
        let key = (mode, trimmed.to_lowercase());
        if seen.insert(key) {
            cleaned.push((trimmed, canonical_mode, used_at));
        } else {
            needs_rewrite = true;
        }
    }
    if needs_rewrite {
        conn.execute("DELETE FROM recent_queries", [])
            .map_err(|e| e.to_string())?;
        for (q, mode_str, used_at) in cleaned.into_iter().take(12) {
            conn.execute(
                "INSERT INTO recent_queries (query, mode, used_at) VALUES (?1, ?2, ?3)",
                params![q, mode_str, used_at],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn upserts_merges_and_searches_cached_papers() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("scholar.sqlite3");
        let mut store = ScholarStore::open(&db_path).unwrap();

        let arxiv_paper = Paper {
            paper_key: "arxiv:1706.03762".into(),
            arxiv_id: Some("1706.03762".into()),
            title: "Attention Is All You Need".into(),
            normalized_title: normalize_title("Attention Is All You Need"),
            authors: vec!["Ashish Vaswani".into(), "Noam Shazeer".into()],
            abstract_text: Some("Updated transformer abstract.".into()),
            categories: vec!["cs.CL".into(), "cs.LG".into()],
            published_date: Some("2017-06-12".into()),
            year: Some(2017),
            updated_date: Some("2023-08-02".into()),
            latest_version: Some("v7".into()),
            meta_fetched_at: 1_700_000_000,
            ..Default::default()
        };
        store.upsert_paper(&arxiv_paper).unwrap();
        assert_eq!(store.stats().unwrap().paper_count, 1);

        let by_id = store
            .get_by_id(&PaperId::Arxiv("1706.03762".into()))
            .unwrap()
            .unwrap();
        assert_eq!(by_id.latest_version.as_deref(), Some("v7"));
        assert_eq!(by_id.authors, vec!["Ashish Vaswani", "Noam Shazeer"]);

        // Autocomplete prefix & fuzzy search.
        let ac = store.autocomplete_local("attention is", 5).unwrap();
        assert_eq!(ac.len(), 1);
        assert_eq!(ac[0].arxiv_id.as_deref(), Some("1706.03762"));

        let fuzzy = store
            .search_local("all you need", &SearchFilter::default(), 10)
            .unwrap();
        assert_eq!(fuzzy.len(), 1);
        assert_eq!(fuzzy[0].paper_key, "arxiv:1706.03762");

        // Enrich from S2 and confirm merge preserves arXiv categories & abstract.
        let s2_update = Paper {
            paper_key: "arxiv:1706.03762".into(),
            arxiv_id: Some("1706.03762".into()),
            s2_id: Some("204e3073870fae3d05bcbc2f6a8e263d9b72e776".into()),
            title: "Attention Is All You Need".into(),
            venue: Some("NeurIPS".into()),
            citation_count: Some(142_000),
            tldr: Some("Transformer based solely on attention.".into()),
            metrics_fetched_at: 1_700_000_000,
            metrics_source: Some(MetricsSource::SemanticScholar),
            ..Default::default()
        };
        let merged = store.upsert_paper(&s2_update).unwrap();
        assert_eq!(merged.citation_count, Some(142_000));
        assert_eq!(merged.categories, vec!["cs.CL", "cs.LG"]);
        assert_eq!(
            merged.abstract_text.as_deref(),
            Some("Updated transformer abstract.")
        );
    }

    #[test]
    fn merges_recent_queries_per_engine_keeping_latest() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("scholar.sqlite3");

        // Seed a legacy `local_arxiv` row alongside a new `arxiv` row and an `s2` row.
        {
            let store = ScholarStore::open(&db_path).unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO recent_queries (query, mode, used_at) VALUES (?1, ?2, ?3)",
                    params!["Memory", "local_arxiv", 100i64],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO recent_queries (query, mode, used_at) VALUES (?1, ?2, ?3)",
                    params!["Memory", "arxiv", 200i64],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO recent_queries (query, mode, used_at) VALUES (?1, ?2, ?3)",
                    params!["Attention", "local_arxiv", 150i64],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO recent_queries (query, mode, used_at) VALUES (?1, ?2, ?3)",
                    params!["Attention", "s2", 180i64],
                )
                .unwrap();
        }

        // Re-opening runs schema normalization and merges same-engine duplicates.
        let store = ScholarStore::open(&db_path).unwrap();
        let list = store.list_recent_queries(10).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].query, "Memory");
        assert_eq!(list[0].mode, SearchMode::Arxiv);
        assert_eq!(list[0].used_at, 200);
        assert_eq!(list[1].query, "Attention");
        assert_eq!(list[1].mode, SearchMode::SemanticScholar);
        assert_eq!(list[2].query, "Attention");
        assert_eq!(list[2].mode, SearchMode::Arxiv);

        // Recording a differently-cased query on the same engine replaces the older row.
        store
            .record_recent_query("  memory  ", SearchMode::Arxiv, 350)
            .unwrap();
        let updated = store.list_recent_queries(10).unwrap();
        assert_eq!(updated.len(), 3);
        assert_eq!(updated[0].query, "memory");
        assert_eq!(updated[0].mode, SearchMode::Arxiv);
        assert_eq!(updated[0].used_at, 350);
    }

    #[test]
    fn upgrades_legacy_fts_triggers_and_pushes_filters_into_sql() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("scholar-filters.sqlite3");
        let store = ScholarStore::open(&db_path).unwrap();

        // Simulate legacy unguarded trigger and confirm reopen upgrades it with WHEN guard.
        store
            .conn
            .execute_batch(
                "DROP TRIGGER papers_au_fts;
                 CREATE TRIGGER papers_au_fts AFTER UPDATE OF title, authors_text ON papers BEGIN
                     INSERT INTO papers_fts(papers_fts, rowid, title, authors_text)
                     VALUES('delete', old.id, old.title, old.authors_text);
                     INSERT INTO papers_fts(rowid, title, authors_text)
                     VALUES (new.id, new.title, new.authors_text);
                 END;",
            )
            .unwrap();
        drop(store);

        let mut store = ScholarStore::open(&db_path).unwrap();
        let trigger_sql: String = store
            .conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'papers_au_fts'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(trigger_sql.contains("WHEN"));

        store
            .upsert_papers(&[
                Paper {
                    paper_key: "arxiv:2401.00001".into(),
                    arxiv_id: Some("2401.00001".into()),
                    title: "Sparse Transformer Routing".into(),
                    normalized_title: normalize_title("Sparse Transformer Routing"),
                    authors: vec!["Alice Smith".into()],
                    categories: vec!["cs.CL".into(), "cs.LG".into()],
                    year: Some(2024),
                    citation_count: Some(50),
                    ..Default::default()
                },
                Paper {
                    paper_key: "arxiv:2101.00002".into(),
                    arxiv_id: Some("2101.00002".into()),
                    title: "Sparse Transformer Vision".into(),
                    normalized_title: normalize_title("Sparse Transformer Vision"),
                    authors: vec!["Bob Jones".into()],
                    categories: vec!["cs.CV".into()],
                    year: Some(2021),
                    citation_count: Some(500),
                    ..Default::default()
                },
            ])
            .unwrap();

        let filtered = store
            .search_local(
                "sparse transformer",
                &SearchFilter {
                    category: Some("cs.CL".into()),
                    year_from: Some(2023),
                    year_to: None,
                    has_pdf_only: true,
                    sort_by: SortBy::Relevance,
                },
                10,
            )
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].paper_key, "arxiv:2401.00001");

        // Wildcard category prefix `cs.*` matches both.
        let wildcard = store
            .search_local(
                "sparse transformer",
                &SearchFilter {
                    category: Some("cs.*".into()),
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(wildcard.len(), 2);

        // Batch enrichment updates matched paper and marks missing paper checked in one tx.
        let enriched = store
            .apply_metrics_enrichment_batch(
                &[
                    (
                        "arxiv:2401.00001".into(),
                        Some(Paper {
                            paper_key: "arxiv:2401.00001".into(),
                            arxiv_id: Some("2401.00001".into()),
                            title: "Sparse Transformer Routing".into(),
                            citation_count: Some(99),
                            metrics_fetched_at: 1_700_000_500,
                            metrics_source: Some(MetricsSource::SemanticScholar),
                            ..Default::default()
                        }),
                    ),
                    ("arxiv:2101.00002".into(), None),
                ],
                1_700_000_500,
                MetricsSource::SemanticScholar,
            )
            .unwrap();
        assert_eq!(enriched.len(), 1);
        assert_eq!(enriched[0].citation_count, Some(99));
        let checked = store.get_by_key("arxiv:2101.00002").unwrap().unwrap();
        assert_eq!(checked.metrics_fetched_at, 1_700_000_500);
    }
}
