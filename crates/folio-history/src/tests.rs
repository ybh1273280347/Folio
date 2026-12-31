use super::*;

#[test]
fn turns_preserve_interleaving_creation_and_partial_rollback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("history.db");
    let mut db = History::open(&database)?;
    let turn = Turn {
        database: &database,
        session: "s",
        entry: "1",
        supports: |_| true,
    };
    let id = db.prepare_agent(&turn, "a", Some(b"a"), b"b")?;
    db.finish(id)?;
    let id = db.prepare_agent(&turn, "a", Some(b"b"), b"c")?;
    db.finish(id)?;
    let id = db.prepare_agent(&turn, "b", None, b"")?;
    db.finish(id)?;
    let id = db.prepare_agent(&turn, "c", Some(b"c"), b"d")?;
    db.cancel(id)?;
    drop(db);
    let mut db = History::open(&database)?;
    let segments = db.segments("s", "1")?;
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0].before, Some(sha256_hex(b"a")));
    assert_eq!(segments[0].after, sha256_hex(b"c"));
    assert!(segments[1].before.is_none());
    assert!(db.segments("other", "1")?.is_empty());
    db.observe("a", b"c", b"manual")?;
    let id = db.prepare_agent(&turn, "a", Some(b"manual"), b"end")?;
    db.finish(id)?;
    let split = db.segments("s", "1")?;
    assert_eq!(split.len(), 3);
    assert!(split[0].conflict && split[1].conflict);
    assert!(!split[2].conflict);
    Ok(())
}

#[test]
fn restart_reconciles_only_observed_writes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("history.db");
    let mut h = History::open(&path)?;
    h.prepare("saved", Source::Save, b"", b"new")?;
    h.prepare("failed", Source::Save, b"old", b"new")?;
    h.prepare("unknown", Source::Save, b"old", b"new")?;
    assert!(h.entries("saved")?.is_empty());
    drop(h);
    let mut h = History::open(&path)?;
    h.reconcile("saved", &sha256_hex(b"new"))?;
    h.reconcile("failed", &sha256_hex(b"old"))?;
    h.reconcile("unknown", &sha256_hex(b"external"))?;
    let saved = &h.entries("saved")?[0];
    assert!(!saved.interrupted);
    assert_eq!(h.content(&saved.before)?, b"");
    assert!(h.entries("failed")?.is_empty());
    assert!(h.entries("unknown")?[0].interrupted);
    h.0.execute(
        "UPDATE contents SET data=? WHERE hash=?",
        params![zstd::bulk::compress(b"bad", 1)?, saved.after],
    )?;
    assert!(h.content(&saved.after).is_err());
    Ok(())
}

#[test]
fn merging_preserves_first_time_and_collects_only_unreferenced_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut h = History::open(&dir.path().join("db"))?;
    let first = h.prepare("a", Source::Auto("one"), b"a", b"b")?;
    h.finish(first)?;
    let second = h.prepare("a", Source::Auto("one"), b"b", b"c")?;
    h.finish(second)?;
    assert_eq!(h.entries("a")?.len(), 1);
    assert!(h.content(&sha256_hex(b"b")).is_err());
    h.0.execute("UPDATE batches SET started=started-300", [])?;
    let third = h.prepare("a", Source::Auto("one"), b"c", b"d")?;
    h.finish(third)?;
    let gap = h.prepare("a", Source::Auto("one"), b"x", b"e")?;
    h.finish(gap)?;
    let reopened = h.prepare("a", Source::Auto("two"), b"e", b"f")?;
    h.finish(reopened)?;
    let entries = h.entries("a")?;
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[3].id, first);
    let now = entries[2].started;
    History::prune(&h.0, now + MONTH - 1, LIMIT)?;
    assert_eq!(h.entries("a")?.len(), 3);
    assert_eq!(h.content(&entries[3].after)?, b"c");
    let pending = h.prepare("other", Source::Save, b"f", b"g")?;
    History::prune(&h.0, now, 0)?;
    assert!(h.entries("a")?.is_empty());
    assert_eq!(h.content(&entries[0].after)?, b"f");
    h.cancel(pending)?;
    assert_eq!(
        h.0.query_row("SELECT bytes FROM usage", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn timeline_deduplicates_tracks_discontinuities_and_baseline() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut h = History::open(&dir.path().join("db"))?;
    let e1 = h.prepare("notes/a.md", Source::Save, b"v0", b"v1")?;
    h.finish(e1)?;
    // Discontinuity: external skipped from v1 to v1_ext before next edit.
    let e2 = h.prepare("notes/a.md", Source::Save, b"v1_ext", b"v2")?;
    h.finish(e2)?;
    let e3 = h.prepare("notes/a.md", Source::Restore, b"v2", b"v2")?;
    h.finish(e3)?;

    let timeline = h.timeline("notes/a.md")?;
    assert_eq!(timeline.len(), 4);
    assert_eq!(timeline[0].kind, RevisionKind::Snapshot);
    assert_eq!(timeline[0].hash, sha256_hex(b"v2"));
    assert_eq!(timeline[0].entry_id, Some(e3));
    assert!(timeline[0].batch_id.is_some());

    // e2 had same `after` (v2) as e3, so e2's after was deduplicated, but its gap `before` (v1_ext) is preserved.
    assert_eq!(timeline[1].kind, RevisionKind::GapBefore);
    assert_eq!(timeline[1].hash, sha256_hex(b"v1_ext"));
    assert_eq!(timeline[1].prev_hash, Some(sha256_hex(b"v1")));

    assert_eq!(timeline[2].kind, RevisionKind::Snapshot);
    assert_eq!(timeline[2].hash, sha256_hex(b"v1"));
    assert_eq!(timeline[2].prev_hash, Some(sha256_hex(b"v0")));

    assert_eq!(timeline[3].kind, RevisionKind::Baseline);
    assert_eq!(timeline[3].hash, sha256_hex(b"v0"));
    assert!(timeline[3].prev_hash.is_none());
    Ok(())
}

#[test]
fn batches_turns_pagination_and_prefix_filters_work_across_space() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("history.db");
    let mut h = History::open(&database)?;

    let e1 = h.prepare("notes/ch1.md", Source::Save, b"a", b"b")?;
    h.finish(e1)?;
    let e2 = h.prepare("notes-extra/other.md", Source::Save, b"x", b"y")?;
    h.finish(e2)?;

    let turn = Turn {
        database: &database,
        session: "sess-1",
        entry: "turn-1",
        supports: |_| true,
    };
    let e3 = h.prepare_agent(&turn, "notes/ch1.md", Some(b"b"), b"c")?;
    h.finish(e3)?;
    let e4 = h.prepare_agent(&turn, "notes/ch2.md", None, b"new chapter")?;
    h.finish(e4)?;

    // Pending entry must not appear in list_batches.
    let _pending = h.prepare("notes/pending.md", Source::Save, b"p0", b"p1")?;

    // Directory prefix must match `notes/...` and NOT `notes-extra/...`.
    let notes_page = h.list_batches(&BatchFilter {
        path_prefix: Some("notes/".into()),
        limit: 10,
        ..BatchFilter::default()
    })?;
    assert_eq!(notes_page.items.len(), 2);
    assert!(notes_page.next_cursor.is_none());
    assert_eq!(notes_page.items[0].source, "agent");
    assert_eq!(notes_page.items[0].paths, vec!["notes/ch1.md", "notes/ch2.md"]);
    assert_eq!(notes_page.items[1].paths, vec!["notes/ch1.md"]);

    // Cursor pagination over all 3 committed batches with limit 2.
    let page1 = h.list_batches(&BatchFilter {
        limit: 2,
        ..BatchFilter::default()
    })?;
    assert_eq!(page1.items.len(), 2);
    assert!(page1.next_cursor.is_some());
    let page2 = h.list_batches(&BatchFilter {
        limit: 2,
        before_batch_id: page1.next_cursor,
        ..BatchFilter::default()
    })?;
    assert_eq!(page2.items.len(), 1);
    assert!(page2.next_cursor.is_none());

    // Batch detail & turn listing.
    let turns = h.list_turns(Some("sess-1"), 10, None)?;
    assert_eq!(turns.items.len(), 1);
    assert_eq!(turns.items[0].turn, "turn-1");
    assert_eq!(turns.items[0].file_count, 2);

    let detail = h.batch_detail(turns.items[0].batch_id)?.expect("batch exists");
    assert_eq!(detail.entries.len(), 2);
    assert!(!detail.entries[0].created);
    assert!(detail.entries[1].created);
    assert_eq!(detail.entries[1].original_path.as_deref(), Some("notes/ch2.md"));

    // Paginated single-file entries.
    let ep1 = h.entries_page("notes/ch1.md", 1, None)?;
    assert_eq!(ep1.items.len(), 1);
    assert_eq!(ep1.items[0].id, e3);
    assert_eq!(ep1.next_cursor, Some(e3));
    let ep2 = h.entries_page("notes/ch1.md", 1, ep1.next_cursor)?;
    assert_eq!(ep2.items.len(), 1);
    assert_eq!(ep2.items[0].id, e1);
    assert!(ep2.next_cursor.is_none());
    Ok(())
}

#[test]
fn revision_resolution_slices_and_search_cover_entries_baselines_and_checkpoints() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut h = History::open(&dir.path().join("db"))?;

    let e1 = h.prepare(
        "paper/intro.md",
        Source::Save,
        b"line 1\nlegacy theorem\nline 3",
        b"line 1\nrevised intro\nline 3\nline 4",
    )?;
    h.finish(e1)?;
    let e2 = h.prepare(
        "paper/intro.md",
        Source::Save,
        b"line 1\nrevised intro\nline 3\nline 4",
        b"line 1\nfinal intro\nline 3\nline 4",
    )?;
    h.finish(e2)?;

    let cp = h.create_checkpoint(&CheckpointInput {
        name: "v1-submit",
        note: "提交初稿",
        source: "user",
        pinned: true,
        files: vec![CheckpointFileInput {
            path: "paper/intro.md",
            content: b"line 1\ncheckpoint special phrase\nline 3",
        }],
    })?;

    // Parse & resolve Git-like references.
    let head = h.resolve_revision("paper/intro.md", RevisionRef::parse("HEAD")?)?;
    assert_eq!(head.hash, sha256_hex(b"line 1\nfinal intro\nline 3\nline 4"));

    let head1 = h.resolve_revision("paper/intro.md", RevisionRef::parse("HEAD~1")?)?;
    assert_eq!(head1.hash, sha256_hex(b"line 1\nrevised intro\nline 3\nline 4"));

    let by_entry = h.resolve_revision("paper/intro.md", RevisionRef::parse(&format!("#{e1}"))?)?;
    assert_eq!(by_entry.hash, head1.hash);

    let by_batch = h.resolve_revision(
        "paper/intro.md",
        RevisionRef::parse(&format!("batch:{}", head.batch_id.unwrap()))?,
    )?;
    assert_eq!(by_batch.hash, head.hash);

    let by_cp = h.resolve_revision("paper/intro.md", RevisionRef::parse("cp:v1-submit")?)?;
    assert_eq!(by_cp.hash, cp.files[0].hash);
    assert_eq!(by_cp.checkpoint.as_deref(), Some("v1-submit"));

    let short = &head1.hash[..8];
    let by_prefix = h.resolve_revision("paper/intro.md", RevisionRef::parse(short)?)?;
    assert_eq!(by_prefix.hash, head1.hash);
    assert_eq!(h.resolve_hash_prefix(short)?, head1.hash);

    // Wrong file for entry id must fail.
    assert!(
        h.resolve_revision("paper/other.md", RevisionRef::Entry(e1))
            .is_err()
    );

    // Line slicing.
    let slice = h.content_lines(&head.hash, 2, 3)?;
    assert_eq!(slice.total_lines, 4);
    assert_eq!(slice.start_line, 2);
    assert_eq!(slice.end_line, 3);
    assert_eq!(slice.text, "final intro\nline 3");
    assert!(slice.truncated);

    // Historical search finds deleted baseline text AND checkpoint-only text.
    let baseline_hit = h.search_text(
        &SearchScope {
            path: Some("paper/intro.md".into()),
            ..SearchScope::default()
        },
        "LEGACY THEOREM",
        false,
        10,
    )?;
    assert_eq!(baseline_hit.matches.len(), 1);
    assert_eq!(baseline_hit.matches[0].line_number, 2);
    assert_eq!(baseline_hit.matches[0].source, "baseline");

    let cp_hit = h.search_text(&SearchScope::default(), "checkpoint special", true, 10)?;
    assert_eq!(cp_hit.matches.len(), 1);
    assert_eq!(cp_hit.matches[0].checkpoint.as_deref(), Some("v1-submit"));
    assert_eq!(cp_hit.matches[0].line_number, 2);
    Ok(())
}

#[test]
fn checkpoints_survive_pruning_when_pinned_relocate_on_rename_and_upgrade_legacy_db() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("legacy.sqlite3");

    // Simulate a pre-v2 legacy database with the old `collect` trigger and user_version = 0.
    {
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "PRAGMA foreign_keys=ON;
             CREATE TABLE contents(hash TEXT PRIMARY KEY, size INTEGER NOT NULL, data BLOB NOT NULL);
             CREATE TABLE batches(id INTEGER PRIMARY KEY AUTOINCREMENT, source TEXT NOT NULL, started INTEGER NOT NULL, token TEXT);
             CREATE TABLE entries(id INTEGER PRIMARY KEY AUTOINCREMENT, batch INTEGER NOT NULL REFERENCES batches ON DELETE CASCADE,
                 path TEXT NOT NULL, before TEXT NOT NULL REFERENCES contents, after TEXT NOT NULL REFERENCES contents, state TEXT NOT NULL);
             CREATE TABLE turns(batch INTEGER PRIMARY KEY REFERENCES batches ON DELETE CASCADE, session TEXT NOT NULL, turn TEXT NOT NULL, UNIQUE(session,turn));
             CREATE TABLE agent_files(entry INTEGER PRIMARY KEY REFERENCES entries ON DELETE CASCADE, original_path TEXT NOT NULL, created INTEGER NOT NULL);
             CREATE TABLE usage(bytes INTEGER NOT NULL);
             INSERT INTO usage VALUES(0);
             CREATE TRIGGER allocated AFTER INSERT ON contents BEGIN UPDATE usage SET bytes=bytes+length(new.data); END;
             CREATE TRIGGER released AFTER DELETE ON contents BEGIN UPDATE usage SET bytes=bytes-length(old.data); END;
             CREATE TRIGGER collect AFTER DELETE ON entries BEGIN
                 DELETE FROM contents WHERE hash IN (old.before,old.after)
                     AND NOT EXISTS (SELECT 1 FROM entries WHERE before=contents.hash OR after=contents.hash);
             END;",
        )?;
    }

    // Reopen through History::open to trigger schema migration to v2.
    let mut h = History::open(&db_path)?;
    assert_eq!(
        h.0.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        SCHEMA_VERSION
    );

    let e1 = h.prepare("docs/a.md", Source::Save, b"old", b"important draft")?;
    h.finish(e1)?;

    // Create pinned checkpoint reusing the exact same content blob as e1.after.
    let pinned_cp = h.create_checkpoint(&CheckpointInput {
        name: "milestone-1",
        note: "保护版本",
        source: "user",
        pinned: true,
        files: vec![CheckpointFileInput {
            path: "docs/a.md",
            content: b"important draft",
        }],
    })?;
    // Duplicate name rejected.
    assert!(
        h.create_checkpoint(&CheckpointInput {
            name: "milestone-1",
            note: "",
            source: "user",
            pinned: false,
            files: vec![CheckpointFileInput {
                path: "docs/a.md",
                content: b"other",
            }],
        })
        .is_err()
    );
    // Unpinned checkpoint with distinct content.
    let unpinned_cp = h.create_checkpoint(&CheckpointInput {
        name: "temp-cp",
        note: "临时",
        source: "agent",
        pinned: false,
        files: vec![CheckpointFileInput {
            path: "docs/a.md",
            content: b"disposable draft",
        }],
    })?;

    // Updating a checkpoint renames/updates note & pin while guarding duplicate names.
    let renamed = h.update_checkpoint(pinned_cp.id, "milestone-1-renamed", "已更新说明", true)?;
    assert_eq!(renamed.name, "milestone-1-renamed");
    assert_eq!(renamed.note, "已更新说明");
    assert!(h.update_checkpoint(pinned_cp.id, "temp-cp", "", true).is_err());

    // Folder rename relocates both entries and checkpoint_files.
    h.relocate(&[("docs".into(), "archive".into())], true)?;
    let relocated = h.checkpoint("milestone-1-renamed")?.expect("checkpoint exists");
    assert_eq!(relocated.files[0].path, "archive/a.md");
    assert_eq!(h.list_checkpoints(Some("archive/a.md"), 10, None)?.items.len(), 2);

    // Aggressive pruning (limit = 0): deletes batches and unpinned checkpoints, NEVER pinned checkpoints,
    // and never hits a foreign-key violation on shared content blobs.
    History::prune(&h.0, i64::MAX / 2, 0)?;
    assert!(h.entries("archive/a.md")?.is_empty());
    assert!(h.checkpoint(&unpinned_cp.name)?.is_none());
    assert!(h.checkpoint(&renamed.name)?.is_some());
    assert_eq!(h.content(&pinned_cp.files[0].hash)?, b"important draft");

    // Unpinning and deleting releases the last content blob cleanly to 0 bytes.
    assert!(h.set_checkpoint_pinned(pinned_cp.id, false)?);
    assert!(h.delete_checkpoint(pinned_cp.id)?);
    assert_eq!(
        h.0.query_row("SELECT bytes FROM usage", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}
