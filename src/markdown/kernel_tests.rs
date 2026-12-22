//! Observable editor contracts shared by the interactive and performance checks.
use markdown_editor::{
    BlockEditorModel, BlockKind, BlockPosition, BlockSelection, CapturedRangeError, EditOrigin,
    EditorCommand, normalize_math,
};

fn open(raw: &str) -> BlockEditorModel {
    BlockEditorModel::from_markdown(raw, Default::default()).unwrap()
}

#[test]
fn reopening_keeps_literal_brackets_alert_and_real_display_math_distinct() {
    let raw = "[] [1] [a=b]\r\n\r\n> [!Tip]- 标题\r\n> 正文 [2]\r\n\r\n\\[x^2\\]\r\n";
    let mut editor = open(raw);
    editor.insert_text("甲", EditOrigin::Typing).unwrap();
    let saved = editor.source_snapshot();
    assert_eq!(saved.text().as_str(), format!("甲{raw}"));
    let reopened = open(saved.text());
    let mut blocks = reopened.document().root().children();
    assert_eq!(blocks.next().unwrap().text(), Some("甲[] [1] [a=b]"));
    let alert = blocks.next().unwrap();
    assert_eq!(alert.kind(), BlockKind::Blockquote);
    let mut children = alert.children();
    assert_eq!(children.next().unwrap().text(), Some("标题"));
    assert_eq!(children.next().unwrap().text(), Some("正文 [2]"));
    assert_eq!(
        normalize_math("[] [1] [a=b]\n\n\\[x^2\\]"),
        "[] [1] [a=b]\n\n$$\nx^2\n$$"
    );
}

#[test]
fn snapshots_survive_branching_history_and_stale_callbacks_cannot_write() {
    let mut editor = open("原 [1]");
    let initial = editor.source_snapshot();
    editor.insert_text("甲", EditOrigin::Typing).unwrap();
    let mut capture = editor.capture_caret().unwrap();
    let first = editor.source_snapshot();
    assert!(editor.undo());
    assert_eq!(editor.source_snapshot().text().as_str(), "原 [1]");
    assert!(editor.redo());
    assert_eq!(editor.source_snapshot().text().as_str(), "甲原 [1]");
    assert_eq!(
        editor.replace_captured(&mut capture, "过期"),
        Err(CapturedRangeError::Stale)
    );
    assert_eq!(editor.source(), "甲原 [1]");
    assert!(editor.undo());
    editor.insert_text("乙　🙂", EditOrigin::Ime).unwrap();
    let branch = editor.source_snapshot();
    assert!(!editor.can_redo());
    assert_eq!(branch.text().as_str(), "乙　🙂原 [1]");
    assert_eq!(branch.nonspace_chars(), 6);
    assert_eq!(first.text().as_str(), "甲原 [1]");
    assert_eq!(initial.text().as_str(), "原 [1]");
}

#[test]
fn cursor_jump_after_typing_retargets_identical_text_without_mutating_old_snapshots() {
    let mut editor = open("同文 [1]\r\n\r\n同文 [1]");
    editor.insert_text("A", EditOrigin::Typing).unwrap();
    let pending_save = editor.source_snapshot();
    let last = editor.document().leaves().last().unwrap().id();
    let caret = BlockSelection::caret(BlockPosition::new(last, "同".len()));
    editor.set_selection(caret.clone()).unwrap();
    editor.insert_text("B", EditOrigin::Typing).unwrap();
    editor.insert_text("C", EditOrigin::Typing).unwrap();
    assert_eq!(editor.source(), "A同文 [1]\r\n\r\n同BC文 [1]");
    assert_eq!(pending_save.text().as_str(), "A同文 [1]\r\n\r\n同文 [1]");
    assert!(editor.undo());
    assert_eq!(editor.selection(), &caret);
    assert_eq!(editor.source(), pending_save.text().as_str());
}

#[test]
fn moving_then_editing_a_task_agrees_with_reopening_and_undo_restores_the_caret() {
    let raw = "* [X] 第一项 [1]\n* [ ] 第二项 [2]";
    let mut editor = open(raw);
    let first = editor.document().leaves().next().unwrap().id();
    let caret = BlockSelection::caret(BlockPosition::new(first, "第".len()));
    editor.set_selection(caret.clone()).unwrap();
    editor
        .run(EditorCommand::MoveBlocks { down: true })
        .unwrap();
    editor.insert_text("十", EditOrigin::Typing).unwrap();
    let saved = editor.source_snapshot();
    assert_eq!(
        saved.text().as_str(),
        "* [ ] 第二项 [2]\n* [X] 第十一项 [1]"
    );
    let reopened = open(saved.text());
    let last = reopened.document().leaves().last().unwrap();
    assert_eq!(last.text(), Some("第十一项 [1]"));
    assert_eq!(
        last.parent().unwrap().kind(),
        BlockKind::ListItem {
            checked: Some(true)
        }
    );
    assert!(editor.undo());
    assert!(editor.undo());
    assert_eq!(editor.source(), raw);
    assert_eq!(editor.selection(), &caret);
    assert!(editor.redo());
    assert!(editor.redo());
    assert_eq!(editor.source(), saved.text().as_str());
}

#[test]
fn editing_inside_a_long_document_preserves_both_sides_and_the_final_newline() {
    let side = "同文 [1] 与 __强调__\r\n\r\n".repeat(512);
    let raw = format!("{side}中间\r\n\r\n{side}尾部\r\n");
    let mut editor = open(&raw);
    let middle = editor.document().leaves().nth(512).unwrap().id();
    editor
        .set_selection(BlockSelection::caret(BlockPosition::new(
            middle,
            "中".len(),
        )))
        .unwrap();
    editor.insert_text("🙂", EditOrigin::Ime).unwrap();
    assert_eq!(
        editor.source_snapshot().text().as_str(),
        raw.replace("中间", "中🙂间")
    );
    assert_eq!(
        editor.document().block(middle).unwrap().text(),
        Some("中🙂间")
    );
    assert!(editor.undo());
    assert_eq!(editor.source(), raw);
}

#[test]
fn continuous_typing_cjk_spaces_backspace_and_enter_merge_preserve_source_in_long_doc() {
    let mut raw = String::new();
    for i in 0..300 {
        raw.push_str(&format!("## 章节 {i}\n\n段落 {i} 含 **加粗** 与 [链接](https://example.com/{i}) 以及 [1]。\n\n"));
    }
    let mut editor = open(&raw);
    // 1. Heading fast-path + >70 consecutive characters (exceeds old 64-key cap) + CJK punctuation + space + Backspace.
    let typed = "测试输入，空格 测试。".repeat(8);
    for ch in typed.chars() {
        let mut buf = [0u8; 4];
        editor
            .insert_text(ch.encode_utf8(&mut buf), EditOrigin::Typing)
            .unwrap();
    }
    // Backspace 3 characters in the continuation run.
    for _ in 0..3 {
        editor.delete(false).unwrap();
    }
    let trimmed: String = typed.chars().take(typed.chars().count() - 3).collect();
    let expected_after_typing = format!("## {trimmed}{}", &raw[3..]);
    let snap = editor.source_snapshot();
    assert_eq!(snap.text().as_str(), expected_after_typing);
    assert_eq!(
        snap.nonspace_chars(),
        expected_after_typing
            .chars()
            .filter(|c| !c.is_whitespace())
            .count()
    );

    // 2. Local Enter split + Backspace merge inside a long document (on a paragraph).
    let second_leaf = editor.document().leaves().nth(1).unwrap().id();
    let split_at = "段落 0 ".len();
    editor
        .set_selection(BlockSelection::caret(BlockPosition::new(
            second_leaf,
            split_at,
        )))
        .unwrap();
    let before_enter = editor.source_snapshot();
    editor.insert_text("\n", EditOrigin::Typing).unwrap();
    let after_enter = editor.source_snapshot();
    assert_ne!(after_enter.text().as_str(), before_enter.text().as_str());
    assert_eq!(
        after_enter.nonspace_chars(),
        after_enter
            .text()
            .chars()
            .filter(|c| !c.is_whitespace())
            .count()
    );
    // Merge back with Backspace at start of the split paragraph.
    editor.delete(false).unwrap();
    assert_eq!(editor.source_snapshot().text().as_str(), before_enter.text().as_str());
    assert!(editor.undo());
    assert_eq!(editor.source_snapshot().text().as_str(), after_enter.text().as_str());
    assert!(editor.undo());
    assert_eq!(editor.source_snapshot().text().as_str(), before_enter.text().as_str());
}
