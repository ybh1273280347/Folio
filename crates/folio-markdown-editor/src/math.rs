//! Recognize TeX before Markdown escapes it; importing and live typing share fences.
use gpui::SharedString;
use gpui_kit::base::text::{MarkdownExtensions, editor_host::BlockNode};
use std::borrow::Cow;
use std::sync::Arc;

/// Accept one explicitly escaped clipboard layer as well as ordinary TeX fences.
fn formula_at(source: &str, start: usize) -> Option<(usize, String, bool)> {
    if escaped(source, start) {
        return None;
    }
    let tail = &source[start..];
    let (open, close, display, copied) = [
        ("$$", "$$", true, false),
        ("\\\\[", "\\\\]", true, true),
        ("\\\\(", "\\\\)", false, true),
        ("\\[", "\\]", true, false),
        ("\\(", "\\)", false, false),
        ("$", "$", false, false),
    ]
    .into_iter()
    .find(|(open, _, _, _)| tail.starts_with(open))?;
    let body_start = start + open.len();
    let end = source[body_start..]
        .match_indices(close)
        .map(|(offset, _)| body_start + offset)
        .find(|offset| !escaped(source, *offset))?;
    let body = &source[body_start..end];
    if body.trim().is_empty() {
        return None;
    }
    // Escaped Markdown footnote syntax (`\[^id\]`) shares `\[`...`\]` with
    // LaTeX display math, but valid display math never begins with a bare `^`.
    if matches!(open, "\\[" | "\\\\[")
        && body.starts_with('^')
        && !body.contains(['[', ']', '\n', '\r'])
    {
        return None;
    }
    // JSON-style copied TeX doubles control slashes. Ordinary aligned/matrix
    // formulas keep their real `\\` row separators, including during live input.
    let mut single_command = false;
    let mut double_command = false;
    let mut chars = body.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            continue;
        }
        let mut count = 1;
        while chars.peek() == Some(&'\\') {
            chars.next();
            count += 1;
        }
        if chars.peek().is_some_and(char::is_ascii_alphabetic) {
            if count == 1 {
                single_command = true;
            } else if count == 2 {
                double_command = true;
            }
        }
    }
    let body = if copied || (double_command && !single_command) {
        body.replace("\\\\", "\\")
    } else {
        body.to_owned()
    };
    // The serializer escapes literal Markdown brackets as `\\[...\\]`.
    // Treating every such pair as display math turns ordinary text such as
    // `[!Tip]` into a formula. Inline display fences are still accepted when
    // their body contains an unmistakable TeX/math marker.
    if matches!(open, "\\[" | "\\\\[") {
        let trimmed = body.trim();
        let line_start = source[..start]
            .rsplit_once('\n')
            .map_or(source[..start].trim(), |(_, tail)| tail.trim())
            .is_empty();
        let looks_like_math = trimmed.contains('\\')
            || trimmed.contains(['^', '_', '=', '+', '-', '*', '/', '|'])
            || trimmed.chars().any(|ch| ch.is_ascii_digit());
        if !line_start && !looks_like_math {
            return None;
        }
    }
    Some((end + close.len(), body, display))
}

pub(crate) fn math_range_at(source: &str, caret: usize) -> Option<(usize, usize, String, bool)> {
    let mut cursor = 0;
    while cursor < source.len() {
        if let Some((end, body, display)) = formula_at(source, cursor) {
            if caret >= cursor && caret <= end {
                return Some((cursor, end, body, display));
            }
            cursor = end;
        } else {
            cursor += source[cursor..]
                .chars()
                .next()
                .expect("source character")
                .len_utf8();
        }
    }
    None
}

fn blockquote_prefix(line: &str) -> (&str, usize) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut depth = 0;
    let mut after_last_marker = 0;
    while i < bytes.len() {
        let mut j = i;
        let mut spaces = 0;
        while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
            spaces += 1;
            if spaces > 3 {
                break;
            }
            j += 1;
        }
        if spaces <= 3 && j < bytes.len() && bytes[j] == b'>' {
            j += 1;
            depth += 1;
            if j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            after_last_marker = j;
            i = j;
        } else {
            break;
        }
    }
    (&line[..after_last_marker], depth)
}

fn strip_quote_prefix(mut line: &str, depth: usize) -> &str {
    for _ in 0..depth {
        let bytes = line.as_bytes();
        let mut j = 0;
        while j < bytes.len() && j < 3 && matches!(bytes[j], b' ' | b'\t') {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'>' {
            j += 1;
            if j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                j += 1;
            }
            line = &line[j..];
        } else {
            break;
        }
    }
    line
}

pub fn normalize_math(source: &str) -> String {
    normalize_math_cow(source).into_owned()
}

/// Raw assistant text remains authoritative for copy/export. The projection is
/// refreshed lazily so several model deltas can share one render.
#[derive(Clone, Debug, Default)]
pub struct StreamingMath {
    raw: String,
    projection: std::cell::RefCell<MathProjection>,
}

#[derive(Clone, Debug, Default)]
struct MathProjection {
    end: usize,
    text: SharedString,
    // A top-level fenced Code node verified by GFM, with its actual delimiter.
    open_fence: Option<String>,
    // Immutable top-level block boundary: bytes in `raw[..stable_raw]` normalize
    // identically to `stable_norm` regardless of what follows.
    stable_raw: usize,
    stable_norm: String,
}

impl From<String> for StreamingMath {
    fn from(raw: String) -> Self {
        Self { raw, projection: Default::default() }
    }
}

impl StreamingMath {
    pub fn as_str(&self) -> &str { &self.raw }

    pub fn push_str(&mut self, delta: &str) {
        self.raw.push_str(delta);
    }

    /// Replace the source text while preserving the cached stable prefix checkpoint
    /// whenever `next` still matches `raw[..stable_raw]` (e.g. progressive inline
    /// Markdown closure updating a trailing `**` or `` ` ``).
    pub fn update(&mut self, next: &str) {
        if next == self.raw {
            return;
        }
        if let Some(delta) = next.strip_prefix(self.raw.as_str()) {
            self.raw.push_str(delta);
            return;
        }
        let mut cache = self.projection.borrow_mut();
        if cache.stable_raw > 0
            && next.len() >= cache.stable_raw
            && next.as_bytes()[..cache.stable_raw] == self.raw.as_bytes()[..cache.stable_raw]
        {
            self.raw.truncate(cache.stable_raw);
            self.raw.push_str(&next[cache.stable_raw..]);
            cache.open_fence = None;
            cache.end = cache.stable_raw;
            if next.len() == cache.end {
                cache.text = cache.stable_norm.clone().into();
            }
            return;
        }
        self.raw.clear();
        self.raw.push_str(next);
        *cache = MathProjection::default();
    }

    pub fn normalized(&self) -> SharedString {
        let mut cache = self.projection.borrow_mut();
        if cache.end == self.raw.len() {
            return cache.text.clone();
        }
        let appended = &self.raw[cache.end..];
        if let Some(marker) = &cache.open_fence {
            // Include the unfinished line: a closing fence can arrive one byte
            // at a time. CR is also a Markdown line ending.
            let changed = self.raw[..cache.end].rfind(['\n', '\r']).map_or(0, |i| i + 1);
            if !self.raw[changed..]
                .split(['\r', '\n'])
                .any(|line| line.trim_start().starts_with(marker))
            {
                let mut text = String::with_capacity(cache.text.len() + appended.len());
                text.push_str(&cache.text);
                text.push_str(appended);
                cache.text = text.into();
                cache.end = self.raw.len();
                return cache.text.clone();
            }
        }
        cache.open_fence = None;
        let base_raw = cache.stable_raw;
        let tail_raw = &self.raw[base_raw..];
        let mut checkpoint = None;
        let tail_norm =
            normalize_with_fence(tail_raw, Some(&mut cache.open_fence), Some(&mut checkpoint), None);
        if let Some((rel_raw, rel_norm)) = checkpoint
            && rel_raw > 0
            && rel_raw <= tail_raw.len()
            && rel_norm <= tail_norm.len()
        {
            cache.stable_norm.push_str(&tail_norm[..rel_norm]);
            cache.stable_raw += rel_raw;
            let mut full = String::with_capacity(cache.stable_norm.len() + (tail_norm.len() - rel_norm));
            full.push_str(&cache.stable_norm);
            full.push_str(&tail_norm[rel_norm..]);
            cache.text = full.into();
        } else if base_raw > 0 {
            let mut full = String::with_capacity(cache.stable_norm.len() + tail_norm.len());
            full.push_str(&cache.stable_norm);
            full.push_str(tail_norm.as_ref());
            cache.text = full.into();
        } else {
            cache.text = tail_norm.into_owned().into();
        }
        cache.end = self.raw.len();
        cache.text.clone()
    }
}

pub(crate) fn normalize_math_cow(source: &str) -> Cow<'_, str> {
    normalize_with_fence(source, None, None, None)
}

fn ends_with_blank_line(prefix: &str) -> bool {
    prefix.ends_with("\n\n") || prefix.ends_with("\r\n\r\n")
}

fn is_closed_checkpoint_prev(node: &markdown::mdast::Node) -> bool {
    matches!(
        node,
        markdown::mdast::Node::Heading(_)
            | markdown::mdast::Node::Paragraph(_)
            | markdown::mdast::Node::Code(_)
            | markdown::mdast::Node::Table(_)
            | markdown::mdast::Node::ThematicBreak(_)
    )
}

fn collect_plain_blank_cuts(source: &str) -> Vec<usize> {
    let mut cuts = Vec::new();
    let mut search = 0;
    while let Some(rel) = source[search..].find("\n\n") {
        let cut = search + rel + 2;
        if cut < source.len() {
            let before = &source[..search + rel];
            let prev_line = before.rsplit_once('\n').map_or(before, |(_, line)| line);
            if !prev_line.trim_start().starts_with('>') {
                cuts.push(cut);
            }
        }
        search = cut;
    }
    cuts
}

fn starts_unclosed_math_delimiter(source: &str, cursor: usize) -> bool {
    if escaped(source, cursor) {
        return false;
    }
    let tail = &source[cursor..];
    tail.starts_with("$$")
        || tail.starts_with("\\\\[")
        || tail.starts_with("\\\\(")
        || tail.starts_with("\\[")
        || tail.starts_with("\\(")
}

pub(crate) fn normalize_with_fence<'a>(
    source: &'a str,
    fence: Option<&mut Option<String>>,
    checkpoint: Option<&mut Option<(usize, usize)>>,
    mut offsets: Option<&mut super::source::ProjectionOffsets>,
) -> Cow<'a, str> {
    // Only display fences (`$$`, `\[`, `\\[`), paren TeX (`\(`, `\\(`), or
    // double-escaped TeX commands inside `$...$` (`\\`) can ever be rewritten.
    // Plain `$x$` formulas without `\\` are identity under normalization.
    if !source.contains("$$")
        && !source.contains("\\(")
        && !source.contains("\\[")
        && !(source.contains('$') && source.contains("\\\\"))
    {
        return Cow::Borrowed(source);
    }

    fn code_ranges(node: &markdown::mdast::Node, ranges: &mut Vec<std::ops::Range<usize>>) {
        if matches!(
            node,
            markdown::mdast::Node::Code(_) | markdown::mdast::Node::InlineCode(_)
        ) {
            let position = node.position().expect("parsed code has source positions");
            ranges.push(position.start.offset..position.end.offset);
        } else if let Some(children) = node.children() {
            for child in children {
                code_ranges(child, ranges);
            }
        }
    }
    let mut code = Vec::new();
    let mut candidate_cuts: Vec<usize> = Vec::new();
    // Inline code needs backticks, fenced code a marker run, and indented
    // code a tab or four spaces. Ordinary TeX prose needs no Markdown AST.
    if source.contains('`') || source.contains("~~~") || source.contains('\t') || source.contains("    ") {
        let ast = markdown::to_mdast(source, &markdown::ParseOptions::gfm())
            .expect("GFM without MDX accepts editor source");
        if let Some(fence) = fence
            && let Some(markdown::mdast::Node::Code(last)) = ast.children().and_then(|nodes| nodes.last())
        {
            let pos = last.position.as_ref().expect("GFM code position");
            let raw = &source[pos.start.offset..];
            if pos.start.column == 1 && !raw.contains('\r')
                && let Some((opening, body)) = raw.split_once('\n')
                && let Some(marker @ (b'`' | b'~')) = opening.bytes().next()
            {
                let count = opening.bytes().take_while(|&c| c == marker).count();
                // Reject a possibly closed block, including one at EOF. Checking
                // every body line here happens only when acquiring a checkpoint.
                if count >= 3 && !body.lines().any(|line| line.trim_start().starts_with(&opening[..count])) {
                    *fence = Some(opening[..count].to_owned());
                }
            }
        }
        if checkpoint.is_some()
            && let Some(children) = ast.children()
        {
            for pair in children.windows(2) {
                let (prev, next) = (&pair[0], &pair[1]);
                if is_closed_checkpoint_prev(prev)
                    && let (Some(prev_pos), Some(next_pos)) = (prev.position(), next.position())
                {
                    let cut = next_pos.start.offset;
                    if cut > 0
                        && cut < source.len()
                        && prev_pos.end.offset + 2 <= cut
                        && ends_with_blank_line(&source[..cut])
                    {
                        candidate_cuts.push(cut);
                    }
                }
            }
        }
        code_ranges(&ast, &mut code);
    } else if checkpoint.is_some() {
        candidate_cuts = collect_plain_blank_cuts(source);
    }

    let mut cut_idx = 0usize;
    let mut best_checkpoint: Option<(usize, usize)> = None;
    let mut unclosed_math_seen = false;
    let mut code = code.into_iter().peekable();
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    while cursor < source.len() {
        while cut_idx < candidate_cuts.len() && candidate_cuts[cut_idx] < cursor {
            cut_idx += 1;
        }
        if !unclosed_math_seen
            && cut_idx < candidate_cuts.len()
            && candidate_cuts[cut_idx] == cursor
        {
            best_checkpoint = Some((cursor, result.len()));
            cut_idx += 1;
        }
        if let Some(range) = code.peek().filter(|range| range.start == cursor) {
            result.push_str(&source[range.clone()]);
            cursor = range.end;
            code.next();
            continue;
        }
        if let Some((end, body, display)) = formula_at(source, cursor)
            .filter(|(end, _, _)| code.peek().is_none_or(|range| range.start >= *end))
        {
            let start = result.len();
            if display {
                let line_head = result
                    .rsplit_once('\n')
                    .map_or(result.as_str(), |(_, tail)| tail)
                    .to_owned();
                let (quote_prefix, quote_depth) = blockquote_prefix(&line_head);
                let only_prefix = line_head[quote_prefix.len()..]
                    .trim_matches([' ', '\t'])
                    .is_empty();
                let clean_body = if quote_depth > 0 && body.contains('\n') {
                    let mut lines = body.split('\n');
                    let mut out = String::from(
                        lines.next().unwrap_or_default().trim_end_matches('\r'),
                    );
                    for line in lines {
                        out.push('\n');
                        out.push_str(strip_quote_prefix(
                            line.trim_end_matches('\r'),
                            quote_depth,
                        ));
                    }
                    out
                } else {
                    body
                };
                let trimmed = clean_body.trim();
                if trimmed.is_empty() {
                    let ch = source[cursor..]
                        .chars()
                        .next()
                        .expect("cursor is inside source");
                    result.push(ch);
                    cursor += ch.len_utf8();
                    continue;
                }
                let continuation = if quote_depth > 0 {
                    if only_prefix {
                        if line_head.ends_with([' ', '\t']) {
                            line_head.clone()
                        } else {
                            format!("{line_head} ")
                        }
                    } else if quote_prefix.ends_with([' ', '\t']) {
                        quote_prefix.to_owned()
                    } else {
                        format!("{quote_prefix} ")
                    }
                } else if only_prefix {
                    line_head.clone()
                } else {
                    String::new()
                };
                // markdown-rs only emits flow math when fences occupy separate lines,
                // and preserving container prefixes keeps display math inside callouts/quotes.
                if quote_depth > 0 {
                    if !only_prefix {
                        result.push('\n');
                        result.push_str(&continuation);
                    } else if !line_head.ends_with([' ', '\t']) {
                        result.push(' ');
                    }
                } else if !result.is_empty() && !result.ends_with('\n') && !only_prefix {
                    result.push('\n');
                }
                result.push_str("$$\n");
                for line in trimmed.split('\n') {
                    if quote_depth > 0 && line.is_empty() {
                        result.push_str(continuation.trim_end_matches([' ', '\t']));
                    } else {
                        result.push_str(&continuation);
                    }
                    result.push_str(line);
                    result.push('\n');
                }
                result.push_str(&continuation);
                result.push_str("$$");
                if end < source.len() && !source[end..].starts_with(['\r', '\n']) {
                    result.push('\n');
                    result.push_str(&continuation);
                }
            } else {
                result.push('$');
                result.push_str(&body);
                result.push('$');
            }
            if let Some(map) = offsets.as_deref_mut() {
                map.record(start..result.len(), cursor..end);
            }
            cursor = end;
        } else {
            if !unclosed_math_seen && starts_unclosed_math_delimiter(source, cursor) {
                unclosed_math_seen = true;
            }
            let ch = source[cursor..]
                .chars()
                .next()
                .expect("cursor is inside source");
            result.push(ch);
            cursor += ch.len_utf8();
        }
    }
    if let Some(slot) = checkpoint {
        *slot = best_checkpoint;
    }
    Cow::Owned(result)
}

fn escaped(source: &str, index: usize) -> bool {
    source[..index]
        .bytes()
        .rev()
        .take_while(|byte| *byte == b'\\')
        .count()
        % 2
        == 1
}

pub(crate) fn parse_markdown(
    source: &str,
    extensions: Arc<MarkdownExtensions>,
) -> Result<Vec<BlockNode>, SharedString> {
    let normalized = normalize_math_cow(source);
    gpui_kit::base::text::editor_host::parse_markdown(normalized.as_ref(), extensions)
}

#[cfg(test)]
mod tests {
    use super::normalize_math;

    #[test]
    fn normalize_math_preserves_blockquote_and_callout_prefixes() {
        let quoted = "> [!NOTE]+ Title\n> $$\n> \\alpha = \\frac{n}{s \\cdot m}\n> $$\n> after";
        assert_eq!(normalize_math(quoted), quoted);

        let single = "> [!NOTE]\n> $$a + b$$\n> tail";
        assert_eq!(
            normalize_math(single),
            "> [!NOTE]\n> $$\n> a + b\n> $$\n> tail"
        );

        let nested = "> > \\[x = 1\\]\n> > tail";
        assert_eq!(
            normalize_math(nested),
            "> > $$\n> > x = 1\n> > $$\n> > tail"
        );

        let gt_inside = "> $$\n> x > 0\n> > 1\n> $$";
        assert_eq!(normalize_math(gt_inside), gt_inside);

        let empty_quoted = "> $$\n> $$";
        assert_eq!(normalize_math(empty_quoted), empty_quoted);

        let list_indented = "- item\n  $$a + b$$";
        assert_eq!(normalize_math(list_indented), "- item\n  $$\n  a + b\n  $$");
    }

    #[test]
    fn streaming_math_checkpoint_matches_full_normalization_across_all_prefixes_and_tail_updates() {
        let doc = concat!(
            "# 推导\n\n",
            "引入 `alpha` 和行内公式 \\(x^2 + y^2 = 1\\) 进行分析。\n\n",
            "\\[\n\\mathcal{L}(x, \\lambda) = f(x) + \\lambda g(x)\n\\]\n\n",
            "```tex\n\\[literal code not math\\]\n```\n\n",
            "> [!NOTE]\n> $$a + b$$\n> 注释完成。\n\n",
            "最后一段包含 **正在流式输出的粗体中文和公式 \\(z = 0\\)** 与结尾。\n",
        );

        let mut sm = super::StreamingMath::default();
        let mut prev = 0;
        for (idx, ch) in doc.char_indices() {
            let next = idx + ch.len_utf8();
            sm.push_str(&doc[prev..next]);
            prev = next;
            assert_eq!(
                sm.normalized().as_ref(),
                normalize_math(&doc[..next]).as_str(),
                "mismatch at byte {next}"
            );
        }

        // Verify `update()` preserves the stable prefix checkpoint even when synthetic
        // closing markers (`**`) move forward word-by-word on the trailing paragraph.
        let bold_start = doc.rfind("**正在").unwrap();
        let bold_end = doc.rfind("** 与结尾").unwrap();
        let mut sm2 = super::StreamingMath::from(doc[..bold_start + 2].to_owned());
        let _ = sm2.normalized();
        let initial_stable = sm2.projection.borrow().stable_raw;
        assert!(initial_stable > 0 && initial_stable <= bold_start);
        for (rel, ch) in doc[bold_start + 2..bold_end].char_indices() {
            let end = bold_start + 2 + rel + ch.len_utf8();
            let synthetic = format!("{}**", &doc[..end]);
            sm2.update(&synthetic);
            assert!(sm2.projection.borrow().stable_raw >= initial_stable);
            assert_eq!(sm2.normalized().as_ref(), normalize_math(&synthetic).as_str());
        }
        sm2.update(doc);
        assert_eq!(sm2.normalized().as_ref(), normalize_math(doc).as_str());
    }
}
