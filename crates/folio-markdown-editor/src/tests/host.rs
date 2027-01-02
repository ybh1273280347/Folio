//! Data-integrity and host-trust-boundary coverage; no GPUI platform services.
use super::*;

#[test]
fn cumulative_native_ranges_preserve_surroundings_and_undo() {
    let mut editor = model("before 雪 after");
    select(&mut editor, 0, 0..10); // Insert at head, never replace the selection.
    let mut range = editor.capture_caret().unwrap();
    editor.replace_captured(&mut range, "one").unwrap();
    editor.replace_captured(&mut range, "two\nthree🦀").unwrap();
    editor.replace_captured(&mut range, "final").unwrap();
    assert_eq!(editor.source(), "before 雪final after");
    assert!(editor.undo());
    assert_eq!(editor.source(), "before 雪two\n\nthree🦀 after");
    assert!(editor.redo());
    assert_eq!(editor.source(), "before 雪final after");
    assert_invariants(&editor);
}

#[test]
fn captures_reject_other_owners_navigation_loads_edits_and_undo() {
    let mut editor = model("draft");
    editor.select_end().unwrap();
    let capture = editor.capture_caret().unwrap();
    let mut other = model("draft");
    assert_eq!(
        other.replace_captured(&mut capture.clone(), "bad"),
        Err(CapturedRangeError::Stale)
    );
    caret_in(&mut editor, 0, 0);
    editor.select_end().unwrap(); // Returning to the same caret is still navigation.
    assert_eq!(
        editor.replace_captured(&mut capture.clone(), "bad"),
        Err(CapturedRangeError::Stale)
    );
    let capture = editor.capture_caret().unwrap();
    editor.invalidate_captures(); // External session/window changed, text stayed equal.
    assert!(!editor.is_capture_current(&capture));
    let capture = editor.capture_caret().unwrap();
    editor.set_source("draft").unwrap();
    assert!(!editor.is_capture_current(&capture));
    editor.select_end().unwrap();
    let mut capture = editor.capture_caret().unwrap();
    editor.replace_captured(&mut capture, " voice").unwrap();
    editor.insert_text("human", EditOrigin::Typing).unwrap();
    assert_eq!(
        editor.replace_captured(&mut capture, "bad"),
        Err(CapturedRangeError::Stale)
    );
    assert!(editor.undo());
    assert!(!editor.is_capture_current(&capture));
    assert_eq!(editor.source(), "draft voice");
}

#[test]
fn completion_edits_leaf_ranges_not_escaped_source_offsets() {
    let mut editor = model("**prefix** !query");
    editor.select_end().unwrap();
    assert_eq!(editor.caret_prefix(), Some("prefix !query"));
    let mut capture = editor.capture_suffix("!query".len()).unwrap();
    editor.replace_captured(&mut capture, "@accepted ").unwrap();
    assert_eq!(editor.caret_prefix(), Some("prefix @accepted "));
    assert_eq!(editor.source(), "**prefix** @accepted ");
    assert!(editor.undo());
    assert_eq!(editor.source(), "**prefix** !query");
}

#[test]
fn replace_captured_with_link_inserts_link_clears_stored_link_and_undoes_in_one_step() {
    let mut editor = model("参考 [[引导");
    editor.select_end().unwrap();
    let mut capture = editor.capture_suffix("[[引导".len()).unwrap();
    editor
        .replace_captured_with_link(&mut capture, "引导", "../docs/guide.md")
        .unwrap();
    assert_eq!(editor.source(), "参考 [引导](../docs/guide.md)");
    editor.insert_text(" 后续", EditOrigin::Typing).unwrap();
    assert_eq!(editor.source(), "参考 [引导](../docs/guide.md) 后续");
    assert!(editor.undo());
    assert_eq!(editor.source(), "参考 [引导](../docs/guide.md)");
    assert!(editor.undo());
    assert_eq!(editor.caret_prefix(), Some("参考 [[引导"));
    assert_invariants(&editor);
}

#[test]
fn replace_captured_with_markdown_embeds_image_and_undoes_in_one_step() {
    let mut editor = model("![[arch");
    editor.select_end().unwrap();
    let mut capture = editor.capture_suffix("![[arch".len()).unwrap();
    editor
        .replace_captured_with_markdown(&mut capture, "![arch](../assets/arch.png)")
        .unwrap();
    assert_eq!(editor.source().trim(), "![arch](../assets/arch.png)");
    assert!(
        editor
            .document()
            .leaves()
            .any(|leaf| leaf.kind == BlockKind::Image),
        "expected rendered image block, got: {}",
        editor.source()
    );
    assert!(editor.undo());
    assert_eq!(editor.caret_prefix(), Some("![[arch"));
    assert_invariants(&editor);
}

#[test]
fn edit_link_span_updates_text_url_and_unlinks_in_single_undo_steps() {
    let mut editor = model("查看 [旧名称](https://old.example.com) 文档");
    let block = editor.document().leaves().next().unwrap().id();
    let start = "查看 ".len();
    let end = start + "旧名称".len();

    assert!(editor.edit_link_span(
        block,
        start..end,
        Some("新名称"),
        Some("https://new.example.com/path"),
    ));
    assert_eq!(
        editor.source(),
        "查看 [新名称](https://new.example.com/path) 文档"
    );

    // Unlink while keeping the updated text.
    let new_end = start + "新名称".len();
    assert!(editor.edit_link_span(block, start..new_end, None, None));
    assert_eq!(editor.source(), "查看 新名称 文档");

    // One undo restores the edited link; a second undo restores the original link.
    assert!(editor.undo());
    assert_eq!(
        editor.source(),
        "查看 [新名称](https://new.example.com/path) 文档"
    );
    assert!(editor.undo());
    assert_eq!(
        editor.source(),
        "查看 [旧名称](https://old.example.com) 文档"
    );
    assert_invariants(&editor);
}

#[test]
fn long_nested_source_is_shared_per_revision_not_per_selection() {
    let source = (0..1500)
        .map(|ix| format!("- **item {ix}**\n  - nested `code`\n"))
        .collect::<String>();
    let mut editor = model(&source);
    let start = std::time::Instant::now();
    let first = editor.source_snapshot();
    let first_elapsed = start.elapsed();
    let start = std::time::Instant::now();
    for _ in 0..500 {
        assert_eq!(
            editor.source_snapshot().text().as_ptr(),
            first.text().as_ptr()
        );
    }
    let repeated_elapsed = start.elapsed();
    editor.select_end().unwrap();
    assert_eq!(
        editor.source_snapshot().text().as_ptr(),
        first.text().as_ptr()
    );
    editor.insert_text(" changed", EditOrigin::Typing).unwrap();
    let next = editor.source_snapshot();
    assert_ne!(next.revision(), first.revision());
    assert!(next.text().ends_with("changed"));
    eprintln!(
        "nested source: {} input bytes, {} exported bytes; first {:?}, 500 shared snapshots {:?}",
        source.len(),
        first.text().len(),
        first_elapsed,
        repeated_elapsed
    );
    // The second hot reader is a large single code leaf, not an app cache.
    let mut code = model(&format!("```rs\n{source}\n```"));
    code.select_end().unwrap();
    let cold = std::time::Instant::now();
    let prefix = code.caret_prefix_snapshot().unwrap();
    let cold_time = cold.elapsed();
    let warm = std::time::Instant::now();
    for _ in 0..500 {
        assert_eq!(
            code.caret_prefix_snapshot().unwrap().as_ptr(),
            prefix.as_ptr()
        );
    }
    let warm_time = warm.elapsed();
    caret_in(&mut code, 0, 1);
    assert_eq!(code.caret_prefix_snapshot().as_deref(), Some("-"));
    code.insert_text("new", EditOrigin::Typing).unwrap();
    assert_eq!(code.caret_prefix_snapshot().as_deref(), Some("-new"));
    eprintln!(
        "code prefix: {} bytes; first {:?}, 500 shared reads {:?}",
        prefix.len(),
        cold_time,
        warm_time
    );
}
