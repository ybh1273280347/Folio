use std::ops::Range;

use super::{
    document::EditorDocument,
    id::{BlockId, FastMap},
};

const CHUNK_TARGET: usize = 128;
const CHUNK_MAX: usize = 256;

#[derive(Clone, Copy, Debug)]
struct OrderChunk {
    id: u32,
    start: u32,
    len: u32,
}

/// Caret leaves in document order, plus O(1) chunked rank lookup and O(log N)
/// incremental insert/remove on local structural edits (design §4.5).
#[derive(Default, Debug)]
pub(crate) struct OrderIndex {
    leaves: Vec<BlockId>,
    chunks: Vec<OrderChunk>,
    /// Maps chunk_id -> current index in `chunks` (`u32::MAX` if retired).
    chunk_pos: Vec<u32>,
    /// Maps BlockId -> chunk_id (never shifted when other chunks resize).
    leaf_to_chunk: FastMap<BlockId, u32>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static REBUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl OrderIndex {
    pub(crate) fn build(doc: &EditorDocument) -> Self {
        #[cfg(test)]
        REBUILDS.with(|count| count.set(count.get() + 1));
        let leaves = doc.walk_leaves();
        let chunk_count = leaves.len().div_ceil(CHUNK_TARGET);
        let mut chunks = Vec::with_capacity(chunk_count);
        let mut chunk_pos = Vec::with_capacity(chunk_count);
        let mut leaf_to_chunk = FastMap::with_capacity_and_hasher(leaves.len(), Default::default());
        for (chunk_ix, slice) in leaves.chunks(CHUNK_TARGET).enumerate() {
            let id = chunk_ix as u32;
            let start = (chunk_ix * CHUNK_TARGET) as u32;
            chunks.push(OrderChunk {
                id,
                start,
                len: slice.len() as u32,
            });
            chunk_pos.push(chunk_ix as u32);
            for &leaf in slice {
                leaf_to_chunk.insert(leaf, id);
            }
        }
        Self {
            leaves,
            chunks,
            chunk_pos,
            leaf_to_chunk,
        }
    }

    #[cfg(test)]
    pub(crate) fn note_structural_update(&self) {
        REBUILDS.with(|count| count.set(count.get() + 1));
    }

    pub(crate) fn leaves(&self) -> &[BlockId] {
        &self.leaves
    }

    pub(crate) fn rank(&self, id: BlockId) -> Option<u32> {
        let &cid = self.leaf_to_chunk.get(&id)?;
        let pos = *self.chunk_pos.get(cid as usize)? as usize;
        let chunk = self.chunks.get(pos)?;
        let start = chunk.start as usize;
        let end = start + chunk.len as usize;
        let local = self.leaves[start..end].iter().position(|&leaf| leaf == id)?;
        Some(chunk.start + local as u32)
    }

    /// Incrementally splice `new_leaves` into document order at `at`.
    pub(crate) fn insert_at(&mut self, at: usize, new_leaves: &[BlockId]) {
        if new_leaves.is_empty() {
            return;
        }
        let added = new_leaves.len() as u32;
        if new_leaves.len() == 1 {
            self.leaves.insert(at, new_leaves[0]);
        } else {
            self.leaves.splice(at..at, new_leaves.iter().copied());
        }
        if self.chunks.is_empty() {
            let id = self.alloc_chunk_id(0);
            self.chunks.push(OrderChunk {
                id,
                start: 0,
                len: added,
            });
            for &leaf in new_leaves {
                self.leaf_to_chunk.insert(leaf, id);
            }
            self.maybe_split(0);
            return;
        }
        let mut c = self
            .chunks
            .partition_point(|ch| (ch.start + ch.len) as usize <= at);
        if c >= self.chunks.len() {
            c = self.chunks.len() - 1;
        }
        let cid = self.chunks[c].id;
        for &leaf in new_leaves {
            self.leaf_to_chunk.insert(leaf, cid);
        }
        self.chunks[c].len += added;
        for ch in &mut self.chunks[c + 1..] {
            ch.start += added;
        }
        self.maybe_split(c);
    }

    /// Incrementally remove `range` from document order.
    pub(crate) fn remove_range(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let removed = range.len() as u32;
        for &leaf in &self.leaves[range.clone()] {
            self.leaf_to_chunk.remove(&leaf);
        }
        self.leaves.drain(range.clone());
        let lo = range.start as u32;
        let hi = range.end as u32;
        let first = self.chunks.partition_point(|ch| ch.start + ch.len <= lo);
        let mut removed_any_chunk = false;
        let mut i = first;
        while i < self.chunks.len() {
            let ch = &mut self.chunks[i];
            let ch_start = ch.start;
            let ch_end = ch.start + ch.len;
            if ch_start >= hi {
                ch.start -= removed;
                i += 1;
                continue;
            }
            let overlap_lo = ch_start.max(lo);
            let overlap_hi = ch_end.min(hi);
            let cut = overlap_hi.saturating_sub(overlap_lo);
            if ch_start > lo {
                ch.start -= (ch_start - lo).min(removed);
            }
            ch.len -= cut;
            if ch.len == 0 {
                let dead_id = self.chunks.remove(i).id;
                self.chunk_pos[dead_id as usize] = u32::MAX;
                removed_any_chunk = true;
            } else {
                i += 1;
            }
        }
        if removed_any_chunk {
            for (pos, ch) in self.chunks.iter().enumerate() {
                self.chunk_pos[ch.id as usize] = pos as u32;
            }
        }
    }

    fn alloc_chunk_id(&mut self, pos: usize) -> u32 {
        let id = self.chunk_pos.len() as u32;
        self.chunk_pos.push(pos as u32);
        id
    }

    fn maybe_split(&mut self, mut c: usize) {
        while self.chunks[c].len as usize > CHUNK_MAX {
            let total = self.chunks[c].len as usize;
            let left_len = total / 2;
            let right_len = total - left_len;
            let right_start = self.chunks[c].start + left_len as u32;
            self.chunks[c].len = left_len as u32;
            let new_id = self.alloc_chunk_id(c + 1);
            self.chunks.insert(
                c + 1,
                OrderChunk {
                    id: new_id,
                    start: right_start,
                    len: right_len as u32,
                },
            );
            for (pos, ch) in self.chunks.iter().enumerate().skip(c + 1) {
                self.chunk_pos[ch.id as usize] = pos as u32;
            }
            let slice = &self.leaves[right_start as usize..(right_start as usize + right_len)];
            for &leaf in slice {
                self.leaf_to_chunk.insert(leaf, new_id);
            }
            if right_len > CHUNK_MAX {
                c += 1;
            }
        }
    }
}
