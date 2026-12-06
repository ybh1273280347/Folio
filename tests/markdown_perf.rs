//! Release performance benchmark for `gpui-kit-markdown-editor` and Folio's
//! Markdown editing pipeline on realistic large documents (2,000+ blocks).
//!
//! Run with:
//! `cargo test --release --locked --test markdown_perf -- --nocapture`

use std::time::{Duration, Instant};

use comrak::{Arena, Options, nodes::NodeValue, parse_document};
use gpui_kit::base::text::MarkdownExtensions;
use markdown_editor::{BlockEditorModel, BlockKind, BlockPosition, BlockSelection, EditOrigin};

fn build_large_markdown(sections: usize) -> String {
    let mut doc = String::with_capacity(sections * 1024);
    doc.push_str("---\ntitle: Performance Benchmark Document\ntags:\n  - benchmark\n  - markdown\nstatus: draft\n---\n\n");
    for s in 0..sections {
        doc.push_str(&format!("## Section {s}: Performance & Architecture Notes\n\n"));
        doc.push_str(&format!(
            "Paragraph {s}.1 with **bold text**, *italic emphasis*, `inline_code_{s}`, and a [reference link](notes/section-{s}.md) plus inline math $x_{s} + y_{s} = z_{s}$.\n\n"
        ));
        doc.push_str(&format!(
            "Paragraph {s}.2 discusses incremental layout, caching invariants, and long-document responsiveness when editing deep inside a multi-thousand-block Markdown manuscript.\n\n"
        ));
        doc.push_str(&format!(
            "- Bullet item {s}.a with **bold** and `code`\n- Bullet item {s}.b with *emphasis*\n- [x] Completed task {s}\n- [ ] Pending task {s}\n\n"
        ));
        doc.push_str(&format!(
            "1. Ordered step {s}.1 explaining the first phase\n2. Ordered step {s}.2 explaining the second phase\n3. Ordered step {s}.3 explaining the third phase\n\n"
        ));
        if s % 5 == 0 {
            doc.push_str(&format!(
                "```rust\nfn section_{s}(x: usize) -> usize {{\n    x.wrapping_mul(31).wrapping_add({s})\n}}\n```\n\n"
            ));
        }
        if s % 10 == 0 {
            doc.push_str(&format!(
                "| Metric | Value {s} | Notes |\n| :--- | :---: | ---: |\n| Latency | {s}us | ok |\n| Throughput | {}op/s | steady |\n\n",
                s * 100
            ));
        }
        if s % 8 == 0 {
            doc.push_str(&format!(
                "> [!NOTE]+ Callout {s}\n> Nested note body for section {s} with **formatted** details.\n\n"
            ));
        }
        if s % 15 == 0 {
            doc.push_str("---\n\n");
        }
    }
    doc
}

fn nonspace_char_count(text: &str) -> usize {
    text.chars().filter(|ch| !ch.is_whitespace()).count()
}

fn comrak_outline(text: &str) -> usize {
    let body = markdown_editor::split_frontmatter(text).map_or(text, |h| h.body);
    let arena = Arena::new();
    let root = parse_document(&arena, body, &Options::default());
    root.descendants()
        .filter(|node| matches!(node.data.borrow().value, NodeValue::Heading(_)))
        .count()
}

fn fmt_us(d: Duration) -> String {
    let us = d.as_secs_f64() * 1_000_000.0;
    if us >= 1000.0 {
        format!("{:.2} ms", us / 1000.0)
    } else {
        format!("{:.1} us", us)
    }
}

#[test]
fn markdown_large_doc_perf_bench() {
    let source = build_large_markdown(300);
    let bytes = source.len();

    // 1. Cold import (from_markdown)
    let t0 = Instant::now();
    let mut model = BlockEditorModel::from_markdown(&source, MarkdownExtensions::default())
        .expect("benchmark doc parses");
    let import_time = t0.elapsed();

    let top_blocks = model.document().root().children().count();
    let leaf_count = model.document().leaves().count();

    // Place caret in the middle of the document (ordinary paragraph)
    let mid_leaf = model
        .document()
        .leaves()
        .skip(leaf_count / 2)
        .find(|b| matches!(b.kind(), BlockKind::Paragraph))
        .expect("middle paragraph")
        .id();
    let mid_len = model.document().block(mid_leaf).unwrap().text().unwrap().len();
    model
        .set_selection(BlockSelection::caret(BlockPosition::new(mid_leaf, mid_len)))
        .unwrap();

    // 2. Model-only single keystroke (200 iterations)
    let iters = 200usize;
    let t1 = Instant::now();
    for _ in 0..iters {
        model.insert_text("a", EditOrigin::Typing).unwrap();
    }
    let model_keystroke_avg = t1.elapsed() / iters as u32;

    // 3. Serialization (`source_snapshot()` / `source()`) after single edit (50 iterations)
    let ser_iters = 50usize;
    let mut ser_total = Duration::ZERO;
    for _ in 0..ser_iters {
        model.insert_text("b", EditOrigin::Typing).unwrap();
        let ts = Instant::now();
        let snap = model.source_snapshot();
        ser_total += ts.elapsed();
        assert!(snap.text().len() > bytes);
    }
    let serialize_avg = ser_total / ser_iters as u32;

    // 4a. Legacy Folio host keystroke work (model.insert_text + source + char_count + comrak outline + mermaid scan)
    let host_iters = 10usize;
    let mut host_total = Duration::ZERO;
    for _ in 0..host_iters {
        let th = Instant::now();
        model.insert_text("c", EditOrigin::Typing).unwrap();
        let text = model.source();
        let _chars = nonspace_char_count(&text);
        let _headings = comrak_outline(&text);
        let _mermaids: Vec<_> = model
            .document()
            .leaves()
            .filter(|b| b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("mermaid")))
            .map(|b| b.id())
            .collect();
        host_total += th.elapsed();
    }
    let legacy_host_keystroke_avg = host_total / host_iters as u32;

    // 4b. Optimized Folio host keystroke work (Stage 5 O(1) gated path: insert_text + structure_revision + caret kind)
    let opt_host_iters = 200usize;
    let mut last_struct_rev = model.structure_revision();
    let t_opt = Instant::now();
    for _ in 0..opt_host_iters {
        model.insert_text("d", EditOrigin::Typing).unwrap();
        let struct_rev = model.structure_revision();
        let caret_kind = model.block_kind_at_caret();
        let structure_changed = struct_rev != last_struct_rev;
        last_struct_rev = struct_rev;
        if structure_changed || matches!(caret_kind, Some(BlockKind::CodeBlock)) {
            let _mermaids: Vec<_> = model
                .document()
                .leaves()
                .filter(|b| b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("mermaid")))
                .map(|b| b.id())
                .collect();
        }
        if structure_changed || matches!(caret_kind, Some(BlockKind::Heading { .. })) {
            let _ = model.document().leaves().count();
        }
    }
    let optimized_host_keystroke_avg = t_opt.elapsed() / opt_host_iters as u32;

    // 5. Undo + Redo round-trip (50 iterations)
    model.break_coalescing();
    model.insert_text("z", EditOrigin::Typing).unwrap();
    let ur_iters = 50usize;
    let tu = Instant::now();
    for _ in 0..ur_iters {
        assert!(model.undo());
        assert!(model.redo());
    }
    let undo_redo_time = tu.elapsed() / ur_iters as u32;

    // 6. Correctness check: incremental cached `source()` round-trips identically to fresh parse+serialize
    let cached_source = model.source();
    let reparsed = BlockEditorModel::from_markdown(&cached_source, MarkdownExtensions::default())
        .expect("cached serialized source reparses cleanly");
    assert_eq!(reparsed.source(), cached_source);

    eprintln!("=== Markdown Perf Benchmark ({} build) ===", if cfg!(debug_assertions) { "DEBUG" } else { "RELEASE" });
    eprintln!("Doc: {} bytes, {} top blocks, {} leaves", bytes, top_blocks, leaf_count);
    eprintln!("1. Cold import (from_markdown)           : {}", fmt_us(import_time));
    eprintln!("2. Model keystroke (insert_text avg)     : {}", fmt_us(model_keystroke_avg));
    eprintln!("3. Serialize after 1 edit (snapshot avg) : {}", fmt_us(serialize_avg));
    eprintln!("4a. Legacy host keystroke (full pipe)    : {}", fmt_us(legacy_host_keystroke_avg));
    eprintln!("4b. Optimized host keystroke (O(1) pipe) : {}", fmt_us(optimized_host_keystroke_avg));
    eprintln!("5. Undo + Redo (1 step avg)              : {}", fmt_us(undo_redo_time));
}
