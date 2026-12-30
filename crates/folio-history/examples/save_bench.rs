//! Run with cargo run --release --manifest-path crates/folio-history/Cargo.toml --example save_bench
use folio_history::{History, Source, sha256_hex};
use std::{fs, time::Instant};

fn main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("history.sqlite3");
    let path = dir.path().join("a.md");
    let body = "# 本地历史\r\n\r\n$x^2$\r\n<table><tr><td>内容</td></tr></table>\r\n".repeat(512);
    println!("{} bytes, synchronous microseconds", body.len());
    for enabled in [false, true] {
        fs::write(&path, &body)?;
        let mut samples = Vec::new();
        for i in 0..31 {
            let text = format!("{body}{i}");
            let start = Instant::now();
            let old = fs::read(&path)?;
            let base = sha256_hex(&old);
            if enabled {
                let mut history = History::open(&db)?;
                history.reconcile("a.md", &base)?;
                let id = history.prepare("a.md", Source::Auto("auto"), &old, text.as_bytes())?;
                assert_eq!(sha256_hex(&fs::read(&path)?), base);
                fs::write(&path, &text)?;
                history.finish(id)?;
            } else {
                fs::write(&path, &text)?;
            }
            std::hint::black_box(sha256_hex(text.as_bytes()));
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
                let before = fs::read(&target)?;
                if enabled {
                    let mut history = History::open(&db)?;
                    let id = history.prepare(&name, Source::Save, &before, text.as_bytes())?;
                    fs::write(target, text)?;
                    history.finish(id)?;
                } else {
                    fs::write(target, text)?;
                }
            }
            batches.push(start.elapsed().as_micros());
        }
        println!("10 sequential writes including setup {batches:?}");
    }
    let history = History::open(&db)?;
    let mut lists = Vec::new();
    let mut previews = Vec::new();
    for _ in 0..31 {
        let start = Instant::now();
        let entries = history.entries("0.txt")?;
        lists.push(start.elapsed().as_micros());
        let start = Instant::now();
        std::hint::black_box(history.content(&entries[0].before)?);
        previews.push(start.elapsed().as_micros());
    }
    println!("list first={} preview first={}", lists[0], previews[0]);
    lists.sort_unstable();
    previews.sort_unstable();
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
    Ok(())
}
