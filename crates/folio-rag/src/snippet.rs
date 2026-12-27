//! Markdown projection and byte-accurate keyword ranges for search results.

const SNIPPET_CHARS: usize = 120;

pub fn clean_heading_text(raw: &str) -> String {
    let mut out = unescape_markdown_punct(raw.trim());
    out = out.replace("**", "").replace("__", "").replace('`', "");
    collapse_spaces(&out)
}

pub fn clean_markdown_snippet(chunk_text: &str) -> String {
    let (header_tail, body) = match chunk_text
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]\n"))
    {
        Some((hdr, after)) => {
            let tail = hdr
                .rsplit(" > ")
                .next()
                .map(clean_heading_text)
                .unwrap_or_default();
            (Some(tail), after.trim())
        }
        None => (None, chunk_text.trim()),
    };

    let mut cleaned_lines: Vec<String> = Vec::new();
    let mut in_block_math = false;
    let mut in_code_fence = false;

    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if trimmed == "$$" || trimmed == "\\[" || trimmed == "\\]" {
            if !in_block_math {
                cleaned_lines.push("[公式]".to_owned());
            }
            in_block_math = !in_block_math;
            continue;
        }
        if in_block_math {
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        let line = if in_code_fence {
            trimmed.to_owned()
        } else {
            clean_inline_markdown_line(trimmed)
        };
        if !line.is_empty() {
            cleaned_lines.push(line);
        }
    }

    if let Some(tail) = header_tail
        && !tail.is_empty()
        && cleaned_lines.len() > 1
        && collapse_spaces(&cleaned_lines[0]) == collapse_spaces(&tail)
    {
        cleaned_lines.remove(0);
    }

    collapse_spaces(&cleaned_lines.join(" "))
}

pub(super) fn clean_inline_markdown_line(line: &str) -> String {
    let mut s = line.trim_start_matches('#').trim_start();
    if let Some(rest) = s.strip_prefix("> ") {
        s = rest.trim_start();
    }
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim_start();
            break;
        }
    }
    if s.starts_with('|') || s.contains(" | ") {
        let cells: Vec<&str> = s
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .filter(|c| !c.is_empty() && !c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' '))
            .collect();
        if cells.is_empty() {
            return String::new();
        }
        let joined = cells.join(" · ");
        let without_html = strip_simple_html_tags(&joined);
        let without_tex = unwrap_latex_inline(&without_html);
        let with_math = replace_inline_math(&without_tex);
        return unescape_markdown_punct(&with_math)
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
    }
    let without_html = strip_simple_html_tags(s);
    let without_tex = unwrap_latex_inline(&without_html);
    let with_math = replace_inline_math(&without_tex);
    let unescaped = unescape_markdown_punct(&with_math);
    unescaped
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
}

fn strip_simple_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('>') {
            let tag = after[..end].trim();
            let tag_name = tag.trim_start_matches('/').split_whitespace().next().unwrap_or("");
            if !tag_name.is_empty()
                && tag_name.len() <= 16
                && tag_name.chars().all(|c| c.is_ascii_alphanumeric())
            {
                rest = &after[end + 1..];
                continue;
            }
        }
        out.push('<');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn unwrap_latex_inline(input: &str) -> String {
    let mut s = input.to_owned();
    for boilerplate in [
        "\\begin{document}",
        "\\end{document}",
        "\\maketitle",
        "\\author{}",
        "\\date{}",
    ] {
        s = s.replace(boilerplate, "");
    }
    for cmd in [
        "\\textbf{",
        "\\textit{",
        "\\texttt{",
        "\\emph{",
        "\\title{",
        "\\section*{",
        "\\section{",
        "\\subsection*{",
        "\\subsection{",
        "\\subsubsection{",
    ] {
        while let Some(pos) = s.find(cmd) {
            let arg_start = pos + cmd.len();
            if let Some(rel_end) = find_matching_brace(&s[arg_start..]) {
                let inner = s[arg_start..arg_start + rel_end].to_owned();
                s.replace_range(pos..arg_start + rel_end + 1, &inner);
            } else {
                break;
            }
        }
    }
    s
}

fn find_matching_brace(input: &str) -> Option<usize> {
    let mut depth = 1usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn replace_inline_math(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("$$") {
        out.push_str(&replace_single_dollar_math(&rest[..start]));
        let after = &rest[start + 2..];
        if let Some(end) = after.find("$$") {
            out.push_str(" [公式] ");
            rest = &after[end + 2..];
        } else {
            out.push_str(&replace_single_dollar_math(after));
            rest = "";
            break;
        }
    }
    out.push_str(&replace_single_dollar_math(rest));
    out
}

fn replace_single_dollar_math(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('$') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('$') {
            let expr = after[..end].trim();
            if expr.chars().count() <= 18 && !expr.contains('\\') {
                out.push_str(expr);
            } else {
                out.push_str("[公式]");
            }
            rest = &after[end + 1..];
        } else {
            out.push('$');
            out.push_str(after);
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn unescape_markdown_punct(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(&next) = chars.peek()
            && matches!(next, '.' | '-' | '_' | '*' | '#' | '(' | ')' | '[' | ']')
        {
            out.push(next);
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

fn collapse_spaces(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn build_snippet(chunk_text: &str, terms: &[String]) -> (String, Option<std::ops::Range<usize>>) {
    let body = clean_markdown_snippet(chunk_text);
    let lower = body.to_ascii_lowercase();
    let keyword = terms
        .iter()
        .filter_map(|term| {
            let start = lower.find(&term.to_ascii_lowercase())?;
            Some(start..start + term.len())
        })
        .min_by_key(|range| (range.start, std::cmp::Reverse(range.len())));
    if body.chars().count() <= SNIPPET_CHARS {
        return (body, keyword);
    }

    let match_pos = keyword.as_ref().map_or(0, |range| range.start);
    let match_char_idx = body[..match_pos].chars().count();
    let start_char = match_char_idx.saturating_sub(28);
    let start_byte = body
        .char_indices()
        .nth(start_char)
        .map_or(0, |(idx, _)| idx);
    let end_byte = body[start_byte..]
        .char_indices()
        .nth(SNIPPET_CHARS)
        .map_or(body.len(), |(offset, _)| start_byte + offset);

    let mut snippet = String::new();
    if start_byte > 0 {
        snippet.push('…');
    }
    let excerpt = &body[start_byte..end_byte];
    let trimmed = excerpt.trim_start();
    let keyword = keyword.filter(|range| range.end <= end_byte).map(|range| {
        // Translate offsets through excerpt trimming and the optional leading ellipsis.
        let source_start = start_byte + excerpt.len() - trimmed.len();
        let prefix_len = snippet.len();
        prefix_len + range.start - source_start..prefix_len + range.end - source_start
    });
    snippet.push_str(trimmed.trim_end());
    if end_byte < body.len() {
        snippet.push('…');
    }
    (snippet, keyword)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_snippet_strips_markdown_and_centers_on_match() {
        let raw = "[Notes/线性表.md > 2\\.1\\.1 什么是线性表]\n### 2\\.1\\.1 什么是**线性表**\n\n线性表是 $n$ 个数据元素的**有限序列**：\n$$\nL = (a_1, a_2, \\dots, a_n)\n$$\n当需要描述复杂的逻辑前驱与后继关系时，可以借助 `ArrayList` 或链式结构存储数据元素。";
        let (snippet, keyword) = build_snippet(raw, &["有限序列".to_owned()]);
        assert!(!snippet.contains("###"));
        assert!(!snippet.contains("**"));
        assert!(!snippet.contains("\\."));
        assert!(!snippet.contains("$$"));
        assert!(snippet.contains("n 个数据元素的有限序列"));
        assert!(snippet.contains("[公式]"));
        assert_eq!(&snippet[keyword.unwrap()], "有限序列");
        assert_eq!(clean_heading_text("2\\.1\\.1 **线性表**"), "2.1.1 线性表");
    }
}
