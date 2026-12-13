//! Tests for two-way external text insertion in the Markdown block model:
//! - Inside/at-tail of an existing block inserts literal plain text.
//! - Between blocks (or in a blank doc) parses Markdown blocks at the gap.
use gpui_kit::base::text::MarkdownExtensions;
use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};

fn model(source: &str) -> BlockEditorModel {
    BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap()
}

#[test]
fn inline_drop_inserts_literal_plain_text_and_undoes() {
    let mut m = model("hello world\n\nsecond");
    let first_id = m.document().leaves().next().unwrap().id();
    m.set_selection(BlockSelection::caret(BlockPosition::new(first_id, 11)))
        .unwrap();
    m.insert_text(" # literal", EditOrigin::Paste).unwrap();
    assert_eq!(m.source(), "hello world # literal\n\nsecond");
    assert!(m.undo());
    assert_eq!(m.source(), "hello world\n\nsecond");
}

#[test]
fn block_gap_drop_parses_markdown_and_replaces_blank_doc() {
    let mut m = model("first\n\nsecond");
    let ids = m
        .insert_markdown_blocks_at_gap(1, "# Inserted Heading\n\n- bullet", true, EditOrigin::Paste)
        .unwrap();
    assert_eq!(ids.len(), 2);
    assert_eq!(
        m.source(),
        "first\n\n# Inserted Heading\n\n- bullet\n\nsecond"
    );
    assert!(m.undo());
    assert_eq!(m.source(), "first\n\nsecond");

    // Blank document replaces sole empty paragraph cleanly.
    let mut blank = model("");
    let blank_ids = blank
        .insert_markdown_blocks_at_gap(0, "## Title\n\nBody", true, EditOrigin::Paste)
        .unwrap();
    assert_eq!(blank_ids.len(), 2);
    assert_eq!(blank.source(), "## Title\n\nBody");

    // Frontmatter followed by sole empty paragraph preserves frontmatter boundary.
    let mut fm = model("---\ntitle: Demo\n---\n");
    fm.insert_markdown_blocks_at_gap(1, "> quoted", true, EditOrigin::Paste)
        .unwrap();
    assert_eq!(fm.source(), "---\ntitle: Demo\n---\n> quoted");
}
