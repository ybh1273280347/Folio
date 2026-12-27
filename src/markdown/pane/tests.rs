//! Markdown pane unit tests.

use super::{OutlineHeading, match_heading_index};


    #[test]
    fn html_table_cell_edit_round_trips_markup_and_undo() {
        use super::{BlockEditorModel, BlockPosition, BlockSelection, MarkdownExtensions};
        use markdown_editor::{BlockKind, EditOrigin};

        let original = concat!(
            "<div class=\"wide\"><table data-kind=\"sample\"><thead><tr><th>Title</th></tr></thead>",
            "<tbody id=\"body\"><tr><td align=\"right\">**alpha** <span title=\"keep\">tag</span> beta</td></tr></tbody>",
            "<tfoot><tr><td>End</td></tr></tfoot></table></div>"
        );
        let mut editor = BlockEditorModel::from_markdown(original, MarkdownExtensions::default()).unwrap();
        assert_eq!(editor.source(), original);
        let cell = editor.document().leaves()
            .filter(|leaf| leaf.kind() == BlockKind::TableCell).nth(1).unwrap().id();
        editor.set_selection(BlockSelection::caret(BlockPosition::new(cell, 0))).unwrap();
        editor.insert_text("新增 ", EditOrigin::Typing).unwrap();

        let saved = editor.source();
        assert!(saved.contains(r#"<td align="right">新增 **alpha** <span title="keep">tag</span> beta</td>"#), "{saved}");
        assert!(saved.contains(r#"<div class="wide"><table data-kind="sample">"#), "{saved}");
        assert!(saved.contains(r#"<tbody id="body">"#), "{saved}");
        assert!(saved.contains("<tfoot><tr><td>End</td></tr></tfoot>"), "{saved}");
        let reopened = BlockEditorModel::from_markdown(&saved, MarkdownExtensions::default()).unwrap();
        assert_eq!(reopened.source(), saved);
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
    }

    #[test]
    fn input_keeps_reference_links_and_footnotes_in_the_edited_paragraph() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "正文 [^note] 和 [安装][ref]，__强调__ [1]\r\n\r\n[^note]: 脚注\r\n\r\n[ref]: https://example.org '说明'";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "正文 1 和 安装，".len()))).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("，", "，新"));
        assert!(model.undo());
        assert_eq!(model.source(), raw);
    }

    #[test]
    fn shortening_a_collapsed_reference_keeps_its_original_key_on_reopen() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection};
        let raw = "见 [安装说明][]。\n\n[安装说明]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        let pos = "见 安装".len();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, pos))).unwrap();
        model.delete(false).unwrap();
        assert_eq!(model.source(), "见 [安说明][安装说明]。\n\n[安装说明]: https://example.org");
        let mut reopened = BlockEditorModel::from_markdown(&model.source(), Default::default()).unwrap();
        let id = reopened.document().leaves().next().unwrap().id();
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(id, pos))).unwrap();
        assert_eq!(reopened.active_marks().link_url().map(|url| url.as_str()), Some("https://example.org"));
    }

    #[test]
    fn editing_reference_label_preserves_definition_binding() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "__说明__ [安装][ref]\n\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "说明 安".len()))).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), "__说明__ [安新装][ref]\n\n[ref]: https://example.org");
    }

    #[test]
    fn editing_after_entities_and_duplicate_text_preserves_source_coordinates() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "重复 &amp; __重复__ [1]\r\n\r\n> [!Tip]- 示例\r\n> [2]\r\n";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        let pos = "重复 & 重".len();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, pos))).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        model.insert_text("的", EditOrigin::Typing).unwrap();
        let saved = "重复 &amp; __重新的复__ [1]\r\n\r\n> [!Tip]- 示例\r\n> [2]\r\n";
        assert_eq!(model.source(), saved);
        assert_eq!(model.source_snapshot().nonspace_chars(), crate::files::nonspace_char_count(saved));
        assert!(model.undo());
        assert_eq!(model.source(), raw);
        assert_eq!(model.source_snapshot().nonspace_chars(), crate::files::nonspace_char_count(raw));
        assert!(model.redo());
        assert_eq!(model.source(), saved);
    }

    #[test]
    fn editing_after_math_keeps_callout_and_surrounding_syntax() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "\\[x^2\\]\n\n> [!Tip]- 标题\n> 原文 [1] 和 __强调__\n\n[abc]";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().find(|b| b.text() == Some("原文 [1] 和 强调")).unwrap().id();
        model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(id, 0),
            head: BlockPosition::new(id, "原".len()),
        }).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("原文", "新文"));
    }

    #[test]
    fn splitting_and_moving_a_paragraph_preserves_raw_emphasis_and_crlf() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand};
        let raw = "前文__后文__ [1]\r\n\r\n末段";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "前文".len()))).unwrap();
        model.split_block().unwrap();
        assert_eq!(model.source(), "前文\r\n\r\n__后文__ [1]\r\n\r\n末段");
        assert!(model.run(EditorCommand::MoveBlocks { down: true }).unwrap());
        assert_eq!(model.source(), "前文\r\n\r\n末段\r\n\r\n__后文__ [1]");
        assert!(model.undo());
        assert!(model.undo());
        assert_eq!(model.source(), raw);
    }

    #[test]
    fn editing_after_an_image_keeps_the_original_destination_and_title() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "![图](<a b.png> '标题') __原文__ [1]";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let leaf = model.document().leaves().next().unwrap();
        let pos = leaf.text().unwrap().find('文').unwrap();
        model.set_selection(BlockSelection::caret(BlockPosition::new(leaf.id(), pos))).unwrap();
        model.insert_text("始", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("原文", "原始文"));
    }

    #[test]
    fn formatting_across_paragraphs_preserves_syntax_outside_the_selection() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand, MarkKind};
        let raw = "__保留__ A\r\n\r\nB &amp; [1]";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let first = model.document().leaves().next().unwrap().id();
        let last = model.document().leaves().last().unwrap().id();
        model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(first, "保留 ".len()),
            head: BlockPosition::new(last, 1),
        }).unwrap();
        assert!(model.run(EditorCommand::ToggleMark(MarkKind::Italic)).unwrap());
        assert_eq!(model.source(), "__保留__ *A*\r\n\r\n*B* &amp; [1]");
    }

    #[test]
    fn deletion_across_styles_keeps_balanced_markers_and_literal_brackets() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection};
        let raw = "[1] abc **def** 及 __保留__";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().next().unwrap().id();
        model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(id, "[1] ab".len()),
            head: BlockPosition::new(id, "[1] abc de".len()),
        }).unwrap();
        model.delete(false).unwrap();
        assert_eq!(model.source(), "[1] ab**f** 及 __保留__");
        assert!(model.undo());
        assert_eq!(model.source(), raw);
    }

    #[test]
    fn html_cell_input_preserves_other_tags_and_attribute_spelling() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "<table class='original'><tr><td title='a > b'>左</td><td data-x='1'>右</td></tr></table>";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().last().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, 0))).unwrap();
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("右", "新右"));
    }

    #[test]
    fn editing_a_cell_preserves_neighboring_whitespace_and_alignment() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "| 左侧 | 右侧 |\n| :---- | -----: |\n| [1]  |   123  |";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().last().unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, 1))).unwrap();
        model.insert_text("0", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("123", "1023"));
    }

    #[test]
    fn list_structure_and_subsequent_typing_keep_original_inline_syntax() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin, EditorCommand};
        let raw = "* __第一项__ [安装][ref]\n* 第二项\n* 第三项\n\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "第二项".len()))).unwrap();
        model.run(EditorCommand::Indent).unwrap();
        assert_eq!(model.source(), raw.replace("* 第二", "  * 第二"));
        model.run(EditorCommand::Outdent).unwrap();
        assert_eq!(model.source(), raw);
        model.run(EditorCommand::MoveBlocks { down: true }).unwrap();
        assert_eq!(model.source(), raw.replace("第二项\n* 第三项", "第三项\n* 第二项"));
        model.split_block().unwrap();
        assert_eq!(model.source(), raw.replace("第二项\n* 第三项", "第三项\n* 第二项\n* "));
        model.insert_text("新", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), raw.replace("第二项\n* 第三项", "第三项\n* 第二项\n* 新"));
    }

    #[test]
    fn splitting_formatted_text_keeps_both_halves_linked_after_reopening() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection};
        let raw = "* __示例__\n* [安装说明][]\n\n[安装说明]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let first = model.document().leaves().next().unwrap().id();
        let second = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(first, "示".len()))).unwrap();
        model.split_block().unwrap();
        model.set_selection(BlockSelection::caret(BlockPosition::new(second, "安装".len()))).unwrap();
        model.split_block().unwrap();
        assert_eq!(model.source(), "* __示__\n* __例__\n* [安装][安装说明]\n* [说明][安装说明]\n\n[安装说明]: https://example.org");
        let mut reopened = BlockEditorModel::from_markdown(&model.source(), Default::default()).unwrap();
        let mut leaves = reopened.document().leaves();
        let first = leaves.next().unwrap().id();
        let second = leaves.next().unwrap().id();
        let left = leaves.next().unwrap().id();
        let right = leaves.next().unwrap().id();
        drop(leaves);
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(first, "示".len()))).unwrap();
        assert!(reopened.active_marks().has(markdown_editor::MarkKind::Bold));
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(second, "例".len()))).unwrap();
        assert!(reopened.active_marks().has(markdown_editor::MarkKind::Bold));
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(left, "安".len()))).unwrap();
        assert_eq!(reopened.active_marks().link_url().map(|url| url.as_str()), Some("https://example.org"));
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(right, "说".len()))).unwrap();
        assert_eq!(reopened.active_marks().link_url().map(|url| url.as_str()), Some("https://example.org"));
    }

    #[test]
    fn joining_paragraphs_and_wrapping_a_quote_keep_reference_syntax() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand};
        let raw = "前文\n\n__强调__ [链接][ref]\n\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, 0))).unwrap();
        model.delete(false).unwrap();
        let joined = "前文**强调** [链接][ref]\n\n[ref]: https://example.org";
        assert_eq!(model.source(), joined);
        model.run(EditorCommand::ToggleBlockquote).unwrap();
        assert_eq!(model.source(), format!("> {joined}"));
        model.run(EditorCommand::ToggleBlockquote).unwrap();
        assert_eq!(model.source(), joined);
        let mut reopened = BlockEditorModel::from_markdown(&model.source(), Default::default()).unwrap();
        let id = reopened.document().leaves().next().unwrap().id();
        reopened.set_selection(BlockSelection::caret(BlockPosition::new(id, "前文强".len()))).unwrap();
        assert!(reopened.active_marks().has(markdown_editor::MarkKind::Bold));
    }

    #[test]
    fn dragging_a_task_between_lists_and_continuing_it_preserves_both_bodies() {
        use markdown_editor::{BlockDropTarget, BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "* 保留\n* [X] __任务__ [安装][ref]\n\n分隔\n\n- __目标__\n\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let leaf = model.document().leaves().nth(1).unwrap();
        let id = leaf.id();
        let item = leaf.parent().unwrap().id();
        let list = model.document().root().children().nth(2).unwrap().id();
        model.move_list_item_to(item, BlockDropTarget::ListGap { list, index: 1 }).unwrap();
        let moved = "* 保留\n\n分隔\n\n- __目标__\n- [X] __任务__ [安装][ref]\n\n[ref]: https://example.org";
        assert_eq!(model.source(), moved);
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "任务 安装".len()))).unwrap();
        model.split_block().unwrap();
        model.insert_text("继续", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), moved.replace("\n\n[ref]:", "\n- [ ] 继续\n\n[ref]:"));
    }

    #[test]
    fn nested_task_check_and_backspace_lift_preserve_sibling_references() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand};
        let raw = "* __前文__\r\n  * [ ] [安装][ref]\r\n* 后文\r\n\r\n[ref]: https://example.org";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, 0))).unwrap();
        model.run(EditorCommand::SetTaskChecked(true)).unwrap();
        assert_eq!(model.source(), raw.replace("[ ]", "[x]"));
        model.delete(false).unwrap();
        assert_eq!(model.source(), raw.replace("  * [ ]", "* [x]"));
        model.delete(false).unwrap();
        assert_eq!(model.source(), "* __前文__\r\n\r\n[安装][ref]\r\n\r\n* 后文\r\n\r\n[ref]: https://example.org");
    }

    #[test]
    fn alert_enter_keeps_fold_header_and_body_spelling() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let raw = "> [!Tip]- 标题\n> __强调__ [1] 正文";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        let id = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(id, "强调 [1] 正文".len()))).unwrap();
        model.split_block().unwrap();
        assert_eq!(model.source(), format!("{raw}\n>\n>"));
        model.insert_text("后续", EditOrigin::Typing).unwrap();
        assert_eq!(model.source(), format!("{raw}\n>\n> 后续"));
    }

    #[test]
    fn checking_a_task_retains_the_original_list_and_neighbors() {
        use markdown_editor::{BlockEditorModel, EditorCommand};
        let raw = "* [ ] 原文 [1]\n* __保留__";
        let mut model = BlockEditorModel::from_markdown(raw, Default::default()).unwrap();
        assert!(model.run(EditorCommand::SetTaskChecked(true)).unwrap());
        assert_eq!(model.source(), "* [x] 原文 [1]\n* __保留__");
    }

    #[test]
    fn scripts_round_trip_through_the_editor_model() {
        use super::{BlockEditorModel, MarkdownExtensions};
        use gpui_kit::base::text::editor_host::{BlockNode, TextScript, parse_markdown};
        use std::sync::Arc;

        let source = "mc<sup>2</sup> and H<sub>2</sub>O";
        let editor = BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap();
        assert_eq!(editor.source(), source);

        let nodes = parse_markdown(source, Arc::new(MarkdownExtensions::default())).unwrap();
        let BlockNode::Paragraph(paragraph) = &nodes[0] else {
            panic!("expected one paragraph");
        };
        let scripts = paragraph
            .children()
            .iter()
            .flat_map(|node| node.mark_runs())
            .filter_map(|(_, mark)| mark.script)
            .collect::<Vec<_>>();
        assert_eq!(scripts, [TextScript::Super, TextScript::Sub]);
    }

    #[test]
    fn footnotes_project_numbers_bodies_and_distinct_return_targets() {
        use super::{BlockEditorModel, MarkdownExtensions};
        use markdown_editor::BlockSelection;

        let source = "正文 [^long] 后有 [^short]，再次引用 [^long]。\n\n[^short]: short\n\n[^long]: first\n\n    second";
        let editor = BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap();
        assert_eq!(editor.source(), source);

        let body = editor.document().leaves().next().unwrap();
        assert_eq!(body.text(), Some("正文 1 后有 2，再次引用 1。"));

        let long_definition = editor.footnote_selection("long", None).unwrap();
        let BlockSelection::Text { anchor, .. } = long_definition else {
            panic!("expected a text caret");
        };
        assert_eq!(editor.document().block(anchor.block).unwrap().text(), Some("first"));

        let first_return = editor.footnote_selection("long", Some(0)).unwrap();
        let second_return = editor.footnote_selection("long", Some(1)).unwrap();
        let BlockSelection::Text { anchor: first, .. } = first_return else {
            panic!("expected a text caret");
        };
        let BlockSelection::Text { anchor: second, .. } = second_return else {
            panic!("expected a text caret");
        };
        assert_eq!(first.block, body.id());
        assert_eq!(second.block, body.id());
        assert_ne!(first.offset, second.offset);
    }

    #[test]
    fn editing_a_footnote_body_only_rewrites_that_definition() {
        use super::{BlockEditorModel, BlockPosition, BlockSelection, MarkdownExtensions};
        use markdown_editor::EditOrigin;

        let source = "正文 [^n]\n\n[^n]: first\n\n    second";
        let mut editor = BlockEditorModel::from_markdown(source, MarkdownExtensions::default()).unwrap();
        let body = editor
            .document()
            .leaves()
            .find(|leaf| leaf.text() == Some("first"))
            .unwrap()
            .id();
        editor
            .set_selection(BlockSelection::caret(BlockPosition::new(body, 0)))
            .unwrap();
        editor.insert_text("edited ", EditOrigin::Typing).unwrap();

        assert_eq!(
            editor.source(),
            "正文 [^n]\n\n[^n]: edited first\n\n    second"
        );
        assert!(editor.undo());
        assert_eq!(editor.source(), source);
        assert!(editor.redo());
        assert_eq!(
            editor.source(),
            "正文 [^n]\n\n[^n]: edited first\n\n    second"
        );
    }

    #[test]
    fn renaming_a_footnote_leaves_code_and_original_line_endings_intact() {
        let source = "正文 [^old] 与 `[^old]`\r\n\r\n[^old]: __文字__\r\n\r\n~~~\r\n[^old]\r\n~~~\r\n";
        let mut model = markdown_editor::BlockEditorModel::from_markdown(source, Default::default()).unwrap();
        assert!(model.edit_footnote("old", "n", "__文字__").unwrap());
        assert_eq!(model.source(), "正文 [^n] 与 `[^old]`\r\n\r\n[^n]: __文字__\r\n\r\n~~~\r\n[^old]\r\n~~~\r\n");
        assert_eq!(model.footnote_body_markdown("n").as_deref(), Some("__文字__"));
        assert!(model.undo());
        assert_eq!(model.source(), source);
    }

    #[test]
    fn editing_a_footnote_identifier_updates_all_references_and_keeps_multiline_body() {
        let source = "正文 [^old]，再次引用 [^old]。\n\n[^old]: 第一段\n\n    第二段";
        let mut model = markdown_editor::BlockEditorModel::from_markdown(source, Default::default()).unwrap();
        model.edit_footnote("old", "new title", "新的第一段\n\n新的第二段").unwrap();

        assert_eq!(
            model.source(),
            "正文 [^new title]，再次引用 [^new title]。\n\n[^new title]: 新的第一段\n    \n    新的第二段"
        );
        assert!(model.undo());
        assert_eq!(model.source(), source);
    }

    #[test]
    fn html_table_paste_and_reorder_preserve_grouped_header_and_cell_metadata() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, ColumnAlign};
        let source = concat!(
            "<table><thead><tr><th colspan=\"2\">指标</th></tr></thead>",
            "<tbody><tr><td style=\"color:red;text-align:left\">1</td><td>2</td></tr>",
            "<tr><td>3</td><td>4</td></tr></tbody></table>"
        );
        let mut model = BlockEditorModel::from_markdown(source, Default::default()).unwrap();
        let table = model.document().root().children().next().unwrap().id();
        let first = model.document().leaves().nth(1).unwrap().id();
        model.set_selection(BlockSelection::caret(BlockPosition::new(first, 0))).unwrap();
        assert!(model.paste_blocks("甲\t乙\r\n丙\t丁").unwrap());
        assert!(model.set_table_column_align(table, 0, ColumnAlign::Right).unwrap());
        assert!(!model.move_table_row(table, 0, 3).unwrap());
        assert!(model.move_table_column(table, 0, 2).unwrap());
        let saved = model.source();
        assert!(saved.contains("<td>乙</td><td style=\"color:red\" align=\"right\">甲</td>"), "{saved}");
        assert!(saved.contains("colspan=\"2\">指标"), "{saved}");
        let reopened = BlockEditorModel::from_markdown(&saved, Default::default()).unwrap();
        assert_eq!(reopened.document().leaves().last().unwrap().text(), Some("丙"));
        assert!(model.undo());
        assert!(model.undo());
        assert!(model.undo());
        assert_eq!(model.source(), source);
    }

    #[test]
    fn html_table_paste_requires_complete_spans_and_preserves_editable_emphasis() {
        use markdown_editor::{BlockEditorModel, BlockPosition, BlockSelection, EditOrigin};
        let source = "<table><tr><td>甲</td><td colspan=\"2\">乙</td></tr></table>";
        let mut model = BlockEditorModel::from_markdown(source, Default::default()).unwrap();
        assert!(model.paste_blocks("错\t误").is_err());
        assert_eq!(model.source(), source);
        assert!(model.paste_blocks("<table><tr><td><a href=\"https://example.org\">1</a></td><td colspan=\"2\"><strong>23</strong></td></tr></table>").unwrap());
        assert_eq!(model.document().leaves().next().unwrap().text(), Some("1"));
        let last = model.document().leaves().last().unwrap();
        assert_eq!(last.text(), Some("23"));
        model.set_selection(BlockSelection::caret(BlockPosition::new(last.id(), 1))).unwrap();
        model.insert_text("0", EditOrigin::Typing).unwrap();
        let reopened = BlockEditorModel::from_markdown(&model.source(), Default::default()).unwrap();
        assert_eq!(reopened.document().leaves().last().unwrap().text(), Some("203"));
        assert!(reopened.source().contains("https://example.org"));
    }

    #[test]
    fn html_table_bulk_delete_keeps_surviving_rows_and_undo() {
        use markdown_editor::{BlockEditorModel, BlockSelection, EditorCommand, TableEdit};
        let source = concat!("<table><tr><td rowspan=\"3\">组</td><td>甲</td></tr>",
            "<tr><td>乙</td></tr><tr><td>丙</td></tr><tr><td>尾</td><td>丁</td></tr></table>");
        let mut model = BlockEditorModel::from_markdown(source, Default::default()).unwrap();
        let ids: Vec<_> = model.document().leaves().map(|leaf| leaf.id()).collect();
        model.set_selection(BlockSelection::Cells { anchor: ids[1], head: ids[2] }).unwrap();
        assert!(model.run(EditorCommand::EditTable(TableEdit::RemoveRow)).unwrap());
        assert_eq!(model.source(), "<table><tr><td>组</td><td>丙</td></tr><tr><td>尾</td><td>丁</td></tr></table>");
        assert!(model.undo());
        assert_eq!(model.source(), source);
    }

    #[test]
    fn html_table_merged_selection_round_trips_as_one_edit() {
        use super::{BlockEditorModel, BlockSelection, EditorCommand};
        let source = "<table><tr><th rowspan=\"2\" data-k=\"id\">地区</th><th>一</th></tr><tr><td>二</td></tr></table>";
        let mut model = BlockEditorModel::from_markdown(source, Default::default()).unwrap();
        let ids: Vec<_> = model.document().leaves().map(|leaf| leaf.id()).collect();
        model.set_selection(BlockSelection::Cells { anchor: ids[1], head: ids[0] }).unwrap();
        assert_eq!(model.selected_cells().unwrap(), vec![vec![ids[0], ids[1]], vec![ids[2]]]);
        assert!(model.run(EditorCommand::MergeHtmlCells).unwrap());
        let merged = model.source().to_string();
        assert!(merged.contains("地区<br>一<br>二"), "{merged}");
        assert!(model.undo());
        assert_eq!(model.source(), source);
        assert!(model.redo());
        assert_eq!(model.source(), merged);
        let mut reopened = BlockEditorModel::from_markdown(&merged, Default::default()).unwrap();
        assert!(reopened.run(EditorCommand::SplitHtmlCell).unwrap());
        assert_eq!(reopened.document().leaves().count(), 4);
        assert!(reopened.source().contains("data-k=\"id\""));
    }

    #[test]
    fn html_table_creation_does_not_change_markdown_table_commands() {
        use super::{BlockEditorModel, BlockSelection, EditorCommand};
        let mut model = BlockEditorModel::from_markdown("", Default::default()).unwrap();
        assert!(model.run(EditorCommand::InsertHtmlTable { rows: 2, cols: 2 }).unwrap());
        assert!(model.source().starts_with("<table>"));
        assert!(model.undo());
        assert!(model.run(EditorCommand::InsertTable { rows: 2, cols: 2 }).unwrap());
        let ids: Vec<_> = model.document().leaves().map(|leaf| leaf.id()).collect();
        model.set_selection(BlockSelection::Cells { anchor: ids[0], head: ids[1] }).unwrap();
        assert!(model.html_cell_command().is_none());
        assert!(!model.run(EditorCommand::MergeHtmlCells).unwrap());
        assert!(!model.source().contains("<table>"));
    }

    #[test]
    fn html_table_removing_first_row_keeps_the_surviving_merged_cell() {
        use super::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand, MarkdownExtensions};
        use markdown_editor::TableEdit;

        let original = concat!(
            "<table><tbody id=\"body\"><tr><th rowspan=\"2\" data-key=\"total\">合计</th><td>Delete me</td></tr>",
            "<tr id=\"survives\"><td>Remain</td></tr></tbody></table>"
        );
        let mut editor = BlockEditorModel::from_markdown(original, MarkdownExtensions::default()).unwrap();
        let total = editor.document().leaves().next().unwrap().id();
        editor.set_selection(BlockSelection::caret(BlockPosition::new(total, 0))).unwrap();
        assert!(editor.run(EditorCommand::EditTable(TableEdit::RemoveRow)).unwrap());

        let saved = editor.source();
        assert_eq!(saved, r#"<table><tbody id="body"><tr id="survives"><th data-key="total">合计</th><td>Remain</td></tr></tbody></table>"#);
        assert_eq!(editor.document().leaves().next().unwrap().id(), total);
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
        assert!(editor.redo());
        assert_eq!(editor.source(), saved);
    }

    #[test]
    fn html_table_inserting_a_column_extends_cells_that_cross_it() {
        use super::{BlockEditorModel, BlockPosition, BlockSelection, EditorCommand, MarkdownExtensions};
        use markdown_editor::TableEdit;

        let original = "<table><tr><th colspan=\"2\">Heading</th></tr><tr><td>Left</td><td>Right</td></tr></table>";
        let mut editor = BlockEditorModel::from_markdown(original, MarkdownExtensions::default()).unwrap();
        let left = editor.document().leaves().nth(1).unwrap().id();
        editor.set_selection(BlockSelection::caret(BlockPosition::new(left, 0))).unwrap();
        assert!(editor.run(EditorCommand::EditTable(TableEdit::AddColumnRight)).unwrap());

        let saved = editor.source();
        assert_eq!(saved, r#"<table><tr><th colspan="3">Heading</th></tr><tr><td>Left</td><td></td><td>Right</td></tr></table>"#);
        assert!(editor.undo());
        assert_eq!(editor.source(), original);
    }

    #[test]
    fn heading_anchor_matches_exact_slug_and_percent_encoded() {
        let headings = vec![
            OutlineHeading {
                range: 0..10,
                line: 0,
                level: 1,
                title: "1. 背景介绍".to_owned(),
                display_title: "1. 背景介绍".to_owned(),
            },
            OutlineHeading {
                range: 12..30,
                line: 2,
                level: 2,
                title: "Quick Start Guide".to_owned(),
                display_title: "Quick Start Guide".to_owned(),
            },
        ];
        assert_eq!(match_heading_index(&headings, "1.%20背景介绍"), Some(0));
        assert_eq!(match_heading_index(&headings, "1-背景介绍"), Some(0));
        assert_eq!(match_heading_index(&headings, "quick-start-guide"), Some(1));
        assert_eq!(match_heading_index(&headings, "Quick Start Guide"), Some(1));
        assert_eq!(match_heading_index(&headings, "missing"), None);
    }

    #[test]
    fn reopens_a_saved_resized_image_as_editable_content() {
        use super::{BlockEditorModel, MarkdownExtensions};
        use markdown_editor::BlockKind;

        let saved = r#"# 递推式

<img src="images/复杂度表达式/图.png" alt="Image" width="802px" height="486.52518px" />

下一段"#;
        let model = BlockEditorModel::from_markdown(saved, MarkdownExtensions::default()).unwrap();
        let document = model.document();
        let mut leaves = document.leaves();
        leaves.next().unwrap();
        let image = leaves.next().unwrap();
        assert_eq!(image.kind(), BlockKind::Paragraph);
        assert_eq!(image.text(), Some("\u{FFFC}"));
        assert_eq!(leaves.next().unwrap().text(), Some("下一段"));
        assert_eq!(model.source(), saved);
    }

    #[test]
    fn text_color_round_trips_and_toggles_in_editor_model() {
        use super::{
            BlockEditorModel, BlockPosition, BlockSelection, EditorCommand, MarkChange, MarkKind,
            MarkdownExtensions, hsla_to_hex,
        };
        let src = r##"a <span style="color: #dc2626">red</span> b"##;
        let model = BlockEditorModel::from_markdown(src, MarkdownExtensions::default()).unwrap();
        assert_eq!(model.source(), src);

        let named = BlockEditorModel::from_markdown(
            r##"<span style="color: red">x</span>"##,
            MarkdownExtensions::default(),
        )
        .unwrap();
        assert_eq!(named.source(), r##"<span style="color: red">x</span>"##);

        let mut editable =
            BlockEditorModel::from_markdown("hello world", MarkdownExtensions::default()).unwrap();
        let leaf = editable.document().leaves().next().unwrap().id();
        editable
            .set_selection(BlockSelection::Text {
                anchor: BlockPosition::new(leaf, 0),
                head: BlockPosition::new(leaf, 5),
            })
            .unwrap();
        let blue: gpui_kit::Hsla = gpui_kit::rgb(0x2563eb).into();
        editable
            .run(EditorCommand::ApplyMark(MarkChange::new().with_color(blue)))
            .unwrap();
        assert_eq!(
            editable.source(),
            r##"<span style="color: #2563eb">hello</span> world"##
        );
        assert_eq!(editable.active_marks().color().map(hsla_to_hex).as_deref(), Some("#2563eb"));

        editable
            .run(EditorCommand::ApplyMark(MarkChange::new().clear(MarkKind::Color)))
            .unwrap();
        assert_eq!(editable.source(), "hello world");
        assert!(!editable.active_marks().has(MarkKind::Color));
    }

    #[test]
    fn table_block_handle_clears_first_row_and_row_grip() {
        use gpui_kit::px;
        // Wide gutter: full handle sits strictly left of the row-grip hitbox [anchor - 12, anchor - 2].
        let (x, y, badge) = super::left_block_handle_layout(px(80.), px(100.), true, false);
        assert!(badge);
        assert_eq!(y, px(101.));
        assert!(x + px(42.) <= px(80.) - px(14.));

        // Medium gutter: compact grip-only handle still clears row-grip hitbox.
        let (x, y, badge) = super::left_block_handle_layout(px(44.), px(100.), true, false);
        assert!(!badge);
        assert_eq!(y, px(101.));
        assert!(x + px(24.) <= px(44.) - px(14.));

        // Narrow gutter (standard 24px padding): handle moves above the table top-left corner
        // so it never overlaps the row grip or the first row cells.
        let (x, y, badge) = super::left_block_handle_layout(px(24.), px(100.), true, false);
        assert!(badge);
        assert_eq!(x, px(22.));
        assert!(y + px(24.) <= px(100.));
    }
