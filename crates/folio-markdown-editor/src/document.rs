use std::{cell::RefCell, collections::HashMap, sync::Arc};

use super::{
    id::{BlockId, FastMap},
    inline::InlineText,
    kind::{BlockKind, BlockKindData},
    order::OrderIndex,
    position::BlockPosition,
    step::DetachedBlock,
};
use gpui_kit::base::text::{MarkdownExtensions, MarkdownNode};

/// Payload of an atomic block.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AtomData {
    None,
    Custom(MarkdownNode),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BlockContent {
    Children(Vec<BlockId>),
    /// Paragraph, Heading, TableCell.
    Inline(InlineText),
    /// CodeBlock (its language lives in [`BlockKindData`]).
    Plain(String),
    /// Custom, Definition, Break, HorizontalRule, Unknown.
    Atom(AtomData),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BlockEntry {
    pub(crate) parent: Option<BlockId>,
    pub(crate) kind: BlockKindData,
    pub(crate) style: super::style::BlockStyle,
    pub(crate) content: BlockContent,
}

/// Maximum distinct non-structural leaf edits retained in `EditorDocument` for
/// O(1) incremental snapshot/cache updates before evicting the oldest entry.
const RECENT_LEAF_EDITS_CAP: usize = 256;

/// Maximum top-level root unit insert/remove deltas retained for O(1)
/// incremental `HeightIndex` updates before falling back to a full rebuild.
const FRAME_DELTAS_CAP: usize = 32;

/// Single top-level root block insertion or removal for incremental `CullState`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum FrameDelta {
    /// Insert root block `id` immediately after the unit owning `after` (or at 0 if `None`).
    InsertRoot {
        id: BlockId,
        after: Option<BlockId>,
    },
    /// Remove the unit owning root block `id`.
    RemoveRoot {
        id: BlockId,
    },
}

/// The editing model: block tree with stable ids (design §4.2, D4).
pub(crate) struct EditorDocument {
    pub(crate) revision: u64,
    /// Bumped only when block tree structure or block kinds change (attach/detach/SetKind).
    pub(crate) structure_revision: u64,
    /// Revision for the top-level cull units. Nested structure changes leave
    /// this unchanged so the document window can retain its unit index.
    pub(crate) frame_revision: u64,
    pub(crate) root: BlockId,
    pub(crate) blocks: FastMap<BlockId, BlockEntry>,
    pub(crate) order: OrderIndex,
    /// Set by structural steps; the order index is refreshed at commit.
    pub(crate) structure_dirty: bool,
    /// Set when incremental `OrderIndex` maintenance could not cover a mutation
    /// and a full `OrderIndex::build` is required on commit.
    order_dirty_full: bool,
    frame_dirty: bool,
    /// Pending frame deltas for the current in-flight transaction.
    pending_frame_deltas: Vec<FrameDelta>,
    /// True if the in-flight transaction cannot be expressed as simple root deltas.
    pending_frame_deltas_overflow: bool,
    /// Frame revision boundary for incremental `CullState` updates.
    frame_delta_base_rev: u64,
    frame_delta_log: Vec<(u64, FrameDelta)>,
    pub(crate) extensions: Arc<MarkdownExtensions>,
    /// Definitions without a body reference remain source-only and are
    /// appended after the rendered footnote section when serialized.
    pub(crate) unreferenced_footnotes: Vec<String>,
    /// True when the document currently contains a `FootnoteSection` or at
    /// least one footnote reference link.
    pub(crate) has_footnotes: bool,
    /// Set by steps that touch footnote references or footnote sections so
    /// `normalize_footnote_numbers` stays O(1) for ordinary prose edits.
    pub(crate) footnotes_dirty: bool,
    /// Cached lowercase footnote identifier -> 1-based display number.
    /// Populated by `normalize_footnote_numbers` or lazily on first lookup and
    /// cleared whenever a footnote step mutates the document.
    pub(crate) footnote_numbers: RefCell<Option<HashMap<String, usize>>>,
    /// O(1) count of caret-bearing leaves currently attached in `blocks`.
    pub(crate) leaf_count: usize,
    /// Per-block content revision, bumped for a block and all its ancestors
    /// by every step that touches it; absent means never edited. The view
    /// re-projects a top-level block only when its revision changes.
    pub(crate) block_revisions: FastMap<BlockId, u64>,
    edit_counter: u64,
    /// Leaves touched by non-structural steps (`ReplaceText`/`ReplacePlain`)
    /// in the in-flight transaction.
    pub(crate) pending_leaf_edits: Vec<BlockId>,
    /// Revision-tagged leaf edits since the last `structure_revision` bump.
    /// `(from_revision_exclusive, Vec<BlockId>)` — base revision is `recent_leaf_base_rev`.
    recent_leaf_base_rev: u64,
    recent_leaf_edits: Vec<(u64, BlockId)>,
    /// Attached top-level `Definition` blocks, tracked incrementally so
    /// `source_edit::inline_map` avoids O(N) root scans on every `[`.
    pub(crate) definition_blocks: Vec<BlockId>,
    /// Attached `FootnoteSection` block under root, if any.
    pub(crate) footnote_section: Option<BlockId>,
}

impl EditorDocument {
    /// An empty document: a root holding one empty paragraph.
    pub(crate) fn empty(extensions: Arc<MarkdownExtensions>) -> Self {
        let root = BlockId::next();
        let paragraph = BlockId::next();
        let mut blocks = FastMap::default();
        blocks.insert(
            root,
            BlockEntry {
                parent: None,
                kind: BlockKindData::Root,
                style: Default::default(),
                content: BlockContent::Children(vec![paragraph]),
            },
        );
        blocks.insert(
            paragraph,
            BlockEntry {
                parent: Some(root),
                kind: BlockKindData::Paragraph,
                style: Default::default(),
                content: BlockContent::Inline(InlineText::new()),
            },
        );
        let mut doc = Self {
            revision: 0,
            structure_revision: 0,
            frame_revision: 0,
            root,
            blocks,
            order: OrderIndex::default(),
            structure_dirty: true,
            order_dirty_full: true,
            frame_dirty: true,
            pending_frame_deltas: Vec::new(),
            pending_frame_deltas_overflow: true,
            frame_delta_base_rev: 0,
            frame_delta_log: Vec::new(),
            extensions,
            unreferenced_footnotes: Vec::new(),
            has_footnotes: false,
            footnotes_dirty: false,
            footnote_numbers: RefCell::new(None),
            leaf_count: 1,
            block_revisions: FastMap::default(),
            edit_counter: 0,
            pending_leaf_edits: Vec::new(),
            recent_leaf_base_rev: 0,
            recent_leaf_edits: Vec::new(),
            definition_blocks: Vec::new(),
            footnote_section: None,
        };
        doc.refresh_order();
        doc.structure_revision = 0;
        doc
    }

    /// Bump the content revision of `id` and its ancestors.
    pub(crate) fn touch(&mut self, id: BlockId) {
        self.edit_counter += 1;
        let mut next = Some(id);
        while let Some(id) = next {
            self.block_revisions.insert(id, self.edit_counter);
            next = self.parent(id);
        }
    }

    pub(crate) fn block_revision(&self, id: BlockId) -> u64 {
        self.block_revisions.get(&id).copied().unwrap_or(0)
    }

    pub(crate) fn record_leaf_edit(&mut self, id: BlockId) {
        if !self.pending_leaf_edits.contains(&id) {
            self.pending_leaf_edits.push(id);
        }
    }

    /// Flush pending leaf edits under the current `revision` after a commit/replay.
    ///
    /// Deduplicates by `BlockId` (keeping the latest revision) and evicts only the
    /// oldest entry when capacity is reached, so continuous typing in a document
    /// never triggers a periodic full-document cache bust every N keystrokes.
    pub(crate) fn finalize_leaf_edits(&mut self) {
        if self.pending_leaf_edits.is_empty() {
            return;
        }
        let rev = self.revision;
        for id in self.pending_leaf_edits.drain(..) {
            if let Some(pos) = self.recent_leaf_edits.iter().position(|(_, existing)| *existing == id)
            {
                self.recent_leaf_edits.remove(pos);
            } else if self.recent_leaf_edits.len() >= RECENT_LEAF_EDITS_CAP {
                let (evicted_rev, _) = self.recent_leaf_edits.remove(0);
                self.recent_leaf_base_rev = self.recent_leaf_base_rev.max(evicted_rev);
            }
            self.recent_leaf_edits.push((rev, id));
        }
    }

    /// Returns the leaves edited strictly after `since_revision` (within the
    /// current `structure_revision`), or `None` if history overflowed and a
    /// full scan is required.
    pub(crate) fn edited_leaves_since(&self, since_revision: u64) -> Option<impl Iterator<Item = BlockId> + '_> {
        if since_revision < self.recent_leaf_base_rev {
            return None;
        }
        Some(
            self.recent_leaf_edits
                .iter()
                .filter(move |(rev, _)| *rev > since_revision)
                .map(|(_, id)| *id),
        )
    }

    /// Returns the direct child of `root` that contains (or is) `id`.
    pub(crate) fn top_level_ancestor(&self, id: BlockId) -> Option<BlockId> {
        let mut current = id;
        while let Some(parent) = self.parent(current) {
            if parent == self.root {
                return Some(current);
            }
            current = parent;
        }
        None
    }

    /// Number of blocks, including the root.
    pub(crate) fn len(&self) -> usize {
        self.blocks.len()
    }

    pub(crate) fn get(&self, id: BlockId) -> Option<&BlockEntry> {
        self.blocks.get(&id)
    }

    pub(crate) fn get_mut(&mut self, id: BlockId) -> Option<&mut BlockEntry> {
        self.blocks.get_mut(&id)
    }

    pub(crate) fn children(&self, id: BlockId) -> &[BlockId] {
        match self.blocks.get(&id).map(|entry| &entry.content) {
            Some(BlockContent::Children(children)) => children,
            _ => &[],
        }
    }

    pub(crate) fn parent(&self, id: BlockId) -> Option<BlockId> {
        self.blocks.get(&id)?.parent
    }

    pub(crate) fn index_in_parent(&self, id: BlockId) -> Option<(BlockId, usize)> {
        let parent = self.parent(id)?;
        let index = self.children(parent).iter().position(|c| *c == id)?;
        Some((parent, index))
    }

    pub(crate) fn kind(&self, id: BlockId) -> Option<&BlockKindData> {
        self.blocks.get(&id).map(|entry| &entry.kind)
    }

    pub(crate) fn inline(&self, id: BlockId) -> Option<&InlineText> {
        match &self.blocks.get(&id)?.content {
            BlockContent::Inline(inline) => Some(inline),
            _ => None,
        }
    }

    /// Whether the block can hold a caret.
    pub(crate) fn is_caret_leaf(&self, id: BlockId) -> bool {
        self.blocks
            .get(&id)
            .is_some_and(|entry| !matches!(entry.content, BlockContent::Children(_)))
    }

    /// Length of a caret leaf in caret units: bytes of text, or 1 for an atom
    /// or code block (0 = before, 1 = after) in the spike.
    pub(crate) fn leaf_len(&self, id: BlockId) -> Option<usize> {
        match &self.blocks.get(&id)?.content {
            BlockContent::Inline(inline) => Some(inline.len()),
            BlockContent::Plain(code) => Some(code.len()),
            BlockContent::Atom(_) => Some(1),
            BlockContent::Children(_) => None,
        }
    }

    /// A code block's text.
    pub(crate) fn plain(&self, id: BlockId) -> Option<&str> {
        match &self.blocks.get(&id)?.content {
            BlockContent::Plain(code) => Some(code),
            _ => None,
        }
    }

    /// Caret-leaf text: inline text (atoms as U+FFFC) or code.
    pub(crate) fn leaf_text(&self, id: BlockId) -> Option<&str> {
        match &self.blocks.get(&id)?.content {
            BlockContent::Inline(inline) => Some(inline.text()),
            BlockContent::Plain(code) => Some(code),
            _ => None,
        }
    }

    /// Path from the root down to `id`, inclusive.
    pub(crate) fn path(&self, id: BlockId) -> Vec<BlockId> {
        let mut path = vec![id];
        let mut current = id;
        while let Some(parent) = self.parent(current) {
            path.push(parent);
            current = parent;
        }
        path.reverse();
        path
    }

    /// Caret leaves in document order, by walking the tree. Used inside
    /// transactions, where the order index may be stale.
    pub(crate) fn walk_leaves(&self) -> Vec<BlockId> {
        let mut out = Vec::with_capacity(self.leaf_count);
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            match self.blocks.get(&id).map(|entry| &entry.content) {
                Some(BlockContent::Children(children)) => stack.extend(children.iter().rev()),
                Some(_) => out.push(id),
                None => {}
            }
        }
        out
    }

    /// Returns incremental top-level cull deltas strictly after `since_frame_rev`,
    /// or `None` if a full `HeightIndex::rebuild` is required.
    pub(crate) fn frame_deltas_since(
        &self,
        since_frame_rev: u64,
    ) -> Option<impl Iterator<Item = FrameDelta> + '_> {
        if since_frame_rev < self.frame_delta_base_rev {
            return None;
        }
        Some(
            self.frame_delta_log
                .iter()
                .filter(move |(rev, _)| *rev > since_frame_rev)
                .map(|(_, delta)| *delta),
        )
    }

    pub(crate) fn is_simple_root_unit_kind(kind: &BlockKindData) -> bool {
        !matches!(
            kind,
            BlockKindData::List { .. }
                | BlockKindData::FootnoteSection
                | BlockKindData::TableRow
                | BlockKindData::TableCell
                | BlockKindData::HtmlTableRow(_)
                | BlockKindData::HtmlTableCell(_)
        )
    }

    fn collect_detached_leaves(block: &DetachedBlock, out: &mut Vec<BlockId>) {
        match &block.content {
            super::step::DetachedContent::Children(children) => {
                for child in children {
                    Self::collect_detached_leaves(child, out);
                }
            }
            super::step::DetachedContent::Leaf(_) => out.push(block.id),
        }
    }

    fn subtree_leaf_bounds(&self, root: BlockId) -> Option<(BlockId, BlockId, usize)> {
        let mut count = 0usize;
        let mut first = None;
        let mut last = None;
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            match self.blocks.get(&id).map(|e| &e.content) {
                Some(BlockContent::Children(children)) => {
                    stack.extend(children.iter().rev().copied());
                }
                Some(_) => {
                    if first.is_none() {
                        first = Some(id);
                    }
                    last = Some(id);
                    count += 1;
                }
                None => {}
            }
        }
        Some((first?, last?, count))
    }

    fn first_leaf_opt(&self, mut id: BlockId) -> Option<BlockId> {
        loop {
            match self.blocks.get(&id).map(|e| &e.content)? {
                BlockContent::Children(children) => {
                    id = *children.first()?;
                }
                _ => return Some(id),
            }
        }
    }

    fn last_leaf_opt(&self, mut id: BlockId) -> Option<BlockId> {
        loop {
            match self.blocks.get(&id).map(|e| &e.content)? {
                BlockContent::Children(children) => {
                    id = *children.last()?;
                }
                _ => return Some(id),
            }
        }
    }

    /// The `unit_of` key representing the last cull unit owned by root block `id`.
    fn last_unit_key_for_root(&self, id: BlockId) -> Option<BlockId> {
        match self.kind(id) {
            Some(BlockKindData::List { .. }) => {
                let items = self.children(id);
                if items.len() > 32 {
                    items.last().copied()
                } else {
                    Some(id)
                }
            }
            Some(
                BlockKindData::TableRow
                | BlockKindData::TableCell
                | BlockKindData::HtmlTableRow(_)
                | BlockKindData::HtmlTableCell(_),
            )
            | None => None,
            _ => Some(id),
        }
    }

    pub(crate) fn refresh_order(&mut self) {
        if self.structure_dirty {
            if self.order_dirty_full {
                self.order = OrderIndex::build(self);
                self.order_dirty_full = false;
            } else {
                #[cfg(test)]
                self.order.note_structural_update();
            }
            self.structure_dirty = false;
            self.structure_revision += 1;
            if self.frame_dirty {
                self.frame_revision += 1;
                self.frame_dirty = false;
                if self.pending_frame_deltas_overflow
                    || self.pending_frame_deltas.len() > FRAME_DELTAS_CAP
                {
                    self.frame_delta_log.clear();
                    self.frame_delta_base_rev = self.frame_revision;
                    self.pending_frame_deltas.clear();
                    self.pending_frame_deltas_overflow = false;
                } else {
                    let rev = self.frame_revision;
                    for delta in self.pending_frame_deltas.drain(..) {
                        if self.frame_delta_log.len() >= FRAME_DELTAS_CAP {
                            let (evicted_rev, _) = self.frame_delta_log.remove(0);
                            self.frame_delta_base_rev = self.frame_delta_base_rev.max(evicted_rev);
                        }
                        self.frame_delta_log.push((rev, delta));
                    }
                }
            }
            self.recent_leaf_edits.clear();
            self.pending_leaf_edits.clear();
            self.recent_leaf_base_rev = self.revision;
        }
    }

    /// Leaves in document order from the (fresh) order index.
    pub(crate) fn leaves(&self) -> &[BlockId] {
        debug_assert!(!self.structure_dirty, "order index read while stale");
        self.order.leaves()
    }

    pub(crate) fn first_caret(&self) -> BlockPosition {
        if !self.structure_dirty
            && let Some(&leaf) = self.order.leaves().first()
        {
            return BlockPosition::new(leaf, 0);
        }
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            match self.blocks.get(&id).map(|entry| &entry.content) {
                Some(BlockContent::Children(children)) => stack.extend(children.iter().rev()),
                Some(_) => return BlockPosition::new(id, 0),
                None => {}
            }
        }
        BlockPosition::new(self.root, 0)
    }

    pub(crate) fn first_body_caret(&self) -> BlockPosition {
        if !self.structure_dirty
            && let Some(&leaf) = self.order.leaves().iter().find(|&&id| {
                !matches!(self.kind(id), Some(super::kind::BlockKindData::FrontMatter { .. }))
            })
        {
            return BlockPosition::new(leaf, 0);
        }
        self.first_caret()
    }

    pub(crate) fn last_caret(&self) -> BlockPosition {
        if !self.structure_dirty
            && let Some(&leaf) = self.order.leaves().last()
        {
            return BlockPosition::new(leaf, self.leaf_len(leaf).unwrap_or(0));
        }
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            match self.blocks.get(&id).map(|entry| &entry.content) {
                Some(BlockContent::Children(children)) => stack.extend(children.iter()),
                Some(_) => return BlockPosition::new(id, self.leaf_len(id).unwrap_or(0)),
                None => {}
            }
        }
        BlockPosition::new(self.root, 0)
    }

    /// Insert a detached subtree (keeping its ids) under `parent` at `index`.
    pub(crate) fn attach(&mut self, parent: BlockId, index: usize, block: DetachedBlock) -> bool {
        let children_len = match self.blocks.get(&parent) {
            Some(BlockEntry {
                content: BlockContent::Children(children),
                ..
            }) => children.len(),
            _ => return false,
        };
        if index > children_len {
            return false;
        }
        // Compute incremental OrderIndex insertion position before mutating blocks.
        let order_insert = if !self.order_dirty_full {
            let mut new_leaves = Vec::new();
            Self::collect_detached_leaves(&block, &mut new_leaves);
            if new_leaves.is_empty() {
                Some((0, new_leaves))
            } else {
                let pos = if index > 0 {
                    let prev_sibling = self.children(parent)[index - 1];
                    self.last_leaf_opt(prev_sibling)
                        .and_then(|leaf| self.order.rank(leaf))
                        .map(|r| r as usize + 1)
                } else if index < children_len {
                    let next_sibling = self.children(parent)[index];
                    self.first_leaf_opt(next_sibling)
                        .and_then(|leaf| self.order.rank(leaf))
                        .map(|r| r as usize)
                } else if parent == self.root && children_len == 0 {
                    Some(0)
                } else {
                    None
                };
                match pos {
                    Some(at) => Some((at, new_leaves)),
                    None => {
                        self.order_dirty_full = true;
                        None
                    }
                }
            }
        } else {
            None
        };
        // Record incremental top-level cull unit delta when attaching a simple root block.
        if parent == self.root {
            if !self.pending_frame_deltas_overflow
                && self.pending_frame_deltas.len() < FRAME_DELTAS_CAP
                && Self::is_simple_root_unit_kind(&block.kind)
            {
                let after = if index == 0 {
                    Some(None)
                } else {
                    let prev = self.children(parent)[index - 1];
                    self.last_unit_key_for_root(prev).map(Some)
                };
                if let Some(after) = after {
                    self.pending_frame_deltas.push(FrameDelta::InsertRoot {
                        id: block.id,
                        after,
                    });
                } else {
                    self.pending_frame_deltas_overflow = true;
                }
            } else {
                self.pending_frame_deltas_overflow = true;
            }
        }
        let Some(BlockEntry {
            content: BlockContent::Children(children),
            ..
        }) = self.blocks.get_mut(&parent)
        else {
            return false;
        };
        children.insert(index, block.id);
        self.attach_entry(Some(parent), block);
        if let Some((at, new_leaves)) = order_insert
            && !new_leaves.is_empty()
        {
            self.order.insert_at(at, &new_leaves);
        }
        self.mark_structure_changed(parent);
        true
    }

    /// Mark a structural edit and retain a narrower invalidation boundary for
    /// the top-level cull units. Root children and long-list item children
    /// change the unit list. Nested edits only affect measured heights.
    pub(crate) fn mark_structure_changed(&mut self, parent: BlockId) {
        self.structure_dirty = true;
        if parent == self.root {
            self.frame_dirty = true;
        } else if self.path(parent).len() == 2
            && matches!(self.kind(parent), Some(BlockKindData::List { .. }))
        {
            self.frame_dirty = true;
            self.pending_frame_deltas_overflow = true;
        }
    }

    pub(crate) fn mark_kind_changed(&mut self, block: BlockId) {
        self.structure_dirty = true;
        let top_level = self.path(block).len() == 2;
        let list_item = self.parent(block).is_some_and(|parent| {
            self.path(parent).len() == 2
                && matches!(self.kind(parent), Some(BlockKindData::List { .. }))
        });
        if top_level || list_item {
            self.frame_dirty = true;
            self.pending_frame_deltas_overflow = true;
        }
    }

    fn attach_entry(&mut self, parent: Option<BlockId>, block: DetachedBlock) {
        let content = match block.content {
            super::step::DetachedContent::Children(children) => {
                let ids = children.iter().map(|child| child.id).collect();
                for child in children {
                    self.attach_entry(Some(block.id), child);
                }
                BlockContent::Children(ids)
            }
            super::step::DetachedContent::Leaf(content) => {
                self.leaf_count += 1;
                content
            }
        };
        if parent == Some(self.root) {
            match &block.kind {
                BlockKindData::Definition { .. } => {
                    if !self.definition_blocks.contains(&block.id) {
                        self.definition_blocks.push(block.id);
                    }
                }
                BlockKindData::FootnoteSection => {
                    self.footnote_section = Some(block.id);
                }
                _ => {}
            }
        }
        self.blocks.insert(
            block.id,
            BlockEntry {
                parent,
                kind: block.kind,
                style: block.style,
                content,
            },
        );
    }

    pub(crate) fn block_style(&self, id: BlockId) -> super::style::BlockStyle {
        self.blocks
            .get(&id)
            .map(|entry| entry.style.clone())
            .unwrap_or_default()
    }

    /// Remove the child at `index` of `parent`, with its subtree.
    pub(crate) fn detach(&mut self, parent: BlockId, index: usize) -> Option<DetachedBlock> {
        let id = match self.blocks.get(&parent) {
            Some(BlockEntry {
                content: BlockContent::Children(children),
                ..
            }) => *children.get(index)?,
            _ => return None,
        };
        if !self.order_dirty_full {
            if let Some((first, last, count)) = self.subtree_leaf_bounds(id) {
                match (self.order.rank(first), self.order.rank(last)) {
                    (Some(lo), Some(hi)) if hi >= lo && (hi - lo + 1) as usize == count => {
                        self.order.remove_range(lo as usize..hi as usize + 1);
                    }
                    _ => {
                        self.order_dirty_full = true;
                    }
                }
            }
        }
        if parent == self.root {
            if !self.pending_frame_deltas_overflow
                && self.pending_frame_deltas.len() < FRAME_DELTAS_CAP
                && self.kind(id).is_some_and(Self::is_simple_root_unit_kind)
            {
                self.pending_frame_deltas.push(FrameDelta::RemoveRoot { id });
            } else {
                self.pending_frame_deltas_overflow = true;
            }
        }
        let Some(BlockEntry {
            content: BlockContent::Children(children),
            ..
        }) = self.blocks.get_mut(&parent)
        else {
            return None;
        };
        children.remove(index);
        self.mark_structure_changed(parent);
        self.detach_entry(id)
    }

    fn detach_entry(&mut self, id: BlockId) -> Option<DetachedBlock> {
        let entry = self.blocks.remove(&id)?;
        if entry.parent == Some(self.root) {
            match &entry.kind {
                BlockKindData::Definition { .. } => {
                    self.definition_blocks.retain(|&existing| existing != id);
                }
                BlockKindData::FootnoteSection if self.footnote_section == Some(id) => {
                    self.footnote_section = None;
                }
                _ => {}
            }
        }
        let content = match entry.content {
            BlockContent::Children(children) => super::step::DetachedContent::Children(
                children
                    .into_iter()
                    .filter_map(|child| self.detach_entry(child))
                    .collect(),
            ),
            other => {
                self.leaf_count = self.leaf_count.saturating_sub(1);
                super::step::DetachedContent::Leaf(other)
            }
        };
        Some(DetachedBlock {
            id,
            kind: entry.kind,
            style: entry.style,
            content,
        })
    }

    /// Structural invariants (design §5.1) plus N1–N3 for every inline leaf.
    pub(crate) fn check_invariants(&self) -> Result<(), String> {
        let mut seen = 0;
        let mut stack = vec![(self.root, None)];
        while let Some((id, parent)) = stack.pop() {
            seen += 1;
            let entry = self.blocks.get(&id).ok_or(format!("missing {id:?}"))?;
            if entry.parent != parent {
                return Err(format!("bad parent link on {id:?}"));
            }
            match &entry.content {
                BlockContent::Children(children) => {
                    if !entry.kind.is_container() {
                        return Err(format!("{:?} has children", entry.kind));
                    }
                    // A row may be entirely covered by cells starting above it.
                    if children.is_empty()
                        && !matches!(
                            entry.kind,
                            BlockKindData::Root | BlockKindData::HtmlTableRow(_)
                        )
                    {
                        return Err(format!("empty container {:?}", entry.kind));
                    }
                    if matches!(entry.kind, BlockKindData::Fold { .. })
                        && !children.first().is_some_and(|c| matches!(self.kind(*c), Some(BlockKindData::Paragraph)))
                    {
                        return Err("fold does not start with a title paragraph".into());
                    }
                    if let BlockKindData::List { .. } = entry.kind
                        && children
                            .iter()
                            .any(|c| !matches!(self.kind(*c), Some(BlockKindData::ListItem { .. })))
                    {
                        return Err("list holds a non-item".into());
                    }
                    if let BlockKindData::ListItem { .. } = entry.kind
                        && !children.first().is_some_and(|c| self.is_caret_leaf(*c))
                    {
                        return Err("list item does not start with a leaf".into());
                    }
                    if matches!(entry.kind, BlockKindData::Columns) {
                        if parent != Some(self.root) {
                            return Err("nested columns container".into());
                        }
                        if !(2..=super::kind::MAX_COLUMNS).contains(&children.len()) {
                            return Err(format!("columns count {} out of bounds", children.len()));
                        }
                        let mut width_sum: u32 = 0;
                        let min_w = super::kind::MIN_COLUMN_WIDTH_UNITS
                            .min(super::kind::COLUMN_WIDTH_TOTAL / children.len() as u16);
                        for &c in children {
                            match self.kind(c) {
                                Some(BlockKindData::Column { width }) => {
                                    if *width < min_w {
                                        return Err(format!("column width {} below minimum {}", width, min_w));
                                    }
                                    width_sum += *width as u32;
                                }
                                _ => return Err("columns holds a non-column".into()),
                            }
                        }
                        if width_sum != super::kind::COLUMN_WIDTH_TOTAL as u32 {
                            return Err(format!("column widths sum to {width_sum}, expected {}", super::kind::COLUMN_WIDTH_TOTAL));
                        }
                    }
                    if matches!(entry.kind, BlockKindData::Column { .. })
                        && !parent.is_some_and(|p| matches!(self.kind(p), Some(BlockKindData::Columns)))
                    {
                        return Err("column outside columns container".into());
                    }
                    stack.extend(children.iter().map(|c| (*c, Some(id))));
                }
                BlockContent::Inline(inline) if !inline.is_normalized() => {
                    return Err(format!("inline text of {id:?} not normalized"));
                }
                _ => {}
            }
        }
        if seen != self.blocks.len() {
            return Err("orphaned entries".into());
        }
        if self.walk_leaves().is_empty() {
            return Err("no caret leaf".into());
        }
        Ok(())
    }
}

/// Borrowed read projection of the document, like the dock's `PaneRef`.
#[derive(Clone, Copy)]
pub struct DocumentRef<'a> {
    pub(crate) doc: &'a EditorDocument,
}

impl<'a> DocumentRef<'a> {
    pub fn root(&self) -> BlockRef<'a> {
        BlockRef {
            doc: self.doc,
            id: self.doc.root,
        }
    }

    pub fn block(&self, id: BlockId) -> Option<BlockRef<'a>> {
        self.doc.get(id).map(|_| BlockRef { doc: self.doc, id })
    }

    pub fn first_caret(&self) -> BlockPosition {
        self.doc.first_caret()
    }

    pub fn last_caret(&self) -> BlockPosition {
        self.doc.last_caret()
    }

    /// Caret-bearing leaves in document order (O(1) per step, from the order
    /// index).
    pub fn leaves(&self) -> impl Iterator<Item = BlockRef<'a>> + 'a {
        let doc = self.doc;
        doc.leaves().iter().map(move |id| BlockRef { doc, id: *id })
    }
}

/// Borrowed read projection of one block.
#[derive(Clone, Copy)]
pub struct BlockRef<'a> {
    doc: &'a EditorDocument,
    id: BlockId,
}

impl<'a> BlockRef<'a> {
    pub fn id(&self) -> BlockId {
        self.id
    }

    pub fn kind(&self) -> BlockKind {
        self.doc
            .kind(self.id)
            .map(BlockKindData::public)
            .unwrap_or(BlockKind::Unknown)
    }

    /// The flat text of a text-bearing leaf (inline atoms show as U+FFFC).
    pub fn text(&self) -> Option<&'a str> {
        match &self.doc.get(self.id)?.content {
            BlockContent::Inline(inline) => Some(inline.text()),
            BlockContent::Plain(text) => Some(text),
            _ => None,
        }
    }

    /// The fenced code language; absent for plain code and non-code blocks.
    pub fn code_language(&self) -> Option<&'a str> {
        match self.doc.kind(self.id)? {
            BlockKindData::CodeBlock { lang, .. } => lang.as_deref(),
            _ => None,
        }
    }

    pub fn parent(&self) -> Option<BlockRef<'a>> {
        self.doc
            .parent(self.id)
            .map(|id| BlockRef { doc: self.doc, id })
    }

    pub fn children(&self) -> impl Iterator<Item = BlockRef<'a>> + 'a {
        let doc = self.doc;
        doc.children(self.id)
            .iter()
            .map(move |id| BlockRef { doc, id: *id })
    }
}
