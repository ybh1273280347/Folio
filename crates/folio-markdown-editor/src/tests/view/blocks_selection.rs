use super::*;

#[gpui::test]
fn d14_cmd_k_requests_popover_and_set_link_edits(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "hello world");
    let log = event_log(&editor, cx);
    // Add: select "world", Cmd/Ctrl+K, host calls set_link.
    editor.update(cx, |e, _| {
        let b = e.model.caret().unwrap().block;
        let _ = e.model.set_selection(BlockSelection::Text {
            anchor: BlockPosition::new(b, 6),
            head: BlockPosition::new(b, 11),
        });
    });
    keys(cx, &format!("{M}-k"));
    assert!(
        log.borrow()
            .iter()
            .any(|e| matches!(e, crate::BlockEditorEvent::EditLinkRequested { url: None }))
    );
    editor.update(cx, |e, cx| e.set_link(Some("https://a.dev"), cx));
    assert_eq!(
        source(&editor, cx).trim_end(),
        "hello [world](https://a.dev)"
    );
    // Edit: caret inside the link, Cmd/Ctrl+K reports the current url.
    caret_at(&editor, cx, 0, 8);
    keys(cx, &format!("{M}-k"));
    assert!(log.borrow().iter().any(|e| matches!(
        e,
        crate::BlockEditorEvent::EditLinkRequested { url: Some(u) } if u == "https://a.dev"
    )));
    editor.update(cx, |e, cx| e.set_link(Some("https://b.dev"), cx));
    assert_eq!(
        source(&editor, cx).trim_end(),
        "hello [world](https://b.dev)"
    );
    // Remove at caret, then undo is one step each.
    caret_at(&editor, cx, 0, 8);
    editor.update(cx, |e, cx| e.set_link(None, cx));
    assert_eq!(source(&editor, cx).trim_end(), "hello world");
    keys(cx, &format!("{M}-z"));
    assert_eq!(
        source(&editor, cx).trim_end(),
        "hello [world](https://b.dev)"
    );
    keys(cx, &format!("{M}-z"));
    assert_eq!(
        source(&editor, cx).trim_end(),
        "hello [world](https://a.dev)"
    );
}

#[gpui::test]
fn d14_toolbar_task_toggle(cx: &mut TestAppContext) {
    // The story's Task button runs `EditorCommand::ToggleTask`.
    let (editor, cx) = open(cx, "- a");
    caret_at(&editor, cx, 0, 1);
    editor.update(cx, |e, cx| {
        let _ = e.run(crate::EditorCommand::ToggleTask, cx);
    });
    assert_eq!(source(&editor, cx).trim_end(), "- [ ] a");
    editor.update(cx, |e, cx| {
        let _ = e.run(crate::EditorCommand::ToggleTask, cx);
    });
    assert_eq!(source(&editor, cx).trim_end(), "- a");
}

pub(super) fn caret_cell(editor: &Entity<BlockEditorState>, cx: &VisualTestContext) -> Option<(usize, usize)> {
    editor.read_with(cx, |e, _| {
        let (table, cell) = e.model.current_cell()?;
        crate::table::cell_coords(&e.model.doc, table, cell)
    })
}

#[gpui::test]
fn d13_table_rule_on_enter(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "Start");
    caret_at(&editor, cx, 0, 5);
    keys(cx, "end enter");
    ime_type(&editor, cx, "| Name | **Age** |");
    // Not on the closing '|': still a paragraph.
    assert_eq!(source(&editor, cx), "Start\n\n\\| Name \\| **Age** \\|");
    keys(cx, "enter");
    assert_eq!(
        source(&editor, cx).trim_end(),
        "Start\n\n| Name | **Age** |\n| --- | --- |\n|  |  |"
    );
    assert_eq!(caret_cell(&editor, cx), Some((1, 0)));
    ime_type(&editor, cx, "Ann");
    assert_eq!(leaf_text(&editor, cx, 3), "Ann");
    keys(cx, &format!("{M}-z"));
    keys(cx, &format!("{M}-z"));
    assert_eq!(source(&editor, cx), "Start\n\n\\| Name \\| **Age** \\|");
    // A one-cell row and a non-row are handled; disabled rule types literally.
    let (editor, cx) = open(cx, "| solo |");
    caret_at(&editor, cx, 0, 8);
    keys(cx, "enter");
    assert_eq!(source(&editor, cx).trim_end(), "| solo |\n| --- |\n|  |");
    let (editor, cx) = open(cx, "a | b |");
    caret_at(&editor, cx, 0, 7);
    keys(cx, "enter");
    assert!(!source(&editor, cx).contains("---"));
}

#[gpui::test]
fn d13_enter_in_tables(cx: &mut TestAppContext) {
    let src = "| h1 | h2 |\n| --- | --- |\n| a | b |\n| c | d |";
    let (editor, cx) = open(cx, src);
    // Header (0,1) -> next row, same column; no undo step.
    caret_at(&editor, cx, 1, 1);
    keys(cx, "enter");
    assert_eq!(caret_cell(&editor, cx), Some((1, 1)));
    assert_eq!(source(&editor, cx).trim_end(), src);
    keys(cx, "enter");
    assert_eq!(caret_cell(&editor, cx), Some((2, 1)));
    // Last row: append an empty row, caret in its first cell.
    keys(cx, "enter");
    assert_eq!(caret_cell(&editor, cx), Some((3, 0)));
    assert_eq!(source(&editor, cx).trim_end(), format!("{src}\n|  |  |"));
    // All-empty row: removed, caret in a new paragraph after the table.
    keys(cx, "enter");
    assert_eq!(caret_cell(&editor, cx), None);
    ime_type(&editor, cx, "after");
    assert_eq!(source(&editor, cx).trim_end(), format!("{src}\n\nafter"));
    // One undo step each.
    keys(cx, &format!("{M}-z"));
    keys(cx, &format!("{M}-z"));
    assert_eq!(source(&editor, cx).trim_end(), format!("{src}\n|  |  |"));
    keys(cx, &format!("{M}-z"));
    assert_eq!(source(&editor, cx).trim_end(), src);
}

#[gpui::test]
fn d13_shift_enter_is_a_cell_soft_break(cx: &mut TestAppContext) {
    let src = "| h |\n| --- |\n| ab |";
    let (editor, cx) = open(cx, src);
    caret_at(&editor, cx, 1, 1);
    keys(cx, "shift-enter");
    assert_eq!(source(&editor, cx).trim_end(), "| h |\n| --- |\n| a<br>b |");
    keys(cx, &format!("{M}-z"));
    assert_eq!(source(&editor, cx).trim_end(), src);
}

#[gpui::test]
fn cell_breaks_load_as_newlines_and_tab_moves_to_the_next_cell(cx: &mut TestAppContext) {
    let br = "| x<br>y | z |\n| --- | --- |\n| 1<br>2<br>3 |  |";
    let (editor, cx) = open(cx, br);
    assert_eq!(leaf_text(&editor, cx, 2), "1\n2\n3");
    // Tab unchanged: next cell, text selected.
    caret_at(&editor, cx, 0, 0);
    keys(cx, "tab");
    assert_eq!(caret_cell(&editor, cx), Some((0, 1)));
}

#[gpui::test]
fn d13_leave_table_with_down_or_secondary_enter(cx: &mut TestAppContext) {
    let src = "| h |\n| --- |\n| a |";
    // Cmd/Ctrl+Enter with no block after: creates a paragraph (undoable).
    let (editor, cx) = open(cx, src);
    caret_at(&editor, cx, 0, 1);
    keys(cx, &format!("{M}-enter"));
    assert_eq!(caret_cell(&editor, cx), None);
    ime_type(&editor, cx, "p");
    assert_eq!(source(&editor, cx).trim_end(), format!("{src}\n\np"));
    // Down past the last row into an existing paragraph: no new block.
    let (editor, cx) = open(cx, &format!("{src}\n\nnext"));
    caret_at(&editor, cx, 1, 1);
    keys(cx, "down");
    assert_eq!(caret_cell(&editor, cx), None);
    assert_eq!(source(&editor, cx).trim_end(), format!("{src}\n\nnext"));
    let (leaf, offset) = caret_pos(&editor, cx);
    assert_eq!(leaf, 2);
    let mut expected = String::from("next");
    expected.insert(offset, 'X');
    ime_type(&editor, cx, "X");
    assert_eq!(leaf_text(&editor, cx, 2), expected);
    // Down with nothing after creates one; one undo removes it.
    let (editor, cx) = open(cx, src);
    caret_at(&editor, cx, 1, 1);
    keys(cx, "down");
    assert_eq!(caret_cell(&editor, cx), None);
    assert_eq!(source(&editor, cx).trim_end(), src);
    keys(cx, &format!("{M}-z"));
    assert_eq!(
        caret_cell(&editor, cx),
        Some((1, 0)).or(caret_cell(&editor, cx))
    );
}

fn src_after(
    editor: &Entity<BlockEditorState>,
    cx: &mut VisualTestContext,
    ks: &str,
    typed: &str,
) -> String {
    if !ks.is_empty() {
        keys(cx, ks);
    }
    ime_type(editor, cx, typed);
    source(editor, cx).trim_end().to_string()
}

#[gpui::test]
fn d16_blockquote_exit(cx: &mut TestAppContext) {
    // Enter twice at the end leaves the quote; one undo step back.
    let (editor, cx) = open(cx, "> a");
    caret_at(&editor, cx, 0, 1);
    assert_eq!(src_after(&editor, cx, "enter enter", "x"), "> a\n\nx");
    keys(cx, &format!("{M}-z"));
    keys(cx, &format!("{M}-z"));
    assert_eq!(src_after(&editor, cx, "", "y"), "> a\n>\n> y");
    // In the middle: split around a new paragraph.
    let (editor, cx) = open(cx, "> a\n>\n> b");
    caret_at(&editor, cx, 0, 1);
    assert_eq!(
        src_after(&editor, cx, "enter enter", "x"),
        "> a\n\nx\n\n> b"
    );
    // A list in a quote: the list first, then the quote.
    let (editor, cx) = open(cx, "> - a");
    caret_at(&editor, cx, 0, 1);
    keys(cx, "enter enter");
    assert_eq!(src_after(&editor, cx, "", "q"), "> - a\n>\n> q");
    keys(cx, "backspace");
    assert_eq!(src_after(&editor, cx, "enter", "x"), "> - a\n\nx");
    // Backspace at the start of the first paragraph lifts it out.
    let (editor, cx) = open(cx, "> a\n>\n> b");
    caret_at(&editor, cx, 0, 0);
    assert_eq!(src_after(&editor, cx, "backspace", ""), "a\n\n> b");
    keys(cx, &format!("{M}-z"));
    assert_eq!(source(&editor, cx).trim_end(), "> a\n>\n> b");
    let (editor, cx) = open(cx, "> only");
    caret_at(&editor, cx, 0, 0);
    assert_eq!(src_after(&editor, cx, "backspace", ""), "only");
}

#[gpui::test]
fn d16_list_item_trailing_empty_paragraph(cx: &mut TestAppContext) {
    // Enter: up one level (an empty item of its own), then out.
    let (editor, cx) = open(cx, "- a\n  - b\n\n    c");
    caret_at(&editor, cx, 2, 1);
    keys(cx, "backspace");
    assert_eq!(src_after(&editor, cx, "enter", "x"), "- a\n  - b\n  - x");
    keys(cx, &format!("{M}-z"));
    keys(cx, &format!("{M}-z"));
    assert_eq!(
        source(&editor, cx).trim_end(),
        "- a\n  - b\n\n    c".replace("c", "").trim_end()
    );
    keys(cx, "enter enter");
    assert_eq!(src_after(&editor, cx, "", "y"), "- a\n  - b\n- y");
    // After leaving a code block in an item.
    let (editor, cx) = open(cx, "- a\n\n  ```\n  code\n  ```");
    caret_at(&editor, cx, 1, 4);
    keys(cx, "enter enter");
    assert_eq!(
        src_after(&editor, cx, "enter", "x"),
        "- a\n\n  ```\n  code\n  ```\n\n- x"
    );
    // Shift+Tab and Backspace lift it too, one undo step each.
    for k in ["shift-tab", "backspace"] {
        let (editor, cx) = open(cx, "- a\n\n  b");
        caret_at(&editor, cx, 1, 1);
        keys(cx, "backspace");
        let before = source(&editor, cx);
        assert_eq!(src_after(&editor, cx, k, "x"), "- a\n- x", "{k}");
        keys(cx, &format!("{M}-z"));
        keys(cx, &format!("{M}-z"));
        assert_eq!(source(&editor, cx), before, "{k}");
    }
}

#[gpui::test]
fn d16_checkbox_click_keeps_caret_and_shows_hand(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "- [ ] a\n- [ ] bc\n\n[l](u)");
    caret_at(&editor, cx, 1, 1);
    let before = editor.read_with(cx, |e, _| e.model.selection.clone());
    let p = first_line_point(&editor, cx, 0, px(-10.));
    cx.simulate_mouse_move(p, None, Modifiers::none());
    assert!(editor.read_with(cx, |e, _| e.pointer_hand));
    cx.simulate_mouse_down(p, MouseButton::Left, Modifiers::none());
    let q = first_line_point(&editor, cx, 1, px(200.));
    cx.simulate_mouse_move(q, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(q, MouseButton::Left, Modifiers::none());
    draw(cx);
    assert!(source(&editor, cx).starts_with("- [x] a\n- [ ] bc"));
    assert_eq!(
        editor.read_with(cx, |e, _| e.model.selection.clone()),
        before
    );
    // Text over a link: I-beam, hand only with Cmd/Ctrl held.
    let l = first_line_point(&editor, cx, 2, px(2.));
    cx.simulate_mouse_move(l, None, Modifiers::none());
    assert!(!editor.read_with(cx, |e, _| e.pointer_hand));
    cx.simulate_mouse_move(l, None, secondary_modifier());
    assert!(editor.read_with(cx, |e, _| e.pointer_hand));
}

#[gpui::test]
fn host_submit_policy_does_not_submit_composition_or_shift_enter(cx: &mut TestAppContext) {
    use crate::{BlockEditorEvent, SubmitPolicy};
    use std::{cell::Cell, rc::Rc};
    let (editor, cx) = open(cx, "draft");
    let submits = Rc::new(Cell::new(0));
    let count = submits.clone();
    let subscription = cx.update(|_, cx| {
        cx.subscribe(&editor, move |_, event: &BlockEditorEvent, _| {
            if matches!(event, BlockEditorEvent::SubmitRequested) {
                count.set(count.get() + 1);
            }
        })
    });
    editor.update(cx, |state, cx| {
        state.set_submit_policy(SubmitPolicy::Enter);
        cx.notify();
    });
    caret_at(&editor, cx, 0, 5);
    keys(cx, "enter");
    assert_eq!(submits.get(), 1);
    assert_eq!(source(&editor, cx), "draft");
    keys(cx, "M-enter");
    let after_secondary = 1 + usize::from(cfg!(target_os = "macos"));
    assert_eq!(submits.get(), after_secondary);
    assert_eq!(
        source(&editor, cx),
        if cfg!(target_os = "macos") {
            "draft"
        } else {
            "draft\n\n"
        }
    );
    keys(cx, "shift-enter");
    assert_eq!(submits.get(), after_secondary);
    cx.update(|window, cx| {
        editor.update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "雪", Some(0..1), window, cx);
        })
    });
    assert!(editor.read_with(cx, |state, _| state.is_composing()));
    keys(cx, "enter");
    assert_eq!(submits.get(), after_secondary);
    cx.update(|window, cx| editor.update(cx, |state, cx| state.unmark_text(window, cx)));
    keys(cx, "enter");
    assert_eq!(submits.get(), after_secondary + 1);
    editor.update(cx, |state, cx| {
        state.set_submit_policy(SubmitPolicy::ModifiedEnter);
        cx.notify();
    });
    keys(cx, "enter");
    assert_eq!(submits.get(), after_secondary + 1);
    keys(cx, "M-enter");
    assert_eq!(submits.get(), after_secondary + 2);
    drop(subscription);
}

#[gpui::test]
fn host_semantic_paste_intercepts_keyboard_and_native_action_once(cx: &mut TestAppContext) {
    use crate::ClipboardPolicy;
    use std::{cell::RefCell, rc::Rc};
    let (editor, cx) = open(cx, "draft");
    let pending = Rc::new(RefCell::new(Vec::new()));
    let captured = pending.clone();
    let subscription = cx.update(|_, cx| {
        cx.subscribe(&editor, move |_, event: &crate::BlockEditorEvent, _| {
            if let crate::BlockEditorEvent::PasteRequested { request, item } = event {
                captured.borrow_mut().push((request.clone(), item.clone()));
            }
        })
    });
    editor.update(cx, |state, _| {
        state.set_clipboard_policy(ClipboardPolicy::Host)
    });
    caret_at(&editor, cx, 0, 5);
    // TestAppContext uses its fake platform clipboard, never the OS clipboard.
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(" text".to_string())));
    keys(cx, "M-v");
    assert_eq!(source(&editor, cx), "draft");
    let (request, item) = pending.borrow_mut().pop().unwrap();
    assert_eq!(item.text().as_deref(), Some(" text"));
    editor.update(cx, |state, cx| {
        assert!(state.apply_paste(&request, Some(" text"), cx));
        assert!(!state.apply_paste(&request, Some(" text"), cx));
    });
    assert_eq!(source(&editor, cx), "draft text");
    cx.update(|window, cx| window.dispatch_action(Box::new(gpui_kit::base::input::Paste), cx));
    draw(cx);
    let (request, _) = pending.borrow_mut().pop().unwrap();
    editor.update(cx, |state, cx| {
        assert!(state.apply_paste(&request, None, cx));
        assert!(!state.apply_paste(&request, None, cx));
    });
    assert_eq!(source(&editor, cx), "draft text");
    // OsAction/native menu uses EntityInputHandler::paste, not input::Paste.
    cx.update(|window, cx| {
        editor.update(cx, |state, cx| {
            EntityInputHandler::paste(
                state,
                gpui::ClipboardItem::new_string(" native".into()),
                window,
                cx,
            );
        })
    });
    draw(cx);
    assert_eq!(source(&editor, cx), "draft text");
    assert_eq!(pending.borrow().len(), 1);
    let (request, item) = pending.borrow_mut().pop().unwrap();
    assert_eq!(item.text().as_deref(), Some(" native"));
    editor.update(cx, |state, cx| {
        assert!(state.apply_paste(&request, item.text().as_deref(), cx))
    });
    assert_eq!(source(&editor, cx), "draft text native");
    assert!(pending.borrow().is_empty());
    drop(subscription);
}

#[gpui::test]
fn host_image_placeholder_load_and_paste_never_issue_http(cx: &mut TestAppContext) {
    use crate::ImagePolicy;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    cx.update(|cx| {
        cx.set_http_client(gpui::http_client::FakeHttpClient::create(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            async {
                Err(anyhow::anyhow!(
                    "fake client: outbound image loading forbidden"
                ))
            }
        }));
        crate::init_for_tests(cx);
    });
    let initial = "![alt](https://attacker.example/load)\n\n| image |\n| --- |\n| ![cell](https://attacker.example/table) |";
    let (root, cx) = cx.add_window_view(|window, cx| {
        Root(cx.new(|cx| {
            BlockEditorState::new(window, cx)
                .with_image_policy(ImagePolicy::Placeholder)
                .with_source(initial)
        }))
    });
    let editor = root.read_with(cx, |root, _| root.0.clone());
    draw(cx);
    assert_eq!(source(&editor, cx), initial);
    caret_at(&editor, cx, 0, '\u{fffc}'.len_utf8());
    editor.update(cx, |state, cx| {
        state.paste(
            gpui::ClipboardItem::new_string("![pasted](https://attacker.example/paste)".into()),
            false,
            cx,
        )
    });
    draw(cx);
    assert!(source(&editor, cx).contains("https://attacker.example/paste"));
    editor.read_with(cx, |state, _| {
        let count = state
            .model()
            .document()
            .leaves()
            .map(|leaf| {
                state
                    .model()
                    .doc()
                    .inline(leaf.id())
                    .map_or(0, |text| text.atoms().len())
            })
            .sum::<usize>();
        assert_eq!(count, 3);
    });
    editor.update(cx, |state, cx| {
        let mut range = state.capture_caret().unwrap();
        state.replace_captured(&mut range, " after", cx).unwrap();
    });
    draw(cx);
    assert!(source(&editor, cx).contains(" after"));
    assert_eq!(requests.load(Ordering::SeqCst), 0);
}

/// Exercise policy-scoped bindings through the real dispatch tree, including
/// switching back to standalone policies on the same retained editor.
#[gpui::test]
fn host_composer_key_dispatch_keeps_structural_and_cell_breaks_distinct(cx: &mut TestAppContext) {
    use crate::{BlockEditorEvent, SubmitPolicy};
    use std::{cell::Cell, rc::Rc};

    let (editor, cx) = open(cx, "draft");
    let submits = Rc::new(Cell::new(0));
    let count = submits.clone();
    let _subscription = cx.update(|_, cx| {
        cx.subscribe(&editor, move |_, event: &BlockEditorEvent, _| {
            if matches!(event, BlockEditorEvent::SubmitRequested) {
                count.set(count.get() + 1);
            }
        })
    });
    editor.update(cx, |state, cx| {
        state.set_submit_policy(SubmitPolicy::Enter);
        cx.notify();
    });
    caret_at(&editor, cx, 0, 5);
    keys(cx, "enter");
    assert_eq!(submits.get(), 1);
    assert_eq!(source(&editor, cx), "draft");
    keys(cx, "shift-enter");
    type_text(cx, "next");
    assert_eq!(source(&editor, cx), "draft\n\nnext");
    editor.update(cx, |state, cx| state.set_source("- item", cx).unwrap());
    caret_at(&editor, cx, 0, 4);
    keys(cx, "shift-enter");
    type_text(cx, "next");
    assert_eq!(source(&editor, cx), "- item\n- next");
    keys(cx, "shift-enter shift-enter");
    type_text(cx, "after");
    assert_eq!(source(&editor, cx), "- item\n- next\n\nafter");

    let table = "| h1 | h2 |\n| --- | --- |\n| ab | cd |";
    editor.update(cx, |state, cx| state.set_source(table, cx).unwrap());
    caret_at(&editor, cx, 1, 1);
    keys(cx, "shift-enter");
    assert_eq!(caret_cell(&editor, cx), Some((1, 1)));
    assert_eq!(source(&editor, cx), table);
    keys(cx, "shift-tab");
    assert_eq!(caret_cell(&editor, cx), Some((1, 0)));
    keys(cx, "tab");
    assert_eq!(caret_cell(&editor, cx), Some((1, 1)));
    keys(cx, "tab");
    assert_eq!(caret_cell(&editor, cx), Some((2, 0)));
    assert_eq!(source(&editor, cx), format!("{table}\n|  |  |"));
    keys(cx, "shift-enter");
    assert_eq!(caret_cell(&editor, cx), None);
    type_text(cx, "after");
    assert_eq!(source(&editor, cx), format!("{table}\n\nafter"));

    editor.update(cx, |state, cx| state.set_source(table, cx).unwrap());
    caret_at(&editor, cx, 2, 1);
    keys(cx, "ctrl-enter");
    assert_eq!(
        source(&editor, cx),
        "| h1 | h2 |\n| --- | --- |\n| a<br>b | cd |"
    );
    assert_eq!(caret_cell(&editor, cx), Some((1, 0)));
    assert_eq!(submits.get(), 1);
    let before_submit = source(&editor, cx);
    keys(cx, "enter");
    assert_eq!(submits.get(), 2);
    assert_eq!(source(&editor, cx), before_submit);
    keys(cx, "shift-enter");
    assert_eq!(caret_cell(&editor, cx), Some((2, 0)));
    keys(cx, "shift-enter");
    assert_eq!(caret_cell(&editor, cx), None);
    #[cfg(target_os = "macos")]
    {
        let before = source(&editor, cx);
        keys(cx, "cmd-enter");
        assert_eq!(submits.get(), 3);
        assert_eq!(source(&editor, cx), before);
    }

    // Readonly and marked input cannot submit, split or insert a cell break.
    editor.update(cx, |state, cx| state.set_readonly(true, cx));
    let before = submits.get();
    let readonly_source = source(&editor, cx);
    keys(cx, "enter shift-enter ctrl-enter");
    #[cfg(target_os = "macos")]
    keys(cx, "cmd-enter");
    assert_eq!(submits.get(), before);
    assert_eq!(source(&editor, cx), readonly_source);
    editor.update(cx, |state, cx| state.set_readonly(false, cx));

    editor.update(cx, |state, cx| state.set_source(table, cx).unwrap());
    caret_at(&editor, cx, 2, 1);
    cx.update(|window, cx| {
        editor.update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "雪", Some(0..1), window, cx);
        })
    });
    let marked_source = source(&editor, cx);
    let before = submits.get();
    keys(cx, "enter shift-enter ctrl-enter");
    #[cfg(target_os = "macos")]
    keys(cx, "cmd-enter");
    assert_eq!(submits.get(), before);
    assert_eq!(source(&editor, cx), marked_source);
    cx.update(|window, cx| editor.update(cx, |state, cx| state.unmark_text(window, cx)));
    keys(cx, "enter");
    assert_eq!(submits.get(), before + 1);

    // Leaving composer mode restores structural Enter and modified submission.
    editor.update(cx, |state, cx| {
        state.set_source(table, cx).unwrap();
        state.set_submit_policy(SubmitPolicy::ModifiedEnter);
        cx.notify();
    });
    caret_at(&editor, cx, 2, 1);
    keys(cx, "enter");
    assert_eq!(caret_cell(&editor, cx), Some((2, 0)));
    let before = submits.get();
    keys(cx, "M-enter");
    assert_eq!(submits.get(), before + 1);
}

#[gpui::test]
fn modified_submit_keeps_shift_enter_as_a_cell_break(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "| h |\n| --- |\n| ab |");
    editor.update(cx, |state, cx| {
        state.set_submit_policy(crate::SubmitPolicy::ModifiedEnter);
        cx.notify();
    });
    caret_at(&editor, cx, 1, 1);
    keys(cx, "shift-enter");
    assert_eq!(source(&editor, cx), "| h |\n| --- |\n| a<br>b |");
}

#[gpui::test]
fn instance_typography_rewraps_heading_and_retains_caret(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    struct TypographyEditor {
        state: Entity<BlockEditorState>,
        font_size: Pixels,
        foreground: gpui::Hsla,
    }
    impl Render for TypographyEditor {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .id("typography-scroll")
                .w(px(320.))
                .h(px(160.))
                .overflow_y_scroll()
                .track_scroll(&self.state.read(cx).scroll_handle().unwrap())
                .child(
                    BlockEditor::new(&self.state)
                        .text_size(self.font_size)
                        .text_color(self.foreground),
                )
        }
    }

    cx.update(|cx| {
        cx.set_http_client(gpui::http_client::FakeHttpClient::create(|_| async {
            Err(anyhow::anyhow!(
                "outbound requests forbidden in editor test"
            ))
        }));
        crate::init_for_tests(cx);
    });
    let heading = "heading words that wrap over several visual lines";
    let tail = (0..80)
        .map(|i| format!("\n\nparagraph {i} has words that wrap over several visual lines"))
        .collect::<String>();
    let doc = format!("# {heading}{tail}");
    let (root, cx) = cx.add_window_view(|window, cx| TypographyEditor {
        state: cx.new(|cx| BlockEditorState::new(window, cx).with_source(&doc)),
        font_size: px(16.),
        foreground: gpui::black(),
    });
    let editor = root.read_with(cx, |root, _| root.state.clone());
    cx.update(|window, cx| {
        let focus = editor.read(cx).focus_handle.clone();
        window.focus(&focus, cx);
    });
    caret_at(&editor, cx, 0, 0);
    keys(cx, "end");
    let original_line_end = editor.read_with(cx, |state, _| state.model().caret().unwrap().offset);
    let last = editor.read_with(cx, |state, _| state.model().document().leaves().count() - 1);
    let len = editor.read_with(cx, |state, _| {
        state
            .model()
            .document()
            .leaves()
            .last()
            .unwrap()
            .text()
            .unwrap()
            .len()
    });
    caret_at(&editor, cx, last, len);
    editor.update(cx, |state, cx| state.reveal_caret(cx));
    draw(cx);
    draw(cx);
    let visible = |cx: &VisualTestContext| {
        editor.read_with(cx, |state, _| {
            let caret = state
                .frame
                .borrow()
                .caret_bounds(state.model().caret().unwrap(), px(1.))
                .unwrap();
            state
                .scroll_handle()
                .unwrap()
                .bounds()
                .contains(&caret.center())
        })
    };
    assert!(visible(cx));

    // Only the native element's instance text size changes. Width and rem
    // remain fixed; no explicit caret-reveal request repairs the result.
    root.update(cx, |root, cx| {
        root.font_size = px(32.);
        cx.notify();
    });
    draw(cx);
    draw(cx);
    assert!(
        visible(cx),
        "instance typography retains the caret in its owner"
    );
    assert_eq!(source(&editor, cx), doc);

    // A user may inspect another part of the document without moving the
    // caret. Paint-only changes and subsequent reflow must not pull them back.
    let scroll = editor.read_with(cx, |state, _| state.scroll_handle().unwrap());
    scroll.set_offset(gpui::point(px(0.), px(0.)));
    draw(cx);
    draw(cx);
    assert!(!visible(cx));
    let inspected_offset = scroll.offset();
    let selection = editor.read_with(cx, |state, _| state.model().selection().clone());
    root.update(cx, |root, cx| {
        root.foreground = gpui::white();
        cx.notify();
    });
    draw(cx);
    draw(cx);
    assert_eq!(
        scroll.offset(),
        inspected_offset,
        "color must not reveal the caret"
    );
    assert!(!visible(cx));
    root.update(cx, |root, cx| {
        root.font_size = px(40.);
        cx.notify();
    });
    draw(cx);
    draw(cx);
    assert_eq!(
        scroll.offset(),
        inspected_offset,
        "reflow must preserve manual scrolling"
    );
    assert!(!visible(cx));
    assert_eq!(
        editor.read_with(cx, |state, _| state.model().selection().clone()),
        selection
    );
    assert_eq!(source(&editor, cx), doc);

    caret_at(&editor, cx, 0, 0);
    keys(cx, "end");
    let wrapped_line_end = editor.read_with(cx, |state, _| state.model().caret().unwrap().offset);
    assert!(
        wrapped_line_end < original_line_end,
        "End follows the rewrapped body-relative heading"
    );
    type_text(cx, "X");
    assert_eq!(
        source(&editor, cx),
        format!(
            "# {}X{}{tail}",
            &heading[..wrapped_line_end],
            &heading[wrapped_line_end..]
        )
    );
}

// ---- D17: copy and paste keep inline marks --------------------------------

pub(super) fn select_in(
    editor: &Entity<BlockEditorState>,
    cx: &mut VisualTestContext,
    from: (usize, usize),
    to: (usize, usize),
) {
    editor.update(cx, |e, cx| {
        let leaves: Vec<_> = e.model().document().leaves().map(|l| l.id()).collect();
        e.set_selection(
            BlockSelection::Text {
                anchor: BlockPosition::new(leaves[from.0], from.1),
                head: BlockPosition::new(
                    leaves[to.0],
                    to.1.min(e.model.doc.leaf_len(leaves[to.0]).unwrap()),
                ),
            },
            cx,
        )
        .unwrap();
    });
}

#[gpui::test]
fn annotation_quote_round_trips_an_overlapping_selection(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "aaaa");
    select_in(&editor, cx, (0, 3), (0, 1));
    let (quote, occurrence) = editor.read_with(cx, |e, _| e.selected_quote_and_occurrence().unwrap());
    assert_eq!((&*quote, occurrence), ("aa", 1));

    caret_at(&editor, cx, 0, 0);
    editor.update(cx, |e, cx| {
        assert!(e.select_quote_occurrence(&quote, occurrence, cx));
        let block = e.model().document().leaves().next().unwrap().id();
        assert_eq!(e.selection(), &BlockSelection::Text {
            anchor: BlockPosition::new(block, 1),
            head: BlockPosition::new(block, 3),
        });
    });
}

#[gpui::test]
fn annotation_quote_round_trips_the_second_cross_paragraph_selection(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "First **tail**\n\nhead ends\n\nSecond **tail**\n\nhead ends");
    select_in(&editor, cx, (3, 4), (2, 7));
    let (quote, occurrence) = editor.read_with(cx, |e, _| e.selected_quote_and_occurrence().unwrap());
    assert_eq!((&*quote, occurrence), ("**tail**\n\nhead", 1));

    caret_at(&editor, cx, 0, 0);
    editor.update(cx, |e, cx| {
        assert!(e.select_quote_occurrence(&quote, occurrence, cx));
        let leaves = e.model().doc.leaves();
        assert_eq!(e.selection(), &BlockSelection::Text {
            anchor: BlockPosition::new(leaves[2], 7),
            head: BlockPosition::new(leaves[3], 4),
        });
    });
}

#[gpui::test]
fn annotation_quote_reveals_a_saved_cross_paragraph_highlight(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "First tail\n\nhead ends\n\nSecond <mark>tail</mark>\n\n<mark>head</mark> ends");
    editor.update(cx, |e, cx| {
        assert!(e.select_quote_occurrence("tail\n\nhead", 0, cx));
        let leaves = e.model().doc.leaves();
        assert_eq!(e.selection(), &BlockSelection::Text {
            anchor: BlockPosition::new(leaves[2], 7),
            head: BlockPosition::new(leaves[3], 4),
        });
    });
}

#[gpui::test]
fn annotation_quote_reveals_the_highlight_after_atom_expansion_shifts_its_ordinal(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "![target](image.png) <mark>target</mark>");
    editor.update(cx, |e, cx| {
        // The raw text used when placing the annotation has one occurrence.
        assert!(e.select_quote_occurrence("target", 0, cx));
        let block = e.model().document().leaves().next().unwrap().id();
        assert_eq!(e.selection(), &BlockSelection::Text {
            anchor: BlockPosition::new(block, 4),
            head: BlockPosition::new(block, 10),
        });
    });
}

pub(super) fn clipboard_text(cx: &mut VisualTestContext) -> String {
    cx.read_from_clipboard().and_then(|c| c.text()).unwrap()
}

/// Copy `from..to` of `doc`, then paste at the end of the document's last
/// leaf (a "T" paragraph appended to `doc`). Returns (clipboard, source).
fn copy_paste(
    cx: &mut TestAppContext,
    doc: &str,
    from: (usize, usize),
    to: (usize, usize),
) -> (String, String) {
    let (editor, cx) = open(cx, &format!("{doc}\n\nT"));
    select_in(&editor, cx, from, to);
    keys(cx, "M-c");
    let clip = clipboard_text(cx);
    let last = editor.read_with(cx, |e, _| e.model().document().leaves().count() - 1);
    caret_at(&editor, cx, last, 1);
    keys(cx, "M-v");
    (clip, source(&editor, cx))
}

#[gpui::test]
fn d17_whole_leaf_round_trips_each_mark(cx: &mut TestAppContext) {
    for md in [
        "Hello `testing` world",
        "a **bold** b",
        "an *it* x",
        "a ~~gone~~ b",
        "see [docs](https://x.dev \"T\") now",
        "***both*** end",
        "**bold and *nested* text**",
        "x `a*b` y **c_d** z",
        "<u>under</u> and <mark>hi</mark>",
    ] {
        let (editor, cx2) = open(cx, &format!("{md}\n\nT"));
        select_in(&editor, cx2, (0, 0), (0, usize::MAX));
        keys(cx2, "M-c");
        caret_at(&editor, cx2, 1, 1);
        keys(cx2, "M-v");
        // The pasted copy has exactly the marks of the original leaf.
        let (orig, pasted) = editor.read_with(cx2, |e, _| {
            let leaves = e.model.doc.leaves();
            let inline = |i: usize| e.model.doc.inline(leaves[i]).unwrap().clone();
            let pasted = inline(1);
            (inline(0), pasted.slice(1..pasted.len()))
        });
        assert_eq!(pasted, orig, "{md:?}");
    }
}

#[gpui::test]
fn d17_inline_code_copy_and_paste_keeps_backticks(cx: &mut TestAppContext) {
    let (clip, src) = copy_paste(cx, "Hello `testing` world", (0, 0), (0, 19));
    assert_eq!(clip, "Hello `testing` world");
    assert_eq!(src, "Hello `testing` world\n\nTHello `testing` world");
}

#[gpui::test]
fn d17_partial_selections_have_balanced_markers(cx: &mut TestAppContext) {
    // Starts and ends inside a code span.
    let (clip, src) = copy_paste(cx, "Hello `testing` world", (0, 9), (0, 16));
    assert_eq!(clip, "`ting` wo");
    assert!(src.ends_with("\n\nT`ting` wo"), "{src:?}");
    // One word out of a bold run.
    let (clip, src) = copy_paste(cx, "a **bold phrase here** b", (0, 7), (0, 13));
    assert_eq!(clip, "**phrase**");
    assert!(src.ends_with("\n\nT**phrase**"), "{src:?}");
    // Starting mid-bold, ending in plain text after it.
    let (clip, _) = copy_paste(cx, "**bold** and more", (0, 2), (0, 9));
    assert_eq!(clip, "**ld** and ");
    // Italic partly, strikethrough partly, link partly.
    let (clip, _) = copy_paste(cx, "x *italic text* y", (0, 4), (0, 10));
    assert_eq!(clip, "*alic t*");
    let (clip, _) = copy_paste(cx, "x ~~struck out~~ y", (0, 4), (0, 9));
    assert_eq!(clip, "~~ruck~~ ");
    let (clip, src) = copy_paste(cx, "go [the docs](https://x.dev) ok", (0, 7), (0, 9));
    assert_eq!(clip, "[do](https://x.dev)");
    assert!(src.ends_with("\n\nT[do](https://x.dev)"), "{src:?}");
    // Nested bold-italic cut in the middle.
    let (clip, _) = copy_paste(cx, "***both marks***", (0, 1), (0, 6));
    assert!(
        clip.contains("oth m") && clip.starts_with(['*', '_']),
        "{clip:?}"
    );
    // Whitespace at the cut edges stays outside the markers.
    let (clip, _) = copy_paste(cx, "a **bold** b", (0, 1), (0, 6));
    assert_eq!(clip, " **bold**");
}

// ---- D18: a multi-block copy is Markdown and pastes back as blocks --------

const MIX: &str = "# Title\n\nA **bold** para with `code`.\n\n- one\n- [ ] task\n  - nested\n\n1. first\n2. second\n\n> quoted *text*\n\n```rust\nfn main() {}\n```\n\n| a | b |\n| --- | --- |\n| 1 | **2** |";

pub(super) fn leaf_count(editor: &Entity<BlockEditorState>, cx: &VisualTestContext) -> usize {
    editor.read_with(cx, |e, _| e.model().document().leaves().count())
}

fn copy_tag(cx: &mut VisualTestContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|c| c.metadata().cloned())
}

/// The document ends in a paragraph "T"; make it an empty paragraph with the
/// caret in it.
fn empty_last_paragraph(editor: &Entity<BlockEditorState>, cx: &mut VisualTestContext) {
    let last = leaf_count(editor, cx) - 1;
    caret_at(editor, cx, last, 1);
    keys(cx, "backspace");
}

/// Copy `from..to` of `doc` and paste it into an empty paragraph after it.
fn copy_blocks_paste(
    cx: &mut TestAppContext,
    doc: &str,
    from: (usize, usize),
    to: (usize, usize),
) -> (String, String) {
    let (editor, cx) = open(cx, &format!("{doc}\n\nT"));
    select_in(&editor, cx, from, to);
    keys(cx, "M-c");
    let clip = clipboard_text(cx);
    empty_last_paragraph(&editor, cx);
    keys(cx, "M-v");
    (clip, source(&editor, cx))
}

#[gpui::test]
fn d18_multi_block_selection_copies_markdown_and_merges_into_a_paragraph(cx: &mut TestAppContext) {
    let (clip, src) = copy_paste(cx, "**a** one\n\n# `h` two\n\n*b* three", (0, 0), (2, 7));
    assert_eq!(clip, "**a** one\n\n# `h` two\n\n*b* three");
    // The first block is a plain paragraph: it merges into "T"; the heading
    // is inserted as a block; the last paragraph merges into the right half.
    assert!(
        src.ends_with("\n\nT**a** one\n\n# `h` two\n\n*b* three"),
        "{src:?}"
    );
}

#[gpui::test]
fn d18_the_copy_is_tagged_as_our_own_block_markdown(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "one\n\ntwo");
    select_in(&editor, cx, (0, 0), (1, 3));
    keys(cx, "M-c");
    assert_eq!(
        copy_tag(cx).as_deref(),
        Some("gpui-kit/block-editor/blocks-markdown/v1")
    );
    // Inside one block it is still the inline copy.
    select_in(&editor, cx, (0, 0), (0, 2));
    keys(cx, "M-c");
    assert_eq!(
        copy_tag(cx).as_deref(),
        Some("gpui-kit/block-editor/inline-markdown/v1")
    );
}

#[gpui::test]
fn d18_select_all_copy_of_every_block_kind_round_trips(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, &format!("{MIX}\n\nT"));
    let leaves = leaf_count(&editor, cx) - 1;
    let canonical = MIX.to_string();
    select_in(&editor, cx, (0, 0), (leaves - 1, usize::MAX));
    keys(cx, "M-c");
    assert_eq!(clipboard_text(cx), canonical);
    empty_last_paragraph(&editor, cx);
    let before = source(&editor, cx);
    keys(cx, "M-v");
    let pasted = source(&editor, cx);
    assert_eq!(pasted.trim_end(), format!("{canonical}\n\n{canonical}"));
    assert_eq!(leaf_text(&editor, cx, leaves * 2), "");
    // One undo step removes the whole paste.
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), before);
    keys(cx, "M-shift-z");
    assert_eq!(source(&editor, cx), pasted);
}

#[gpui::test]
fn d18_partial_first_and_last_blocks_are_cut_with_balanced_marks(cx: &mut TestAppContext) {
    let doc = "# Title\n\nfirst para\n\n- one\n- two\n\n> quoted text";
    let (clip, src) = copy_blocks_paste(cx, doc, (0, 2), (4, 6));
    assert_eq!(clip, "# tle\n\nfirst para\n\n- one\n- two\n\n> quoted");
    assert_eq!(
        src.trim_end(),
        format!("{doc}\n\n# tle\n\nfirst para\n\n- one\n- two\n\n> quoted")
    );
    // Marks are closed at both cut edges.
    let (clip, _) = copy_blocks_paste(cx, "a **bold one** b\n\nx *it alic* y", (0, 4), (1, 7));
    assert_eq!(clip, "**ld one** b\n\nx *it al*");
}

#[gpui::test]
fn d18_a_cut_that_ends_exactly_at_a_block_edge_drops_the_empty_part(cx: &mut TestAppContext) {
    // From the end of the first paragraph into the second.
    let (clip, _) = copy_blocks_paste(cx, "one\n\ntwo three", (0, 3), (1, 3));
    assert_eq!(clip, "two");
    // To the start of the second paragraph.
    let (clip, _) = copy_blocks_paste(cx, "one two\n\nthree", (0, 4), (1, 0));
    assert_eq!(clip, "two");
}

#[gpui::test]
fn d18_nested_lists_and_selections_starting_mid_list(cx: &mut TestAppContext) {
    let doc = "- a\n  - b\n  - c\n- d";
    // Leaves: a, b, c, d. The whole list keeps its nesting.
    let (clip, src) = copy_blocks_paste(cx, doc, (0, 0), (3, 1));
    assert_eq!(clip, doc);
    // The empty paragraph the paste replaced sat between two lists, which
    // then join into one.
    assert_eq!(src.trim_end(), format!("{doc}\n{doc}"));
    // Starting inside the nested list: "a" was not selected, so the nested
    // items are lifted out rather than copied as an empty item.
    let (clip, _) = copy_blocks_paste(cx, doc, (1, 0), (3, 1));
    assert_eq!(clip, "- b\n- c\n- d");
    // Starting mid-item keeps the item and cuts its text.
    let (clip, _) = copy_blocks_paste(cx, doc, (1, 0), (2, 0));
    assert_eq!(clip, "- b");
}

#[gpui::test]
fn d18_task_items_keep_their_state(cx: &mut TestAppContext) {
    let doc = "- [ ] one\n- [x] two\n\nafter";
    let (clip, src) = copy_blocks_paste(cx, doc, (0, 0), (2, 5));
    assert_eq!(clip, doc);
    assert_eq!(src, format!("{doc}\n\n{doc}"));
    // Cut mid-item: the checkbox stays with the item.
    let (clip, _) = copy_blocks_paste(cx, doc, (1, 1), (2, 2));
    assert_eq!(clip, "- [x] wo\n\naf");
}

#[gpui::test]
fn d18_a_table_the_selection_touches_is_copied_whole(cx: &mut TestAppContext) {
    let doc = "intro\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n\noutro";
    // Leaves: intro, a, b, 1, 2, outro. Ends inside the first cell.
    let (clip, _) = copy_blocks_paste(cx, doc, (0, 2), (1, 1));
    assert_eq!(clip, "tro\n\n| a | b |\n| --- | --- |\n| 1 | 2 |");
    // Starts in a cell of the table.
    let (clip, _) = copy_blocks_paste(cx, doc, (4, 0), (5, 3));
    assert_eq!(clip, "| a | b |\n| --- | --- |\n| 1 | 2 |\n\nout");
}

#[gpui::test]
fn d18_pasting_blocks_mid_paragraph_splits_it(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "x\n\n- l\n\nz\n\nhello world");
    select_in(&editor, cx, (0, 0), (2, 1));
    keys(cx, "M-c");
    let last = leaf_count(&editor, cx) - 1;
    caret_at(&editor, cx, last, 5);
    keys(cx, "M-v");
    assert_eq!(
        source(&editor, cx),
        "x\n\n- l\n\nz\n\nhellox\n\n- l\n\nz world"
    );
    keys(cx, "M-z");
    assert_eq!(source(&editor, cx), "x\n\n- l\n\nz\n\nhello world");
}

#[gpui::test]
fn d18_paste_into_an_empty_paragraph_inserts_blocks_without_a_stray_one(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "# H\n\n- item\n\n");
    select_in(&editor, cx, (0, 0), (1, 4));
    keys(cx, "M-c");
    keys(cx, "M-end");
    keys(cx, "M-v");
    assert_eq!(
        source(&editor, cx).trim_end(),
        "# H\n\n- item\n\n# H\n\n- item"
    );
}

#[gpui::test]
fn d18_paste_plain_stays_literal_and_external_text_is_conservative(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "# Title\n\n- one\n\nT");
    select_in(&editor, cx, (0, 0), (1, 3));
    keys(cx, "M-c");
    assert_eq!(clipboard_text(cx), "# Title\n\n- one");
    let last = leaf_count(&editor, cx) - 1;
    caret_at(&editor, cx, last, 1);
    keys(cx, "M-shift-v");
    // Raw characters: no heading, no list.
    let src = source(&editor, cx);
    assert!(src.contains("T# Title"), "{src:?}");
    assert!(src.ends_with("\\- one"), "{src:?}");
    assert!(!src[8..].contains("\n# Title"), "{src:?}");
    // The same text without our tag is the conservative import: multi-block
    // Markdown becomes blocks, a single line stays text.
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("# x".into())));
    caret_at(&editor, cx, 0, 0);
    keys(cx, "M-v");
    // (Inside the heading "Title" the single line is inserted literally.)
    assert!(
        source(&editor, cx).starts_with("# \\# xTitle"),
        "{:?}",
        source(&editor, cx)
    );
}

#[gpui::test]
fn d17_paste_plain_stays_literal_and_external_text_is_conservative(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "**bold** x\n\nT");
    select_in(&editor, cx, (0, 0), (0, 4));
    keys(cx, "M-c");
    assert_eq!(clipboard_text(cx), "**bold**");
    caret_at(&editor, cx, 1, 1);
    keys(cx, "M-shift-v");
    // Raw characters, no marks.
    assert_eq!(source(&editor, cx), "**bold** x\n\nT\\*\\*bold\\*\\*");
    // External plain text (no tag) is not parsed as inline Markdown.
    cx.update(|_, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("2*3*4 and **x**".into()))
    });
    caret_at(&editor, cx, 1, 0);
    keys(cx, "M-v");
    assert_eq!(
        source(&editor, cx),
        "**bold** x\n\n2\\*3\\*4 and \\*\\*x\\*\\*T\\*\\*bold\\*\\*"
    );
    // The same text, tagged as our own copy, is parsed.
    cx.update(|_, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string_with_metadata(
            "**y**".into(),
            "gpui-kit/block-editor/inline-markdown/v1".into(),
        ))
    });
    caret_at(&editor, cx, 0, 6);
    keys(cx, "M-v");
    assert!(
        source(&editor, cx).starts_with("**bold** x**y**"),
        "{}",
        source(&editor, cx)
    );
}

#[gpui::test]
fn d17_own_copy_of_special_characters_pastes_literally_and_undoes_once(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "2\\*3\\*4 and snake\\_case # \\[x\\]\n\nT");
    select_in(&editor, cx, (0, 0), (0, usize::MAX));
    keys(cx, "M-c");
    caret_at(&editor, cx, 1, 1);
    keys(cx, "M-v");
    let leaf_text = editor.read_with(cx, |e, _| {
        let id = e.model().document().leaves().nth(1).unwrap().id();
        e.model.doc.leaf_text(id).unwrap().to_string()
    });
    assert_eq!(leaf_text, "T2*3*4 and snake_case # [x]");
    keys(cx, "M-z");
    assert_eq!(
        source(&editor, cx),
        "2\\*3\\*4 and snake\\_case # \\[x\\]\n\nT"
    );
}

#[gpui::test]
fn d17_table_cell_copy_still_copies_structure(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "| **x** | y |\n| --- | --- |\n| `1` | 2 |");
    let from = leaf_point(&editor, cx, 0, 0);
    let to = leaf_point(&editor, cx, 3, 1);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    keys(cx, "M-c");
    assert_eq!(
        clipboard_text(cx),
        "| **x** | y |\n| --- | --- |\n| `1` | 2 |"
    );
    // Marks inside a single cell's text survive a copy/paste too.
    let (editor, cx) = open(cx, "| **x** y | z |\n| --- | --- |\n| a | b |");
    select_in(&editor, cx, (0, 0), (0, 3));
    keys(cx, "M-c");
    assert_eq!(clipboard_text(cx), "**x** y");
    caret_at(&editor, cx, 3, 1);
    keys(cx, "M-v");
    assert_eq!(
        source(&editor, cx),
        "| **x** y | z |\n| --- | --- |\n| a | b**x** y |"
    );
}

#[gpui::test]
fn d17_host_policy_keeps_the_own_copy_flag_across_apply_paste(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "`c` d\n\nT");
    let pending = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = pending.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&editor, move |_, event: &crate::BlockEditorEvent, _| {
            if let crate::BlockEditorEvent::PasteRequested { request, item } = event {
                sink.borrow_mut().push((request.clone(), item.clone()));
            }
        })
    });
    editor.update(cx, |s, _| {
        s.set_clipboard_policy(crate::ClipboardPolicy::Host)
    });
    select_in(&editor, cx, (0, 0), (0, 1));
    keys(cx, "M-c");
    caret_at(&editor, cx, 1, 1);
    keys(cx, "M-v");
    let (request, item) = pending.borrow_mut().pop().unwrap();
    editor.update(cx, |s, cx| {
        assert!(s.apply_paste(&request, item.text().as_deref(), cx))
    });
    assert_eq!(source(&editor, cx), "`c` d\n\nT`c`");
}

/// The caret is the input's one-pixel line (main #3515), snapped to whole
/// device pixels like the input caret.
#[gpui::test]
fn caret_is_the_shared_one_pixel_line(cx: &mut TestAppContext) {
    let (editor, cx) = open(cx, "hello");
    caret_at(&editor, cx, 0, 2);
    let width = editor.read_with(cx, |e, _| e.style.caret_width());
    assert_eq!(width, px(1.));
    let b = editor.read_with(cx, |e, _| {
        let c = e.model().caret().unwrap();
        e.frame
            .borrow()
            .caret_bounds(c, e.style.caret_width())
            .unwrap()
    });
    assert_eq!(b.size.width, px(1.));
    for scale in [1.0_f32, 1.5, 2.0] {
        let s = crate::support::snap_caret_to_device_pixels(
            gpui::Bounds::new(gpui::point(px(10.3), px(4.)), gpui::size(px(1.), px(18.))),
            scale,
        );
        let device = |p: gpui::Pixels| f32::from(p) * scale;
        assert!(
            (device(s.origin.x) - device(s.origin.x).round()).abs() < 1e-3,
            "{scale}"
        );
        assert!(device(s.size.width) >= 1.0 - 1e-3, "{scale}");
    }
}
