//! Targeted integration tests for P0/P1 silky UX: semantic selection ladder
//! and undo/redo round-trip invariants.

use gpui_kit::{
    App, IntoElement, Window,
    base::text::{MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin},
    div,
};
use markdown_editor::{BlockEditorModel, BlockKind, BlockPosition, BlockSelection, EditOrigin};

#[derive(Clone)]
struct TestDisplayMathPlugin;

impl MarkdownPlugin for TestDisplayMathPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "test-display-math"
    }

    fn parse(
        &self,
        node: &markdown::mdast::Node,
        _context: &MarkdownParseContext<'_>,
    ) -> Option<MarkdownNode> {
        let markdown::mdast::Node::Math(math) = node else {
            return None;
        };
        let raw = format!("$$\n{}\n$$", math.value);
        Some(
            MarkdownNode::new(self.name().to_owned(), math.value.clone())
                .text(raw.clone())
                .markdown(raw),
        )
    }

    fn render(&self, _node: &MarkdownNode, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
    }
}

fn model_with_math(source: &str) -> BlockEditorModel {
    let ext = MarkdownExtensions::default().plugin(TestDisplayMathPlugin);
    BlockEditorModel::from_markdown(source, ext).unwrap()
}

fn model(source: &str) -> BlockEditorModel {
    BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap()
}

fn text_of(m: &BlockEditorModel, sel: &BlockSelection) -> String {
    match sel {
        BlockSelection::Text { anchor, head } if anchor.block == head.block => {
            let lo = anchor.offset.min(head.offset);
            let hi = anchor.offset.max(head.offset);
            m.document()
                .leaves()
                .find(|b| b.id() == anchor.block)
                .and_then(|b| b.text())
                .map(|t| t[lo..hi].to_string())
                .unwrap_or_default()
        }
        _ => "<multi>".to_string(),
    }
}

#[test]
fn selection_ladder_climbs_word_pair_sentence_leaf_and_doc() {
    let mut m = model("Alpha (beta gamma) delta. Second sentence.\n\nOther paragraph.");
    let leaf0 = m.document().leaves().next().unwrap().id();
    m.set_selection(BlockSelection::caret(BlockPosition::new(leaf0, 8)))
        .unwrap();

    let expected = [
        "beta",
        "beta gamma",
        "(beta gamma)",
        "Alpha (beta gamma) delta.",
        "Alpha (beta gamma) delta. Second sentence.",
        "<multi>",
    ];
    for want in expected {
        let next = m
            .next_expanded_selection()
            .unwrap_or_else(|| panic!("expected rung {want:?}"));
        assert_eq!(text_of(&m, &next), want);
        m.set_selection(next).unwrap();
    }
    assert_eq!(m.next_expanded_selection(), None);
}

#[test]
fn selection_ladder_handles_cjk_and_decimals() {
    let mut m = model("圆周率约为 3.14159（近似值）。下一句公式推导！");
    let leaf0 = m.document().leaves().next().unwrap().id();
    let offset = "圆周率约为 3.14159（近".len();
    m.set_selection(BlockSelection::caret(BlockPosition::new(leaf0, offset)))
        .unwrap();

    // Inner CJK parens -> outer CJK parens -> first CJK sentence -> whole paragraph.
    let s1 = m.next_expanded_selection().unwrap();
    assert_eq!(text_of(&m, &s1), "近似值");
    m.set_selection(s1).unwrap();

    let s2 = m.next_expanded_selection().unwrap();
    assert_eq!(text_of(&m, &s2), "（近似值）");
    m.set_selection(s2).unwrap();

    let s3 = m.next_expanded_selection().unwrap();
    assert_eq!(text_of(&m, &s3), "圆周率约为 3.14159（近似值）。");
    m.set_selection(s3).unwrap();

    let s4 = m.next_expanded_selection().unwrap();
    assert_eq!(text_of(&m, &s4), "圆周率约为 3.14159（近似值）。下一句公式推导！");
}

#[test]
fn undo_redo_round_trip_stays_exact() {
    let mut m = model("alpha beta");
    let leaf0 = m.document().leaves().next().unwrap().id();
    m.set_selection(BlockSelection::caret(BlockPosition::new(leaf0, 5)))
        .unwrap();
    m.insert_text(" gamma", EditOrigin::Typing).unwrap();
    assert_eq!(m.source(), "alpha gamma beta");
    assert!(m.undo());
    assert_eq!(m.source(), "alpha beta");
    assert!(m.redo());
    assert_eq!(m.source(), "alpha gamma beta");
}

#[test]
fn backspace_in_list_after_display_formula_strips_list_marker_and_keeps_formula() {
    let mut m = model_with_math("Top paragraph\n\n$$\n\\sum_{n=1}^\\infty \\frac{1}{n^2}\n$$\n\n- list item");
    let leaves: Vec<_> = m.document().leaves().collect();
    let formula_id = leaves
        .iter()
        .find(|b| b.kind() == BlockKind::Custom)
        .expect("display formula leaf")
        .id();
    let list_para_id = leaves
        .iter()
        .find(|b| b.text() == Some("list item"))
        .expect("list item paragraph")
        .id();

    // 1. Backspace at start of list item lifts it out of the list; formula stays intact.
    m.set_selection(BlockSelection::caret(BlockPosition::new(list_para_id, 0)))
        .unwrap();
    m.delete(false).unwrap();
    assert!(m.document().leaves().any(|b| b.id() == formula_id));
    assert!(!m.source().contains("- list item"));
    assert!(m.source().contains("list item"));

    // 2. Backspace at start of plain paragraph after formula steps onto formula without deleting it.
    let para_after = m
        .document()
        .leaves()
        .find(|b| b.text() == Some("list item"))
        .unwrap()
        .id();
    m.set_selection(BlockSelection::caret(BlockPosition::new(para_after, 0)))
        .unwrap();
    m.delete(false).unwrap();
    assert!(m.document().leaves().any(|b| b.id() == formula_id));
    assert_eq!(m.caret().map(|c| c.block), Some(formula_id));
}

#[test]
fn deleting_display_formula_keeps_caret_on_neighbour_not_document_top() {
    let mut m = model_with_math(
        "Doc top\n\nMiddle before\n\n$$\nx^2 + y^2 = 1\n$$\n\nMiddle after\n\nDoc bottom",
    );
    let leaves: Vec<_> = m.document().leaves().collect();
    let top_id = leaves[0].id();
    let before_id = leaves
        .iter()
        .find(|b| b.text() == Some("Middle before"))
        .unwrap()
        .id();
    let formula_id = leaves
        .iter()
        .find(|b| b.kind() == BlockKind::Custom)
        .unwrap()
        .id();
    let after_id = leaves
        .iter()
        .find(|b| b.text() == Some("Middle after"))
        .unwrap()
        .id();

    // Backspace directly on the formula row lands at the end of "Middle before", never "Doc top".
    m.set_selection(BlockSelection::caret(BlockPosition::new(formula_id, 0)))
        .unwrap();
    m.delete(false).unwrap();
    assert!(!m.document().leaves().any(|b| b.kind() == BlockKind::Custom));
    assert_ne!(m.caret().map(|c| c.block), Some(top_id));
    assert_eq!(
        m.caret(),
        Some(BlockPosition::new(before_id, "Middle before".len()))
    );

    // Undo restores the formula; forward Delete lands at the start of "Middle after".
    assert!(m.undo());
    let formula_id = m
        .document()
        .leaves()
        .find(|b| b.kind() == BlockKind::Custom)
        .unwrap()
        .id();
    m.set_selection(BlockSelection::caret(BlockPosition::new(formula_id, 0)))
        .unwrap();
    m.delete(true).unwrap();
    assert_ne!(m.caret().map(|c| c.block), Some(top_id));
    assert_eq!(m.caret(), Some(BlockPosition::new(after_id, 0)));
}
