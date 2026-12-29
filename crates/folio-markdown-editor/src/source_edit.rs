//! Plan changes in the original byte coordinates of one syntax unit.
use super::{
    document::EditorDocument,
    id::BlockId,
    inline::InlineText,
    kind::{BlockKindData, FoldSyntax},
    serialize,
    step::Step,
    transaction::Transaction,
};
use markdown::mdast::Node;
use std::ops::Range;

pub(super) fn plan(
    doc: &EditorDocument,
    tx: &Transaction,
    unit: BlockId,
    raw: &str,
) -> (Range<usize>, String) {
    let steps: Vec<&Step> = tx.steps.iter().collect();
    let inverse: Vec<&Step> = tx.inverse.iter().collect();
    plan_unit(doc, &steps, &inverse, unit, raw)
}

pub(super) fn plan_unit(
    doc: &EditorDocument,
    steps: &[&Step],
    inverse: &[&Step],
    unit: BlockId,
    raw: &str,
) -> (Range<usize>, String) {
    // A command may touch several unrelated syntax units (e.g. formatting
    // a multi-paragraph selection). Plan each one against its own source.
    let belongs = |id| super::source::SourceDocument::unit(doc, id) == Some(unit);
    let mut text_blocks = Vec::new();
    let mut structure = false;
    for &step in steps {
        match step {
            Step::ReplaceText { block, .. } if belongs(*block) => {
                if !text_blocks.contains(block) {
                    text_blocks.push(*block);
                }
            }
            Step::SetKind { block, .. }
            | Step::SetStyle { block, .. }
            | Step::ReplacePlain { block, .. }
                if belongs(*block) =>
            {
                structure = true
            }
            Step::InsertBlocks { parent, .. } | Step::RemoveBlocks { parent, .. }
                if belongs(*parent) =>
            {
                structure = true
            }
            _ => {}
        }
    }
    if !structure && !text_blocks.is_empty() {
        let mut edits = Vec::new();
        for &block in &text_blocks {
            let current = doc.inline(block).unwrap();
            let mut old = current.clone();
            let mut first = current.len();
            let mut tail = current.len();
            for &step in inverse {
                let Step::ReplaceText {
                    block: edited,
                    range,
                    insert,
                } = step
                else {
                    continue;
                };
                if *edited != block {
                    continue;
                }
                first = first.min(range.start);
                tail = tail.min(old.len() - range.end);
                old.replace(range.clone(), insert.clone());
            }
            let insert = current.slice(first..current.len() - tail);
            let range = first..old.len() - tail;
            if let Some(edit) = inline_edit(doc, unit, raw, block, &old, range, &insert) {
                edits.push(edit);
            }
        }
        if edits.len() == text_blocks.len() {
            if edits.len() == 1 {
                return edits.pop().unwrap();
            }
            edits.sort_by_key(|(span, _)| span.start);
            let first = edits[0].0.start;
            let last = edits.last().unwrap().0.end;
            let mut replacement = raw[first..last].to_owned();
            for (span, value) in edits.into_iter().rev() {
                replacement.replace_range(span.start - first..span.end - first, &value);
            }
            return (first..last, replacement);
        }
    }
    match (steps, inverse) {
        ([Step::SetStyle { block, style }], [Step::SetStyle { .. }]) if *block == unit => {
            let prefix_len = super::style::BlockStyle::strip_comment_prefix(raw)
                .map_or(0, |(_, len)| len);
            let eol = if raw.contains("\r\n") { "\r\n" } else { "\n" };
            let replacement = match style.format_comment() {
                Some(comment) => format!("{comment}{eol}"),
                None => String::new(),
            };
            return (0..prefix_len, replacement);
        }
        (
            [
                Step::SetKind {
                    block,
                    kind: BlockKindData::Heading { level },
                },
            ],
            [
                Step::SetKind {
                    kind: BlockKindData::Paragraph,
                    ..
                },
            ],
        ) if *block == unit && !raw.contains(['\n', '\r']) => {
            return (0..0, format!("{} ", "#".repeat(*level as usize)));
        }
        (
            [
                Step::SetKind {
                    block,
                    kind: BlockKindData::Paragraph,
                },
            ],
            [
                Step::SetKind {
                    kind: BlockKindData::Heading { .. },
                    ..
                },
            ],
        ) if *block == unit && raw.starts_with('#') && !raw.trim_end().ends_with('#') => {
            let rest = raw.trim_start_matches('#').trim_start_matches([' ', '\t']);
            return (0..raw.len() - rest.len(), String::new());
        }
        (
            [
                Step::SetKind {
                    block,
                    kind: BlockKindData::CodeBlock { lang, meta },
                },
            ],
            [
                Step::SetKind {
                    kind: BlockKindData::CodeBlock { .. },
                    ..
                },
            ],
        ) if *block == unit && raw.starts_with(['~', '`']) => {
            let marker = raw.as_bytes()[0];
            let start = raw.bytes().take_while(|b| *b == marker).count();
            let mut info = lang.as_deref().unwrap_or_default().to_owned();
            if let Some(meta) = meta {
                info.push(' ');
                info.push_str(meta);
            }
            return (start..raw.lines().next().unwrap().len(), info);
        }
        (
            [
                Step::SetKind {
                    block,
                    kind: BlockKindData::ListItem { checked, .. },
                },
            ],
            [
                Step::SetKind {
                    kind:
                        BlockKindData::ListItem {
                            checked: previous, ..
                        },
                    ..
                },
            ],
        ) if matches!(doc.kind(unit), Some(BlockKindData::List { .. })) => {
            let mut path = Vec::new();
            let mut current = *block;
            while current != unit {
                let (parent, ix) = doc.index_in_parent(current).unwrap();
                path.push(ix);
                current = parent;
            }
            let root = markdown::to_mdast(raw, &markdown::ParseOptions::gfm()).expect("GFM");
            if let Some(list) = root.children().and_then(|items| items.first())
                && let Some(Node::ListItem(item)) = path
                    .into_iter()
                    .rev()
                    .try_fold(list, |node, ix| node.children()?.get(ix))
                && let Some(pos) = &item.position
            {
                let line = &raw[pos.start.offset..pos.end.offset];
                let rest = line
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .strip_prefix(['-', '+', '*', '.', ')'])
                    .unwrap()
                    .trim_start_matches([' ', '\t']);
                let at = pos.end.offset - rest.len();
                match (previous, checked) {
                    (Some(_), Some(value)) if rest.starts_with('[') => {
                        return (at + 1..at + 2, if *value { "x" } else { " " }.into());
                    }
                    (Some(_), None) if rest.starts_with('[') => {
                        return (at..at + rest.len().min(4), String::new());
                    }
                    (None, Some(value)) => {
                        return (at..at, if *value { "[x] " } else { "[ ] " }.into());
                    }
                    _ => {}
                }
            }
        }
        (
            [
                Step::ReplacePlain {
                    block,
                    range,
                    insert,
                },
            ],
            [
                Step::ReplacePlain {
                    range: after,
                    insert: removed,
                    ..
                },
            ],
        ) => {
            let mut old = doc.plain(*block).unwrap().to_owned();
            old.replace_range(after.clone(), removed);
            let start = match doc.kind(*block) {
                Some(BlockKindData::FrontMatter { opening, .. }) => opening.len(),
                _ => raw.find('\n').map_or(0, |i| i + 1),
            };
            if raw[start..].starts_with(&old) {
                return (start + range.start..start + range.end, insert.clone());
            }
        }
        (
            [
                Step::SetKind {
                    kind: BlockKindData::Heading { level },
                    ..
                },
            ],
            [
                Step::SetKind {
                    kind: BlockKindData::Heading { .. },
                    ..
                },
            ],
        ) if raw.starts_with('#') => {
            return (
                0..raw.len() - raw.trim_start_matches('#').len(),
                "#".repeat(*level as usize),
            );
        }
        _ => {}
    }
    (0..raw.len(), serialize::block(doc, unit))
}

pub(super) fn join_paragraphs(doc: &EditorDocument, left: &mut String, mut right: String) {
    // CommonMark does not recognize intraword underscore emphasis. Only
    // change delimiters belonging to the mark touching the new word boundary.
    let edge = if left.ends_with('_') && right.starts_with(char::is_alphanumeric) {
        Some((&mut *left, false))
    } else if right.starts_with('_') && left.ends_with(char::is_alphanumeric) {
        Some((&mut right, true))
    } else {
        None
    };
    if let Some((text, opening)) = edge
        && let Some(syntax) = inline_map(doc, text)
        && let Some((_, outer)) = syntax.wrappers.iter().rev().find(|(_, span)| {
            if opening {
                span.start == 0
            } else {
                span.end == text.len()
            }
        })
    {
        let mark = &text[outer.clone()];
        let width = mark
            .bytes()
            .take_while(|&b| b == b'_')
            .count()
            .min(mark.bytes().rev().take_while(|&b| b == b'_').count());
        let stars = "*".repeat(width);
        text.replace_range(outer.start..outer.start + width, &stars);
        text.replace_range(outer.end - width..outer.end, &stars);
    }
    left.push_str(&right);
}

pub(super) fn split_paragraph(
    doc: &EditorDocument,
    id: BlockId,
    raw: &str,
    right: &InlineText,
) -> Option<(String, String)> {
    let mut old = doc.inline(id)?.clone();
    let at = old.len();
    if at == 0 {
        return Some((String::new(), raw.to_owned()));
    }
    if right.is_empty() {
        return Some((raw.to_owned(), String::new()));
    }
    old.push(right.clone());
    let (point, _) = inline_edit(doc, id, raw, id, &old, at..at, &InlineText::new())?;
    let (left, right) = raw.split_at(point.start);
    let mut before = left.to_owned();
    let mut after = right.to_owned();
    // A split inside a mark must close and reopen the same delimiters.
    // A shortcut label needs the original key on both sides of the cut.
    if old
        .mark_before(at)
        .is_some_and(|m| *m != Default::default())
        && old.mark_after(at).is_some_and(|m| *m != Default::default())
    {
        let syntax = inline_map(doc, raw)?;
        let mut enclosing = syntax
            .wrappers
            .into_iter()
            .filter(|(inner, _)| inner.start < point.start && point.start < inner.end);
        if let Some((inner, outer)) = enclosing.next() {
            if enclosing.next().is_some() {
                return None;
            }
            let open = &raw[outer.start..inner.start];
            let close = &raw[inner.end..outer.end];
            if syntax.implicit_links.contains(&outer) {
                let key = &raw[inner.clone()];
                let suffix = format!("][{key}]");
                before.push_str(&suffix);
                after.replace_range(inner.end - point.start..outer.end - point.start, &suffix);
            } else {
                before.push_str(close);
            }
            after.insert_str(0, open);
        }
    }
    Some((before, after))
}

fn is_plain_markdown_byte(b: u8) -> bool {
    !matches!(
        b,
        b'\\' | b'*' | b'_' | b'`' | b'[' | b']' | b'<' | b'>' | b'~' | b'$' | b'&' | b'!' | b'='
            | b'\n' | b'\r' | b'|'
    )
}

/// True when `s` contains no Markdown inline syntax characters, allowing
/// strictly intraword ASCII underscores (e.g. `target_token`) which never open
/// or close emphasis in CommonMark/GFM.
fn is_plain_markdown_slice(s: &str) -> bool {
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'_' {
            let prev_alnum = i > 0 && bytes[i - 1].is_ascii_alphanumeric();
            let next_alnum = i + 1 < bytes.len() && bytes[i + 1].is_ascii_alphanumeric();
            if !(prev_alnum && next_alnum) {
                return false;
            }
        } else if !is_plain_markdown_byte(b) {
            return false;
        }
    }
    true
}

/// Strip a column-0 list marker (`- `, `* `, `+ `, `1. `, `1) `) plus optional
/// task checkbox (`[ ] ` / `[x] ` / `[X] `) from a single-line list item,
/// returning the byte offset of the item's inline body.
fn list_item_body_offset(line: &str, ordered: bool, has_checkbox: bool) -> Option<usize> {
    let bytes = line.as_bytes();
    let after_marker = if ordered {
        let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 9 || digits + 1 >= bytes.len() {
            return None;
        }
        if !matches!(bytes[digits], b'.' | b')') || !matches!(bytes[digits + 1], b' ' | b'\t') {
            return None;
        }
        digits + 2
    } else {
        if bytes.len() < 2 || !matches!(bytes[0], b'-' | b'*' | b'+') || !matches!(bytes[1], b' ' | b'\t') {
            return None;
        }
        2
    };
    let mut pos = after_marker;
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    if has_checkbox
        && bytes.get(pos..pos + 3).is_some_and(|s| {
            s[0] == b'[' && matches!(s[1], b' ' | b'x' | b'X') && s[2] == b']'
        })
        && bytes.get(pos + 3).is_some_and(|b| matches!(*b, b' ' | b'\t'))
    {
        pos += 4;
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
    }
    Some(pos)
}

fn is_plain_unmarked_range(inline: &InlineText, range: Range<usize>) -> bool {
    inline.pieces().all(|(piece, marks, atom)| {
        piece.end <= range.start
            || piece.start >= range.end
            || (atom.is_none() && *marks == Default::default())
    })
}

fn inline_edit(
    doc: &EditorDocument,
    unit: BlockId,
    raw: &str,
    block: BlockId,
    old: &InlineText,
    range: Range<usize>,
    insert: &InlineText,
) -> Option<(Range<usize>, String)> {
    if unit == block && old.text() == raw {
        return Some((
            range.clone(),
            serialize::inline_fragment(insert, range.start == 0),
        ));
    }
    if unit == block
        && matches!(doc.kind(unit), Some(BlockKindData::Paragraph))
        && is_plain_unmarked_range(insert, 0..insert.len())
        && !insert.text().contains(['\n', '\r'])
    {
        // Plain prefix fast path: when raw and old match byte-for-byte through
        // `range.end` with zero Markdown syntax bytes or marks, we can splice
        // directly without running `markdown::to_mdast`.
        if let Some(raw_prefix) = raw.get(..range.end)
            && old.text().get(..range.end) == Some(raw_prefix)
            && is_plain_unmarked_range(old, 0..range.end)
            && is_plain_markdown_slice(raw_prefix)
            && raw
                .as_bytes()
                .get(range.end)
                .is_none_or(|&b| is_plain_markdown_byte(b))
        {
            return Some((
                range.clone(),
                serialize::inline_fragment(insert, range.start == 0),
            ));
        }
        // Symmetric plain suffix fast path for edits after inline formatting.
        let tail_len = old.len() - range.start;
        if range.start > 0
            && let Some(raw_tail_start) = raw.len().checked_sub(tail_len)
            && raw_tail_start > 0
            && raw.is_char_boundary(raw_tail_start)
            && let Some(raw_suffix) = raw.get(raw_tail_start..)
            && old.text().get(range.start..) == Some(raw_suffix)
            && is_plain_unmarked_range(old, range.start..old.len())
            && is_plain_markdown_slice(raw_suffix)
            && raw
                .as_bytes()
                .get(raw_tail_start - 1)
                .is_some_and(|&b| is_plain_markdown_byte(b))
        {
            return Some((
                raw_tail_start..raw_tail_start + range.len(),
                serialize::inline_fragment(insert, false),
            ));
        }
    }
    if unit == block
        && matches!(doc.kind(unit), Some(BlockKindData::Heading { .. }))
        && !raw.contains(['\n', '\r'])
        && raw.starts_with('#')
        && !raw.trim_end().ends_with('#')
    {
        let body = raw.trim_start_matches('#').trim_start_matches([' ', '\t']);
        if body == old.text() {
            let prefix_len = raw.len() - body.len();
            return Some((
                prefix_len + range.start..prefix_len + range.end,
                serialize::inline_fragment(insert, range.start == 0),
            ));
        }
    }
    let kind = doc.kind(unit)?;
    if old.is_empty()
        && block != unit
        && let Some((at, prefix)) = super::source_structure::empty_position(doc, unit, raw, block)
    {
        return Some((
            at..at,
            format!("{prefix}{}", serialize::inline_fragment(insert, true)),
        ));
    }
    if matches!(kind, BlockKindData::HtmlTable(_)) {
        let body = super::html_table_model::cell_body(doc, unit, block, raw)?;
        let (span, value) = inline_edit(doc, block, &raw[body.clone()], block, old, range, insert)?;
        return Some((body.start + span.start..body.start + span.end, value));
    }
    if let BlockKindData::List { ordered, .. } = kind
        && let Some((item, 0)) = doc.index_in_parent(block)
        && doc.children(item).len() == 1
        && let Some((list_parent, item_index)) = doc.index_in_parent(item)
        && list_parent == unit
    {
        // Fast path for flat single-line lists: verify 1-to-1 line-to-item mapping
        // by pigeonhole (every line begins at column 0 with a list marker and total
        // line count equals the list's item count), then plan against only that line.
        let expected = doc.children(unit).len();
        let target_has_checkbox = matches!(
            doc.kind(item),
            Some(BlockKindData::ListItem { checked: Some(_), .. })
        );
        let mut line_count = 0usize;
        let mut offset = 0usize;
        let mut target_span: Option<(usize, usize)> = None;
        let mut all_flat = true;
        for line_with_eol in raw.split_inclusive('\n') {
            let line = line_with_eol.trim_end_matches(['\r', '\n']);
            let Some(body_rel) =
                list_item_body_offset(line, *ordered, line_count == item_index && target_has_checkbox)
            else {
                all_flat = false;
                break;
            };
            if line_count == item_index {
                target_span = Some((offset + body_rel, offset + line.len()));
            }
            line_count += 1;
            offset += line_with_eol.len();
        }
        if all_flat
            && line_count == expected
            && let Some((body_start, body_end)) = target_span
            && let Some((span, value)) =
                inline_edit(doc, block, &raw[body_start..body_end], block, old, range.clone(), insert)
        {
            return Some((body_start + span.start..body_start + span.end, value));
        }
    }
    if let BlockKindData::Table { .. } = kind {
        let (row, column) = doc.index_in_parent(block)?;
        let (_, row_index) = doc.index_in_parent(row)?;
        let line_index = row_index + usize::from(row_index > 0);
        let mut lines = raw.split_inclusive('\n');
        let start = lines.by_ref().take(line_index).map(str::len).sum::<usize>();
        let line = lines.next()?;
        let mut pipes = line
            .match_indices('|')
            .filter(|(i, _)| line[..*i].bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 0)
            .map(|(i, _)| i);
        let mut from = if line.trim_start().starts_with('|') {
            pipes.next()? + 1
        } else {
            0
        };
        for _ in 0..column {
            from = pipes.next()? + 1;
        }
        let cell = &line[from..pipes.next().unwrap_or(line.len())];
        let offset = start + from + cell.len() - cell.trim_start().len();
        let body = cell.trim();
        let (span, value) = inline_edit(doc, block, body, block, old, range, insert)?;
        return Some((offset + span.start..offset + span.end, value));
    }
    locate_edit(doc, unit, raw, block, old, range, insert)
}

fn inline_map(doc: &EditorDocument, raw: &str) -> Option<InlineMap> {
    let mut offsets = super::source::ProjectionOffsets::default();
    let mut normalized = super::math::normalize_with_fence(raw, None, None, Some(&mut offsets));
    let unit_end = normalized.len();
    // Reference resolution is document-wide. Give the isolated parser the
    // same definition labels, outside the editable coordinates of this unit.
    if raw.contains('[') {
        for &id in &doc.definition_blocks {
            normalized.to_mut().push_str("\n\n");
            normalized.to_mut().push_str(&serialize::block(doc, id));
        }
        if raw.contains("[^")
            && let Some(section_id) = doc.footnote_section
        {
            for &note in doc.children(section_id) {
                if let Some(BlockKindData::Footnote { identifier }) = doc.kind(note) {
                    normalized
                        .to_mut()
                        .push_str(&format!("\n\n[^{identifier}]:\n"));
                }
            }
        }
    }
    let mut opts = markdown::ParseOptions::gfm();
    opts.constructs.math_text = true;
    opts.constructs.math_flow = true;
    let tree = markdown::to_mdast(&normalized, &opts).expect("Markdown without MDX is infallible");
    let mut syntax = InlineMap::default();
    for node in tree.children()? {
        if node.position()?.start.offset >= unit_end {
            break;
        }
        syntax.collect(node, &normalized);
    }
    for span in &mut syntax.segments {
        *span = offsets.original(span.clone());
    }
    for span in &mut syntax.hard_breaks {
        *span = offsets.original(span.clone());
    }
    for span in &mut syntax.implicit_links {
        *span = offsets.original(span.clone());
    }
    for (body, outer) in &mut syntax.wrappers {
        *body = offsets.original(body.clone());
        *outer = offsets.original(outer.clone());
    }
    for (open, close) in &mut syntax.highlights {
        *open = offsets.original(open.clone());
        *close = offsets.original(close.clone());
    }
    Some(syntax)
}

fn locate_edit(
    doc: &EditorDocument,
    unit: BlockId,
    raw: &str,
    block: BlockId,
    old: &InlineText,
    range: Range<usize>,
    insert: &InlineText,
) -> Option<(Range<usize>, String)> {
    let syntax = inline_map(doc, raw)?;
    let skip = match doc.kind(unit)? {
        BlockKindData::Alert { .. } => raw.find(']')? + 1,
        BlockKindData::Fold {
            syntax: FoldSyntax::Alert { .. },
            ..
        } => raw.find(']')? + 2,
        BlockKindData::Footnote { .. } => raw.find("]:")? + 2,
        _ => 0,
    };
    let mut leaves = Vec::new();
    fn collect(doc: &EditorDocument, id: BlockId, out: &mut Vec<BlockId>) {
        if doc.leaf_text(id).is_some() {
            out.push(id);
        }
        for &child in doc.children(id) {
            collect(doc, child, out);
        }
    }
    collect(doc, unit, &mut leaves);
    let mut cursor = skip;
    let mut segments = syntax.segments.iter().peekable();
    let mut target = Vec::new();
    for id in leaves {
        let inline = if id == block {
            Some(old)
        } else {
            doc.inline(id)
        };
        let text = match inline {
            Some(value) => value.text(),
            None => doc.leaf_text(id)?,
        };
        let mut consumed = 0;
        for (index, ch) in text.char_indices() {
            if index < consumed {
                continue;
            }
            let span = loop {
                let segment = segments.peek()?;
                if cursor >= segment.end {
                    segments.next();
                    continue;
                }
                let start = cursor.max(segment.start);
                let remaining = &raw[start..segment.end];
                if remaining.starts_with("[^")
                    && let Some((run, _, _)) = inline?.pieces().find(|(run, mark, _)| {
                        run.start == index
                            && mark.link.as_ref().is_some_and(|link| {
                                link.url.starts_with(super::footnote::REFERENCE_URL_PREFIX)
                            })
                    })
                {
                    consumed = run.end;
                    break start..segment.end;
                }
                if ch == '\n'
                    && syntax
                        .hard_breaks
                        .binary_search_by_key(&start, |s| s.start)
                        .is_ok()
                {
                    break start..segment.end;
                }
                if ch == super::inline::ATOM_CHAR {
                    break start..segment.end;
                }
                if remaining.starts_with('&')
                    && let Some(end) = remaining.find(';')
                    && end < 34
                    && !remaining[..end].contains(char::is_whitespace)
                    && let Ok(ast) =
                        markdown::to_mdast(&remaining[..=end], &markdown::ParseOptions::default())
                    && ast.to_string() == ch.to_string()
                {
                    break start..start + end + 1;
                }
                if remaining.starts_with('\\')
                    && ch.is_ascii_punctuation()
                    && remaining[1..].starts_with(ch)
                {
                    break start..start + 2;
                }
                if remaining.starts_with(ch) {
                    break start..start + ch.len_utf8();
                }
                if remaining.starts_with(['\r', '\n']) {
                    let end = segment.end
                        - remaining
                            .trim_start_matches(['\r', '\n', ' ', '\t', '>'])
                            .len();
                    if ch.is_whitespace() {
                        break start..end;
                    }
                    cursor = end;
                    continue;
                }
                if remaining.starts_with([' ', '\t']) && skip > 0 {
                    cursor = start + 1;
                    continue;
                }
                return None;
            };
            cursor = span.end;
            if id == block {
                target.push((index, span));
            }
        }
        if id == block {
            break;
        }
    }
    let left = |at| {
        target
            .iter()
            .rev()
            .find(|(i, _)| *i < at)
            .map(|(_, s)| s.end)
    };
    let right = |at| target.iter().find(|(i, _)| *i >= at).map(|(_, s)| s.start);
    let same_left = old
        .mark_before(range.start)
        .is_some_and(|m| Some(m) == insert.mark_after(0));
    let same_right = old
        .mark_after(range.start)
        .is_some_and(|m| Some(m) == insert.mark_after(0));
    let start = if range.is_empty() && same_left {
        left(range.start)?
    } else {
        right(range.start).or_else(|| left(range.start))?
    };
    let end = if range.is_empty() {
        start
    } else {
        left(range.end)?
    };
    let mut edit = start..end;
    // A bold/code/link wrapper inside <mark> is not the highlight itself.
    // Strip only the HTML delimiters when the entire marked body is cleared.
    if !range.is_empty() && &old.text()[range.clone()] == insert.text()
        && old.pieces().any(|(run, mark, _)| {
            run.start < range.end && range.start < run.end && mark.highlight.is_some()
        })
        && insert.pieces().all(|(_, mark, _)| mark.highlight.is_none())
    {
        let mut cleared = old.slice(range.clone());
        cleared.map_marks(0..cleared.len(), |mark| {
            let mut mark = mark.clone();
            mark.highlight = None;
            mark
        });
        if cleared == *insert {
            // Nested blocks share one source unit and its container syntax.
            if block != unit {
                return None;
            }
            let (open, close) = syntax.highlights.iter().find(|(open, close)| {
                open.end <= start && end <= close.start
                    && left(range.start).is_none_or(|prev| prev <= open.start)
                    && right(range.end).is_none_or(|next| next >= close.end)
            })?;
            return Some((open.start..close.end, raw[open.end..close.start].to_owned()));
        }
    }
    if !range.is_empty()
        && old
            .pieces()
            .filter(|(run, _, _)| run.start < range.end && run.end > range.start)
            .count()
            > 1
    {
        // Consume both markers of every style crossed by the selection.
        // Rebuild only the surviving ends of those runs.
        let mut affected = range.clone();
        for (run, mark, _) in old.pieces() {
            if run.end <= range.start || run.start >= range.end || *mark == Default::default() {
                continue;
            }
            let body = right(run.start)?..left(run.end)?;
            let (_, outer) = syntax.wrappers.iter().find(|(inner, _)| *inner == body)?;
            edit.start = edit.start.min(outer.start);
            edit.end = edit.end.max(outer.end);
            affected.start = affected.start.min(run.start);
            affected.end = affected.end.max(run.end);
        }
        let mut content = old.slice(affected.start..range.start);
        content.push(insert.clone());
        content.push(old.slice(range.end..affected.end));
        return Some((
            edit.clone(),
            serialize::inline_fragment(&content, edit.start == 0),
        ));
    }
    let partial_delete = insert.is_empty()
        && old.pieces().any(|(run, _, atom)| {
            atom.is_none() && run.start <= range.start && range.end <= run.end && run != range
        });
    if !range.is_empty()
        && !same_right
        && !partial_delete
        && old
            .mark_after(range.start)
            .is_some_and(|m| *m != Default::default())
    {
        let (run, _, _) = old.pieces().find(|(r, _, _)| r.contains(&range.start))?;
        let body = right(run.start)?..left(run.end)?;
        if range.end > run.end {
            return None;
        }
        let outer = syntax
            .wrappers
            .iter()
            .find(|(inner, _)| *inner == body)
            .map(|(_, outer)| outer.clone())?;
        let mut replaced = old.slice(run.clone());
        replaced.replace(
            range.start - run.start..range.end - run.start,
            insert.clone(),
        );
        return Some((
            outer.clone(),
            serialize::inline_fragment(&replaced, outer.start == 0),
        ));
    }
    // A new style at a run boundary owns its delimiters. Keep it outside
    // the previous wrapper just as we do for unformatted text.
    if range.is_empty() && !same_left && !same_right {
        for (inner, outer) in &syntax.wrappers {
            if start == inner.start {
                edit = outer.start..outer.start;
            }
            if start == inner.end {
                edit = outer.end..outer.end;
            }
        }
    }
    let value = if (same_left || same_right)
        && insert.pieces().count() == 1
        && insert.pieces().next()?.2.is_none()
    {
        if insert.mark_after(0)?.code {
            insert.text().to_owned()
        } else {
            serialize::inline_fragment(
                &InlineText::plain(insert.text(), Default::default()),
                edit.start == 0,
            )
        }
    } else {
        serialize::inline_fragment(insert, edit.start == 0)
    };
    // Editing a shortcut or collapsed label also changes its implicit key.
    // Keep the old binding explicit only when the label actually changes.
    for outer in syntax.implicit_links {
        let link = &raw[outer.clone()];
        let label = &link[1..link.len() - if link.ends_with("][]") { 3 } else { 1 }];
        let end = outer.start + 1 + label.len();
        if edit.start > outer.start && edit.end <= end && raw[edit.clone()] != value {
            return Some((
                edit.start..outer.end,
                format!("{value}{}][{label}]", &raw[edit.end..end]),
            ));
        }
    }
    Some((edit, value))
}

#[derive(Default)]
struct InlineMap {
    open_highlights: Vec<Range<usize>>,
    highlights: Vec<(Range<usize>, Range<usize>)>,
    implicit_links: Vec<Range<usize>>,
    segments: Vec<Range<usize>>,
    hard_breaks: Vec<Range<usize>>,
    wrappers: Vec<(Range<usize>, Range<usize>)>,
}

impl InlineMap {
    fn collect(&mut self, node: &Node, raw: &str) {
        let Some(pos) = node.position() else { return };
        let span = pos.start.offset..pos.end.offset;
        if let Node::LinkReference(link) = node
            && !matches!(link.reference_kind, markdown::mdast::ReferenceKind::Full)
        {
            self.implicit_links.push(span.clone());
        }
        match node {
            Node::Html(tag) if tag.value.eq_ignore_ascii_case("</mark>") => {
                if let Some(open) = self.open_highlights.pop() {
                    self.highlights.push((open, span));
                }
            }
            Node::Html(tag) if tag.value.eq_ignore_ascii_case("<mark>")
                || tag.value.to_ascii_lowercase().starts_with("<mark ") =>
            {
                self.open_highlights.push(span);
            }
            Node::Text(_) => self.segments.push(span),
            Node::Break(_) => {
                self.hard_breaks.push(span.clone());
                self.segments.push(span);
            }
            Node::Html(tag) if tag.value.to_ascii_lowercase().starts_with("<br") => {
                self.hard_breaks.push(span.clone());
                self.segments.push(span);
            }
            Node::FootnoteReference(_) => {
                self.wrappers.push((span.clone(), span.clone()));
                self.segments.push(span);
            }
            Node::Image(_) | Node::ImageReference(_) | Node::InlineMath(_) | Node::Math(_) => {
                self.segments.push(span);
            }
            Node::Html(tag) if tag.value.to_ascii_lowercase().starts_with("<img ") => {
                self.segments.push(span);
            }
            Node::InlineCode(_) => {
                let count = raw[span.clone()].bytes().take_while(|b| *b == 96).count();
                let inner = span.start + count..span.end - count;
                self.segments.push(inner.clone());
                self.wrappers.push((inner, span));
            }
            _ => {
                if let Some(children) = node.children() {
                    let ix = self.segments.len();
                    for child in children {
                        self.collect(child, raw);
                    }
                    if matches!(
                        node,
                        Node::Strong(_)
                            | Node::Emphasis(_)
                            | Node::Link(_)
                            | Node::Delete(_)
                            | Node::LinkReference(_)
                    ) && self.segments.len() > ix
                    {
                        self.wrappers.push((
                            self.segments[ix].start..self.segments.last().unwrap().end,
                            span,
                        ));
                    }
                }
            }
        }
    }
}
