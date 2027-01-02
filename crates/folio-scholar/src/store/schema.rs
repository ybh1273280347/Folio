use super::{SearchMode, collect_rows};
use rusqlite::{Connection, OptionalExtension, params};
use std::{collections::HashSet, time::Duration};

pub(super) fn configure_connection(conn: &Connection) -> Result<(), String> {
    conn.busy_timeout(Duration::from_millis(5000))
        .map_err(|e| e.to_string())?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| e.to_string())?;
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    let _ = conn.pragma_update(None, "temp_store", "MEMORY");
    let _ = conn.pragma_update(None, "cache_size", -32_000i64); // ~32 MB page cache
    conn.pragma_update(None, "foreign_keys", true)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn init_schema(conn: &Connection) -> Result<(), String> {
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

pub(super) fn parse_recent_mode(raw: &str) -> SearchMode {
    match raw {
        "s2" => SearchMode::SemanticScholar,
        _ => SearchMode::Arxiv,
    }
}

fn normalize_recent_queries(conn: &Connection) -> Result<(), String> {
    let rows: Vec<(String, String, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT query, mode, used_at FROM recent_queries ORDER BY used_at DESC, rowid DESC",
            )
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
        for (q, mode_str, used_at) in cleaned.into_iter().take(12).rev() {
            conn.execute(
                "INSERT INTO recent_queries (query, mode, used_at) VALUES (?1, ?2, ?3)",
                params![q, mode_str, used_at],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
