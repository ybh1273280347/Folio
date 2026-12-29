//! Pure-Rust LaTeX editing intelligence: code folding, math-at-cursor extraction,
//! project macro expansion for native math preview, environment helpers, and
//! smart Enter / format toggling.

use crate::index::MacroDef;
use crate::root::strip_tex_comment;
use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

/// A 0-based inclusive line fold range `(start_line, end_line)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TexFoldRange {
    pub start_line: usize,
    pub end_line: usize,
}

/// Math expression found around the cursor for live preview and modal editing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MathAtCursor {
    /// Cleaned math string ready for `latex-rust` rendering.
    pub latex: String,
    /// Exact editable inner source text (between delimiters).
    pub raw_content: String,
    pub display: bool,
    /// Full byte range including delimiters (`$...$`, `\[...\]`, `\begin{...}...\end{...}`).
    pub range: Range<usize>,
    /// Inner byte range inside delimiters that should be replaced on edit apply.
    pub content_range: Range<usize>,
}

/// Matching `\begin{name}...\end{name}` environment enclosing a cursor position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnclosingEnvironment {
    pub name: String,
    /// Byte range of `name` inside `\begin{name}`.
    pub begin_name_range: Range<usize>,
    /// Byte range of `name` inside `\end{name}`.
    pub end_name_range: Range<usize>,
    /// Full byte range from `\begin{...}` to end of `\end{...}`.
    pub full_range: Range<usize>,
}

/// Edit returned by smart Enter continuation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartEdit {
    pub replace_range: Range<usize>,
    pub replacement: String,
    /// Relative byte offset inside `replacement` where the caret should land.
    pub cursor_offset_in_replacement: usize,
}

static BEGIN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\begin\{([A-Za-z0-9*]+)\}").unwrap());
static END_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\end\{([A-Za-z0-9*]+)\}").unwrap());

#[inline]
fn parse_section_level(code: &str) -> Option<u8> {
    let trimmed = code.trim_start();
    let rest = trimmed.strip_prefix('\\')?;
    let (level, after) = if let Some(r) = rest.strip_prefix("subsubsection") {
        (4, r)
    } else if let Some(r) = rest.strip_prefix("subsection") {
        (3, r)
    } else if let Some(r) = rest.strip_prefix("section") {
        (2, r)
    } else if let Some(r) = rest.strip_prefix("paragraph") {
        (5, r)
    } else if let Some(r) = rest.strip_prefix("chapter") {
        (1, r)
    } else if let Some(r) = rest.strip_prefix("part") {
        (0, r)
    } else {
        return None;
    };
    let after = after.strip_prefix('*').unwrap_or(after);
    matches!(after.as_bytes().first(), Some(b'{' | b'['))
        .then_some(level)
}

#[inline]
fn for_each_env_tag<'a>(mut s: &'a str, marker: &str, mut f: impl FnMut(&'a str)) {
    while let Some(pos) = s.find(marker) {
        let after = &s[pos + marker.len()..];
        let bytes = after.as_bytes();
        let mut len = 0usize;
        while len < bytes.len()
            && (bytes[len].is_ascii_alphanumeric() || bytes[len] == b'*')
        {
            len += 1;
        }
        if len > 0 && bytes.get(len) == Some(&b'}') {
            f(&after[..len]);
            s = &after[len + 1..];
        } else {
            s = after;
        }
    }
}

/// Compute fold ranges for a LaTeX source document:
/// - Preamble (`\documentclass` to line before `\begin{document}`)
/// - Matching `\begin{...}...\end{...}` environments (excluding `document`)
/// - Section hierarchy (`\part`..`\paragraph`)
/// - Contiguous comment blocks (`>= 3` comment lines)
pub fn folding_ranges(text: &str) -> Vec<TexFoldRange> {
    let lines: Vec<&str> = text.lines().collect();
    let mut folds = Vec::new();

    let mut docclass_line: Option<usize> = None;
    let mut begin_doc_line: Option<usize> = None;
    let mut env_stack: Vec<(&str, usize)> = Vec::new();
    let mut sec_stack: Vec<(u8, usize)> = Vec::new();
    let mut comment_start: Option<usize> = None;
    let mut last_nonempty: usize = 0;

    let flush_comment = |start: &mut Option<usize>, end_excl: usize, out: &mut Vec<TexFoldRange>| {
        if let Some(s) = start.take() {
            if end_excl >= s + 3 {
                out.push(TexFoldRange {
                    start_line: s,
                    end_line: end_excl - 1,
                });
            }
        }
    };

    for (line_idx, &raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            last_nonempty = line_idx;
        }
        if trimmed.starts_with('%') {
            if comment_start.is_none() {
                comment_start = Some(line_idx);
            }
            continue;
        } else {
            flush_comment(&mut comment_start, line_idx, &mut folds);
        }

        if trimmed.is_empty() {
            continue;
        }
        // Lines without a backslash cannot start sections, preamble, or environments.
        if !raw.as_bytes().contains(&b'\\') {
            continue;
        }

        let code = strip_tex_comment(raw);
        if code.trim().is_empty() || !code.as_bytes().contains(&b'\\') {
            continue;
        }

        if docclass_line.is_none() && code.contains("\\documentclass") {
            docclass_line = Some(line_idx);
        }
        if begin_doc_line.is_none() && code.contains("\\begin{document}") {
            begin_doc_line = Some(line_idx);
        }

        if code.contains("\\end{document}") {
            while let Some((_, start)) = sec_stack.pop() {
                if line_idx > start + 1 {
                    folds.push(TexFoldRange {
                        start_line: start,
                        end_line: line_idx - 1,
                    });
                }
            }
        }

        if let Some(level) = parse_section_level(code) {
            while let Some(&(top_level, start)) = sec_stack.last() {
                if top_level >= level {
                    sec_stack.pop();
                    if line_idx > start + 1 {
                        let mut end = line_idx - 1;
                        while end > start && lines[end].trim().is_empty() {
                            end -= 1;
                        }
                        if end > start {
                            folds.push(TexFoldRange {
                                start_line: start,
                                end_line: end,
                            });
                        }
                    }
                } else {
                    break;
                }
            }
            sec_stack.push((level, line_idx));
        }

        if code.contains("\\begin{") {
            for_each_env_tag(code, "\\begin{", |name| {
                if name != "document" {
                    env_stack.push((name, line_idx));
                }
            });
        }
        if code.contains("\\end{") {
            for_each_env_tag(code, "\\end{", |closing| {
                if let Some(pos) = env_stack.iter().rposition(|(n, _)| *n == closing) {
                    let (_, start) = env_stack.remove(pos);
                    if line_idx > start {
                        folds.push(TexFoldRange {
                            start_line: start,
                            end_line: line_idx,
                        });
                    }
                }
            });
        }
    }

    if let (Some(start), Some(end_doc)) = (docclass_line, begin_doc_line) {
        if end_doc > start + 2 {
            folds.push(TexFoldRange {
                start_line: start,
                end_line: end_doc - 1,
            });
        }
    }

    flush_comment(&mut comment_start, lines.len(), &mut folds);
    while let Some((_, start)) = sec_stack.pop() {
        if last_nonempty > start {
            folds.push(TexFoldRange {
                start_line: start,
                end_line: last_nonempty,
            });
        }
    }

    folds.sort_by_key(|f| (f.start_line, std::cmp::Reverse(f.end_line)));
    folds.dedup();
    folds
}

/// Detect the math expression enclosing `cursor` (byte offset).
/// Supports `$...$`, `$$...$$`, `\(...\)`, `\[...\]`, and standard display math environments.
pub fn math_at_cursor(text: &str, cursor: usize) -> Option<MathAtCursor> {
    let cursor = cursor.min(text.len());
    // Search within a +/- 8 KB window around the cursor so typing in huge files stays O(1).
    let win_start = text.floor_char_boundary(cursor.saturating_sub(8 * 1024));
    let win_end = text.ceil_char_boundary((cursor + 8 * 1024).min(text.len()));
    let slice = &text[win_start..win_end];
    let local_cursor = cursor - win_start;

    // 1. Check display math environments first (`equation`, `align`, `gather`, `multline`, etc.)
    if let Some(env_math) = math_env_at(slice, local_cursor) {
        return Some(MathAtCursor {
            latex: env_math.latex,
            raw_content: env_math.raw_content,
            display: true,
            range: (env_math.range.start + win_start)..(env_math.range.end + win_start),
            content_range: (env_math.content_range.start + win_start)
                ..(env_math.content_range.end + win_start),
        });
    }

    // 2. Scan inline & display delimiters (`$$`, `$`, `\[...\]`, `\(...\)`) skipping comments & escapes.
    let bytes = slice.as_bytes();
    let mut i = 0usize;
    let mut in_comment = false;

    while i < bytes.len() {
        if in_comment {
            if bytes[i] == b'\n' {
                in_comment = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'\\' {
            if i + 1 < bytes.len() && (bytes[i + 1] == b'[' || bytes[i + 1] == b'(') {
                let display = bytes[i + 1] == b'[';
                let close = if display { b"\\]" } else { b"\\)" };
                let content_start = i + 2;
                if let Some(rel_end) = find_unescaped_bytes(&slice[content_start..], close) {
                    let content_end = content_start + rel_end;
                    let full_end = content_end + 2;
                    if local_cursor >= i && local_cursor <= full_end {
                        let raw_inner = &slice[content_start..content_end];
                        let inner = strip_math_comments_and_labels(raw_inner);
                        if !inner.is_empty() {
                            return Some(MathAtCursor {
                                latex: inner,
                                raw_content: raw_inner.to_string(),
                                display,
                                range: (i + win_start)..(full_end + win_start),
                                content_range: (content_start + win_start)
                                    ..(content_end + win_start),
                            });
                        }
                    }
                    i = full_end;
                    continue;
                }
            }
            i += 2;
            continue;
        }
        if bytes[i] == b'%' {
            in_comment = true;
            i += 1;
            continue;
        }
        if bytes[i] == b'$' {
            let display = i + 1 < bytes.len() && bytes[i + 1] == b'$';
            let delim_len = if display { 2 } else { 1 };
            let content_start = i + delim_len;
            if let Some(rel_end) = find_closing_dollar(&slice[content_start..], display) {
                let content_end = content_start + rel_end;
                let full_end = content_end + delim_len;
                if local_cursor >= i && local_cursor <= full_end {
                    let raw_inner = &slice[content_start..content_end];
                    let inner = strip_math_comments_and_labels(raw_inner);
                    if !inner.is_empty() {
                        return Some(MathAtCursor {
                            latex: inner,
                            raw_content: raw_inner.to_string(),
                            display,
                            range: (i + win_start)..(full_end + win_start),
                            content_range: (content_start + win_start)..(content_end + win_start),
                        });
                    }
                }
                i = full_end;
                continue;
            }
        }
        i += 1;
    }

    None
}

fn math_env_at(slice: &str, cursor: usize) -> Option<MathAtCursor> {
    const MATH_ENVS: &[&str] = &[
        "equation",
        "equation*",
        "align",
        "align*",
        "gather",
        "gather*",
        "multline",
        "multline*",
        "eqnarray",
        "eqnarray*",
        "flalign",
        "flalign*",
    ];

    let mut best: Option<MathAtCursor> = None;
    for m in BEGIN_RE.captures_iter(slice) {
        let env = &m[1];
        if !MATH_ENVS.contains(&env) {
            continue;
        }
        let whole = m.get(0).unwrap();
        if whole.start() > cursor {
            break;
        }
        let before = &slice[..whole.start()];
        let line = before.rsplit('\n').next().unwrap();
        if strip_tex_comment(line).len() != line.len() {
            continue;
        }
        let end_pat = format!("\\end{{{env}}}");
        let after_begin = whole.end();
        let Some(rel_end) = find_unescaped_bytes(&slice[after_begin..], end_pat.as_bytes()) else {
            continue;
        };
        let full_end = after_begin + rel_end + end_pat.len();
        if cursor >= whole.start() && cursor <= full_end {
            let content_start = after_begin;
            let content_end = after_begin + rel_end;
            let raw_block = &slice[whole.start()..full_end];
            let cleaned = strip_math_comments_and_labels(raw_block);
            best = Some(MathAtCursor {
                latex: cleaned,
                raw_content: slice[content_start..content_end].to_string(),
                display: true,
                range: whole.start()..full_end,
                content_range: content_start..content_end,
            });
        }
    }
    best
}

fn strip_math_comments_and_labels(block: &str) -> String {
    static LABEL_STRIP_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\label\{[^}]*\}").unwrap());
    let without_comments: Vec<&str> = block.lines().map(strip_tex_comment).collect();
    let joined = without_comments.join("\n");
    LABEL_STRIP_RE.replace_all(&joined, "").trim().to_string()
}

fn find_unescaped_bytes(haystack: &str, needle: &[u8]) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            return Some(i);
        }
        i += match bytes[i] {
            b'\\' => 2,
            b'%' => haystack[i..].find('\n')?,
            _ => 1,
        };
    }
    None
}

fn find_closing_dollar(haystack: &str, double: bool) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let mut i = 0;
    let mut previous_newline = false;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            i += haystack[i..].find('\n')? + 1;
            continue;
        }
        if bytes[i] == b'\\' {
            previous_newline = false;
            i += 2;
            continue;
        }
        if bytes[i] == b'\n' {
            if !double && previous_newline {
                return None;
            }
            previous_newline = true;
            i += 1;
            continue;
        }
        if !bytes[i].is_ascii_whitespace() {
            previous_newline = false;
        }
        if bytes[i] == b'$' {
            if double {
                if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                    return Some(i);
                }
            } else {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Expand project `\newcommand` / `\DeclareMathOperator` macros inside a LaTeX math
/// snippet so Folio's native `latex-rust` renderer displays custom paper notation.
pub fn expand_macros(latex: &str, macros: &[MacroDef]) -> String {
    if macros.is_empty() {
        return latex.to_string();
    }
    let mut current = latex.to_string();
    for _pass in 0..4 {
        let mut changed = false;
        for m in macros {
            if !current.contains(&m.name) {
                continue;
            }
            let Some(next) = expand_single_macro(&current, m) else {
                return latex.to_string();
            };
            if next != current {
                current = next;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    current
}

fn expand_single_macro(input: &str, macro_def: &MacroDef) -> Option<String> {
    // Four passes alone cannot bound growth from recursive or mutually expanding definitions.
    const MAX_PREVIEW_BYTES: usize = 1024 * 1024;
    static PARAM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#([1-9])").unwrap());
    let name = macro_def.name.as_str();
    let bytes = input.as_bytes();
    let name_bytes = name.as_bytes();
    let mut out = String::with_capacity(input.len().min(MAX_PREVIEW_BYTES));
    let mut i = 0usize;

    while i < bytes.len() {
        if out.len() >= MAX_PREVIEW_BYTES {
            return None;
        }
        if bytes[i..].starts_with(b"\\\\") {
            out.push_str("\\\\");
            i += 2;
            continue;
        }
        if !name_bytes.is_empty() && bytes[i..].starts_with(name_bytes) {
            let after = i + name_bytes.len();
            // Ensure whole command name match (not prefix of `\methodname` when macro is `\method`).
            let boundary_ok = after >= bytes.len()
                || !(bytes[after].is_ascii_alphabetic() || bytes[after] == b'@');
            if boundary_ok {
                if macro_def.arg_count == 0 {
                    if macro_def.body.len() > MAX_PREVIEW_BYTES - out.len() {
                        return None;
                    }
                    out.push_str(&macro_def.body);
                    i = after;
                    continue;
                } else if let Some((args, next_idx)) =
                    parse_macro_args(input, after, macro_def.arg_count as usize)
                {
                    let body = &macro_def.body;
                    let mut start = 0;
                    for param in PARAM.find_iter(body) {
                        let slot = (body.as_bytes()[param.start() + 1] - b'1') as usize;
                        let arg = args.get(slot).copied().unwrap_or(param.as_str());
                        let literal = &body[start..param.start()];
                        if literal.len() + arg.len() > MAX_PREVIEW_BYTES - out.len() {
                            return None;
                        }
                        out.push_str(literal);
                        out.push_str(arg);
                        start = param.end();
                    }
                    if body.len() - start > MAX_PREVIEW_BYTES - out.len() {
                        return None;
                    }
                    out.push_str(&body[start..]);
                    i = next_idx;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    Some(out)
}

fn parse_macro_args(input: &str, start: usize, count: usize) -> Option<(Vec<&str>, usize)> {
    let bytes = input.as_bytes();
    let mut pos = start;
    let mut args = Vec::with_capacity(count);
    for _ in 0..count {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        if bytes[pos] == b'{' {
            let end = pos + crate::index::group_end(&input[pos..])?;
            args.push(&input[pos + 1..end - 1]);
            pos = end;
        } else {
            let token = pos;
            if bytes[pos] == b'\\' {
                pos += 1;
                while pos < bytes.len() && (bytes[pos].is_ascii_alphabetic() || bytes[pos] == b'@') {
                    pos += 1;
                }
            }
            if pos == token || pos == token + 1 {
                pos += input[pos..].chars().next()?.len_utf8();
            }
            args.push(&input[token..pos]);
        }
    }
    Some((args, pos))
}

/// Find the innermost `\begin{...}...\end{...}` environment enclosing `cursor`.
pub fn enclosing_environment(text: &str, cursor: usize) -> Option<EnclosingEnvironment> {
    let cursor = cursor.min(text.len());
    let mut events: Vec<(usize, usize, bool, String, Range<usize>)> = Vec::new();
    for cap in BEGIN_RE.captures_iter(text) {
        let m = cap.get(0).unwrap();
        let name = cap.get(1).unwrap();
        events.push((m.start(), m.end(), true, name.as_str().to_string(), name.range()));
    }
    for cap in END_RE.captures_iter(text) {
        let m = cap.get(0).unwrap();
        let name = cap.get(1).unwrap();
        events.push((m.start(), m.end(), false, name.as_str().to_string(), name.range()));
    }
    events.sort_by_key(|e| e.0);

    let mut stack: Vec<(usize, String, Range<usize>)> = Vec::new();
    let mut best: Option<EnclosingEnvironment> = None;

    for (start, end, is_begin, name, name_range) in events {
        if is_begin {
            stack.push((start, name, name_range));
        } else if let Some(pos) = stack.iter().rposition(|(_, n, _)| *n == name) {
            let (b_start, b_name, b_name_range) = stack.remove(pos);
            if cursor >= b_start && cursor <= end {
                let candidate = EnclosingEnvironment {
                    name: b_name,
                    begin_name_range: b_name_range,
                    end_name_range: name_range,
                    full_range: b_start..end,
                };
                let is_tighter = best.as_ref().is_none_or(|b| {
                    (candidate.full_range.end - candidate.full_range.start)
                        < (b.full_range.end - b.full_range.start)
                });
                if is_tighter {
                    best = Some(candidate);
                }
            }
        }
    }
    best
}

/// Smart Enter edit when pressing Enter at `cursor` inside a `.tex` file:
/// 1. Right after `\begin{env}` (with no matching `\end{env}` yet) -> auto-inserts `\end{env}`
///    (and `\item ` for `itemize`/`enumerate`).
/// 2. On an `\item ...` line -> continues with `\item `, or clears an empty `\item`.
pub fn smart_enter_edit(text: &str, cursor: usize) -> Option<SmartEdit> {
    let cursor = cursor.min(text.len());
    let line_start = text[..cursor].rfind('\n').map_or(0, |idx| idx + 1);
    let line_end = text[cursor..]
        .find('\n')
        .map_or(text.len(), |idx| cursor + idx);
    let before = &text[line_start..cursor];
    let after = &text[cursor..line_end];
    if !after.trim().is_empty() {
        return None;
    }

    let indent: String = before
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();

    // Case 1: line ends with `\begin{env}` (optionally followed by `[opts]` or `{args}`)
    let trimmed = strip_tex_comment(before).trim();
    if let Some(cap) = BEGIN_RE.captures_iter(trimmed).last() {
        let env = &cap[1];
        let after_begin_cmd = &trimmed[cap.get(0).unwrap().end()..];
        let mut tail = after_begin_cmd.trim_start();
        while !tail.is_empty() {
            let end = match tail.as_bytes()[0] {
                b'{' => crate::index::group_end(tail),
                b'[' => tail.find(']').map(|i| i + 1),
                _ => None,
            };
            let Some(end) = end else { break };
            tail = tail[end..].trim_start();
        }
        let rest_is_opts = tail.is_empty();
        if rest_is_opts && !has_unmatched_closing_env(&text[cursor..], env) {
            let is_list = matches!(env, "itemize" | "enumerate" | "description");
            let inner_prefix = if is_list {
                format!("\n{indent}  \\item ")
            } else {
                format!("\n{indent}  ")
            };
            let cursor_in_rep = inner_prefix.len();
            let replacement = format!("{inner_prefix}\n{indent}\\end{{{env}}}");
            return Some(SmartEdit {
                replace_range: cursor..cursor,
                replacement,
                cursor_offset_in_replacement: cursor_in_rep,
            });
        }
    }

    // Case 2: line starts with `\item`
    if let Some(rest) = before.trim().strip_prefix("\\item") {
        if rest.trim().is_empty() {
            // Empty `\item` -> exit the list item cleanly.
            return Some(SmartEdit {
                replace_range: line_start..cursor,
                replacement: indent.clone(),
                cursor_offset_in_replacement: indent.len(),
            });
        }
        if rest.starts_with(' ') || rest.starts_with('[') || rest.starts_with('\t') {
            let replacement = format!("\n{indent}\\item ");
            let len = replacement.len();
            return Some(SmartEdit {
                replace_range: cursor..cursor,
                replacement,
                cursor_offset_in_replacement: len,
            });
        }
    }

    None
}

/// Post-newline smart Enter hook for editors that emit `PressEnter` *after*
/// inserting `\n<indent>` (such as `gpui-kit` `EditorState`).
/// `cursor` is the caret byte offset on the newly created line.
pub fn smart_enter_after_newline(text: &str, cursor: usize) -> Option<SmartEdit> {
    let cursor = cursor.min(text.len());
    let curr_line_start = text[..cursor].rfind('\n')?;
    if !text[curr_line_start + 1..cursor].trim().is_empty() {
        return None;
    }
    let prev_line_end = if curr_line_start > 0 && text.as_bytes()[curr_line_start - 1] == b'\r' {
        curr_line_start - 1
    } else {
        curr_line_start
    };
    let mut edit = smart_enter_edit(text, prev_line_end)?;
    edit.replace_range.end = cursor;
    Some(edit)
}

fn has_unmatched_closing_env(after_text: &str, env: &str) -> bool {
    let begin_pat = format!("\\begin{{{env}}}");
    let end_pat = format!("\\end{{{env}}}");
    let mut depth = 0isize;
    for line in after_text.lines() {
        let code = strip_tex_comment(line);
        for (i, _) in code.match_indices('\\') {
            if code[i..].starts_with(&begin_pat) {
                depth += 1;
            } else if code[i..].starts_with(&end_pat) {
                if depth == 0 {
                    return true;
                }
                depth -= 1;
            }
        }
    }
    false
}

/// Toggle wrapping a selection in `\textbf{...}`, `\emph{...}`, or `$...$`.
pub fn toggle_inline_format(text: &str, selection: Range<usize>, command: &str) -> SmartEdit {
    let start = selection.start.min(text.len());
    let end = selection.end.min(text.len()).max(start);
    let selected = &text[start..end];

    let math = command == "$";
    let (prefix, suffix) = if math {
        ("$".to_owned(), '$')
    } else {
        (format!("\\{command}{{"), '}')
    };
    if selected.is_empty() {
        // Pair delimiters in source order, closing the innermost group first.
        let mut groups = Vec::new();
        let mut i = 0;
        while i < text.len() && (i <= start || !groups.is_empty()) {
            match text.as_bytes()[i] {
                b'%' => i += text[i..].find('\n').unwrap_or(text.len() - i),
                b'\\' if !math && text[i..].starts_with(&prefix) => {
                    groups.push(Some(i));
                    i += prefix.len();
                }
                b'\\' => i += 2,
                b'{' if !math => {
                    groups.push(None);
                    i += 1;
                }
                b'$' if math && groups.is_empty() => {
                    if let Some(rest) = text[i..].strip_prefix("$$")
                        && let Some(len) = find_closing_dollar(rest, true)
                    {
                        i += len + 4;
                        continue;
                    }
                    groups.push(Some(i));
                    i += 1;
                }
                byte if byte == suffix as u8 => {
                    if let Some(Some(open)) = groups.pop() {
                        let inner = open + prefix.len();
                        if (inner..=i).contains(&start) {
                            return SmartEdit {
                                replace_range: open..i + 1,
                                replacement: text[inner..i].to_owned(),
                                cursor_offset_in_replacement: start - inner,
                            };
                        }
                    }
                    i += 1;
                }
                _ => i += 1,
            }
        }
    } else if let Some(inner) = selected
        .strip_prefix(&prefix)
        .and_then(|s| s.strip_suffix(suffix))
    {
        return SmartEdit {
            replace_range: start..end,
            replacement: inner.to_owned(),
            cursor_offset_in_replacement: inner.len(),
        };
    } else if text[..start].ends_with(&prefix) && text[end..].starts_with(suffix) {
        return SmartEdit {
            replace_range: (start - prefix.len())..(end + 1),
            replacement: selected.to_owned(),
            cursor_offset_in_replacement: selected.len(),
        };
    }

    let replacement = format!("{prefix}{selected}{suffix}");
    let caret = if selected.is_empty() {
        prefix.len()
    } else {
        replacement.len()
    };
    SmartEdit {
        replace_range: start..end,
        replacement,
        cursor_offset_in_replacement: caret,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_edit_preserves_source_and_ignores_commented_delimiters() {
        let src = "% \\begin{align}\n\\begin{equation}\n  x % \\end{equation}\n + y\n\\end{equation}";
        let math = math_at_cursor(src, src.find('x').unwrap()).unwrap();
        assert_eq!(math.raw_content, "\n  x % \\end{equation}\n + y\n");
        assert_eq!(math.raw_content, &src[math.content_range]);
        let display = "$$a % $$\n + b$$";
        let math = math_at_cursor(display, display.find('b').unwrap()).unwrap();
        assert_eq!(math.range, 0..display.len());
        assert_eq!(math.latex, "a \n + b");
    }

    #[test]
    fn enter_respects_distant_and_same_line_closures_and_ignores_comments() {
        let begin = r"\begin{align}";
        let src = format!("{begin}\n{}\\end{{align}}\\begin{{align}}", "x\n".repeat(205));
        assert_eq!(smart_enter_edit(&src, begin.len()), None);
        let comment = "% \\begin{align}";
        assert_eq!(smart_enter_edit(comment, comment.len()), None);
    }

    #[test]
    fn extracts_inline_and_display_math_and_expands_macros() {
        let src = "Let $\\R^d$ be a space and\n\\begin{equation}\\label{eq:1}\n\\norm{x}_2\n\\end{equation}\n";
        let m1 = math_at_cursor(src, 7).unwrap();
        assert!(!m1.display);
        assert_eq!(m1.latex, "\\R^d");

        let macros = vec![
            MacroDef {
                name: "\\R".into(),
                arg_count: 0,
                body: "\\mathbb{R}".into(),
                path: "main.tex".into(),
                line: 1,
            },
            MacroDef {
                name: "\\norm".into(),
                arg_count: 1,
                body: "\\left\\|#1\\right\\|".into(),
                path: "main.tex".into(),
                line: 2,
            },
        ];
        assert_eq!(expand_macros(&m1.latex, &macros), "\\mathbb{R}^d");
        assert_eq!(expand_macros(r"\norm\alpha", &macros), r"\left\|\alpha\right\|");

        let eq_pos = src.find("\\norm").unwrap() + 2;
        let m2 = math_at_cursor(src, eq_pos).unwrap();
        assert!(m2.display);
        assert!(!m2.latex.contains("\\label"));
        assert!(expand_macros(&m2.latex, &macros).contains("\\left\\|x\\right\\|"));
    }

    #[test]
    fn computes_folding_ranges_and_smart_enter() {
        let src = "\\documentclass{article}\n\\usepackage{amsmath}\n\\usepackage{hyperref}\n\\begin{document}\n\\section{Intro}\nHello\n\\begin{itemize}\n  \\item First\n\\end{itemize}\n\\end{document}\n";
        let folds = folding_ranges(src);
        assert!(folds.contains(&TexFoldRange { start_line: 0, end_line: 2 }));
        assert!(folds.contains(&TexFoldRange { start_line: 6, end_line: 8 }));

        let open_env = "  \\begin{itemize}";
        let edit = smart_enter_edit(open_env, open_env.len()).unwrap();
        assert_eq!(edit.replacement, "\n    \\item \n  \\end{itemize}");

        let item_line = "  \\item First item";
        let edit = smart_enter_edit(item_line, item_line.len()).unwrap();
        assert_eq!(edit.replacement, "\n  \\item ");

        let after_nl = "  \\begin{itemize}\n  ";
        let post = smart_enter_after_newline(after_nl, after_nl.len()).unwrap();
        assert_eq!(post.replace_range, 17..20);
        assert_eq!(post.replacement, "\n    \\item \n  \\end{itemize}");
    }

    #[test]
    fn unwraps_at_caret_without_moving_it_in_the_content() {
        let bold = toggle_inline_format(r"\textbf{abc}", 10..10, "textbf");
        assert_eq!(bold.replace_range, 0..12);
        assert_eq!(bold.replacement, "abc");
        assert_eq!(bold.cursor_offset_in_replacement, 2);

        let emphasis = toggle_inline_format(r"\emph{abc}", 9..9, "emph");
        assert_eq!(emphasis.replace_range, 0..10);
        assert_eq!(emphasis.replacement, "abc");
        assert_eq!(emphasis.cursor_offset_in_replacement, 3);

        let math = toggle_inline_format("$abc$", 3..3, "$");
        assert_eq!(math.replace_range, 0..5);
        assert_eq!(math.replacement, "abc");
        assert_eq!(math.cursor_offset_in_replacement, 2);
    }

    #[test]
    fn unwraps_only_the_innermost_matching_command() {
        let src = r"前\textbf{a\textbf{中{b}\}c}d}";
        let caret = src.find("{b}").unwrap() + 1;
        let edit = toggle_inline_format(src, caret..caret, "textbf");
        assert_eq!(&src[edit.replace_range], r"\textbf{中{b}\}c}");
        assert_eq!(edit.replacement, r"中{b}\}c");
        assert_eq!(edit.cursor_offset_in_replacement, "中{".len());
    }

    #[test]
    fn distinguishes_inline_math_from_literal_and_display_dollars() {
        let src = r"\$ $x$ 中 $y\$z$";
        let caret = src.find('z').unwrap();
        let edit = toggle_inline_format(src, caret..caret, "$");
        assert_eq!(&src[edit.replace_range], r"$y\$z$");
        assert_eq!(edit.replacement, r"y\$z");
        assert_eq!(toggle_inline_format("$$x$$", 2..2, "$").replace_range, 2..2);
        assert_eq!(toggle_inline_format("$$", 1..1, "$").replacement, "");
    }

    #[test]
    fn toggles_format_commands() {
        let s = "hello world";
        let wrapped = toggle_inline_format(s, 0..5, "textbf");
        assert_eq!(wrapped.replacement, "\\textbf{hello}");
        let unwrapped = toggle_inline_format("\\textbf{hello} world", 8..13, "textbf");
        assert_eq!(unwrapped.replace_range, 0..14);
        assert_eq!(unwrapped.replacement, "hello");
    }
}
