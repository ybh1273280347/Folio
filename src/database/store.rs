//! SQLite property index (cache for Markdown Frontmatter + durable store for non-Markdown properties).

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, BufRead, BufReader},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use folio_properties::{CellValue, FrontMatterValue, PropertySchema};
use super::query::SelectChange;
use super::model::{
    BaseDocument, DocumentRow, folder_from_rel_path,
    title_from_rel_path,
};
use crate::{
    files::{self, FileKind, ProjectFile},
    markdown::frontmatter::extract_properties,
    storage::{meta_schema, metadata_has_table, project_metadata_path, with_metadata_db},
    tags::Snapshot as TagSnapshot,
};

fn ensure_tables(conn: &mut Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS document_properties_cache (
             path TEXT PRIMARY KEY,
             mtime_ms INTEGER NOT NULL,
             file_size INTEGER NOT NULL,
             props_json TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS document_custom_properties (
             path TEXT NOT NULL,
             prop_key TEXT NOT NULL,
             value_json TEXT NOT NULL,
             updated_at INTEGER NOT NULL,
             PRIMARY KEY (path, prop_key)
         );
         CREATE INDEX IF NOT EXISTS idx_doc_custom_props_key
             ON document_custom_properties(prop_key);
         DROP INDEX IF EXISTS idx_doc_custom_props_path;
         CREATE TABLE IF NOT EXISTS instant_base_views (
             scope_key TEXT PRIMARY KEY,
             doc_json TEXT NOT NULL,
             updated_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS project_property_schemas (
             prop_key TEXT PRIMARY KEY,
             schema_json TEXT NOT NULL,
             updated_at INTEGER NOT NULL
         );",
    )
    .map_err(|e| e.to_string())
}

fn with_db<T>(
    db_path: &Path,
    create: bool,
    op: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<Option<T>, String> {
    with_metadata_db(db_path, create, meta_schema::DATABASE, ensure_tables, op)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn file_stamp(full_path: &Path) -> (i64, i64) {
    let Ok(meta) = fs::metadata(full_path) else {
        return (0, 0);
    };
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    let size = meta.len() as i64;
    (mtime_ns, size)
}

pub(crate) fn properties_from_markdown_text(text: &str) -> BTreeMap<String, CellValue> {
    let mut map = BTreeMap::new();
    for entry in extract_properties(text) {
        if entry.key.eq_ignore_ascii_case("tags") {
            continue;
        }
        if matches!(entry.value, FrontMatterValue::Raw(_)) {
            continue;
        }
        let cell = CellValue::from_frontmatter(&entry.value);
        if !cell.is_empty() {
            map.insert(entry.key, cell);
        }
    }
    map
}

/// Reads only the leading YAML Frontmatter block of a Markdown file, avoiding
/// reading megabytes of body text when scanning workspaces cold.
fn read_markdown_frontmatter_prefix(full_path: &Path) -> io::Result<Option<String>> {
    let file = fs::File::open(full_path)?;
    let mut reader = BufReader::with_capacity(4096, file);
    let peek = reader.fill_buf()?;
    let after_bom = peek.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(peek);
    if !after_bom.starts_with(b"---") {
        return Ok(None);
    }

    let mut buf = String::new();
    if reader.read_line(&mut buf)? == 0 {
        return Ok(None);
    }
    let first_line = buf
        .strip_prefix('\u{feff}')
        .unwrap_or(&buf)
        .strip_suffix("\r\n")
        .or_else(|| {
            buf.strip_prefix('\u{feff}')
                .unwrap_or(&buf)
                .strip_suffix('\n')
        })
        .unwrap_or(buf.strip_prefix('\u{feff}').unwrap_or(&buf))
        .trim_end_matches([' ', '\t']);
    if first_line != "---" {
        return Ok(None);
    }

    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Ok(None);
        }
        buf.push_str(&line);
        let trimmed = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .unwrap_or(&line)
            .trim_end_matches([' ', '\t']);
        if trimmed == "---" || trimmed == "..." {
            return Ok(Some(buf));
        }
    }
}

fn load_single_backlink_count(conn: &Connection, rel: &str) -> usize {
    let mut total = 0usize;
    let norm = normalize_path_key(rel);
    if metadata_has_table(conn, "markdown_links").unwrap_or(false)
        && let Ok(mut stmt) = conn.prepare(
            "SELECT target_path, COUNT(*) FROM markdown_links
             WHERE trash_id = '' AND source_path != target_path
               AND lower(replace(target_path, '\\', '/')) = ?1
             GROUP BY target_path",
        )
        && let Ok(rows) = stmt.query_map([&norm], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
    {
        for (target, count) in rows.flatten() {
            if normalize_path_key(&target) == norm {
                total += count.max(0) as usize;
            }
        }
    }
    if metadata_has_table(conn, "canvas_links").unwrap_or(false)
        && let Ok(mut stmt) = conn.prepare(
            "SELECT target_path, COUNT(*) FROM canvas_links
             WHERE trash_id = '' AND canvas_path != target_path
               AND lower(replace(target_path, '\\', '/')) = ?1
             GROUP BY target_path",
        )
        && let Ok(rows) = stmt.query_map([&norm], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
    {
        for (target, count) in rows.flatten() {
            if normalize_path_key(&target) == norm {
                total += count.max(0) as usize;
            }
        }
    }
    total
}

fn normalize_path_key(path: &str) -> String {
    let slash = path.replace('\\', "/");
    if cfg!(windows) {
        slash.to_lowercase()
    } else {
        slash
    }
}

fn load_backlink_counts(conn: &Connection) -> HashMap<String, usize> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    if metadata_has_table(conn, "markdown_links").unwrap_or(false)
        && let Ok(mut stmt) = conn.prepare(
            "SELECT target_path, COUNT(*) FROM markdown_links
             WHERE trash_id = '' AND source_path != target_path
             GROUP BY target_path",
        )
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
    {
        for (target, count) in rows.flatten() {
            *counts.entry(normalize_path_key(&target)).or_insert(0) += count.max(0) as usize;
        }
    }
    if metadata_has_table(conn, "canvas_links").unwrap_or(false)
        && let Ok(mut stmt) = conn.prepare(
            "SELECT target_path, COUNT(*) FROM canvas_links
             WHERE trash_id = '' AND canvas_path != target_path
             GROUP BY target_path",
        )
        && let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
    {
        for (target, count) in rows.flatten() {
            *counts.entry(normalize_path_key(&target)).or_insert(0) += count.max(0) as usize;
        }
    }
    counts
}

/// Editing a source can change counts on both its former and its new targets.
pub(crate) fn refresh_backlink_counts(db_path: &Path, rows: &mut [DocumentRow]) -> Result<(), String> {
    let counts = with_db(db_path, true, |conn| Ok(load_backlink_counts(conn)))?
        .expect("metadata database opened with create");
    for row in rows {
        row.backlinks = counts.get(&normalize_path_key(&row.path)).copied().unwrap_or(0);
    }
    Ok(())
}

/// Scan workspace files, reusing cached Frontmatter parses when mtime/size matches,
/// reading live drafts for open Markdown editors, and merging non-Markdown custom properties.
pub(crate) fn scan_workspace<S: AsRef<str>>(
    root: &Path,
    db_path: &Path,
    files: &[ProjectFile],
    live_drafts: &BTreeMap<String, S>,
    tags: &TagSnapshot,
) -> Result<Vec<DocumentRow>, String> {
    let tag_names_by_id: HashMap<&str, &str> = tags
        .tags
        .iter()
        .map(|t| (t.id.as_str(), t.name.as_str()))
        .collect();

    // Load cached rows & backlinks under pooled lock, then release before filesystem walk.
    let (backlink_counts, mut cached_md, mut custom_props) = with_db(db_path, true, |conn| {
        let backlink_counts = load_backlink_counts(conn);
        let mut cached_md = HashMap::new();
        {
            let mut stmt = conn
                .prepare_cached("SELECT path, mtime_ms, file_size, props_json FROM document_properties_cache")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for item in rows {
                let (path, mtime_ms, file_size, props_json) = item.map_err(|e| e.to_string())?;
                cached_md.insert(path, (mtime_ms, file_size, props_json));
            }
        }
        let mut custom_props: HashMap<String, BTreeMap<String, CellValue>> = HashMap::new();
        {
            let mut stmt = conn
                .prepare_cached("SELECT path, prop_key, value_json FROM document_custom_properties WHERE path NOT LIKE ':trash/%'")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for item in rows {
                let (path, prop_key, value_json) = item.map_err(|e| e.to_string())?;
                if value_json == r#"{"type":"number","value":null}"# {
                    continue;
                }
                let val: CellValue = serde_json::from_str(&value_json)
                    .map_err(|e| format!("{path} / {prop_key}: {e}"))?;
                if !val.is_empty() {
                    custom_props.entry(path).or_default().insert(prop_key, val);
                }
            }
        }
        Ok((backlink_counts, cached_md, custom_props))
    })?
    .expect("create opens metadata database");

    let mut cache_updates: Vec<(String, i64, i64, String)> = Vec::new();
    let mut rows = Vec::with_capacity(files.len());

    for file in files {
        if file.kind == FileKind::Base {
            continue;
        }
        let rel = file.path.replace('\\', "/");
        let full = root.join(&rel);
        let (mtime_ns, file_size) = file_stamp(&full);

        let properties = if file.kind == FileKind::Markdown {
            let cached = cached_md.remove(&rel);
            if let Some(draft_text) = live_drafts.get(&rel) {
                properties_from_markdown_text(draft_text.as_ref())
            } else if let Some((c_mtime, c_size, json)) = cached
                && (c_mtime, c_size) == (mtime_ns, file_size)
                && let Ok(props) = serde_json::from_str(&json)
            {
                props
            } else if let Ok(prefix) = read_markdown_frontmatter_prefix(&full) {
                let parsed = prefix
                    .as_deref()
                    .map(properties_from_markdown_text)
                    .unwrap_or_default();
                let json = serde_json::to_string(&parsed).map_err(|e| e.to_string())?;
                cache_updates.push((rel.clone(), mtime_ns, file_size, json));
                parsed
            } else {
                // A temporarily unreadable file may become readable with the same stamp.
                BTreeMap::new()
            }
        } else if file.kind == FileKind::Pdf {
            let cached = cached_md.remove(&rel);
            let mut merged = if let Some((c_mtime, c_size, json)) = cached
                && (c_mtime, c_size) == (mtime_ns, file_size)
                && let Ok(props) = serde_json::from_str::<BTreeMap<String, CellValue>>(&json)
            {
                props
            } else if let Some(parsed) = read_pdf_metadata_properties(&full) {
                let json = serde_json::to_string(&parsed).map_err(|e| e.to_string())?;
                cache_updates.push((rel.clone(), mtime_ns, file_size, json));
                parsed
            } else {
                BTreeMap::new()
            };
            if let Some(overrides) = custom_props.remove(&rel) {
                for (k, v) in overrides {
                    // Standard PDF `/Info` keys are owned exclusively by the PDF file itself.
                    if !v.is_empty() && !folio_pdf::ops::is_standard_metadata_key(&k) {
                        merged.insert(k, v);
                    }
                }
            }
            merged
        } else {
            custom_props.remove(&rel).unwrap_or_default()
        };

        let row_tags: Vec<String> = tags
            .assigned
            .get(&file.path)
            .or_else(|| tags.assigned.get(&rel))
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| tag_names_by_id.get(id.as_str()).map(|s| (*s).to_owned()))
                    .collect()
            })
            .unwrap_or_default();

        let backlinks = backlink_counts
            .get(&normalize_path_key(&rel))
            .copied()
            .unwrap_or(0);

        rows.push(DocumentRow {
            title: title_from_rel_path(&rel),
            folder: folder_from_rel_path(&rel),
            kind: super::document_kind(file.kind),
            modified_ms: mtime_ns / 1_000_000,
            tags: row_tags,
            backlinks,
            properties,
            path: file.path.clone(),
        });
    }

    if !cache_updates.is_empty() || !cached_md.is_empty() {
        with_db(db_path, true, |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            for path in cached_md.into_keys() {
                tx.execute(
                    "DELETE FROM document_properties_cache WHERE path = ?1",
                    params![path],
                )
                .map_err(|e| e.to_string())?;
            }
            // The legacy column name is retained. Old millisecond stamps miss once on the
            // first scan, then use the file system's full modification-time precision.
            for (path, mtime_ns, file_size, props_json) in cache_updates {
                tx.execute(
                    "INSERT INTO document_properties_cache (path, mtime_ms, file_size, props_json)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(path) DO UPDATE SET
                       mtime_ms = excluded.mtime_ms,
                       file_size = excluded.file_size,
                       props_json = excluded.props_json",
                    params![path, mtime_ns, file_size, props_json],
                )
                .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())
        })?;
    }

    Ok(rows)
}

/// Incrementally refresh a single document row without statting or reading the rest of the workspace.
pub(crate) fn scan_single_file(
    root: &Path,
    db_path: &Path,
    file: &ProjectFile,
    live_draft: Option<&str>,
    tags: &TagSnapshot,
    existing_backlinks: Option<usize>,
) -> Result<DocumentRow, String> {
    let rel = file.path.replace('\\', "/");
    let full = root.join(&rel);
    let (mtime_ns, file_size) = file_stamp(&full);

    let (properties, backlinks) = if file.kind == FileKind::Markdown && let Some(draft) = live_draft {
        let props = properties_from_markdown_text(draft);
        let backlinks = match existing_backlinks {
            Some(b) => b,
            None => with_metadata_db::<usize, String>(
                db_path,
                false,
                meta_schema::NONE,
                |_| Ok(()),
                |conn| Ok(load_single_backlink_count(conn, &rel)),
            )?
            .unwrap_or(0),
        };
        (props, backlinks)
    } else {
        with_db(db_path, true, |conn| {
            let props = if file.kind == FileKind::Markdown {
                let cached: Option<(i64, i64, String)> = conn
                    .prepare_cached(
                        "SELECT mtime_ms, file_size, props_json FROM document_properties_cache WHERE path = ?1",
                    )
                    .and_then(|mut stmt| {
                        stmt.query_row(params![&rel], |row| {
                            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                        })
                        .optional()
                    })
                    .map_err(|e| e.to_string())?;
                if let Some((c_mtime, c_size, json)) = cached
                    && (c_mtime, c_size) == (mtime_ns, file_size)
                    && let Ok(parsed) = serde_json::from_str(&json)
                {
                    parsed
                } else if let Ok(prefix) = read_markdown_frontmatter_prefix(&full) {
                    let parsed = prefix
                        .as_deref()
                        .map(properties_from_markdown_text)
                        .unwrap_or_default();
                    let json = serde_json::to_string(&parsed).map_err(|e| e.to_string())?;
                    conn.prepare_cached(
                        "INSERT INTO document_properties_cache (path, mtime_ms, file_size, props_json)
                         VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT(path) DO UPDATE SET
                           mtime_ms = excluded.mtime_ms,
                           file_size = excluded.file_size,
                           props_json = excluded.props_json",
                    )
                    .and_then(|mut stmt| stmt.execute(params![&rel, mtime_ns, file_size, json]))
                    .map_err(|e| e.to_string())?;
                    parsed
                } else {
                    BTreeMap::new()
                }
            } else {
                let mut map = if file.kind == FileKind::Pdf {
                    let cached: Option<(i64, i64, String)> = conn
                        .prepare_cached(
                            "SELECT mtime_ms, file_size, props_json FROM document_properties_cache WHERE path = ?1",
                        )
                        .and_then(|mut stmt| {
                            stmt.query_row(params![&rel], |row| {
                                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                            })
                            .optional()
                        })
                        .map_err(|e| e.to_string())?;
                    if let Some((c_mtime, c_size, json)) = cached
                        && (c_mtime, c_size) == (mtime_ns, file_size)
                        && let Ok(parsed) = serde_json::from_str(&json)
                    {
                        parsed
                    } else if let Some(parsed) = read_pdf_metadata_properties(&full) {
                        let json = serde_json::to_string(&parsed).map_err(|e| e.to_string())?;
                        conn.prepare_cached(
                            "INSERT INTO document_properties_cache (path, mtime_ms, file_size, props_json)
                             VALUES (?1, ?2, ?3, ?4)
                             ON CONFLICT(path) DO UPDATE SET
                               mtime_ms = excluded.mtime_ms,
                               file_size = excluded.file_size,
                               props_json = excluded.props_json",
                        )
                        .and_then(|mut stmt| stmt.execute(params![&rel, mtime_ns, file_size, json]))
                        .map_err(|e| e.to_string())?;
                        parsed
                    } else {
                        BTreeMap::new()
                    }
                } else {
                    BTreeMap::new()
                };
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT prop_key, value_json FROM document_custom_properties WHERE path = ?1",
                    )
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map(params![&rel], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map_err(|e| e.to_string())?;
                for item in rows {
                    let (prop_key, value_json) = item.map_err(|e| e.to_string())?;
                    if value_json == r#"{"type":"number","value":null}"# {
                        continue;
                    }
                    let val: CellValue = serde_json::from_str(&value_json)
                        .map_err(|e| format!("{rel} / {prop_key}: {e}"))?;
                    if !val.is_empty()
                        && !(file.kind == FileKind::Pdf
                            && folio_pdf::ops::is_standard_metadata_key(&prop_key))
                    {
                        map.insert(prop_key, val);
                    }
                }
                map
            };
            let backlinks = existing_backlinks.unwrap_or_else(|| load_single_backlink_count(conn, &rel));
            Ok((props, backlinks))
        })?
        .expect("create opens metadata database")
    };

    let row_tags: Vec<String> = tags
        .assigned
        .get(&file.path)
        .or_else(|| tags.assigned.get(&rel))
        .map(|ids| {
            ids.iter()
                .filter_map(|id| {
                    tags.tags
                        .iter()
                        .find(|t| t.id == *id)
                        .map(|t| t.name.clone())
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(DocumentRow {
        title: title_from_rel_path(&rel),
        folder: folder_from_rel_path(&rel),
        kind: super::document_kind(file.kind),
        modified_ms: mtime_ns / 1_000_000,
        tags: row_tags,
        backlinks,
        properties,
        path: file.path.clone(),
    })
}

/// Extract non-empty PDF `/Info` metadata (`title`, `author`, `subject`, `keywords`) for
/// automatic `.base` database population. Returns `None` if the file cannot be read; returns
/// an empty map for encrypted or metadata-less PDFs so the mtime/size cache avoids repeated reads.
fn read_pdf_metadata_properties(path: &Path) -> Option<BTreeMap<String, CellValue>> {
    let bytes = fs::read(path).ok()?;
    let mut map = BTreeMap::new();
    if let Ok(info) = folio_pdf::ops::inspect_info(&bytes, None) {
        for (key, value) in [
            ("title", info.metadata.title.trim()),
            ("author", info.metadata.author.trim()),
            ("subject", info.metadata.subject.trim()),
            ("keywords", info.metadata.keywords.trim()),
        ] {
            if !value.is_empty() {
                map.insert(key.to_owned(), CellValue::Text(value.to_owned()));
            }
        }
    }
    Some(map)
}

/// Load requested properties for existing files in stable path order so duplicate
/// imports resolve consistently. Uses `idx_doc_custom_props_key` to avoid scanning
/// and deserializing unrelated database properties across the whole project.
pub(crate) fn load_custom_properties_by_keys(
    db_path: &Path,
    project_root: Option<&Path>,
    keys: &[&str],
) -> Result<BTreeMap<String, BTreeMap<String, CellValue>>, String> {
    if keys.is_empty() {
        return Ok(BTreeMap::new());
    }
    let keys_json = serde_json::to_string(keys).map_err(|e| e.to_string())?;
    let mut rows = with_db(db_path, false, |conn| {
        let mut out: BTreeMap<String, BTreeMap<String, CellValue>> = BTreeMap::new();
        let mut stmt = conn
            .prepare_cached(
                "SELECT path, prop_key, value_json \
                 FROM document_custom_properties \
                 WHERE prop_key IN (SELECT value FROM json_each(?1)) \
                   AND path NOT LIKE ':trash/%'",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![keys_json], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for item in rows {
            let (path, prop_key, value_json) = item.map_err(|e| e.to_string())?;
            let val = serde_json::from_str::<CellValue>(&value_json).map_err(|e| e.to_string())?;
            if !val.is_empty() {
                out.entry(path).or_default().insert(prop_key, val);
            }
        }
        Ok(out)
    })?.unwrap_or_default();
    // Stat once per document after releasing the database lock.
    rows.retain(|path, _| match project_root {
        Some(root) => root.join(path).is_file(),
        None => Path::new(path).is_absolute() && Path::new(path).is_file(),
    });
    Ok(rows)
}

fn write_custom_property(
    tx: &rusqlite::Transaction<'_>, path: &str, key: &str, value: &CellValue, now: i64,
) -> Result<(), String> {
    if value.is_empty() {
        tx.execute(
            "DELETE FROM document_custom_properties WHERE path = ?1 AND prop_key = ?2",
            params![path, key],
        )
        .map_err(|e| e.to_string())?;
    } else {
        let json = serde_json::to_string(value).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO document_custom_properties (path, prop_key, value_json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path, prop_key) DO UPDATE SET
               value_json = excluded.value_json,
               updated_at = excluded.updated_at
             WHERE document_custom_properties.value_json <> excluded.value_json",
            params![path, key, json, now],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(crate) fn set_non_md_properties(
    db_path: &Path,
    path: &str,
    full: &Path,
    changes: &[(&str, CellValue)],
) -> Result<(), String> {
    write_non_md_properties(db_path, path, full, changes, None).map(|_| ())
}

/// Prepare PDF bytes outside the SQLite write lock. Publish only after all SQL succeeds,
/// and restore the original revision if COMMIT fails.
pub(crate) fn write_non_md_properties(
    db_path: &Path,
    path: &str,
    full: &Path,
    changes: &[(&str, CellValue)],
    expected: Option<(&str, &CellValue)>,
) -> Result<bool, String> {
    use folio_pdf::ops;

    // The tools apply removals before assignments. Only persist the final value per key.
    let changes: BTreeMap<_, _> = changes.iter().map(|(key, value)| (*key, value)).collect();
    let pdf = files::is_pdf(full) && changes.keys().any(|key| ops::is_standard_metadata_key(key));
    let revision = if pdf {
        let bytes = fs::read(full).map_err(|e| format!("读取 PDF 失败：{e}"))?;
        let locked = "加密 PDF 无法在数据库中直接修改元数据，请使用「PDF 工具」另存副本";
        let info = ops::inspect_info(&bytes, None).map_err(|err| match err {
            ops::OpsFailure::Locked => locked.to_owned(),
            other => other.to_string(),
        })?;
        if info.encrypted {
            return Err(locked.to_owned());
        }
        let mut next = info.metadata.clone();
        for (&key, value) in &changes {
            let field = match key {
                "title" => &mut next.title,
                "author" => &mut next.author,
                "subject" => &mut next.subject,
                "keywords" => &mut next.keywords,
                _ => continue,
            };
            if let Some((expected_key, before)) = expected && key == expected_key {
                if field.trim() == value.as_plain_text() {
                    return Ok(false);
                }
                if field.trim() != before.as_plain_text() {
                    return Err(format!("{path} 的属性 {key} 已变化，请刷新后重试"));
                }
            }
            *field = value.as_plain_text().trim().to_owned();
        }
        let updated = (next != info.metadata)
            .then(|| ops::update_metadata(&bytes, None, &next))
            .transpose()
            .map_err(|e| e.to_string())?;
        Some((bytes, updated))
    } else {
        None
    };

    with_db(db_path, true, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let now = now_ms();
        for (key, value) in changes {
            let stored = if pdf && ops::is_standard_metadata_key(key) { &CellValue::Empty } else { value };
            write_custom_property(&tx, path, key, stored, now)?;
        }
        if let Some((original, updated)) = revision {
            if let Some(updated) = updated {
                tx.execute("DELETE FROM document_properties_cache WHERE path = ?1", [path])
                    .map_err(|e| e.to_string())?;
                files::replace_pdf(full, &original, &updated)
                    .map_err(|e| format!("写回 PDF 元数据失败：{e}"))?;
                if let Err(commit) = tx.commit() {
                    files::replace_pdf(full, &updated, &original).map_err(|restore| {
                        format!("数据库提交失败：{commit}，恢复 PDF 失败：{restore}")
                    })?;
                    return Err(commit.to_string());
                }
                return Ok(());
            }
            if fs::read(full).map_err(|e| e.to_string())? != original {
                return Err("PDF 已被修改，请刷新后重试".to_owned());
            }
        }
        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(true)
}

/// Relocate cached and durable custom properties when files or folders move/rename.
pub(crate) fn relocate_paths(
    db_path: &Path,
    moves: &[(String, String)],
    is_folder: bool,
) -> Result<(), String> {
    if moves.is_empty() {
        return Ok(());
    }
    with_db(db_path, false, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;

        let exact_paths = || moves.iter().map(|(old, _)| old.replace('\\', "/")).collect::<Vec<_>>();
        let cache_paths: Vec<String> = if is_folder {
            let mut stmt = tx
                .prepare("SELECT path FROM document_properties_cache")
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            mapped
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?
        } else {
            exact_paths()
        };
        for old_path in cache_paths {
            if let Some(new_path) = files::remap_project_path(&old_path, moves, is_folder)
                && new_path != old_path
            {
                tx.execute(
                    "UPDATE OR REPLACE document_properties_cache SET path = ?1 WHERE path = ?2",
                    params![new_path, old_path],
                )
                .map_err(|e| e.to_string())?;
            }
        }

        let custom_paths: Vec<String> = if is_folder {
            let mut stmt = tx
                .prepare("SELECT DISTINCT path FROM document_custom_properties")
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            mapped
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?
        } else {
            exact_paths()
        };
        for old_path in custom_paths {
            if let Some(new_path) = files::remap_project_path(&old_path, moves, is_folder)
                && new_path != old_path
            {
                tx.execute(
                    "DELETE FROM document_custom_properties WHERE path = ?1
                     AND EXISTS (SELECT 1 FROM document_custom_properties WHERE path = ?2)",
                    params![new_path, old_path],
                )
                .map_err(|e| e.to_string())?;
                tx.execute(
                    "UPDATE document_custom_properties SET path = ?1 WHERE path = ?2",
                    params![new_path, old_path],
                )
                .map_err(|e| e.to_string())?;
            }
        }

        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(())
}

/// A trash key cannot be a real project path. Keep each copy independently of later files
/// that occupy the same path, while retaining the existing custom property table format.
pub(crate) fn trash_properties(db: &Path, path: &str, id: &str) -> Result<(), String> {
    relocate_paths(db, &[(path.to_owned(), format!(":trash/{id}"))], false)
}

pub(crate) fn restore_trashed_properties(db: &Path, id: &str, path: &str) -> Result<(), String> {
    relocate_paths(db, &[(format!(":trash/{id}"), path.to_owned())], false)
}

pub(crate) fn purge_trashed_properties(db_path: &Path, id: &str) -> Result<(), String> {
    with_db(db_path, false, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let path = format!(":trash/{id}");
        tx.execute("DELETE FROM document_properties_cache WHERE path = ?1", [&path])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM document_custom_properties WHERE path = ?1", [&path])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(())
}

pub fn load_instant_view(root: &Path, scope_key: &str) -> Result<Option<BaseDocument>, String> {
    load_instant_view_with_db(&project_metadata_path(root), scope_key)
}

pub(crate) fn load_instant_view_with_db(
    db_path: &Path,
    scope_key: &str,
) -> Result<Option<BaseDocument>, String> {
    let raw = with_metadata_db(db_path, false, meta_schema::NONE, |_| Ok(()), |conn| {
        if !metadata_has_table(conn, "instant_base_views").map_err(|e| e.to_string())? {
            return Ok(None);
        }
        conn.prepare_cached("SELECT doc_json FROM instant_base_views WHERE scope_key = ?1")
            .and_then(|mut stmt| stmt.query_row(params![scope_key], |row| row.get::<_, String>(0)).optional())
            .map_err(|e| e.to_string())
    })?
    .flatten();
    let Some(json) = raw else {
        return Ok(None);
    };
    BaseDocument::from_json(&json).map(Some)
}

pub(crate) fn save_instant_view(
    root: &Path,
    scope_key: &str,
    json: &str,
) -> Result<(), String> {
    with_db(&project_metadata_path(root), true, |conn| {
        write_instant_view(conn, scope_key, json)
    })?;
    Ok(())
}

fn write_instant_view(conn: &Connection, scope_key: &str, json: &str) -> Result<(), String> {
    conn.prepare_cached(
            "INSERT INTO instant_base_views (scope_key, doc_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(scope_key) DO UPDATE SET
               doc_json = excluded.doc_json,
               updated_at = excluded.updated_at
             WHERE instant_base_views.doc_json <> excluded.doc_json",
        )
        .and_then(|mut stmt| stmt.execute(params![scope_key, json, now_ms()]))
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn load_project_schemas(root: &Path) -> Result<Vec<PropertySchema>, String> {
    load_project_schemas_from_db(&project_metadata_path(root))
}

pub(crate) fn load_project_schemas_from_db(db_path: &Path) -> Result<Vec<PropertySchema>, String> {
    let res = with_metadata_db::<Vec<PropertySchema>, String>(
        db_path,
        false,
        meta_schema::NONE,
        |_| Ok(()),
        |conn| {
        if !metadata_has_table(conn, "project_property_schemas").map_err(|e| e.to_string())? {
            return Ok(Vec::new());
        }
        let mut stmt = conn
            .prepare_cached("SELECT schema_json FROM project_property_schemas ORDER BY prop_key ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut schemas = Vec::new();
        for raw in rows {
            let raw = raw.map_err(|e| e.to_string())?;
            schemas.push(serde_json::from_str(&raw).map_err(|e| e.to_string())?);
        }
        Ok(schemas)
    })?;
    Ok(res.unwrap_or_default())
}

pub fn upsert_project_schemas(root: &Path, schemas: &[PropertySchema]) -> Result<(), String> {
    upsert_project_schemas_with_db(&project_metadata_path(root), schemas)
}

pub(crate) fn upsert_project_schemas_with_db(
    db_path: &Path,
    schemas: &[PropertySchema],
) -> Result<(), String> {
    commit_property_changes(db_path, schemas, &[], None)
}

pub(crate) fn commit_property_changes(
    db_path: &Path,
    schemas: &[PropertySchema],
    changes: &[&SelectChange],
    instant_view: Option<(&str, &str)>,
) -> Result<(), String> {
    if schemas.is_empty() && changes.is_empty() && instant_view.is_none() {
        return Ok(());
    }
    with_db(db_path, true, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let ts = now_ms();
        if let Some((scope, json)) = instant_view {
            write_instant_view(&tx, scope, json)?;
        }
        for change in changes {
            let SelectChange { path, key, before, value } = *change;
            let current: Option<String> = tx.query_row(
                "SELECT value_json FROM document_custom_properties WHERE path = ?1 AND prop_key = ?2",
                params![path, key], |row| row.get(0),
            ).optional().map_err(|e| e.to_string())?;
            let current = current.as_deref().map(serde_json::from_str::<CellValue>)
                .transpose().map_err(|e| e.to_string())?.unwrap_or_default();
            if &current == value {
                continue;
            }
            if &current != before {
                return Err(format!("{path} 的属性 {key} 已变化，请刷新后重试"));
            }
            write_custom_property(&tx, path, key, value, ts)?;
        }
        for schema in schemas {
            let key = schema.key.trim();
            if key.is_empty() || key.starts_with('$') || key.eq_ignore_ascii_case("tags") {
                continue;
            }
            let json = serde_json::to_string(schema).map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO project_property_schemas (prop_key, schema_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(prop_key) DO UPDATE SET
                   schema_json = excluded.schema_json,
                   updated_at = excluded.updated_at
                 WHERE project_property_schemas.schema_json <> excluded.schema_json",
                params![key, json, ts],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags::Tag;

    #[test]
    fn scans_markdown_frontmatter_live_drafts_and_non_md_properties() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("papers")).unwrap();
        fs::write(
            root.join("papers/a.md"),
            "---\nstatus: 已读\nrating: 4.5\ntags: [IgnoredHere]\n---\n\n# A\n",
        )
        .unwrap();
        fs::write(root.join("papers/b.pdf"), b"%PDF-1.4").unwrap();

        let db = project_metadata_path(root);
        set_non_md_properties(&db, "papers/b.pdf", &root.join("papers/b.pdf"), &[
            ("status", CellValue::Text("待读".into())),
            ("year", CellValue::Number(2025.0)),
        ]).unwrap();

        let files = vec![
            ProjectFile {
                path: "papers/a.md".into(),
                kind: FileKind::Markdown,
            },
            ProjectFile {
                path: "papers/b.pdf".into(),
                kind: FileKind::Pdf,
            },
        ];
        let mut tags = TagSnapshot::default();
        tags.tags.push(Tag {
            id: "t1".into(),
            name: "LLM".into(),
            color: 1,
        });
        tags.assigned
            .insert("papers/a.md".into(), vec!["t1".into()]);

        let rows = scan_workspace(root, &db, &files, &BTreeMap::<String, &str>::new(), &tags).unwrap();
        assert_eq!(rows.len(), 2);
        let row_a = rows.iter().find(|r| r.path == "papers/a.md").unwrap();
        assert_eq!(
            row_a.properties.get("status"),
            Some(&CellValue::Text("已读".into()))
        );
        assert!(!row_a.properties.contains_key("tags"));
        assert_eq!(row_a.tags, vec!["LLM".to_owned()]);

        let row_b = rows.iter().find(|r| r.path == "papers/b.pdf").unwrap();
        assert_eq!(
            row_b.properties.get("status"),
            Some(&CellValue::Text("待读".into()))
        );
        assert_eq!(row_b.properties.get("year"), Some(&CellValue::Number(2025.0)));

        // Live draft overrides disk Frontmatter without mutating disk cache.
        let drafts = BTreeMap::from([(
            "papers/a.md".into(),
            "---\nstatus: 精读中\n---\n\n# A\n",
        )]);
        let rows_with_draft =
            scan_workspace(root, &db, &files, &drafts, &tags).unwrap();
        let row_a_draft = rows_with_draft
            .iter()
            .find(|r| r.path == "papers/a.md")
            .unwrap();
        assert_eq!(
            row_a_draft.properties.get("status"),
            Some(&CellValue::Text("精读中".into()))
        );
        let cached: String = Connection::open(&db).unwrap().query_row(
            "SELECT props_json FROM document_properties_cache WHERE path = 'papers/a.md'",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(serde_json::from_str::<BTreeMap<String, CellValue>>(&cached).unwrap(), row_a.properties);

        // Relocate folder updates non-MD custom properties cleanly.
        relocate_paths(&db, &[("papers".into(), "archive".into())], true).unwrap();
        let moved_files = vec![ProjectFile {
            path: "archive/b.pdf".into(),
            kind: FileKind::Pdf,
        }];
        let moved_rows =
            scan_workspace(root, &db, &moved_files, &BTreeMap::<String, &str>::new(), &tags).unwrap();
        assert_eq!(
            moved_rows[0].properties.get("status"),
            Some(&CellValue::Text("待读".into()))
        );

        // Instant view round-trip.
        let mut instant = BaseDocument::default_for_folder(Some("archive"));
        instant.source.file_kinds = vec!["pdf".into()];
        save_instant_view(root, "folder:archive", &instant.to_json().unwrap()).unwrap();
        let loaded = load_instant_view_with_db(&db, "folder:archive")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.source.file_kinds, vec!["pdf".to_owned()]);

        // Project property schema round-trip.
        let mut status_schema = PropertySchema::new("status", folio_properties::PropertyType::Select);
        status_schema.ensure_option("待读");
        status_schema.ensure_option("已读");
        upsert_project_schemas_with_db(&db, &[status_schema.clone()]).unwrap();
        let loaded_schemas = load_project_schemas_from_db(&db).unwrap();
        assert_eq!(loaded_schemas, vec![status_schema]);
    }

    #[test]
    fn trash_id_keeps_properties_separate_from_a_replacement_at_the_same_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db = project_metadata_path(root);
        let original = CellValue::Text("original".into());
        let replacement = CellValue::Text("replacement".into());
        let files = [ProjectFile { path: "note.pdf".into(), kind: FileKind::Pdf }];
        let tags = TagSnapshot::default();
        set_non_md_properties(&db, "note.pdf", &root.join("note.pdf"), &[("status", original.clone())]).unwrap();
        trash_properties(&db, "note.pdf", "first").unwrap();
        let rows = scan_workspace(root, &db, &files, &BTreeMap::<String, &str>::new(), &tags).unwrap();
        assert_eq!(rows[0].properties.get("status"), None);

        set_non_md_properties(&db, "note.pdf", &root.join("note.pdf"), &[("status", replacement.clone())]).unwrap();
        restore_trashed_properties(&db, "first", "note-restored.pdf").unwrap();
        trash_properties(&db, "note-restored.pdf", "second").unwrap();
        purge_trashed_properties(&db, "first").unwrap();
        restore_trashed_properties(&db, "second", "note-restored.pdf").unwrap();
        let restored = [files[0].clone(), ProjectFile { path: "note-restored.pdf".into(), kind: FileKind::Pdf }];
        let rows = scan_workspace(root, &db, &restored, &BTreeMap::<String, &str>::new(), &tags).unwrap();
        assert_eq!(rows[0].properties.get("status"), Some(&replacement));
        assert_eq!(rows[1].properties.get("status"), Some(&original));

        trash_properties(&db, "note-restored.pdf", "third").unwrap();
        purge_trashed_properties(&db, "third").unwrap();
        restore_trashed_properties(&db, "third", "note-restored.pdf").unwrap();
        let rows = scan_workspace(root, &db, &restored, &BTreeMap::<String, &str>::new(), &tags).unwrap();
        assert_eq!(rows[0].properties.get("status"), Some(&replacement));
        assert_eq!(rows[1].properties.get("status"), None);
    }

    #[test]
    fn retargeting_a_link_updates_both_untouched_rows() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db = project_metadata_path(root);
        let source = root.join("source.md");
        let files = [
            ProjectFile { path: "before.md".into(), kind: FileKind::Markdown },
            ProjectFile { path: "after.md".into(), kind: FileKind::Markdown },
        ];
        fs::write(root.join("before.md"), "before").unwrap();
        fs::write(root.join("after.md"), "after").unwrap();
        fs::write(&source, "[link](before.md)").unwrap();
        crate::markdown::links::sync_markdown_links(&db, "source.md", "[link](before.md)", &source).unwrap();
        let mut rows = scan_workspace(
            root, &db, &files, &BTreeMap::<String, &str>::new(), &TagSnapshot::default(),
        ).unwrap();
        assert_eq!((rows[0].backlinks, rows[1].backlinks), (1, 0));
        fs::write(&source, "[link](after.md)").unwrap();
        crate::markdown::links::sync_markdown_links(&db, "source.md", "[link](after.md)", &source).unwrap();
        refresh_backlink_counts(&db, &mut rows).unwrap();
        assert_eq!((rows[0].backlinks, rows[1].backlinks), (0, 1));
    }

    #[test]
    fn prefix_reader_skips_plain_body_and_handles_bom_and_single_file_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let plain = root.join("plain.md");
        fs::write(&plain, "# No frontmatter\n\n---\nNot yaml\n---\n").unwrap();
        assert_eq!(read_markdown_frontmatter_prefix(&plain).unwrap(), None);

        let bom_md = root.join("bom.md");
        let body = "Body text.\n".repeat(500);
        fs::write(
            &bom_md,
            format!("\u{feff}---\r\nstatus: 已读\r\nrating: 5\r\n---\r\n{body}"),
        )
        .unwrap();
        let prefix = read_markdown_frontmatter_prefix(&bom_md).unwrap().unwrap();
        assert!(prefix.len() < 128, "prefix reader must stop at closing fence");
        let parsed = properties_from_markdown_text(&prefix);
        assert_eq!(parsed.get("status"), Some(&CellValue::Text("已读".into())));

        let db = project_metadata_path(root);
        let file = ProjectFile {
            path: "bom.md".into(),
            kind: FileKind::Markdown,
        };
        let row = scan_single_file(root, &db, &file, None, &TagSnapshot::default(), Some(3)).unwrap();
        assert_eq!(row.properties.get("status"), Some(&CellValue::Text("已读".into())));
        assert_eq!(row.backlinks, 3);

        let draft_row = scan_single_file(
            root,
            &db,
            &file,
            Some("---\nstatus: 精读中\n---\n"),
            &TagSnapshot::default(),
            Some(3),
        )
        .unwrap();
        assert_eq!(
            draft_row.properties.get("status"),
            Some(&CellValue::Text("精读中".into()))
        );
    }

    #[test]
    fn scans_pdf_embedded_metadata_automatically_and_respects_custom_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db = project_metadata_path(root);
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/annotations.pdf");
        let base_bytes = fs::read(&fixture).unwrap();
        let with_meta = folio_pdf::ops::update_metadata(
            &base_bytes,
            None,
            &folio_pdf::ops::PdfMetadata {
                title: "自动读取论文标题".to_owned(),
                author: "王五".to_owned(),
                subject: "排版系统".to_owned(),
                keywords: "rust, pdf".to_owned(),
                ..Default::default()
            },
        )
        .unwrap();
        fs::write(root.join("paper.pdf"), with_meta).unwrap();

        let files = [ProjectFile {
            path: "paper.pdf".into(),
            kind: FileKind::Pdf,
        }];
        let tags = TagSnapshot::default();
        let rows = scan_workspace(root, &db, &files, &BTreeMap::<String, &str>::new(), &tags).unwrap();
        assert_eq!(
            rows[0].properties.get("title"),
            Some(&CellValue::Text("自动读取论文标题".into()))
        );
        assert_eq!(
            rows[0].properties.get("author"),
            Some(&CellValue::Text("王五".into()))
        );

        // Custom non-standard columns persist in SQLite alongside PDF `/Info` metadata,
        // while stale custom rows for standard PDF metadata keys never shadow the PDF file.
        Connection::open(&db).unwrap().execute(
            "INSERT INTO document_custom_properties VALUES ('paper.pdf', 'author', ?1, 0)",
            [serde_json::to_string(&CellValue::Text("旧作者".into())).unwrap()],
        ).unwrap();
        let full = root.join("paper.pdf");
        set_non_md_properties(&db, "paper.pdf", &full, &[("status", CellValue::Text("精读".into()))]).unwrap();
        let single = scan_single_file(root, &db, &files[0], None, &tags, Some(0)).unwrap();
        assert_eq!(
            single.properties.get("title"),
            Some(&CellValue::Text("自动读取论文标题".into()))
        );
        assert_eq!(
            single.properties.get("author"),
            Some(&CellValue::Text("王五".into()))
        );
        assert_eq!(
            single.properties.get("status"),
            Some(&CellValue::Text("精读".into()))
        );

        let changes = [
            ("author", CellValue::Empty),
            ("author", CellValue::Text(" 李四 ".into())),
            ("status", CellValue::Empty),
            ("status", CellValue::Text("已读".into())),
        ];
        set_non_md_properties(&db, "paper.pdf", &full, &changes).unwrap();
        let edited = scan_single_file(root, &db, &files[0], None, &tags, Some(0)).unwrap();
        assert_eq!(edited.properties["author"], CellValue::Text("李四".into()));
        assert_eq!(edited.properties["status"], CellValue::Text("已读".into()));
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "UPDATE document_custom_properties SET updated_at = 42;
             CREATE TRIGGER reject_replay BEFORE UPDATE ON document_custom_properties
             BEGIN SELECT RAISE(ABORT, 'unexpected rewrite'); END;",
        ).unwrap();
        fs::File::options().write(true).open(&full).unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(3600)).unwrap();
        let stamp = file_stamp(&full);
        set_non_md_properties(&db, "paper.pdf", &full, &changes).unwrap();
        assert_eq!(file_stamp(&full), stamp);
        assert_eq!(conn.query_row("SELECT sum(updated_at) FROM document_custom_properties", [], |r| r.get::<_, i64>(0)).unwrap(), 42);
    }

    #[test]
    fn stale_card_rolls_back_the_entire_batch_including_unset_changes() {
        let dir = tempfile::tempdir().unwrap();
        let db = project_metadata_path(dir.path());
        let old = CellValue::Text("A".into());
        set_non_md_properties(&db, "a.txt", &dir.path().join("a.txt"), &[("status", old.clone())]).unwrap();
        let clear = SelectChange {
            path: "a.txt".into(), key: "status".into(), before: old.clone(), value: CellValue::Empty,
        };
        let stale = SelectChange {
            path: "b.txt".into(), key: "status".into(), before: old, value: CellValue::Text("B".into()),
        };
        let error = commit_property_changes(&db, &[], &[&clear, &stale], None).unwrap_err();
        assert!(error.contains("b.txt"));
        let conn = Connection::open(&db).unwrap();
        assert_eq!(conn.query_row("SELECT path FROM document_custom_properties", [], |r| r.get::<_, String>(0)).unwrap(), "a.txt");
        let assign = SelectChange { before: CellValue::Empty, ..stale };
        commit_property_changes(&db, &[], &[&clear, &assign], None).unwrap();
        commit_property_changes(&db, &[], &[&clear, &assign], None).unwrap();
        assert_eq!(conn.query_row("SELECT path FROM document_custom_properties", [], |r| r.get::<_, String>(0)).unwrap(), "b.txt");
    }

    #[test]
    fn option_rename_rolls_back_on_schema_failure_and_replays_without_overwriting_other_rows() {
        let dir = tempfile::tempdir().unwrap();
        let db = project_metadata_path(dir.path());
        let old = CellValue::Text("A".into());
        let new = CellValue::Text("B".into());
        let paths = ["inside.txt".to_owned()];
        set_non_md_properties(&db, &paths[0], &dir.path().join(&paths[0]), &[("status", old.clone())]).unwrap();
        set_non_md_properties(&db, "outside.txt", &dir.path().join("outside.txt"), &[("status", old.clone())]).unwrap();
        let mut schema = PropertySchema::new("status", folio_properties::PropertyType::Select);
        schema.ensure_option("B");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TRIGGER stop_schema BEFORE INSERT ON project_property_schemas
            BEGIN SELECT RAISE(ABORT, 'blocked'); END;").unwrap();
        let change = SelectChange {
            path: paths[0].clone(), key: "status".into(), before: old.clone(), value: new.clone(),
        };
        let commit = || commit_property_changes(&db, std::slice::from_ref(&schema), &[&change], Some(("scope", "{}")));
        let value = |path: &str| {
            let json: String = conn.query_row("SELECT value_json FROM document_custom_properties WHERE path=?1",
                [path], |r| r.get(0)).unwrap();
            serde_json::from_str::<CellValue>(&json).unwrap()
        };
        assert!(commit().unwrap_err().contains("blocked"));
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM instant_base_views", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(value(&paths[0]), old);
        conn.execute_batch("DROP TRIGGER stop_schema").unwrap();
        commit().unwrap();
        commit().unwrap();
        assert_eq!(value(&paths[0]), new);
        assert_eq!(value("outside.txt"), old);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM instant_base_views", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(load_project_schemas_from_db(&db).unwrap(), [schema]);
    }

    #[test]
    fn failed_pdf_commit_restores_file_and_custom_properties() {
        let dir = tempfile::tempdir().unwrap();
        let db = project_metadata_path(dir.path());
        let full = dir.path().join("paper.pdf");
        let original = include_bytes!("../../tests/fixtures/annotations.pdf");
        fs::write(&full, original).unwrap();
        set_non_md_properties(&db, "paper.pdf", &full, &[("status", CellValue::Text("待读".into()))]).unwrap();
        let conn = Connection::open(&db).unwrap();
        // Force failure at COMMIT, after the file replacement, not at statement execution.
        conn.execute_batch(
            "CREATE TABLE parent(id INTEGER PRIMARY KEY);
             CREATE TABLE child(id INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER fail_commit AFTER DELETE ON document_custom_properties
             BEGIN INSERT INTO child VALUES (1); END;",
        ).unwrap();
        let err = set_non_md_properties(&db, "paper.pdf", &full, &[
            ("author", CellValue::Text("新作者".into())),
            ("status", CellValue::Empty),
        ]).unwrap_err();
        assert!(err.contains("FOREIGN KEY"), "{err}");
        assert_eq!(fs::read(full).unwrap(), original.as_slice());
        assert_eq!(conn.query_row("SELECT prop_key FROM document_custom_properties", [], |r| r.get::<_, String>(0)).unwrap(), "status");
    }
}
