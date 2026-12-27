//! Post-processing for HunyuanOCR Markdown / LaTeX / HTML table outputs.
//!
//! Cleans empty `<caption>` tags and converts simple HTML `<table>` blocks (those without
//! `rowspan` or `colspan`) into GFM Markdown tables while preserving merged-cell HTML tables.

pub(crate) fn format_ocr_output(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let cleaned = strip_empty_captions(trimmed);
    convert_simple_html_tables(&cleaned)
}

fn strip_empty_captions(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(end) = match_empty_caption(&s[i..])
        {
            i += end;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn match_empty_caption(s: &str) -> Option<usize> {
    let lower_prefix = s.get(..8)?;
    if !lower_prefix.eq_ignore_ascii_case("<caption") {
        return None;
    }
    let open_end = s.find('>')?;
    let rest = &s[open_end + 1..];
    let ws_len = rest.len() - rest.trim_start().len();
    let after_ws = &rest[ws_len..];
    if after_ws.get(..10)?.eq_ignore_ascii_case("</caption>") {
        Some(open_end + 1 + ws_len + 10)
    } else {
        None
    }
}

fn convert_simple_html_tables(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cursor = 0;
    while let Some((tbl_start, tbl_end)) = find_next_table(s, cursor) {
        out.push_str(&s[cursor..tbl_start]);
        let table_html = &s[tbl_start..tbl_end];
        if let Some(md) = try_table_to_markdown(table_html) {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str("\n\n");
            }
            out.push_str(&md);
            if tbl_end < s.len() && !s[tbl_end..].starts_with(['\r', '\n']) {
                out.push_str("\n\n");
            }
        } else {
            out.push_str(table_html);
        }
        cursor = tbl_end;
    }
    out.push_str(&s[cursor..]);
    out
}

fn find_next_table(s: &str, from: usize) -> Option<(usize, usize)> {
    let lower = s[from..].to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find("<table") {
        let start = search_from + rel;
        let next_byte = lower.as_bytes().get(start + 6).copied();
        if matches!(next_byte, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r')) {
            if let Some(close_rel) = lower[start..].find("</table>") {
                let abs_start = from + start;
                let abs_end = from + start + close_rel + "</table>".len();
                return Some((abs_start, abs_end));
            }
            return None;
        }
        search_from = start + 6;
    }
    None
}

fn try_table_to_markdown(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    // Preserve HTML verbatim when any merged cells or nested tables are present.
    if lower.contains("rowspan") || lower.contains("colspan") {
        return None;
    }
    if lower[6..].contains("<table") {
        return None;
    }

    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut pos = 0;
    while let Some((tr_inner_start, tr_inner_end, tr_next)) = find_tag_inner(html, &lower, pos, "tr")
    {
        let mut cells = Vec::new();
        let mut cpos = tr_inner_start;
        while cpos < tr_inner_end {
            let td = find_tag_inner(html, &lower, cpos, "td").filter(|&(_, _, n)| n <= tr_inner_end);
            let th = find_tag_inner(html, &lower, cpos, "th").filter(|&(_, _, n)| n <= tr_inner_end);
            let chosen = match (td, th) {
                (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let Some((cs, ce, cn)) = chosen else {
                break;
            };
            cells.push(clean_cell(&html[cs..ce]));
            cpos = cn;
        }
        if !cells.is_empty() {
            rows.push(cells);
        }
        pos = tr_next;
    }

    if rows.is_empty() {
        return None;
    }
    let cols = rows.iter().map(Vec::len).max()?;
    if cols == 0 {
        return None;
    }

    let mut md = String::new();
    if lower.contains("<caption") {
        let (start, end, _) = find_tag_inner(html, &lower, 0, "caption")?;
        md.push_str(html[start..end].trim());
        md.push_str("\n\n");
    }
    for (r_idx, row) in rows.iter().enumerate() {
        md.push('|');
        for c in 0..cols {
            let cell = row.get(c).map(String::as_str).unwrap_or("");
            md.push(' ');
            md.push_str(cell);
            md.push_str(" |");
        }
        if r_idx == 0 {
            md.push('\n');
            md.push('|');
            for _ in 0..cols {
                md.push_str(" --- |");
            }
        }
        if r_idx + 1 < rows.len() {
            md.push('\n');
        }
    }
    Some(md)
}

fn find_tag_inner(html: &str, lower: &str, from: usize, tag: &str) -> Option<(usize, usize, usize)> {
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let mut cur = from;
    while let Some(rel) = lower[cur..].find(&open_pat) {
        let start = cur + rel;
        let after = start + open_pat.len();
        let next_b = lower.as_bytes().get(after).copied();
        if matches!(next_b, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r')) {
            let open_close = html[after..].find('>')? + after + 1;
            let close_start = lower[open_close..].find(&close_pat)? + open_close;
            let close_end = close_start + close_pat.len();
            return Some((open_close, close_start, close_end));
        }
        cur = after;
    }
    None
}

fn clean_cell(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => {
                let Some((tag, rest)) = chars.as_str().split_once('>') else {
                    text.push('<');
                    continue;
                };
                let name = tag.trim_end_matches('/').trim_end();
                let element = name.split_once(' ').map_or(name, |(key, _)| key);
                if name.eq_ignore_ascii_case("br") {
                    text.push(' ');
                    chars = rest.chars();
                } else if !tag.contains('<')
                    && (tag.starts_with('/') || rest.contains(&format!("</{element}>")))
                {
                    chars = rest.chars();
                } else {
                    text.push('<');
                }
            }
            '\r' | '\n' => text.push(' '),
            '|' => text.push_str("\\|"),
            _ => text.push(ch),
        }
    }
    decode_basic_entities(text.trim())
}

fn decode_basic_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

#[cfg(test)]
mod tests {
    use super::format_ocr_output;

    #[test]
    fn converts_simple_html_table_and_strips_empty_caption() {
        let input = "## 标题\n\n<table><caption></caption><tr><td>精度</td><td>体积</td></tr><tr><td>Q8_0</td><td>1.06</td></tr></table>";
        let got = format_ocr_output(input);
        assert_eq!(
            got,
            "## 标题\n\n| 精度 | 体积 |\n| --- | --- |\n| Q8_0 | 1.06 |"
        );
    }

    #[test]
    fn keeps_multibyte_caption_and_separates_table_from_prose() {
        let input = "前文<table><caption>模型精度</caption><tr><th>指标</th></tr></table>后文";
        assert_eq!(
            format_ocr_output(input),
            "前文\n\n模型精度\n\n| 指标 |\n| --- |\n\n后文"
        );
    }

    #[test]
    fn preserves_merged_cell_html_table() {
        let input = "<table><tr><td rowspan=\"2\">数据集</td><td colspan=\"2\">精度</td></tr><tr><td>FP16</td><td>Q8_0</td></tr></table>";
        let got = format_ocr_output(input);
        assert_eq!(got, input);
    }

    #[test]
    fn keeps_inequalities_next_to_inline_markup() {
        let input = "<table><tr><td>x < 2<br>p<0.05</td></tr></table>";
        assert_eq!(format_ocr_output(input), "| x < 2 p<0.05 |\n| --- |");
    }

    #[test]
    fn escapes_pipes_and_decodes_entities_in_cells() {
        let input = "<table><tr><th>表达式</th><th>说明</th></tr><tr><td>a | b &lt; c</td><td>逻辑</td></tr></table>";
        let got = format_ocr_output(input);
        assert_eq!(
            got,
            "| 表达式 | 说明 |\n| --- | --- |\n| a \\| b < c | 逻辑 |"
        );
    }
}
