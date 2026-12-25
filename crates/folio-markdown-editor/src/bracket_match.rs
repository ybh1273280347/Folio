//! Matching bracket pair lookup for code editors and Markdown code blocks.

use std::ops::Range;

/// Maximum byte distance scanned on each side of the cursor.
const MAX_SCAN_RADIUS: usize = 64 * 1024;

/// Returns whether `byte` is one of the supported ASCII bracket delimiters.
#[inline]
pub const fn is_bracket_byte(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'[' | b']' | b'{' | b'}')
}

#[inline]
const fn opening_for(close: u8) -> Option<u8> {
    match close {
        b')' => Some(b'('),
        b']' => Some(b'['),
        b'}' => Some(b'{'),
        _ => None,
    }
}

#[inline]
const fn is_opening(byte: u8) -> bool {
    matches!(byte, b'(' | b'[' | b'{')
}

/// Finds the matching `(open_offset, close_offset)` pair for a bracket
/// immediately before or after `cursor` (UTF-8 byte offset).
///
/// Prefers the bracket immediately before `cursor` (matching typing/caret
/// placement right after a delimiter), falling back to the bracket immediately
/// after `cursor`. Skips string literals, single-character literals, and
/// `//` / `/* ... */` comments in code context; if the cursor itself is on a
/// bracket inside a string or comment, matches within that literal/comment.
pub fn matching_bracket_pair(text: &str, cursor: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    if cursor > bytes.len() {
        return None;
    }
    let before = (cursor > 0 && is_bracket_byte(bytes[cursor - 1])).then_some(cursor - 1);
    let after = (cursor < bytes.len() && is_bracket_byte(bytes[cursor])).then_some(cursor);
    if before.is_none() && after.is_none() {
        return None;
    }

    let (win_start, win_end) = scan_window(bytes, cursor);
    let slice = &bytes[win_start..win_end];
    let rel_before = before.map(|idx| idx - win_start);
    let rel_after = after.map(|idx| idx - win_start);

    if let Some(target) = rel_before
        && let Some((open, close)) = find_match_for_target(slice, target)
    {
        return Some((open + win_start, close + win_start));
    }
    if let Some(target) = rel_after
        && let Some((open, close)) = find_match_for_target(slice, target)
    {
        return Some((open + win_start, close + win_start));
    }
    None
}

fn scan_window(bytes: &[u8], cursor: usize) -> (usize, usize) {
    if bytes.len() <= MAX_SCAN_RADIUS * 2 {
        return (0, bytes.len());
    }
    let mut start = cursor.saturating_sub(MAX_SCAN_RADIUS);
    if start > 0 {
        while start > 0 && bytes[start - 1] != b'\n' {
            start -= 1;
        }
    }
    let mut end = cursor.saturating_add(MAX_SCAN_RADIUS).min(bytes.len());
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    (start, end)
}

fn find_match_for_target(bytes: &[u8], target: usize) -> Option<(usize, usize)> {
    let len = bytes.len();
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut target_stack_pos: Option<usize> = None;
    let mut target_literal: Option<Range<usize>> = None;
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b == b'/' && i + 1 < len {
            let next = bytes[i + 1];
            if next == b'/' {
                let content_start = i + 2;
                i = content_start;
                while i < len && bytes[i] != b'\n' {
                    i += 1;
                }
                if target >= content_start && target < i {
                    target_literal = Some(content_start..i);
                    break;
                }
                if i < len {
                    i += 1;
                }
                continue;
            }
            if next == b'*' {
                let content_start = i + 2;
                i = content_start;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                let content_end = if i + 1 < len { i } else { len };
                if target >= content_start && target < content_end {
                    target_literal = Some(content_start..content_end);
                    break;
                }
                i = if i + 1 < len { i + 2 } else { len };
                continue;
            }
        }

        if b == b'"' {
            let content_start = i + 1;
            i = content_start;
            while i < len && bytes[i] != b'\n' {
                if bytes[i] == b'\\' {
                    if i + 1 < len && bytes[i + 1] != b'\n' {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                if bytes[i] == b'"' {
                    break;
                }
                i += 1;
            }
            let content_end = i;
            if i < len && bytes[i] == b'"' {
                i += 1;
            }
            if target >= content_start && target < content_end {
                target_literal = Some(content_start..content_end);
                break;
            }
            continue;
        }

        if b == b'\''
            && let Some((content_start, content_end, next_i)) = char_literal_span(bytes, i)
        {
            if target >= content_start && target < content_end {
                target_literal = Some(content_start..content_end);
                break;
            }
            i = next_i;
            continue;
        }

        if is_opening(b) {
            if i == target {
                target_stack_pos = Some(stack.len());
            }
            stack.push((b, i));
            i += 1;
            continue;
        }

        if let Some(expected) = opening_for(b) {
            if let Some(pos) = stack.iter().rposition(|&(open, _)| open == expected) {
                let (_, open_idx) = stack[pos];
                stack.truncate(pos);
                if open_idx == target || i == target {
                    return Some((open_idx, i));
                }
                if let Some(tpos) = target_stack_pos
                    && stack.len() <= tpos
                {
                    return None;
                }
            } else if i == target {
                return None;
            }
            i += 1;
            continue;
        }

        i += 1;
    }

    if let Some(range) = target_literal {
        let rel_target = target - range.start;
        return plain_match_for_target(&bytes[range.clone()], rel_target)
            .map(|(open, close)| (open + range.start, close + range.start));
    }

    None
}

/// Matches a single-character literal `'c'` or `'\x'` without swallowing Rust
/// lifetimes (`'a`) or English apostrophes (`don't`).
fn char_literal_span(bytes: &[u8], start: usize) -> Option<(usize, usize, usize)> {
    let len = bytes.len();
    if start + 1 >= len {
        return None;
    }
    let next = bytes[start + 1];
    if next == b'\n' || next == b'\'' {
        return None;
    }
    if next == b'\\' {
        if start + 3 < len && bytes[start + 2] != b'\n' && bytes[start + 3] == b'\'' {
            return Some((start + 1, start + 3, start + 4));
        }
        return None;
    }
    let char_len = utf8_char_len(next);
    let close = start + 1 + char_len;
    if close < len && bytes[close] == b'\'' {
        Some((start + 1, close, close + 1))
    } else {
        None
    }
}

#[inline]
const fn utf8_char_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first < 0xE0 {
        2
    } else if first < 0xF0 {
        3
    } else {
        4
    }
}

fn plain_match_for_target(bytes: &[u8], target: usize) -> Option<(usize, usize)> {
    let mut stack: Vec<(u8, usize)> = Vec::new();
    let mut target_stack_pos: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate() {
        if is_opening(b) {
            if i == target {
                target_stack_pos = Some(stack.len());
            }
            stack.push((b, i));
        } else if let Some(expected) = opening_for(b) {
            if let Some(pos) = stack.iter().rposition(|&(open, _)| open == expected) {
                let (_, open_idx) = stack[pos];
                stack.truncate(pos);
                if open_idx == target || i == target {
                    return Some((open_idx, i));
                }
                if let Some(tpos) = target_stack_pos
                    && stack.len() <= tpos
                {
                    return None;
                }
            } else if i == target {
                return None;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::matching_bracket_pair;

    #[test]
    fn matches_before_and_after_cursor_across_lines() {
        let code = "Node(char x) {\n    data = x;\n    left = right = NULL;\n}";
        let open = code.find('{').unwrap();
        let close = code.rfind('}').unwrap();
        // Cursor right before `{` and right after `{` (as in user screenshot)
        assert_eq!(matching_bracket_pair(code, open), Some((open, close)));
        assert_eq!(matching_bracket_pair(code, open + 1), Some((open, close)));
        // Cursor right before `}` and right after `}`
        assert_eq!(matching_bracket_pair(code, close), Some((open, close)));
        assert_eq!(matching_bracket_pair(code, close + 1), Some((open, close)));
        // Cursor on plain identifier
        assert_eq!(matching_bracket_pair(code, 2), None);
    }

    #[test]
    fn ignores_brackets_in_strings_char_literals_and_comments() {
        let code = r#"void f() {
    const char* s = "{ ( [";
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
    }

    #[test]
    fn preserves_rust_lifetimes_and_english_apostrophes() {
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
    fn matches_inside_string_or_comment_when_cursor_is_inside() {
        let code = r#"printf("(hello)"); // call(a)"#;
        let s_open = code.find("(hello)").unwrap();
        let s_close = s_open + 6;
        assert_eq!(matching_bracket_pair(code, s_open + 1), Some((s_open, s_close)));

        let c_open = code.find("(a)").unwrap();
        let c_close = c_open + 2;
        assert_eq!(matching_bracket_pair(code, c_open + 1), Some((c_open, c_close)));
    }

    #[test]
    fn handles_adjacent_and_unmatched_brackets() {
        assert_eq!(matching_bracket_pair("()[]", 2), Some((0, 1)));
        assert_eq!(matching_bracket_pair(")()", 1), Some((1, 2)));
        assert_eq!(matching_bracket_pair(")(", 1), None);
        assert_eq!(matching_bracket_pair("{ ( }", 1), Some((0, 4)));
        assert_eq!(matching_bracket_pair("{ ( }", 3), None);
        assert_eq!(matching_bracket_pair("{ ) }", 1), Some((0, 4)));
    }

    #[test]
    fn handles_utf8_comments_and_escaped_quotes() {
        let code = "// 递归搜索\nNode* search(Node* root) { const char* q = \"\\\\\"; return root; }";
        let open = code.find('{').unwrap();
        let close = code.rfind('}').unwrap();
        assert_eq!(matching_bracket_pair(code, open + 1), Some((open, close)));
    }
}
