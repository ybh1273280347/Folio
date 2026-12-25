//! `markdown::parse` output (`BlockNode`) into the editor model.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::SharedString;

use super::{
    document::{AtomData, BlockContent, EditorDocument},
    footnote::{self, FootnoteContext},
    inline::{InlineAtom, InlineText},
    kind::{BlockKindData, FoldSyntax},
    step::DetachedBlock,
    transaction::TransactionBuilder,
};
use gpui_kit::base::text::editor_host::parse_editable_markdown as parse_markdown;
use gpui_kit::base::text::{
    MarkdownExtensions,
    editor_host::{BlockNode, InlineNode, LinkMark, Paragraph, TextMark, TextScript},
};

/// Borrow the leading YAML block and its source boundaries without parsing its values.
pub struct FrontMatterSource<'a> {
    /// Opening fence and line ending, including any BOM.
    pub opening: &'a str,
    pub yaml: &'a str,
    /// Line ending between the editable YAML and the closing fence.
    pub yaml_ending: &'a str,
    /// Closing fence and blank lines before the body.
    pub closing: &'a str,
    pub body: &'a str,
}

pub fn split_frontmatter(source: &str) -> Option<FrontMatterSource<'_>> {
    let rest = source.strip_prefix('\u{feff}').unwrap_or(source);
    if !rest.starts_with("---") {
        return None;
    }
    let first_nl = rest.find('\n')?;
    let first_line_with_nl = &rest[..=first_nl];
    let first_line = first_line_with_nl
        .strip_suffix("\r\n")
        .or_else(|| first_line_with_nl.strip_suffix('\n'))
        .unwrap_or(first_line_with_nl);
    let opening = first_line.trim_end_matches([' ', '\t']);
    if opening != "---" {
        return None;
    }

    let opening_end = first_nl + 1;
    let mut cursor = opening_end;
    let mut closing_start = None;
    let mut closing_end = None;

    while cursor < rest.len() {
        let line_end = rest[cursor..]
            .find('\n')
            .map_or(rest.len(), |idx| cursor + idx + 1);
        let line = &rest[cursor..line_end];
        let trimmed = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .unwrap_or(line)
            .trim_end_matches([' ', '\t']);
        if trimmed == "---" || trimmed == "..." {
            closing_start = Some(cursor);
            closing_end = Some(line_end);
            break;
        }
        cursor = line_end;
    }

    let (close_start, mut block_end) = (closing_start?, closing_end?);
    let yaml_with_nl = &rest[opening_end..close_start];
    let yaml_body = yaml_with_nl
        .strip_suffix("\r\n")
        .or_else(|| yaml_with_nl.strip_suffix('\n'))
        .unwrap_or(yaml_with_nl);

    // Guard against treating two horizontal rules around normal prose as YAML.
    let has_non_comment_content = yaml_body.lines().any(|line| {
        let t = line.trim();
        !t.is_empty() && !t.starts_with('#')
    });
    let has_mapping_key = yaml_body.lines().any(|line| {
        let t = line.trim_start();
        if t.is_empty() || t.starts_with('#') || t.starts_with('-') {
            return false;
        }
        let bytes = t.as_bytes();
        let (mut in_s, mut in_d) = (false, false);
        for (i, &b) in bytes.iter().enumerate() {
            match b {
                b'\'' if !in_d => in_s = !in_s,
                b'"' if !in_s => in_d = !in_d,
                b':' if !in_s && !in_d => {
                    let next = bytes.get(i + 1).copied();
                    if (next.is_none() || matches!(next, Some(b' ' | b'\t')))
                        && !t[..i].trim().is_empty()
                    {
                        return true;
                    }
                }
                _ => {}
            }
        }
        false
    });
    if has_non_comment_content && !has_mapping_key {
        return None;
    }

    while block_end < rest.len() {
        let next_end = rest[block_end..]
            .find('\n')
            .map_or(rest.len(), |idx| block_end + idx + 1);
        if rest[block_end..next_end].trim().is_empty() {
            block_end = next_end;
        } else {
            break;
        }
    }

    let bom_len = source.len() - rest.len();
    Some(FrontMatterSource {
        opening: &source[..bom_len + opening_end],
        yaml: yaml_body,
        yaml_ending: &yaml_with_nl[yaml_body.len()..],
        closing: &rest[close_start..block_end],
        body: &rest[block_end..],
    })
}

pub(crate) fn parse_document(
    source: &str,
    extensions: Arc<MarkdownExtensions>,
) -> Result<(EditorDocument, super::source::SourceDocument), SharedString> {
    let raw = source;
    let mut ranges = super::source::ImportRanges::default();
    let frontmatter = split_frontmatter(source);
    let body_source = frontmatter.as_ref().map_or(source, |header| header.body);
    ranges.body = raw.len() - body_source.len();
    let normalized = super::math::normalize_with_fence(body_source, None, Some(&mut ranges.math));
    let source = normalized.as_ref();
    // Parse once on the already-normalized source and reuse the AST for both
    // block import and footer-trivia span inspection.
    let parsed = parse_markdown(source, extensions.clone())?;
    let footnotes = FootnoteContext::from_nodes(&parsed);
    let mut defs = Defs::new();
    collect_definitions(&parsed, &mut defs);
    let mut doc = EditorDocument::empty(extensions.clone());
    let root = doc.root;
    // Drop the placeholder paragraph of the empty document.
    doc.detach(root, 0);
    let mut attach_ix = 0;
    if let Some(header) = frontmatter {
        doc.attach(
            root,
            attach_ix,
            DetachedBlock::leaf(
                BlockKindData::FrontMatter {
                    opening: header.opening.into(),
                    yaml_ending: header.yaml_ending.into(),
                    closing: header.closing.into(),
                },
                BlockContent::Plain(header.yaml.to_owned()),
            ),
        );
        ranges.blocks.insert(doc.children(root)[0], 0..ranges.body);
        attach_ix += 1;
    }
    let blocks = import_markdown_with_defs_parsed(
        source,
        &parsed,
        extensions.clone(),
        &defs,
        Some(&footnotes),
        true,
        &mut ranges,
    )?;
    let exterior_start = parsed
        .last()
        .and_then(BlockNode::span)
        .map_or(0, |span| span.end);
    // Drop the full intermediate BlockNode tree before populating EditorDocument.
    let mut definitions = HashMap::new();
    for node in &parsed {
        if let BlockNode::Custom { node: custom, .. } = node
            && let Some(def) = footnote::definition_source(custom.as_text())
            && let Some(span) = node.span()
        {
            let pos = ranges.math.original(span.start..span.end);
            definitions.entry(def.identifier).or_insert(ranges.body + pos.start..ranges.body + pos.end);
        }
    }
    drop(parsed);
    for block in blocks {
        doc.attach(root, attach_ix, block);
        attach_ix += 1;
    }
    let mut footnote_blocks = Vec::new();
    for definition in &footnotes.definitions {
        let children = import_markdown_with_defs(
            &definition.body,
            extensions.clone(),
            &defs,
            Some(&footnotes),
            false,
        )?;
        let block = DetachedBlock::container(
            BlockKindData::Footnote {
                identifier: definition.identifier.clone(),
            },
            children,
        );
        if let Some(range) = definitions.remove(&definition.identifier) {
            ranges.blocks.insert(block.id, range);
        }
        footnote_blocks.push(block);
    }
    if !footnote_blocks.is_empty() {
        doc.attach(
            root,
            attach_ix,
            DetachedBlock::container(BlockKindData::FootnoteSection, footnote_blocks),
        );
        doc.has_footnotes = true;
    }
    doc.unreferenced_footnotes = footnotes.unreferenced.clone();
    // Same structural rules as after every transaction (empty list items
    // get a paragraph, an empty document gets one leaf). The steps of this
    // pass are not history.
    let mut tx = TransactionBuilder::new_full(&mut doc);
    tx.normalize()
        .map_err(|e| SharedString::from(format!("{e:?}")))?;
    drop(tx);
    doc.structure_dirty = true;
    doc.refresh_order();
    // Markdown parsers omit final blank paragraphs. Reconstruct that editable
    // boundary as real document nodes, never a mutable raw-source shadow.
    // Primary AST spans distinguish exterior footer trivia from line endings
    // owned by an unterminated code fence/body.
    let exterior = source.get(exterior_start..).unwrap_or_default();
    let trimmed_spaces = exterior.trim_end_matches([' ', '\t']);
    let stripped = trimmed_spaces.trim_end_matches(['\r', '\n']);
    let line_ends = &trimmed_spaces[stripped.len()..];
    let ending_count = if line_ends.contains('\n') {
        line_ends.bytes().filter(|b| *b == b'\n').count()
    } else {
        line_ends.len()
    };
    for _ in 0..ending_count.div_ceil(2) {
        let index = doc.children(root).len();
        doc.attach(
            root,
            index,
            DetachedBlock::leaf(
                BlockKindData::Paragraph,
                BlockContent::Inline(InlineText::default()),
            ),
        );
    }
    doc.refresh_order();

    // CommonMark ignores terminal paragraph spaces, but in a live editing
    // buffer they separate the next typed/dictated word. Restore that trivia
    // into the document, not a second mutable source buffer. Code retains its
    // exact own body and must not inherit trivia after its closing fence.
    let trimmed = source.trim_end_matches([' ', '\t']);
    let mut tail = &source[trimmed.len()..];
    let last = *doc.leaves().last().unwrap();
    if (matches!(doc.kind(last), Some(BlockKindData::Heading { .. }))
        || doc.index_in_parent(last).is_some_and(|(parent, _)| {
            matches!(doc.kind(parent), Some(BlockKindData::ListItem { .. }))
        }))
        && doc.inline(last).is_some_and(|inline| inline.is_empty())
    {
        // One space is the empty heading's structural marker separator.
        tail = tail.strip_prefix(' ').unwrap_or(tail);
    }
    if !tail.is_empty()
        && let Some(entry) = doc.get_mut(last)
        && let BlockContent::Inline(inline) = &mut entry.content
    {
        inline.push(InlineText::plain(tail, TextMark::default()));
    }
    doc.revision = 0;
    let mut spans = Vec::new();
    for &id in doc.children(root) {
        let ids = if matches!(doc.kind(id), Some(BlockKindData::FootnoteSection)) {
            doc.children(id)
        } else {
            std::slice::from_ref(&id)
        };
        for &block in ids {
            let mut range = ranges.blocks.remove(&block).unwrap_or(raw.len()..raw.len());
            if !matches!(doc.kind(block), Some(BlockKindData::FrontMatter { .. })) {
                range.end = range.start + raw[range.clone()].trim_end_matches(['\r', '\n']).len();
            }
            spans.push((block, range));
        }
    }
    spans.sort_by_key(|(_, range)| range.start);
    let mut end = 0;
    for (_, range) in &mut spans {
        range.start = range.start.max(end);
        range.end = range.end.max(range.start);
        end = range.end;
    }
    Ok((doc, super::source::SourceDocument::new(ropey::Rope::from_str(raw), spans)))
}

#[derive(Clone, Copy)]
enum DetailsTag {
    Open(bool),
    Close,
    SummaryOpen,
    SummaryClose,
}

// Only HTML nodes can contain delimiters. In particular, escaped text,
// fenced code and inline code do not become HTML nodes in markdown-rs.
fn details_tags(source: &str) -> Result<Vec<(usize, usize, DetailsTag)>, SharedString> {
    if !source.as_bytes().windows(b"<details".len()).any(|tag| tag.eq_ignore_ascii_case(b"<details")) {
        return Ok(Vec::new());
    }
    use ::markdown::mdast::Node;

    fn visit(node: &Node, ranges: &mut Vec<(usize, usize)>) {
        match node {
            Node::Html(_) => {
                if let Some(pos) = node.position() {
                    ranges.push((pos.start.offset, pos.end.offset));
                }
            }
            Node::Root(_) | Node::Blockquote(_) | Node::List(_) | Node::ListItem(_) => {
                if let Some(children) = node.children() {
                    for child in children {
                        visit(child, ranges);
                    }
                }
            }
            _ => {}
        }
    }

    fn has_open_attribute(attrs: &str) -> bool {
        let bytes = attrs.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() { i += 1; }
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' { i += 1; }
            if start == i { i += 1; continue; }
            if bytes[start..i].eq_ignore_ascii_case(b"open") { return true; }
            while i < bytes.len() && bytes[i].is_ascii_whitespace() { i += 1; }
            if i < bytes.len() && bytes[i] == b'=' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_whitespace() { i += 1; }
                if i < bytes.len() && (bytes[i] == b'\'' || bytes[i] == b'"') {
                    let quote = bytes[i];
                    i += 1;
                    while i < bytes.len() && bytes[i] != quote { i += 1; }
                    if i < bytes.len() { i += 1; }
                } else {
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() { i += 1; }
                }
            }
        }
        false
    }

    // An HTML flow node can swallow a fence opener and stop at a blank line.
    // Track fences across node boundaries before looking at HTML node ranges.
    let mut options = ::markdown::ParseOptions::gfm();
    options.constructs.math_text = true;
    options.constructs.math_flow = true;
    let ast = ::markdown::to_mdast(source, &options).map_err(|error| error.to_string())?;
    let mut ranges = Vec::new();
    visit(&ast, &mut ranges);
    let mut tags = Vec::new();
    let fenced = fenced_ranges(source);
    for (start, end) in ranges {
        let bytes = source.as_bytes();
        let mut i = start;
        let mut fence: Option<(u8, usize)> = None;
        let mut inline_ticks = 0;
        let mut comment = false;
        while i < end {
            if i == start || bytes[i - 1] == b'\n' {
                let line_end = source[i..end].find('\n').map_or(end, |n| i + n);
                let mut line = source[i..line_end].trim_start();
                while let Some(rest) = line.strip_prefix('>') {
                    line = rest.trim_start();
                }
                let marker = line.as_bytes().first().copied();
                if matches!(marker, Some(b'`' | b'~')) {
                    let ch = marker.unwrap();
                    let count = line.bytes().take_while(|b| *b == ch).count();
                    if count >= 3 {
                        if let Some((open, length)) = fence {
                            if ch == open && count >= length && line[count..].trim().is_empty() {
                                fence = None;
                            }
                        } else {
                            fence = Some((ch, count));
                        }
                        i = line_end;
                        continue;
                    }
                }
            }
            if fence.is_some() {
                i += 1;
                continue;
            }
            if comment {
                if bytes[i..end].starts_with(b"-->") {
                    comment = false;
                    i += 3;
                } else {
                    i += 1;
                }
                continue;
            }
            if bytes[i..end].starts_with(b"<!--") {
                comment = true;
                i += 4;
                continue;
            }
            if bytes[i] == b'`' {
                let count = bytes[i..end].iter().take_while(|b| **b == b'`').count();
                if inline_ticks == 0 { inline_ticks = count; }
                else if inline_ticks == count { inline_ticks = 0; }
                i += count;
                continue;
            }
            if bytes[i] != b'<' || inline_ticks != 0 {
                i += 1;
                continue;
            }
            if fenced.iter().any(|range| range.contains(&i)) {
                i += 1;
                continue;
            }
            let escaped = bytes[start..i].iter().rev().take_while(|b| **b == b'\\').count() % 2 == 1;
            if escaped {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            let closing = j < end && bytes[j] == b'/';
            if closing { j += 1; }
            let name_start = j;
            while j < end && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'-' | b':')) { j += 1; }
            if j == name_start { i += 1; continue; }
            let name = &source[name_start..j];
            let attrs_start = j;
            let mut quote = None;
            while j < end {
                let ch = bytes[j];
                if let Some(open) = quote {
                    if ch == open { quote = None; }
                } else if ch == b'\'' || ch == b'"' {
                    quote = Some(ch);
                } else if ch == b'>' {
                    break;
                }
                j += 1;
            }
            if j == end { break; }
            if !(name.eq_ignore_ascii_case("details") || name.eq_ignore_ascii_case("summary"))
                || (attrs_start < j && !bytes[attrs_start].is_ascii_whitespace())
            {
                i = j + 1;
                continue;
            }
            let tag = if name.eq_ignore_ascii_case("summary") {
                if closing { DetailsTag::SummaryClose } else { DetailsTag::SummaryOpen }
            } else if closing {
                DetailsTag::Close
            } else {
                DetailsTag::Open(has_open_attribute(&source[attrs_start..j]))
            };
            tags.push((i, j + 1, tag));
            i = j + 1;
        }
    }
    Ok(tags)
}

struct DetailsRange {
    start: usize,
    content: usize,
    end_content: usize,
    end: usize,
    open: bool,
    summary_start: Option<usize>,
    summary_end: Option<usize>,
    summary_tag_start: Option<usize>,
    summary_tag_end: Option<usize>,
}

fn without_container_prefix(source: &str, prefix: &str) -> String {
    let continuation: String = prefix.chars().map(|ch| if ch == '>' { '>' } else { ' ' }).collect();
    source.split('\n').enumerate().map(|(index, line)| {
        if index == 0 || continuation.is_empty() {
            line
        } else if line.trim_end() == continuation.trim_end() {
            ""
        } else {
            line.strip_prefix(&continuation).unwrap_or(line)
        }
    }).collect::<Vec<_>>().join("\n")
}

fn fenced_ranges(source: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut fence: Option<(u8, usize, usize)> = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let mut content = line.trim_start();
        while let Some(rest) = content.strip_prefix('>') {
            content = rest.trim_start();
        }
        if let Some(rest) = content
            .strip_prefix("- ")
            .or_else(|| content.strip_prefix("* "))
            .or_else(|| content.strip_prefix("+ "))
        {
            content = rest.trim_start();
        }
        let digits = content.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0
            && content
                .as_bytes()
                .get(digits)
                .is_some_and(|byte| matches!(*byte, b'.' | b')'))
            && content
                .as_bytes()
                .get(digits + 1)
                .is_some_and(u8::is_ascii_whitespace)
        {
            content = content[digits + 1..].trim_start();
        }
        if let Some(ch @ (b'`' | b'~')) = content.bytes().next() {
            let count = content.bytes().take_while(|byte| *byte == ch).count();
            if count >= 3 {
                if let Some((open, length, start)) = fence {
                    if open == ch && count >= length && content[count..].trim().is_empty() {
                        ranges.push(start..offset + line.len());
                        fence = None;
                    }
                } else {
                    fence = Some((ch, count, offset));
                }
            }
        }
        offset += line.len();
    }
    if let Some((_, _, start)) = fence {
        ranges.push(start..source.len());
    }
    ranges
}

struct ColumnSlice {
    width: Option<u16>,
    body_start: usize,
    body_end: usize,
}

struct ColumnsRange {
    start: usize,
    end: usize,
    columns: Vec<ColumnSlice>,
}

fn parse_colon_fence(line: &str) -> Option<(usize, &str)> {
    let stripped = line.trim_end_matches(['\r', '\n']);
    let after_spaces = stripped.trim_start_matches(' ');
    if stripped.len() - after_spaces.len() > 3 {
        return None;
    }
    let colons = after_spaces.bytes().take_while(|&b| b == b':').count();
    if colons < 3 {
        return None;
    }
    Some((colons, after_spaces[colons..].trim()))
}

fn is_columns_open(rest: &str) -> bool {
    if rest.eq_ignore_ascii_case("columns") {
        return true;
    }
    if let Some(inner) = rest.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        return inner
            .split_ascii_whitespace()
            .any(|tok| tok.eq_ignore_ascii_case(".columns"));
    }
    false
}

fn parse_column_width_value(raw: &str) -> Option<u16> {
    let cleaned = raw
        .trim()
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .trim();
    if let Some(pct) = cleaned.strip_suffix('%') {
        let val: f64 = pct.trim().parse().ok()?;
        if val > 0.0 && val <= 100.0 {
            return Some((val * 10.0).round() as u16);
        }
        return None;
    }
    let val: f64 = cleaned.parse().ok()?;
    if val > 0.0 && val <= 1.0 {
        Some((val * 1000.0).round() as u16)
    } else if val > 1.0 && val <= 100.0 {
        Some((val * 10.0).round() as u16)
    } else {
        None
    }
}

fn parse_column_open(rest: &str) -> Option<Option<u16>> {
    if rest.eq_ignore_ascii_case("column") {
        return Some(None);
    }
    if let Some(after) = rest.strip_prefix("column").filter(|s| {
        s.chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_whitespace())
    }) {
        let trimmed = after.trim();
        if let Some(w) = parse_column_width_value(trimmed) {
            return Some(Some(w));
        }
    }
    let inner = rest.strip_prefix('{').and_then(|s| s.strip_suffix('}'))?;
    let mut has_column_class = false;
    let mut width = None;
    for tok in inner.split_ascii_whitespace() {
        if tok.eq_ignore_ascii_case(".column") {
            has_column_class = true;
        } else if let Some((k, v)) = tok.split_once('=')
            && k.eq_ignore_ascii_case("width")
        {
            width = parse_column_width_value(v);
        }
    }
    has_column_class.then_some(width)
}

fn extract_columns_ranges(source: &str) -> Vec<ColumnsRange> {
    if !source.contains(":::") {
        return Vec::new();
    }
    let fenced = fenced_ranges(source);
    let mut out = Vec::new();
    struct OpenColumns {
        start: usize,
        outer_colons: usize,
        columns: Vec<ColumnSlice>,
        active: Option<(Option<u16>, usize)>,
        inner_div_depth: usize,
    }
    let mut open: Option<OpenColumns> = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let line_start = offset;
        let line_end_with_nl = offset + line.len();
        let line_end = line_start + line.trim_end_matches(['\r', '\n']).len();
        offset = line_end_with_nl;
        if fenced.iter().any(|r| r.contains(&line_start)) {
            continue;
        }
        let Some((colons, rest)) = parse_colon_fence(line) else {
            continue;
        };
        if let Some(state) = open.as_mut() {
            if let Some((width, body_start)) = state.active {
                if rest.is_empty() {
                    if state.inner_div_depth > 0 {
                        state.inner_div_depth -= 1;
                    } else {
                        state.columns.push(ColumnSlice {
                            width,
                            body_start,
                            body_end: line_start,
                        });
                        state.active = None;
                    }
                } else {
                    state.inner_div_depth += 1;
                }
            } else if rest.is_empty() && colons >= state.outer_colons {
                let finished = open.take().unwrap();
                if !finished.columns.is_empty() {
                    out.push(ColumnsRange {
                        start: finished.start,
                        end: line_end,
                        columns: finished.columns,
                    });
                }
            } else if let Some(width) = parse_column_open(rest) {
                state.active = Some((width, line_end_with_nl));
            }
        } else if is_columns_open(rest) {
            open = Some(OpenColumns {
                start: line_start,
                outer_colons: colons,
                columns: Vec::new(),
                active: None,
                inner_div_depth: 0,
            });
        }
    }
    out
}

fn resolve_parsed_column_widths(raw: &[Option<u16>]) -> Vec<u16> {
    let n = raw.len();
    if n == 0 {
        return Vec::new();
    }
    if raw.iter().all(Option::is_none) {
        return super::kind::equal_column_widths(n);
    }
    let specified_sum: u16 = raw.iter().filter_map(|w| *w).sum();
    let unspecified = raw.iter().filter(|w| w.is_none()).count();
    let fill = if unspecified > 0 {
        let rem = super::kind::COLUMN_WIDTH_TOTAL.saturating_sub(specified_sum);
        (rem / unspecified as u16).max(super::kind::MIN_COLUMN_WIDTH_UNITS)
    } else {
        0
    };
    let filled: Vec<u16> = raw.iter().map(|w| w.unwrap_or(fill)).collect();
    super::kind::normalize_column_widths(&filled)
}

/// Import normalized source, including details and columns containers.
pub(crate) fn import_markdown_blocks(source: &str, extensions: Arc<MarkdownExtensions>) -> Result<Vec<DetachedBlock>, SharedString> {
    import_markdown_with_defs(source, extensions, &Defs::new(), None, true)
}

fn import_markdown_with_defs(
    source: &str,
    extensions: Arc<MarkdownExtensions>,
    inherited: &Defs,
    footnotes: Option<&FootnoteContext>,
    allow_columns: bool,
) -> Result<Vec<DetachedBlock>, SharedString> {
    let original = parse_markdown(source, extensions.clone())?;
    import_markdown_with_defs_parsed(
        source,
        &original,
        extensions,
        inherited,
        footnotes,
        allow_columns,
        &mut Default::default(),
    )
}

fn import_markdown_with_defs_parsed(
    source: &str,
    original: &[BlockNode],
    extensions: Arc<MarkdownExtensions>,
    inherited: &Defs,
    footnotes: Option<&FootnoteContext>,
    allow_columns: bool,
    offsets: &mut super::source::ImportRanges,
) -> Result<Vec<DetachedBlock>, SharedString> {
    let mut defs = inherited.clone();
    collect_definitions(original, &mut defs);
    let mut placeholders: HashMap<String, DetachedBlock> = HashMap::new();
    let work_source: std::borrow::Cow<'_, str> = if allow_columns {
        let col_ranges = extract_columns_ranges(source);
        if col_ranges.is_empty() {
            std::borrow::Cow::Borrowed(source)
        } else {
            let mut out = String::with_capacity(source.len());
            let mut cursor = 0;
            for col_range in col_ranges {
                let raw_widths: Vec<Option<u16>> =
                    col_range.columns.iter().map(|c| c.width).collect();
                let widths = resolve_parsed_column_widths(&raw_widths);
                let mut col_blocks = Vec::with_capacity(col_range.columns.len());
                for (slice, width) in col_range.columns.into_iter().zip(widths) {
                    let body = source
                        .get(slice.body_start..slice.body_end)
                        .unwrap_or_default()
                        .trim_matches(['\r', '\n']);
                    let mut children = if body.is_empty() {
                        Vec::new()
                    } else {
                        import_markdown_with_defs(
                            body,
                            extensions.clone(),
                            &defs,
                            footnotes,
                            false,
                        )?
                    };
                    if children.is_empty() {
                        children.push(DetachedBlock::paragraph(InlineText::new()));
                    }
                    col_blocks.push(DetachedBlock::container(
                        BlockKindData::Column { width },
                        children,
                    ));
                }
                let block = DetachedBlock::container(BlockKindData::Columns, col_blocks);
                let mut id = placeholders.len();
                let marker = loop {
                    let marker = format!("<!--gpui-editor-columns-{id}-->");
                    if !source.contains(&marker) && !placeholders.contains_key(&marker) {
                        break marker;
                    }
                    id += 1;
                };
                out.push_str(&source[cursor..col_range.start]);
                offsets.columns.record(out.len()..out.len() + marker.len(), col_range.start..col_range.end);
                out.push_str(&marker);
                placeholders.insert(marker, block);
                cursor = col_range.end;
            }
            out.push_str(&source[cursor..]);
            std::borrow::Cow::Owned(out)
        }
    } else {
        std::borrow::Cow::Borrowed(source)
    };
    let source = work_source.as_ref();
    let mut stack: Vec<DetailsRange> = Vec::new();
    let mut ranges = Vec::new();
    for (start, end, tag) in details_tags(source)? {
        match tag {
            DetailsTag::Open(open) => stack.push(DetailsRange {
                start, content: end, end_content: 0, end: 0, open,
                summary_start: None, summary_end: None,
                summary_tag_start: None, summary_tag_end: None,
            }),
            DetailsTag::SummaryOpen => {
                if let Some(detail) = stack.last_mut() && detail.summary_start.is_none() {
                    detail.summary_tag_start = Some(start);
                    detail.summary_start = Some(end);
                }
            }
            DetailsTag::SummaryClose => {
                if let Some(detail) = stack.last_mut() && detail.summary_start.is_some() && detail.summary_end.is_none() {
                    detail.summary_end = Some(start);
                    detail.summary_tag_end = Some(end);
                }
            }
            DetailsTag::Close => {
                if let Some(mut detail) = stack.pop() {
                    detail.end_content = start;
                    detail.end = end;
                    if stack.is_empty() { ranges.push(detail); }
                }
            }
        }
    }
    if ranges.is_empty() && placeholders.is_empty() {
        return Ok(import_top_level_nodes(
            original,
            &defs,
            source,
            None,
            &extensions,
            footnotes,
            offsets,
        ));
    }

    let transformed = if ranges.is_empty() {
        source.to_owned()
    } else {
        let mut transformed = String::new();
        let mut cursor = 0;
        for detail in ranges {
            let line_start = source[..detail.start].rfind('\n').map_or(0, |index| index + 1);
            let prefix = &source[line_start..detail.start];
            let (title, body) = if let (Some(start), Some(end), Some(tag_start), Some(tag_end)) = (
                detail.summary_start, detail.summary_end, detail.summary_tag_start, detail.summary_tag_end,
            ) {
                let title = without_container_prefix(&source[start..end], prefix);
                let mut body = String::from(&source[detail.content..tag_start]);
                body.push_str(&source[tag_end..detail.end_content]);
                (title, body)
            } else {
                (String::new(), source[detail.content..detail.end_content].to_owned())
            };
            let title = title.trim();
            let parsed_title = parse_markdown(title, extensions.clone())?;
            let mut title_defs = defs.clone();
            collect_definitions(&parsed_title, &mut title_defs);
            let title = parsed_title.iter().find_map(|node| match node {
                BlockNode::Paragraph(paragraph) => Some(import_inline_with_footnotes(paragraph, &title_defs, footnotes)),
                _ => None,
            }).unwrap_or_else(|| InlineText::plain(title, TextMark::default()));
            let body = without_container_prefix(&body, prefix);
            let mut children = vec![DetachedBlock::paragraph(title)];
            if !body.trim().is_empty() {
                children.extend(import_markdown_with_defs(
                    body.trim_matches(['\r', '\n']),
                    extensions.clone(),
                    &defs,
                    footnotes,
                    false,
                )?);
            }
            let block = DetachedBlock::container(BlockKindData::Fold {
                syntax: FoldSyntax::Details {
                    opening: source[detail.start..detail.content].into(),
                    summary_opening: match (detail.summary_tag_start, detail.summary_start) {
                        (Some(start), Some(end)) => source[start..end].into(),
                        _ => "<summary>".into(),
                    },
                },
                initially_open: detail.open,
            }, children);
            let mut id = placeholders.len();
            let marker = loop {
                let marker = format!("<!--gpui-editor-fold-{id}-->");
                if !source.contains(&marker) && !placeholders.contains_key(&marker) { break marker; }
                id += 1;
            };
            transformed.push_str(&source[cursor..detail.start]);
            offsets.details.record(transformed.len()..transformed.len() + marker.len(), detail.start..detail.end);
            transformed.push_str(&marker);
            placeholders.insert(marker, block);
            cursor = detail.end;
        }
        transformed.push_str(&source[cursor..]);
        transformed
    };
    let parsed = parse_markdown(&transformed, extensions.clone())?;
    let mut defs = defs;
    collect_definitions(&parsed, &mut defs);
    Ok(import_top_level_nodes(
        &parsed,
        &defs,
        &transformed,
        Some(&placeholders),
        &extensions,
        footnotes,
        offsets,
    ))
}

fn import_top_level_nodes(
    nodes: &[BlockNode],
    defs: &Defs,
    source: &str,
    folds: Option<&HashMap<String, DetachedBlock>>,
    extensions: &Arc<MarkdownExtensions>,
    footnotes: Option<&FootnoteContext>,
    offsets: &mut super::source::ImportRanges,
) -> Vec<DetachedBlock> {
    let mut blocks = Vec::new();
    let mut pending_style: Option<(super::style::BlockStyle, usize, &BlockNode)> = None;
    for node in nodes {
        if let Some(style) = block_style_comment_of(node) {
            if let Some((_, prev_start, prev_node)) = pending_style.take() {
                let start = blocks.len();
                import_block_with_folds(
                    prev_node,
                    defs,
                    &mut blocks,
                    Some(source),
                    folds,
                    Some(extensions),
                    footnotes,
                );
                if let Some(span) = prev_node.span() {
                    for block in &blocks[start..] {
                        offsets.record(block.id, prev_start..span.end);
                    }
                }
            }
            let comment_start = node.span().map_or(0, |s| s.start);
            pending_style = Some((style, comment_start, node));
            continue;
        }
        let start = blocks.len();
        import_block_with_folds(
            node,
            defs,
            &mut blocks,
            Some(source),
            folds,
            Some(extensions),
            footnotes,
        );
        let style_prefix = pending_style.take();
        if let Some((style, _, _)) = &style_prefix
            && let Some(first) = blocks.get_mut(start)
        {
            first.style = style.clone();
        }
        if let Some(span) = node.span() {
            let record_start = style_prefix
                .as_ref()
                .map_or(span.start, |(_, comment_start, _)| *comment_start);
            for (ix, block) in blocks[start..].iter().enumerate() {
                let s = if ix == 0 { record_start } else { span.start };
                offsets.record(block.id, s..span.end);
            }
        }
    }
    if let Some((_, _, dangling_node)) = pending_style.take() {
        let start = blocks.len();
        import_block_with_folds(
            dangling_node,
            defs,
            &mut blocks,
            Some(source),
            folds,
            Some(extensions),
            footnotes,
        );
        if let Some(span) = dangling_node.span() {
            for block in &blocks[start..] {
                offsets.record(block.id, span.start..span.end);
            }
        }
    }
    blocks
}

fn block_style_comment_of(node: &BlockNode) -> Option<super::style::BlockStyle> {
    if let BlockNode::Custom { node, .. } = node
        && node.name() == "editor-source-block"
    {
        return super::style::BlockStyle::parse_comment(node.as_text());
    }
    None
}

fn leaf(kind: BlockKindData, content: BlockContent) -> DetachedBlock {
    DetachedBlock::leaf(kind, content)
}

fn import_children(
    nodes: &[BlockNode],
    defs: &Defs,
    source: Option<&str>,
    folds: Option<&HashMap<String, DetachedBlock>>,
    extensions: Option<&Arc<MarkdownExtensions>>,
    footnotes: Option<&FootnoteContext>,
) -> Vec<DetachedBlock> {
    let mut out = Vec::new();
    let mut pending_style: Option<(super::style::BlockStyle, &BlockNode)> = None;
    for node in nodes {
        if let Some(style) = block_style_comment_of(node) {
            if let Some((_, prev_node)) = pending_style.take() {
                import_block_with_folds(prev_node, defs, &mut out, source, folds, extensions, footnotes);
            }
            pending_style = Some((style, node));
            continue;
        }
        let start = out.len();
        import_block_with_folds(node, defs, &mut out, source, folds, extensions, footnotes);
        if let Some((style, _)) = pending_style.take()
            && let Some(first) = out.get_mut(start)
        {
            first.style = style;
        }
    }
    if let Some((_, dangling)) = pending_style.take() {
        import_block_with_folds(dangling, defs, &mut out, source, folds, extensions, footnotes);
    }
    out
}

pub(crate) fn import_block(node: &BlockNode, defs: &Defs, out: &mut Vec<DetachedBlock>) {
    import_block_source(node, defs, out, None);
}

pub(crate) fn import_block_source(node: &BlockNode, defs: &Defs, out: &mut Vec<DetachedBlock>, source: Option<&str>) {
    import_block_with_folds(node, defs, out, source, None, None, None);
}

fn import_block_with_folds(
    node: &BlockNode,
    defs: &Defs,
    out: &mut Vec<DetachedBlock>,
    source: Option<&str>,
    folds: Option<&HashMap<String, DetachedBlock>>,
    extensions: Option<&Arc<MarkdownExtensions>>,
    footnotes: Option<&FootnoteContext>,
) {
    if footnotes.is_some()
        && let BlockNode::Custom { node, .. } = node
        && node.name() == "editor-source-block"
        && footnote::definition_source(node.as_text()).is_some()
    {
        return;
    }
    let block = match node {
        // An HTML container: splice its children in place.
        BlockNode::Root { children, .. } => {
            for child in children {
            import_block_with_folds(child, defs, out, source, folds, extensions, footnotes);
            }
            return;
        }
        BlockNode::Paragraph(paragraph) => leaf(
            BlockKindData::Paragraph,
            BlockContent::Inline(import_inline_with_footnotes(paragraph, defs, footnotes)),
        ),
        BlockNode::Heading {
            level, children, ..
        } => leaf(
            BlockKindData::Heading { level: *level },
            BlockContent::Inline(import_inline_with_footnotes(children, defs, footnotes)),
        ),
        BlockNode::Blockquote { children, .. } => {
            if let Some(BlockNode::Paragraph(paragraph)) = children.first() {
                let inline = import_inline_with_footnotes(paragraph, defs, footnotes);
                let text = inline.text();
                if let Some(rest) = text.strip_prefix("[!")
                    && let Some(end) = rest.find(']')
                    && end > 0
                    && let Some(sign) = rest.as_bytes().get(end + 1)
                    && (*sign == b'+' || *sign == b'-')
                    && source.and_then(|s| children.first().and_then(BlockNode::span).and_then(|span| s.get(span.start..span.end)))
                        .is_some_and(|raw| raw.starts_with(&text[..2 + end + 2]))
                    && rest.get(end + 2..).is_some_and(|s| s.chars().next().is_none_or(|ch| matches!(ch, ' ' | '\t' | '\n')))
                {
                    let name = rest[..end].to_ascii_lowercase().into();
                    let start = 2 + end + 2;
                    let raw = source.and_then(|s| children.first().and_then(BlockNode::span).and_then(|span| s.get(span.start..span.end))).unwrap();
                    let title_end = if let Some((first_line, _)) = raw.split_once('\n') {
                        let first_line = first_line.strip_suffix('\r').unwrap_or(first_line);
                        parse_markdown(first_line, extensions.unwrap().clone())
                            .ok()
                            .and_then(|nodes| {
                                nodes.into_iter().find_map(|node| match node {
                                    BlockNode::Paragraph(p) => Some(import_inline_with_footnotes(&p, defs, footnotes).len()),
                                    _ => None,
                                })
                            })
                            .unwrap_or_else(|| text.find('\n').unwrap_or(text.len()))
                            .clamp(start, text.len())
                    } else {
                        text.len()
                    };
                    let title_start = start + text[start..title_end].len() - text[start..title_end].trim_start_matches([' ', '\t']).len();
                    let mut blocks = vec![DetachedBlock::paragraph(inline.slice(title_start..title_end))];
                    if title_end < text.len() {
                        let rest_start = if matches!(text.as_bytes().get(title_end), Some(b'\n' | b' ')) {
                            title_end + 1
                        } else {
                            title_end
                        };
                        if rest_start < text.len() {
                            blocks.push(DetachedBlock::paragraph(inline.slice(rest_start..text.len())));
                        }
                    }
                    blocks.extend(import_children(
                        &children[1..],
                        defs,
                        source,
                        folds,
                        extensions,
                        footnotes,
                    ));
                    DetachedBlock::container(BlockKindData::Fold {
                        syntax: FoldSyntax::Alert { name },
                        initially_open: *sign == b'+',
                    }, blocks)
                } else {
                    DetachedBlock::container(
                        BlockKindData::Blockquote,
                        import_children(children, defs, source, folds, extensions, footnotes),
                    )
                }
            } else {
                DetachedBlock::container(
                    BlockKindData::Blockquote,
                    import_children(children, defs, source, folds, extensions, footnotes),
                )
            }
        }
        BlockNode::Surface { name, children, .. } => {
            let mut children = import_children(children, defs, source, folds, extensions, footnotes);
            if children.is_empty() {
                children.push(leaf(BlockKindData::Paragraph, BlockContent::Inline(InlineText::new())));
            }
            DetachedBlock::container(BlockKindData::Alert { name: name.clone() }, children)
        }
        BlockNode::List {
            children,
            ordered,
            start,
            ..
        } => DetachedBlock::container(
            BlockKindData::List {
                ordered: *ordered,
                start: *start,
            },
            import_children(children, defs, source, folds, extensions, footnotes),
        ),
        BlockNode::ListItem {
            children,
            spread,
            checked,
            ..
        } => {
            let mut item_style = super::style::BlockStyle::default();
            let filtered: Vec<&BlockNode> = if checked.is_none()
                && children.len() >= 2
                && let Some(style) = block_style_comment_of(&children[0])
            {
                item_style = style;
                children[1..].iter().collect()
            } else if checked.is_some()
                && children.len() >= 2
                && let Some(style) = block_style_comment_of(&children[1])
            {
                item_style = style;
                children
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, child)| (ix != 1).then_some(child))
                    .collect()
            } else {
                children.iter().collect()
            };
            let mut imported = Vec::new();
            let mut pending_style: Option<(super::style::BlockStyle, &BlockNode)> = None;
            for child in filtered {
                if let Some(style) = block_style_comment_of(child) {
                    if let Some((_, prev)) = pending_style.take() {
                        import_block_with_folds(prev, defs, &mut imported, source, folds, extensions, footnotes);
                    }
                    pending_style = Some((style, child));
                    continue;
                }
                let start = imported.len();
                import_block_with_folds(child, defs, &mut imported, source, folds, extensions, footnotes);
                if let Some((style, _)) = pending_style.take()
                    && let Some(first) = imported.get_mut(start)
                {
                    first.style = style;
                }
            }
            if let Some((_, dangling)) = pending_style.take() {
                import_block_with_folds(dangling, defs, &mut imported, source, folds, extensions, footnotes);
            }
            // A parsed bare marker is an editable empty item, not an empty
            // container to prune during normalization.
            if imported.is_empty() {
                imported.push(DetachedBlock::paragraph(InlineText::new()));
            }
            DetachedBlock::container(
                BlockKindData::ListItem {
                    checked: *checked,
                    spread: *spread,
                },
                imported,
            )
            .with_style(item_style)
        }
        BlockNode::CodeBlock(code) => {
            let text = code.code().to_string();
            leaf(
                BlockKindData::CodeBlock {
                    lang: code.lang(),
                    meta: code.meta(),
                },
                BlockContent::Plain(text),
            )
        }
        BlockNode::Custom { node, .. } => {
            if node.name() == super::html_table::NAME {
                super::html_table_model::import(node, defs)
            } else if let Some(block) = folds.and_then(|folds| folds.get(node.as_markdown())) {
                block.clone()
            } else {
                leaf(BlockKindData::Custom, BlockContent::Atom(AtomData::Custom(node.clone())))
            }
        },
        BlockNode::Table(table) => {
            let rows = table
                .rows()
                .map(|row| {
                    DetachedBlock::container(
                        BlockKindData::TableRow,
                        row.map(|cell| {
                            leaf(
                                BlockKindData::TableCell,
                                BlockContent::Inline(import_inline_with_footnotes(cell, defs, footnotes)),
                            )
                        })
                        .collect(),
                    )
                })
                .collect();
            DetachedBlock::container(
                BlockKindData::Table {
                    aligns: table.column_aligns().to_vec(),
                },
                rows,
            )
        }
        BlockNode::Break { html, .. } => leaf(
            BlockKindData::Break { html: *html },
            BlockContent::Atom(AtomData::None),
        ),
        BlockNode::HorizontalRule { .. } => leaf(
            BlockKindData::HorizontalRule,
            BlockContent::Atom(AtomData::None),
        ),
        BlockNode::Definition {
            identifier,
            url,
            title,
            ..
        } => leaf(
            BlockKindData::Definition {
                identifier: identifier.clone(),
                url: url.clone(),
                title: title.clone(),
            },
            BlockContent::Atom(AtomData::None),
        ),
        BlockNode::Unknown | _ => leaf(BlockKindData::Unknown, BlockContent::Atom(AtomData::None)),
    };
    out.push(block);
}

/// Convert a paragraph's inline nodes into normalized runs. `InlineNode.marks`
/// may overlap (`**b*c*d**` gives bold 0..3 and italic 1..2), so split at
/// every boundary and merge the marks covering each piece.
///
/// Reference links (`[text][id]`) arrive with an empty url and an
/// identifier; they are resolved against the document's definitions so the
/// canonical output is an inline link. Unresolved references (and footnote
/// links) lose their link mark: documented lossiness.
pub(crate) fn import_inline(paragraph: &Paragraph, defs: &Defs) -> InlineText {
    import_inline_with_footnotes(paragraph, defs, None)
}

fn import_inline_with_footnotes(
    paragraph: &Paragraph,
    defs: &Defs,
    footnotes: Option<&FootnoteContext>,
) -> InlineText {
    let mut out = InlineText::new();
    for node in paragraph.children() {
        out.push(import_inline_node(node, footnotes));
    }
    let len = out.len();
    out.map_marks(0..len, |mark| match &mark.link {
        Some(link) if link.url.is_empty() => {
            let link = link
                .identifier
                .as_ref()
                .and_then(|id| defs.get(&SharedString::from(id.to_lowercase())))
                .map(|(url, title)| LinkMark {
                    url: url.clone(),
                    identifier: None,
                    title: title.clone(),
                });
            TextMark {
                link,
                ..mark.clone()
            }
        }
        _ => mark.clone(),
    });
    out
}

pub(crate) type Defs = HashMap<SharedString, (SharedString, Option<SharedString>)>;

pub(crate) fn collect_definitions(nodes: &[BlockNode], defs: &mut Defs) {
    for node in nodes {
        match node {
            BlockNode::Definition {
                identifier,
                url,
                title,
                ..
            } => {
                defs.insert(
                    identifier.to_lowercase().into(),
                    (url.clone(), title.clone()),
                );
            }
            BlockNode::Root { children, .. }
            | BlockNode::Blockquote { children, .. }
            | BlockNode::List { children, .. }
            | BlockNode::ListItem { children, .. } => collect_definitions(children, defs),
            _ => {}
        }
    }
}

fn import_inline_node(node: &InlineNode, footnotes: Option<&FootnoteContext>) -> InlineText {
    let merged_marks = || {
        let mut mark = TextMark::default();
        for (_, layer) in node.mark_runs() {
            mark.merge(layer.clone());
        }
        mark
    };
    if let Some(custom) = node.as_custom() {
        if let Some(identifier) = footnotes
            .filter(|_| custom.name() == "editor-source-inline")
            .and_then(|_| footnote::reference_identifier(custom.as_text()))
        {
            let mut mark = merged_marks();
            mark.script = Some(TextScript::Super);
            let text = footnotes
                .and_then(|context| context.number_for(&identifier))
                .filter(|_| footnotes.is_some_and(|context| context.is_defined(&identifier)))
                .map_or_else(|| "?".to_owned(), |number| number.to_string());
            let mark = TextMark {
                link: Some(LinkMark {
                    url: FootnoteContext::reference_url(&identifier),
                    identifier: Some(identifier.clone().into()),
                    title: None,
                }),
                ..mark
            };
            return InlineText::plain(&text, mark);
        }
        return InlineText::atom(InlineAtom::Custom(custom.clone()), merged_marks());
    }
    if let Some(image) = node.as_image() {
        return InlineText::atom(InlineAtom::Image(image.clone()), merged_marks());
    }
    let text: &str = node.text();
    let mut cuts = vec![0, text.len()];
    for (range, _) in node.mark_runs() {
        cuts.push(range.start.min(text.len()));
        cuts.push(range.end.min(text.len()));
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = InlineText::new();
    for pair in cuts.windows(2) {
        let (lo, hi) = (pair[0], pair[1]);
        if lo >= hi || !text.is_char_boundary(lo) || !text.is_char_boundary(hi) {
            continue;
        }
        let mut mark = TextMark::default();
        for (range, layer) in node.mark_runs() {
            if range.start <= lo && hi <= range.end {
                mark.merge(layer.clone());
            }
        }
        out.push(InlineText::plain(&text[lo..hi], mark));
    }
    out
}

/// Preserve the source of footnotes and raw HTML as selectable atoms. HTML
/// tables and divs get native rendering while retaining their HTML source.
pub(crate) fn preserve_source_extensions(extensions: MarkdownExtensions) -> MarkdownExtensions {
    use ::markdown::mdast::Node;
    use gpui::{App, Styled as _, Window, div};
    use gpui_kit::base::text::{InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TextView};

    const HTML_DIV: &str = "editor-html-div";
    struct DivTag;

    struct SourceAtom {
        block: bool,
        inline_extensions: Arc<MarkdownExtensions>,
    }
    impl MarkdownPlugin for SourceAtom {
        fn name(&self) -> &str {
            if self.block {
                "editor-source-block"
            } else {
                "editor-source-inline"
            }
        }
        fn is_block(&self) -> bool {
            self.block
        }
        fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
            let tag = if let Node::Html(html) = node {
                html.value
                    .trim_start_matches('<')
                    .trim_start_matches('/')
                    .split(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '>' | '/'))
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
            } else {
                String::new()
            };
            // The shared HTML importer restores dimensions from the <img>
            // tags written by the editor after resizing.
            let known_html = matches!(
                tag.as_str(),
                "u" | "mark" | "em" | "strong" | "s" | "del" | "br" | "img"
            );
            let accepts = if self.block {
                matches!(node, Node::FootnoteDefinition(_))
                    || (matches!(node, Node::Html(_)) && !known_html)
            } else {
                matches!(node, Node::FootnoteReference(_))
                    || (matches!(node, Node::Html(_)) && !known_html)
            };
            if !accepts {
                return None;
            }
            let source = cx.node_source(node)?;
            // Block spans may include separator line endings. The root owns
            // those boundaries; retaining them here adds a blank line on every
            // export/import cycle. Internal content remains verbatim.
            let source = if self.block {
                source.trim_end_matches(['\r', '\n'])
            } else {
                source
            };
            let source = if self.block {
                // The AST span starts after the first container marker, but
                // later source lines still include it. Strip only matching
                // continuation prefixes, preserving body indentation and lazy
                // lines. The root serializer will add the containers once.
                let start = node.position()?.start.offset;
                let line_start = cx.source()[..start].rfind('\n').map_or(0, |ix| ix + 1);
                let prefix = &cx.source()[line_start..start];
                let continuation = prefix
                    .chars()
                    .map(|ch| if ch == '>' { '>' } else { ' ' })
                    .collect::<String>();
                source
                    .split('\n')
                    .enumerate()
                    .map(|(ix, line)| {
                        if ix == 0 || continuation.is_empty() {
                            line
                        } else if line.trim_end() == continuation.trim_end() {
                            ""
                        } else {
                            line.strip_prefix(&continuation).unwrap_or(line)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                source.to_owned()
            };
            if self.block
                && matches!(tag.as_str(), "table" | "div")
                && let Some(table) = super::html_table::parse(&source, self.inline_extensions.clone())
            {
                return Some(
                    MarkdownNode::new(super::html_table::NAME, table)
                        .text(source.clone())
                        .markdown(source),
                );
            }
            if tag == "div" {
                return Some(MarkdownNode::new(if self.block { HTML_DIV } else { self.name() }, DivTag)
                    .text(source.clone())
                    .markdown(source));
            }
            Some(
                MarkdownNode::new(self.name(), ())
                    .text(source.clone())
                    .markdown(source),
            )
        }

        fn render_inline(
            &self, node: &MarkdownNode, _: &InlineRenderContext, _: &mut Window, _: &mut App,
        ) -> Option<InlineElement> {
            // In an inline Markdown context a div tag is a separate token.
            // The neighbouring editable text already contains its body.
            Some(if node.data::<DivTag>().is_some() {
                InlineElement::new(div().size_0())
            } else {
                InlineElement::new(node.as_text().to_string())
            })
        }
    }
    let inline_extensions = Arc::new(extensions.clone());
    extensions
        .plugin(super::html_table_model::CellFragment)
        .plugin(SourceAtom { block: true, inline_extensions: inline_extensions.clone() })
        .plugin(SourceAtom { block: false, inline_extensions })
        .block_renderer(super::html_table::NAME, super::html_table::render)
        .block_renderer(HTML_DIV, |node, _, _| {
            // The kit's HTML renderer draws the children with native text
            // styles. The opaque block still serializes the original HTML.
            TextView::html("editor-html-div-content", node.as_text().to_owned()).selectable(false)
        })
}
