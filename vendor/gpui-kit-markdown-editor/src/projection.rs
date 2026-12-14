//! Projection of the editing model into the shared renderer's `BlockNode`s
//! (design §7.3, D3).
//!
//! Each top-level block is projected directly into `BlockNode`s
//! (`direct.rs`), so the editor renders through the same renderer as
//! `TextView`. Every text leaf's `InlineState` is tagged with its `BlockId` as the
//! `editor_key`, which is how the renderer reports layouts back (the seam
//! in `text::editor_seam`). A top-level block is re-projected only when its
//! per-block revision changes, so one keystroke re-projects one block.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
};

use super::{
    direct::{ImageResizeOverride, NodeCache},
    document::{BlockContent, EditorDocument},
    id::{BlockId, FastMap},
    kind::BlockKindData,
};
use gpui_kit::base::text::editor_host::BlockNode;

const MAX_CACHED_TOP_BLOCKS: usize = 448;
const TRIM_TARGET_TOP_BLOCKS: usize = 320;

/// One projected top-level block.
pub(crate) struct ProjectedBlock {
    revision: u64,
    pub(crate) nodes: Vec<BlockNode>,
}

/// Geometry facts the frame needs about a caret leaf.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LeafInfo {
    pub(crate) block: BlockId,
    /// Atomic block caret offsets are 0 (before) and 1 (after).
    pub(crate) atomic: bool,
    /// Model text length in bytes, or 1 for an atomic block.
    pub(crate) len: usize,
}

#[derive(Clone, Default)]
pub(crate) struct Snapshot {
    /// All top-level block ids in document order (projected lazily on demand).
    pub(crate) top_ids: Rc<Vec<BlockId>>,
    /// All caret leaves, including blocks without a text layout, in document order.
    pub(crate) leaves: Rc<Vec<LeafInfo>>,
    /// Resolves renderer keys to document order in O(1), shared directly with
    /// `OrderIndex::rank` so structural edits avoid rebuilding a duplicate map.
    pub(crate) leaf_indices: Arc<FastMap<BlockId, u32>>,
    /// Maps each table cell leaf to its owning table block for O(V) frame layout.
    pub(crate) cell_to_table: Rc<FastMap<BlockId, BlockId>>,
}

impl Snapshot {
    #[inline]
    pub(crate) fn leaf_index_for_key(&self, key: u64) -> Option<usize> {
        let id = BlockId::from_raw(key)?;
        self.leaf_indices.get(&id).map(|&ix| ix as usize)
    }

    #[inline]
    pub(crate) fn leaf_index(&self, id: BlockId) -> Option<usize> {
        self.leaf_indices.get(&id).map(|&ix| ix as usize)
    }
}

#[derive(Default)]
pub(crate) struct ProjectionCache {
    revision: Option<u64>,
    structure_revision: Option<u64>,
    snapshot: Rc<Snapshot>,
    by_id: HashMap<BlockId, (u64, Rc<ProjectedBlock>)>,
    chunks: HashMap<(BlockId, usize, usize), (u64, Rc<ProjectedBlock>)>,
    access_tick: u64,
    /// Top-level blocks invalidated by non-document changes (e.g. image resize override).
    dirty_top: Vec<BlockId>,
    pub(crate) nodes: NodeCache,
    /// `cfg(test)`-checked perf counter (D9): snapshot rebuilds.
    pub(crate) rebuilds: usize,
}

impl ProjectionCache {
    pub(crate) fn snapshot(&mut self, doc: &EditorDocument) -> Rc<Snapshot> {
        if self.revision == Some(doc.revision) && self.dirty_top.is_empty() {
            return self.snapshot.clone();
        }
        self.rebuilds += 1;

        // O(1) incremental path when block structure did not change and we know
        // the exact leaves/top-blocks touched since our cached revision.
        if let Some(prev_rev) = self.revision
            && self.structure_revision == Some(doc.structure_revision)
            && let Some(edited_leaves) = doc.edited_leaves_since(prev_rev)
        {
            let mut edited_leaves = edited_leaves.peekable();
            let mut tops_to_invalidate = std::mem::take(&mut self.dirty_top);
            let snapshot = Rc::make_mut(&mut self.snapshot);
            if edited_leaves.peek().is_some() {
                let leaves = Rc::make_mut(&mut snapshot.leaves);
                for leaf_id in edited_leaves {
                    if let Some(&leaf_ix) = snapshot.leaf_indices.get(&leaf_id)
                        && let Some(info) = leaf_info(doc, leaf_id)
                    {
                        leaves[leaf_ix as usize] = info;
                    }
                    if let Some(top_id) = doc.top_level_ancestor(leaf_id)
                        && !tops_to_invalidate.contains(&top_id)
                    {
                        tops_to_invalidate.push(top_id);
                    }
                }
            }
            for top_id in tops_to_invalidate {
                self.by_id.remove(&top_id);
                self.chunks.retain(|(id, _, _), _| *id != top_id);
            }
            self.revision = Some(doc.revision);
            return self.snapshot.clone();
        }

        for top_id in std::mem::take(&mut self.dirty_top) {
            self.by_id.remove(&top_id);
            self.chunks.retain(|(id, _, _), _| *id != top_id);
        }
        let top = doc.children(doc.root);
        let top_ids = top.to_vec();
        // `by_id` and `chunks` are LRU-bounded (<= 192 entries), so testing
        // `doc.parent(*id) == Some(doc.root)` avoids allocating an O(N) HashSet
        // of every top-level block on each structural edit.
        self.by_id.retain(|id, (_, block)| {
            doc.parent(*id) == Some(doc.root) && block.revision == doc.block_revision(*id)
        });
        self.chunks.retain(|(id, _, _), (revision, _)| {
            doc.parent(*id) == Some(doc.root) && *revision == doc.block_revision(*id)
        });
        self.nodes.collect_garbage(doc);
        let doc_leaves = doc.leaves();
        let mut leaves = Vec::with_capacity(doc_leaves.len());
        let mut cell_to_table: FastMap<BlockId, BlockId> = FastMap::default();
        for &id in doc_leaves {
            let Some(entry) = doc.get(id) else {
                continue;
            };
            let info = match &entry.content {
                BlockContent::Inline(inline) => LeafInfo {
                    block: id,
                    atomic: false,
                    len: inline.len(),
                },
                BlockContent::Plain(code) => LeafInfo {
                    block: id,
                    atomic: false,
                    len: code.len(),
                },
                BlockContent::Atom(_) => LeafInfo {
                    block: id,
                    atomic: true,
                    len: 1,
                },
                BlockContent::Children(_) => continue,
            };
            leaves.push(info);
            if entry.kind == BlockKindData::TableCell {
                let mut cur = entry.parent;
                while let Some(b) = cur {
                    if matches!(doc.kind(b), Some(BlockKindData::Table { .. })) {
                        cell_to_table.insert(id, b);
                        break;
                    }
                    cur = doc.parent(b);
                }
            }
        }
        self.snapshot = Rc::new(Snapshot {
            top_ids: Rc::new(top_ids),
            leaves: Rc::new(leaves),
            leaf_indices: doc.order.rank_map(),
            cell_to_table: Rc::new(cell_to_table),
        });
        self.revision = Some(doc.revision);
        self.structure_revision = Some(doc.structure_revision);
        self.snapshot.clone()
    }

    /// Project (or reuse) a single top-level block on demand.
    pub(crate) fn block(&mut self, doc: &EditorDocument, id: BlockId) -> Option<Rc<ProjectedBlock>> {
        let revision = doc.block_revision(id);
        self.access_tick = self.access_tick.wrapping_add(1);
        let tick = self.access_tick;
        if let Some((last_used, cached)) = self.by_id.get_mut(&id)
            && cached.revision == revision
        {
            *last_used = tick;
            return Some(cached.clone());
        }
        let nodes: Vec<BlockNode> = self.nodes.top_node(doc, id).into_iter().collect();
        let block = Rc::new(ProjectedBlock {
            revision,
            nodes,
        });
        self.by_id.insert(id, (tick, block.clone()));
        Some(block)
    }

    pub(crate) fn list_chunk(
        &mut self,
        doc: &EditorDocument,
        id: BlockId,
        range: std::ops::Range<usize>,
    ) -> Option<Rc<ProjectedBlock>> {
        let key = (id, range.start, range.end);
        let revision = doc.block_revision(id);
        self.access_tick = self.access_tick.wrapping_add(1);
        if let Some((cached_revision, cached)) = self.chunks.get(&key)
            && *cached_revision == revision
        {
            return Some(cached.clone());
        }
        let node = self.nodes.list_chunk(doc, id, range)?;
        let block = Rc::new(ProjectedBlock {
            revision,
            nodes: vec![node],
        });
        self.chunks.insert(key, (revision, block.clone()));
        Some(block)
    }

    /// Evict least-recently-used off-screen blocks once the projection cache exceeds its bound.
    pub(crate) fn trim_cache(&mut self, doc: &EditorDocument) {
        if self.by_id.len() <= MAX_CACHED_TOP_BLOCKS {
            return;
        }
        let remove_count = self.by_id.len() - TRIM_TARGET_TOP_BLOCKS;
        let mut order: Vec<(u64, BlockId)> = self
            .by_id
            .iter()
            .map(|(&id, (tick, _))| (*tick, id))
            .collect();
        order.sort_unstable_by_key(|(tick, _)| *tick);
        for (_, id) in order.into_iter().take(remove_count) {
            self.by_id.remove(&id);
        }
        let live_tops: HashSet<BlockId> = self
            .by_id
            .keys()
            .copied()
            .chain(self.chunks.keys().map(|(id, _, _)| *id))
            .collect();
        self.nodes.retain_for_tops(doc, &live_tops);
        self.chunks
            .retain(|(id, _, _), _| doc.top_level_ancestor(*id).is_some_and(|top| live_tops.contains(&top)));
    }

    /// Release all projected block subtrees (e.g. when a tab is hidden) while
    /// keeping the lightweight structural snapshot metadata intact.
    pub(crate) fn clear_projected_blocks(&mut self) {
        self.by_id.clear();
        self.chunks.clear();
        self.nodes.clear();
    }

    /// Whether images are projected as placeholders; a change drops the cache.
    pub(crate) fn set_placeholders(&mut self, placeholders: bool) {
        if self.nodes.placeholders != placeholders {
            self.invalidate();
            self.nodes.placeholders = placeholders;
        }
    }

    /// Live image size preview during a resize drag. Invalidates only the
    /// affected block's ancestor chain so the rest of the document stays cached.
    pub(crate) fn set_image_override(
        &mut self,
        next: Option<ImageResizeOverride>,
        doc: &EditorDocument,
    ) {
        if self.nodes.image_override == next {
            return;
        }
        let previous = self.nodes.image_override.map(|preview| preview.block);
        let next_block = next.map(|preview| preview.block);
        for block in previous.into_iter().chain(next_block.filter(|block| Some(*block) != previous)) {
            let path = doc.path(block);
            self.nodes.invalidate_path(&path);
            if let Some(&top) = path.get(1) {
                self.by_id.remove(&top);
                self.chunks.retain(|(id, _, _), _| *id != top);
                if !self.dirty_top.contains(&top) {
                    self.dirty_top.push(top);
                }
            }
        }
        self.nodes.image_override = next;
    }

    pub(crate) fn invalidate(&mut self) {
        self.revision = None;
        self.structure_revision = None;
        self.by_id.clear();
        self.chunks.clear();
        self.dirty_top.clear();
        self.nodes.clear();
    }

    /// Nodes and table rows built rather than reused (D9).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn built(&self) -> usize {
        self.nodes.built
    }
}

fn leaf_info(doc: &EditorDocument, id: BlockId) -> Option<LeafInfo> {
    let entry = doc.get(id)?;
    match &entry.content {
        BlockContent::Inline(inline) => Some(LeafInfo {
            block: id,
            atomic: false,
            len: inline.len(),
        }),
        BlockContent::Plain(code) => Some(LeafInfo {
            block: id,
            atomic: false,
            len: code.len(),
        }),
        BlockContent::Atom(_) => Some(LeafInfo {
            block: id,
            atomic: true,
            len: 1,
        }),
        _ => None,
    }
}
