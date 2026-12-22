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
    match (&tx.steps[..], &tx.inverse[..]) {
        (
            [
                Step::ReplaceText {
                    block,
                    range,
                    insert,
                },
            ],
            [
                Step::ReplaceText {
                    range: after,
                    insert: removed,
                    ..
                },
            ],
        ) => {
            let mut old = doc.inline(*block).unwrap().clone();
            old.replace(after.clone(), removed.clone());
            if let Some(edit) = inline_edit(doc, unit, raw, *block, &old, range.clone(), insert) {
                return edit;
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

fn inline_edit(
    doc: &EditorDocument,
    unit: BlockId,
    raw: &str,
    block: BlockId,
    old: &InlineText,
    range: Range<usize>,
    insert: &InlineText,
) -> Option<(Range<usize>, String)> {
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
    let kind = doc.kind(unit)?;
    let skip = match kind {
        BlockKindData::Alert { .. }
        | BlockKindData::Fold {
            syntax: FoldSyntax::Alert { .. },
            ..
        } => raw.find(']')? + 1,
        BlockKindData::Footnote { .. } => raw.find("]:")? + 2,
        _ => 0,
    };
    let mut segments = Vec::new();
    if old.text() == raw && unit == block {
        segments.push(0..raw.len());
    } else {
        let mut opts = markdown::ParseOptions::gfm();
        opts.constructs.math_text = true;
        opts.constructs.math_flow = true;
        let tree = markdown::to_mdast(raw, &opts).expect("Markdown without MDX is infallible");
        visible_segments(&tree, &mut segments);
    }
    let mut cursor = skip;
    let mut target = Vec::new();
    for id in leaves {
        let text = if id == block {
            old.text()
        } else {
            doc.leaf_text(id)?
        };
        for (index, ch) in text.char_indices() {
            let mut matched = None;
            for span in &segments {
                if span.end <= cursor {
                    continue;
                }
                let start = span.start.max(cursor);
                let s = &raw[start..span.end];
                if let Some(at) = s.find(ch) {
                    matched = Some(start + at..start + at + ch.len_utf8());
                    break;
                }
            }
            let mut span = matched?;
            if span.start > cursor && raw[..span.start].ends_with('\\') && ch.is_ascii_punctuation()
            {
                span.start -= 1;
            }
            cursor = span.end;
            if id == block {
                target.push((index, span));
            }
        }
        if id == block {
            break;
        }
    }
    let left = target
        .iter()
        .rev()
        .find(|(i, _)| *i < range.start)
        .map(|(_, s)| s.end);
    let right = target
        .iter()
        .find(|(i, _)| *i >= range.start)
        .map(|(_, s)| s.start);
    let same_left = old
        .mark_before(range.start)
        .is_some_and(|m| Some(m) == insert.mark_after(0));
    let same_right = old
        .mark_after(range.start)
        .is_some_and(|m| Some(m) == insert.mark_after(0));
    let start = if range.is_empty() && same_left {
        left?
    } else {
        right.or(left)?
    };
    let end = if range.is_empty() {
        start
    } else {
        target.iter().rev().find(|(i, _)| *i < range.end)?.1.end
    };
    let mut value = if (same_left || same_right)
        && insert.pieces().count() == 1
        && insert.pieces().next()?.2.is_none()
    {
        if insert.mark_after(0)?.code {
            insert.text().to_owned()
        } else {
            serialize::inline_markdown(&InlineText::plain(insert.text(), Default::default()))
        }
    } else {
        serialize::inline_markdown(insert)
    };
    if start > 0 && value.starts_with(['\\']) && value[1..].starts_with(['#', '-', '+', '=']) {
        value.remove(0);
    }
    Some((start..end, value))
}

fn visible_segments(node: &Node, out: &mut Vec<Range<usize>>) {
    if matches!(node, Node::Text(_) | Node::InlineCode(_) | Node::Code(_)) {
        let pos = node.position().unwrap();
        out.push(pos.start.offset..pos.end.offset);
    } else if let Some(children) = node.children() {
        for child in children {
            visible_segments(child, out);
        }
    }
}
