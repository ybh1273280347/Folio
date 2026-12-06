//! SQLite property index (cache for Markdown Frontmatter + durable store for non-Markdown properties).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::model::{
    BaseDocument, CellValue, DocumentRow, PropertySchema, folder_from_rel_path,
    title_from_rel_path,
};
use crate::{
    files::{self, FileKind, ProjectFile},
    markdown::frontmatter::{FrontMatterValue, extract_properties},
    storage::{metadata_has_table, open_metadata_index, project_metadata_path},
    tags::Snapshot as TagSnapshot,
};

fn ensure_tables(conn: &Connection) -> Result<(), String> {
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
         CREATE INDEX IF NOT EXISTS idx_doc_custom_props_path
             ON document_custom_properties(path);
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
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let size = meta.len() as i64;
    (mtime_ms, size)
}

fn properties_from_markdown_text(text: &str) -> BTreeMap<String, CellValue> {
    let mut map = BTreeMap::new();
    for entry in extract_properties(text) {
        if entry.key.eq_ignore_ascii_case("tags") {
            continue;
        }
        if matches!(entry.value, FrontMatterValue::Raw(_)) {
            continue;
        }
        let cell = CellValue::from_frontmatter(&entry.value, None);
        if !cell.is_empty() {
            map.insert(entry.key, cell);
        }
    }
    map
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

/// Scan workspace files, reusing cached Frontmatter parses when mtime/size matches,
/// reading live drafts for open Markdown editors, and merging non-Markdown custom properties.
pub fn scan_workspace(
    root: &Path,
    files: &[ProjectFile],
    live_drafts: &BTreeMap<String, String>,
    tags: &TagSnapshot,
) -> Result<Vec<DocumentRow>, String> {
    scan_workspace_with_db(
        root,
        &project_metadata_path(root),
        files,
        live_drafts,
        tags,
    )
}

pub(crate) fn scan_workspace_with_db(
    root: &Path,
    db_path: &Path,
    files: &[ProjectFile],
    live_drafts: &BTreeMap<String, String>,
    tags: &TagSnapshot,
) -> Result<Vec<DocumentRow>, String> {
    let mut conn = open_metadata_index(db_path, true)?
        .ok_or_else(|| "无法打开项目元数据索引".to_owned())?;
    ensure_tables(&conn)?;

    let tag_names_by_id: HashMap<&str, &str> = tags
        .tags
        .iter()
        .map(|t| (t.id.as_str(), t.name.as_str()))
        .collect();
    let backlink_counts = load_backlink_counts(&conn);

    // Load cached Markdown Frontmatter properties.
    let mut cached_md: HashMap<String, (i64, i64, BTreeMap<String, CellValue>)> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT path, mtime_ms, file_size, props_json FROM document_properties_cache")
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
        for item in rows.flatten() {
            let (path, mtime_ms, file_size, props_json) = item;
            if let Ok(props) = serde_json::from_str::<BTreeMap<String, CellValue>>(&props_json) {
                cached_md.insert(path, (mtime_ms, file_size, props));
            }
        }
    }

    // Load custom properties for non-Markdown files.
    let mut custom_props: HashMap<String, BTreeMap<String, CellValue>> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT path, prop_key, value_json FROM document_custom_properties")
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
        for item in rows.flatten() {
            let (path, prop_key, value_json) = item;
            if let Ok(val) = serde_json::from_str::<CellValue>(&value_json)
                && !val.is_empty()
            {
                custom_props.entry(path).or_default().insert(prop_key, val);
            }
        }
    }

    let mut cache_updates: Vec<(String, i64, i64, String)> = Vec::new();
    let mut active_md_paths: HashSet<String> = HashSet::new();
    let mut rows = Vec::with_capacity(files.len());

    for file in files {
        if file.kind == FileKind::Base {
            continue;
        }
        let rel = file.path.replace('\\', "/");
        let full = root.join(&rel);
        let (mtime_ms, file_size) = file_stamp(&full);

        let properties = if file.kind == FileKind::Markdown {
            active_md_paths.insert(rel.clone());
            if let Some(draft_text) = live_drafts.get(&rel).or_else(|| live_drafts.get(&file.path)) {
                properties_from_markdown_text(draft_text)
            } else if let Some((c_mtime, c_size, c_props)) = cached_md.get(&rel)
                && *c_mtime == mtime_ms
                && *c_size == file_size
            {
                c_props.clone()
            } else {
                let text = fs::read_to_string(&full).unwrap_or_default();
                let parsed = properties_from_markdown_text(&text);
                if let Ok(json) = serde_json::to_string(&parsed) {
                    cache_updates.push((rel.clone(), mtime_ms, file_size, json));
                }
                parsed
            }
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
            kind: file.kind,
            modified_ms: mtime_ms,
            tags: row_tags,
            backlinks,
            properties,
            path: rel,
        });
    }

    let stale_cache_paths: Vec<String> = cached_md
        .keys()
        .filter(|path| !active_md_paths.contains(*path))
        .cloned()
        .collect();

    if !cache_updates.is_empty() || !stale_cache_paths.is_empty() {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        for path in stale_cache_paths {
            tx.execute(
                "DELETE FROM document_properties_cache WHERE path = ?1",
                params![path],
            )
            .map_err(|e| e.to_string())?;
        }
        for (path, mtime_ms, file_size, props_json) in cache_updates {
            tx.execute(
                "INSERT INTO document_properties_cache (path, mtime_ms, file_size, props_json)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(path) DO UPDATE SET
                   mtime_ms = excluded.mtime_ms,
                   file_size = excluded.file_size,
                   props_json = excluded.props_json",
                params![path, mtime_ms, file_size, props_json],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
    }

    Ok(rows)
}

/// Set or remove a custom property on a non-Markdown document inside `.folio/metadata.sqlite3`.
pub fn set_non_md_property(
    root: &Path,
    rel_path: &str,
    prop_key: &str,
    value: Option<&CellValue>,
) -> Result<(), String> {
    set_non_md_property_with_db(&project_metadata_path(root), rel_path, prop_key, value)
}

pub(crate) fn set_non_md_property_with_db(
    db_path: &Path,
    rel_path: &str,
    prop_key: &str,
    value: Option<&CellValue>,
) -> Result<(), String> {
    let conn = open_metadata_index(db_path, true)?
        .ok_or_else(|| "无法打开项目元数据索引".to_owned())?;
    ensure_tables(&conn)?;
    let path = rel_path.replace('\\', "/");
    let key = prop_key.trim();
    if key.is_empty() {
        return Ok(());
    }
    match value {
        None => {
            conn.execute(
                "DELETE FROM document_custom_properties WHERE path = ?1 AND prop_key = ?2",
                params![path, key],
            )
            .map_err(|e| e.to_string())?;
        }
        Some(v) if v.is_empty() => {
            conn.execute(
                "DELETE FROM document_custom_properties WHERE path = ?1 AND prop_key = ?2",
                params![path, key],
            )
            .map_err(|e| e.to_string())?;
        }
        Some(v) => {
            let json = serde_json::to_string(v).map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO document_custom_properties (path, prop_key, value_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(path, prop_key) DO UPDATE SET
                   value_json = excluded.value_json,
                   updated_at = excluded.updated_at",
                params![path, key, json, now_ms()],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Relocate cached and durable custom properties when files or folders move/rename.
pub fn relocate_paths(
    root: &Path,
    moves: &[(String, String)],
    is_folder: bool,
) -> Result<(), String> {
    relocate_paths_with_db(&project_metadata_path(root), moves, is_folder)
}

pub(crate) fn relocate_paths_with_db(
    db_path: &Path,
    moves: &[(String, String)],
    is_folder: bool,
) -> Result<(), String> {
    if moves.is_empty() {
        return Ok(());
    }
    let Some(mut conn) = open_metadata_index(db_path, false)? else {
        return Ok(());
    };
    ensure_tables(&conn)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;

    let cache_paths: Vec<String> = {
        let mut stmt = tx
            .prepare("SELECT path FROM document_properties_cache")
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        mapped
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    for old_path in cache_paths {
        if let Some(new_path) = files::remap_project_path(&old_path, moves, is_folder) {
            tx.execute(
                "DELETE FROM document_properties_cache WHERE path = ?1",
                params![new_path],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "UPDATE document_properties_cache SET path = ?1 WHERE path = ?2",
                params![new_path, old_path],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    let custom_paths: Vec<String> = {
        let mut stmt = tx
            .prepare("SELECT DISTINCT path FROM document_custom_properties")
            .map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        mapped
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?
    };
    for old_path in custom_paths {
        if let Some(new_path) = files::remap_project_path(&old_path, moves, is_folder) {
            tx.execute(
                "DELETE FROM document_custom_properties WHERE path = ?1",
                params![new_path],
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
}

/// Remove property records for permanently deleted files.
pub fn delete_paths(root: &Path, paths: &[String]) -> Result<(), String> {
    delete_paths_with_db(&project_metadata_path(root), paths)
}

pub(crate) fn delete_paths_with_db(db_path: &Path, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let Some(mut conn) = open_metadata_index(db_path, false)? else {
        return Ok(());
    };
    ensure_tables(&conn)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    for raw in paths {
        let path = raw.replace('\\', "/");
        tx.execute(
            "DELETE FROM document_properties_cache WHERE path = ?1",
            params![path],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM document_custom_properties WHERE path = ?1",
            params![path],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

pub fn load_instant_view(root: &Path, scope_key: &str) -> Result<Option<BaseDocument>, String> {
    load_instant_view_with_db(&project_metadata_path(root), scope_key)
}

pub(crate) fn load_instant_view_with_db(
    db_path: &Path,
    scope_key: &str,
) -> Result<Option<BaseDocument>, String> {
    let Some(conn) = open_metadata_index(db_path, false)? else {
        return Ok(None);
    };
    if !metadata_has_table(&conn, "instant_base_views").map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let raw: Option<String> = conn
        .query_row(
            "SELECT doc_json FROM instant_base_views WHERE scope_key = ?1",
            params![scope_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(json) = raw else {
        return Ok(None);
    };
    BaseDocument::from_json(&json).map(Some)
}

pub fn save_instant_view(root: &Path, scope_key: &str, doc: &BaseDocument) -> Result<(), String> {
    save_instant_view_with_db(&project_metadata_path(root), scope_key, doc)
}

pub(crate) fn save_instant_view_with_db(
    db_path: &Path,
    scope_key: &str,
    doc: &BaseDocument,
) -> Result<(), String> {
    let conn = open_metadata_index(db_path, true)?
        .ok_or_else(|| "无法打开项目元数据索引".to_owned())?;
    ensure_tables(&conn)?;
    let json = doc.to_json()?;
    conn.execute(
        "INSERT INTO instant_base_views (scope_key, doc_json, updated_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(scope_key) DO UPDATE SET
           doc_json = excluded.doc_json,
           updated_at = excluded.updated_at",
        params![scope_key, json, now_ms()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn load_project_schemas(root: &Path) -> Result<Vec<PropertySchema>, String> {
    load_project_schemas_from_db(&project_metadata_path(root))
}

pub(crate) fn load_project_schemas_from_db(db_path: &Path) -> Result<Vec<PropertySchema>, String> {
    let Some(conn) = open_metadata_index(db_path, false)? else {
        return Ok(Vec::new());
    };
    if !metadata_has_table(&conn, "project_property_schemas").map_err(|e| e.to_string())? {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare("SELECT schema_json FROM project_property_schemas ORDER BY prop_key ASC")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut schemas = Vec::new();
    for raw in rows.flatten() {
        if let Ok(schema) = serde_json::from_str::<PropertySchema>(&raw) {
            schemas.push(schema);
        }
    }
    Ok(schemas)
}

pub fn upsert_project_schema(root: &Path, schema: &PropertySchema) -> Result<(), String> {
    upsert_project_schemas(root, std::slice::from_ref(schema))
}

pub fn upsert_project_schemas(root: &Path, schemas: &[PropertySchema]) -> Result<(), String> {
    upsert_project_schemas_with_db(&project_metadata_path(root), schemas)
}

pub(crate) fn upsert_project_schemas_with_db(
    db_path: &Path,
    schemas: &[PropertySchema],
) -> Result<(), String> {
    if schemas.is_empty() {
        return Ok(());
    }
    let mut conn = open_metadata_index(db_path, true)?
        .ok_or_else(|| "无法打开项目元数据索引".to_owned())?;
    ensure_tables(&conn)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let ts = now_ms();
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
               updated_at = excluded.updated_at",
            params![key, json, ts],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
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
        set_non_md_property_with_db(
            &db,
            "papers/b.pdf",
            "status",
            Some(&CellValue::Text("待读".into())),
        )
        .unwrap();
        set_non_md_property_with_db(&db, "papers/b.pdf", "year", Some(&CellValue::Number(2025.0)))
            .unwrap();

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

        let rows = scan_workspace_with_db(root, &db, &files, &BTreeMap::new(), &tags).unwrap();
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
        let mut drafts = BTreeMap::new();
        drafts.insert(
            "papers/a.md".into(),
            "---\nstatus: 精读中\n---\n\n# A\n".into(),
        );
        let rows_with_draft =
            scan_workspace_with_db(root, &db, &files, &drafts, &tags).unwrap();
        let row_a_draft = rows_with_draft
            .iter()
            .find(|r| r.path == "papers/a.md")
            .unwrap();
        assert_eq!(
            row_a_draft.properties.get("status"),
            Some(&CellValue::Text("精读中".into()))
        );

        // Relocate folder updates non-MD custom properties cleanly.
        relocate_paths_with_db(&db, &[("papers".into(), "archive".into())], true).unwrap();
        let moved_files = vec![ProjectFile {
            path: "archive/b.pdf".into(),
            kind: FileKind::Pdf,
        }];
        let moved_rows =
            scan_workspace_with_db(root, &db, &moved_files, &BTreeMap::new(), &tags).unwrap();
        assert_eq!(
            moved_rows[0].properties.get("status"),
            Some(&CellValue::Text("待读".into()))
        );

        // Instant view round-trip.
        let mut instant = BaseDocument::default_for_folder(Some("archive"));
        instant.source.file_kinds = vec!["pdf".into()];
        save_instant_view_with_db(&db, "folder:archive", &instant).unwrap();
        let loaded = load_instant_view_with_db(&db, "folder:archive")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.source.file_kinds, vec!["pdf".to_owned()]);

        // Project property schema round-trip.
        let mut status_schema = PropertySchema::new("status", super::super::model::PropertyType::Select);
        status_schema.ensure_option("待读");
        status_schema.ensure_option("已读");
        upsert_project_schemas_with_db(&db, &[status_schema.clone()]).unwrap();
        let loaded_schemas = load_project_schemas_from_db(&db).unwrap();
        assert_eq!(loaded_schemas, vec![status_schema]);
    }
}
