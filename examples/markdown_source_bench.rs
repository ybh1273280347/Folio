//! cargo run --locked --profile test --example markdown_source_bench
use markdown_editor::{BlockEditorModel, EditOrigin};
use std::time::Instant;

fn main() {
    let sample = include_str!("../docs/fixtures/markdown-source.md");
    let mut editor = BlockEditorModel::from_markdown(sample, Default::default()).unwrap();
    editor.insert_text("新", EditOrigin::Typing).unwrap();
    let saved = editor.source();
    println!("one insertion preserved source = {}", saved == format!("新{sample}"));
    println!("{saved}");
    assert!(editor.undo());
    println!("undo restored source = {}", editor.source() == sample);

    let long = "正文 [1] 与 __强调__\n\n".repeat(5000);
    let start = Instant::now();
    let mut editor = BlockEditorModel::from_markdown(&long, Default::default()).unwrap();
    let open = start.elapsed();
    let mut input = Vec::new();
    let mut snapshots = Vec::new();
    for _ in 0..101 {
        let start = Instant::now();
        editor.insert_text("字", EditOrigin::Typing).unwrap();
        input.push(start.elapsed());
        let start = Instant::now();
        std::hint::black_box(editor.source_snapshot());
        snapshots.push(start.elapsed());
    }
    println!("open {open:?}, first snapshot {:?}", snapshots[0]);
    input.sort();
    snapshots.sort();
    println!("input p50 {:?} p95 {:?}, snapshot p50 {:?} p95 {:?}",
        input[50], input[95], snapshots[50], snapshots[95]);
}
