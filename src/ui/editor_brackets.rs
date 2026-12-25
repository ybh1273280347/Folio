//! Matching bracket pair highlight binding for `gpui-kit` `EditorState` views.

use std::{borrow::Cow, cell::RefCell, rc::Rc};

use gpui_kit::{
    App, Context, Entity, Focusable, Subscription, Window,
    component::input::{
        EditorState, InputEvent, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle,
        Rope, RopeExt as _,
    },
};

const MAX_SCAN_RADIUS: usize = 64 * 1024;

#[derive(Default)]
struct BracketSyncState {
    focused: bool,
    last_pair: Option<(usize, usize)>,
}

/// Attaches a live matching-bracket `RangeDecorationCollection` to an
/// `EditorState` (`.txt`, `.tex`, Markdown source).
///
/// The highlight appears when the editor is focused with a collapsed caret
/// adjacent to `()`, `[]`, or `{}`, clears on blur or non-empty selection, and
/// leaves the fill color unset so `gpui-kit` tracks live theme changes.
pub fn attach_editor_bracket_highlight<V: 'static>(
    editor: &Entity<EditorState>,
    window: &Window,
    cx: &mut Context<V>,
) -> [Subscription; 2] {
    let collection = editor.update(cx, |editor, cx| {
        editor.create_range_decorations_collection(Vec::new(), cx)
    });
    let focused = editor.read(cx).focus_handle(cx).is_focused(window);
    let sync_state = Rc::new(RefCell::new(BracketSyncState {
        focused,
        last_pair: None,
    }));

    sync_brackets(editor, &collection, &sync_state, cx);

    let sub_collection = collection.clone();
    let sub_state = sync_state.clone();
    let focus_sub = cx.subscribe(editor, move |_, editor, event: &InputEvent, cx| match event {
        InputEvent::Focus => {
            sub_state.borrow_mut().focused = true;
            sync_brackets(&editor, &sub_collection, &sub_state, cx);
        }
        InputEvent::Blur => {
            sub_state.borrow_mut().focused = false;
            sync_brackets(&editor, &sub_collection, &sub_state, cx);
        }
        _ => {}
    });

    let observe_sub = cx.observe(editor, move |_, editor, cx| {
        sync_brackets(&editor, &collection, &sync_state, cx);
    });

    [focus_sub, observe_sub]
}

fn sync_brackets(
    editor: &Entity<EditorState>,
    collection: &RangeDecorationCollection,
    sync_state: &Rc<RefCell<BracketSyncState>>,
    cx: &mut App,
) {
    let focused = sync_state.borrow().focused;
    let next_pair = if focused {
        let ed = editor.read(cx);
        let selected = ed.selected_range();
        if selected.is_empty() {
            matching_bracket_pair_in_rope(ed.text(), selected.start)
        } else {
            None
        }
    } else {
        None
    };

    match next_pair {
        None => {
            let mut state = sync_state.borrow_mut();
            if state.last_pair.is_some() {
                state.last_pair = None;
                drop(state);
                collection.clear(cx);
            }
        }
        Some((open, close)) => {
            let expected = [open..open + 1, close..close + 1];
            let mut state = sync_state.borrow_mut();
            if state.last_pair == next_pair && collection.get_ranges(cx).as_slice() == expected {
                return;
            }
            state.last_pair = next_pair;
            drop(state);
            collection.set(
                vec![
                    RangeDecoration::new(open..open + 1).with_style(RangeDecorationStyle::Fill),
                    RangeDecoration::new(close..close + 1).with_style(RangeDecorationStyle::Fill),
                ],
                cx,
            );
        }
    }
}

fn matching_bracket_pair_in_rope(rope: &Rope, cursor: usize) -> Option<(usize, usize)> {
    let len = rope.len();
    if cursor > len {
        return None;
    }
    let has_before = cursor > 0 && markdown_editor::is_bracket_byte(rope.byte(cursor - 1));
    let has_after = cursor < len && markdown_editor::is_bracket_byte(rope.byte(cursor));
    if !has_before && !has_after {
        return None;
    }

    let start_row = rope.offset_to_point(cursor.saturating_sub(MAX_SCAN_RADIUS)).row;
    let win_start = rope.line_start_offset(start_row);
    let end_row = rope
        .offset_to_point(cursor.saturating_add(MAX_SCAN_RADIUS).min(len))
        .row;
    let win_end = if end_row + 1 < rope.lines_len() {
        rope.line_start_offset(end_row + 1)
    } else {
        len
    };
    if cursor < win_start || cursor > win_end {
        return None;
    }

    let slice = rope.slice(win_start..win_end);
    let text = slice
        .as_str()
        .map(Cow::Borrowed)
        .unwrap_or_else(|| Cow::Owned(slice.to_string()));
    markdown_editor::matching_bracket_pair(&text, cursor - win_start)
        .map(|(open, close)| (open + win_start, close + win_start))
}

#[cfg(test)]
mod tests {
    use super::matching_bracket_pair_in_rope;
    use gpui_kit::component::input::Rope;
    use markdown_editor::matching_bracket_pair;

    #[test]
    fn matches_brackets_in_rope_with_utf8_and_multiline() {
        let source = "// 递归搜索\nNode(char x) {\n    data = x;\n    left = right = NULL;\n}\n";
        let rope = Rope::from(source);
        let open = source.find('{').unwrap();
        let close = source.rfind('}').unwrap();
        assert_eq!(matching_bracket_pair_in_rope(&rope, open), Some((open, close)));
        assert_eq!(matching_bracket_pair_in_rope(&rope, open + 1), Some((open, close)));
        assert_eq!(matching_bracket_pair_in_rope(&rope, close), Some((open, close)));
        assert_eq!(matching_bracket_pair_in_rope(&rope, close + 1), Some((open, close)));
        assert_eq!(matching_bracket_pair_in_rope(&rope, open + 5), None);
    }

    #[test]
    fn fast_path_returns_none_away_from_brackets() {
        let rope = Rope::from("plain text without nearby brackets");
        assert_eq!(matching_bracket_pair_in_rope(&rope, 0), None);
        assert_eq!(matching_bracket_pair_in_rope(&rope, 10), None);
        assert_eq!(matching_bracket_pair_in_rope(&rope, rope.len()), None);
    }

    #[test]
    fn skips_strings_char_literals_and_comments_without_breaking_lifetimes() {
        let code = r#"void f() {
    const char* s = "{ ( [ \\";
    char c = '}';
    // comment with unmatched }
    /* block comment with } */
    if (c == ')') {
        return;
    }
}"#;
        let open = code.find('{').unwrap();
        let close = code.rfind('}').unwrap();
        assert_eq!(matching_bracket_pair(code, open + 1), Some((open, close)));

        let if_open = code.find("if (").unwrap() + 3;
        let if_close = code.rfind(") {").unwrap();
        assert_eq!(matching_bracket_pair(code, if_open + 1), Some((if_open, if_close)));

        let rust = "fn foo<'a>(x: &'a str) { let _ = x; }";
        let p_open = rust.find('(').unwrap();
        let p_close = rust.find(')').unwrap();
        assert_eq!(matching_bracket_pair(rust, p_open + 1), Some((p_open, p_close)));

        let prose = "don't (break) isn't";
        let o = prose.find('(').unwrap();
        let c = prose.find(')').unwrap();
        assert_eq!(matching_bracket_pair(prose, o + 1), Some((o, c)));
    }

    #[test]
    fn handles_in_literal_and_unmatched_brackets() {
        let code = r#"printf("(hello)"); // call(a)"#;
        let s_open = code.find("(hello)").unwrap();
        assert_eq!(matching_bracket_pair(code, s_open + 1), Some((s_open, s_open + 6)));
        let c_open = code.find("(a)").unwrap();
        assert_eq!(matching_bracket_pair(code, c_open + 1), Some((c_open, c_open + 2)));

        assert_eq!(matching_bracket_pair("()[]", 2), Some((0, 1)));
        assert_eq!(matching_bracket_pair(")()", 1), Some((1, 2)));
        assert_eq!(matching_bracket_pair(")(", 1), None);
        assert_eq!(matching_bracket_pair("{ ( }", 1), Some((0, 4)));
        assert_eq!(matching_bracket_pair("{ ( }", 3), None);
        assert_eq!(matching_bracket_pair("{ ) }", 1), Some((0, 4)));
    }
}
