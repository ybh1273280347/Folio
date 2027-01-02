//! Card note domain model: paper presets, frontmatter metadata, length measurement, and formatting.

use crate::i18n::cards as copy;
use chrono::{Datelike, Local, NaiveDateTime, TimeZone};
use folio_properties::{FrontMatterValue, yaml};
use gpui_kit::App;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Read-only resolver injected by `Workspace` so Markdown embeds and Canvas nodes can
/// read live `.card.md` content (open `DocumentBuffer` first, disk fallback) without
/// coupling domain modules back to `workspace`.
pub type CardContentResolver = Arc<dyn Fn(&str, &App) -> Option<CardDocument> + Send + Sync>;

/// Soft character guideline for cards (and hard cap when converting `.md` -> `.card.md`).
pub const CARD_CHAR_LIMIT: usize = 280;
/// Lightweight character-equivalent weight for an embedded image in a card.
pub const CARD_IMAGE_WEIGHT: usize = 12;
/// Lightweight character-equivalent weight for a display math block (`$$...$$`).
pub const CARD_BLOCK_MATH_WEIGHT: usize = 16;
/// Lightweight character-equivalent weight for an inline math expression (`$...$`).
pub const CARD_INLINE_MATH_WEIGHT: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CardColor {
    #[default]
    Sand,
    Wheat,
    Sage,
    Mist,
    Lavender,
    Blush,
}

#[derive(Clone, Copy, Debug)]
pub struct CardPaperPalette {
    pub bg: u32,
    pub border: u32,
    pub dot: u32,
    pub text: u32,
    pub muted: u32,
}

impl CardColor {
    pub const ALL: [Self; 6] = [
        Self::Sand,
        Self::Wheat,
        Self::Sage,
        Self::Mist,
        Self::Lavender,
        Self::Blush,
    ];

    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Sand => "sand",
            Self::Wheat => "wheat",
            Self::Sage => "sage",
            Self::Mist => "mist",
            Self::Lavender => "lavender",
            Self::Blush => "blush",
        }
    }

    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sand" | "cream" | "default" | "linen" => Some(Self::Sand),
            "wheat" | "yellow" | "warm" | "amber" => Some(Self::Wheat),
            "sage" | "green" | "mint" => Some(Self::Sage),
            "mist" | "blue" | "sky" | "slate" => Some(Self::Mist),
            "lavender" | "purple" | "lilac" => Some(Self::Lavender),
            "blush" | "pink" | "rose" | "peach" => Some(Self::Blush),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sand => copy::COLOR_SAND.get(),
            Self::Wheat => copy::COLOR_WHEAT.get(),
            Self::Sage => copy::COLOR_SAGE.get(),
            Self::Mist => copy::COLOR_MIST.get(),
            Self::Lavender => copy::COLOR_LAVENDER.get(),
            Self::Blush => copy::COLOR_BLUSH.get(),
        }
    }

    /// Low-saturation paper surface colors tuned for both light and dark workspaces.
    pub const fn paper(self, dark: bool) -> CardPaperPalette {
        if dark {
            match self {
                Self::Sand => CardPaperPalette {
                    bg: 0x282724,
                    border: 0x3A3833,
                    dot: 0xA8A095,
                    text: 0xECE8E1,
                    muted: 0x9C958B,
                },
                Self::Wheat => CardPaperPalette {
                    bg: 0x2F2B21,
                    border: 0x453E2C,
                    dot: 0xD1B46E,
                    text: 0xF0EADC,
                    muted: 0xACA084,
                },
                Self::Sage => CardPaperPalette {
                    bg: 0x232B24,
                    border: 0x344236,
                    dot: 0x86A982,
                    text: 0xE7EFE7,
                    muted: 0x93A693,
                },
                Self::Mist => CardPaperPalette {
                    bg: 0x222931,
                    border: 0x333F4C,
                    dot: 0x829EB9,
                    text: 0xE7EDF3,
                    muted: 0x8FA1B3,
                },
                Self::Lavender => CardPaperPalette {
                    bg: 0x2A2632,
                    border: 0x3E374B,
                    dot: 0xA28FC0,
                    text: 0xECE8F3,
                    muted: 0xA196B3,
                },
                Self::Blush => CardPaperPalette {
                    bg: 0x2F2626,
                    border: 0x463737,
                    dot: 0xBE948C,
                    text: 0xF2E9E7,
                    muted: 0xAD9692,
                },
            }
        } else {
            match self {
                Self::Sand => CardPaperPalette {
                    bg: 0xF4F1EB,
                    border: 0xE6E0D6,
                    dot: 0xCFC6B7,
                    text: 0x2A2723,
                    muted: 0x7A736A,
                },
                Self::Wheat => CardPaperPalette {
                    bg: 0xF7F0DB,
                    border: 0xEAE0C0,
                    dot: 0xDFC47B,
                    text: 0x2D271B,
                    muted: 0x81755A,
                },
                Self::Sage => CardPaperPalette {
                    bg: 0xEBF1EA,
                    border: 0xD7E3D5,
                    dot: 0x97B593,
                    text: 0x222B22,
                    muted: 0x677867,
                },
                Self::Mist => CardPaperPalette {
                    bg: 0xECF0F5,
                    border: 0xD8E1EB,
                    dot: 0x96ADC5,
                    text: 0x222A33,
                    muted: 0x687788,
                },
                Self::Lavender => CardPaperPalette {
                    bg: 0xEFEBF5,
                    border: 0xDFD7EC,
                    dot: 0xB09ECC,
                    text: 0x282332,
                    muted: 0x756C86,
                },
                Self::Blush => CardPaperPalette {
                    bg: 0xF4ECEA,
                    border: 0xE6D7D3,
                    dot: 0xCCA197,
                    text: 0x302422,
                    muted: 0x856E69,
                },
            }
        }
    }
}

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

#[derive(Clone, Debug)]
pub struct CardDocument {
    pub rel_path: String,
    pub body: String,
    pub color: CardColor,
    #[cfg_attr(not(test), allow(dead_code))]
    pub created_at: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub updated_at: Option<String>,
    /// Effective display & sort timestamp: prefers `updated_at` (refreshed on edit),
    /// then `created_at`, then file mtime.
    pub sort_timestamp: i64,
    /// Card-local topics (`topics:` in YAML + inline `#topic`), decoupled from global file `tags:`.
    pub topics: Vec<String>,
    pub metrics: CardLengthMetrics,
    pub dirty: bool,
}

/// Split comma/semicolon/whitespace-separated topic input and append deduplicated entries.
pub fn push_topics_from_input(topics: &mut Vec<String>, raw: &str) -> bool {
    let mut added = false;
    for part in raw.split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | ';' | '；')) {
        let cleaned = part.trim().trim_start_matches('#').trim();
        if cleaned.is_empty() {
            continue;
        }
        if !topics.iter().any(|t| t.eq_ignore_ascii_case(cleaned)) {
            topics.push(cleaned.to_owned());
            added = true;
        }
    }
    added
}

/// Split optional YAML frontmatter from raw Markdown, returning `(yaml_content, body)`.
pub fn split_card_frontmatter(raw: &str) -> (Option<&str>, &str) {
    let trimmed_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    match markdown_editor::split_frontmatter(trimmed_bom) {
        Some(parts) => (Some(parts.yaml), parts.body),
        None => (None, trimmed_bom),
    }
}

/// Extract inline `#tag` markers from card body (skips headings, URLs, and fenced code).
pub fn extract_inline_hashtags(body: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut seen = BTreeSet::new();
    let mut in_fence = false;

    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let chars: Vec<(usize, char)> = raw_line.char_indices().collect();
        let mut idx = 0usize;
        while idx < chars.len() {
            let (_, ch) = chars[idx];
            if ch == '#' {
                let prev_ok = idx == 0
                    || chars[idx - 1].1.is_whitespace()
                    || matches!(chars[idx - 1].1, '(' | '[' | ',' | '，' | '、' | '；' | ';');
                if prev_ok && idx + 1 < chars.len() {
                    let next_ch = chars[idx + 1].1;
                    if !next_ch.is_whitespace() && next_ch != '#' {
                        let start = chars[idx + 1].0;
                        let mut end_idx = idx + 1;
                        while end_idx < chars.len() {
                            let c = chars[end_idx].1;
                            if c.is_whitespace()
                                || matches!(
                                    c,
                                    '#' | ',' | '，' | '.' | '。' | ';' | '；' | ':' | '：'
                                        | '!' | '！' | '?' | '？' | ')' | '）' | ']' | '】'
                                        | '"' | '\'' | '`' | '、'
                                )
                            {
                                break;
                            }
                            end_idx += 1;
                        }
                        let end = if end_idx < chars.len() {
                            chars[end_idx].0
                        } else {
                            raw_line.len()
                        };
                        let candidate = raw_line[start..end].trim();
                        if !candidate.is_empty() && !candidate.chars().all(|c| c.is_ascii_digit()) {
                            let key = candidate.to_ascii_lowercase();
                            if seen.insert(key) {
                                tags.push(candidate.to_owned());
                            }
                        }
                        idx = end_idx;
                        continue;
                    }
                }
            }
            idx += 1;
        }
    }
    tags
}

/// Parse a `.card.md` document. Reads card-local `topics:` (and inline `#topics`),
/// keeping global workspace file `tags:` completely decoupled.
pub fn parse_card_document(
    rel_path: String,
    raw: String,
    fallback_mtime: i64,
    dirty: bool,
) -> CardDocument {
    let (yaml_opt, body_slice) = split_card_frontmatter(&raw);
    let body = body_slice.trim_start_matches(['\r', '\n']).to_owned();
    let mut color = CardColor::default();
    let mut created_at: Option<String> = None;
    let mut updated_at: Option<String> = None;
    let mut merged_topics: Vec<String> = Vec::new();
    let mut seen_topics: BTreeSet<String> = BTreeSet::new();

    let mut push_topic = |topic: String| {
        let trimmed = topic.trim().trim_start_matches('#').trim();
        if !trimmed.is_empty() && seen_topics.insert(trimmed.to_ascii_lowercase()) {
            merged_topics.push(trimmed.to_owned());
        }
    };

    if let Some(yaml_text) = yaml_opt {
        for entry in yaml::parse_entries(yaml_text) {
            let key = entry.key.trim().to_ascii_lowercase();
            match key.as_str() {
                "color" | "card_color" => {
                    if let FrontMatterValue::Text(val) = entry.value {
                        if let Some(parsed) = CardColor::from_key(&val) {
                            color = parsed;
                        }
                    }
                }
                "created" | "created_at" | "date" => {
                    if let FrontMatterValue::Text(val) = entry.value {
                        let trimmed = val.trim();
                        if !trimmed.is_empty() && created_at.is_none() {
                            created_at = Some(trimmed.to_owned());
                        }
                    }
                }
                "updated" | "updated_at" | "modified" => {
                    if let FrontMatterValue::Text(val) = entry.value {
                        let trimmed = val.trim();
                        if !trimmed.is_empty() && updated_at.is_none() {
                            updated_at = Some(trimmed.to_owned());
                        }
                    }
                }
                "topics" | "topic" => match entry.value {
                    FrontMatterValue::List(items) => {
                        for item in items.iter() {
                            push_topic(item.clone());
                        }
                    }
                    FrontMatterValue::Text(val) => {
                        for part in val.split([',', '，']) {
                            push_topic(part.to_owned());
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    for topic in extract_inline_hashtags(&body) {
        push_topic(topic);
    }

    let sort_timestamp = if dirty {
        Local::now().timestamp()
    } else {
        updated_at
            .as_deref()
            .and_then(parse_iso_timestamp)
            .or_else(|| created_at.as_deref().and_then(parse_iso_timestamp))
            .unwrap_or(fallback_mtime)
    };
    let metrics = measure_card_length(&raw);

    CardDocument {
        rel_path,
        body,
        color,
        created_at,
        updated_at,
        sort_timestamp,
        topics: merged_topics,
        metrics,
        dirty,
    }
}

pub fn parse_iso_timestamp(raw: &str) -> Option<i64> {
    let trimmed = raw.trim().trim_matches(['"', '\'']);
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.timestamp());
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            if let Some(local) = Local.from_local_datetime(&naive).earliest() {
                return Some(local.timestamp());
            }
        }
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        if let Some(naive) = date.and_hms_opt(0, 0, 0) {
            if let Some(local) = Local.from_local_datetime(&naive).earliest() {
                return Some(local.timestamp());
            }
        }
    }
    None
}

/// Build full Markdown source for a newly created `.card.md` note.
pub fn build_new_card_source(
    body: &str,
    color: CardColor,
    topics: &[String],
    created_iso: &str,
) -> String {
    let mut frontmatter = format!("---\ncreated: {created_iso}\ncolor: {}\n", color.as_key());
    let mut all_topics = Vec::new();
    let mut seen = BTreeSet::new();
    for topic in topics
        .iter()
        .cloned()
        .chain(extract_inline_hashtags(body))
    {
        let cleaned = topic.trim().trim_start_matches('#').trim().to_owned();
        if !cleaned.is_empty() && seen.insert(cleaned.to_ascii_lowercase()) {
            all_topics.push(cleaned);
        }
    }
    if !all_topics.is_empty() {
        let formatted: Vec<String> = all_topics.iter().map(|t| yaml_inline_scalar(t)).collect();
        frontmatter.push_str(&format!("topics: [{}]\n", formatted.join(", ")));
    }
    frontmatter.push_str("---\n\n");
    frontmatter.push_str(body.trim_end());
    frontmatter.push('\n');
    frontmatter
}

fn yaml_inline_scalar(s: &str) -> String {
    if s.chars()
        .any(|c| matches!(c, ':' | '#' | '[' | ']' | '{' | '}' | ',' | '"' | '\''))
        || s.contains(' ')
    {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.to_owned()
    }
}

/// Update an existing card's body and/or color/topics while preserving other YAML frontmatter keys
/// (including any global workspace `tags:` the user may have assigned separately).
pub fn update_card_source(
    existing_raw: &str,
    new_body: Option<&str>,
    new_color: Option<CardColor>,
    new_topics: Option<&[String]>,
) -> String {
    let has_bom = existing_raw.starts_with('\u{feff}');
    let stripped = existing_raw.strip_prefix('\u{feff}').unwrap_or(existing_raw);
    let eol = yaml::yaml_line_ending(stripped);

    let (mut yaml_body, old_body, had_fm) = match markdown_editor::split_frontmatter(stripped) {
        Some(parts) => (parts.yaml.to_owned(), parts.body.to_owned(), true),
        None => (String::new(), stripped.to_owned(), false),
    };

    if let Some(color) = new_color {
        if has_yaml_key(&yaml_body, "color") {
            yaml_body = yaml::set_text_value_in_yaml(&yaml_body, "color", color.as_key());
        } else {
            if !yaml_body.is_empty() && !yaml_body.ends_with('\n') {
                yaml_body.push_str(eol);
            }
            yaml_body.push_str(&format!("color: {}{eol}", color.as_key()));
        }
    }

    if let Some(topics) = new_topics {
        if topics.is_empty() {
            if has_yaml_key(&yaml_body, "topics") {
                yaml_body = yaml::remove_key_in_yaml(&yaml_body, "topics");
            }
        } else if has_yaml_key(&yaml_body, "topics") {
            yaml_body = yaml::set_list_in_yaml(&yaml_body, "topics", topics);
        } else {
            let formatted: Vec<String> = topics.iter().map(|t| yaml_inline_scalar(t)).collect();
            if !yaml_body.is_empty() && !yaml_body.ends_with('\n') {
                yaml_body.push_str(eol);
            }
            yaml_body.push_str(&format!("topics: [{}]{eol}", formatted.join(", ")));
        }
    }

    if new_body.is_some() || new_color.is_some() || new_topics.is_some() {
        let now_iso = current_iso_timestamp();
        if has_yaml_key(&yaml_body, "updated") {
            yaml_body = yaml::set_text_value_in_yaml(&yaml_body, "updated", &now_iso);
        } else {
            if !yaml_body.is_empty() && !yaml_body.ends_with('\n') {
                yaml_body.push_str(eol);
            }
            yaml_body.push_str(&format!("updated: {now_iso}{eol}"));
        }
    }

    let final_body = match new_body {
        Some(body) => body.trim_end().to_owned(),
        None => old_body.trim_start_matches(['\r', '\n']).trim_end().to_owned(),
    };

    let mut out = String::new();
    if has_bom {
        out.push('\u{feff}');
    }
    if had_fm || !yaml_body.trim().is_empty() {
        out.push_str("---");
        out.push_str(eol);
        out.push_str(yaml_body.trim_end_matches(['\r', '\n']));
        out.push_str(eol);
        out.push_str("---");
        out.push_str(eol);
        out.push_str(eol);
    }
    out.push_str(&final_body);
    out.push_str(eol);
    out
}

fn has_yaml_key(yaml_text: &str, key: &str) -> bool {
    yaml::parse_entries(yaml_text)
        .iter()
        .any(|entry| entry.key.eq_ignore_ascii_case(key))
}

/// Format a compact, low-noise timestamp matching the sticky note footer aesthetic.
pub fn format_card_time(timestamp: i64) -> String {
    let now = Local::now();
    let Some(dt) = Local.timestamp_opt(timestamp, 0).single() else {
        return String::new();
    };
    let delta = now.timestamp() - dt.timestamp();
    if (0..180).contains(&delta) {
        return copy::time_just_now().to_owned();
    }
    let today = now.date_naive();
    let card_date = dt.date_naive();
    if card_date == today {
        return copy::time_today().to_owned();
    }
    if let Some(yesterday) = today.pred_opt() {
        if card_date == yesterday {
            return copy::time_yesterday().to_owned();
        }
    }
    match crate::i18n::locale() {
        crate::i18n::Locale::ZhCn => {
            if card_date.year() == today.year() {
                format!("{} 月 {} 日", card_date.month(), card_date.day())
            } else {
                format!("{} 年 {} 月 {} 日", card_date.year(), card_date.month(), card_date.day())
            }
        }
        crate::i18n::Locale::En => {
            if card_date.year() == today.year() {
                dt.format("%b %-d").to_string()
            } else {
                dt.format("%b %-d, %Y").to_string()
            }
        }
    }
}

/// Generate a collision-friendly card filename stem using local timestamp (`YYYYMMDD-HHMMSS`).
pub fn generate_card_filename() -> String {
    let now = Local::now();
    format!("{}.card.md", now.format("%Y%m%d-%H%M%S"))
}

/// Current local ISO timestamp suitable for frontmatter `created`.
pub fn current_iso_timestamp() -> String {
    Local::now().format("%Y-%m-%dT%H:%M:%S").to_string()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_measurement_strips_frontmatter_and_markdown_syntax() {
        let src = "---\ncreated: 2027-01-01T22:28:00\ncolor: wheat\ntags: [Agent]\n---\n\n**优先复用**成熟的 [Agent Loop](https://example.com/very/long/path)。\n";
        let m = measure_card_length(src);
        assert_eq!(m.images, 0);
        assert_eq!(m.block_math, 0);
        assert_eq!(m.inline_math, 0);
        // "优先复用成熟的 Agent Loop。" = 18 chars
        assert_eq!(m.visible_chars, "优先复用成熟的 Agent Loop。".chars().count());
        assert_eq!(m.effective_chars, m.visible_chars);
        assert!(!m.exceeds_limit());
    }

    #[test]
    fn length_measurement_weights_images_and_math_lightly() {
        let src = "数学随记\n\n$$\n\\chi(G) \\ge \\omega(G)\n$$\n\n见 $E=mc^2$ 与 ![diagram](assets/very/long/diagram.png)";
        let m = measure_card_length(src);
        assert_eq!(m.block_math, 1);
        assert_eq!(m.inline_math, 1);
        assert_eq!(m.images, 1);
        assert_eq!(
            m.effective_chars,
            m.visible_chars + CARD_BLOCK_MATH_WEIGHT + CARD_INLINE_MATH_WEIGHT + CARD_IMAGE_WEIGHT
        );
        assert!(!m.exceeds_limit());
    }

    #[test]
    fn length_measurement_flags_over_limit_documents() {
        let long_body = "思".repeat(CARD_CHAR_LIMIT + 5);
        let m = measure_card_length(&long_body);
        assert!(m.exceeds_limit());
        assert_eq!(m.effective_chars, CARD_CHAR_LIMIT + 5);
    }

    #[test]
    fn build_parse_and_update_card_round_trip_decoupled_from_global_tags() {
        let src = build_new_card_source(
            "关于笔记的意义\n\n笔记应该是建立理解的过程。\n\n#学习方法",
            CardColor::Wheat,
            &["笔记".to_owned()],
            "2027-01-01T22:28:00",
        );
        assert!(src.contains("topics:"));
        assert!(!src.contains("tags:"));
        let doc = parse_card_document("Cards/20270101.card.md".into(), src.clone(), 0, false);
        assert_eq!(doc.color, CardColor::Wheat);
        assert_eq!(doc.created_at.as_deref(), Some("2027-01-01T22:28:00"));
        assert!(doc.topics.contains(&"笔记".to_owned()));
        assert!(doc.topics.contains(&"学习方法".to_owned()));

        // Existing global `tags:` in YAML must remain untouched and separate from card `topics:`.
        let with_global_tag = src.replace("color: wheat\n", "color: wheat\ntags: [正式归档]\n");
        let parsed_with_global =
            parse_card_document("Cards/20270101.card.md".into(), with_global_tag.clone(), 0, false);
        assert!(!parsed_with_global.topics.contains(&"正式归档".to_owned()));

        let updated = update_card_source(
            &with_global_tag,
            Some("新内容"),
            Some(CardColor::Sage),
            Some(&["新话题".to_owned()]),
        );
        assert!(updated.contains("tags: [正式归档]"));
        let doc2 = parse_card_document("Cards/20270101.card.md".into(), updated, 0, false);
        assert_eq!(doc2.color, CardColor::Sage);
        assert_eq!(doc2.created_at.as_deref(), Some("2027-01-01T22:28:00"));
        assert!(doc2.updated_at.is_some());
        assert_eq!(
            doc2.sort_timestamp,
            parse_iso_timestamp(doc2.updated_at.as_deref().unwrap()).unwrap()
        );
        assert_eq!(doc2.topics, vec!["新话题".to_owned()]);
        assert_eq!(doc2.body.trim(), "新内容");
    }

    #[test]
    fn inline_hashtags_skip_headings_and_code_fences() {
        let body = "# 标题不是标签\n\n正文 #Agent #架构，忽略 #123\n```rust\n// #not_a_tag\n```\n";
        let tags = extract_inline_hashtags(body);
        assert_eq!(tags, vec!["Agent".to_owned(), "架构".to_owned()]);
    }

    #[test]
    fn push_topics_splits_commas_semicolons_and_spaces_with_dedup() {
        let mut topics = Vec::new();
        assert!(push_topics_from_input(&mut topics, "#Agent 架构, 笔记；agent"));
        assert_eq!(
            topics,
            vec!["Agent".to_owned(), "架构".to_owned(), "笔记".to_owned()]
        );
    }
}
