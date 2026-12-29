//! Derived SQLite index for canvas backlinks and path relocation inside `.folio/metadata.sqlite3`.

use crate::files::remap_project_path;
use folio_canvas::SceneFile;
use super::draft::{LinkRow, extract_links};
use rusqlite::{Connection, TransactionBehavior, params};
use std::{fs, path::Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanvasBacklink {
    pub canvas_path: String,
    pub node_id: String,
    pub anchor_kind: String,
    pub label: String,
    pub anchor_ref: String,
}

fn ensure_canvas_links_schema(conn: &mut Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS canvas_links (
            canvas_path TEXT NOT NULL,
            node_id     TEXT NOT NULL,
            target_path TEXT NOT NULL,
            anchor_kind TEXT NOT NULL,
            label       TEXT NOT NULL,
            anchor_ref  TEXT NOT NULL DEFAULT '',
            trash_id    TEXT NOT NULL DEFAULT '',
            PRIMARY KEY (canvas_path, node_id, trash_id)
        );",
    )
    .map_err(|e| e.to_string())?;
    let mut has_trash_col = false;
    let mut trash_in_pk = false;
    let mut has_anchor_ref_col = false;
    {
        let mut stmt = conn
            .prepare("PRAGMA table_info(canvas_links)")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(1)?, row.get::<_, i64>(5)?)))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (name, pk) = row.map_err(|e| e.to_string())?;
            if name == "trash_id" {
                has_trash_col = true;
                trash_in_pk = pk > 0;
            } else if name == "anchor_ref" {
                has_anchor_ref_col = true;
            }
        }
    }
    if !trash_in_pk {
        let trash_expr = if has_trash_col {
            "COALESCE(trash_id, '')"
        } else {
            "''"
        };
        let anchor_ref_expr = if has_anchor_ref_col {
            "COALESCE(anchor_ref, '')"
        } else {
            "''"
        };
        conn.execute_batch(&format!(
            "BEGIN IMMEDIATE;
             CREATE TABLE canvas_links_v2 (
                 canvas_path TEXT NOT NULL,
                 node_id     TEXT NOT NULL,
                 target_path TEXT NOT NULL,
                 anchor_kind TEXT NOT NULL,
                 label       TEXT NOT NULL,
                 anchor_ref  TEXT NOT NULL DEFAULT '',
                 trash_id    TEXT NOT NULL DEFAULT '',
                 PRIMARY KEY (canvas_path, node_id, trash_id)
             );
             INSERT OR IGNORE INTO canvas_links_v2 (canvas_path, node_id, target_path, anchor_kind, label, anchor_ref, trash_id)
             SELECT canvas_path, node_id, target_path, anchor_kind, label, {anchor_ref_expr}, {trash_expr} FROM canvas_links;
             DROP TABLE canvas_links;
             ALTER TABLE canvas_links_v2 RENAME TO canvas_links;
             COMMIT;"
        ))
        .map_err(|e| e.to_string())?;
    } else if !has_anchor_ref_col {
        conn.execute_batch(
            "ALTER TABLE canvas_links ADD COLUMN anchor_ref TEXT NOT NULL DEFAULT '';",
        )
        .map_err(|e| e.to_string())?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_canvas_links_target ON canvas_links(target_path);
         CREATE INDEX IF NOT EXISTS idx_canvas_links_trash ON canvas_links(trash_id);",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn with_links_db<T>(
    db_path: &Path,
    create: bool,
    op: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<Option<T>, String> {
    crate::storage::with_metadata_db(
        db_path,
        create,
        crate::storage::meta_schema::CANVAS_LINKS,
        ensure_canvas_links_schema,
        op,
    )
}

pub fn sync_canvas_links(
    db_path: &Path,
    canvas_path: &str,
    doc: &SceneFile,
) -> Result<(), String> {
    CanvasIndex::default().sync(db_path, canvas_path, &extract_links(doc)).map(|_| ())
}

#[derive(Default)]
pub struct CanvasIndex;

impl CanvasIndex {
    pub fn sync(&mut self, path: &Path, canvas: &str, links: &[LinkRow]) -> Result<bool, String> {
        let normalized = canvas.replace('\\', "/");
        let changed = with_links_db(path, !links.is_empty(), |conn| {
            if links_match(conn, &normalized, links).map_err(|e| e.to_string())? {
                return Ok(false);
            }
            write_links(conn, &normalized, links)?;
            Ok(true)
        })?;
        Ok(changed.unwrap_or(false))
    }
}

fn links_match(conn: &Connection, path: &str, links: &[LinkRow]) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare_cached(
        "SELECT node_id, target_path, anchor_kind, label, anchor_ref FROM canvas_links
         WHERE canvas_path = ?1 AND trash_id = '' ORDER BY node_id")?;
    let mut rows = stmt.query([path])?;
    for (id, target, kind, label, anchor) in links {
        let Some(row) = rows.next()? else { return Ok(false) };
        if row.get_ref(0)?.as_str()? != id || row.get_ref(1)?.as_str()? != target
            || row.get_ref(2)?.as_str()? != *kind || row.get_ref(3)?.as_str()? != label
            || row.get_ref(4)?.as_str()? != anchor {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

fn write_links(conn: &mut Connection, normalized_canvas: &str, links: &[LinkRow]) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM canvas_links WHERE canvas_path = ?1 AND trash_id = ''",
        [&normalized_canvas],
    )
    .map_err(|e| e.to_string())?;
    if !links.is_empty() {
        let mut stmt = tx
            .prepare(
                "INSERT INTO canvas_links (canvas_path, node_id, target_path, anchor_kind, label, anchor_ref, trash_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, '')",
            )
            .map_err(|e| e.to_string())?;
        for (node_id, target_path, anchor_kind, label, anchor_ref) in links {
            stmt.execute(params![
                normalized_canvas,
                node_id,
                target_path,
                anchor_kind,
                label,
                anchor_ref
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

/// Removes active (non-trashed) links for a missing or unparseable canvas file.
pub fn remove_canvas_links(db_path: &Path, canvas_path: &str) -> Result<(), String> {
    let normalized = canvas_path.replace('\\', "/");
    with_links_db(db_path, false, |conn| {
        conn.prepare_cached("DELETE FROM canvas_links WHERE canvas_path = ?1 AND trash_id = ''")
            .and_then(|mut stmt| stmt.execute([&normalized]))
            .map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(())
}

/// Logically hides a canvas's links while it lives in trash so restore can bring them back.
pub fn trash_canvas_links(db_path: &Path, canvas_path: &str, trash_id: &str) -> Result<(), String> {
    let normalized = canvas_path.replace('\\', "/");
    with_links_db(db_path, false, |conn| {
        conn.prepare_cached(
            "UPDATE canvas_links SET trash_id = ?1 WHERE canvas_path = ?2 AND trash_id = ''",
        )
        .and_then(|mut stmt| stmt.execute(params![trash_id, normalized]))
        .map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(())
}

/// Restores logically trashed links to `target_rel_path`, re-syncing from disk if needed.
pub fn restore_canvas_links(
    db_path: &Path,
    trash_id: &str,
    target_rel_path: &str,
    target_file: &Path,
) -> Result<(), String> {
    let normalized = target_rel_path.replace('\\', "/");
    let restored = with_links_db(db_path, false, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM canvas_links WHERE canvas_path = ?1 AND trash_id = ''",
            [&normalized],
        )
        .map_err(|e| e.to_string())?;
        let restored = tx
            .execute(
                "UPDATE canvas_links SET trash_id = '', canvas_path = ?1 WHERE trash_id = ?2",
                params![normalized, trash_id],
            )
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(restored)
    })?
    .unwrap_or(0);
    if restored > 0 {
        return Ok(());
    }
    if let Ok(raw) = fs::read_to_string(target_file)
        && let Ok(doc) = SceneFile::parse(&raw)
    {
        sync_canvas_links(db_path, &normalized, &doc)?;
    }
    Ok(())
}

pub fn purge_trashed_canvas_links(db_path: &Path, trash_id: &str) -> Result<(), String> {
    with_links_db(db_path, false, |conn| {
        conn.prepare_cached("DELETE FROM canvas_links WHERE trash_id = ?1")
            .and_then(|mut stmt| stmt.execute([trash_id]))
            .map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(())
}

/// Stream graph edges from the caller's read snapshot without migrating the index.
/// Each edge carries its source canvas, target document, node ID, and label.
pub(crate) fn visit_active_links(
    conn: &Connection,
    mut visit: impl FnMut(String, String, String, String),
) -> rusqlite::Result<()> {
    if !crate::storage::metadata_has_table(conn, "canvas_links")? {
        return Ok(());
    }
    let mut stmt = conn.prepare(
        "SELECT canvas_path, target_path, node_id, label FROM canvas_links WHERE trash_id = ''",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        visit(row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
    }
    Ok(())
}

pub fn backlinks_for(db_path: &Path, target_path: &str) -> Vec<CanvasBacklink> {
    backlinks_for_targets(db_path, [target_path])
        .remove(target_path)
        .unwrap_or_default()
}

pub fn backlinks_for_targets<'a>(
    db_path: &Path,
    targets: impl IntoIterator<Item = &'a str>,
) -> std::collections::BTreeMap<&'a str, Vec<CanvasBacklink>> {
    with_links_db(db_path, false, |conn| {
        let mut stmt = conn
            .prepare_cached(
                "SELECT canvas_path, node_id, anchor_kind, label, anchor_ref
                 FROM canvas_links
                 WHERE target_path = ?1 AND trash_id = ''
                 ORDER BY canvas_path, node_id",
            )
            .map_err(|e| e.to_string())?;
        let map = targets
            .into_iter()
            .filter_map(|target| {
                let normalized = target.replace('\\', "/");
                let rows = stmt
                    .query_map([normalized], |row| {
                        Ok(CanvasBacklink {
                            canvas_path: row.get(0)?,
                            node_id: row.get(1)?,
                            anchor_kind: row.get(2)?,
                            label: row.get(3)?,
                            anchor_ref: row.get(4)?,
                        })
                    })
                    .ok()?;
                Some((target, rows.filter_map(Result::ok).collect()))
            })
            .collect();
        Ok(map)
    })
    .ok()
    .flatten()
    .unwrap_or_default()
}

/// Moves index keys when canvas files move. Target paths follow the saved canvas contents.
pub fn relocate_canvas_paths(
    db_path: &Path,
    moves: &[(String, String)],
    is_folder: bool,
) -> Result<(), String> {
    if moves.is_empty() {
        return Ok(());
    }
    with_links_db(db_path, false, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let paths = {
            let mut stmt = tx
                .prepare("SELECT DISTINCT canvas_path FROM canvas_links WHERE trash_id = ''")
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            mapped
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?
        };
        for path in paths {
            if let Some(next) = remap_project_path(&path, moves, is_folder) {
                tx.execute(
                    "UPDATE canvas_links SET canvas_path = ?1 WHERE canvas_path = ?2 AND trash_id = ''",
                    params![next, path],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio_canvas::{Element, ElementKind, ElementLink, ElementStyle, KnowledgeAnchor, Scene, WPoint};

    #[test]
    fn cached_writer_tracks_latest_saved_links_across_removal_and_restore() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("links.sqlite3");
        let mut writer = CanvasIndex::default();
        let row = [("node".into(), "a.md".into(), "quote", "A".into(), "md_quote:1".into())];
        writer.sync(&db, "board.canvas", &row).unwrap();
        remove_canvas_links(&db, "board.canvas").unwrap();
        writer.sync(&db, "board.canvas", &row).unwrap();
        assert_eq!(backlinks_for(&db, "a.md")[0].anchor_ref, "md_quote:1");
        writer.sync(&db, "board.canvas", &[]).unwrap();
        assert!(backlinks_for(&db, "a.md").is_empty());
    }

    #[test]
    fn sync_and_query_canvas_backlinks() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join(".folio").join("metadata.sqlite3");
        let mut scene = Scene::new();
        scene.add(Element::new_note_card(
            WPoint::new(0.0, 0.0),
            KnowledgeAnchor::MarkdownQuote {
                path: "notes/a.md".into(),
                quote: "abc".into(),
                occurrence: 0,
                heading_path: vec![],
                line_hint: None,
            },
            Some("核心结论".into()),
            ElementStyle::default(),
        ));
        let doc = SceneFile::new(&scene, Default::default(), false, None);
        sync_canvas_links(&db, "maps/overview.canvas", &doc).unwrap();
        let links = backlinks_for(&db, "notes/a.md");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].canvas_path, "maps/overview.canvas");
        assert_eq!(links[0].label, "核心结论");

        relocate_canvas_paths(
            &db,
            &[("maps/overview.canvas".into(), "maps/renamed.canvas".into())],
            false,
        )
        .unwrap();
        assert_eq!(
            backlinks_for(&db, "notes/a.md")[0].canvas_path,
            "maps/renamed.canvas"
        );
        scene.relocate_paths(&[("notes/a.md".into(), "notes/b.md".into())], false);
        let doc = SceneFile::new(&scene, Default::default(), false, None);
        sync_canvas_links(&db, "maps/renamed.canvas", &doc).unwrap();
        assert!(backlinks_for(&db, "notes/a.md").is_empty());
        assert_eq!(backlinks_for(&db, "notes/b.md").len(), 1);

        let mut other_scene = Scene::new();
        other_scene.add(Element::new_note_card(
            WPoint::new(0.0, 0.0),
            KnowledgeAnchor::MarkdownFile {
                path: "notes/b.md".into(),
            },
            Some("保留引用".into()),
            ElementStyle::default(),
        ));
        let other = SceneFile::new(&other_scene, Default::default(), false, None);
        sync_canvas_links(&db, "maps/other.canvas", &other).unwrap();
        remove_canvas_links(&db, "maps/renamed.canvas").unwrap();
        let remaining = backlinks_for(&db, "notes/b.md");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].canvas_path, "maps/other.canvas");

        trash_canvas_links(&db, "maps/other.canvas", "trash-1").unwrap();
        assert!(backlinks_for(&db, "notes/b.md").is_empty());
        remove_canvas_links(&db, "maps/other.canvas").unwrap();
        sync_canvas_links(&db, "maps/other.canvas", &other).unwrap();
        assert_eq!(backlinks_for(&db, "notes/b.md").len(), 1);

        let restored_path = temp.path().join("maps/other (1).canvas");
        restore_canvas_links(&db, "trash-1", "maps/other (1).canvas", &restored_path).unwrap();
        let restored = backlinks_for(&db, "notes/b.md");
        assert_eq!(restored.len(), 2);
        assert!(restored.iter().any(|b| b.canvas_path == "maps/other (1).canvas"));

        trash_canvas_links(&db, "maps/other (1).canvas", "trash-2").unwrap();
        purge_trashed_canvas_links(&db, "trash-2").unwrap();
        assert_eq!(backlinks_for(&db, "notes/b.md").len(), 1);
    }

    #[test]
    fn anchor_ref_roundtrips_for_pdf_and_markdown_highlights() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join(".folio").join("metadata.sqlite3");
        let mut scene = Scene::new();
        scene.add(Element::new_note_card(
            WPoint::new(0.0, 0.0),
            KnowledgeAnchor::PdfAnnotation {
                path: "papers/viki.pdf".into(),
                annotation_id: 42,
                page: 3,
                quote: "Spatial hypertext".into(),
                rects: vec![],
            },
            None,
            ElementStyle::default(),
        ));
        scene.add(Element::new_note_card(
            WPoint::new(0.0, 0.0),
            KnowledgeAnchor::MarkdownQuote {
                path: "notes/intro.md".into(),
                quote: "Core insight".into(),
                occurrence: 0,
                heading_path: vec![],
                line_hint: Some(2),
            },
            None,
            ElementStyle::default(),
        ));
        scene.add(Element::new_note_card(
            WPoint::new(0.0, 0.0),
            KnowledgeAnchor::MarkdownQuote {
                path: "notes/intro.md".into(),
                quote: "Core insight".into(),
                occurrence: 1,
                heading_path: vec![],
                line_hint: Some(5),
            },
            None,
            ElementStyle::default(),
        ));
        let doc = SceneFile::new(&scene, Default::default(), false, None);
        sync_canvas_links(&db, "maps/board.canvas", &doc).unwrap();
        let links = backlinks_for_targets(&db, ["papers/viki.pdf", "notes/intro.md"]);
        let pdf_links = &links["papers/viki.pdf"];
        assert_eq!(pdf_links.len(), 1);
        assert_eq!(pdf_links[0].anchor_ref, "pdf_ann:42");
        let md_links = &links["notes/intro.md"];
        assert_eq!(md_links.len(), 2);
        assert!(md_links.iter().any(|l| l.anchor_ref == "md_quote_at:0:Core insight"));
        assert!(md_links.iter().any(|l| l.anchor_ref == "md_quote_at:1:Core insight"));
    }

    #[test]
    fn migrates_legacy_canvas_links_table_without_trash_id() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join(".folio").join("metadata.sqlite3");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE canvas_links (
                canvas_path TEXT NOT NULL,
                node_id     TEXT NOT NULL,
                target_path TEXT NOT NULL,
                anchor_kind TEXT NOT NULL,
                label       TEXT NOT NULL,
                PRIMARY KEY (canvas_path, node_id)
            );
            INSERT INTO canvas_links VALUES ('maps/legacy.canvas', 'n1', 'notes/a.md', 'quote', 'old');",
        )
        .unwrap();
        drop(conn);

        assert_eq!(backlinks_for(&db, "notes/a.md").len(), 1);
        trash_canvas_links(&db, "maps/legacy.canvas", "t-legacy").unwrap();
        assert!(backlinks_for(&db, "notes/a.md").is_empty());
        restore_canvas_links(
            &db,
            "t-legacy",
            "maps/legacy.canvas",
            &temp.path().join("maps/legacy.canvas"),
        )
        .unwrap();
        assert_eq!(backlinks_for(&db, "notes/a.md").len(), 1);
    }

    #[test]
    fn indexes_attached_document_links_on_shapes() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join(".folio").join("metadata.sqlite3");
        let mut scene = Scene::new();
        let mut rect = Element::new(
            ElementKind::Rectangle,
            folio_canvas::WBounds::new(0.0, 0.0, 120.0, 80.0),
            ElementStyle::default(),
        );
        rect.link = Some(ElementLink::document(KnowledgeAnchor::MarkdownFile {
            path: "notes/linked.md".into(),
        }));
        scene.add(rect);
        let doc = SceneFile::new(&scene, Default::default(), false, None);
        sync_canvas_links(&db, "maps/linked.canvas", &doc).unwrap();
        let backlinks = backlinks_for(&db, "notes/linked.md");
        assert_eq!(backlinks.len(), 1);
        assert_eq!(backlinks[0].canvas_path, "maps/linked.canvas");
    }
}
