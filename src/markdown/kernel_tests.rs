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

#[test]
fn block_colors_round_trip_preserve_source_and_undo() {
    let raw = "# 标题\n\n普通段落 [1]\n\n- 列表项\n- [ ] 待办事项\n";
    let mut editor = open(raw);
    let children: Vec<_> = editor.document().root().children().map(|b| b.id()).collect();
    let heading_id = children[0];
    let para_id = children[1];
    let list_id = children[2];
    let list_items: Vec<_> = editor
        .document()
        .block(list_id)
        .unwrap()
        .children()
        .map(|b| b.id())
        .collect();
    let bullet_item = list_items[0];
    let task_item = list_items[1];

    // 1. Set text color + background on heading, background on paragraph, and styles on list items.
    let heading_style = markdown_editor::BlockStyle {
        text_color: Some("#7c3aed".into()),
        bg_color: Some("blue".into()),
    };
    assert!(editor.set_blocks_style(&[heading_id], heading_style.clone()).unwrap());
    let para_style = markdown_editor::BlockStyle {
        text_color: None,
        bg_color: Some("yellow".into()),
    };
    assert!(editor.set_blocks_style(&[para_id], para_style.clone()).unwrap());
    let bullet_style = markdown_editor::BlockStyle {
        text_color: Some("#dc2626".into()),
        bg_color: None,
    };
    assert!(editor.set_blocks_style(&[bullet_item], bullet_style.clone()).unwrap());
    let task_style = markdown_editor::BlockStyle {
        text_color: None,
        bg_color: Some("green".into()),
    };
    assert!(editor.set_blocks_style(&[task_item], task_style.clone()).unwrap());

    // Typing inside the colored paragraph preserves its style comment and literal brackets.
    editor
        .set_selection(BlockSelection::caret(BlockPosition::new(para_id, 0)))
        .unwrap();
    editor.insert_text("前缀", EditOrigin::Typing).unwrap();

    let saved = editor.source_snapshot().text().to_string();
    assert!(saved.contains("<!-- folio:color=#7c3aed bg=blue -->\n# 标题"));
    assert!(saved.contains("<!-- folio:bg=yellow -->\n前缀普通段落 [1]"));

    // 2. Reopen from saved Markdown and verify every block style & structure survived cleanly.
    let reopened = open(&saved);
    let re_children: Vec<_> = reopened.document().root().children().map(|b| b.id()).collect();
    assert_eq!(re_children.len(), 4);
    assert_eq!(reopened.block_style(re_children[0]), heading_style);
    assert_eq!(reopened.block_style(re_children[1]), para_style);
    assert_eq!(reopened.document().block(re_children[1]).unwrap().text(), Some("前缀普通段落 [1]"));
    let re_items: Vec<_> = reopened
        .document()
        .block(re_children[2])
        .unwrap()
        .children()
        .collect();
    assert_eq!(re_items.len(), 2);
    assert_eq!(reopened.block_style(re_items[0].id()), bullet_style);
    assert_eq!(re_items[1].kind(), BlockKind::ListItem { checked: Some(false) });
    assert_eq!(reopened.block_style(re_items[1].id()), task_style);

    // 3. Clearing style + Undo/Redo restores exact bytes and AST style.
    assert!(editor.set_blocks_style(&[para_id], Default::default()).unwrap());
    assert!(editor.block_style(para_id).is_empty());
    assert!(!editor.source_snapshot().text().contains("<!-- folio:bg=yellow -->"));
    assert!(editor.undo());
    assert_eq!(editor.block_style(para_id), para_style);
    assert!(editor.source_snapshot().text().contains("<!-- folio:bg=yellow -->"));
}

#[test]
fn footnote_number_cache_stays_consistent_across_edits_and_undo_redo() {
    let source = "Alpha [^b] then [^a].\n\n[^a]: First def\n[^b]: Second def\n";
    let mut editor = open(source);
    assert_eq!(editor.footnote_number("b"), Some(1));
    assert_eq!(editor.footnote_number("a"), Some(2));
    assert_eq!(editor.footnote_number("missing"), None);

    // Insert a new footnote reference before [^b] via typing + input rule.
    let first_leaf = editor.document().leaves().next().unwrap().id();
    editor
        .set_selection(BlockSelection::caret(BlockPosition::new(first_leaf, 0)))
        .unwrap();
    editor.insert_text("[^c] ", EditOrigin::Typing).unwrap();
    editor
        .set_selection(BlockSelection::caret(BlockPosition::new(first_leaf, 4)))
        .unwrap();
    assert!(
        editor
            .apply_footnote_rules_in_blocks(&[first_leaf], EditOrigin::InputRule("footnote"))
            .unwrap()
    );
    assert_eq!(editor.footnote_number("c"), Some(1));
    assert_eq!(editor.footnote_number("b"), Some(2));
    assert_eq!(editor.footnote_number("a"), Some(3));

    // Undo and redo must invalidate and refresh the cached numbers cleanly.
    assert!(editor.undo());
    assert_eq!(editor.footnote_number("c"), None);
    assert_eq!(editor.footnote_number("b"), Some(1));
    assert_eq!(editor.footnote_number("a"), Some(2));
    assert!(editor.redo());
    assert_eq!(editor.footnote_number("c"), Some(1));
    assert_eq!(editor.footnote_number("b"), Some(2));
    assert_eq!(editor.footnote_number("a"), Some(3));
}

#[test]
fn plain_prefix_and_suffix_edits_preserve_untouched_underscore_emphasis() {
    let source = "prefix target and __keep__ then suffix target.\n";
    let mut editor = open(source);
    let leaf = editor.document().leaves().next().unwrap().id();
    // Edit prefix before __keep__
    editor
        .set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(leaf, 7),
            head: BlockPosition::new(leaf, 13),
        })
        .unwrap();
    editor.insert_text("REPL1", EditOrigin::Api).unwrap();
    assert_eq!(
        editor.source(),
        "prefix REPL1 and __keep__ then suffix target.\n"
    );
    // Edit suffix after __keep__
    let text = editor.document().block(leaf).unwrap().text().unwrap().to_owned();
    let suffix_pos = text.rfind("target").unwrap();
    editor
        .set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(leaf, suffix_pos),
            head: BlockPosition::new(leaf, suffix_pos + 6),
        })
        .unwrap();
    editor.insert_text("REPL2", EditOrigin::Api).unwrap();
    assert_eq!(
        editor.source(),
        "prefix REPL1 and __keep__ then suffix REPL2.\n"
    );
    assert!(editor.undo());
    assert_eq!(
        editor.source(),
        "prefix REPL1 and __keep__ then suffix target.\n"
    );
    assert!(editor.undo());
    assert_eq!(editor.source(), source);
    assert!(editor.redo());
    assert!(editor.redo());
    assert_eq!(
        editor.source(),
        "prefix REPL1 and __keep__ then suffix REPL2.\n"
    );
}
