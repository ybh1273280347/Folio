use super::*;

#[gpui::test]
fn search_refreshes_when_query_or_options_change(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "- **例 4.1.7 期望的尾概率表示**：若 $X$ 取值");
    editor.update(cx, |e, cx| {
        assert_eq!(e.search_occurrence("wei", 0, cx), (0, 0));
        assert_eq!(e.search_occurrence("尾概率", 0, cx), (1, 1));
        assert_eq!(e.selected_quote_and_occurrence().unwrap().0, "尾概率");
        assert_eq!(e.search_occurrence_with("尾概率", 0, false, true, cx), (0, 0));
        assert_eq!(e.replace_all_search_occurrences("期望", "数学期望", false, false, cx), 1);
        assert!(e.source().contains("数学期望的尾概率表示"));
    });
}

#[gpui::test]
fn typing_and_enter_build_paragraphs(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    type_text(cx, "hello");
    keys(cx, "enter");
    type_text(cx, "world");
    assert_eq!(source(&editor, cx), "hello\n\nworld");
    keys(cx, "home backspace");
    assert_eq!(source(&editor, cx), "helloworld");
}

#[gpui::test]
fn typing_with_adjacent_bold_and_italic_survives_reopening(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "ab");
    caret_at(&editor, cx, 0, 2);
    keys(cx, "M-b");
    type_text(cx, "c");
    keys(cx, "M-b M-i");
    type_text(cx, "d");
    assert_adjacent_styles_survive_reopening(&editor, cx);
}

#[gpui::test]
fn formatting_adjacent_selections_survives_reopening(cx: &mut TestAppContext) {
    use crate::{EditorCommand, MarkKind};
    let (editor, cx) = open(cx, "abcd");
    select_in(&editor, cx, (0, 2), (0, 3));
    editor.update(cx, |e, cx| e.run(EditorCommand::ToggleMark(MarkKind::Bold), cx).unwrap());
    select_in(&editor, cx, (0, 3), (0, 4));
    editor.update(cx, |e, cx| e.run(EditorCommand::ToggleMark(MarkKind::Italic), cx).unwrap());
    assert_adjacent_styles_survive_reopening(&editor, cx);
}

fn assert_adjacent_styles_survive_reopening(
    editor: &Entity<BlockEditorState>,
    cx: &mut VisualTestContext,
) {
    use crate::{MarkKind, MarkState};
    let saved = source(editor, cx);
    select_in(editor, cx, (0, 3), (0, 4));
    let styles = |e: &BlockEditorState, _: &gpui::App| {
        (e.model().mark_state(MarkKind::Bold), e.model().mark_state(MarkKind::Italic))
    };
    assert_eq!(editor.read_with(cx, styles), (MarkState::Off, MarkState::On));
    editor.update(cx, |e, cx| e.set_source(&saved, cx).unwrap());
    select_in(editor, cx, (0, 2), (0, 3));
    assert_eq!(editor.read_with(cx, styles), (MarkState::On, MarkState::Off));
    select_in(editor, cx, (0, 3), (0, 4));
    assert_eq!(editor.read_with(cx, styles), (MarkState::Off, MarkState::On), "{saved}");
}

#[gpui::test]
fn arrows_cross_blocks_and_vertical_uses_frame(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "# Title\n\n- one\n- two\n\n1. first");
    caret_at(&editor, cx, 0, 5);
    keys(cx, "end right");
    let (leaf, offset) = editor.read_with(cx, |e, _| {
        let caret = e.model().caret().unwrap();
        let ix = e
            .model()
            .document()
            .leaves()
            .position(|l| l.id() == caret.block)
            .unwrap();
        (ix, caret.offset)
    });
    assert_eq!((leaf, offset), (1, 0));
    keys(cx, "down down");
    let kind = editor.read_with(cx, |e, _| e.model().document().leaves().count());
    assert_eq!(kind, 4);
    let at = editor.read_with(cx, |e, _| {
        let caret = e.model().caret().unwrap();
        e.model()
            .document()
            .leaves()
            .position(|l| l.id() == caret.block)
    });
    assert_eq!(at, Some(3), "down twice from `one` lands in `first`");
    keys(cx, "up");
    let at = editor.read_with(cx, |e, _| {
        let caret = e.model().caret().unwrap();
        e.model()
            .document()
            .leaves()
            .position(|l| l.id() == caret.block)
    });
    assert_eq!(at, Some(2));
}

#[gpui::test]
fn cross_block_selection_then_typing_joins(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "abc\n\ndef\n\nghi");
    caret_at(&editor, cx, 0, 1);
    keys(cx, "shift-down shift-right");
    let ranges = editor.read_with(cx, |e, _| e.selection_ranges().len());
    assert!(ranges >= 2, "selection spans blocks");
    type_text(cx, "X");
    let text = source(&editor, cx);
    assert!(text.starts_with("aX"), "{text}");
    assert!(text.ends_with("ghi"), "{text}");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "abc\n\ndef\n\nghi");
    keys(cx, "M-shift-z");
    assert_eq!(source(&editor, cx), text);
}

#[gpui::test]
fn typing_coalesces_and_undo_redo(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    type_text(cx, "abc");
    keys(cx, "left");
    type_text(cx, "X");
    assert_eq!(source(&editor, cx), "abXc");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "abc");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "");
    keys(cx, "M-shift-z M-shift-z");
    assert_eq!(source(&editor, cx), "abXc");
}

#[gpui::test]
fn ime_composition_is_one_undo_step(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "a");
    caret_at(&editor, cx, 0, 1);
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| {
            e.replace_and_mark_text_in_range(None, "n", None, window, cx);
            e.replace_and_mark_text_in_range(None, "ni", None, window, cx);
            assert_eq!(e.marked_text_range(window, cx), Some(1..3));
            e.replace_text_in_range(None, "你", window, cx);
            assert_eq!(e.marked_text_range(window, cx), None);
        })
    });
    draw(cx);
    assert_eq!(source(&editor, cx), "a你");
    let utf16 =
        cx.update(|window, cx| editor.update(cx, |e, cx| e.selected_text_range(false, window, cx)));
    assert_eq!(utf16.map(|s| s.range), Some(2..2));
    let bounds = cx.update(|window, cx| {
        editor.update(cx, |e, cx| {
            e.bounds_for_range(0..1, Default::default(), window, cx)
        })
    });
    assert!(bounds.is_some());
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "a");
}

#[gpui::test]
fn list_and_heading_commands(cx: &mut TestAppContext) {
    use crate::EditorCommand;
    let (editor, cx) = open(cx, "one\n\ntwo");
    editor.update(cx, |e, cx| {
        e.run(EditorCommand::ToggleList { ordered: false }, cx)
            .unwrap();
    });
    draw(cx);
    assert_eq!(source(&editor, cx), "- one\n\ntwo");
    caret_at(&editor, cx, 1, 0);
    editor.update(cx, |e, cx| {
        e.run(
            EditorCommand::SetBlockKind(BlockKind::Heading { level: 2 }),
            cx,
        )
        .unwrap();
    });
    draw(cx);
    assert_eq!(source(&editor, cx), "- one\n\n## two");
    // The list leaf is indented in the frame; the heading is not.
    editor.read_with(cx, |e, _| {
        let frame = e.frame.borrow();
        assert!(frame.leaves[0].bounds().left() > frame.leaves[1].bounds().left());
        assert!(frame.leaves[1].line_height() > frame.leaves[0].line_height());
    });
}

#[gpui::test]
fn mouse_click_and_drag_select(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "first block\n\nsecond block");
    let (a, b) = editor.read_with(cx, |e, _| {
        let f = e.frame.borrow();
        let l0 = &f.leaves[0];
        let l1 = &f.leaves[1];
        (
            l0.bounds().origin + gpui::point(px(1.), l0.line_height() / 2.),
            l1.bounds().origin + gpui::point(px(1000.), l1.line_height() / 2.),
        )
    });
    cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(b, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(b, MouseButton::Left, Modifiers::none());
    draw(cx);
    type_text(cx, "Z");
    assert_eq!(source(&editor, cx), "Z");
}

#[gpui::test]
fn long_document_reuses_projection_on_redraw_and_typing(cx: &mut TestAppContext) {
    let mut doc = String::new();
    for i in 0..1200 {
        match i % 4 {
            0 => doc.push_str(&format!("## Heading {i}\n\n")),
            1 => doc.push_str(&format!("- item {i} with **bold** and `code`\n\n")),
            2 => doc.push_str(&format!("1. ordered {i}\n\n")),
            _ => doc.push_str(&format!(
                "Paragraph {i} with *italic* text that wraps a little.\n\n"
            )),
        }
    }
    let (editor, cx) = open(cx, &doc);
    let leaves = editor.read_with(cx, |e, _| e.model().document().leaves().count());
    assert!(leaves >= 1000, "{leaves}");
    let before = editor.read_with(cx, |e, _| (e.projection.built(), e.projection.rebuilds));
    draw(cx);
    cx.update(|window, cx| {
        window.refresh();
        let _ = window.draw(cx);
    });
    let steady = editor.read_with(cx, |e, _| (e.projection.built(), e.projection.rebuilds));
    assert_eq!(before, steady, "steady frames do not re-project");
    caret_at(&editor, cx, 500, 0);
    type_text(cx, "x");
    let built = editor.read_with(cx, |e, _| e.projection.built()) - steady.0;
    assert!(built < leaves / 10, "typing rebuilt {built} nodes for {leaves} leaves");
    assert!(leaf_text(&editor, cx, 500).starts_with('x'));
}

fn events(
    editor: &Entity<BlockEditorState>,
    cx: &mut VisualTestContext,
) -> std::rc::Rc<std::cell::RefCell<usize>> {
    let count = std::rc::Rc::new(std::cell::RefCell::new(0));
    let c = count.clone();
    cx.update(|_, cx| {
        cx.subscribe(editor, move |_, event: &crate::BlockEditorEvent, _| {
            if matches!(event, crate::BlockEditorEvent::Changed { .. }) {
                *c.borrow_mut() += 1;
            }
        })
        .detach();
    });
    count
}

/// Loading must not autosave a preview, and the first edit must retain the tail.
#[gpui::test]
fn prepared_model_replaces_preview_without_losing_document_tail(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "preview");
    let changed = events(&editor, cx);
    let prepared = std::thread::spawn(|| {
        crate::BlockEditorModel::from_markdown(
            "first paragraph\n\n## 最后一节\n\n完整正文 [link][target]\n\n[target]: https://example.com",
            gpui_kit::base::text::MarkdownExtensions::default(),
        )
        .unwrap()
    })
    .join()
    .unwrap();
    editor.update(cx, |e, cx| {
        e.set_readonly(true, cx);
        e.set_model(prepared, cx);
        e.set_readonly(false, cx);
    });
    draw(cx);
    assert_eq!(*changed.borrow(), 0, "loading must not emit a document edit");
    type_text(cx, "edited ");
    let source = source(&editor, cx);
    assert!(source.starts_with("edited first paragraph"));
    assert!(source.contains("## 最后一节"));
    assert!(source.contains("https://example.com"));
    assert!(*changed.borrow() > 0, "typing must notify the host");
}

#[gpui::test]
fn unknown_viewport_does_not_lay_out_the_whole_document(cx: &mut TestAppContext) {
    let doc = "paragraph\n\n".repeat(2000);
    let (editor, cx) = open(cx, &doc);
    editor.update(cx, |e, cx| {
        // Exercise the same absence of viewport measurements as a cold open.
        e.cull.borrow_mut().visible = None;
        cx.notify();
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    editor.read_with(cx, |e, _| {
        let first = e.model().document().leaves().next().unwrap().id();
        let last = e.model().document().leaves().last().unwrap().id();
        assert!(e.frame.borrow().leaf(first).is_some());
        assert!(e.frame.borrow().leaf(last).is_none());
    });
}

/// Review P1: an empty composition must not leave an undo group open.
#[gpui::test]
fn empty_ime_mark_does_not_leak_undo_group(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "a");
    caret_at(&editor, cx, 0, 1);
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| {
            e.replace_and_mark_text_in_range(None, "", None, window, cx);
            assert!(!e.composition_open());
        })
    });
    type_text(cx, "b");
    keys(cx, "enter");
    type_text(cx, "c");
    assert_eq!(source(&editor, cx), "ab\n\nc");
    keys(cx, "M-z");
    assert_ne!(
        source(&editor, cx),
        "ab\n\nc",
        "undo works after an empty mark"
    );
}

#[gpui::test]
fn cancelled_ime_restores_text_and_closes_group(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "ab");
    caret_at(&editor, cx, 0, 2);
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| {
            e.replace_and_mark_text_in_range(None, "n", None, window, cx);
            e.replace_and_mark_text_in_range(None, "ni", None, window, cx);
            e.replace_and_mark_text_in_range(None, "", None, window, cx);
            assert!(!e.composition_open());
            assert_eq!(e.marked_text_range(window, cx), None);
        })
    });
    draw(cx);
    assert_eq!(source(&editor, cx), "ab");
    type_text(cx, "c");
    assert_eq!(source(&editor, cx), "abc");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "ab");
}

#[gpui::test]
fn ime_over_cross_block_selection(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "abc\n\ndef");
    editor.update(cx, |e, cx| {
        let ids: Vec<_> = e.model().document().leaves().map(|l| l.id()).collect();
        e.set_selection(
            BlockSelection::Text {
                anchor: BlockPosition::new(ids[0], 1),
                head: BlockPosition::new(ids[1], 2),
            },
            cx,
        )
        .unwrap();
    });
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| {
            e.replace_and_mark_text_in_range(None, "x", None, window, cx);
            assert_eq!(e.marked_text_range(window, cx), Some(1..2));
            e.replace_text_in_range(None, "X", window, cx);
            assert!(!e.composition_open());
        })
    });
    draw(cx);
    assert_eq!(source(&editor, cx), "aXf");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "abc\n\ndef");
}

pub(super) fn caret_text_and_kind(
    editor: &Entity<BlockEditorState>,
    cx: &VisualTestContext,
) -> (String, Option<BlockKind>) {
    editor.read_with(cx, |e, _| {
        let c = e.model().caret().unwrap();
        let leaf = e.model().document().block(c.block).unwrap();
        (
            leaf.text().unwrap_or("").to_string(),
            e.block_kind_at_caret(),
        )
    })
}

#[gpui::test]
fn input_rules_make_headings_and_lists(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    type_text(cx, "## ");
    type_text(cx, "Title");
    keys(cx, "enter");
    type_text(cx, "- ");
    type_text(cx, "item");
    assert_eq!(source(&editor, cx), "## Title\n\n- item");
}

#[gpui::test]
fn ordered_list_input_rule(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    type_text(cx, "1. ");
    type_text(cx, "first");
    assert_eq!(source(&editor, cx), "1. first");
}

#[gpui::test]
fn undo_reverts_input_rule_but_keeps_typed_marker(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    type_text(cx, "# ");
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        (String::new(), Some(BlockKind::Heading { level: 1 }))
    );
    keys(cx, "M-z");
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        ("# ".to_string(), Some(BlockKind::Paragraph))
    );
}

#[gpui::test]
fn no_change_event_on_noop_command(cx: &mut TestAppContext) {
    use crate::EditorCommand;
    let (editor, cx) = open(cx, "plain");
    let count = events(&editor, cx);
    editor.update(cx, |e, cx| {
        let _ = e.run(EditorCommand::Outdent, cx);
    });
    assert_eq!(*count.borrow(), 0);
    editor.update(cx, |e, cx| {
        e.run(EditorCommand::ToggleList { ordered: false }, cx)
            .unwrap();
    });
    assert_eq!(*count.borrow(), 1);
}

#[gpui::test]
fn ctrl_home_and_end_jump_to_the_document_edges(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "one\n\ntwo\n\nthree");
    caret_at(&editor, cx, 1, 1);
    keys(cx, "M-end");
    let caret = |editor: &Entity<BlockEditorState>, cx: &mut VisualTestContext| {
        editor.read_with(cx, |e, _| {
            let c = e.model().caret().unwrap();
            let ix = e
                .model()
                .document()
                .leaves()
                .position(|l| l.id() == c.block);
            (ix, c.offset)
        })
    };
    assert_eq!(caret(&editor, cx), (Some(2), 5));
    keys(cx, "M-home");
    assert_eq!(caret(&editor, cx), (Some(0), 0));
    keys(cx, "M-shift-end");
    editor.read_with(cx, |e, _| {
        assert!(
            matches!(e.selection(), BlockSelection::Text { anchor, head } if anchor != head),
            "extends to the end"
        );
    });
    type_text(cx, "X");
    assert_eq!(source(&editor, cx), "X");
}

#[gpui::test]
fn arrows_collapse_whole_block_selection(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "one\n\ntwo\n\nthree");
    editor.update(cx, |e, cx| {
        let ids: Vec<_> = e
            .model()
            .document()
            .root()
            .children()
            .map(|b| b.id())
            .collect();
        e.set_selection(
            BlockSelection::Blocks {
                anchor: ids[0],
                head: ids[1],
            },
            cx,
        )
        .unwrap();
    });
    keys(cx, "right");
    let caret = editor.read_with(cx, |e, _| {
        let c = e.model().caret().unwrap();
        let ix = e
            .model()
            .document()
            .leaves()
            .position(|l| l.id() == c.block);
        (ix, c.offset)
    });
    assert_eq!(caret, (Some(1), 3));
}

#[gpui::test]
fn backspace_and_delete_join_blocks(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "ab\n\ncd\n\nef");
    caret_at(&editor, cx, 1, 0);
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "abcd\n\nef");
    keys(cx, "end delete");
    assert_eq!(source(&editor, cx), "abcdef");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "abcd\n\nef");
}

#[gpui::test]
fn paste_multiline_splits_blocks(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "ab");
    caret_at(&editor, cx, 0, 1);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("X\nY".into()));
    keys(cx, "M-v");
    assert_eq!(source(&editor, cx), "aX\n\nYb");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "ab");
}

#[gpui::test]
fn readonly_blocks_edits_but_not_navigation(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "ab\n\ncd");
    editor.update(cx, |e, cx| e.set_readonly(true, cx));
    caret_at(&editor, cx, 0, 2);
    type_text(cx, "x");
    keys(cx, "backspace enter M-b");
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| {
            e.replace_and_mark_text_in_range(None, "n", None, window, cx)
        })
    });
    assert_eq!(source(&editor, cx), "ab\n\ncd");
    keys(cx, "right");
    let ix = editor.read_with(cx, |e, _| {
        let c = e.model().caret().unwrap();
        e.model()
            .document()
            .leaves()
            .position(|l| l.id() == c.block)
    });
    assert_eq!(ix, Some(1));
}

const TABLE_DOC: &str = "a\n\n| x | y |\n| --- | --- |\n| 1 | 2 |\n\nb";

/// Window point of `offset` in the `ix`-th document leaf (cells included).
pub(super) fn leaf_point(
    editor: &Entity<BlockEditorState>,
    cx: &mut VisualTestContext,
    ix: usize,
    offset: usize,
) -> gpui::Point<gpui::Pixels> {
    draw(cx);
    editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().nth(ix).unwrap().id();
        let b = e
            .frame
            .borrow()
            .caret_bounds(BlockPosition::new(id, offset), px(1.))
            .expect("leaf laid out");
        gpui::point(b.origin.x + px(1.), b.center().y)
    })
}

#[gpui::test]
fn fold_motion_reverses_without_jumping_or_placing_the_caret_in_the_body(cx: &mut TestAppContext) {
    let input = "> [!NOTE]+ Title\n> First paragraph\n>\n> Second paragraph\n\nFollowing block";
    let (editor, cx) = open(cx, input);
    let duration = crate::state::FoldMotion::DURATION;
    let fold = editor.read_with(cx, |e, _| e.model.doc.children(e.model.doc.root)[0]);
    let body = leaf_point(&editor, cx, 1, 5);
    let open_y = leaf_point(&editor, cx, 3, 0).y;
    caret_at(&editor, cx, 1, 5);

    editor.update(cx, |e, cx| e.toggle_fold(fold, cx));
    draw(cx);
    assert_eq!(caret_leaf(&editor, cx), Some(0));
    assert!((leaf_point(&editor, cx, 3, 0).y - open_y).abs() <= px(1.));

    cx.executor().advance_clock(duration / 2);
    draw(cx);
    let half_closed_y = leaf_point(&editor, cx, 3, 0).y;
    assert!(half_closed_y < open_y);
    cx.simulate_mouse_down(body, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(body, MouseButton::Left, Modifiers::none());
    assert_eq!(caret_leaf(&editor, cx), Some(0));

    editor.update(cx, |e, cx| e.toggle_fold(fold, cx));
    draw(cx);
    assert!((leaf_point(&editor, cx, 3, 0).y - half_closed_y).abs() <= px(1.));

    cx.executor().advance_clock(duration);
    draw(cx);
    assert!((leaf_point(&editor, cx, 3, 0).y - open_y).abs() <= px(1.));
    cx.simulate_mouse_down(body, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(body, MouseButton::Left, Modifiers::none());
    assert_eq!(caret_leaf(&editor, cx), Some(1));
    assert_eq!(source(&editor, cx), input);
}

#[gpui::test]
fn details_fold_animates_its_first_open_and_switches_instantly_with_reduced_motion(cx: &mut TestAppContext) {
    let input = "<details>\n<summary>Title</summary>\n\nBody paragraph\n\n</details>\n\nFollowing block";
    let (editor, cx) = open(cx, input);
    let duration = crate::state::FoldMotion::DURATION;
    let fold = editor.read_with(cx, |e, _| e.model.doc.children(e.model.doc.root)[0]);
    let closed_y = leaf_point(&editor, cx, 2, 0).y;

    editor.update(cx, |e, cx| e.toggle_fold(fold, cx));
    draw(cx);
    assert!((leaf_point(&editor, cx, 2, 0).y - closed_y).abs() <= px(1.));
    cx.executor().advance_clock(duration / 2);
    draw(cx);
    let half_open_y = leaf_point(&editor, cx, 2, 0).y;
    assert!(half_open_y > closed_y);

    cx.update(|_, cx| cx.set_reduce_motion(true));
    draw(cx);
    let open_y = leaf_point(&editor, cx, 2, 0).y;
    assert!(open_y > half_open_y);
    editor.update(cx, |e, cx| e.toggle_fold(fold, cx));
    draw(cx);
    assert!((leaf_point(&editor, cx, 2, 0).y - closed_y).abs() <= px(1.));
    assert_eq!(source(&editor, cx), input);
}

#[gpui::test]
fn table_cells_click_type_tab_and_cell_selection(cx: &mut TestAppContext) {
    // Leaves: a, x, y, 1, 2, b.
    let (editor, cx) = open(cx, TABLE_DOC);
    let original = source(&editor, cx);
    // Click in cell "1": a caret, not a node selection.
    let at = leaf_point(&editor, cx, 3, 1);
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert_eq!(caret_leaf(&editor, cx), Some(3));
    type_text(cx, "0");
    keys(cx, "M-b");
    type_text(cx, "B");
    assert!(
        source(&editor, cx).contains("| 10**B** | 2 |"),
        "{}",
        source(&editor, cx)
    );
    // Arrows cross cell boundaries: right into "2", up into "y", down back.
    keys(cx, "right");
    assert_eq!(caret_leaf(&editor, cx), Some(4));
    keys(cx, "up");
    assert_eq!(caret_leaf(&editor, cx), Some(2));
    keys(cx, "down");
    assert_eq!(caret_leaf(&editor, cx), Some(4));
    // Shift+Tab / Tab move between cells; Tab in the last cell adds a row.
    keys(cx, "shift-tab");
    assert_eq!(caret_leaf(&editor, cx), Some(3));
    keys(cx, "tab tab");
    let s = source(&editor, cx);
    assert!(s.contains("| 10**B** | 2 |\n|  |  |"), "{s}");
    type_text(cx, "n");
    assert_eq!(leaf_text(&editor, cx, 5), "n");
    keys(cx, "M-z M-z M-z M-z M-z");
    assert_eq!(source(&editor, cx), original);
    // Drag from "x" to "2": a cell selection; copy gives a table.
    let from = leaf_point(&editor, cx, 1, 0);
    let to = leaf_point(&editor, cx, 4, 1);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    assert!(editor.read_with(cx, |e, _| matches!(
        e.model().selection(),
        BlockSelection::Cells { .. }
    )));
    editor.read_with(cx, |e, _| {
        let bounds = e.selection_window_bounds().expect("selected cells have toolbar bounds");
        assert!(bounds.contains(&from));
        assert!(bounds.contains(&to));
        assert_eq!(e.selected_plain_text().as_deref(), Some("| x | y |\n| --- | --- |\n| 1 | 2 |"));
    });
    assert_eq!(editor.update(cx, |e, _| e.selection_ranges().len()), 4);
    keys(cx, "M-c");
    let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert_eq!(copied, "| x | y |\n| --- | --- |\n| 1 | 2 |");
    // Delete clears contents and keeps the table.
    keys(cx, "backspace");
    assert_eq!(
        source(&editor, cx),
        "a\n\n|  |  |\n| --- | --- |\n|  |  |\n\nb"
    );
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), original);
}

#[gpui::test]
fn backspace_after_table_selects_it_and_copy_round_trips(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, TABLE_DOC);
    let original = source(&editor, cx);
    let last = editor.read_with(cx, |e, _| e.model().document().leaves().count() - 1);
    caret_at(&editor, cx, last, 0);
    keys(cx, "backspace");
    assert_eq!(
        source(&editor, cx),
        original,
        "first Backspace only selects"
    );
    keys(cx, "M-c");
    let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert!(copied.starts_with("| x | y |"), "{copied:?}");
    assert!(original.contains(&copied));
    keys(cx, "M-x");
    assert_eq!(source(&editor, cx), "a\n\nb");
}

#[gpui::test]
fn edit_inside_big_list_avoids_rebuilding_the_whole_list(cx: &mut TestAppContext) {
    let doc: String = (0..1000).map(|i| format!("- item {i}\n")).collect();
    let (editor, cx) = open(cx, &doc);
    draw(cx);
    let steady = editor.read_with(cx, |e, _| e.projection.built());
    caret_at(&editor, cx, 500, 0);
    type_text(cx, "x");
    let after = editor.read_with(cx, |e, _| e.projection.built());
    assert!(after - steady < 100, "typing rebuilt {} nodes for 1000 items", after - steady);
    assert!(source(&editor, cx).contains("- xitem 500\n"));
}

#[gpui::test]
fn table_rows_are_cached_per_row(cx: &mut TestAppContext) {
    let (editor, cx) = open(
        cx,
        "| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n\nafter",
    );
    draw(cx);
    let steady = editor.read_with(cx, |e, _| e.projection.built());
    // Leaves: a, b, 1, 2, 3, 4, after. Typing into cell "3" rebuilds the
    // table and that one row.
    caret_at(&editor, cx, 4, 0);
    type_text(cx, "x");
    assert!(
        source(&editor, cx).contains("| x3 | 4 |"),
        "{}",
        source(&editor, cx)
    );
    let after = editor.read_with(cx, |e, _| e.projection.built());
    assert_eq!(after - steady, 2, "table + one row; other rows reused");
}

pub(super) fn caret_leaf(editor: &Entity<BlockEditorState>, cx: &VisualTestContext) -> Option<usize> {
    editor.read_with(cx, |e, _| {
        let c = e.model().caret()?;
        e.model()
            .document()
            .leaves()
            .position(|l| l.id() == c.block)
    })
}

/// Culling (light virtualization): only blocks near the viewport are laid
/// out, and up/down still walks every block, including culled ones.
#[gpui::test]
fn culled_blocks_are_navigable(cx: &mut TestAppContext) {
    let doc: String = (0..600).map(|i| format!("paragraph {i}\n\n")).collect();
    let doc = doc.trim_end().to_string();
    let (editor, cx) = open(cx, &doc);
    draw(cx);
    draw(cx);
    let rendered = editor.read_with(cx, |e, _| e.cull.borrow().rendered);
    assert!(rendered < 200, "laid out {rendered} of 600");
    caret_at(&editor, cx, 0, 0);
    for _ in 0..450 {
        keys(cx, "down");
    }
    assert_eq!(caret_leaf(&editor, cx), Some(450));
    draw(cx);
    // The caret's block is laid out and has geometry.
    assert!(editor.read_with(cx, |e, _| {
        let c = e.model().caret().unwrap();
        e.frame.borrow().leaf(c.block).is_some()
    }));
    for _ in 0..450 {
        keys(cx, "up");
    }
    assert_eq!(caret_leaf(&editor, cx), Some(0));
    // Typing far down edits the right block.
    caret_at(&editor, cx, 599, 0);
    type_text(cx, "x");
    assert!(source(&editor, cx).ends_with("xparagraph 599"));
}

/// A long top-level list is culled in chunks; up/down crosses culled items
/// and ordered numbering continues across chunks.
#[gpui::test]
fn long_list_is_culled_in_chunks_and_navigable(cx: &mut TestAppContext) {
    let doc: String = (0..1000)
        .map(|i| format!("{}. item {i}\n", i + 1))
        .collect();
    let (editor, cx) = open(cx, &doc);
    draw(cx);
    draw(cx);
    let rendered = editor.read_with(cx, |e, _| e.cull.borrow().rendered);
    assert!(rendered < 10, "laid out {rendered} chunks of ~32");
    caret_at(&editor, cx, 0, 0);
    for _ in 0..300 {
        keys(cx, "down");
    }
    assert_eq!(caret_leaf(&editor, cx), Some(300));
    type_text(cx, "x");
    assert!(source(&editor, cx).contains("301. xitem 300\n"));
}

pub(super) struct Scrolled(pub(super) Entity<BlockEditorState>, pub(super) gpui::ScrollHandle);

impl Render for Scrolled {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("scroll")
            .w(px(600.))
            .h(px(300.))
            .overflow_y_scroll()
            .track_scroll(&self.1)
            .child(BlockEditor::new(&self.0))
    }
}

/// With a scroll handle, moving the caret into a culled block scrolls it
/// into view once the block is laid out.
#[gpui::test]
fn caret_is_scrolled_into_view(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.update(crate::init_for_tests);
    let doc: String = (0..400).map(|i| format!("paragraph {i}\n\n")).collect();
    let handle = gpui::ScrollHandle::new();
    let scroll = handle.clone();
    let (root, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| {
            let mut state = BlockEditorState::new(window, cx).with_source(&doc);
            state.set_scroll_handle(scroll.clone());
            state
        });
        Scrolled(editor, scroll)
    });
    let editor = root.read_with(cx, |root, _| root.0.clone());
    cx.update(|window, cx| {
        let focus = editor.read(cx).focus_handle.clone();
        window.focus(&focus, cx);
    });
    draw(cx);
    draw(cx);
    let rendered = editor.read_with(cx, |e, _| e.cull.borrow().rendered);
    assert!(rendered < 100, "laid out {rendered} of 400");
    caret_at(&editor, cx, 0, 0);
    for _ in 0..200 {
        keys(cx, "down");
    }
    for _ in 0..4 {
        draw(cx);
    }
    assert_eq!(caret_leaf(&editor, cx), Some(200));
    let (caret, view) = editor.read_with(cx, |e, _| {
        let c = e.model().caret().unwrap();
        (e.frame.borrow().caret_bounds(c, px(1.)), handle.bounds())
    });
    let caret = caret.expect("caret block laid out");
    assert!(
        caret.top() >= view.top() - px(1.) && caret.bottom() <= view.bottom() + px(1.),
        "caret {caret:?} outside view {view:?}"
    );
    assert!(handle.offset().y < px(0.));
}

#[gpui::test]
fn a_single_navigation_selects_a_cold_hit_in_the_upper_viewport(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.update(crate::init_for_tests);
    let scroll = gpui::ScrollHandle::new();
    let handle = scroll.clone();
    let (root, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| {
            let mut state = BlockEditorState::new(window, cx).with_source("Preview");
            state.set_scroll_handle(scroll.clone());
            state
        });
        Scrolled(editor, scroll)
    });
    let editor = root.read_with(cx, |root, _| root.0.clone());
    draw(cx);

    let before = format!("{}\n\n", "Wrapping text before the hit. ".repeat(60));
    let text = format!("{}keyword\n\n{}", before.repeat(180), "after\n\n".repeat(80));
    editor.update(cx, |editor, cx| {
        let model = crate::BlockEditorModel::from_markdown(&text, Default::default()).unwrap();
        let hit = model.document().leaves().nth(180).unwrap().id();
        editor.set_model(model, cx);
        editor
            .navigate_to_selection(
                BlockSelection::Text {
                    anchor: BlockPosition::new(hit, 0),
                    head: BlockPosition::new(hit, "keyword".len()),
                },
                cx,
            )
            .unwrap();
    });
    // Deliver frames queued by the editor after the single navigation, while
    // the destination's neighborhood gets its first measured heights.
    draw(cx);
    assert!(cx.update(|window, cx| window.simulate_next_frame(cx)) > 0);
    draw(cx);
    cx.update(|window, cx| window.simulate_next_frame(cx));
    draw(cx);

    let (text, selection) = editor.read_with(cx, |editor, _| {
        (editor.selected_plain_text().unwrap(), editor.selection_window_bounds().unwrap())
    });
    let view = handle.bounds();
    assert_eq!(text, "keyword");
    assert!((selection.top() - (view.top() + view.size.height * 0.25)).abs() <= px(2.));
    assert!(selection.bottom() < view.bottom());
}

/// Phase 5 element-state reuse: a block culled while scrolled away keeps
/// its projected node and its shaped text, so scrolling back reshapes
/// nothing and rebuilds no node.
#[gpui::test]
fn scrolled_back_blocks_reuse_nodes_and_layouts(cx: &mut TestAppContext) {
    cx.update(crate::init_for_tests);
    let doc: String = (0..400).map(|i| format!("paragraph {i}\n\n")).collect();
    let handle = gpui::ScrollHandle::new();
    let scroll = handle.clone();
    let (root, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| {
            let mut state = BlockEditorState::new(window, cx).with_source(&doc);
            state.set_scroll_handle(scroll.clone());
            state
        });
        Scrolled(editor, scroll)
    });
    let editor = root.read_with(cx, |root, _| root.0.clone());
    for _ in 0..3 {
        draw(cx);
    }
    // Scroll far down (the top blocks get culled), then back to the top.
    handle.set_offset(gpui::point(px(0.), px(-6000.)));
    for _ in 0..3 {
        draw(cx);
    }
    let culled_top = editor.read_with(cx, |e, _| {
        // Block 1 (block 0 holds the caret and stays pinned).
        let second = e.model().document().leaves().nth(1).unwrap().id();
        e.frame.borrow().leaf(second).is_none()
    });
    assert!(culled_top, "the top blocks are culled while scrolled away");
    let built = editor.read_with(cx, |e, _| e.projection.built());
    handle.set_offset(gpui::point(px(0.), px(0.)));
    draw(cx);
    assert_eq!(
        editor.read_with(cx, |e, _| e.projection.built()),
        built,
        "no node rebuilt"
    );
}

/// Zero-frame-flash scroll anchoring: when an off-screen block above the
/// viewport grows taller on measurement, the visible anchor block stays
/// pinned at its exact window y while `ScrollHandle.offset.y` absorbs the delta.
#[gpui::test]
fn scroll_anchoring_pins_visible_block_when_above_height_changes(cx: &mut TestAppContext) {
    cx.update(crate::init_for_tests);
    let doc: String = (0..240)
        .map(|i| format!("paragraph {i} with enough body text to span a clear row\n\n"))
        .collect();
    let handle = gpui::ScrollHandle::new();
    let scroll = handle.clone();
    let (root, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| {
            let mut state = BlockEditorState::new(window, cx).with_source(&doc);
            state.set_scroll_handle(scroll.clone());
            state
        });
        Scrolled(editor, scroll)
    });
    let editor = root.read_with(cx, |root, _| root.0.clone());
    draw(cx);
    // Jump into the middle of the document and let the anchor settle.
    handle.set_offset(gpui::point(px(0.), px(-2800.)));
    draw(cx);
    draw(cx);

    let (anchor_id, before_screen_y, before_scroll_y) = editor.read_with(cx, |e, _| {
        let anchor_id = e.cull.borrow().anchor.expect("anchor recorded").0;
        let screen_y = e.frame.borrow().leaf(anchor_id).expect("anchor laid out").bounds().top();
        (anchor_id, screen_y, handle.offset().y)
    });
    // The first block holds the caret and stays laid out. Grow a culled block
    // between it and the viewport so the new height survives measurement.
    editor.read_with(cx, |e, _| {
        let mut cull = e.cull.borrow_mut();
        let ix = cull.first_viewport_unit / 2;
        let id = cull.index.unit(ix).id;
        assert!(e.frame.borrow().leaf(id).is_none());
        let height = cull.index.height(ix) + px(180.);
        cull.heights.insert(id, height);
        cull.index.set(id, height);
    });
    // A single draw must keep the visible anchor at the exact same screen Y!
    draw(cx);
    let (after_screen_y, after_scroll_y) = editor.read_with(cx, |e, _| {
        let screen_y = e.frame.borrow().leaf(anchor_id).expect("anchor laid out").bounds().top();
        (screen_y, handle.offset().y)
    });
    assert!(
        (after_screen_y - before_screen_y).abs() <= px(1.5),
        "anchor jumped on screen: before={before_screen_y:?} after={after_screen_y:?}"
    );
    assert!(
        ((after_scroll_y - before_scroll_y) - px(-180.)).abs() <= px(2.),
        "scroll offset did not absorb +180px above delta: before={before_scroll_y:?} after={after_scroll_y:?}"
    );
}
