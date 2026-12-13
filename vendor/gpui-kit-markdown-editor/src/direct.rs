//! Direct projection of the editing model into the shared renderer's
//! `BlockNode`s (design §7.3): no Markdown round trip, so no render-mode
//! placeholders and no re-parse of a whole list for an edit inside it.
//! Every text leaf (paragraph, heading, code block, table cell) gets its
//! `BlockId` as `editor_key`.

use std::collections::HashMap;

use super::{
    document::{AtomData, BlockContent, EditorDocument},
    id::BlockId,
    inline::{InlineAtom, InlineText},
    kind::BlockKindData,
};
use gpui_kit::base::text::editor_host::{
    BlockNode, BlockState, CodeBlock, InlineNode, Paragraph, Span, Table,
};

/// Live image size preview during a drag, injected into projection without
/// mutating the document AST or undo history.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ImageResizeOverride {
    pub(crate) block: BlockId,
    pub(crate) offset: usize,
    pub(crate) width: gpui::Pixels,
    pub(crate) height: gpui::Pixels,
}

/// A paragraph holding `inline`, keyed by `id`.
pub(crate) fn paragraph(inline: &InlineText, id: BlockId, placeholders: bool) -> Paragraph {
    paragraph_with_image_override(inline, id, placeholders, None)
}

pub(crate) fn paragraph_with_image_override(
    inline: &InlineText,
    id: BlockId,
    placeholders: bool,
    image_override: Option<ImageResizeOverride>,
) -> Paragraph {
    let mut paragraph = Paragraph::default();
    let mut backgrounds: Vec<(std::ops::Range<usize>, gpui::Hsla)> = Vec::new();
    for (range, mark, atom) in inline.pieces() {
        let mut mark = mark.clone();
        if let Some(color) = mark.highlight.take() {
            if let Some((previous, previous_color)) = backgrounds.last_mut()
                && *previous_color == color && previous.end == range.start
            {
                previous.end = range.end;
            } else {
                backgrounds.push((range.clone(), color));
            }
        }
        match atom {
            Some(InlineAtom::Image(image)) if placeholders => {
                paragraph.push(image_placeholder(image).marks(vec![(0..1, mark)]))
            }
            Some(InlineAtom::Image(image)) => {
                let mut image = image.clone();
                if let Some(ov) = image_override
                    && ov.block == id
                    && ov.offset == range.start
                {
                    image.width = Some(ov.width.into());
                    image.height = Some(ov.height.into());
                }
                paragraph.push(InlineNode::image(image));
            }
            Some(InlineAtom::Custom(node)) => {
                let node = InlineNode::custom(node.clone());
                let len = node.text().len();
                paragraph.push(node.marks(vec![(0..len, mark)]));
            }
            None => {
                let text = &inline.text()[range];
                paragraph.push(
                    InlineNode::new(text.to_string()).marks(vec![(0..text.len(), mark)]),
                );
            }
        }
    }
    paragraph.with_leaf_key_and_mark_backgrounds(id.as_u64(), backgrounds)
}

/// An image atom shown as its alt text, never loading the image. It is a
/// custom inline object without a renderer, which draws its text fallback and
/// stays one atomic caret and selection unit.
fn image_placeholder(image: &gpui_kit::base::text::editor_host::ImageNode) -> InlineNode {
    let label: gpui::SharedString = image
        .alt
        .clone()
        .filter(|alt| !alt.is_empty())
        .unwrap_or_else(|| "Image".into());
    InlineNode::custom(
        gpui_kit::base::text::MarkdownNode::new("image-placeholder", ())
            .text(label.clone())
            .accessibility_label(label),
    )
}

/// Project one block (and its subtree), uncached.
#[cfg(test)]
pub(crate) fn project_block(doc: &EditorDocument, id: BlockId) -> Option<BlockNode> {
    NodeCache::default().node(doc, id)
}

/// Per-node projection cache (design §7.3). Every block and table row is
/// cached under its id with the block revision it was built at; `touch`
/// bubbles revisions to ancestors, so an edit rebuilds only the path from
/// the edited leaf to its top-level block and reuses every other subtree
/// (sharing its retained `InlineState`s).
#[derive(Default)]
pub(crate) struct NodeCache {
    /// Present image atoms as text placeholders: nothing is resolved,
    /// decoded or loaded (`ImagePolicy::Placeholder`).
    pub(crate) placeholders: bool,
    pub(crate) image_override: Option<ImageResizeOverride>,
    nodes: HashMap<BlockId, (u64, BlockNode)>,
    rows: HashMap<BlockId, (u64, Vec<Paragraph>)>,
    /// Nodes and rows built (not reused), for the perf tests (D9).
    pub(crate) built: usize,
}

impl NodeCache {
    /// Drop entries of blocks that left the document, once the cache has
    /// grown well past the document (amortized O(1) per pass).
    pub(crate) fn collect_garbage(&mut self, doc: &EditorDocument) {
        if self.nodes.len() + self.rows.len() > 2 * doc.len() + 64 {
            self.nodes.retain(|id, _| doc.get(*id).is_some());
            self.rows.retain(|id, _| doc.get(*id).is_some());
        }
    }

    pub(crate) fn invalidate_path(&mut self, path: &[BlockId]) {
        for id in path {
            self.nodes.remove(id);
            self.rows.remove(id);
        }
    }

    /// Drop cached child nodes/rows whose top-level ancestor is no longer in `live_tops`.
    pub(crate) fn retain_for_tops(
        &mut self,
        doc: &EditorDocument,
        live_tops: &std::collections::HashSet<BlockId>,
    ) {
        self.nodes.retain(|id, _| {
            doc.top_level_ancestor(*id)
                .is_some_and(|top| live_tops.contains(&top))
        });
        self.rows.retain(|id, _| {
            doc.top_level_ancestor(*id)
                .is_some_and(|top| live_tops.contains(&top))
        });
    }

    pub(crate) fn clear(&mut self) {
        self.nodes.clear();
        self.rows.clear();
    }

    /// Project a top-level block without duplicating it in `self.nodes`
    /// (`ProjectionCache::by_id` already caches top-level `ProjectedBlock`s).
    pub(crate) fn top_node(&mut self, doc: &EditorDocument, id: BlockId) -> Option<BlockNode> {
        let node = self.build(doc, id)?;
        self.built += 1;
        Some(node)
    }

    /// Project only one visible chunk of a long top-level list. Item nodes keep
    /// their per-id cache, while the list wrapper is rebuilt for the chunk.
    pub(crate) fn list_chunk(
        &mut self,
        doc: &EditorDocument,
        id: BlockId,
        range: std::ops::Range<usize>,
    ) -> Option<BlockNode> {
        let entry = doc.get(id)?;
        let BlockKindData::List { ordered, start } = &entry.kind else {
            return self.node(doc, id);
        };
        let children = doc.children(id).get(range)?;
        let children = children
            .iter()
            .filter_map(|child| self.node(doc, *child))
            .collect();
        self.built += 1;
        Some(BlockNode::List {
            children,
            ordered: *ordered,
            start: *start,
            span: None,
        })
    }

    pub(crate) fn node(&mut self, doc: &EditorDocument, id: BlockId) -> Option<BlockNode> {
        let revision = doc.block_revision(id);
        let node = match self.nodes.get(&id) {
            Some((rev, node)) if *rev == revision => node.clone(),
            _ => {
                let node = self.build(doc, id)?;
                self.built += 1;
                self.nodes.insert(id, (revision, node.clone()));
                node
            }
        };
        Some(node)
    }

    fn row(&mut self, doc: &EditorDocument, id: BlockId) -> Vec<Paragraph> {
        let revision = doc.block_revision(id);
        match self.rows.get(&id) {
            Some((rev, row)) if *rev == revision => row.clone(),
            _ => {
                self.built += 1;
                let row: Vec<Paragraph> = doc
                    .children(id)
                    .iter()
                    .map(|cell| match doc.inline(*cell) {
                        Some(inline) => paragraph_with_image_override(
                            inline,
                            *cell,
                            self.placeholders,
                            self.image_override,
                        ),
                        None => paragraph(&InlineText::new(), *cell, self.placeholders),
                    })
                    .collect();
                self.rows.insert(id, (revision, row.clone()));
                row
            }
        }
    }

    fn build(&mut self, doc: &EditorDocument, id: BlockId) -> Option<BlockNode> {
        let entry = doc.get(id)?;
        let children = |this: &mut Self| -> Vec<BlockNode> {
            doc.children(id)
                .iter()
                .filter_map(|child| this.node(doc, *child))
                .collect()
        };
        let inline = || match &entry.content {
            BlockContent::Inline(inline) => paragraph_with_image_override(
                inline,
                id,
                self.placeholders,
                self.image_override,
            ),
            _ => paragraph(&InlineText::new(), id, self.placeholders),
        };
        Some(match &entry.kind {
            BlockKindData::Root => BlockNode::Root {
                children: children(self),
                span: None,
            },
            BlockKindData::Paragraph => BlockNode::Paragraph(inline()),
            BlockKindData::Heading { level } => BlockNode::Heading {
                level: *level,
                children: inline(),
                span: None,
            },
            BlockKindData::Blockquote => BlockNode::Blockquote {
                children: children(self),
                span: None,
            },
            BlockKindData::Alert { name } => {
                let mut blocks = children(self);
                if doc.children(id).len() == 1
                    && doc.inline(doc.children(id)[0]).is_some_and(|text| text.is_empty())
                {
                    // Keep an empty editable paragraph visible inside a surface.
                    blocks.push(BlockNode::List { children: Vec::new(), ordered: false, start: None, span: None });
                }
                BlockNode::Surface { name: name.clone(), children: blocks, span: None }
            },
            BlockKindData::Fold { .. } => BlockNode::Root {
                children: children(self),
                span: None,
            },
            BlockKindData::FootnoteSection => BlockNode::List {
                children: children(self),
                ordered: true,
                start: Some(1),
                span: None,
            },
            BlockKindData::Footnote { .. } => BlockNode::ListItem {
                children: children(self),
                spread: true,
                checked: None,
                task_marker: None,
                span: None,
            },
            BlockKindData::List { ordered, start } => BlockNode::List {
                children: children(self),
                ordered: *ordered,
                start: *start,
                span: None,
            },
            BlockKindData::ListItem { checked, spread } => BlockNode::ListItem {
                children: children(self),
                spread: *spread,
                checked: *checked,
                task_marker: None,
                span: None,
            },
            BlockKindData::CodeBlock { lang, meta } => {
                let code = match &entry.content {
                    BlockContent::Plain(code) => code.clone(),
                    _ => String::new(),
                };
                let code = CodeBlock::new(code.into(), lang.clone(), None::<Span>)
                    .with_meta(meta.clone())
                    .with_leaf_key(id.as_u64());
                BlockNode::CodeBlock(code)
            }
            BlockKindData::FrontMatter { .. } => {
                let yaml = match &entry.content {
                    BlockContent::Plain(yaml) => yaml.clone(),
                    _ => String::new(),
                };
                let code = CodeBlock::new(yaml.into(), Some("yaml".into()), None::<Span>)
                    .with_leaf_key(id.as_u64());
                BlockNode::CodeBlock(code)
            }
            BlockKindData::Table { aligns } => BlockNode::Table(Table::new(
                doc.children(id)
                    .iter()
                    .map(|row| self.row(doc, *row))
                    .collect(),
                aligns.clone(),
            )),
            BlockKindData::HtmlTable(_) => BlockNode::Custom {
                node: super::html_table_model::project(doc, id, self.placeholders),
                state: BlockState::default(),
            },
            BlockKindData::TableRow | BlockKindData::TableCell
            | BlockKindData::HtmlTableRow(_) | BlockKindData::HtmlTableCell(_) => return None,
            BlockKindData::Columns => BlockNode::Surface {
                name: format!("editor-columns-{}", id.as_u64()).into(),
                children: children(self),
                span: None,
            },
            BlockKindData::Column { .. } => BlockNode::Surface {
                name: format!("editor-column-{}", id.as_u64()).into(),
                children: children(self),
                span: None,
            },
            BlockKindData::HorizontalRule => BlockNode::HorizontalRule { span: None },
            BlockKindData::Break { html } => BlockNode::Break {
                html: *html,
                span: None,
            },
            BlockKindData::Custom => match &entry.content {
                BlockContent::Atom(AtomData::Custom(node)) => BlockNode::Custom {
                    node: node.clone(),
                    state: BlockState::default(),
                },
                _ => BlockNode::Unknown,
            },
            BlockKindData::Definition {
                identifier,
                url,
                title,
            } => BlockNode::Definition {
                identifier: identifier.clone(),
                url: url.clone(),
                title: title.clone(),
                span: None,
            },
            BlockKindData::Unknown => BlockNode::Unknown,
        })
    }
}
