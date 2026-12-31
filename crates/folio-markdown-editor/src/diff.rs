//! Read-only WYSIWYG Markdown diff projection for history preview.
//!
//! Aligns top-level blocks between a `base` document and a `target` document,
//! merges inline edits into single rendered blocks with soft added/removed
//! highlight and strikethrough marks, and tracks exact source byte ranges so
//! callers can patch original Markdown bytes without round-tripping.

use std::{
    borrow::Cow,
    collections::HashMap,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{App, Hsla, SharedString, Window, rgb, rgba};
use gpui_kit::base::text::editor_host::TextMark;
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

use super::{
    document::{BlockContent, EditorDocument},
    editor::BlockEditorModel,
    id::BlockId,
    inline::{ATOM_CHAR, InlineAtom, InlineText},
    kind::BlockKindData,
    step::DetachedBlock,
};

/// High-level classification of one change unit in a WYSIWYG diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffChangeKind {
    Added,
    Removed,
    Modified,
}

/// Visual decoration kind attached to a rendered top-level block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffBlockKind {
    Added,
    Removed,
    Modified,
}

/// One navigable change unit in the merged WYSIWYG diff document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffChange {
    pub index: usize,
    pub kind: DiffChangeKind,
    /// Primary top-level block id in the merged document for viewport jumps.
    pub block: BlockId,
    /// Byte range in `base` Markdown (empty for pure insertions).
    pub base_range: Range<usize>,
    /// Byte range in `target` Markdown (empty for pure deletions).
    pub target_range: Range<usize>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DiffBlockDecoration {
    pub(crate) kind: DiffBlockKind,
    pub(crate) change_index: usize,
}

/// Hover action button rendered on changed blocks in read-only WYSIWYG diff mode.
#[derive(Clone)]
pub struct DiffBlockAction {
    pub label: SharedString,
    pub on_click: Arc<dyn Fn(usize, &mut Window, &mut App) + Send + Sync>,
}

/// Read-only diff decoration state attached to `BlockEditorState`.
#[derive(Clone)]
pub(crate) struct DiffOverlay {
    pub(crate) blocks: HashMap<BlockId, DiffBlockDecoration>,
    pub(crate) active_change: Option<usize>,
    pub(crate) is_dark: bool,
    pub(crate) action: Option<DiffBlockAction>,
}

impl DiffOverlay {
    pub(crate) fn palette(&self) -> DiffPalette {
        DiffPalette::for_mode(self.is_dark)
    }
}

/// Theme-adaptive, low-saturation editorial colors for WYSIWYG diff marks and frames.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DiffPalette {
    pub(crate) added_bg: Hsla,
    pub(crate) added_fg: Hsla,
    pub(crate) removed_bg: Hsla,
    pub(crate) removed_fg: Hsla,
    pub(crate) added_block_bg: Hsla,
    pub(crate) added_block_border: Hsla,
    pub(crate) removed_block_bg: Hsla,
    pub(crate) removed_block_border: Hsla,
    pub(crate) modified_block_border: Hsla,
    pub(crate) active_border: Hsla,
    pub(crate) active_bg: Hsla,
}

impl DiffPalette {
    pub(crate) fn for_mode(is_dark: bool) -> Self {
        if is_dark {
            Self {
                added_bg: rgba(0x22c55e33).into(),
                added_fg: rgb(0x86efac).into(),
                removed_bg: rgba(0xef44442e).into(),
                removed_fg: rgb(0xfca5a5).into(),
                added_block_bg: rgba(0x22c55e18).into(),
                added_block_border: rgba(0x4ade8048).into(),
                removed_block_bg: rgba(0xef444416).into(),
                removed_block_border: rgba(0xf8717148).into(),
                modified_block_border: rgba(0x58a6ff3d).into(),
                active_border: rgb(0x58a6ff).into(),
                active_bg: rgba(0x58a6ff12).into(),
            }
        } else {
            Self {
                added_bg: rgba(0x22c55e26).into(),
                added_fg: rgb(0x166534).into(),
                removed_bg: rgba(0xef44441f).into(),
                removed_fg: rgb(0xb91c1c).into(),
                added_block_bg: rgba(0x22c55e11).into(),
                added_block_border: rgba(0x16a34a42).into(),
                removed_block_bg: rgba(0xef44440e).into(),
                removed_block_border: rgba(0xdc26263d).into(),
                modified_block_border: rgba(0x2383e235).into(),
                active_border: rgb(0x2383e2).into(),
                active_bg: rgba(0x2383e20a).into(),
            }
        }
    }
}

pub(crate) struct BuiltDiff {
    pub(crate) doc: EditorDocument,
    pub(crate) overlay: DiffOverlay,
    pub(crate) changes: Vec<DiffChange>,
}

/// Build a merged read-only WYSIWYG document comparing `base_markdown` → `target_markdown`.
pub(crate) fn build_diff_document(
    base_markdown: &str,
    target_markdown: &str,
    extensions: std::sync::Arc<gpui_kit::base::text::MarkdownExtensions>,
    is_dark: bool,
) -> Result<BuiltDiff, SharedString> {
    let base_model = BlockEditorModel::from_markdown(base_markdown, (*extensions).clone())?;
    let target_model = BlockEditorModel::from_markdown(target_markdown, (*extensions).clone())?;
    let palette = DiffPalette::for_mode(is_dark);

    let base_ranges = base_model.source.block_ranges();
    let target_ranges = target_model.source.block_ranges();
    let base_children = base_model.doc.children(base_model.doc.root);
    let target_children = target_model.doc.children(target_model.doc.root);

    let base_keys: Vec<String> = base_children
        .iter()
        .map(|&id| block_diff_key(&base_model.doc, id, base_markdown, base_ranges.get(&id)))
        .collect();
    let target_keys: Vec<String> = target_children
        .iter()
        .map(|&id| block_diff_key(&target_model.doc, id, target_markdown, target_ranges.get(&id)))
        .collect();

    let deadline = Some(Instant::now() + Duration::from_millis(120));
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &base_keys, &target_keys, deadline);

    let mut doc = EditorDocument::empty(extensions);
    let root = doc.root;
    doc.detach(root, 0);

    let mut decorations = HashMap::new();
    let mut changes = Vec::new();
    let mut attach_ix = 0usize;

    let mut push_block = |doc: &mut EditorDocument,
                          block: DetachedBlock,
                          decor: Option<DiffBlockDecoration>|
     -> BlockId {
        let id = block.id;
        doc.attach(root, attach_ix, block);
        attach_ix += 1;
        if let Some(decor) = decor {
            decorations.insert(id, decor);
        }
        id
    };

    for op in ops {
        match op {
            DiffOp::Equal {
                new_index, len, ..
            } => {
                for &tid in &target_children[new_index..new_index + len] {
                    let cloned = clone_detached(&target_model.doc, tid, MarkOverlay::None);
                    push_block(&mut doc, cloned, None);
                }
            }
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => {
                let change_index = changes.len();
                let base_at = insertion_offset(base_children, old_index, &base_ranges, base_markdown.len());
                let target_range = span_of_blocks(
                    &target_children[new_index..new_index + new_len],
                    &target_ranges,
                    target_markdown.len(),
                );
                let mut first_block = None;
                for &tid in &target_children[new_index..new_index + new_len] {
                    let cloned = clone_detached(&target_model.doc, tid, MarkOverlay::Added(palette));
                    let id = push_block(
                        &mut doc,
                        cloned,
                        Some(DiffBlockDecoration {
                            kind: DiffBlockKind::Added,
                            change_index,
                        }),
                    );
                    first_block.get_or_insert(id);
                }
                if let Some(block) = first_block {
                    changes.push(DiffChange {
                        index: change_index,
                        kind: DiffChangeKind::Added,
                        block,
                        base_range: base_at..base_at,
                        target_range,
                    });
                }
            }
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => {
                let change_index = changes.len();
                let base_range = span_of_blocks(
                    &base_children[old_index..old_index + old_len],
                    &base_ranges,
                    base_markdown.len(),
                );
                let target_at = insertion_offset(target_children, new_index, &target_ranges, target_markdown.len());
                let mut first_block = None;
                for &bid in &base_children[old_index..old_index + old_len] {
                    let cloned = clone_detached(&base_model.doc, bid, MarkOverlay::Removed(palette));
                    let id = push_block(
                        &mut doc,
                        cloned,
                        Some(DiffBlockDecoration {
                            kind: DiffBlockKind::Removed,
                            change_index,
                        }),
                    );
                    first_block.get_or_insert(id);
                }
                if let Some(block) = first_block {
                    changes.push(DiffChange {
                        index: change_index,
                        kind: DiffChangeKind::Removed,
                        block,
                        base_range,
                        target_range: target_at..target_at,
                    });
                }
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let old_slice = &base_children[old_index..old_index + old_len];
                let new_slice = &target_children[new_index..new_index + new_len];
                let change_index = changes.len();
                let base_range = span_of_blocks(old_slice, &base_ranges, base_markdown.len());
                let target_range = span_of_blocks(new_slice, &target_ranges, target_markdown.len());

                let mut first_block = None;
                let pair_count = old_len.min(new_len);
                let can_pair_all = old_len == new_len
                    && old_slice
                        .iter()
                        .zip(new_slice.iter())
                        .all(|(&o, &n)| blocks_inline_mergeable(&base_model.doc, o, &target_model.doc, n));

                if can_pair_all {
                    for (&oid, &nid) in old_slice.iter().zip(new_slice.iter()) {
                        let merged = merge_compatible_block(
                            &base_model.doc,
                            oid,
                            &target_model.doc,
                            nid,
                            palette,
                        );
                        let id = push_block(
                            &mut doc,
                            merged,
                            Some(DiffBlockDecoration {
                                kind: DiffBlockKind::Modified,
                                change_index,
                            }),
                        );
                        first_block.get_or_insert(id);
                    }
                } else if pair_count == 1
                    && old_len <= 2
                    && new_len <= 2
                    && blocks_inline_mergeable(&base_model.doc, old_slice[0], &target_model.doc, new_slice[0])
                {
                    let merged = merge_compatible_block(
                        &base_model.doc,
                        old_slice[0],
                        &target_model.doc,
                        new_slice[0],
                        palette,
                    );
                    let id = push_block(
                        &mut doc,
                        merged,
                        Some(DiffBlockDecoration {
                            kind: DiffBlockKind::Modified,
                            change_index,
                        }),
                    );
                    first_block.get_or_insert(id);
                    for &oid in &old_slice[1..] {
                        let cloned = clone_detached(&base_model.doc, oid, MarkOverlay::Removed(palette));
                        push_block(
                            &mut doc,
                            cloned,
                            Some(DiffBlockDecoration {
                                kind: DiffBlockKind::Removed,
                                change_index,
                            }),
                        );
                    }
                    for &nid in &new_slice[1..] {
                        let cloned = clone_detached(&target_model.doc, nid, MarkOverlay::Added(palette));
                        push_block(
                            &mut doc,
                            cloned,
                            Some(DiffBlockDecoration {
                                kind: DiffBlockKind::Added,
                                change_index,
                            }),
                        );
                    }
                } else {
                    for &oid in old_slice {
                        let cloned = clone_detached(&base_model.doc, oid, MarkOverlay::Removed(palette));
                        let id = push_block(
                            &mut doc,
                            cloned,
                            Some(DiffBlockDecoration {
                                kind: DiffBlockKind::Removed,
                                change_index,
                            }),
                        );
                        first_block.get_or_insert(id);
                    }
                    for &nid in new_slice {
                        let cloned = clone_detached(&target_model.doc, nid, MarkOverlay::Added(palette));
                        let id = push_block(
                            &mut doc,
                            cloned,
                            Some(DiffBlockDecoration {
                                kind: DiffBlockKind::Added,
                                change_index,
                            }),
                        );
                        first_block.get_or_insert(id);
                    }
                }

                if let Some(block) = first_block {
                    changes.push(DiffChange {
                        index: change_index,
                        kind: DiffChangeKind::Modified,
                        block,
                        base_range,
                        target_range,
                    });
                }
            }
        }
    }

    if doc.children(root).is_empty() {
        doc.attach(root, 0, DetachedBlock::paragraph(InlineText::new()));
    }
    doc.refresh_order();

    let active_change = (!changes.is_empty()).then_some(0);
    Ok(BuiltDiff {
        doc,
        overlay: DiffOverlay {
            blocks: decorations,
            active_change,
            is_dark,
            action: None,
        },
        changes,
    })
}

#[derive(Clone, Copy)]
enum MarkOverlay {
    None,
    Added(DiffPalette),
    Removed(DiffPalette),
}

fn apply_mark_overlay(mark: &TextMark, overlay: MarkOverlay) -> TextMark {
    match overlay {
        MarkOverlay::None => mark.clone(),
        MarkOverlay::Added(p) => mark_added(mark, p),
        MarkOverlay::Removed(p) => mark_removed(mark, p),
    }
}

fn mark_added(mark: &TextMark, palette: DiffPalette) -> TextMark {
    let mut out = mark.clone();
    out.highlight = Some(palette.added_bg);
    out.color = Some(palette.added_fg);
    out
}

fn mark_removed(mark: &TextMark, palette: DiffPalette) -> TextMark {
    let mut out = mark.clone();
    out.highlight = Some(palette.removed_bg);
    out.color = Some(palette.removed_fg);
    out.strikethrough = true;
    out
}

fn clone_detached(doc: &EditorDocument, id: BlockId, overlay: MarkOverlay) -> DetachedBlock {
    let entry = doc.get(id).expect("diff block id exists");
    let block = match &entry.content {
        BlockContent::Children(children) => {
            let cloned_children = children
                .iter()
                .map(|&cid| clone_detached(doc, cid, overlay))
                .collect();
            DetachedBlock::container(entry.kind.clone(), cloned_children)
        }
        BlockContent::Inline(inline) => {
            let mut copy = inline.clone();
            if !matches!(overlay, MarkOverlay::None) && !copy.is_empty() {
                copy.map_marks(0..copy.len(), |m| apply_mark_overlay(m, overlay));
            }
            DetachedBlock::leaf(entry.kind.clone(), BlockContent::Inline(copy))
        }
        BlockContent::Plain(text) => {
            DetachedBlock::leaf(entry.kind.clone(), BlockContent::Plain(text.clone()))
        }
        BlockContent::Atom(atom) => {
            DetachedBlock::leaf(entry.kind.clone(), BlockContent::Atom(atom.clone()))
        }
    };
    block.with_style(entry.style.clone())
}

fn blocks_inline_mergeable(
    old_doc: &EditorDocument,
    old_id: BlockId,
    new_doc: &EditorDocument,
    new_id: BlockId,
) -> bool {
    let (Some(old), Some(new)) = (old_doc.get(old_id), new_doc.get(new_id)) else {
        return false;
    };
    match (&old.content, &new.content) {
        (BlockContent::Inline(_), BlockContent::Inline(_)) => true,
        (BlockContent::Children(_), BlockContent::Children(_)) => matches!(
            (&old.kind, &new.kind),
            (BlockKindData::List { .. }, BlockKindData::List { .. })
                | (BlockKindData::Blockquote, BlockKindData::Blockquote)
                | (BlockKindData::Alert { .. }, BlockKindData::Alert { .. })
        ),
        _ => false,
    }
}

fn merge_compatible_block(
    old_doc: &EditorDocument,
    old_id: BlockId,
    new_doc: &EditorDocument,
    new_id: BlockId,
    palette: DiffPalette,
) -> DetachedBlock {
    let old = old_doc.get(old_id).expect("old block exists");
    let new = new_doc.get(new_id).expect("new block exists");
    match (&old.content, &new.content) {
        (BlockContent::Inline(old_inline), BlockContent::Inline(new_inline)) => {
            let merged = merge_inline_diff(old_inline, new_inline, palette);
            DetachedBlock::leaf(new.kind.clone(), BlockContent::Inline(merged))
                .with_style(new.style.clone())
        }
        (BlockContent::Children(old_kids), BlockContent::Children(new_kids)) => {
            let children = merge_child_sequence(old_doc, old_kids, new_doc, new_kids, palette);
            DetachedBlock::container(new.kind.clone(), children).with_style(new.style.clone())
        }
        _ => clone_detached(new_doc, new_id, MarkOverlay::Added(palette)),
    }
}

fn merge_child_sequence(
    old_doc: &EditorDocument,
    old_kids: &[BlockId],
    new_doc: &EditorDocument,
    new_kids: &[BlockId],
    palette: DiffPalette,
) -> Vec<DetachedBlock> {
    let old_keys: Vec<String> = old_kids
        .iter()
        .map(|&id| subtree_text_key(old_doc, id))
        .collect();
    let new_keys: Vec<String> = new_kids
        .iter()
        .map(|&id| subtree_text_key(new_doc, id))
        .collect();
    let deadline = Some(Instant::now() + Duration::from_millis(50));
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &old_keys, &new_keys, deadline);
    let mut out = Vec::with_capacity(new_kids.len());
    for op in ops {
        match op {
            DiffOp::Equal {
                new_index, len, ..
            } => {
                for &nid in &new_kids[new_index..new_index + len] {
                    out.push(clone_detached(new_doc, nid, MarkOverlay::None));
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                for &nid in &new_kids[new_index..new_index + new_len] {
                    out.push(clone_detached(new_doc, nid, MarkOverlay::Added(palette)));
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                for &oid in &old_kids[old_index..old_index + old_len] {
                    out.push(clone_detached(old_doc, oid, MarkOverlay::Removed(palette)));
                }
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let old_slice = &old_kids[old_index..old_index + old_len];
                let new_slice = &new_kids[new_index..new_index + new_len];
                if old_len == new_len {
                    for (&oid, &nid) in old_slice.iter().zip(new_slice.iter()) {
                        out.push(merge_nested_child(old_doc, oid, new_doc, nid, palette));
                    }
                } else {
                    for &oid in old_slice {
                        out.push(clone_detached(old_doc, oid, MarkOverlay::Removed(palette)));
                    }
                    for &nid in new_slice {
                        out.push(clone_detached(new_doc, nid, MarkOverlay::Added(palette)));
                    }
                }
            }
        }
    }
    out
}

fn merge_nested_child(
    old_doc: &EditorDocument,
    old_id: BlockId,
    new_doc: &EditorDocument,
    new_id: BlockId,
    palette: DiffPalette,
) -> DetachedBlock {
    let old = old_doc.get(old_id).expect("old child exists");
    let new = new_doc.get(new_id).expect("new child exists");
    match (&old.kind, &new.kind, &old.content, &new.content) {
        (
            BlockKindData::ListItem { .. },
            BlockKindData::ListItem { .. },
            BlockContent::Children(old_kids),
            BlockContent::Children(new_kids),
        ) => {
            let children = merge_child_sequence(old_doc, old_kids, new_doc, new_kids, palette);
            DetachedBlock::container(new.kind.clone(), children).with_style(new.style.clone())
        }
        _ if blocks_inline_mergeable(old_doc, old_id, new_doc, new_id) => {
            merge_compatible_block(old_doc, old_id, new_doc, new_id, palette)
        }
        _ => clone_detached(new_doc, new_id, MarkOverlay::Added(palette)),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum InlineTokenKey<'a> {
    Text(&'a str),
    Atom(Cow<'a, str>),
}

struct InlineToken<'a> {
    range: Range<usize>,
    key: InlineTokenKey<'a>,
}

fn tokenize_inline<'a>(inline: &'a InlineText) -> Vec<InlineToken<'a>> {
    let full = inline.text();
    let mut tokens = Vec::with_capacity(full.len() / 3 + 4);
    for (run_range, _mark, atom) in inline.pieces() {
        if let Some(atom) = atom {
            let key = match atom {
                InlineAtom::Image(img) => {
                    Cow::Owned(format!("img:{}:{}", img.url, img.alt.as_deref().unwrap_or("")))
                }
                InlineAtom::Custom(node) => Cow::Owned(format!("custom:{}", node.as_text())),
            };
            tokens.push(InlineToken {
                range: run_range,
                key: InlineTokenKey::Atom(key),
            });
            continue;
        }
        let slice = &full[run_range.clone()];
        let mut cursor = 0usize;
        let bytes = slice.as_bytes();
        while cursor < bytes.len() {
            let ch = slice[cursor..].chars().next().expect("valid utf-8");
            if ch == ATOM_CHAR {
                let len = ch.len_utf8();
                tokens.push(InlineToken {
                    range: run_range.start + cursor..run_range.start + cursor + len,
                    key: InlineTokenKey::Atom(Cow::Borrowed("")),
                });
                cursor += len;
            } else if ch.is_ascii_alphanumeric() || ch == '_' {
                let start = cursor;
                while cursor < bytes.len()
                    && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'_')
                {
                    cursor += 1;
                }
                tokens.push(InlineToken {
                    range: run_range.start + start..run_range.start + cursor,
                    key: InlineTokenKey::Text(&slice[start..cursor]),
                });
            } else if ch.is_whitespace() {
                let start = cursor;
                while cursor < bytes.len() {
                    let next = slice[cursor..].chars().next().expect("valid utf-8");
                    if !next.is_whitespace() {
                        break;
                    }
                    cursor += next.len_utf8();
                }
                tokens.push(InlineToken {
                    range: run_range.start + start..run_range.start + cursor,
                    key: InlineTokenKey::Text(&slice[start..cursor]),
                });
            } else {
                let len = ch.len_utf8();
                tokens.push(InlineToken {
                    range: run_range.start + cursor..run_range.start + cursor + len,
                    key: InlineTokenKey::Text(&slice[cursor..cursor + len]),
                });
                cursor += len;
            }
        }
    }
    tokens
}

fn token_byte_span(tokens: &[InlineToken<'_>], range: Range<usize>) -> Range<usize> {
    if range.is_empty() {
        return 0..0;
    }
    tokens[range.start].range.start..tokens[range.end - 1].range.end
}

pub(crate) fn merge_inline_diff(
    old: &InlineText,
    new: &InlineText,
    palette: DiffPalette,
) -> InlineText {
    let old_tokens = tokenize_inline(old);
    let new_tokens = tokenize_inline(new);
    let old_keys: Vec<&InlineTokenKey<'_>> = old_tokens.iter().map(|t| &t.key).collect();
    let new_keys: Vec<&InlineTokenKey<'_>> = new_tokens.iter().map(|t| &t.key).collect();
    let deadline = Some(Instant::now() + Duration::from_millis(50));
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &old_keys, &new_keys, deadline);

    let mut out = InlineText::new();
    for op in ops {
        match op {
            DiffOp::Equal {
                new_index, len, ..
            } => {
                let span = token_byte_span(&new_tokens, new_index..new_index + len);
                if !span.is_empty() {
                    out.push(new.slice(span));
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                let span = token_byte_span(&old_tokens, old_index..old_index + old_len);
                if !span.is_empty() {
                    let mut seg = old.slice(span);
                    seg.map_marks(0..seg.len(), |m| mark_removed(m, palette));
                    out.push(seg);
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                let span = token_byte_span(&new_tokens, new_index..new_index + new_len);
                if !span.is_empty() {
                    let mut seg = new.slice(span);
                    seg.map_marks(0..seg.len(), |m| mark_added(m, palette));
                    out.push(seg);
                }
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let old_span = token_byte_span(&old_tokens, old_index..old_index + old_len);
                if !old_span.is_empty() {
                    let mut seg = old.slice(old_span);
                    seg.map_marks(0..seg.len(), |m| mark_removed(m, palette));
                    out.push(seg);
                }
                let new_span = token_byte_span(&new_tokens, new_index..new_index + new_len);
                if !new_span.is_empty() {
                    let mut seg = new.slice(new_span);
                    seg.map_marks(0..seg.len(), |m| mark_added(m, palette));
                    out.push(seg);
                }
            }
        }
    }
    out
}

fn block_diff_key(
    doc: &EditorDocument,
    id: BlockId,
    raw_source: &str,
    range: Option<&Range<usize>>,
) -> String {
    if let Some(range) = range
        && range.end <= raw_source.len()
        && raw_source.is_char_boundary(range.start)
        && raw_source.is_char_boundary(range.end)
    {
        return raw_source[range.clone()]
            .trim_end_matches(&['\r', '\n'][..])
            .to_owned();
    }
    subtree_text_key(doc, id)
}

fn subtree_text_key(doc: &EditorDocument, id: BlockId) -> String {
    let mut out = String::new();
    collect_subtree_key(doc, id, &mut out);
    out
}

fn collect_subtree_key(doc: &EditorDocument, id: BlockId, out: &mut String) {
    let Some(entry) = doc.get(id) else {
        return;
    };
    out.push_str(&format!("{:?}:", entry.kind.public()));
    match &entry.content {
        BlockContent::Children(children) => {
            for &cid in children {
                collect_subtree_key(doc, cid, out);
                out.push('\n');
            }
        }
        BlockContent::Inline(inline) => out.push_str(inline.text()),
        BlockContent::Plain(text) => out.push_str(text),
        BlockContent::Atom(_) => out.push_str("<atom>"),
    }
}

fn span_of_blocks(
    ids: &[BlockId],
    ranges: &HashMap<BlockId, Range<usize>>,
    source_len: usize,
) -> Range<usize> {
    let mut start = usize::MAX;
    let mut end = 0usize;
    for id in ids {
        if let Some(r) = ranges.get(id) {
            start = start.min(r.start);
            end = end.max(r.end);
        }
    }
    if start == usize::MAX {
        source_len..source_len
    } else {
        start.min(source_len)..end.min(source_len)
    }
}

fn insertion_offset(
    all_blocks: &[BlockId],
    index: usize,
    ranges: &HashMap<BlockId, Range<usize>>,
    source_len: usize,
) -> usize {
    if let Some(id) = all_blocks.get(index)
        && let Some(r) = ranges.get(id)
    {
        return r.start.min(source_len);
    }
    if index > 0
        && let Some(id) = all_blocks.get(index - 1)
        && let Some(r) = ranges.get(id)
    {
        return r.end.min(source_len);
    }
    source_len
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::base::text::MarkdownExtensions;

    #[test]
    fn inline_heading_diff_merges_removed_and_added_cjk_chars() {
        let built = build_diff_document(
            "# 第二次修改\n\n不变的段落",
            "# 第三次修改\n\n不变的段落",
            std::sync::Arc::new(MarkdownExtensions::default()),
            false,
        )
        .expect("diff builds");

        assert_eq!(built.changes.len(), 1);
        assert_eq!(built.changes[0].kind, DiffChangeKind::Modified);

        let root_children = built.doc.children(built.doc.root);
        assert_eq!(root_children.len(), 2);

        let heading = built.doc.get(root_children[0]).unwrap();
        assert_eq!(heading.kind, BlockKindData::Heading { level: 1 });
        let BlockContent::Inline(inline) = &heading.content else {
            panic!("heading should remain inline");
        };
        assert_eq!(inline.text(), "第二三次修改");
        let pieces: Vec<_> = inline
            .pieces()
            .map(|(r, m, _)| (&inline.text()[r], m.strikethrough, m.highlight.is_some()))
            .collect();
        assert_eq!(
            pieces,
            vec![
                ("第", false, false),
                ("二", true, true),
                ("三", false, true),
                ("次修改", false, false),
            ]
        );
    }

    #[test]
    fn list_diff_only_marks_changed_list_item() {
        let built = build_diff_document(
            "- 第一项\n- 第二项\n- 第三项",
            "- 第一项\n- 第二项改\n- 第三项",
            std::sync::Arc::new(MarkdownExtensions::default()),
            false,
        )
        .expect("diff builds");

        assert_eq!(built.changes.len(), 1);
        assert_eq!(built.changes[0].kind, DiffChangeKind::Modified);
        let root_children = built.doc.children(built.doc.root);
        assert_eq!(root_children.len(), 1);
        let list_items = built.doc.children(root_children[0]);
        assert_eq!(list_items.len(), 3);
        let first_para = built.doc.children(list_items[0])[0];
        let second_para = built.doc.children(list_items[1])[0];
        assert!(
            built
                .doc
                .inline(first_para)
                .unwrap()
                .pieces()
                .all(|(_, m, _)| m.highlight.is_none())
        );
        assert!(
            built
                .doc
                .inline(second_para)
                .unwrap()
                .pieces()
                .any(|(_, m, _)| m.highlight.is_some())
        );
    }

    #[test]
    fn identical_documents_produce_zero_changes() {
        let built = build_diff_document(
            "# 标题\n\n正文",
            "# 标题\n\n正文",
            std::sync::Arc::new(MarkdownExtensions::default()),
            true,
        )
        .expect("diff builds");

        assert!(built.changes.is_empty());
        assert!(built.overlay.blocks.is_empty());
        assert_eq!(built.overlay.active_change, None);
    }
}
