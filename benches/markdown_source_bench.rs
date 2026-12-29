//! cargo run --locked --profile test --example markdown_source_bench
use markdown_editor::{BlockEditorModel, EditOrigin};
use std::time::Instant;

fn main() {
    let sample = include_str!("../docs/fixtures/markdown-source.md");
    let mut editor = BlockEditorModel::from_markdown(sample, Default::default()).unwrap();
    editor.insert_text("新", EditOrigin::Typing).unwrap();
    let saved = editor.source();
    assert_eq!(
        saved,
        format!("新{sample}"),
        "insertion changed unrelated Markdown"
    );
    assert!(editor.undo());
    assert_eq!(editor.source(), sample, "undo lost original Markdown");

    let long = "正文 [1] 与 __强调__\n\n".repeat(5000);
    let start = Instant::now();
    let mut editor = BlockEditorModel::from_markdown(&long, Default::default()).unwrap();
    let open = start.elapsed();
    let mut input = Vec::new();
    let mut snapshots = Vec::new();
    const INPUTS: usize = 101;
    let expected = format!("{}{long}", "字".repeat(INPUTS));
    let original_count = long.chars().filter(|c| !c.is_whitespace()).count();
    for i in 1..=INPUTS {
        let start = Instant::now();
        editor.insert_text("字", EditOrigin::Typing).unwrap();
        input.push(start.elapsed());
        let start = Instant::now();
        let snapshot = std::hint::black_box(editor.source_snapshot());
        snapshots.push(start.elapsed());
        // A stale intermediate revision can escape to autosave even if the last one is correct.
        let current = &expected[(INPUTS - i) * "字".len()..];
        assert!(
            snapshot.text().as_str() == current,
            "stale or damaged snapshot after input {i}"
        );
        assert_eq!(
            snapshot.nonspace_chars(),
            original_count + i,
            "character count after input {i}"
        );
    }
    assert!(editor.source() == expected, "long document source diverged");
    println!(
        "Markdown checks passed: insertion, undo, long document source, snapshot and character count"
    );
    println!("open {open:?}, first snapshot {:?}", snapshots[0]);
    input.sort();
    snapshots.sort();
    println!(
        "input p50 {:?} p95 {:?}, snapshot p50 {:?} p95 {:?}",
        input[50], input[95], snapshots[50], snapshots[95]
    );
}
