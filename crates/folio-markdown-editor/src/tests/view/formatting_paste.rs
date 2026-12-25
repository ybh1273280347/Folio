use super::*;

#[gpui::test]
fn heuristic_height_index_estimates_code_and_list_chunks(cx: &mut TestAppContext) {
    let mut doc = String::new();
    doc.push_str("# Title\n\n");
    doc.push_str("```rust\n");
    for i in 0..30 {
        doc.push_str(&format!("let x_{i} = {i};\n"));
    }
    doc.push_str("```\n\n");
    for i in 0..64 {
        doc.push_str(&format!("- list item {i}\n"));
    }
    let (editor, cx) = open(cx, &doc);
    draw(cx);
    editor.read_with(cx, |e, _| {
        let cull = e.cull.borrow();
        // Unit 1 is the 30-line code block; unit 2 & 3 are 32-item list chunks.
        assert!(cull.index.len() >= 4, "expected >=4 units, got {}", cull.index.len());
        let list_chunk_2_est = cull.index.height(3);
        assert!(
            list_chunk_2_est > px(400.),
            "unmeasured 32-item list chunk should estimate >400px, got {list_chunk_2_est:?}"
        );
    });
}

/// Direct wheel scrolling applies the exact offset immediately on frame 0 with
/// zero animation frames pending and cancels any active jump glide.
#[gpui::test]
fn instant_wheel_scroll_moves_immediately_without_glide(cx: &mut TestAppContext) {
    cx.update(crate::init_for_tests);
    let doc: String = (0..200).map(|i| format!("paragraph {i}\n\n")).collect();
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
    let moved = editor.update(cx, |e, cx| e.instant_wheel_scroll(px(-96.), cx));
    assert!(moved);
    assert!((handle.offset().y - px(-96.)).abs() <= px(0.5));
    assert!(!editor.read_with(cx, |e, _| e.advance_scroll_glide(true)));
}

#[gpui::test]
fn copied_table_pastes_back_as_a_table(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, TABLE_DOC);
    let original = source(&editor, cx);
    let last = editor.read_with(cx, |e, _| e.model().document().leaves().count() - 1);
    caret_at(&editor, cx, last, 0);
    keys(cx, "backspace");
    keys(cx, "M-x");
    assert_eq!(source(&editor, cx), "a\n\nb");
    keys(cx, "M-v");
    assert_eq!(source(&editor, cx), original, "cut + paste round-trips");
    // Pasting again at the end of "b" appends a second copy.
    let last = editor.read_with(cx, |e, _| e.model().document().leaves().count() - 1);
    caret_at(&editor, cx, last, 1);
    keys(cx, "M-v");
    assert!(
        source(&editor, cx).trim_end().ends_with("\n\nb\n\n| x | y |\n| --- | --- |\n| 1 | 2 |"),
        "{}",
        source(&editor, cx)
    );
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), original, "paste is one undo step");
}

pub(super) fn paste(cx: &mut VisualTestContext, text: &str, plain: bool) {
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.into()));
    keys(cx, if plain { "M-shift-v" } else { "M-v" });
}

#[gpui::test]
fn paste_converts_multi_block_markdown(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "xy");
    caret_at(&editor, cx, 0, 1);
    paste(cx, "**p1**\n\n# H\n\n- a\n- b\n\np2", false);
    assert_eq!(source(&editor, cx), "x**p1**\n\n# H\n\n- a\n- b\n\np2y");
    type_text(cx, "Z");
    assert_eq!(source(&editor, cx), "x**p1**\n\n# H\n\n- a\n- b\n\np2Zy");
    keys(cx, "M-z");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "xy", "paste is one undo step");
    // Structure only (no paragraph at either end).
    paste(cx, "# H\n\n- a", false);
    assert_eq!(source(&editor, cx), "x\n\n# H\n\n- a\n\ny");
}

#[gpui::test]
fn single_line_and_plain_paste_stay_inline(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "xy");
    caret_at(&editor, cx, 0, 1);
    paste(cx, "# not a heading", false);
    assert_eq!(source(&editor, cx), "x# not a headingy");
    keys(cx, "M-z");
    paste(cx, "# H\n\n- a", true);
    let src = source(&editor, cx);
    assert!(
        !src.contains("\n# H"),
        "plain paste keeps markers as text: {src:?}"
    );
    // The blank line of the pasted text is an empty paragraph, kept in the
    // source (canonical source fidelity).
    assert_eq!(src, "x# H\n\n\n\n\\- ay", "markers stay text");
}

/// Spacers are sized from top-to-next-top distances, so a block far down
/// sits at the same y whether the blocks above it are culled or not.
#[gpui::test]
fn culled_spacers_keep_block_positions(cx: &mut TestAppContext) {
    let doc: String = (0..300)
        .map(|i| match i % 3 {
            0 => format!("## Heading {i}\n\n"),
            1 => format!("- item {i}\n\n---\n\n"),
            _ => format!("paragraph {i}\n\n"),
        })
        .collect();
    let (editor, cx) = open(cx, &doc);
    // A text leaf well down the document (rules are atoms with no layout).
    let (target, id) = editor.read_with(cx, |e, _| {
        let doc = &e.model().doc;
        doc.leaves()
            .iter()
            .enumerate()
            .skip(250)
            .find(|(_, id)| doc.inline(**id).is_some())
            .map(|(ix, id)| (ix, *id))
            .unwrap()
    });
    caret_at(&editor, cx, target, 0);
    draw(cx);
    // Force a full-layout reference frame to compare spacer geometry.
    editor.update(cx, |e, cx| {
        let height = e.cull.borrow().index.prefix(usize::MAX);
        e.cull.borrow_mut().visible = Some((px(0.), height));
        cx.notify();
    });
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let full = editor.read_with(cx, |e, _| {
        e.frame.borrow().leaf(id).map(|l| l.bounds().top())
    });
    let full = full.expect("unculled frame");
    draw(cx);
    draw(cx);
    let (rendered, culled) = editor.read_with(cx, |e, _| {
        (
            e.cull.borrow().rendered,
            e.frame.borrow().leaf(id).map(|l| l.bounds().top()),
        )
    });
    assert!(rendered < 300, "culling active ({rendered})");
    let culled = culled.expect("caret block pinned");
    assert!((culled - full).abs() < px(0.5), "{culled:?} vs {full:?}");
}

#[gpui::test]
fn end_at_soft_wrap_stays_on_the_visual_line(cx: &mut TestAppContext) {
    let long = "word ".repeat(60);
    let (editor, cx) = open(cx, long.trim_end());
    caret_at(&editor, cx, 0, 0);
    draw(cx);
    keys(cx, "end");
    let (line_top, caret_top, next_line_top, offset, affinity) = editor.read_with(cx, |e, _| {
        let f = e.frame.borrow();
        let c = e.model().caret().unwrap();
        let leaf = f.leaf(c.block).unwrap();
        (
            leaf.caret_point(0).y,
            leaf.caret_point_with_affinity(c.offset, c.affinity).y,
            leaf.caret_point(c.offset).y,
            c.offset,
            c.affinity,
        )
    });
    assert!(offset > 0 && offset < long.trim_end().len(), "{offset}");
    assert_eq!(affinity, Affinity::Upstream);
    assert_eq!(caret_top, line_top, "End stays on the first visual line");
    assert!(
        next_line_top > line_top,
        "the soft-wrap offset starts the next visual line"
    );
    keys(cx, "home");
    assert_eq!(caret_leaf(&editor, cx), Some(0));
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret().unwrap().offset),
        0
    );
}

/// With the default (editor-owned) scroll handle, caret-into-view is
/// consumed without a scroll owner (no panic, flag cleared).
#[gpui::test]
fn reveal_without_scroll_handle_is_a_noop(cx: &mut TestAppContext) {
    let doc: String = (0..400).map(|i| format!("p {i}\n\n")).collect();
    let (editor, cx) = open(cx, doc.trim_end());
    caret_at(&editor, cx, 399, 0);
    draw(cx);
    draw(cx);
    // The editor owns a default scroll handle (host-contract surface), so the
    // request is consumed against it; an owner may replace it.
    assert!(editor.read_with(cx, |e, _| !e.reveal.get()));
}

#[gpui::test]
fn set_code_language_does_not_reveal_offscreen_caret(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "top paragraph\n\n```python\nprint(1)\n```");
    caret_at(&editor, cx, 0, 0);
    draw(cx);
    let code_block = editor.read_with(cx, |e, _| {
        e.model()
            .document()
            .leaves()
            .find(|block| block.code_language().is_some())
            .expect("code block")
            .id()
    });
    editor.update(cx, |e, cx| {
        e.set_code_language(code_block, Some("rust".into()), cx);
    });
    assert!(editor.read_with(cx, |e, _| !e.reveal.get()));
    assert_eq!(
        editor.read_with(cx, |e, _| {
            e.model()
                .document()
                .block(code_block)
                .and_then(|b| b.code_language())
                .map(str::to_owned)
        }),
        Some("rust".to_owned()),
    );
}

#[gpui::test]
fn code_fence_input_rule_and_code_editing(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    type_text(cx, "```rust");
    keys(cx, "enter");
    assert_eq!(source(&editor, cx), "```rust\n\n```");
    type_text(cx, "fn a() {");
    keys(cx, "enter tab");
    type_text(cx, "x");
    keys(cx, "enter");
    type_text(cx, "}");
    assert_eq!(source(&editor, cx), "```rust\nfn a() {\n    x\n}\n```");
    // The renderer draws the code (highlighted) and reports its layout.
    draw(cx);
    assert!(editor.read_with(cx, |e, _| {
        let c = e.model().caret().unwrap();
        e.frame.borrow().caret_bounds(c, px(1.)).is_some()
    }));
    // IME inside code.
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| {
            e.replace_and_mark_text_in_range(None, "ni", None, window, cx);
            e.replace_and_mark_text_in_range(None, "你", None, window, cx);
            e.replace_text_in_range(None, "你", window, cx);
        })
    });
    assert_eq!(source(&editor, cx), "```rust\nfn a() {\n    x\n}你\n```");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "```rust\nfn a() {\n    x\n}\n```");
    // Arrow down past the end leaves the block.
    keys(cx, "down");
    type_text(cx, "after");
    assert_eq!(
        source(&editor, cx),
        "```rust\nfn a() {\n    x\n}\n```\n\nafter"
    );
}

#[gpui::test]
fn exiting_code_block_then_typing_is_two_undo_steps(cx: &mut TestAppContext) {
    for exit in ["enter enter", "down"] {
        let (editor, cx) = open(cx, "```\ncode\n```");
        let id = editor.read_with(cx, |e, _| {
            e.model().document().leaves().next().unwrap().id()
        });
        editor.update(cx, |e, _| {
            e.model
                .set_selection(BlockSelection::caret(BlockPosition::new(id, 4)))
                .unwrap()
        });
        keys(cx, exit);
        type_text(cx, "after");
        assert_eq!(source(&editor, cx), "```\ncode\n```\n\nafter", "{exit}");
        keys(cx, "M-z");
        assert!(
            !source(&editor, cx).contains("after"),
            "{exit}: typing undone first"
        );
        assert_eq!(
            editor.read_with(cx, |e, _| e.model().document().leaves().count()),
            2,
            "{exit}"
        );
        keys(cx, "M-z");
        assert_eq!(
            editor.read_with(cx, |e, _| e.model().document().leaves().count()),
            1,
            "{exit}"
        );
    }
}

#[gpui::test]
fn code_block_highlighter_is_applied(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (editor, cx) = open(cx, "```rust\nfn a\n```");
    let log = seen.clone();
    cx.update(|_, cx| {
        gpui_kit::base::text::TextViewDefaults::new()
            .with_code_block_highlighter(move |block| {
                log.lock().unwrap().push(block.code().to_string());
                vec![(
                    0..2,
                    gpui::HighlightStyle {
                        color: Some(gpui::red()),
                        ..Default::default()
                    },
                )]
            })
            .install(cx)
    });
    editor.update(cx, |_, cx| cx.notify());
    draw(cx);
    assert!(
        seen.lock().unwrap().iter().any(|c| c == "fn a"),
        "the editor's code block is highlighted: {:?}",
        seen.lock().unwrap()
    );
    // Editing re-highlights the new code.
    let id = editor.read_with(cx, |e, _| {
        e.model().document().leaves().next().unwrap().id()
    });
    editor.update(cx, |e, _| {
        e.model
            .set_selection(BlockSelection::caret(BlockPosition::new(id, 4)))
            .unwrap()
    });
    type_text(cx, "()");
    draw(cx);
    assert!(seen.lock().unwrap().iter().any(|c| c == "fn a()"));
}

#[gpui::test]
fn code_fence_with_space_converts(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "");
    type_text(cx, "``` ");
    type_text(cx, "code");
    assert_eq!(source(&editor, cx), "```\ncode\n```");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "```\n\n```");
    keys(cx, "M-z");
    assert_eq!(
        source(&editor, cx),
        "\\`\\`\\` ",
        "undo restores the typed fence"
    );
}

/// Review fix: typing over a node-selected table replaces it with a
/// paragraph holding the text, as one undo step.
#[gpui::test]
fn typing_over_selected_table_replaces_it(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, TABLE_DOC);
    let original = source(&editor, cx);
    let last = editor.read_with(cx, |e, _| e.model().document().leaves().count() - 1);
    caret_at(&editor, cx, last, 0);
    keys(cx, "backspace");
    type_text(cx, "z");
    assert_eq!(source(&editor, cx), "a\n\nz\n\nb");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), original, "one undo step");
    keys(cx, "M-shift-z");
    assert_eq!(source(&editor, cx), "a\n\nz\n\nb", "redo replays both");
}

/// Phase 4d (#3113 semantics): an inline atom is one editing unit.
#[gpui::test]
fn inline_atom_is_one_unit(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "a![pic](x.png)b");
    caret_at(&editor, cx, 0, 1);
    // Shift+Right selects the whole atom; copy gives its Markdown.
    keys(cx, "shift-right");
    let (anchor, head) = editor.read_with(cx, |e, _| match e.model().selection() {
        BlockSelection::Text { anchor, head } => (anchor.offset, head.offset),
        _ => panic!("text selection"),
    });
    assert_eq!((anchor, head), (1, 4));
    keys(cx, "M-c");
    let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert_eq!(copied, "![pic](x.png)");
    // The first Backspace arms the image, the second removes it whole.
    caret_at(&editor, cx, 0, 1);
    keys(cx, "right");
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret().unwrap().offset),
        4
    );
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "a![pic](x.png)b");
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "ab");
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "a![pic](x.png)b");
    // Typing next to it never merges into it.
    caret_at(&editor, cx, 0, 4);
    type_text(cx, "c");
    assert_eq!(source(&editor, cx), "a![pic](x.png)cb");
    // Cut of a selection holding it, then paste, round-trips.
    caret_at(&editor, cx, 0, 0);
    keys(cx, "shift-right shift-right shift-right M-x");
    assert_eq!(source(&editor, cx), "b");
    keys(cx, "M-v");
    assert_eq!(source(&editor, cx), "a![pic](x.png)cb");
}

/// Paragraphs with inline code render through the single-`Inline` path in
/// the editor, so they report a layout (caret, clicks, up/down).
#[gpui::test]
fn inline_code_paragraph_is_laid_out(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "a `b` c");
    draw(cx);
    let at = editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().next().unwrap().id();
        let f = e.frame.borrow();
        let leaf = f
            .leaf(id)
            .expect("inline-code paragraph reports its layout");
        let p = leaf.caret_point(3);
        gpui::point(p.x + px(0.5), p.y + leaf.line_height() / 2.)
    });
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret().unwrap().offset),
        3
    );
}

/// Window point at the middle of the inline atom starting at `offset` in the
/// first leaf.
pub(super) fn atom_point(
    editor: &Entity<BlockEditorState>,
    cx: &mut VisualTestContext,
    offset: usize,
) -> gpui::Point<gpui::Pixels> {
    draw(cx);
    editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().next().unwrap().id();
        let f = e.frame.borrow();
        let leaf = f.leaf(id).expect("mixed paragraph reports its pieces");
        let l = leaf.caret_point(offset);
        let r = leaf.caret_point(offset + 3);
        gpui::point((l.x + r.x) / 2., l.y + leaf.line_height() / 2.)
    })
}

#[gpui::test]
fn image_paragraph_has_caret_clicks_and_atom_selection(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "ab![pic](x.png)cd\n\nnext");
    draw(cx);
    // Laid out: carets before and after the atom are distinct, text after
    // the image is right of it.
    let (before, after, end) = editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().next().unwrap().id();
        let f = e.frame.borrow();
        let leaf = f.leaf(id).expect("mixed paragraph reports its pieces");
        (
            leaf.caret_point(2),
            leaf.caret_point(5),
            leaf.caret_point(7),
        )
    });
    assert!(
        after.x >= before.x && end.x > after.x,
        "{before:?} {after:?} {end:?}"
    );
    // Click in the text after the image places the caret there.
    let at = gpui::point(end.x - px(1.), end.y + px(2.));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    let caret = editor.read_with(cx, |e, _| e.model().caret().unwrap());
    assert_eq!(caret_leaf(&editor, cx), Some(0));
    assert!(caret.offset >= 6, "{caret:?}");
    // Down goes to the next paragraph, up comes back into the mixed one.
    keys(cx, "down");
    assert_eq!(caret_leaf(&editor, cx), Some(1));
    keys(cx, "up");
    assert_eq!(caret_leaf(&editor, cx), Some(0));
    // A click on the image selects it whole.
    assert!(after.x > before.x, "the image has width");
    {
        let at = atom_point(&editor, cx, 2);
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
        let sel = editor.read_with(cx, |e, _| e.model().selection().clone());
        let BlockSelection::Text { anchor, head } = sel else {
            panic!("{sel:?}")
        };
        assert_eq!((anchor.offset, head.offset), (2, 5));
        // Selection paints on the text pieces too.
        keys(cx, "shift-right shift-right");
        assert!(!editor.update(cx, |e, _| e.selection_ranges()).is_empty());
    }
}

#[gpui::test]
fn image_only_paragraph_is_laid_out(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "a\n\n![pic](x.png)\n\nb");
    draw(cx);
    let laid_out = editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().nth(1).unwrap().id();
        e.frame.borrow().leaf(id).is_some()
    });
    assert!(laid_out);
    caret_at(&editor, cx, 0, 1);
    keys(cx, "down");
    assert_eq!(caret_leaf(&editor, cx), Some(1));
    keys(cx, "down");
    assert_eq!(caret_leaf(&editor, cx), Some(2));
}

/// Inline code keeps its pill (InlineFlow) in the editor, and the caret
/// geometry follows the padded text.
#[gpui::test]
fn inline_code_keeps_pill_and_caret_geometry(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "ab `cd` ef");
    draw(cx);
    let (b, c, d) = editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().next().unwrap().id();
        let f = e.frame.borrow();
        let leaf = f.leaf(id).unwrap();
        (
            leaf.caret_point(3),
            leaf.caret_point(4),
            leaf.caret_point(5),
        )
    });
    assert!(b.x < c.x && c.x < d.x, "{b:?} {c:?} {d:?}");
    // Clicking between `c` and `d` puts the caret at 4.
    let at = gpui::point(c.x, c.y + px(3.));
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret().unwrap().offset),
        4
    );
    type_text(cx, "X");
    assert_eq!(source(&editor, cx), "ab `cXd` ef");
}

/// Phase 5: frames without an edit reuse the cached cull units and height
/// index (no per-frame walk of every block); an edit rebuilds them once.
#[gpui::test]
fn cull_units_are_cached_per_revision(cx: &mut TestAppContext) {
    let doc: String = (0..2000).map(|i| format!("paragraph {i}\n\n")).collect();
    let (editor, cx) = open(cx, &doc);
    draw(cx);
    draw(cx);
    let rebuilds =
        |cx: &mut VisualTestContext| editor.read_with(cx, |e, _| e.cull.borrow().index.rebuilds);
    let steady = rebuilds(cx);
    caret_at(&editor, cx, 1, 0);
    keys(cx, "down down right");
    draw(cx);
    assert_eq!(rebuilds(cx), steady, "selection changes do not rebuild");
    type_text(cx, "x");
    draw(cx);
    assert_eq!(rebuilds(cx), steady, "plain text edits reuse cull index");
    keys(cx, "enter");
    draw(cx);
    assert_eq!(rebuilds(cx), steady + 1, "structural edit rebuilds once");
    let rendered = editor.read_with(cx, |e, _| e.cull.borrow().rendered);
    assert!(rendered < 400, "culled: {rendered} of 2000 laid out");
}

/// Phase 5 accessibility: per-block roles and the D8 root value.
#[gpui::test]
fn accessibility_roles_and_cached_value(cx: &mut TestAppContext) {
    use gpui::Role;
    let (editor, cx) = open(
        cx,
        "# Title\n\ntext ![i](x.png)\n\n- a\n\n```\ncode\n```\n\n---",
    );
    draw(cx);
    let roles: Vec<_> = editor.update(cx, |e, _| {
        let top_ids = e.snapshot().top_ids.clone();
        top_ids
            .iter()
            .filter_map(|&id| e.project_block(id))
            .flat_map(|b| b.nodes.clone())
            .map(|n| crate::element::block_role(&n))
            .collect()
    });
    assert_eq!(
        roles,
        vec![
            Some((Role::Heading, Some(1))),
            Some((Role::Paragraph, None)),
            Some((Role::List, None)),
            Some((Role::Code, None)),
            Some((Role::Splitter, None)),
        ]
    );
    let value = editor.read_with(cx, |e, _| e.accessible_value());
    assert_eq!(value.as_ref(), "Title\ntext \na\ncode");
    // Cached for the current revision.
    let cached = editor.read_with(cx, |e, _| {
        e.a11y_value.borrow().as_ref().map(|(rev, _)| *rev) == Some(e.model().revision())
    });
    assert!(cached);
    caret_at(&editor, cx, 0, 5);
    type_text(cx, "!");
    let edited = editor.read_with(cx, |e, _| e.accessible_value());
    assert!(edited.starts_with("Title!\n"));
}

pub(super) fn leaf_text(editor: &Entity<BlockEditorState>, cx: &VisualTestContext, ix: usize) -> String {
    editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().nth(ix).unwrap().id();
        e.model.doc.leaf_text(id).unwrap_or_default().to_string()
    })
}

pub(super) fn type_chars(cx: &mut VisualTestContext, text: &str) {
    for ch in text.chars() {
        type_text(cx, &ch.to_string());
    }
}

#[gpui::test]
fn inline_mark_input_rules(cx: &mut TestAppContext) {
    for (typed, expected) in [
        ("a `x`", "a `x`"),
        ("a **b**", "a **b**"),
        ("a *i*", "a *i*"),
        ("a ~~s~~", "a ~~s~~"),
    ] {
        let (editor, cx) = open(cx, "");
        type_chars(cx, typed);
        assert_eq!(source(&editor, cx), expected, "{typed}");
        let marked = &expected[2..];
        let plain = marked.trim_matches(['`', '*', '~']);
        assert_eq!(
            leaf_text(&editor, cx, 0),
            format!("a {plain}"),
            "delimiters dropped"
        );
        // Typing on is outside the span.
        type_text(cx, "z");
        assert_eq!(source(&editor, cx), format!("{expected}z"), "{typed}");
        // Undo: first the "z", then the rule (literal delimiters come back).
        keys(cx, "M-z");
        assert_eq!(source(&editor, cx), expected);
        keys(cx, "M-z");
        assert_eq!(leaf_text(&editor, cx, 0), typed, "undo restores {typed}");
    }
}

#[gpui::test]
fn inline_mark_rules_do_not_fire_in_code_or_on_padding(cx: &mut TestAppContext) {
    // Inside an inline code span: literal.
    let (editor, cx) = open(cx, "`ab`");
    caret_at(&editor, cx, 0, 1);
    type_chars(cx, "*x*");
    assert_eq!(source(&editor, cx), "`a*x*b`");
    // Space-padded and half-bold: no rule.
    let (editor, cx) = open(cx, "");
    type_chars(cx, "2 * 3 *");
    assert_eq!(leaf_text(&editor, cx, 0), "2 * 3 *");
    let (editor, cx) = open(cx, "");
    type_chars(cx, "**a*");
    assert_eq!(leaf_text(&editor, cx, 0), "**a*");
    type_text(cx, "*");
    assert_eq!(source(&editor, cx), "**a**");
}

#[gpui::test]
fn inline_code_shortcut_button_paste_and_marks(cx: &mut TestAppContext) {
    // Cmd/Ctrl-E over a selection.
    let (editor, cx) = open(cx, "a x b");
    editor.update(cx, |e, cx| {
        let id = e.model().document().leaves().next().unwrap().id();
        e.set_selection(
            BlockSelection::Text {
                anchor: BlockPosition::new(id, 2),
                head: BlockPosition::new(id, 3),
            },
            cx,
        )
        .unwrap();
    });
    keys(cx, "M-e");
    assert_eq!(source(&editor, cx), "a `x` b");
    // The story toolbar button runs the same command.
    editor.update(cx, |e, cx| {
        e.run(crate::EditorCommand::ToggleMark(crate::MarkKind::Code), cx)
            .unwrap();
    });
    assert_eq!(source(&editor, cx), "a x b");
    // Bold over code leaves the code alone.
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "a `x` b");
    keys(cx, "M-a M-b");
    assert_eq!(source(&editor, cx), "**a** `x` **b**");
    // Paste of `x` is code, and round-trips.
    let (editor, cx) = open(cx, "");
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("`x`".into()));
    keys(cx, "M-v");
    assert_eq!(source(&editor, cx), "`x`");
    assert_eq!(leaf_text(&editor, cx, 0), "x");
}

/// QA: empty paragraphs, list items, headings and table cells get a caret,
/// sized to the font (ascent + descent), not the full line box.
#[gpui::test]
fn empty_leaves_have_a_font_sized_caret(cx: &mut TestAppContext) {
    for (src, keys_) in [
        ("a", "end enter"),
        ("- a", "end enter"),
        ("# a", "end backspace"),
        ("| x | y |\n| --- | --- |\n|  | 2 |", ""),
    ] {
        let (editor, cx) = open(cx, src);
        caret_at(&editor, cx, if src.starts_with('|') { 2 } else { 0 }, 0);
        if !keys_.is_empty() {
            keys(cx, keys_);
        }
        draw(cx);
        let (caret, line) = editor.read_with(cx, |e, _| {
            let c = e.model().caret().unwrap();
            let f = e.frame.borrow();
            let leaf = f.leaf(c.block).expect("empty leaf is laid out");
            assert!(e.model().document().leaves().count() > 0);
            (f.caret_bounds(c, px(1.)).unwrap(), leaf.bounds())
        });
        assert!(caret.size.height > px(0.), "{src}");
        assert!(
            caret.size.height < line.size.height,
            "{src}: caret {caret:?} line {line:?}"
        );
        assert!(line.contains(&caret.center()), "{src}");
    }
}

/// QA: a click anywhere in an empty cell's area puts the caret in that cell,
/// and Backspace after a table selects the table node, then deletes it.
#[gpui::test]
fn empty_cell_click_and_table_node_backspace(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "| x | y |\n| --- | --- |\n|  |  |\n\nb");
    let (cell, at) = editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().nth(3).unwrap().id();
        let b = e.frame.borrow().leaf(id).unwrap().bounds();
        (id, gpui::point(b.left() + px(2.), b.center().y))
    });
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    draw(cx);
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret().map(|c| c.block)),
        Some(cell)
    );
    caret_at(&editor, cx, 4, 0);
    keys(cx, "backspace");
    assert!(editor.read_with(cx, |e, _| matches!(
        e.model().selection(),
        BlockSelection::Blocks { .. }
    )));
    assert!(
        source(&editor, cx).contains("| x |"),
        "first Backspace only selects"
    );
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "b");
}

#[gpui::test]
fn left_edge_click_selects_code_block_for_deletion(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "a\n\n```\ncode\n```\n\nb");
    let b = top_bounds(&editor, cx)[1];
    let at = gpui::point(b.left() - px(4.), b.center().y);
    cx.simulate_click(at, Modifiers::none());
    draw(cx);
    keys(cx, "backspace");
    assert_eq!(source(&editor, cx), "a\n\nb");
}

#[gpui::test]
fn double_and_triple_click_select_word_and_block(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "hello brave world");
    let at = editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().next().unwrap().id();
        let p = e.frame.borrow().leaf(id).unwrap().caret_point(8);
        gpui::point(p.x, p.y + px(4.))
    });
    cx.simulate_event(gpui::MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    keys(cx, "M-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).unwrap(),
        "brave"
    );
    cx.simulate_event(gpui::MouseDownEvent {
        position: at,
        button: MouseButton::Left,
        click_count: 3,
        ..Default::default()
    });
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    keys(cx, "M-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).unwrap(),
        "hello brave world"
    );
}

#[gpui::test]
fn word_motion_and_word_selection(cx: &mut TestAppContext) {
    let w = if cfg!(target_os = "macos") {
        "alt"
    } else {
        "ctrl"
    };
    let (editor, cx) = open(cx, "hello brave world");
    caret_at(&editor, cx, 0, 0);
    keys(cx, &format!("{w}-right"));
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret().unwrap().offset),
        5
    );
    keys(cx, &format!("{w}-shift-right M-b"));
    assert_eq!(source(&editor, cx), "hello **brave** world");
    keys(cx, &format!("end {w}-left"));
    assert_eq!(
        editor.read_with(cx, |e, _| e.model().caret().unwrap().offset),
        12
    );
}

/// QA bold report: typing `**bold** and `code` and *it* end` one character
/// at a time through the platform input path (`replace_text_in_range` with
/// the range the platform read back), after a paragraph, after a heading,
/// into an emptied heading, and into a heading that was empty to begin with.
#[gpui::test]
fn inline_rules_through_the_platform_input_path(cx: &mut TestAppContext) {
    let typed = "**bold** and `code` and *it* end";
    let want = "**bold** and `code` and *it* end";
    for (src, leaf, off, prep, expected) in [
        (
            "Type here.\n\n## Lists\n\n- Bullet one",
            0,
            10,
            "end enter",
            format!("Type here.\n\n{want}\n\n## Lists\n\n- Bullet one"),
        ),
        (
            "Type here.\n\n## Lists\n\n- Bullet one",
            1,
            5,
            "end enter",
            format!("Type here.\n\n## Lists\n\n{want}\n\n- Bullet one"),
        ),
        // D19: Backspace that empties a heading leaves a paragraph.
        (
            "# Title\n\n## x\n\nUndo",
            1,
            1,
            "backspace",
            format!("# Title\n\n{want}\n\nUndo"),
        ),
        // An empty heading (from source) still takes the typed rules.
        (
            "# Title\n\n## \n\nUndo",
            1,
            0,
            "end",
            format!("# Title\n\n## {want}\n\nUndo"),
        ),
    ] {
        let (editor, cx) = open(cx, src);
        caret_at(&editor, cx, leaf, off);
        keys(cx, prep);
        for ch in typed.chars() {
            cx.update(|window, cx| {
                editor.update(cx, |e, cx| {
                    let r = e.selected_text_range(false, window, cx).map(|s| s.range);
                    e.replace_text_in_range(r, &ch.to_string(), window, cx)
                })
            });
            draw(cx);
        }
        assert_eq!(source(&editor, cx), expected);
    }
}

fn ime_type(editor: &Entity<BlockEditorState>, cx: &mut VisualTestContext, typed: &str) {
    for ch in typed.chars() {
        cx.update(|window, cx| {
            editor.update(cx, |e, cx| {
                let r = e.selected_text_range(false, window, cx).map(|s| s.range);
                e.replace_text_in_range(r, &ch.to_string(), window, cx)
            })
        });
        draw(cx);
    }
}

#[gpui::test]
fn d13_default_block_and_link_rules(cx: &mut TestAppContext) {
    for (typed, then, expected) in [
        ("[ ] todo", "", "Start\n\n- [ ] todo"),
        ("[x] done", "", "Start\n\n- [x] done"),
        ("- [ ] dash", "", "Start\n\n- [ ] dash"),
        ("> quoted", "", "Start\n\n> quoted"),
        ("---", "enter", "Start\n\n---"),
        (
            "see [docs](https://x.dev) now",
            "",
            "Start\n\nsee [docs](https://x.dev) now",
        ),
    ] {
        let (editor, cx) = open(cx, "Start");
        caret_at(&editor, cx, 0, 5);
        keys(cx, "end enter");
        ime_type(&editor, cx, typed);
        if !then.is_empty() {
            keys(cx, then);
        }
        assert_eq!(source(&editor, cx).trim_end(), expected, "typing {typed:?}");
    }
}

#[gpui::test]
fn d13_each_rule_is_one_undo_step(cx: &mut TestAppContext) {
    for (typed, literal) in [("[x] ", "[x]"), ("> ", "\\>"), ("[a](u)", "[a](u)")] {
        let (editor, cx) = open(cx, "Start");
        caret_at(&editor, cx, 0, 5);
        keys(cx, "end enter");
        ime_type(&editor, cx, typed);
        keys(cx, &format!("{M}-z"));
        let got = source(&editor, cx);
        assert_eq!(
            got.trim_end(),
            format!("Start\n\n{literal}"),
            "undo {typed:?}"
        );
    }
}

#[gpui::test]
fn d13_rules_can_be_disabled(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "Start");
    editor.update(cx, |e, _| e.set_input_rules([]));
    caret_at(&editor, cx, 0, 5);
    keys(cx, "end enter");
    ime_type(&editor, cx, "# **b** ");
    let got = source(&editor, cx);
    assert!(!got.contains("\n# "), "{got:?}");
    assert!(
        got.contains("\\*\\*b\\*\\*") || got.contains("\\*\\*b"),
        "{got:?}"
    );
}

#[gpui::test]
fn d14_set_task_checked_is_one_undo_step(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "- [ ] a");
    caret_at(&editor, cx, 0, 1);
    let leaf = editor.read_with(cx, |e, _| e.model.caret().unwrap().block);
    editor.update(cx, |e, cx| e.set_task_checked(leaf, true, cx));
    assert_eq!(source(&editor, cx).trim_end(), "- [x] a");
    keys(cx, &format!("{M}-z"));
    assert_eq!(source(&editor, cx).trim_end(), "- [ ] a");
}

#[gpui::test]
fn d14_task_and_link_round_trip(cx: &mut TestAppContext) {
    for src in [
        "- [ ] open\n- [x] done\n  - [ ] nested",
        "1. [x] first\n2. [ ] second",
        "see [docs](https://x.dev) and [t](https://u \"Title\")",
    ] {
        let (editor, cx) = open(cx, src);
        assert_eq!(source(&editor, cx).trim_end(), src, "round trip");
    }
    // A quote containing literal brackets keeps the original source.
    let (editor, cx) = open(cx, "> [x] not a task");
    assert_eq!(source(&editor, cx), "> [x] not a task");
}

fn event_log(
    editor: &Entity<BlockEditorState>,
    cx: &mut VisualTestContext,
) -> std::rc::Rc<std::cell::RefCell<Vec<crate::BlockEditorEvent>>> {
    let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let l = log.clone();
    cx.update(|_, cx| {
        cx.subscribe(editor, move |_, event: &crate::BlockEditorEvent, _| {
            l.borrow_mut().push(event.clone());
        })
        .detach();
    });
    log
}

pub(super) fn first_line_point(
    editor: &Entity<BlockEditorState>,
    cx: &VisualTestContext,
    leaf: usize,
    dx: Pixels,
) -> gpui::Point<Pixels> {
    editor.read_with(cx, |e, _| {
        let f = e.frame.borrow();
        let l = &f.leaves[leaf];
        l.bounds().origin + gpui::point(dx, l.line_height() / 2.)
    })
}

#[gpui::test]
fn d14_click_task_checkbox_toggles_in_one_undo_step(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "- [ ] a\n- [x] b");
    let p = first_line_point(&editor, cx, 0, px(-10.));
    cx.simulate_click(p, Modifiers::none());
    draw(cx);
    assert_eq!(source(&editor, cx).trim_end(), "- [x] a\n- [x] b");
    let p = first_line_point(&editor, cx, 1, px(-10.));
    cx.simulate_click(p, Modifiers::none());
    draw(cx);
    assert_eq!(source(&editor, cx).trim_end(), "- [x] a\n- [ ] b");
    keys(cx, &format!("{M}-z"));
    assert_eq!(source(&editor, cx).trim_end(), "- [x] a\n- [x] b");
    keys(cx, &format!("{M}-z"));
    assert_eq!(source(&editor, cx).trim_end(), "- [ ] a\n- [x] b");
    // A click in the text still places the caret.
    let p = first_line_point(&editor, cx, 0, px(1.));
    cx.simulate_click(p, Modifiers::none());
    assert_eq!(source(&editor, cx).trim_end(), "- [ ] a\n- [x] b");
}

#[gpui::test]
fn d14_hover_and_secondary_click_on_link(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "[docs](https://x.dev) tail");
    let log = event_log(&editor, cx);
    let on = first_line_point(&editor, cx, 0, px(4.));
    cx.simulate_mouse_move(on, None, Modifiers::none());
    assert_eq!(
        editor.read_with(cx, |e, _| e.hovered_link().cloned()),
        Some("https://x.dev".into())
    );
    let off = first_line_point(&editor, cx, 0, px(500.));
    cx.simulate_mouse_move(off, None, Modifiers::none());
    assert_eq!(editor.read_with(cx, |e, _| e.hovered_link().cloned()), None);
    // A plain click edits; Cmd/Ctrl+click emits LinkClicked, no edit.
    let before = editor.read_with(cx, |e, _| e.model.selection.clone());
    cx.simulate_click(on, secondary_modifier());
    let clicked: Vec<_> = log
        .borrow()
        .iter()
        .filter_map(|e| match e {
            crate::BlockEditorEvent::LinkClicked { url } => Some(url.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(clicked, vec![gpui::SharedString::from("https://x.dev")]);
    assert_eq!(
        editor.read_with(cx, |e, _| e.model.selection.clone()),
        before
    );
    cx.simulate_click(on, Modifiers::none());
    assert_eq!(
        log.borrow()
            .iter()
            .filter(|e| matches!(e, crate::BlockEditorEvent::LinkClicked { .. }))
            .count(),
        1
    );
}
