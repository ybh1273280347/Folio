use super::*;

pub(super) struct Tall(pub(super) Entity<BlockEditorState>);

impl Render for Tall {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("scroll")
            .w(px(600.))
            .h(px(800.))
            .overflow_y_scroll()
            .child(BlockEditor::new(&self.0).min_h(px(500.)).p_4())
    }
}

#[gpui::test]
fn clicking_below_the_text_focuses_and_puts_the_caret_at_the_end(cx: &mut TestAppContext) {
    cx.update(crate::init_for_tests);
    let (root, cx) = cx.add_window_view(|window, cx| {
        Tall(cx.new(|cx| BlockEditorState::new(window, cx).with_source("# Hello\n\nType here.")))
    });
    let editor = root.read_with(cx, |root, _| root.0.clone());
    draw(cx);
    // Well below the last line, inside the editor's own minimum height.
    let at = gpui::point(px(120.), px(400.));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    draw(cx);
    type_text(cx, "!");
    assert_eq!(source(&editor, cx), "# Hello\n\nType here.!");
}

#[gpui::test]
fn d18_paste_ending_in_a_paragraph_into_an_empty_paragraph_leaves_no_stray(
    cx: &mut TestAppContext,
) {
    let (editor, cx) = open(cx, "# H\n\ntail\n\nT");
    select_in(&editor, cx, (0, 0), (1, 4));
    keys(cx, "M-c");
    empty_last_paragraph(&editor, cx);
    keys(cx, "M-v");
    assert_eq!(source(&editor, cx), "# H\n\ntail\n\n# H\n\ntail");
}

// ---- D19: getting out of a heading -------------------------------------------

pub(super) fn leaf_kinds(editor: &Entity<BlockEditorState>, cx: &VisualTestContext) -> Vec<String> {
    editor.read_with(cx, |e, _| {
        e.model()
            .document()
            .leaves()
            .map(|l| format!("{:?}", l.kind()))
            .collect()
    })
}

#[gpui::test]
fn d19_backspace_at_heading_start_makes_a_paragraph_with_undo(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "intro\n\n## Title");
    caret_at(&editor, cx, 1, 0);
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "intro\n\nTitle");
    // Not a join: the paragraph stays separate and the caret stays put.
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        ("Title".to_string(), Some(BlockKind::Paragraph))
    );
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "intro\n\n## Title");
    keys(cx, "M-shift-z");
    assert_eq!(source(&editor, cx), "intro\n\nTitle");
    // A second Backspace is now an ordinary join.
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "introTitle");
}

#[gpui::test]
fn d19_backspace_in_the_first_block_heading_keeps_marks(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "# Hello **bold** and *it* `c`\n\nnext");
    caret_at(&editor, cx, 0, 0);
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "Hello **bold** and *it* `c`\n\nnext");
    type_text(cx, "Z");
    assert_eq!(source(&editor, cx), "ZHello **bold** and *it* `c`\n\nnext");
    keys(cx, "M-z M-z");
    assert_eq!(source(&editor, cx), "# Hello **bold** and *it* `c`\n\nnext");
}

#[gpui::test]
fn d19_backspace_at_heading_start_after_a_table_keeps_the_table(cx: &mut TestAppContext) {
    let table = "| a | b |\n| --- | --- |\n| 1 | 2 |";
    let (editor, cx) = open(cx, &format!("{table}\n\n# H"));
    let last = editor.read_with(cx, |e, _| e.model().document().leaves().count() - 1);
    caret_at(&editor, cx, last, 0);
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), format!("{table}\n\nH"));
    // The table was neither selected nor deleted; the caret stays in the text.
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        ("H".to_string(), Some(BlockKind::Paragraph))
    );
}

#[gpui::test]
fn d19_backspace_at_heading_start_inside_a_quote(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "> # H\n>\n> text");
    caret_at(&editor, cx, 0, 0);
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "> H\n>\n> text");
}

#[gpui::test]
fn d19_backspace_mid_heading_and_other_blocks_are_unchanged(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "## Title\n\ntext");
    caret_at(&editor, cx, 0, 3);
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "## Tile\n\ntext");
    // A paragraph at the start of the document: nothing happens.
    caret_at(&editor, cx, 1, 0);
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "## Tiletext");
    let (editor, cx) = open(cx, "plain");
    caret_at(&editor, cx, 0, 0);
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "plain");
    // A selection starting in a heading is an ordinary range delete.
    let (editor, cx) = open(cx, "# Head\n\nbody");
    select_in(&editor, cx, (0, 0), (0, 2));
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "# ad\n\nbody");
}

#[gpui::test]
fn d19_enter_in_an_empty_heading_makes_a_paragraph(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    type_text(cx, "## ");
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        (String::new(), Some(BlockKind::Heading { level: 2 }))
    );
    keys(cx, "enter");
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        (String::new(), Some(BlockKind::Paragraph))
    );
    assert_eq!(leaf_kinds(&editor, cx).len(), 1);
    type_text(cx, "x");
    assert_eq!(source(&editor, cx), "x");
    // Undo restores the empty heading in one step.
    keys(cx, "M-z M-z");
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        (String::new(), Some(BlockKind::Heading { level: 2 }))
    );
}

#[gpui::test]
fn d19_enter_in_an_empty_heading_between_blocks(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "a\n\n# \n\nb");
    let kinds = leaf_kinds(&editor, cx);
    assert_eq!(kinds.len(), 3, "{kinds:?}");
    caret_at(&editor, cx, 1, 0);
    keys(cx, "enter");
    let kinds = leaf_kinds(&editor, cx);
    assert_eq!(kinds.len(), 3, "{kinds:?}");
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        (String::new(), Some(BlockKind::Paragraph))
    );
}

#[gpui::test]
fn d19_enter_in_a_non_empty_heading_is_unchanged(cx: &mut TestAppContext) {
    // End of a heading: a paragraph below.
    let (editor, cx) = open(cx, "# Title");
    caret_at(&editor, cx, 0, 5);
    keys(cx, "enter");
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        (String::new(), Some(BlockKind::Paragraph))
    );
    type_text(cx, "body");
    assert_eq!(source(&editor, cx), "# Title\n\nbody");
    // Mid-heading: the tail becomes the next block, as before.
    let (editor, cx) = open(cx, "# Title");
    caret_at(&editor, cx, 0, 2);
    keys(cx, "enter");
    assert_eq!(source(&editor, cx).matches("Ti").count(), 1);
    assert_eq!(leaf_kinds(&editor, cx).len(), 2);
    // Start of a non-empty heading: an empty block above, heading stays.
    let (editor, cx) = open(cx, "# Title");
    caret_at(&editor, cx, 0, 0);
    keys(cx, "enter");
    assert_eq!(leaf_kinds(&editor, cx).len(), 2);
    assert!(
        source(&editor, cx).ends_with("# Title"),
        "{}",
        source(&editor, cx)
    );
}

#[gpui::test]
fn d19_normal_text_shortcut_through_the_key_path(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "# One *x*\n\n### Two\n\nthree");
    caret_at(&editor, cx, 0, 3);
    keys(cx, "M-alt-0");
    assert_eq!(source(&editor, cx), "One *x*\n\n### Two\n\nthree");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "# One *x*\n\n### Two\n\nthree");
    // On a paragraph: nothing to do, and no undo step is added.
    caret_at(&editor, cx, 2, 1);
    keys(cx, "M-alt-0");
    assert_eq!(source(&editor, cx), "# One *x*\n\n### Two\n\nthree");
    // Each block of a selection becomes a paragraph, in one undo step.
    select_in(&editor, cx, (0, 1), (2, 2));
    keys(cx, "M-alt-0");
    assert_eq!(source(&editor, cx), "One *x*\n\nTwo\n\nthree");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "# One *x*\n\n### Two\n\nthree");
}

#[gpui::test]
fn d19_normal_text_command_matches_the_shortcut(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "- ## in a list\n\n> ## quoted");
    select_in(&editor, cx, (0, 0), (1, 3));
    editor.update(cx, |e, cx| {
        e.run(crate::EditorCommand::SetBlockKind(BlockKind::Paragraph), cx)
            .unwrap();
    });
    assert_eq!(source(&editor, cx), "- in a list\n\n> quoted");
}

pub(super) fn heading_src(level: usize, text: &str) -> String {
    format!("{} {text}", "#".repeat(level))
}

#[gpui::test]
fn d19_all_levels_backspace_at_start_and_when_emptied(cx: &mut TestAppContext) {
    for level in 1..=6u8 {
        let l = level as usize;
        // (a) Backspace at offset 0 of a non-empty heading.
        let (editor, cx) = open(cx, &format!("{}\n\nafter", heading_src(l, "Title")));
        caret_at(&editor, cx, 0, 0);
        keys(cx, "backspace");
        assert_eq!(source(&editor, cx), "Title\n\nafter", "level {level}");
        keys(cx, "M-z");
        assert_eq!(
            source(&editor, cx),
            format!("{}\n\nafter", heading_src(l, "Title"))
        );

        // (b) One character left: Backspace empties it into a paragraph, one undo step.
        let (editor, cx) = open(cx, &format!("{}\n\nafter", heading_src(l, "X")));
        caret_at(&editor, cx, 0, 1);
        keys(cx, "backspace");
        assert_eq!(
            caret_text_and_kind(&editor, cx),
            (String::new(), Some(BlockKind::Paragraph)),
            "level {level}"
        );
        keys(cx, "M-z");
        assert_eq!(
            caret_text_and_kind(&editor, cx),
            ("X".to_string(), Some(BlockKind::Heading { level })),
            "level {level}"
        );

        // Delete (forward) that empties it, and a selection delete, do the same.
        let (editor, cx) = open(cx, &format!("{}\n\nafter", heading_src(l, "X")));
        caret_at(&editor, cx, 0, 0);
        keys(cx, "backspace");
        // (offset 0 with text: paragraph with "X"; now Delete the char.)
        keys(cx, "delete");
        assert_eq!(
            caret_text_and_kind(&editor, cx),
            (String::new(), Some(BlockKind::Paragraph))
        );
        let (editor, cx) = open(cx, &format!("{}\n\nafter", heading_src(l, "Word")));
        caret_at(&editor, cx, 0, 0);
        keys(cx, "delete delete delete");
        assert_eq!(
            caret_text_and_kind(&editor, cx),
            ("d".to_string(), Some(BlockKind::Heading { level })),
            "level {level}"
        );
        keys(cx, "delete");
        assert_eq!(
            caret_text_and_kind(&editor, cx),
            (String::new(), Some(BlockKind::Paragraph)),
            "level {level}"
        );
        let (editor, cx) = open(cx, &format!("{}\n\nafter", heading_src(l, "Word")));
        select_in(&editor, cx, (0, 0), (0, 4));
        keys(cx, "backspace");
        assert_eq!(
            caret_text_and_kind(&editor, cx),
            (String::new(), Some(BlockKind::Paragraph)),
            "level {level}"
        );
        keys(cx, "M-z");
        assert_eq!(
            source(&editor, cx),
            format!("{}\n\nafter", heading_src(l, "Word"))
        );

        // (c) Enter in an empty heading, all levels, typed through the rule.
        let (editor, cx) = open(cx, "");
        type_text(cx, &format!("{} ", "#".repeat(l)));
        assert_eq!(
            caret_text_and_kind(&editor, cx),
            (String::new(), Some(BlockKind::Heading { level }))
        );
        keys(cx, "enter");
        assert_eq!(
            caret_text_and_kind(&editor, cx),
            (String::new(), Some(BlockKind::Paragraph)),
            "level {level}"
        );
        assert_eq!(leaf_kinds(&editor, cx).len(), 1);
    }
}

#[gpui::test]
fn d19_typing_a_heading_then_backspacing_through_exits_heading_mode(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    type_text(cx, "# ");
    type_text(cx, "Hi");
    keys(cx, "backspace");
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        ("H".to_string(), Some(BlockKind::Heading { level: 1 }))
    );
    keys(cx, "backspace");
    assert_eq!(
        caret_text_and_kind(&editor, cx),
        (String::new(), Some(BlockKind::Paragraph))
    );
    type_text(cx, "plain");
    assert_eq!(source(&editor, cx), "plain");
    // A run of Backspaces is one undo step (as ever), and it also restores
    // the heading level: the level change is part of the emptying edit.
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "# Hi");
}

// ---- D20: table shortcuts, grips and menu ----------------------------------

pub(super) const TBL: &str = "| a | b |\n| --- | --- |\n| 1 | 2 |";

#[gpui::test]
fn d20_table_shortcuts_through_the_key_path(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, &format!("intro\n\n{TBL}"));
    caret_at(&editor, cx, 3, 0); // "1"
    keys(cx, "M-alt-right");
    let right = "| a |  | b |\n| --- | --- | --- |\n| 1 |  | 2 |";
    assert_eq!(source(&editor, cx), format!("intro\n\n{right}"));
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), format!("intro\n\n{TBL}"));
    keys(cx, "M-shift-z");
    assert_eq!(source(&editor, cx), format!("intro\n\n{right}"));
    keys(cx, "M-z");
    caret_at(&editor, cx, 3, 0);
    keys(cx, "M-alt-left");
    assert_eq!(
        source(&editor, cx),
        "intro\n\n|  | a | b |\n| --- | --- | --- |\n|  | 1 | 2 |"
    );
    keys(cx, "M-z");
    caret_at(&editor, cx, 3, 0);
    keys(cx, "M-alt-up");
    assert_eq!(
        source(&editor, cx),
        "intro\n\n| a | b |\n| --- | --- |\n|  |  |\n| 1 | 2 |"
    );
    keys(cx, "M-z");
    caret_at(&editor, cx, 3, 0);
    keys(cx, "M-alt-down");
    assert_eq!(source(&editor, cx), format!("intro\n\n{TBL}\n|  |  |"));
    // Delete: a body row goes; the caret moves to a neighbouring row.
    keys(cx, "M-alt-backspace");
    assert_eq!(source(&editor, cx), format!("intro\n\n{TBL}"));
    caret_at(&editor, cx, 3, 0);
    keys(cx, "M-alt-backspace");
    assert_eq!(source(&editor, cx), "intro\n\n| a | b |\n| --- | --- |");
    // In the header row it does nothing.
    keys(cx, "M-alt-backspace");
    assert_eq!(source(&editor, cx), "intro\n\n| a | b |\n| --- | --- |");
    keys(cx, "M-z");
    // A whole column selected: the column goes.
    let table = editor.read_with(cx, |e, _| e.frame.borrow().tables[0].0);
    editor.update(cx, |e, _| {
        e.model
            .select_table_line(table, crate::TableLine::Column(0))
            .unwrap();
    });
    keys(cx, "M-alt-backspace");
    assert_eq!(source(&editor, cx), "intro\n\n| b |\n| --- |\n| 2 |");
    // Outside a table the keys do nothing to the document.
    caret_at(&editor, cx, 0, 2);
    keys(cx, "M-alt-left M-alt-up M-alt-backspace");
    assert_eq!(source(&editor, cx), "intro\n\n| b |\n| --- |\n| 2 |");
}

#[gpui::test]
fn d20_grips_show_on_hover_and_a_click_opens_the_menu(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, &format!("intro\n\n{TBL}\n\nafter"));
    let (table, b) = editor.read_with(cx, |e, _| e.frame.borrow().tables[0]);
    // Away from the table: no grips.
    cx.simulate_mouse_move(
        gpui::point(b.left() + px(4.), b.top() - px(60.)),
        None,
        Default::default(),
    );
    draw(cx);
    assert!(editor.read_with(cx, |e, _| e.table_hover.is_empty()));
    // Over the second column of the body row: its column and row grips.
    let over = gpui::point(b.right() - px(4.), b.bottom() - px(4.));
    cx.simulate_mouse_move(over, None, Default::default());
    draw(cx);
    assert_eq!(
        editor.read_with(cx, |e, _| e.table_hover.clone()),
        vec![
            (table, crate::TableLine::Column(1)),
            (table, crate::TableLine::Row(1))
        ]
    );
    let grip = editor.read_with(cx, |e, _| {
        e.table_grips_at(over)
            .into_iter()
            .find(|(_, l, _)| *l == crate::TableLine::Column(1))
            .unwrap()
            .2
    });
    cx.simulate_mouse_move(grip.center(), None, Default::default());
    cx.simulate_click(grip.center(), Default::default());
    draw(cx);
    editor.read_with(cx, |e, _| {
        assert!(e.table_menu_open());
        assert!(!e.model.whole_columns_selected());
        assert_eq!(e.table_menu_align(), Some(crate::ColumnAlign::None));
    });
    // Alignment from the menu keeps it open and shows the new value.
    editor.update(cx, |e, cx| {
        e.table_menu_action(
            crate::TableEdit::SetColumnAlign(crate::ColumnAlign::Right),
            cx,
        )
    });
    draw(cx);
    assert_eq!(
        source(&editor, cx),
        "intro\n\n| a | b |\n| --- | ---: |\n| 1 | 2 |\n\nafter"
    );
    assert_eq!(
        editor.read_with(cx, |e, _| e.table_menu_align()),
        Some(crate::ColumnAlign::Right)
    );
    // Insert column left: one step, the menu closes.
    editor.update(cx, |e, cx| {
        e.table_menu_action(crate::TableEdit::AddColumnLeft, cx)
    });
    draw(cx);
    assert!(!editor.read_with(cx, |e, _| e.table_menu_open()));
    assert_eq!(
        source(&editor, cx),
        "intro\n\n| a |  | b |\n| --- | --- | ---: |\n| 1 |  | 2 |\n\nafter"
    );
    keys(cx, "M-z");
    assert_eq!(
        source(&editor, cx),
        "intro\n\n| a | b |\n| --- | ---: |\n| 1 | 2 |\n\nafter"
    );
    // Markdown headers have no row menu.
    editor.update(cx, |e, cx| {
        e.open_table_menu_for(table, crate::TableLine::Row(0), cx)
    });
    draw(cx);
    assert!(!editor.read_with(cx, |e, _| e.table_menu_open()));
    // Body row menu: Delete row works.
    editor.update(cx, |e, cx| {
        e.open_table_menu_for(table, crate::TableLine::Row(1), cx)
    });
    editor.update(cx, |e, cx| {
        e.table_menu_action(crate::TableEdit::RemoveRow, cx)
    });
    draw(cx);
    assert_eq!(
        source(&editor, cx),
        "intro\n\n| a | b |\n| --- | ---: |\n\nafter"
    );
}

// ---- D20 QA: aligned cells and grip geometry ---------------------------------

const ALIGNED: &str = "| Left | Centre | Right | None |\n| :--- | :---: | ---: | --- |\n| a | centred text | 42 | plain |\n| a longer left cell whose text should wrap onto a second line in the column | x | 1234567 | y |";

/// Leaf `ix`: its text bounds, unshifted text width, and caret x at 0 / end.
fn cell_carets(
    editor: &Entity<BlockEditorState>,
    cx: &VisualTestContext,
    ix: usize,
) -> (gpui::Bounds<Pixels>, Pixels, Pixels) {
    editor.read_with(cx, |e, _| {
        let f = e.frame.borrow();
        let leaf = &f.leaves[ix];
        (
            leaf.bounds(),
            leaf.caret_point(0).x,
            leaf.caret_point(leaf.info.len).x,
        )
    })
}

#[gpui::test]
fn d20_caret_x_follows_cell_alignment(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, ALIGNED);
    // Row 1: a (Left), "centred text" (Centre), 42 (Right), plain (None).
    let (b, x0, x1) = cell_carets(&editor, cx, 4);
    assert_eq!(x0, b.left(), "left");
    let (b, x0, x1c) = cell_carets(&editor, cx, 5);
    let w = x1c - x0;
    assert!(
        (x0 - (b.left() + (b.size.width - w) / 2.)).abs() < px(0.6),
        "centre"
    );
    let (b, x0, x1r) = cell_carets(&editor, cx, 6);
    assert!(
        (x1r - b.right()).abs() < px(0.6),
        "right end at the right edge"
    );
    assert!(x0 < x1r, "right-aligned text has positive width");
    let (b, x0n, _) = cell_carets(&editor, cx, 7);
    assert_eq!(x0n, b.left(), "none");
    let _ = x1;
}

#[gpui::test]
fn d20_clicks_in_aligned_cells_land_where_the_text_is(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, ALIGNED);
    // Click just right of the "42" text: caret after "42" in that cell.
    let (b, _, end) = cell_carets(&editor, cx, 6);
    let y = b.center().y;
    cx.simulate_click(gpui::point(end - px(1.), y), Modifiers::none());
    draw(cx);
    let id42 = editor.read_with(cx, |e, _| e.frame.borrow().leaves[6].info.block);
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret()),
        Some(BlockPosition::new(id42, 2))
    );
    // Click in the empty space left of "42" (the cell's slack and padding):
    // still that cell, at its start.
    let cells = editor.read_with(cx, |e, _| e.frame.borrow().cell_boxes.get(&id42).copied());
    let cell = cells.unwrap();
    cx.simulate_click(gpui::point(cell.left() + px(3.), y), Modifiers::none());
    draw(cx);
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret()),
        Some(BlockPosition::new(id42, 0))
    );
    // The centred cell: a click on its first glyph's left half is offset 0.
    let (b5, x0, _) = cell_carets(&editor, cx, 5);
    cx.simulate_click(gpui::point(x0 + px(1.), b5.center().y), Modifiers::none());
    draw(cx);
    let idc = editor.read_with(cx, |e, _| e.frame.borrow().leaves[5].info.block);
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret()),
        Some(BlockPosition::new(idc, 0))
    );
}

/// Every probe point inside the table: the hovered column / row (grips)
/// match the cell a click there would hit, and grips sit centred above the
/// column / beside the row.
fn assert_grips_match_cells(editor: &Entity<BlockEditorState>, cx: &VisualTestContext, what: &str) {
    editor.read_with(cx, |e, _| {
        let f = e.frame.borrow();
        assert!(!f.grids.is_empty(), "{what}: a table grid");
        let g = f.grids[0].clone();
        // Columns and rows tile the table.
        for w in g.cols.windows(2) {
            assert!(
                (w[0].1 - w[1].0).abs() < px(1.5),
                "{what}: columns touch {:?}",
                g.cols
            );
        }
        for w in g.rows.windows(2) {
            assert!(
                (w[0].1 - w[1].0).abs() < px(1.5),
                "{what}: rows touch {:?}",
                g.rows
            );
        }
        let grid = crate::table::grid(&e.model.doc, g.table);
        drop(f);
        for (r, (t, bt)) in g.rows.iter().enumerate() {
            for (c, (l, rt)) in g.cols.iter().enumerate()
                .filter(|(_, (l, rt))| *l < g.bounds.right() && *rt > g.bounds.left())
            {
                let left = (*l).max(g.bounds.left());
                let right = (*rt).min(g.bounds.right());
                for fx in [0.1f32, 0.5, 0.9] {
                    let at = gpui::point(left + (right - left) * fx, (*t + *bt) / 2.);
                    let grips = e.table_grips_at(at);
                    assert_eq!(grips.len(), 2, "{what}");
                    assert_eq!(grips[0].1, crate::TableLine::Column(c), "{what} at {at:?}");
                    assert_eq!(grips[1].1, crate::TableLine::Row(r), "{what} at {at:?}");
                    let mid = (left + right) / 2.;
                    assert!(
                        (grips[0].2.center().x - mid).abs() < px(1.),
                        "{what}: column grip centred"
                    );
                    assert!(
                        grips[0].2.bottom() <= g.bounds.top(),
                        "{what}: column grip above"
                    );
                    assert!(
                        grips[1].2.right() <= g.bounds.left(),
                        "{what}: row grip left"
                    );
                    let hit = e.frame.borrow().hit_test(at).unwrap();
                    assert_eq!(hit.block, grid[r][c], "{what}: hit test at {at:?}");
                }
            }
        }
    });
}

#[gpui::test]
fn d20_grips_and_hits_match_cells_for_aligned_uneven_wrapped_tables(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, ALIGNED);
    assert_grips_match_cells(&editor, cx, "aligned + wrapped");
    let (editor, cx) = open(
        cx,
        "| k | value |\n| --- | ---: |\n| one | 1 |\n| two | 22 |",
    );
    assert_grips_match_cells(&editor, cx, "left + right, uneven");
    let (editor, cx) = open(
        cx,
        "| a | b | c |\n| :---: | :---: | :---: |\n| 1 | 22 | 333 |",
    );
    assert_grips_match_cells(&editor, cx, "all centred");
    // After inserting and deleting columns the grid follows.
    caret_at(&editor, cx, 3, 0);
    keys(cx, "M-alt-right");
    assert_grips_match_cells(&editor, cx, "column inserted");
    keys(cx, "M-alt-left");
    assert_grips_match_cells(&editor, cx, "two inserted");
    let table = editor.read_with(cx, |e, _| e.frame.borrow().grids[0].table);
    editor.update(cx, |e, _| {
        e.model
            .select_table_line(table, crate::TableLine::Column(0))
            .unwrap();
    });
    keys(cx, "M-alt-backspace");
    assert_grips_match_cells(&editor, cx, "column deleted");
}

struct Resizable(Entity<BlockEditorState>, gpui::ScrollHandle, f32);

impl Render for Resizable {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("scroller")
            .w(px(self.2))
            .h(px(200.))
            .overflow_y_scroll()
            .track_scroll(&self.1)
            .child(BlockEditor::new(&self.0))
    }
}

#[gpui::test]
fn d20_grips_follow_resize_and_scroll(cx: &mut TestAppContext) {
    cx.update(crate::init_for_tests);
    let source = format!(
        "{}\n\n{ALIGNED}\n\n{}",
        "para\n\n".repeat(12),
        "tail\n\n".repeat(12)
    );
    let scroll = gpui::ScrollHandle::new();
    let s2 = scroll.clone();
    let (root, cx) = cx.add_window_view(move |window, cx| {
        let editor = cx.new(|cx| BlockEditorState::new(window, cx).with_source(&source));
        Resizable(editor, s2, 700.)
    });
    let editor = root.read_with(cx, |r, _| r.0.clone());
    draw(cx);
    // Scroll the table into view, then check.
    scroll.set_offset(gpui::point(px(0.), px(-300.)));
    draw(cx);
    draw(cx);
    assert_grips_match_cells(&editor, cx, "scrolled");
    let top_before = editor.read_with(cx, |e, _| e.frame.borrow().grids[0].bounds.top());
    scroll.set_offset(gpui::point(px(0.), px(-340.)));
    draw(cx);
    draw(cx);
    let top_after = editor.read_with(cx, |e, _| e.frame.borrow().grids[0].bounds.top());
    assert!(
        (top_before - top_after - px(40.)).abs() < px(1.),
        "{top_before:?} {top_after:?}"
    );
    assert_grips_match_cells(&editor, cx, "scrolled further");
    root.update(cx, |r, cx| {
        r.2 = 420.;
        cx.notify();
    });
    draw(cx);
    draw(cx);
    assert_grips_match_cells(&editor, cx, "narrower window");
}

#[gpui::test]
fn d20_grab_cursor_over_a_grip(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, TABLE_DOC);
    let over = editor.read_with(cx, |e, _| {
        let g = e.frame.borrow().grids[0].clone();
        gpui::point(
            (g.cols[1].0 + g.cols[1].1) / 2.,
            (g.rows[1].0 + g.rows[1].1) / 2.,
        )
    });
    cx.simulate_mouse_move(over, None, Modifiers::none());
    draw(cx);
    assert!(!editor.read_with(cx, |e, _| e.grip_hover));
    let grip = editor.read_with(cx, |e, _| e.table_grips_at(over)[0].2);
    cx.simulate_mouse_move(grip.center(), None, Modifiers::none());
    draw(cx);
    assert!(editor.read_with(cx, |e, _| e.grip_hover));
}

// ---- D21: platform text-editing shortcuts ---------------------------------
