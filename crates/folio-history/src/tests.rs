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
