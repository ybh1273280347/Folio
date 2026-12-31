//! Run with:
//! cargo run --manifest-path crates/folio-history/Cargo.toml --target-dir target/history-core --release --example save_bench
use folio_history::{
    AgentWriteItem, History, SearchScope, Source, Turn, close_pooled, sha256_bytes, with_history,
};
use std::{fs, time::Instant};

fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("history.sqlite3");
    let path = dir.path().join("a.md");
    let body = "# 本地历史\r\n\r\n$x^2$\r\n<table><tr><td>内容</td></tr></table>\r\n".repeat(512);
    println!("=== 1. Save latency benchmark ({} bytes, synchronous microseconds) ===", body.len());
    for enabled in [false, true] {
        fs::write(&path, &body)?;
        let mut samples = Vec::new();
        for i in 0..31 {
            let text = format!("{body}{i}");
            let start = Instant::now();
            let writer = enabled.then(|| folio_history::lock_writer(&db)).transpose()?;
            let old = fs::read(&path)?;
            let before_hash = sha256_bytes(&old);
            let base = folio_history::hash32_to_hex(&before_hash);
            let after_hash = sha256_bytes(text.as_bytes());
            if enabled {
                with_history(&db, |history| {
                    history.reconcile("a.md", &base)?;
                    let id = history.prepare_hashed(
                        "a.md",
                        Source::Auto("auto"),
                        &old,
                        &before_hash,
                        text.as_bytes(),
                        &after_hash,
                    )?;
                    assert_eq!(fs::read(&path)?, old);
                    fs::write(&path, &text)?;
                    history.finish(id)
                })?;
            } else {
                fs::write(&path, &text)?;
            }
            std::hint::black_box(after_hash);
            drop(writer);
            samples.push(start.elapsed().as_micros());
        }
        let cold = samples.remove(0);
        samples.sort_unstable();
        println!(
            "history={enabled} first={cold} warm_p50={} warm_p95={}",
            samples[14], samples[28]
        );

        let mut batches = Vec::new();
        for run in 0..5 {
            let start = Instant::now();
            for i in 0..10 {
                let name = format!("{i}.txt");
                let target = dir.path().join(&name);
                let old = format!("{body}{run}");
                fs::write(&target, &old)?;
                let text = format!("{old}-{i}");
                let _writer = enabled.then(|| folio_history::lock_writer(&db)).transpose()?;
                let before = fs::read(&target)?;
                if enabled {
                    let bh = sha256_bytes(&before);
                    let ah = sha256_bytes(text.as_bytes());
                    with_history(&db, |history| {
                        let id = history.prepare_hashed(
                            &name,
                            Source::Save,
                            &before,
                            &bh,
                            text.as_bytes(),
                            &ah,
                        )?;
                        fs::write(&target, &text)?;
                        history.finish(id)
                    })?;
                } else {
                    fs::write(&target, &text)?;
                }
            }
            batches.push(start.elapsed().as_micros());
        }
        println!("10 sequential saves including setup {batches:?}");
    }

    // Batch agent commit (10 files in 1 prepare_agent_batch + 1 finish_batch).
    let turn = Turn {
        database: &db,
        session: "bench-sess",
        entry: "bench-turn",
        supports: |_| true,
    };
    let mut agent_batches = Vec::new();
    for run in 0..5 {
        let mut owned: Vec<(String, String, String)> = Vec::with_capacity(10);
        for i in 0..10 {
            let name = format!("agent_{i}.md");
            let old = format!("{body}run{run}");
            let new = format!("{old}\nagent edit {i}");
            owned.push((name, old, new));
        }
        let start = Instant::now();
        with_history(&db, |history| {
            let items: Vec<AgentWriteItem<'_>> = owned
                .iter()
                .map(|(name, old, new)| AgentWriteItem {
                    path: name.as_str(),
                    before: Some(old.as_bytes()),
                    after: new.as_bytes(),
                })
                .collect();
            let ids = history.prepare_agent_batch(&turn, &items)?;
            history.finish_batch(&ids)
        })?;
        agent_batches.push(start.elapsed().as_micros());
    }
    println!("10-file agent batch SQLite-only (prepare_batch + finish_batch) us: {agent_batches:?}");

    let mut lists = Vec::new();
    let mut previews = Vec::new();
    for _ in 0..31 {
        let start = Instant::now();
        let entries = with_history(&db, |h| h.entries("0.txt"))?;
        lists.push(start.elapsed().as_micros());
        let start = Instant::now();
        std::hint::black_box(with_history(&db, |h| h.content(&entries[0].before))?);
        previews.push(start.elapsed().as_micros());
    }
    println!("list first={} preview first={}", lists[0], previews[0]);
    lists.sort_unstable();
    previews.sort_unstable();
    close_pooled(&db);

    let conn = rusqlite::Connection::open(&db)?;
    let (live, free) = conn.query_row(
        "SELECT bytes, freelist_count*page_size FROM usage,pragma_freelist_count,pragma_page_size",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )?;
    println!(
        "list_p50={} preview_p50={} live={} free={} db={} wal={}",
        lists[15],
        previews[15],
        live,
        free,
        db.metadata()?.len(),
        db.with_extension("sqlite3-wal").exists()
    );

    // 2. Realistic 100 KiB Markdown x 60 incremental edits: DB compression & search benchmark.
    println!("\n=== 2. Realistic 100 KiB x 60 edits storage & search benchmark ===");
    let delta_db = dir.path().join("delta_bench.sqlite3");
    let mut doc = String::new();
    for i in 0usize..900 {
        doc.push_str(&format!(
            "## Section {i}: 本地历史增量压缩与检索性能分析\nParagraph {i} with unique value {} and LaTeX $f_{i}(x) = x^2 + {}$。\n\n",
            i.wrapping_mul(2654435761usize),
            i * 31 + 7
        ));
    }
    let raw_doc_bytes = doc.len();
    let naive_single_zstd1 = zstd::bulk::compress(doc.as_bytes(), 1)?.len();
    let naive_60_bytes = naive_single_zstd1 * 61;

    let mut prev = doc;
    let mut write_us = Vec::with_capacity(60);
    let mut history = History::open(&delta_db)?;
    for i in 0..60 {
        let next = format!("{prev}\n- Revision {i}: 追加中文笔记与 Theorem_{i} 说明。");
        let bh = sha256_bytes(prev.as_bytes());
        let ah = sha256_bytes(next.as_bytes());
        let t0 = Instant::now();
        let id = history.prepare_hashed(
            "paper/chapter1.md",
            Source::Save,
            prev.as_bytes(),
            &bh,
            next.as_bytes(),
            &ah,
        )?;
        history.finish(id)?;
        write_us.push(t0.elapsed().as_micros());
        prev = next;
    }
    write_us.sort_unstable();

    // Benchmark random read (strict SHA-256 verified) + search across all 61 snapshots.
    let timeline = history.timeline("paper/chapter1.md")?;
    let mut read_us = Vec::new();
    for rev in &timeline {
        let t0 = Instant::now();
        let bytes = history.content(&rev.hash)?;
        std::hint::black_box(bytes.len());
        read_us.push(t0.elapsed().as_micros());
    }
    read_us.sort_unstable();

    let scope = SearchScope {
        path: Some("paper/chapter1.md".into()),
        ..SearchScope::default()
    };
    let t0 = Instant::now();
    let res_ascii = history.search_text(&scope, "theorem_12", false, 50)?;
    let search_ascii_us = t0.elapsed().as_micros();
    let t0 = Instant::now();
    let res_cjk = history.search_text(&scope, "增量压缩与检索", false, 50)?;
    let search_cjk_us = t0.elapsed().as_micros();
    drop(history);

    let conn = rusqlite::Connection::open(&delta_db)?;
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    let live_bytes: i64 = conn.query_row("SELECT bytes FROM usage", [], |r| r.get(0))?;
    drop(conn);
    let db_file_bytes = delta_db.metadata()?.len();
    println!(
        "doc_raw={raw_doc_bytes} B | naive_zstd1_61={naive_60_bytes} B | v3_live={live_bytes} B ({:.1}x) | v3_db_file={db_file_bytes} B ({:.1}x)",
        naive_60_bytes as f64 / live_bytes as f64,
        naive_60_bytes as f64 / db_file_bytes as f64,
    );
    println!(
        "write_p50={} us write_p95={} us | verified_read_p50={} us read_p95={} us",
        write_us[30],
        write_us[57],
        read_us[read_us.len() / 2],
        read_us[read_us.len() * 95 / 100],
    );
    println!(
        "search_ascii_ci={} us (hits={}) | search_cjk={} us (hits={})",
        search_ascii_us,
        res_ascii.matches.len(),
        search_cjk_us,
        res_cjk.matches.len(),
    );
    Ok(())
}
