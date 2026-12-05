//! Targeted integration tests for P0/P1 silky UX: semantic selection ladder
//! and undo/redo round-trip invariants.

use gpui_kit::base::text::MarkdownExtensions;
use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};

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
