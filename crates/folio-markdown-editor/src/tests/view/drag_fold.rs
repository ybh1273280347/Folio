use super::*;

const WD: &str = if cfg!(target_os = "macos") {
    "alt"
} else {
    "ctrl"
};

fn act(cx: &mut VisualTestContext, action: impl gpui::Action) {
    cx.update(|window, cx| window.dispatch_action(Box::new(action), cx));
    draw(cx);
}

fn caret_pos(editor: &Entity<BlockEditorState>, cx: &VisualTestContext) -> (usize, usize) {
    editor.read_with(cx, |e, _| {
        let c = e.model().caret().unwrap();
        let ix = e
            .model()
            .document()
            .leaves()
            .position(|l| l.id() == c.block)
            .unwrap();
        (ix, c.offset)
    })
}

#[gpui::test]
fn word_delete_in_a_paragraph_coalesces_and_undoes(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "hello brave world");
    caret_at(&editor, cx, 0, 11);
    keys(cx, &format!("{WD}-backspace"));
    assert_eq!(source(&editor, cx), "hello  world");
    caret_at(&editor, cx, 0, 6);
    // The caret move breaks coalescing: a separate undo step.
    keys(cx, &format!("{WD}-delete"));
    assert_eq!(source(&editor, cx), "hello ");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "hello  world");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "hello brave world");
}

#[gpui::test]
fn consecutive_word_deletes_are_one_undo_step(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "one two three four");
    caret_at(&editor, cx, 0, 13);
    keys(cx, &format!("{WD}-backspace {WD}-backspace"));
    assert_eq!(source(&editor, cx), "one  four");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "one two three four");
}

#[gpui::test]
fn line_deletes_are_their_own_undo_step(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "alpha beta gamma");
    caret_at(&editor, cx, 0, 10);
    act(cx, crate::state::DeleteToLineStart);
    assert_eq!(source(&editor, cx), " gamma");
    act(cx, crate::state::DeleteToLineEnd);
    assert_eq!(source(&editor, cx), "");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), " gamma");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "alpha beta gamma");
}

#[gpui::test]
fn a_selection_is_all_any_delete_shortcut_removes(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "hello world");
    for run in 0..4 {
        editor.update(cx, |e, cx| {
            let id = e.model().document().leaves().next().unwrap().id();
            e.set_selection(
                BlockSelection::Text {
                    anchor: BlockPosition::new(id, 2),
                    head: BlockPosition::new(id, 4),
                },
                cx,
            )
            .unwrap();
        });
        match run {
            0 => keys(cx, &format!("{WD}-backspace")),
            1 => keys(cx, &format!("{WD}-delete")),
            2 => act(cx, crate::state::DeleteToLineStart),
            _ => act(cx, crate::state::DeleteToLineEnd),
        }
        assert_eq!(source(&editor, cx), "heo world");
        keys(cx, "M-z");
        assert_eq!(source(&editor, cx), "hello world");
    }
}

/// At a block's start, word and line deletes are a plain Backspace (join,
/// lift, heading to paragraph), and Delete-forward at the end a plain Delete.
#[gpui::test]
fn at_block_edges_the_shortcuts_are_plain_backspace_and_delete(cx: &mut TestAppContext) {
    let cases: [(&str, usize, usize, bool); 6] = [
        ("one\n\ntwo", 1, 0, false),
        ("# Title", 0, 0, false),
        ("intro\n\n## Title", 1, 0, false),
        ("- a\n- b", 1, 0, false),
        ("> quoted\n\nafter", 0, 0, false),
        ("one\n\ntwo", 0, 3, true),
    ];
    for (src, leaf, off, forward) in cases {
        let plain = {
            let (editor, cx) = open(cx, src);
            caret_at(&editor, cx, leaf, off);
            keys(cx, if forward { "delete" } else { "backspace" });
            source(&editor, cx)
        };
        assert_ne!(plain, src);
        for run in 0..2 {
            let (editor, cx) = open(cx, src);
            caret_at(&editor, cx, leaf, off);
            match (run, forward) {
                (0, false) => keys(cx, &format!("{WD}-backspace")),
                (0, true) => keys(cx, &format!("{WD}-delete")),
                (_, false) => act(cx, crate::state::DeleteToLineStart),
                (_, true) => act(cx, crate::state::DeleteToLineEnd),
            }
            assert_eq!(source(&editor, cx), plain, "{src:?} run {run}");
        }
    }
}

#[gpui::test]
fn word_and_line_deletes_inside_headings_lists_and_quotes(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "# Hello world");
    caret_at(&editor, cx, 0, 6);
    act(cx, crate::state::DeleteToLineStart);
    assert_eq!(source(&editor, cx), "# world");

    let (editor, cx) = open(cx, "- one two three\n- next");
    caret_at(&editor, cx, 0, 7);
    keys(cx, &format!("{WD}-backspace"));
    assert_eq!(source(&editor, cx), "- one  three\n- next");
    act(cx, crate::state::DeleteToLineEnd);
    assert_eq!(source(&editor, cx), "- one \n- next");

    let (editor, cx) = open(cx, "> one two\n\nafter");
    caret_at(&editor, cx, 0, 4);
    act(cx, crate::state::DeleteToLineStart);
    assert_eq!(source(&editor, cx), "> two\n\nafter");
    keys(cx, &format!("{WD}-delete"));
    assert_eq!(caret_pos(&editor, cx), (0, 0));
}

#[gpui::test]
fn code_block_lines_are_newline_lines(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "```\nab cd\nef gh\n```");
    caret_at(&editor, cx, 0, 11);
    act(cx, crate::state::DeleteToLineStart);
    assert_eq!(source(&editor, cx), "```\nab cd\n\n```");
    // At a code line's start: a plain Backspace (removes the newline).
    act(cx, crate::state::DeleteToLineStart);
    assert_eq!(source(&editor, cx), "```\nab cd\n```");
    caret_at(&editor, cx, 0, 2);
    act(cx, crate::state::DeleteToLineEnd);
    assert_eq!(source(&editor, cx), "```\nab\n```");

    let (editor, cx) = open(cx, "```\nab cd\nef gh\n```");
    caret_at(&editor, cx, 0, 2);
    act(cx, crate::state::DeleteToLineEnd);
    assert_eq!(source(&editor, cx), "```\nab\nef gh\n```");
    caret_at(&editor, cx, 0, 2);
    keys(cx, &format!("{WD}-backspace"));
    assert_eq!(source(&editor, cx), "```\n\nef gh\n```");
}

#[gpui::test]
fn table_cell_deletes_stay_in_the_cell(cx: &mut TestAppContext) {
    let src = "| ab cd | x |\n| --- | --- |\n| y | z |";
    let (editor, cx) = open(cx, src);
    caret_at(&editor, cx, 0, 5);
    keys(cx, &format!("{WD}-backspace"));
    assert_eq!(leaf_text(&editor, cx, 0), "ab ");
    keys(cx, &format!("{WD}-backspace"));
    assert_eq!(source(&editor, cx), "|  | x |\n| --- | --- |\n| y | z |");
    let emptied = source(&editor, cx);
    // At the cell's edges: nothing, never a join.
    keys(cx, &format!("{WD}-backspace {WD}-delete"));
    act(cx, crate::state::DeleteToLineStart);
    act(cx, crate::state::DeleteToLineEnd);
    assert_eq!(source(&editor, cx), emptied);
    assert_eq!(caret_pos(&editor, cx), (0, 0));

    let (editor, cx) = open(cx, src);
    for (leaf, off) in [(1, 0), (1, 1), (0, 5), (2, 0)] {
        caret_at(&editor, cx, leaf, off);
        if off == 0 {
            keys(cx, &format!("{WD}-backspace"));
            act(cx, crate::state::DeleteToLineStart);
        } else {
            keys(cx, &format!("{WD}-delete"));
            act(cx, crate::state::DeleteToLineEnd);
        }
        assert_eq!(source(&editor, cx), src, "cell {leaf} at {off}");
    }
    // Inside a cell, line deletes take the cell's text on that side.
    caret_at(&editor, cx, 0, 2);
    act(cx, crate::state::DeleteToLineEnd);
    assert_eq!(source(&editor, cx), "| ab | x |\n| --- | --- |\n| y | z |");
}

#[gpui::test]
fn word_deletes_stop_at_atoms_and_ignore_marks(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "a b![pic](x.png)cd ef");
    // Text: "a b" U+FFFC "cd ef"; caret after "cd".
    caret_at(&editor, cx, 0, 8);
    keys(cx, &format!("{WD}-backspace"));
    assert_eq!(source(&editor, cx), "a b![pic](x.png) ef");
    keys(cx, &format!("{WD}-backspace"));
    assert_eq!(source(&editor, cx), "a b ef");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "a b![pic](x.png)cd ef");
    caret_at(&editor, cx, 0, 2);
    keys(cx, &format!("{WD}-delete"));
    assert_eq!(source(&editor, cx), "a ![pic](x.png)cd ef");
    keys(cx, &format!("{WD}-delete"));
    assert_eq!(source(&editor, cx), "a cd ef");

    // A word split across marks goes as one word; the marks of what stays
    // are kept.
    let (editor, cx) = open(cx, "x ab**cd** **ef**");
    caret_at(&editor, cx, 0, 6);
    keys(cx, &format!("{WD}-backspace"));
    assert_eq!(source(&editor, cx), "x  **ef**");
}

#[gpui::test]
fn line_deletes_follow_the_visual_line(cx: &mut TestAppContext) {
    let long = "word ".repeat(60);
    let long = long.trim_end();
    let (editor, cx) = open(cx, long);
    caret_at(&editor, cx, 0, 0);
    keys(cx, "end");
    let (_, first_end) = caret_pos(&editor, cx);
    assert!(first_end > 0 && first_end < long.len());
    let at = first_end + 12;
    caret_at(&editor, cx, 0, at);
    act(cx, crate::state::DeleteToLineStart);
    let after = source(&editor, cx);
    let removed = long.len() - after.len();
    assert!(removed > 0 && removed <= 13, "removed {removed}");
    assert!(after.starts_with(&long[..first_end]));
    assert_eq!(&after[at - removed..], &long[at..]);

    let (editor, cx) = open(cx, long);
    caret_at(&editor, cx, 0, 3);
    act(cx, crate::state::DeleteToLineEnd);
    let after = source(&editor, cx);
    assert!(after.starts_with("wor"));
    assert!(
        after.len() > long.len() / 2,
        "only the first visual line goes"
    );
}

#[gpui::test]
fn paragraph_motion_goes_to_block_edges(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "ab\n\ncd");
    caret_at(&editor, cx, 0, 1);
    act(cx, crate::state::MoveParagraphEnd);
    assert_eq!(caret_pos(&editor, cx), (0, 2));
    act(cx, crate::state::MoveParagraphEnd);
    assert_eq!(caret_pos(&editor, cx), (1, 2));
    act(cx, crate::state::MoveParagraphStart);
    assert_eq!(caret_pos(&editor, cx), (1, 0));
    act(cx, crate::state::MoveParagraphStart);
    assert_eq!(caret_pos(&editor, cx), (0, 0));
    act(cx, crate::state::SelectParagraphEnd);
    editor.read_with(cx, |e, _| match e.selection() {
        BlockSelection::Text { anchor, head } => {
            assert_eq!((anchor.offset, head.offset), (0, 2));
        }
        other => panic!("{other:?}"),
    });
}

#[gpui::test]
fn existing_home_end_bindings_cover_line_motion(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "one two");
    caret_at(&editor, cx, 0, 3);
    keys(cx, "shift-end");
    editor.read_with(cx, |e, _| match e.selection() {
        BlockSelection::Text { anchor, head } => {
            assert_eq!((anchor.offset, head.offset), (3, 7));
        }
        other => panic!("{other:?}"),
    });
    keys(cx, "home");
    assert_eq!(caret_pos(&editor, cx), (0, 0));
}

/// D21 review: word deletes coalesce with each other, never with plain
/// Backspace / Delete.
#[gpui::test]
fn word_deletes_do_not_coalesce_with_plain_deletes(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "one two three four");
    caret_at(&editor, cx, 0, 18);
    keys(
        cx,
        &format!("backspace {WD}-backspace {WD}-backspace backspace"),
    );
    assert_eq!(source(&editor, cx), "one two");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "one two ");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "one two three fou");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "one two three four");

    let (editor, cx) = open(cx, "one two three");
    caret_at(&editor, cx, 0, 0);
    keys(cx, &format!("delete {WD}-delete"));
    assert_eq!(source(&editor, cx), " two three");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "ne two three");
}

#[cfg(not(target_os = "macos"))]
#[gpui::test]
fn ctrl_up_and_down_move_by_paragraph(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "ab\n\ncd");
    caret_at(&editor, cx, 0, 1);
    keys(cx, "ctrl-down ctrl-down");
    assert_eq!(caret_pos(&editor, cx), (1, 2));
    keys(cx, "ctrl-up");
    assert_eq!(caret_pos(&editor, cx), (1, 0));
    keys(cx, "ctrl-shift-up");
    assert_eq!(caret_pos(&editor, cx), (0, 0));
    editor.read_with(cx, |e, _| match e.selection() {
        BlockSelection::Text { anchor, head } => assert_ne!(anchor, head),
        other => panic!("{other:?}"),
    });
}

// ---- D22: drag to reorder --------------------------------------------------

fn top_bounds(
    editor: &Entity<BlockEditorState>,
    cx: &VisualTestContext,
) -> Vec<gpui::Bounds<Pixels>> {
    editor.read_with(cx, |e, _| {
        e.top_level_bounds()
            .into_iter()
            .map(|(_, _, b)| b)
            .collect()
    })
}

/// D22 after review: only tables and code blocks have drag handles; their
/// edge shows the open hand, a drag shows the drop line, a drop is one undo
/// step.
#[gpui::test]
fn dragging_a_code_block_by_its_handle_with_a_drop_indicator(cx: &mut TestAppContext) {
    let src = "first\n\n## second\n\n```\ncode\n```\n\nfourth";
    let (editor, cx) = open(cx, src);
    let b = top_bounds(&editor, cx);
    assert_eq!(b.len(), 4);
    let start = gpui::point(b[2].left() - px(4.), b[2].center().y);
    cx.simulate_mouse_move(start, None, Modifiers::none());
    draw(cx);
    assert!(
        editor.read_with(cx, |e, _| e.grip_hover),
        "open hand on the handle"
    );
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    let over = gpui::point(b[0].center().x, (b[0].bottom() + b[1].top()) / 2.);
    cx.simulate_mouse_move(over, Some(MouseButton::Left), Modifiers::none());
    draw(cx);
    let line = editor
        .read_with(cx, |e, _| e.drop_indicator())
        .expect("a drop indicator while dragging");
    assert!(line.top() > b[0].bottom() - px(1.) && line.bottom() < b[1].top() + px(1.));
    cx.simulate_mouse_up(over, MouseButton::Left, Modifiers::none());
    draw(cx);
    assert_eq!(
        source(&editor, cx),
        "first\n\n```\ncode\n```\n\n## second\n\nfourth"
    );
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), src);
}

#[gpui::test]
fn text_blocks_have_no_drag_handle(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "first\n\n- item\n\n> quote\n\n# head");
    for b in top_bounds(&editor, cx) {
        let at = gpui::point(b.left() - px(4.), b.center().y);
        assert!(editor.read_with(cx, |e, _| e.drag_handle_at(at).is_none()));
        let inside = gpui::point(b.left() + px(2.), b.center().y);
        cx.simulate_mouse_down(inside, MouseButton::Left, Modifiers::none());
        let far = gpui::point(inside.x, inside.y + px(60.));
        cx.simulate_mouse_move(far, Some(MouseButton::Left), Modifiers::none());
        cx.simulate_mouse_up(far, MouseButton::Left, Modifiers::none());
        draw(cx);
        assert!(editor.read_with(cx, |e, _| e.block_drag.is_none() && !e.grip_hover));
        assert_eq!(source(&editor, cx), "first\n\n- item\n\n> quote\n\n# head");
    }
}

#[gpui::test]
fn dragging_a_table_by_its_handle_moves_it_whole(cx: &mut TestAppContext) {
    let src = "a\n\n| x | y |\n| --- | --- |\n| 1 | 2 |\n\nb";
    let (editor, cx) = open(cx, src);
    let b = top_bounds(&editor, cx);
    assert_eq!(b.len(), 3);
    let table = editor.read_with(cx, |e, _| e.frame.borrow().grids[0].table);
    let start = gpui::point(b[1].left() - px(16.), b[1].center().y);
    editor.update(cx, |e, _| e.arm_top_block_drag(table, start));
    let over = gpui::point(b[0].center().x, b[0].top() + px(1.));
    cx.simulate_mouse_move(over, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(over, MouseButton::Left, Modifiers::none());
    draw(cx);
    assert_eq!(
        source(&editor, cx),
        "| x | y |\n| --- | --- |\n| 1 | 2 |\n\na\n\nb"
    );
}

/// Richard (8 Nov 2026): type the closing delimiter first, move back, type
/// the opening one. Word and phrase, every mark, Unicode, and undo.
#[gpui::test]
fn inline_mark_rules_fire_closing_first(cx: &mut TestAppContext) {
    for (typed, back, delim, expected, plain) in [
        ("a word`", 5, "`", "a `word`", "a word"),
        ("a two words`", 10, "`", "a `two words`", "a two words"),
        ("a café ünï*", 9, "*", "a *café ünï*", "a café ünï"),
        ("a bold**", 6, "**", "a **bold**", "a bold"),
        ("a gone~~", 6, "~~", "a ~~gone~~", "a gone"),
    ] {
        let (editor, cx) = open(cx, "");
        type_chars(cx, typed);
        assert_eq!(leaf_text(&editor, cx, 0), typed, "no early rule: {typed}");
        keys(cx, &vec!["left"; back].join(" "));
        type_chars(cx, delim);
        assert_eq!(source(&editor, cx), expected, "{typed}");
        assert_eq!(leaf_text(&editor, cx, 0), plain, "delimiters dropped");
        // The caret stays in front of the span; typing there is unmarked.
        type_text(cx, "z");
        assert_eq!(
            source(&editor, cx),
            format!("a z{}", &expected[2..]),
            "{typed}"
        );
        keys(cx, "M-z");
        assert_eq!(source(&editor, cx), expected);
        keys(cx, "M-z");
        let restored = format!("a {delim}{}", &typed[2..]);
        assert_eq!(
            leaf_text(&editor, cx, 0),
            restored,
            "undo restores the delimiters"
        );
        keys(cx, "M-shift-z");
        assert_eq!(source(&editor, cx), expected, "redo");
    }
}

/// Closing-first stays literal where it should: inside words, escaped,
/// unmatched, space-padded, in code, and half of a `**` run.
#[gpui::test]
fn closing_first_rules_leave_literal_punctuation(cx: &mut TestAppContext) {
    for (src, offset, typed, want) in [
        ("ab*", 1, "*", "a*b*"),       // opening inside a word
        ("a b*c", 2, "*", "a *b*c"),   // closing inside a word
        ("a \\b*", 3, "*", "a \\*b*"), // escaped opening (typed after `\`)
        ("a b", 2, "*", "a *b"),       // nothing to close
        ("a  b*", 2, "*", "a * b*"),   // space-padded content
        ("a b**", 2, "*", "a *b**"),   // first star of a bold pair waits
    ] {
        let (editor, cx) = open(cx, "");
        type_chars(cx, src);
        caret_at(&editor, cx, 0, offset);
        type_chars(cx, typed);
        assert_eq!(leaf_text(&editor, cx, 0), want, "{src}");
    }
    let (editor, cx) = open(cx, "`a b*`");
    caret_at(&editor, cx, 0, 2);
    type_chars(cx, "*");
    assert_eq!(source(&editor, cx), "`a *b*`", "inside inline code");
}

#[gpui::test]
fn code_block_preview_uses_full_leaf_bounds(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "```mermaid\ngraph TD\n  A --> B\n```");
    editor.update(cx, |editor, cx| {
        editor.set_code_block_preview(
            "MERMAID".into(),
            |_, _, _, _, _, _| div().h(px(96.)).into_any_element(),
            cx,
        );
    });
    draw(cx);
    let (bounds, left, right) = editor.read_with(cx, |editor, _| {
        let id = editor.model().document().leaves().next().unwrap().id();
        let len = editor.model().document().block(id).unwrap().text().unwrap().len();
        let frame = editor.frame.borrow();
        let leaf = frame.leaf(id).unwrap();
        (leaf.bounds(), leaf.caret_point(0), leaf.caret_point(len))
    });
    assert_eq!(left.x, bounds.left());
    assert_eq!(right.x, bounds.right());
}

#[gpui::test]
fn code_block_preview_enters_and_exits_source_mode(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "```mermaid\ngraph TD\n  A --> B\n```");
    editor.update(cx, |editor, cx| {
        editor.set_code_block_preview(
            "mermaid".into(),
            |_, _, _, _, _, _| div().h(px(96.)).into_any_element(),
            cx,
        );
    });
    draw(cx);
    let at = editor.read_with(cx, |editor, _| {
        editor.frame.borrow().leaves.first().unwrap().bounds().center()
    });
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    draw(cx);
    assert!(editor.read_with(cx, |editor, _| matches!(
        editor.model().selection(),
        BlockSelection::Blocks { .. }
    )));
    keys(cx, "enter");
    assert!(editor.read_with(cx, |editor, _| editor.code_preview_source.is_some()));
    keys(cx, "escape");
    assert!(editor.read_with(cx, |editor, _| {
        editor.code_preview_source.is_none()
            && matches!(editor.model().selection(), BlockSelection::Blocks { .. })
    }));
}

#[gpui::test]
fn code_preview_registration_and_shift_selection_keep_preview_state(cx: &mut TestAppContext) {
    let (editor, cx) = open(
        cx,
        "```mermaid\nfirst\n```\n\n```mermaid\nsecond\n```",
    );
    editor.update(cx, |editor, cx| {
        editor.set_code_block_preview(
            "MERMAID".into(),
            |_, _, _, _, _, _| div().h(px(96.)).into_any_element(),
            cx,
        );
    });
    let ids = editor.read_with(cx, |editor, _| {
        editor.model().document().leaves().map(|leaf| leaf.id()).collect::<Vec<_>>()
    });
    assert!(editor.read_with(cx, |editor, _| matches!(
        editor.model().selection(),
        BlockSelection::Blocks { .. }
    )));
    editor.update(cx, |editor, cx| {
        editor.select_code_preview(ids[1], false, cx);
        editor.select_code_preview(ids[0], true, cx);
    });
    assert!(editor.read_with(cx, |editor, _| matches!(
        editor.model().selection(),
        BlockSelection::Blocks { anchor, head } if *anchor == ids[1] && *head == ids[0]
    )));
    editor.update(cx, |editor, cx| {
        editor
            .set_selection(
                BlockSelection::caret(BlockPosition::new(ids[0], 0)),
                cx,
            )
            .unwrap();
    });
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.code_preview_source),
        Some(ids[0])
    );
    editor.update(cx, |editor, cx| {
        editor
            .set_selection(
                BlockSelection::caret(BlockPosition::new(ids[1], 0)),
                cx,
            )
            .unwrap();
    });
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.code_preview_source),
        Some(ids[1])
    );
    editor.update(cx, |editor, cx| editor.set_readonly(true, cx));
    assert!(editor.read_with(cx, |editor, _| {
        editor.code_preview_source.is_none()
            && matches!(editor.model().selection(), BlockSelection::Blocks { .. })
    }));
}

#[gpui::test]
fn frontmatter_preview_does_not_auto_select_on_open(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "---\ntags: [a]\n---\n\nHello body");
    editor.update(cx, |editor, cx| {
        editor.set_frontmatter_preview(
            |_, _, _, _, _, _| div().h(px(48.)).into_any_element(),
            cx,
        );
    });
    let (first_body_leaf, selection) = editor.read_with(cx, |editor, _| {
        let leaves: Vec<_> = editor.model().document().leaves().map(|l| l.id()).collect();
        (leaves[1], editor.model().selection().clone())
    });
    assert_eq!(
        selection,
        BlockSelection::caret(BlockPosition::new(first_body_leaf, 0))
    );

    editor.update(cx, |editor, cx| {
        editor.set_source("---\ntags: [a]\n---\n", cx).unwrap();
    });
    assert!(editor.read_with(cx, |editor, _| {
        !matches!(editor.model().selection(), BlockSelection::Blocks { .. })
    }));
}

#[gpui::test]
fn table_bottom_add_row_pill_does_not_overlap_following_paragraph(cx: &mut TestAppContext) {
    let (editor, cx) = open(
        cx,
        "| A | B |\n| --- | --- |\n| 1 | 2 |\n\nFollowing paragraph line.",
    );
    let (grid, next_para_bounds) = editor.read_with(cx, |e, _| {
        let f = e.frame.borrow();
        let grid = f.grids[0].clone();
        let root_children = e.model.doc.children(e.model.doc.root);
        let para_id = root_children[1];
        let para_bounds = f.leaf(para_id).expect("following paragraph leaf").bounds();
        (grid, para_bounds)
    });

    // Hovering near the bottom border reveals the centered compact pill without
    // intruding into the paragraph line below.
    let near_bottom = gpui::point(grid.bounds.center().x, grid.bounds.bottom() + px(2.));
    let areas = editor.read_with(cx, |e, _| e.table_add_areas_at(near_bottom));
    assert_eq!(areas.len(), 1);
    let pill = areas[0];
    assert!(
        pill.bounds.bottom() < next_para_bounds.top(),
        "pill bottom {:?} should stay above following paragraph top {:?}",
        pill.bounds.bottom(),
        next_para_bounds.top()
    );
    assert!(pill.bounds.size.width <= px(28.));
    assert!(pill.guide.is_some());

    // Hovering over the following paragraph must neither trigger the add-row pill
    // nor steal clicks from the paragraph.
    let on_para = next_para_bounds.center();
    editor.read_with(cx, |e, _| {
        assert!(
            e.table_add_areas_at(on_para).is_empty(),
            "hovering following paragraph should not show table add-row pill"
        );
        assert!(e.table_add_area_hit(on_para).is_none());
    });

    // Clicking the centered pill appends a new row.
    let rows_before = editor.read_with(cx, |e, _| e.model.doc.children(grid.table).len());
    let clicked = editor.update(cx, |e, cx| e.click_table_add_area(pill.bounds.center(), cx));
    assert!(clicked);
    let rows_after = editor.read_with(cx, |e, _| e.model.doc.children(grid.table).len());
    assert_eq!(rows_after, rows_before + 1);
}

#[gpui::test]
fn external_text_drop_inside_block_inserts_plain_text(cx: &mut TestAppContext) {
    let src = "hello world\n\nsecond";
    let (editor, cx) = open(cx, src);
    let b = top_bounds(&editor, cx);
    assert_eq!(b.len(), 2);

    // Dragging over the tail of the first paragraph picks Inline (not BlockGap).
    let tail = gpui::point(b[0].right() - px(4.), b[0].center().y);

    // Dropping "# literal" inside/at-tail inserts literal plain text without heading conversion.
    let ok = editor
        .update(cx, |e, cx| e.drop_external_text(tail, " # literal", cx))
        .expect("inline drop succeeds");
    assert!(ok);
    assert!(editor.read_with(cx, |e, _| e.block_drop_settle.is_none()));
    assert_eq!(source(&editor, cx), "hello world # literal\n\nsecond");

    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), src);
}

#[gpui::test]
fn external_text_drop_between_blocks_parses_markdown_and_settles(cx: &mut TestAppContext) {
    let src = "first\n\nsecond";
    let (editor, cx) = open(cx, src);
    let b = top_bounds(&editor, cx);
    assert_eq!(b.len(), 2);

    let gap_pt = gpui::point(b[0].center().x, (b[0].bottom() + b[1].top()) / 2.);

    let ok = editor
        .update(cx, |e, cx| {
            e.drop_external_text(gap_pt, "# Inserted Heading\n\n- bullet", cx)
        })
        .expect("block gap drop succeeds");
    assert!(ok);
    assert!(editor.read_with(cx, |e, _| e.block_drop_settle.is_some()));
    assert_eq!(
        source(&editor, cx),
        "first\n\n# Inserted Heading\n\n- bullet\n\nsecond"
    );

    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), src);
}

#[gpui::test]
fn external_text_drop_in_blank_document_parses_markdown_blocks(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    let b = top_bounds(&editor, cx);
    assert_eq!(b.len(), 1);

    let pt = gpui::point(b[0].center().x, b[0].top() + px(1.));

    let ok = editor
        .update(cx, |e, cx| e.drop_external_text(pt, "## Title\n\nBody", cx))
        .expect("blank doc block drop succeeds");
    assert!(ok);
    assert_eq!(source(&editor, cx), "## Title\n\nBody");
}

#[gpui::test]
fn right_beside_block_drag_card_follows_pointer_past_edge_and_splits_columns(cx: &mut TestAppContext) {
    let src = "left target\n\ndragged block";
    let (editor, cx) = open(cx, src);
    let b = top_bounds(&editor, cx);
    assert_eq!(b.len(), 2);
    let content = editor
        .read_with(cx, |e, _| e.content_window_bounds())
        .expect("content bounds");
    let dragged_id = editor.read_with(cx, |e, _| e.model.doc.children(e.model.doc.root)[1]);

    // Arm drag at the left handle side of the second block and activate drag.
    let start = gpui::point(content.left() - px(16.), b[1].center().y);
    editor.update(cx, |e, _| e.arm_top_block_drag(dragged_id, start));
    cx.simulate_mouse_move(
        gpui::point(content.left() + px(24.), b[0].center().y),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    draw(cx);

    // Drag smoothly from left -> center -> right edge -> outer right slack.
    // The full-width preview origin tracks the pointer 1:1 even past the viewport edge.
    let checkpoints = [
        gpui::point(content.left() + px(24.), b[0].center().y),
        gpui::point(content.center().x, b[0].center().y),
        gpui::point(content.right() - px(12.), b[0].center().y),
        gpui::point(content.right() + px(30.), b[0].center().y),
    ];
    let mut prev_card_left: Option<Pixels> = None;
    for pt in checkpoints {
        cx.simulate_mouse_move(pt, Some(MouseButton::Left), Modifiers::none());
        draw(cx);
        let (card_origin, card_w) = editor.read_with(cx, |e, _| {
            let drag = e.block_drag.as_ref().expect("active drag");
            (
                crate::state::block_drag_card_origin(drag.current, drag.grab_offset, 1.),
                drag.width.clamp(px(180.), px(820.)),
            )
        });
        assert!(
            card_w >= px(500.),
            "full-width drag preview {:?} should retain block width",
            card_w
        );
        if let Some(prev) = prev_card_left {
            assert!(
                card_origin.x > prev,
                "card origin {:?} should advance monotonically past {:?}",
                card_origin.x,
                prev
            );
        }
        prev_card_left = Some(card_origin.x);
    }

    // Even in outer right slack (`content.right() + 30px`), drop indicator and
    // new-column dashed preview zone remain active.
    let (has_line, preview_is_new_col) = editor.read_with(cx, |e, _| {
        (
            e.drop_indicator().is_some(),
            e.drop_preview_zone().is_some_and(|(_, _, is_new)| is_new),
        )
    });
    assert!(has_line, "drop indicator should stay active at right slack");
    assert!(preview_is_new_col, "new-column preview zone should stay active");

    // Releasing splits into 2 columns with dragged block on the right.
    let release = *checkpoints.last().unwrap();
    cx.simulate_mouse_up(release, MouseButton::Left, Modifiers::none());
    draw(cx);
    let out = source(&editor, cx);
    assert!(
        out.contains(":::: {.columns}"),
        "expected 2-column split, got:\n{out}"
    );
    let left_pos = out.find("left target").unwrap();
    let right_pos = out.find("dragged block").unwrap();
    assert!(left_pos < right_pos, "dragged block should land on the right:\n{out}");

    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), src);
}

#[gpui::test]
fn link_hover_is_suppressed_when_occluded_by_modal_overlay(cx: &mut TestAppContext) {
    struct OccludedRoot {
        editor: Entity<BlockEditorState>,
        occluded: bool,
    }
    impl Render for OccludedRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .w(px(600.))
                .h(px(400.))
                .child(BlockEditor::new(&self.editor))
                .when(self.occluded, |this| {
                    this.child(div().id("modal-occluder").absolute().inset_0().occlude())
                })
        }
    }

    cx.update(crate::init_for_tests);
    let (root, cx) = cx.add_window_view(|window, cx| OccludedRoot {
        editor: cx.new(|cx| BlockEditorState::new(window, cx).with_source("[docs](https://x.dev) tail")),
        occluded: false,
    });
    let editor = root.read_with(cx, |r, _| r.editor.clone());
    draw(cx);

    let on = first_line_point(&editor, cx, 0, px(4.));
    cx.simulate_mouse_move(on, None, Modifiers::none());
    assert_eq!(
        editor.read_with(cx, |e, _| e.hovered_link().cloned()),
        Some("https://x.dev".into())
    );

    root.update(cx, |r, cx| {
        r.occluded = true;
        cx.notify();
    });
    draw(cx);
    cx.simulate_mouse_move(
        gpui::point(on.x + px(2.), on.y),
        None,
        Modifiers::none(),
    );
    assert_eq!(
        editor.read_with(cx, |e, _| e.hovered_link().cloned()),
        None,
        "hovering through an occluding modal must clear hovered_link"
    );
}

fn open_foldable<'a>(
    cx: &'a mut TestAppContext,
    input: &str,
) -> (Entity<BlockEditorState>, &'a mut VisualTestContext) {
    cx.update(crate::init_for_tests);
    let (root, cx) = cx.add_window_view(|window, cx| {
        Root(cx.new(|cx| BlockEditorState::new(window, cx).with_content_folding().with_source(input)))
    });
    draw(cx);
    (root.read_with(cx, |root, _| root.0.clone()), cx)
}

#[gpui::test]
fn table_copy_controls_stay_clickable_when_hovered(cx: &mut TestAppContext) {
    let (editor, cx) = open_foldable(cx, TABLE_DOC);
    let cell = leaf_point(&editor, cx, 1, 0);
    cx.simulate_mouse_move(cell, None, Modifiers::none());
    draw(cx);

    let grid = editor.read_with(cx, |e, _| e.frame.borrow().grids[0].bounds);
    // The copy button sits to the left of both preview and fold.
    let md_button = gpui::point(grid.right() - px(59.), grid.top() - px(27.));
    cx.simulate_mouse_move(md_button, None, Modifiers::none());
    draw(cx);

    cx.simulate_mouse_down(md_button, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(md_button, MouseButton::Left, Modifiers::none());
    draw(cx);

    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("| x | y |\n| --- | --- |\n| 1 | 2 |"));
}

#[gpui::test]
fn code_block_fold_animates_and_switches_instantly_with_reduced_motion(cx: &mut TestAppContext) {
    let input = "```rust\nline 1\nline 2\nline 3\nline 4\nline 5\nline 6\n```\n\nFollowing block";
    let (editor, cx) = open_foldable(cx, input);

    let duration = crate::state::FoldMotion::DURATION;
    let code = editor.read_with(cx, |e, _| e.model.doc.children(e.model.doc.root)[0]);
    let open_y = leaf_point(&editor, cx, 1, 0).y;

    // Collapse animates smoothly from open_y toward closed_y.
    editor.update(cx, |e, cx| e.toggle_content_fold(code, cx));
    draw(cx);
    let start_y = leaf_point(&editor, cx, 1, 0).y;
    assert!((start_y - open_y).abs() <= px(2.));

    cx.executor().advance_clock(duration / 2);
    draw(cx);
    let mid_y = leaf_point(&editor, cx, 1, 0).y;
    assert!(mid_y < open_y, "expected mid_y ({mid_y:?}) < open_y ({open_y:?})");

    cx.executor().advance_clock(duration);
    draw(cx);
    let closed_y = leaf_point(&editor, cx, 1, 0).y;
    assert!(closed_y < mid_y, "expected closed_y ({closed_y:?}) < mid_y ({mid_y:?})");

    // Reduced motion switches instantly without intermediate frames.
    cx.update(|_, cx| cx.set_reduce_motion(true));
    editor.update(cx, |e, cx| e.toggle_content_fold(code, cx));
    draw(cx);
    assert!((leaf_point(&editor, cx, 1, 0).y - open_y).abs() <= px(2.));
    assert_eq!(source(&editor, cx), input);
}

#[gpui::test]
fn code_block_bottom_collapse_glides_scroll_with_fold_motion(cx: &mut TestAppContext) {
    cx.update(crate::init_for_tests);
    let lines = format!("```rust\n{}```\n\nFollowing paragraph", "let x = 1;\n".repeat(40));
    let scroll = gpui::ScrollHandle::new();
    let (root, cx) = cx.add_window_view(|window, cx| {
        let editor = cx.new(|cx| {
            let mut state = BlockEditorState::new(window, cx)
                .with_content_folding()
                .with_source(&lines);
            state.set_scroll_handle(scroll.clone());
            state
        });
        Scrolled(editor, scroll.clone())
    });
    let editor = root.read_with(cx, |root, _| root.0.clone());
    draw(cx);

    // Scroll down so the code block top sits above the viewport.
    let start_offset_y = px(-300.);
    scroll.set_offset(gpui::point(px(0.), start_offset_y));
    draw(cx);

    let code = editor.read_with(cx, |e, _| e.model.doc.children(e.model.doc.root)[0]);
    let duration = crate::state::FoldMotion::SCROLL_ANCHOR_DURATION;
    let viewport_top = scroll.bounds().top();
    let measured_top = viewport_top - px(260.);

    editor.update(cx, |e, cx| e.collapse_code_from_bottom(code, measured_top, cx));
    draw(cx);
    // Frame 1 stays near the starting scroll offset instead of teleporting.
    assert!((scroll.offset().y - start_offset_y).abs() <= px(2.));

    cx.executor().advance_clock(duration / 2);
    draw(cx);
    let mid_offset_y = scroll.offset().y;
    assert!(
        mid_offset_y > start_offset_y && mid_offset_y < px(-40.),
        "expected mid scroll offset between start and target, got {mid_offset_y:?}"
    );

    cx.executor().advance_clock(duration);
    draw(cx);
    let final_offset_y = scroll.offset().y;
    assert!(
        final_offset_y > mid_offset_y,
        "expected final scroll offset ({final_offset_y:?}) > mid ({mid_offset_y:?})"
    );
}

#[gpui::test]
fn table_fold_animates_to_header_height_and_respects_reduced_motion(cx: &mut TestAppContext) {
    let input = "| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n| 5 | 6 |\n\nFollowing block";
    let (editor, cx) = open_foldable(cx, input);

    let duration = crate::state::FoldMotion::DURATION;
    let table = editor.read_with(cx, |e, _| e.model.doc.children(e.model.doc.root)[0]);
    let last_leaf = editor.read_with(cx, |e, _| e.model.doc.leaves().len() - 1);
    let open_y = leaf_point(&editor, cx, last_leaf, 0).y;

    editor.update(cx, |e, cx| e.toggle_content_fold(table, cx));
    draw(cx);
    let start_y = leaf_point(&editor, cx, last_leaf, 0).y;
    assert!((start_y - open_y).abs() <= px(2.));

    cx.executor().advance_clock(duration / 2);
    draw(cx);
    let mid_y = leaf_point(&editor, cx, last_leaf, 0).y;
    assert!(mid_y < open_y, "expected mid_y ({mid_y:?}) < open_y ({open_y:?})");

    cx.executor().advance_clock(duration);
    draw(cx);
    let closed_y = leaf_point(&editor, cx, last_leaf, 0).y;
    assert!(closed_y < mid_y, "expected closed_y ({closed_y:?}) < mid_y ({mid_y:?})");

    cx.update(|_, cx| cx.set_reduce_motion(true));
    editor.update(cx, |e, cx| e.toggle_content_fold(table, cx));
    draw(cx);
    assert!((leaf_point(&editor, cx, last_leaf, 0).y - open_y).abs() <= px(2.));
    assert_eq!(source(&editor, cx), input);
}

#[gpui::test]
fn list_item_drag_ripples_siblings_and_settles_on_drop(cx: &mut TestAppContext) {
    let src = "1. alpha\n2. beta\n3. gamma";
    let (editor, cx) = open(cx, src);
    let items = editor.read_with(cx, |e, _| {
        let list = e.model.doc.children(e.model.doc.root)[0];
        e.model.doc.children(list).to_vec()
    });
    assert_eq!(items.len(), 3);

    let targets = editor.read_with(cx, |e, _| e.handle_targets());
    let b0 = targets
        .iter()
        .find(|t| t.block == items[0])
        .expect("item 0 target")
        .bounds;
    let b2 = targets
        .iter()
        .find(|t| t.block == items[2])
        .expect("item 2 target")
        .bounds;

    // Arm drag on item 3 and drag it to the top of item 1 (ListGap index 0).
    let start = gpui::point(b2.left() - px(12.), b2.center().y);
    let drop_pt = gpui::point(b0.center().x, b0.top() + px(2.));
    editor.update(cx, |e, _| e.arm_block_target_drag(items[2], start));
    editor.update(cx, |e, cx| {
        assert!(e.block_drag_to(drop_pt, cx));
    });
    draw(cx);

    let animating = editor.read_with(cx, |e, _| {
        e.step_block_ripple(
            std::time::Instant::now() + std::time::Duration::from_millis(60),
            false,
        )
    });
    assert!(animating, "expected list ripple to animate siblings");
    let first_offset = editor.read_with(cx, |e, _| e.block_ripple.borrow().offset(&items[0]));
    assert!(
        first_offset > 0.0,
        "expected item 0 to ripple downward away from gap 0, got {first_offset}"
    );

    // Release on gap 0: item 3 moves to the front and starts a settle animation on the item id.
    editor.update(cx, |e, cx| e.finish_block_drag(drop_pt, cx));
    let settle = editor.read_with(cx, |e, _| e.block_drop_settle.clone());
    let settle = settle.expect("expected block_drop_settle after dropping list item");
    assert_eq!(settle.blocks, vec![items[2]]);
    assert!(settle.moved);
    draw(cx);
    let settling_origin = editor.read_with(cx, |e, _| {
        e.handle_targets()
            .into_iter()
            .find(|t| t.block == items[2])
            .expect("moved item target while settling")
            .bounds
            .origin
    });
    editor.update(cx, |e, cx| {
        e.block_drop_settle = None;
        cx.notify();
    });
    draw(cx);
    let settled_origin = editor.read_with(cx, |e, _| {
        e.handle_targets()
            .into_iter()
            .find(|t| t.block == items[2])
            .expect("moved item target after settle")
            .bounds
            .origin
    });
    assert!(
        (settling_origin.x - settled_origin.x).abs() > px(1.)
            || (settling_origin.y - settled_origin.y).abs() > px(1.),
        "expected DragSettleShift to offset short-list item during settle: settling={settling_origin:?}, settled={settled_origin:?}"
    );
    assert_eq!(source(&editor, cx), "1. gamma\n2. alpha\n3. beta");
}