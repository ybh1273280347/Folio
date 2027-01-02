//! SQLite persistence layer (WAL + FTS5 word & trigram indexes), local search,
//! query cache, and resumable streaming cold-start importer for arXiv OAI snapshots.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::DateTime;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Deserialize;

use crate::{
    identifiers::{PaperId, canonical_paper_key, normalize_arxiv_id, normalize_doi},
    model::{
        AutocompleteItem, ImportProgress, LatexSourceStatus, MetricsSource, Paper, RecentQuery,
        SearchFilter, SearchMode, SnapshotScope, SortBy, StoreStats,
    },
    title_match::{
        build_fts_relaxed_query, build_fts_token_query, build_fts_trigram_query,
        collapse_whitespace, normalize_title, score_title_candidate, tokenize,
    },
};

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

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn stats(&self) -> Result<StoreStats, String> {
        let paper_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM papers", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        let import_row: Option<(String, i64, i64)> = self
            .conn
            .query_row(
                "SELECT source_path, imported_records, complete FROM import_state WHERE singleton = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let (snapshot_path, snapshot_imported, snapshot_complete) = match import_row {
            Some((p, n, c)) => (Some(p), n.max(0) as u64, c != 0),
            None => (None, 0, false),
        };
        Ok(StoreStats {
            paper_count: paper_count.max(0) as u64,
            snapshot_imported,
            snapshot_complete,
            snapshot_path,
        })
    }

    /// Look up a single paper by canonical `paper_key`.
    pub fn get_by_key(&self, paper_key: &str) -> Result<Option<Paper>, String> {
        self.conn
            .query_row(
                &format!("SELECT {PAPER_COLS} FROM papers WHERE paper_key = ?1"),
                params![paper_key],
                row_to_paper,
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Look up a paper by any normalized identifier (`arxiv_id`, `doi`, or `s2_id`).
    pub fn get_by_id(&self, id: &PaperId) -> Result<Option<Paper>, String> {
        let (sql, val) = match id {
            PaperId::Arxiv(v) => (
                format!("SELECT {PAPER_COLS} FROM papers WHERE arxiv_id = ?1 LIMIT 1"),
                v.as_str(),
            ),
            PaperId::Doi(v) => (
                format!("SELECT {PAPER_COLS} FROM papers WHERE doi = ?1 LIMIT 1"),
                v.as_str(),
            ),
            PaperId::S2(v) => (
                format!("SELECT {PAPER_COLS} FROM papers WHERE s2_id = ?1 LIMIT 1"),
                v.as_str(),
            ),
        };
        self.conn
            .query_row(&sql, params![val], row_to_paper)
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Look up papers matching an exact normalized title.
    pub fn get_by_normalized_title(&self, normalized: &str, limit: usize) -> Result<Vec<Paper>, String> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {PAPER_COLS} FROM papers WHERE normalized_title = ?1 ORDER BY COALESCE(citation_count, -1) DESC LIMIT ?2"
            ))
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
        let mut out_map: HashMap<String, Paper> = HashMap::with_capacity(keys.len());
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {PAPER_COLS} FROM papers WHERE paper_key = ?1"))
            .map_err(|e| e.to_string())?;
        for key in keys {
            if out_map.contains_key(key) {
                continue;
            }
            if let Some(paper) = stmt
                .query_row(params![key], row_to_paper)
                .optional()
                .map_err(|e| e.to_string())?
            {
                out_map.insert(key.clone(), paper);
            }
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

    /// Upsert a paper with non-destructive merge: preserves existing metrics when refreshing
    /// arXiv metadata, and preserves arXiv details when enriching from S2.
    pub fn upsert_paper(&mut self, incoming: &Paper) -> Result<Paper, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        let merged = upsert_paper_in_tx(&tx, incoming)?;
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
            merged.push(upsert_paper_in_tx(&tx, paper)?);
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(merged)
    }

    /// Update only the LaTeX source availability status for a paper.
    pub fn set_latex_source_status(
        &self,
        paper_key: &str,
        status: LatexSourceStatus,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE papers SET latex_source_status = ?1 WHERE paper_key = ?2",
                params![status.as_str(), paper_key],
            )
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
        let mut stmt = self
            .conn
            .prepare(
                "UPDATE papers SET metrics_retry_after = ?1, last_error = ?2 WHERE paper_key = ?3",
            )
            .map_err(|e| e.to_string())?;
        for key in paper_keys {
            stmt.execute(params![retry_after, error, key])
                .map_err(|e| e.to_string())?;
        }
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
        let mut stmt = self
            .conn
            .prepare(
                "UPDATE papers SET metrics_fetched_at = ?1, metrics_source = COALESCE(metrics_source, ?2), metrics_retry_after = 0, last_error = NULL WHERE paper_key = ?3",
            )
            .map_err(|e| e.to_string())?;
        for key in paper_keys {
            stmt.execute(params![checked_at, source.as_str(), key])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Instant local autocomplete (exact ID -> normalized title prefix -> FTS5 token prefix).
    pub fn autocomplete_local(&self, raw_query: &str, limit: usize) -> Result<Vec<AutocompleteItem>, String> {
        let trimmed = raw_query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        let mut results: Vec<Paper> = Vec::with_capacity(limit);
        let mut seen: HashSet<String> = HashSet::with_capacity(limit * 2);

        // 1. Exact ID lookup if input looks like an arXiv ID or DOI.
        if let Some(arxiv) = normalize_arxiv_id(trimmed)
            && let Some(paper) = self.get_by_id(&PaperId::Arxiv(arxiv))?
        {
            seen.insert(paper.paper_key.clone());
            results.push(paper);
        } else if let Some(doi) = normalize_doi(trimmed)
            && let Some(paper) = self.get_by_id(&PaperId::Doi(doi))?
        {
            seen.insert(paper.paper_key.clone());
            results.push(paper);
        }

        // 2. Prefix match on indexed `normalized_title` (fast B-Tree range scan).
        let normalized = normalize_title(trimmed);
        if results.len() < limit && normalized.len() >= 2 {
            let prefix_end = format!("{normalized}\u{10ffff}");
            let mut stmt = self
                .conn
                .prepare(&format!(
                    "SELECT {PAPER_COLS} FROM papers \
                     WHERE normalized_title >= ?1 AND normalized_title < ?2 \
                     ORDER BY COALESCE(citation_count, -1) DESC, published_date DESC \
                     LIMIT ?3"
                ))
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(
                    params![normalized, prefix_end, (limit * 3) as i64],
                    row_to_paper,
                )
                .map_err(|e| e.to_string())?;
            for paper in collect_rows(rows)? {
                if seen.insert(paper.paper_key.clone()) {
                    results.push(paper);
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
                    .prepare(&format!(
                        "SELECT {PAPER_COLS_P} FROM papers_fts \
                         JOIN papers p ON p.id = papers_fts.rowid \
                         WHERE papers_fts MATCH ?1 \
                         ORDER BY bm25(papers_fts, 2.0, 0.5) \
                         LIMIT ?2"
                    ))
                    .map_err(|e| e.to_string())?;
                if let Ok(rows) = stmt.query_map(params![fts_q, (limit * 3) as i64], row_to_paper)
                    && let Ok(papers) = collect_rows(rows)
                {
                    for paper in papers {
                        if seen.insert(paper.paper_key.clone()) {
                            results.push(paper);
                            if results.len() >= limit {
                                break;
                            }
                        }
                    }
                }
            }
        }

        Ok(results
            .into_iter()
            .take(limit)
            .map(|p| AutocompleteItem {
                authors_summary: p.short_authors(),
                year: p.effective_year(),
                paper_key: p.paper_key,
                arxiv_id: p.arxiv_id,
                title: p.title,
                citation_count: p.citation_count,
                from_cache: true,
            })
            .collect())
    }

    /// Local title & similarity search combining exact title, FTS5 word BM25, FTS5 trigram,
    /// and composite in-memory re-ranking.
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

        let mut candidates: HashMap<String, (Paper, f64)> = HashMap::new();

        // Stage 1: Exact normalized title match.
        for paper in self.get_by_normalized_title(&normalized, 10)? {
            candidates.insert(paper.paper_key.clone(), (paper, 2.0));
        }

        // Stage 2: Prefix match on normalized_title.
        if normalized.len() >= 3 {
            let prefix_end = format!("{normalized}\u{10ffff}");
            let mut stmt = self
                .conn
                .prepare(&format!(
                    "SELECT {PAPER_COLS} FROM papers \
                     WHERE normalized_title >= ?1 AND normalized_title < ?2 \
                     LIMIT ?3"
                ))
                .map_err(|e| e.to_string())?;
            if let Ok(rows) =
                stmt.query_map(params![normalized, prefix_end, recall_cap as i64], row_to_paper)
                && let Ok(papers) = collect_rows(rows)
            {
                for paper in papers {
                    candidates
                        .entry(paper.paper_key.clone())
                        .and_modify(|(_, boost)| *boost = boost.max(1.5))
                        .or_insert((paper, 1.5));
                }
            }
        }

        // Stage 3: FTS5 unicode61 AND query (title weighted 2.5x over authors).
        if let Some(fts_q) = build_fts_token_query(&tokens, true) {
            self.collect_fts_candidates(&fts_q, recall_cap, 1.2, &mut candidates)?;
        }

        // Stage 4: FTS5 trigram recall for substring/typo tolerance (only if query >= 3 chars).
        if let Some(tri_q) = build_fts_trigram_query(&normalized) {
            let mut stmt = self
                .conn
                .prepare(&format!(
                    "SELECT {PAPER_COLS_P} FROM papers_trigram_fts \
                     JOIN papers p ON p.id = papers_trigram_fts.rowid \
                     WHERE papers_trigram_fts MATCH ?1 \
                     LIMIT ?2"
                ))
                .map_err(|e| e.to_string())?;
            if let Ok(rows) = stmt.query_map(params![tri_q, recall_cap as i64], row_to_paper)
                && let Ok(papers) = collect_rows(rows)
            {
                for paper in papers {
                    candidates
                        .entry(paper.paper_key.clone())
                        .and_modify(|(_, boost)| *boost = boost.max(1.1))
                        .or_insert((paper, 1.1));
                }
            }
        }

        // Stage 5: Relaxed OR recall when AND + trigram returned sparse results (e.g. approximate title).
        if candidates.len() < limit
            && tokens.len() >= 2
            && let Some(or_q) = build_fts_relaxed_query(&tokens)
        {
            self.collect_fts_candidates(&or_q, recall_cap, 0.4, &mut candidates)?;
        }

        let mut scored: Vec<(Paper, f64)> = candidates
            .into_values()
            .filter(|(paper, _)| matches_filter(paper, filter))
            .map(|(paper, fts_boost)| {
                let authors_lower = paper.authors.join(" ").to_ascii_lowercase();
                let score = score_title_candidate(
                    &normalized,
                    &tokens,
                    &paper.normalized_title,
                    &authors_lower,
                    fts_boost,
                    paper.citation_count,
                );
                (paper, score)
            })
            .collect();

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

        Ok(scored.into_iter().take(limit).map(|(p, _)| p).collect())
    }

    fn collect_fts_candidates(
        &self,
        fts_query: &str,
        limit: usize,
        max_boost: f64,
        out: &mut HashMap<String, (Paper, f64)>,
    ) -> Result<(), String> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {PAPER_COLS_P}, bm25(papers_fts, 2.5, 0.5) AS rank \
                 FROM papers_fts \
                 JOIN papers p ON p.id = papers_fts.rowid \
                 WHERE papers_fts MATCH ?1 \
                 ORDER BY rank \
                 LIMIT ?2"
            ))
            .map_err(|e| e.to_string())?;
        let Ok(rows) = stmt.query_map(params![fts_query, limit as i64], |row| {
            let paper = row_to_paper(row)?;
            let rank: f64 = row.get(27)?;
            Ok((paper, rank))
        }) else {
            return Ok(());
        };
        for item in rows.flatten() {
            let (paper, rank) = item;
            // FTS5 bm25 returns negative scores where more negative = better match.
            let boost = (max_boost * (1.0 - (1.0 / (1.0 + (-rank).max(0.0))))).max(0.1);
            out.entry(paper.paper_key.clone())
                .and_modify(|(_, existing)| *existing = existing.max(boost))
                .or_insert((paper, boost));
        }
        Ok(())
    }

    /// Read a cached query entry by key.
    pub fn get_query_cache(&self, query_key: &str) -> Result<Option<CachedQuery>, String> {
        self.conn
            .query_row(
                "SELECT query_key, paper_keys_json, total_hint, fetched_at, expires_at, stale_until \
                 FROM query_cache WHERE query_key = ?1",
                params![query_key],
                |row| {
                    let keys_json: String = row.get(1)?;
                    let paper_keys: Vec<String> =
                        serde_json::from_str(&keys_json).unwrap_or_default();
                    let total_hint: Option<i64> = row.get(2)?;
                    Ok(CachedQuery {
                        query_key: row.get(0)?,
                        paper_keys,
                        total_hint: total_hint.and_then(|n| usize::try_from(n).ok()),
                        fetched_at: row.get(3)?,
                        expires_at: row.get(4)?,
                        stale_until: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Write or replace a query cache entry.
    pub fn put_query_cache(&self, entry: &CachedQuery) -> Result<(), String> {
        let keys_json = serde_json::to_string(&entry.paper_keys).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO query_cache \
                 (query_key, paper_keys_json, total_hint, fetched_at, expires_at, stale_until) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    entry.query_key,
                    keys_json,
                    entry.total_hint.map(|n| n as i64),
                    entry.fetched_at,
                    entry.expires_at,
                    entry.stale_until,
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Record a recent search query (keeping the most recent 12).
    pub fn record_recent_query(&self, query: &str, mode: SearchMode, now: i64) -> Result<(), String> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let mode_str = match mode {
            SearchMode::LocalArxiv => "local_arxiv",
            SearchMode::SemanticScholar => "s2",
        };
        self.conn
            .execute(
                "INSERT INTO recent_queries (query, mode, used_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(query, mode) DO UPDATE SET used_at = excluded.used_at",
                params![trimmed, mode_str, now],
            )
            .map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "DELETE FROM recent_queries WHERE rowid NOT IN \
                 (SELECT rowid FROM recent_queries ORDER BY used_at DESC LIMIT 12)",
                [],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_recent_queries(&self, limit: usize) -> Result<Vec<RecentQuery>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT query, mode, used_at FROM recent_queries ORDER BY used_at DESC LIMIT ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                let mode_str: String = row.get(1)?;
                let mode = match mode_str.as_str() {
                    "s2" => SearchMode::SemanticScholar,
                    _ => SearchMode::LocalArxiv,
                };
                Ok(RecentQuery {
                    query: row.get(0)?,
                    mode,
                    used_at: row.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        collect_rows(rows)
    }

    /// Stream-import an arXiv OAI JSONL snapshot into SQLite with resumable byte-offset checkpointing.
    ///
    /// - Deduplicates repeated arXiv IDs by retaining the record with the newest `update_date`
    ///   (later line wins on ties), matching `wisepen-scholar-service`.
    /// - Can be cancelled via `cancel` at batch boundaries; already-committed batches remain searchable.
    pub fn import_arxiv_snapshot(
        &mut self,
        source_path: impl AsRef<Path>,
        scope: SnapshotScope,
        batch_size: usize,
        cancel: &AtomicBool,
        mut on_progress: impl FnMut(&ImportProgress),
    ) -> Result<ImportProgress, String> {
        let source_path = source_path.as_ref();
        let canonical = std::fs::canonicalize(source_path).unwrap_or_else(|_| source_path.to_path_buf());
        let meta = std::fs::metadata(&canonical)
            .map_err(|e| format!("failed to stat snapshot {}: {e}", canonical.display()))?;
        let source_size = meta.len();
        let source_mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let source_str = canonical.to_string_lossy().to_string();
        let scope_str = scope.as_str();

        let existing: Option<(String, i64, i64, String, i64, i64, i64, i64)> = self
            .conn
            .query_row(
                "SELECT source_path, source_size, source_mtime, scope, byte_offset, scanned_records, imported_records, complete \
                 FROM import_state WHERE singleton = 1",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let (mut byte_offset, mut scanned_records, mut imported_records, mut complete) =
            match existing {
                Some((p, sz, mt, sc, off, scan, imp, done))
                    if p == source_str
                        && sz == source_size as i64
                        && mt == source_mtime
                        && sc == scope_str =>
                {
                    (
                        off.max(0) as u64,
                        scan.max(0) as u64,
                        imp.max(0) as u64,
                        done != 0,
                    )
                }
                _ => {
                    self.conn
                        .execute(
                            "INSERT OR REPLACE INTO import_state \
                             (singleton, source_path, source_size, source_mtime, scope, byte_offset, scanned_records, imported_records, complete) \
                             VALUES (1, ?1, ?2, ?3, ?4, 0, 0, 0, 0)",
                            params![source_str, source_size as i64, source_mtime, scope_str],
                        )
                        .map_err(|e| e.to_string())?;
                    (0, 0, 0, false)
                }
            };

        let mut progress = ImportProgress {
            bytes_read: byte_offset,
            total_bytes: source_size,
            scanned_records,
            imported_records,
            complete,
        };
        on_progress(&progress);
        if complete {
            return Ok(progress);
        }

        let file = File::open(&canonical)
            .map_err(|e| format!("failed to open snapshot {}: {e}", canonical.display()))?;
        let mut reader = BufReader::with_capacity(512 * 1024, file);
        reader
            .seek(SeekFrom::Start(byte_offset))
            .map_err(|e| format!("failed to seek snapshot: {e}"))?;

        let batch_cap = batch_size.clamp(500, 20_000);
        let mut line = String::new();
        let mut batch: Vec<Paper> = Vec::with_capacity(batch_cap);

        while !complete {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            batch.clear();
            let mut batch_scanned = 0u64;

            for _ in 0..batch_cap {
                line.clear();
                let n = reader
                    .read_line(&mut line)
                    .map_err(|e| format!("failed reading snapshot: {e}"))?;
                if n == 0 {
                    complete = true;
                    break;
                }
                byte_offset += n as u64;
                batch_scanned += 1;

                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(raw) = serde_json::from_str::<ArxivSnapshotRow>(trimmed) else {
                    continue;
                };
                if !scope.matches_categories(&raw.categories) {
                    continue;
                }
                if let Some(paper) = snapshot_row_to_paper(raw) {
                    batch.push(paper);
                }
            }

            scanned_records += batch_scanned;
            let tx = self.conn.transaction().map_err(|e| e.to_string())?;
            let mut batch_imported = 0u64;
            if !batch.is_empty() {
                // Deduplicate within the batch by arxiv_id, keeping latest updated_date (later line wins on tie).
                let mut dedup: HashMap<String, Paper> = HashMap::with_capacity(batch.len());
                for paper in batch.drain(..) {
                    match dedup.get(&paper.paper_key) {
                        Some(prev)
                            if prev.updated_date.as_deref().unwrap_or("")
                                > paper.updated_date.as_deref().unwrap_or("") => {}
                        _ => {
                            dedup.insert(paper.paper_key.clone(), paper);
                        }
                    }
                }
                for paper in dedup.into_values() {
                    if upsert_snapshot_paper_in_tx(&tx, &paper)? {
                        batch_imported += 1;
                    }
                }
            }
            imported_records += batch_imported;
            tx.execute(
                "UPDATE import_state SET byte_offset = ?1, scanned_records = ?2, imported_records = ?3, complete = ?4 WHERE singleton = 1",
                params![
                    byte_offset as i64,
                    scanned_records as i64,
                    imported_records as i64,
                    i64::from(complete)
                ],
            )
            .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;

            progress = ImportProgress {
                bytes_read: byte_offset,
                total_bytes: source_size,
                scanned_records,
                imported_records,
                complete,
            };
            on_progress(&progress);
        }

        Ok(progress)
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

#[derive(Deserialize)]
struct ArxivSnapshotRow {
    id: String,
    title: String,
    #[serde(default)]
    abstract_text: Option<String>,
    #[serde(rename = "abstract", default)]
    r#abstract: Option<String>,
    #[serde(default)]
    categories: String,
    #[serde(default)]
    doi: Option<String>,
    #[serde(rename = "journal-ref", default)]
    journal_ref: Option<String>,
    #[serde(default)]
    comments: Option<String>,
    #[serde(default)]
    update_date: Option<String>,
    #[serde(default)]
    versions: Vec<ArxivSnapshotVersion>,
    #[serde(default)]
    authors_parsed: Vec<Vec<String>>,
    #[serde(default)]
    authors: Option<String>,
}

#[derive(Deserialize)]
struct ArxivSnapshotVersion {
    #[serde(default)]
    version: String,
    #[serde(default)]
    created: String,
}

fn snapshot_row_to_paper(row: ArxivSnapshotRow) -> Option<Paper> {
    let arxiv_id = normalize_arxiv_id(&row.id)?;
    let title = collapse_whitespace(&row.title);
    if title.is_empty() {
        return None;
    }
    let normalized_title = normalize_title(&title);
    let doi = row.doi.as_deref().and_then(normalize_doi);
    let authors: Vec<String> = if !row.authors_parsed.is_empty() {
        row.authors_parsed
            .into_iter()
            .filter_map(|parts| {
                // arXiv `authors_parsed` layout: [last, first, suffix, ...]
                let last = parts.first().map(String::as_str).unwrap_or("").trim();
                let first = parts.get(1).map(String::as_str).unwrap_or("").trim();
                let suffix = parts.get(2).map(String::as_str).unwrap_or("").trim();
                let name = [first, last, suffix]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                (!name.is_empty()).then_some(name)
            })
            .collect()
    } else if let Some(raw_authors) = row.authors {
        raw_authors
            .split(',')
            .map(|s| collapse_whitespace(s))
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        Vec::new()
    };

    let categories: Vec<String> = row
        .categories
        .split_whitespace()
        .map(str::to_owned)
        .collect();

    let published_date = row
        .versions
        .first()
        .and_then(|v| DateTime::parse_from_rfc2822(&v.created).ok())
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .or_else(|| row.update_date.clone());
    let year = published_date
        .as_deref()
        .and_then(|d| d.get(0..4))
        .and_then(|y| y.parse::<i32>().ok());
    let latest_version = row
        .versions
        .last()
        .map(|v| v.version.trim().to_owned())
        .filter(|s| !s.is_empty());

    let abstract_text = row
        .r#abstract
        .or(row.abstract_text)
        .map(|s| collapse_whitespace(&s))
        .filter(|s| !s.is_empty());

    let paper_key = format!("arxiv:{arxiv_id}");
    Some(Paper {
        paper_key,
        url: Some(format!("https://arxiv.org/abs/{arxiv_id}")),
        pdf_url: Some(format!("https://arxiv.org/pdf/{arxiv_id}.pdf")),
        arxiv_id: Some(arxiv_id),
        doi,
        s2_id: None,
        title,
        normalized_title,
        authors,
        abstract_text,
        categories,
        published_date,
        year,
        updated_date: row.update_date,
        latest_version,
        journal_ref: row
            .journal_ref
            .map(|s| collapse_whitespace(&s))
            .filter(|s| !s.is_empty()),
        comments: row
            .comments
            .map(|s| collapse_whitespace(&s))
            .filter(|s| !s.is_empty()),
        venue: None,
        citation_count: None,
        influential_citation_count: None,
        tldr: None,
        s2_bibtex: None,
        open_access_pdf_url: None,
        latex_source_status: LatexSourceStatus::Unknown,
        meta_fetched_at: 0,
        metrics_fetched_at: 0,
        metrics_source: None,
        metrics_retry_after: 0,
        last_error: None,
    })
}

const PAPER_COLS: &str = "paper_key, arxiv_id, doi, s2_id, title, normalized_title, \
    authors_json, abstract_text, categories, published_date, year, updated_date, \
    latest_version, journal_ref, comments, venue, citation_count, influential_citation_count, \
    tldr, s2_bibtex, url, pdf_url, open_access_pdf_url, latex_source_status, \
    meta_fetched_at, metrics_fetched_at, metrics_source, metrics_retry_after, last_error";

const PAPER_COLS_P: &str = "p.paper_key, p.arxiv_id, p.doi, p.s2_id, p.title, p.normalized_title, \
    p.authors_json, p.abstract_text, p.categories, p.published_date, p.year, p.updated_date, \
    p.latest_version, p.journal_ref, p.comments, p.venue, p.citation_count, p.influential_citation_count, \
    p.tldr, p.s2_bibtex, p.url, p.pdf_url, p.open_access_pdf_url, p.latex_source_status, \
    p.meta_fetched_at, p.metrics_fetched_at, p.metrics_source, p.metrics_retry_after, p.last_error";

fn row_to_paper(row: &Row<'_>) -> rusqlite::Result<Paper> {
    let authors_json: String = row.get(6)?;
    let authors: Vec<String> = serde_json::from_str(&authors_json).unwrap_or_default();
    let categories_raw: String = row.get(8)?;
    let categories: Vec<String> = categories_raw
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let latex_raw: String = row.get(23)?;
    let source_raw: Option<String> = row.get(26)?;
    Ok(Paper {
        paper_key: row.get(0)?,
        arxiv_id: row.get(1)?,
        doi: row.get(2)?,
        s2_id: row.get(3)?,
        title: row.get(4)?,
        normalized_title: row.get(5)?,
        authors,
        abstract_text: row.get(7)?,
        categories,
        published_date: row.get(9)?,
        year: row.get(10)?,
        updated_date: row.get(11)?,
        latest_version: row.get(12)?,
        journal_ref: row.get(13)?,
        comments: row.get(14)?,
        venue: row.get(15)?,
        citation_count: row.get(16)?,
        influential_citation_count: row.get(17)?,
        tldr: row.get(18)?,
        s2_bibtex: row.get(19)?,
        url: row.get(20)?,
        pdf_url: row.get(21)?,
        open_access_pdf_url: row.get(22)?,
        latex_source_status: LatexSourceStatus::from_str(&latex_raw),
        meta_fetched_at: row.get(24)?,
        metrics_fetched_at: row.get(25)?,
        metrics_source: source_raw.as_deref().and_then(MetricsSource::from_str),
        metrics_retry_after: row.get(27)?,
        last_error: row.get(28)?,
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

fn find_existing_paper_in_tx(tx: &rusqlite::Transaction<'_>, incoming: &Paper) -> Result<Option<Paper>, String> {
    if !incoming.paper_key.is_empty()
        && let Some(p) = tx
            .query_row(
                &format!("SELECT {PAPER_COLS} FROM papers WHERE paper_key = ?1"),
                params![incoming.paper_key],
                row_to_paper,
            )
            .optional()
            .map_err(|e| e.to_string())?
    {
        return Ok(Some(p));
    }
    if let Some(arxiv) = incoming.arxiv_id.as_deref()
        && let Some(p) = tx
            .query_row(
                &format!("SELECT {PAPER_COLS} FROM papers WHERE arxiv_id = ?1 LIMIT 1"),
                params![arxiv],
                row_to_paper,
            )
            .optional()
            .map_err(|e| e.to_string())?
    {
        return Ok(Some(p));
    }
    if let Some(doi) = incoming.doi.as_deref()
        && let Some(p) = tx
            .query_row(
                &format!("SELECT {PAPER_COLS} FROM papers WHERE doi = ?1 LIMIT 1"),
                params![doi],
                row_to_paper,
            )
            .optional()
            .map_err(|e| e.to_string())?
    {
        return Ok(Some(p));
    }
    if let Some(s2) = incoming.s2_id.as_deref()
        && let Some(p) = tx
            .query_row(
                &format!("SELECT {PAPER_COLS} FROM papers WHERE s2_id = ?1 LIMIT 1"),
                params![s2],
                row_to_paper,
            )
            .optional()
            .map_err(|e| e.to_string())?
    {
        return Ok(Some(p));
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

fn upsert_paper_in_tx(tx: &rusqlite::Transaction<'_>, incoming: &Paper) -> Result<Paper, String> {
    let existing = find_existing_paper_in_tx(tx, incoming)?;
    let existing_key = existing.as_ref().map(|p| p.paper_key.clone());
    let merged = merge_paper(existing, incoming);
    let authors_json = serde_json::to_string(&merged.authors).map_err(|e| e.to_string())?;
    let authors_text = merged.authors.join(" ");
    let categories = merged.categories.join(" ");

    if let Some(key) = existing_key {
        tx.execute(
            "UPDATE papers SET \
                arxiv_id = ?1, doi = ?2, s2_id = ?3, title = ?4, normalized_title = ?5, \
                authors_json = ?6, authors_text = ?7, abstract_text = ?8, categories = ?9, \
                published_date = ?10, year = ?11, updated_date = ?12, latest_version = ?13, \
                journal_ref = ?14, comments = ?15, venue = ?16, citation_count = ?17, \
                influential_citation_count = ?18, tldr = ?19, s2_bibtex = ?20, url = ?21, \
                pdf_url = ?22, open_access_pdf_url = ?23, latex_source_status = ?24, \
                meta_fetched_at = ?25, metrics_fetched_at = ?26, metrics_source = ?27, \
                metrics_retry_after = ?28, last_error = ?29 \
             WHERE paper_key = ?30",
            params![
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
            ],
        )
        .map_err(|e| e.to_string())?;
    } else {
        tx.execute(
            "INSERT INTO papers ( \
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
            )",
            params![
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
            ],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(merged)
}

/// Fast path for snapshot import: skips overwriting fresher online metadata or older duplicate lines.
fn upsert_snapshot_paper_in_tx(
    tx: &rusqlite::Transaction<'_>,
    paper: &Paper,
) -> Result<bool, String> {
    let existing: Option<(Option<String>, i64)> = tx
        .query_row(
            "SELECT updated_date, meta_fetched_at FROM papers WHERE paper_key = ?1",
            params![paper.paper_key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    if let Some((prev_updated, prev_meta_fetched)) = existing {
        // Don't clobber online-refreshed metadata or a newer duplicate record.
        if prev_meta_fetched > 0
            || prev_updated.as_deref().unwrap_or("") > paper.updated_date.as_deref().unwrap_or("")
        {
            return Ok(false);
        }
        let authors_json = serde_json::to_string(&paper.authors).map_err(|e| e.to_string())?;
        let authors_text = paper.authors.join(" ");
        let categories = paper.categories.join(" ");
        tx.execute(
            "UPDATE papers SET \
                doi = COALESCE(?1, doi), title = ?2, normalized_title = ?3, \
                authors_json = ?4, authors_text = ?5, abstract_text = ?6, categories = ?7, \
                published_date = COALESCE(?8, published_date), year = COALESCE(?9, year), \
                updated_date = ?10, latest_version = COALESCE(?11, latest_version), \
                journal_ref = COALESCE(?12, journal_ref), comments = COALESCE(?13, comments) \
             WHERE paper_key = ?14",
            params![
                paper.doi,
                paper.title,
                paper.normalized_title,
                authors_json,
                authors_text,
                paper.abstract_text,
                categories,
                paper.published_date,
                paper.year,
                paper.updated_date,
                paper.latest_version,
                paper.journal_ref,
                paper.comments,
                paper.paper_key,
            ],
        )
        .map_err(|e| e.to_string())?;
        return Ok(false);
    }

    let authors_json = serde_json::to_string(&paper.authors).map_err(|e| e.to_string())?;
    let authors_text = paper.authors.join(" ");
    let categories = paper.categories.join(" ");
    tx.execute(
        "INSERT INTO papers ( \
            paper_key, arxiv_id, doi, s2_id, title, normalized_title, \
            authors_json, authors_text, abstract_text, categories, \
            published_date, year, updated_date, latest_version, \
            journal_ref, comments, url, pdf_url \
        ) VALUES ( \
            ?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17 \
        )",
        params![
            paper.paper_key,
            paper.arxiv_id,
            paper.doi,
            paper.title,
            paper.normalized_title,
            authors_json,
            authors_text,
            paper.abstract_text,
            categories,
            paper.published_date,
            paper.year,
            paper.updated_date,
            paper.latest_version,
            paper.journal_ref,
            paper.comments,
            paper.url,
            paper.pdf_url,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(true)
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

        CREATE TRIGGER IF NOT EXISTS papers_au_fts AFTER UPDATE OF title, authors_text ON papers BEGIN
            INSERT INTO papers_fts(papers_fts, rowid, title, authors_text)
            VALUES('delete', old.id, old.title, old.authors_text);
            INSERT INTO papers_fts(rowid, title, authors_text)
            VALUES (new.id, new.title, new.authors_text);
        END;

        CREATE TRIGGER IF NOT EXISTS papers_au_tri AFTER UPDATE OF normalized_title ON papers BEGIN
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

        CREATE TABLE IF NOT EXISTS import_state (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            source_path TEXT NOT NULL,
            source_size INTEGER NOT NULL,
            source_mtime INTEGER NOT NULL,
            scope TEXT NOT NULL,
            byte_offset INTEGER NOT NULL,
            scanned_records INTEGER NOT NULL,
            imported_records INTEGER NOT NULL,
            complete INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS recent_queries (
            query TEXT NOT NULL,
            mode TEXT NOT NULL,
            used_at INTEGER NOT NULL,
            PRIMARY KEY (query, mode)
        );",
    )
    .map_err(|e| format!("failed to initialize scholar schema: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    #[test]
    fn imports_cs_subset_deduplicates_and_searches() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("scholar.sqlite3");
        let snapshot_path = dir.path().join("snapshot.jsonl");

        let mut f = File::create(&snapshot_path).unwrap();
        writeln!(
            f,
            r#"{{"id":"1706.03762","title":"Attention Is All\n You Need","abstract":"  Transformer model. ","categories":"cs.CL cs.LG","doi":null,"journal-ref":null,"comments":"NeurIPS 2017","update_date":"2017-06-12","versions":[{{"version":"v1","created":"Mon, 12 Jun 2017 17:57:34 GMT"}}],"authors_parsed":[["Vaswani","Ashish",""],["Shazeer","Noam",""]]}}"#
        )
        .unwrap();
        // Duplicate with newer update_date should win.
        writeln!(
            f,
            r#"{{"id":"1706.03762","title":"Attention Is All You Need","abstract":"Updated transformer abstract.","categories":"cs.CL cs.LG","doi":"10.48550/arXiv.1706.03762","journal-ref":"NeurIPS 2017","comments":"15 pages","update_date":"2023-08-02","versions":[{{"version":"v1","created":"Mon, 12 Jun 2017 17:57:34 GMT"}},{{"version":"v7","created":"Wed, 2 Aug 2023 00:00:00 GMT"}}],"authors_parsed":[["Vaswani","Ashish",""],["Shazeer","Noam",""]]}}"#
        )
        .unwrap();
        // Physics-only paper should be skipped under CsCore.
        writeln!(
            f,
            r#"{{"id":"0704.0001","title":"Diphoton production","abstract":"QCD.","categories":"hep-ph","doi":null,"journal-ref":null,"comments":null,"update_date":"2007-04-02","versions":[{{"version":"v1","created":"Mon, 2 Apr 2007 00:00:00 GMT"}}],"authors_parsed":[["Nadolsky","Pavel",""]]}}"#
        )
        .unwrap();
        drop(f);

        let mut store = ScholarStore::open(&db_path).unwrap();
        let cancel = AtomicBool::new(false);
        let prog = store
            .import_arxiv_snapshot(&snapshot_path, SnapshotScope::CsCore, 500, &cancel, |_| {})
            .unwrap();
        assert!(prog.complete);
        assert_eq!(prog.scanned_records, 3);
        assert_eq!(prog.imported_records, 1);

        let by_id = store
            .get_by_id(&PaperId::Arxiv("1706.03762".into()))
            .unwrap()
            .unwrap();
        assert_eq!(by_id.latest_version.as_deref(), Some("v7"));
        assert_eq!(by_id.updated_date.as_deref(), Some("2023-08-02"));
        assert_eq!(by_id.authors, vec!["Ashish Vaswani", "Noam Shazeer"]);
        assert!(store.get_by_id(&PaperId::Arxiv("0704.0001".into())).unwrap().is_none());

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
}
