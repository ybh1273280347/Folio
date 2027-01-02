//! Visible Markdown length and plain text previews for cards.
use super::split_card_frontmatter;

/// Soft character guideline for cards (and hard cap when converting `.md` -> `.card.md`).
pub const CARD_CHAR_LIMIT: usize = 280;
/// Lightweight character-equivalent weight for an embedded image in a card.
pub const CARD_IMAGE_WEIGHT: usize = 12;
/// Lightweight character-equivalent weight for a display math block (`$$...$$`).
pub const CARD_BLOCK_MATH_WEIGHT: usize = 16;
/// Lightweight character-equivalent weight for an inline math expression (`$...$`).
pub const CARD_INLINE_MATH_WEIGHT: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CardLengthMetrics {
    pub visible_chars: usize,
    pub images: usize,
    pub block_math: usize,
    pub inline_math: usize,
    pub effective_chars: usize,
}

impl CardLengthMetrics {
    pub const fn exceeds_limit(self) -> bool {
        self.effective_chars > CARD_CHAR_LIMIT
    }
}

/// Measure card length from raw Markdown (automatically strips YAML frontmatter).
///
/// Counts visible characters after stripping Markdown syntax punctuation and link URLs,
/// while applying lightweight fixed weights for images and math formulas so math/media
/// does not punish cards by raw LaTeX/path byte length.
pub fn measure_card_length(markdown_source: &str) -> CardLengthMetrics {
    let (_, body) = split_card_frontmatter(markdown_source);
    let mut visible_chars = 0usize;
    let mut images = 0usize;
    let mut block_math = 0usize;
    let mut inline_math = 0usize;

    let mut in_code_fence = false;
    let mut in_display_math = false;
    let mut prev_was_space = true;

    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            count_plain_chars(trimmed, &mut visible_chars, &mut prev_was_space);
            continue;
        }
        if in_display_math {
            if trimmed.ends_with("$$") {
                in_display_math = false;
            }
            continue;
        }
        if trimmed == "$$" {
            block_math += 1;
            in_display_math = true;
            continue;
        }
        if trimmed.starts_with("$$") && trimmed.ends_with("$$") && trimmed.len() >= 4 {
            block_math += 1;
            continue;
        }
        if trimmed.starts_with("$$") {
            block_math += 1;
            in_display_math = true;
            continue;
        }

        let content = strip_block_prefix(trimmed);
        if content.is_empty() {
            continue;
        }
        scan_inline_markdown(
            content,
            &mut visible_chars,
            &mut images,
            &mut block_math,
            &mut inline_math,
            &mut prev_was_space,
        );
    }

    let effective_chars = visible_chars
        + images * CARD_IMAGE_WEIGHT
        + block_math * CARD_BLOCK_MATH_WEIGHT
        + inline_math * CARD_INLINE_MATH_WEIGHT;

    CardLengthMetrics {
        visible_chars,
        images,
        block_math,
        inline_math,
        effective_chars,
    }
}

fn strip_block_prefix(mut line: &str) -> &str {
    loop {
        if let Some(rest) = line.strip_prefix('>') {
            line = rest.trim_start();
            continue;
        }
        break;
    }
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
            line = rest.trim_start();
        }
    }
    if let Some(rest) = line
        .strip_prefix("- [ ] ")
        .or_else(|| line.strip_prefix("- [x] "))
        .or_else(|| line.strip_prefix("- [X] "))
        .or_else(|| line.strip_prefix("* [ ] "))
        .or_else(|| line.strip_prefix("* [x] "))
        .or_else(|| line.strip_prefix("* [X] "))
        .or_else(|| line.strip_prefix("- "))
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
    {
        return rest.trim_start();
    }
    let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 {
        let after = &line[digits..];
        if let Some(rest) = after.strip_prefix(". ").or_else(|| after.strip_prefix(") ")) {
            return rest.trim_start();
        }
    }
    line
}

fn count_plain_chars(text: &str, visible: &mut usize, prev_was_space: &mut bool) {
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !*prev_was_space {
                *visible += 1;
                *prev_was_space = true;
            }
        } else {
            *visible += 1;
            *prev_was_space = false;
        }
    }
}

fn scan_inline_markdown(
    line: &str,
    visible: &mut usize,
    images: &mut usize,
    block_math: &mut usize,
    inline_math: &mut usize,
    prev_was_space: &mut bool,
) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        // Escaped punctuation
        if b == b'\\' && i + 1 < bytes.len() {
            i += 1;
            if let Some(ch) = line[i..].chars().next() {
                *visible += 1;
                *prev_was_space = false;
                i += ch.len_utf8();
            }
            continue;
        }
        // Display math inline `$$...$$`
        if b == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'$' {
            if let Some(rel_end) = line[i + 2..].find("$$") {
                *block_math += 1;
                i = i + 2 + rel_end + 2;
                continue;
            }
        }
        // Inline math `$...$`
        if b == b'$' {
            if let Some(rel_end) = find_unescaped_dollar(&line[i + 1..]) {
                if rel_end > 0 {
                    *inline_math += 1;
                    i = i + 1 + rel_end + 1;
                    continue;
                }
            }
        }
        // Image `![alt](url)`
        if b == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            if let Some((_, next_i)) = parse_bracket_link(&line[i + 1..]) {
                *images += 1;
                i += 1 + next_i;
                continue;
            }
        }
        // Link `[label](url)` -> count only visible `label`
        if b == b'[' {
            if let Some((label, next_i)) = parse_bracket_link(&line[i..]) {
                scan_inline_markdown(
                    label,
                    visible,
                    images,
                    block_math,
                    inline_math,
                    prev_was_space,
                );
                i += next_i;
                continue;
            }
        }
        // Formatting syntax punctuation
        if matches!(b, b'*' | b'_' | b'~' | b'`') {
            i += 1;
            continue;
        }
        if let Some(ch) = line[i..].chars().next() {
            if ch.is_whitespace() {
                if !*prev_was_space {
                    *visible += 1;
                    *prev_was_space = true;
                }
            } else {
                *visible += 1;
                *prev_was_space = false;
            }
            i += ch.len_utf8();
        } else {
            break;
        }
    }
}

fn find_unescaped_dollar(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'$' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Parse `[label](url)` at the start of `s`, returning `(label, total_bytes_consumed)`.
fn parse_bracket_link(s: &str) -> Option<(&str, usize)> {
    if !s.starts_with('[') {
        return None;
    }
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut close_bracket = None;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'[' {
            depth += 1;
        } else if bytes[i] == b']' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                close_bracket = Some(i);
                break;
            }
        }
        i += 1;
    }
    let close_bracket = close_bracket?;
    let after = &s[close_bracket + 1..];
    if !after.starts_with('(') {
        return None;
    }
    let abytes = after.as_bytes();
    let mut pdepth = 0usize;
    let mut close_paren = None;
    let mut j = 0usize;
    while j < abytes.len() {
        if abytes[j] == b'\\' {
            j += 2;
            continue;
        }
        if abytes[j] == b'(' {
            pdepth += 1;
        } else if abytes[j] == b')' {
            pdepth = pdepth.saturating_sub(1);
            if pdepth == 0 {
                close_paren = Some(j);
                break;
            }
        }
        j += 1;
    }
    let close_paren = close_paren?;
    Some((&s[1..close_bracket], close_bracket + 1 + close_paren + 1))
}

/// Extract a concise single-line preview title from a card body for completion menus
/// and pickers, falling back to the file stem when the body has no plain text.
pub fn card_preview_title(body: &str, fallback: &str) -> String {
    for raw_line in body.lines() {
        let cleaned = strip_block_prefix(raw_line.trim()).trim();
        if cleaned.is_empty() || cleaned.starts_with("$$") || cleaned.starts_with("```") {
            continue;
        }
        let plain = strip_inline_syntax_for_preview(cleaned);
        let trimmed = plain.trim();
        if !trimmed.is_empty() {
            let mut preview: String = trimmed.chars().take(42).collect();
            if trimmed.chars().count() > 42 {
                preview.push('…');
            }
            return preview;
        }
    }
    fallback.to_owned()
}

/// Convert card Markdown body into compact readable plain lines (for vector SVG/PDF export).
pub fn card_plain_lines(body: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut in_fence = false;
    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            if !trimmed.is_empty() {
                lines.push(trimmed.to_owned());
            }
            continue;
        }
        if trimmed.is_empty() || trimmed == "$$" {
            continue;
        }
        let content = strip_block_prefix(trimmed);
        let plain = strip_inline_syntax_for_preview(content);
        let plain = plain.trim();
        if !plain.is_empty() {
            lines.push(plain.to_owned());
        }
    }
    lines
}

fn strip_inline_syntax_for_preview(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            if let Some((alt, consumed)) = parse_bracket_link(&line[i + 1..]) {
                if !alt.trim().is_empty() {
                    out.push_str(alt.trim());
                }
                i += 1 + consumed;
                continue;
            }
        }
        if b == b'[' {
            if let Some((label, consumed)) = parse_bracket_link(&line[i..]) {
                out.push_str(&strip_inline_syntax_for_preview(label));
                i += consumed;
                continue;
            }
        }
        if matches!(b, b'*' | b'_' | b'~' | b'`') {
            i += 1;
            continue;
        }
        if let Some(ch) = line[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}
