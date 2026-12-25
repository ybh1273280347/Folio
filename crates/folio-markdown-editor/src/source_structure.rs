//! Structural commands move the spelling of surviving paragraphs with their IDs.
use super::{
    document::EditorDocument,
    id::{BlockId, FastMap},
    kind::{BlockKindData as Kind, FoldSyntax},
    source::SourceDocument,
    source_edit::{join_paragraphs, split_paragraph},
    step::Step,
    transaction::{EditOrigin, Transaction},
};

#[derive(Clone, Debug)]
pub(crate) struct Container {
    pub id: BlockId,
    kind: Kind,
    leaves: Vec<BlockId>,
}

impl Container {
    // Capture order before detaching anything. The transaction already owns
    // the text deltas, so no second copy of the paragraphs is needed.
    pub fn capture(doc: &EditorDocument, id: BlockId) -> Option<Self> {
        let kind = doc.kind(id)?;
        let mut leaves = Vec::new();
        match kind {
            Kind::List { .. } => list_leaves(doc, id, &mut leaves)?,
            Kind::Blockquote
            | Kind::Alert { .. }
            | Kind::Fold {
                syntax: FoldSyntax::Alert { .. },
                ..
            } => {
                for &child in doc.children(id) {
                    if !matches!(doc.kind(child), Some(Kind::Paragraph)) {
                        return None;
                    }
                    leaves.push(child);
                }
            }
            _ => return None,
        }
        Some(Self {
            id,
            kind: kind.clone(),
            leaves,
        })
    }
}

fn list_leaves(doc: &EditorDocument, list: BlockId, out: &mut Vec<BlockId>) -> Option<()> {
    for &item in doc.children(list) {
        let (&first, rest) = doc.children(item).split_first()?;
        if !matches!(doc.kind(first), Some(Kind::Paragraph)) {
            return None;
        }
        out.push(first);
        for &child in rest {
            if !matches!(doc.kind(child), Some(Kind::List { .. })) {
                return None;
            }
            list_leaves(doc, child, out)?;
        }
    }
    Some(())
}

#[derive(Clone, Default)]
struct Item {
    origin: Option<BlockId>,
    start: usize,
    marker: String,
    task: String,
    body: String,
}

fn read_list(raw: &str, items: &mut Vec<Item>) -> Option<()> {
    use markdown::mdast::Node;
    fn visit(node: &Node, raw: &str, items: &mut Vec<Item>) -> Option<()> {
        if let Node::ListItem(item) = node {
            if item
                .children
                .first()
                .is_some_and(|node| !matches!(node, Node::Paragraph(_)))
            {
                return None;
            }
            let pos = item.position.as_ref()?;
            let start = pos.start.offset;
            let end = item
                .children
                .first()
                .and_then(Node::position)
                .map_or(pos.end.offset, |p| p.end.offset);
            let line = &raw[start..end];
            let digits = line.bytes().take_while(u8::is_ascii_digit).count();
            let rest = line.get(digits + 1..)?.trim_start_matches([' ', '\t']);
            let marker = &line[..line.len() - rest.len()];
            let body = if item.checked.is_some() || matches!(rest, "[ ] " | "[x] " | "[X] ") {
                rest.get(3..)?.trim_start_matches([' ', '\t'])
            } else {
                rest
            };
            items.push(Item {
                origin: None,
                start: end - body.len(),
                marker: marker.to_owned(),
                task: rest[..rest.len() - body.len()].to_owned(),
                body: body.to_owned(),
            });
        }
        if let Some(children) = node.children() {
            for child in children {
                visit(child, raw, items)?;
            }
        }
        Some(())
    }
    let root = markdown::to_mdast(raw, &markdown::ParseOptions::gfm()).expect("GFM");
    visit(&root, raw, items)
}

// An empty paragraph has no text token to anchor the next keystroke.
pub(super) fn empty_position(
    doc: &EditorDocument,
    unit: BlockId,
    raw: &str,
    block: BlockId,
) -> Option<(usize, &'static str)> {
    let container = Container::capture(doc, unit)?;
    let index = container.leaves.iter().position(|&id| id == block)?;
    if matches!(container.kind, Kind::List { .. }) {
        let mut parsed = Vec::new();
        read_list(raw, &mut parsed)?;
        let item = parsed.get(index)?;
        if parsed.len() != container.leaves.len() || !item.body.is_empty() {
            return None;
        }
        let at = item.start
            + raw[item.start..]
                .bytes()
                .take_while(|c| matches!(c, b' ' | b'\t'))
                .count();
        return Some((
            at,
            if raw[..at].ends_with([' ', '\t']) {
                ""
            } else {
                " "
            },
        ));
    }
    let mut offset = 0;
    let mut lines = raw.split_inclusive('\n');
    if !matches!(container.kind, Kind::Blockquote) {
        offset += lines.next()?.len();
    }
    let mut paragraph = usize::from(matches!(container.kind, Kind::Fold { .. }));
    let mut first = true;
    for line in lines {
        let content = line.trim_end_matches(['\r', '\n']);
        if first && paragraph == index && content.trim() == ">" {
            return Some((
                offset + content.len(),
                if content.ends_with('>') { " " } else { "" },
            ));
        }
        if !first && content.trim() == ">" {
            paragraph += 1;
            first = true;
        } else {
            first = false;
        }
        offset += line.len();
    }
    None
}

fn write_list(
    doc: &EditorDocument,
    list: BlockId,
    items: &FastMap<BlockId, Item>,
    indent: &str,
    nl: &str,
) -> Option<String> {
    let Kind::List { ordered, start } = doc.kind(list)? else {
        return None;
    };
    // Mixed bullet characters create separate lists on reopen. Adopt the
    // destination's delimiter when an item comes from a different list.
    let delimiter = doc
        .children(list)
        .iter()
        .filter_map(|item| {
            let original = items.get(doc.children(*item).first()?)?;
            let marker = &original.marker;
            let ch = marker
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .chars()
                .next()?;
            (matches!(ch, '.' | ')') == *ordered).then_some((original.origin != Some(list), ch))
        })
        .min_by_key(|(moved, _)| *moved)
        .map(|(_, ch)| ch)
        .unwrap_or(if *ordered { '.' } else { '-' });
    let mut lines = Vec::new();
    for (i, &item) in doc.children(list).iter().enumerate() {
        let (&leaf, nested) = doc.children(item).split_first()?;
        let original = items.get(&leaf)?;
        let mut marker = if *ordered {
            (start.unwrap_or(1) as usize + i).to_string()
        } else {
            String::new()
        };
        marker.push(delimiter);
        let spacing = original
            .marker
            .trim_start_matches(|c: char| !c.is_whitespace());
        marker.push_str(if spacing.is_empty() { " " } else { spacing });
        let task = match doc.kind(item)? {
            Kind::ListItem {
                checked: Some(on), ..
            } => {
                if !original.task.is_empty() && original.task.starts_with("[ ]") != *on {
                    original.task.as_str()
                } else if *on {
                    "[x] "
                } else {
                    "[ ] "
                }
            }
            _ => "",
        };
        lines.push(format!("{indent}{marker}{task}{}", original.body));
        for &child in nested {
            let deeper = format!("{indent}{}", " ".repeat(marker.len()));
            lines.push(write_list(doc, child, items, &deeper, nl)?);
        }
    }
    Some(lines.join(nl))
}

fn read_quote(
    container: &Container,
    raw: &str,
    nl: &str,
    items: &mut FastMap<BlockId, Item>,
) -> Option<String> {
    let mut header = None;
    let mut bodies = Vec::new();
    let mut current = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        let line = line
            .trim_start()
            .strip_prefix('>')
            .map_or(line, |s| s.strip_prefix(' ').unwrap_or(s));
        if i == 0 && !matches!(container.kind, Kind::Blockquote) {
            if matches!(container.kind, Kind::Fold { .. }) {
                let end = line.find(']')?;
                let rest = line.get(end + 2..)?;
                let title = rest.trim_start();
                header = Some(&line[..line.len() - title.len()]);
                bodies.push(title.to_owned());
            } else {
                header = Some(line);
            }
        } else if line.is_empty() {
            bodies.push(current.join(nl));
            current.clear();
        } else {
            current.push(line);
        }
    }
    bodies.push(current.join(nl));
    if bodies.len() != container.leaves.len() {
        return None;
    }
    for (&id, body) in container.leaves.iter().zip(bodies) {
        items.insert(
            id,
            Item {
                body,
                ..Default::default()
            },
        );
    }
    header.map(str::to_owned)
}

fn write_quote(
    doc: &EditorDocument,
    root: BlockId,
    items: &FastMap<BlockId, Item>,
    header: Option<&String>,
    nl: &str,
) -> Option<String> {
    let mut bodies = doc
        .children(root)
        .iter()
        .map(|id| items.get(id).map(|i| i.body.as_str()));
    let mut lines = Vec::new();
    if !matches!(doc.kind(root)?, Kind::Blockquote) {
        let head = header?;
        let title = if matches!(doc.kind(root)?, Kind::Fold { .. }) {
            bodies.next()??
        } else {
            ""
        };
        lines.push(format!("> {head}{title}"));
    }
    for (i, body) in bodies.enumerate() {
        if i > 0 {
            lines.push(">".to_owned());
        }
        lines.extend(body?.split(nl).map(|line| {
            if line.is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        }));
    }
    Some(lines.join(nl))
}

fn split_item(
    doc: &EditorDocument,
    tx: &Transaction,
    items: &mut FastMap<BlockId, Item>,
) -> Option<()> {
    let super::BlockSelection::Text { anchor, .. } = tx.selection_before else {
        return None;
    };
    let super::BlockSelection::Text { head, .. } = tx.selection_after else {
        return None;
    };
    let item = items.get_mut(&anchor.block)?;
    let (left, body) = split_paragraph(doc, anchor.block, &item.body, doc.inline(head.block)?)?;
    item.body = left;
    let next = Item {
        body,
        ..item.clone()
    };
    items.insert(head.block, next);
    Some(())
}

pub(super) fn plan(
    source: &SourceDocument,
    doc: &EditorDocument,
    tx: &Transaction,
) -> FastMap<BlockId, String> {
    let mut fragments = FastMap::default();
    // Only structural operations with known text semantics may reuse bodies.
    // Paste, range deletion and input rules must apply their actual text edits.
    match tx.origin {
        EditOrigin::Command("split_block") if tx.selection_before.is_collapsed() => {}
        EditOrigin::Command(
            "indent" | "outdent" | "move_blocks" | "move_list_item" | "lift_list_item"
            | "exit_list" | "blockquote" | "unquote" | "exit_quote" | "lift_quote"
            | "lift_paragraph" | "toggle_list",
        ) if tx
            .steps
            .iter()
            .all(|s| !matches!(s, Step::ReplaceText { .. } | Step::ReplacePlain { .. })) => {}
        EditOrigin::Backspace | EditOrigin::DeleteForward if matches!(tx.steps.as_slice(), [Step::RemoveBlocks { .. }, Step::ReplaceText { range, .. }, ..] if range.is_empty()) =>
            {}
        _ => return fragments,
    }
    let mut items = FastMap::default();
    let mut headers = FastMap::default();
    let nl = source.line_ending();
    // A drag may span two lists. Collect both before resolving their new order.
    for container in &tx.containers {
        let Some(raw) = source.fragment(container.id) else {
            continue;
        };
        if matches!(container.kind, Kind::List { .. }) {
            let mut parsed = Vec::new();
            if read_list(&raw, &mut parsed).is_some() && parsed.len() == container.leaves.len() {
                for (&id, mut item) in container.leaves.iter().zip(parsed) {
                    item.origin = Some(container.id);
                    items.insert(id, item);
                }
            }
        } else if let Some(header) = read_quote(container, &raw, nl, &mut items) {
            headers.insert(container.id, header);
        }
    }
    match tx.origin {
        EditOrigin::Command("split_block") => {
            if let super::BlockSelection::Text { anchor, .. } = tx.selection_before
                && matches!(doc.kind(anchor.block), Some(Kind::Paragraph))
                && let Some(body) = source.fragment(anchor.block)
            {
                items.insert(
                    anchor.block,
                    Item {
                        body,
                        ..Default::default()
                    },
                );
            }
            if split_item(doc, tx, &mut items).is_none() {
                return fragments;
            }
        }
        EditOrigin::Backspace | EditOrigin::DeleteForward => {
            let Step::ReplaceText { block, .. } = &tx.steps[1] else {
                unreachable!()
            };
            let Some(Step::InsertBlocks { blocks, .. }) = tx.inverse.last() else {
                return fragments;
            };
            let [removed] = blocks.as_slice() else {
                return fragments;
            };
            if !matches!(removed.kind, Kind::Paragraph) {
                return fragments;
            }
            let Some(right) = items
                .remove(&removed.id)
                .map(|i| i.body)
                .or_else(|| source.fragment(removed.id))
            else {
                return fragments;
            };
            if let Some(left) = items.get_mut(block) {
                join_paragraphs(doc, &mut left.body, right);
            } else if let Some(mut left) = source.fragment(*block) {
                join_paragraphs(doc, &mut left, right);
                fragments.insert(*block, left);
            }
        }
        EditOrigin::Command("blockquote" | "toggle_list") => {
            if let super::BlockSelection::Text { anchor, .. } = tx.selection_before
                && let Some(body) = source.fragment(anchor.block)
            {
                items.insert(
                    anchor.block,
                    Item {
                        body,
                        ..Default::default()
                    },
                );
            }
        }
        _ => {}
    }
    let mut roots = Vec::new();
    for &leaf in items.keys() {
        if let Some(root) = doc.top_level_ancestor(leaf)
            && !roots.contains(&root)
        {
            roots.push(root);
        }
    }
    for root in roots {
        let value = match doc.kind(root) {
            Some(Kind::Paragraph) => items.get(&root).map(|i| i.body.clone()),
            Some(Kind::List { .. }) => write_list(doc, root, &items, "", nl),
            Some(Kind::Blockquote | Kind::Alert { .. } | Kind::Fold { .. }) => {
                write_quote(doc, root, &items, headers.get(&root), nl)
            }
            _ => None,
        };
        if let Some(value) = value {
            fragments.insert(root, value);
        }
    }
    fragments
}
