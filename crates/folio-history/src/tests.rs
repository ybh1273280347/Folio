use super::*;

#[test]
fn separate_windows_serialize_only_writes_to_the_same_space() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("space.sqlite3");
    let writer = lock_writer(&db)?;
    let other = lock_writer(&dir.path().join("other.sqlite3"))?;
    let contender = fs::File::options().read(true).write(true)
        .open(db.with_added_extension("lock"))?;
    assert!(matches!(contender.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
    drop(writer);
    contender.try_lock()?;
    drop(other);
    Ok(())
}

#[test]
fn active_turn_survives_both_prune_limits_between_tools() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("history.sqlite3");
    let mut db = History::open(&database)?;
    let turn = Turn { database: &database, session: "s", entry: "active", supports: |_| true };
    let lease = Activity::turn(&database, turn.session, turn.entry).hold()?;
    let first = db.prepare_agent(&turn, "a", Some(b"old"), b"mid")?;
    db.finish(first)?;
    let idle = db.prepare_agent(&Turn { entry: "idle", ..turn }, "b", None, b"idle")?;
    db.finish(idle)?;
    let child = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", "tests::prune_from_another_window", "--ignored"])
        .env("FOLIO_TEST_HISTORY_DB", &database)
        .output()?;
    assert!(child.status.success(), "{child:?}");
    assert!(db.segments("s", "idle")?.is_empty());
    assert!(!Activity::turn(&database, "s", "exited").active()?);
    let second = db.prepare_agent(&turn, "a", Some(b"mid"), b"new")?;
    db.finish(second)?;
    let segments = db.segments("s", "active")?;
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].before, Some(sha256_hex(b"old")));
    assert_eq!(segments[0].after, sha256_hex(b"new"));
    drop(lease);
    History::prune(&db.conn, unix_now()? + MONTH, LIMIT)?;
    assert!(db.segments("s", "active")?.is_empty());
    Ok(())
}

#[test]
#[ignore = "child process of active_turn_survives_both_prune_limits_between_tools"]
fn prune_from_another_window() -> Result<()> {
    let database = std::path::PathBuf::from(std::env::var_os("FOLIO_TEST_HISTORY_DB").unwrap());
    let other = History::open(&database)?;
    History::prune(&other.conn, unix_now()?, 0)?;
    assert_eq!(other.segments("s", "active")?.len(), 1);
    History::prune(&other.conn, unix_now()? + MONTH, LIMIT)?;
    assert_eq!(other.segments("s", "active")?.len(), 1);
    // Simulate process termination without running the lease destructor.
    let exiting = Activity::turn(&database, "s", "exited");
    std::mem::forget(exiting.hold()?);
    assert!(exiting.active()?);
    Ok(())
}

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
fn turn_snapshot_keeps_content_available_across_concurrent_pruning() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("history.db");
    let mut writer = History::open(&database)?;
    let turn = Turn { database: &database, session: "s", entry: "t", supports: |_| true };
    let id = writer.prepare_agent(&turn, "a.md", None, b"created")?;
    writer.finish(id)?;
    let reader = History::open(&database)?;
    reader.read_snapshot(|db| {
        let segments = db.session_segments("s")?;
        assert!(History::prune(&writer.conn, i64::MAX, LIMIT)?);
        assert_eq!(db.content_text(&segments["t"][0].after)?, "created");
        Ok(())
    })?;
    assert!(reader.segments("s", "t")?.is_empty());
    Ok(())
}

#[test]
fn session_segments_groups_turns_skips_net_zero_and_matches_single_turn_query() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let database = dir.path().join("history.db");
    let mut db = History::open(&database)?;

    // Turn t1: consecutive edits on a.md + newly created b.md
    let t1 = Turn { database: &database, session: "s1", entry: "t1", supports: |_| true };
    let id = db.prepare_agent(&t1, "notes/a.md", Some(b"v1\n"), b"v2\n")?;
    db.finish(id)?;
    let id = db.prepare_agent(&t1, "notes/a.md", Some(b"v2\n"), b"v3\n")?;
    db.finish(id)?;
    let id = db.prepare_agent(&t1, "notes/b.md", None, b"hello\n")?;
    db.finish(id)?;

    // Turn t2: net-zero edit (x -> y -> x) must be omitted
    let t2 = Turn { database: &database, session: "s1", entry: "t2", supports: |_| true };
    let id = db.prepare_agent(&t2, "notes/c.md", Some(b"same\n"), b"temp\n")?;
    db.finish(id)?;
    let id = db.prepare_agent(&t2, "notes/c.md", Some(b"temp\n"), b"same\n")?;
    db.finish(id)?;

    // Turn t3: interleaved manual write creates conflict segments
    let t3 = Turn { database: &database, session: "s1", entry: "t3", supports: |_| true };
    let id = db.prepare_agent(&t3, "notes/d.md", Some(b"d1\n"), b"d2\n")?;
    db.finish(id)?;
    db.observe("notes/d.md", b"d2\n", b"manual\n")?;
    let id = db.prepare_agent(&t3, "notes/d.md", Some(b"manual\n"), b"d3\n")?;
    db.finish(id)?;

    // Different session must stay isolated
    let other = Turn { database: &database, session: "s2", entry: "t1", supports: |_| true };
    let id = db.prepare_agent(&other, "notes/other.md", None, b"other\n")?;
    db.finish(id)?;

    let grouped = db.session_segments("s1")?;
    assert_eq!(grouped.len(), 2);
    assert!(!grouped.contains_key("t2"));
    assert_eq!(grouped["t1"], db.segments("s1", "t1")?);
    assert_eq!(grouped["t3"], db.segments("s1", "t3")?);
    assert_eq!(grouped["t1"].len(), 2);
    assert_eq!(grouped["t3"].len(), 2);
    assert!(grouped["t3"].iter().all(|s| s.conflict));
    assert!(db.session_segments("missing")?.is_empty());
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
    let corrupt_hash = hex_to_hash32(&saved.after).unwrap();
    h.conn.execute(
        "UPDATE contents SET data = ?1 WHERE hash = ?2",
        params![zstd::bulk::compress(b"bad", 1)?, corrupt_hash.as_slice()],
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
    h.conn.execute("UPDATE batches SET started = started - 300", [])?;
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
    History::prune(&h.conn, now + MONTH - 1, LIMIT)?;
    assert_eq!(h.entries("a")?.len(), 3);
    assert_eq!(h.content(&entries[3].after)?, b"c");
    let pending = h.prepare("other", Source::Save, b"f", b"g")?;
    History::prune(&h.conn, now, 0)?;
    assert!(h.entries("a")?.is_empty());
    assert_eq!(h.content(&entries[0].after)?, b"f");
    h.cancel(pending)?;
    assert_eq!(
        h.conn
            .query_row("SELECT bytes FROM usage", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn delta_compression_achieves_high_ratio_and_collects_cleanly() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("delta.sqlite3");
    let mut h = History::open(&db_path)?;

    // Build a realistic ~48 KiB multi-paragraph document with diverse content (not single-string repeat).
    let mut base = String::new();
    for i in 0..400 {
        base.push_str(&format!(
            "## 第 {i} 节：局部优化与差分压缩实验记录\n段落编号 {i}，随机种子值 {}，公式 $E_{i} = m c^2 + {}$。\n\n",
            i * 2654435761usize,
            i * 17 + 3
        ));
    }
    let raw_single = base.len();
    let mut prev = base.clone();
    let mut hashes = Vec::new();
    let versions = 60;
    for i in 0..versions {
        let next = format!("{prev}\n- 增量修改记录 #{i}: 本次仅追加一行新的笔记内容。");
        let id = h.prepare("notes/paper.md", Source::Save, prev.as_bytes(), next.as_bytes())?;
        h.finish(id)?;
        hashes.push((sha256_hex(next.as_bytes()), next.clone()));
        prev = next;
    }

    let (stored_bytes, delta_count, max_depth): (i64, i64, i64) = h.conn.query_row(
        "SELECT (SELECT bytes FROM usage),
                (SELECT COUNT(*) FROM contents WHERE encoding = 1),
                (SELECT COALESCE(MAX(depth), 0) FROM contents)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let standalone_single = zstd::bulk::compress(base.as_bytes(), 1)?.len();
    let naive_total = standalone_single * (versions + 1);
    assert!(delta_count >= 50, "expected most versions to be deltas, got {delta_count}");
    assert!(max_depth <= MAX_CHAIN_DEPTH_HARD);
    assert!(
        (stored_bytes as usize) * 8 < naive_total,
        "expected >8x storage compression: stored={stored_bytes} vs naive={naive_total} (raw_single={raw_single})"
    );

    // Every single version (including deep delta chain nodes and keyframes) reconstructs byte-identically.
    for (hash, expected) in &hashes {
        assert_eq!(h.content_text(hash)?, *expected);
    }

    // Auto-save merge on large documents must also collect intermediate delta blobs immediately.
    let auto_start = prev.clone();
    let auto_mid = format!("{auto_start}\n自动保存中间态");
    let auto_end = format!("{auto_mid}\n自动保存终态");
    let mid_hash = sha256_hex(auto_mid.as_bytes());
    let a1 = h.prepare("notes/paper.md", Source::Auto("tok"), auto_start.as_bytes(), auto_mid.as_bytes())?;
    h.finish(a1)?;
    let a2 = h.prepare("notes/paper.md", Source::Auto("tok"), auto_mid.as_bytes(), auto_end.as_bytes())?;
    h.finish(a2)?;
    assert!(h.content(&mid_hash).is_err(), "transient auto-save blob should be collected immediately");
    assert_eq!(h.content_text(&sha256_hex(auto_end.as_bytes()))?, auto_end);

    // Pin a checkpoint referencing a delta version, prune everything else, verify checkpoint survives
    // AND unpinning + deleting releases usage back to 0 cleanly (including ancestor delta bases).
    let target_ver = &hashes[15];
    let cp = h.create_checkpoint(&CheckpointInput {
        name: "delta-pin",
        note: "pinned delta",
        source: "user",
        pinned: true,
        files: vec![CheckpointFileInput {
            path: "notes/paper.md",
            content: target_ver.1.as_bytes(),
        }],
    })?;
    History::prune(&h.conn, i64::MAX / 2, 0)?;
    assert!(h.entries("notes/paper.md")?.is_empty());
    assert_eq!(h.content_text(&target_ver.0)?, target_ver.1);

    assert!(h.delete_checkpoint(cp.id)?);
    let remaining_bytes: i64 = h.conn.query_row("SELECT bytes FROM usage", [], |r| r.get(0))?;
    let remaining_rows: i64 = h.conn.query_row("SELECT COUNT(*) FROM contents", [], |r| r.get(0))?;
    assert_eq!(remaining_bytes, 0, "all delta chains and bases must be collected");
    assert_eq!(remaining_rows, 0);
    Ok(())
}

#[test]
fn agent_batch_commit_and_cancel_work_atomically() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("batch.sqlite3");
    let mut h = History::open(&db_path)?;
    let turn = Turn {
        database: &db_path,
        session: "s1",
        entry: "t1",
        supports: |_| true,
    };
    let ids = h.prepare_agent_batch(
        &turn,
        &[
            AgentWriteItem { path: "a.md", before: Some(b"a0"), after: b"a1" },
            AgentWriteItem { path: "b.md", before: None, after: b"b1" },
        ],
    )?;
    assert_eq!(ids.len(), 2);
    h.finish_batch(&ids)?;
    let segs = h.segments("s1", "t1")?;
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[0].path, "a.md");
    assert_eq!(segs[1].path, "b.md");
    assert!(segs[1].before.is_none());

    let cancel_ids = h.prepare_agent_batch(
        &turn,
        &[AgentWriteItem { path: "c.md", before: Some(b"c0"), after: b"c1" }],
    )?;
    h.cancel_batch(&cancel_ids)?;
    assert_eq!(h.segments("s1", "t1")?.len(), 2);
    Ok(())
}

#[test]
fn timeline_deduplicates_tracks_discontinuities_and_baseline() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut h = History::open(&dir.path().join("db"))?;
    let e1 = h.prepare("notes/a.md", Source::Save, b"v0", b"v1")?;
    h.finish(e1)?;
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

    assert_eq!(timeline[1].kind, RevisionKind::GapBefore);
    assert_eq!(timeline[1].hash, sha256_hex(b"v1_ext"));
    assert_eq!(timeline[1].prev_hash, Some(sha256_hex(b"v1")));
    let hits = h.search_text(&SearchScope::default(), "v1_ext", true, 1)?;
    assert_eq!(hits.matches.len(), 1);
    assert_eq!(hits.matches[0].hash, timeline[1].hash);

    assert_eq!(timeline[2].kind, RevisionKind::Snapshot);
    assert_eq!(timeline[2].hash, sha256_hex(b"v1"));
    assert_eq!(timeline[2].prev_hash, Some(sha256_hex(b"v0")));

    assert_eq!(timeline[3].kind, RevisionKind::Baseline);
    assert_eq!(timeline[3].hash, sha256_hex(b"v0"));
    assert!(timeline[3].prev_hash.is_none());

    // Verify streaming timeline_at matches full timeline at every offset.
    for (idx, expected) in timeline.iter().enumerate() {
        let streamed = h.timeline_at("notes/a.md", idx)?.expect("offset exists");
        assert_eq!(streamed, *expected, "mismatch at offset {idx}");
    }
    assert!(h.timeline_at("notes/a.md", timeline.len())?.is_none());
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

    let _pending = h.prepare("notes/pending.md", Source::Save, b"p0", b"p1")?;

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

    let turns = h.list_turns(Some("sess-1"), 10, None)?;
    assert_eq!(turns.items.len(), 1);
    assert_eq!(turns.items[0].turn, "turn-1");
    assert_eq!(turns.items[0].file_count, 2);

    let detail = h.batch_detail(turns.items[0].batch_id)?.expect("batch exists");
    assert_eq!(detail.entries.len(), 2);
    assert!(!detail.entries[0].created);
    assert!(detail.entries[1].created);
    assert_eq!(detail.entries[1].original_path.as_deref(), Some("notes/ch2.md"));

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
        "line 1\nlegacy theorem 中文基线\nline 3".as_bytes(),
        "line 1\nrevised intro\nline 3\nline 4".as_bytes(),
    )?;
    h.finish(e1)?;
    let e2 = h.prepare(
        "paper/intro.md",
        Source::Save,
        "line 1\nrevised intro\nline 3\nline 4".as_bytes(),
        "line 1\nfinal intro\nline 3\nline 4".as_bytes(),
    )?;
    h.finish(e2)?;

    let cp = h.create_checkpoint(&CheckpointInput {
        name: "v1-submit",
        note: "提交初稿",
        source: "user",
        pinned: true,
        files: vec![CheckpointFileInput {
            path: "paper/intro.md",
            content: "line 1\ncheckpoint special phrase\nline 3".as_bytes(),
        }],
    })?;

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

    // Test both even-length (8) and odd-length (7) hex prefixes via B-tree range seek.
    for len in [7usize, 8usize] {
        let short = &head1.hash[..len];
        let by_prefix = h.resolve_revision("paper/intro.md", RevisionRef::parse(short)?)?;
        assert_eq!(by_prefix.hash, head1.hash);
        assert_eq!(h.resolve_hash_prefix(short)?, head1.hash);
    }

    assert!(
        h.resolve_revision("paper/other.md", RevisionRef::Entry(e1))
            .is_err()
    );

    let slice = h.content_lines(&head.hash, 2, 3)?;
    assert_eq!(slice.total_lines, 4);
    assert_eq!(slice.start_line, 2);
    assert_eq!(slice.end_line, 3);
    assert_eq!(slice.text, "final intro\nline 3");
    assert!(slice.truncated);

    // Case-insensitive ASCII + pure CJK SIMD search paths.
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

    let cjk_hit = h.search_text(&SearchScope::default(), "中文基线", false, 10)?;
    assert_eq!(cjk_hit.matches.len(), 1);
    assert_eq!(cjk_hit.matches[0].line_number, 2);

    let cp_hit = h.search_text(&SearchScope::default(), "checkpoint special", true, 10)?;
    assert_eq!(cp_hit.matches.len(), 1);
    assert_eq!(cp_hit.matches[0].checkpoint.as_deref(), Some("v1-submit"));
    assert_eq!(cp_hit.matches[0].line_number, 2);

    // Single-query file_checkpoints parity.
    let fcps = h.file_checkpoints("paper/intro.md", 200)?;
    assert_eq!(fcps.len(), 1);
    assert_eq!(fcps[0].name, "v1-submit");
    assert_eq!(fcps[0].hash, cp.files[0].hash);
    Ok(())
}

#[test]
fn checkpoints_survive_pruning_relocate_and_reopen_cleanly() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("v3.sqlite3");

    let mut h = History::open(&db_path)?;
    assert_eq!(
        h.conn
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        SCHEMA_VERSION
    );
    assert_eq!(
        h.conn
            .query_row("PRAGMA auto_vacuum", [], |r| r.get::<_, i64>(0))?,
        2 // INCREMENTAL
    );

    let e1 = h.prepare("docs/a.md", Source::Save, b"old", b"important draft")?;
    h.finish(e1)?;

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

    let renamed = h.update_checkpoint(pinned_cp.id, "milestone-1-renamed", "已更新说明", true)?;
    assert_eq!(renamed.name, "milestone-1-renamed");
    assert_eq!(renamed.note, "已更新说明");
    assert!(h.update_checkpoint(pinned_cp.id, "temp-cp", "", true).is_err());

    // Folder rename relocates both entries and checkpoint_files via paths table.
    h.relocate(&[("docs".into(), "archive".into())], true)?;
    let relocated = h.checkpoint("milestone-1-renamed")?.expect("checkpoint exists");
    assert_eq!(relocated.files[0].path, "archive/a.md");
    assert_eq!(h.list_checkpoints(Some("archive/a.md"), 10, None)?.items.len(), 2);

    // Relocating onto a path that already has history merges cleanly without UNIQUE errors.
    let e2 = h.prepare("target/a.md", Source::Save, b"t0", b"t1")?;
    h.finish(e2)?;
    h.relocate(&[("archive/a.md".into(), "target/a.md".into())], false)?;
    assert_eq!(h.entries("target/a.md")?.len(), 2);
    assert_eq!(h.file_checkpoints("target/a.md", 10)?.len(), 2);

    History::prune(&h.conn, i64::MAX / 2, 0)?;
    assert!(h.entries("target/a.md")?.is_empty());
    assert!(h.checkpoint(&unpinned_cp.name)?.is_none());
    assert!(h.checkpoint(&renamed.name)?.is_some());
    assert_eq!(h.content(&pinned_cp.files[0].hash)?, b"important draft");

    assert!(h.set_checkpoint_pinned(pinned_cp.id, false)?);
    assert!(h.delete_checkpoint(pinned_cp.id)?);
    assert_eq!(
        h.conn
            .query_row("SELECT bytes FROM usage", [], |r| r.get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn pooled_history_reuses_connection_and_closes_cleanly() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("pooled.sqlite3");
    assert!(with_history_if_exists(&db_path, |db| db.entries("a.md"))?.is_none());

    with_history(&db_path, |db| {
        let id = db.prepare("a.md", Source::Save, b"v0", b"v1")?;
        db.finish(id)
    })?;

    let entries = with_history_if_exists(&db_path, |db| db.entries("a.md"))?.unwrap();
    assert_eq!(entries.len(), 1);
    close_pooled(&db_path);
    Ok(())
}
