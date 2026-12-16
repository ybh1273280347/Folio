use std::sync::Arc;

use super::{
    document::EditorDocument,
    id::{BlockId, FastMap},
};

/// Caret leaves in document order, plus their rank for O(1) comparison
/// (design §4.5). Rebuilt only after structural steps.
#[derive(Default, Debug)]
pub(crate) struct OrderIndex {
    leaves: Vec<BlockId>,
    rank: Arc<FastMap<BlockId, u32>>,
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
        let mut rank = FastMap::with_capacity_and_hasher(leaves.len(), Default::default());
        for (ix, id) in leaves.iter().enumerate() {
            rank.insert(*id, ix as u32);
        }
        Self {
            leaves,
            rank: Arc::new(rank),
        }
    }

    pub(crate) fn leaves(&self) -> &[BlockId] {
        &self.leaves
    }

    pub(crate) fn rank(&self, id: BlockId) -> Option<u32> {
        self.rank.get(&id).copied()
    }

    pub(crate) fn rank_map(&self) -> Arc<FastMap<BlockId, u32>> {
        self.rank.clone()
    }
}
