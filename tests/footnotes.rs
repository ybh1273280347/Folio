//! Tests for WYSIWYG footnote recognition on paste and out-of-order input.
use gpui_kit::base::text::MarkdownExtensions;
use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};

fn model(source: &str) -> BlockEditorModel {
    BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap()
}

#[test]
fn typed_footnote_recognizes_out_of_order_completion() {
    // Case 1: typed `[` before `^note]`
    let mut m = model("prefix [^note] suffix");
    let block = m.document().leaves().next().unwrap().id();
    let after_open = "prefix [".len();
    m.set_selection(BlockSelection::caret(BlockPosition::new(block, after_open)))
        .unwrap();
    assert!(m.apply_typed_footnote().unwrap());
    assert_eq!(m.footnote_number("note"), Some(1));
    assert!(m.source().contains("prefix [^note] suffix"));
    assert!(m.source().contains("[^note]:"));

    // Case 2: typed `^` between `[` and `中文]`
    let mut m = model("前文[^中文]后文");
    let block = m.document().leaves().next().unwrap().id();
    let after_caret = "前文[^".len();
    m.set_selection(BlockSelection::caret(BlockPosition::new(block, after_caret)))
        .unwrap();
    assert!(m.apply_typed_footnote().unwrap());
    assert_eq!(m.footnote_number("中文"), Some(1));
    assert!(m.source().contains("[^中文]:"));

    // Case 3: typed `]` at the end of `[^tail]`
    let mut m = model("tail [^tail]");
    let block = m.document().leaves().next().unwrap().id();
    let end = "tail [^tail]".len();
    m.set_selection(BlockSelection::caret(BlockPosition::new(block, end)))
        .unwrap();
    assert!(m.apply_typed_footnote().unwrap());
    assert_eq!(m.footnote_number("tail"), Some(1));
    assert!(m.source().contains("[^tail]:"));
}

#[test]
fn pasted_footnotes_convert_multiple_refs_and_skip_inline_code() {
    let mut m = model("正文[^任意文字]与`[^code]`和[^SecondRef]");
    let block = m.document().leaves().next().unwrap().id();
    assert!(
        m.apply_footnote_rules_in_blocks(&[block], EditOrigin::Paste)
            .unwrap()
    );
    assert_eq!(m.footnote_number("任意文字"), Some(1));
    assert_eq!(m.footnote_number("SecondRef"), Some(2));
    assert_eq!(m.footnote_number("code"), None);
    let source = m.source();
    assert!(source.contains("`[^code]`"));
    assert!(source.contains("[^任意文字]:"));
    assert!(source.contains("[^SecondRef]:"));
}

#[test]
fn escaped_footnote_brackets_do_not_trigger_display_math() {
    let raw = "正文 \\[^xxx\\] 与 \\[^中文\\]: 说明";
    assert_eq!(markdown_editor::normalize_math(raw), raw);
    assert_eq!(markdown_editor::normalize_math("\\[x = 1\\]"), "$$\nx = 1\n$$");

    let m = model("正文 \\[^xxx\\] 尾巴");
    assert_eq!(m.footnote_number("xxx"), None);
    let leaf = m.document().leaves().next().unwrap();
    assert_eq!(leaf.text(), Some("正文 [^xxx] 尾巴"));
    assert!(!m.source().contains("$$"));
}
