use std::ops::Range;

use super::{
    document::{BlockContent, EditorDocument},
    id::BlockId,
    inline::InlineText,
    kind::BlockKindData,
    selection::BlockSelection,
    step::{DetachedBlock, Step, StepError, StepMap},
};

/// Why an edit happened; drives undo coalescing.
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditOrigin {
    Typing,
    Backspace,
    DeleteForward,
    /// A word delete backwards (D21); coalesces only with word deletes.
    WordBackspace,
    /// A word delete forwards (D21); coalesces only with word deletes.
    WordDelete,
    Ime,
    Paste,
    Cut,
    Command(&'static str),
    InputRule(&'static str),
    Api,
    Undo,
    Redo,
}

/// A committed group of steps. Opaque.
#[derive(Clone, Debug)]
pub struct Transaction {
    pub(crate) containers: Vec<super::source_structure::Container>,
    pub(crate) source_edits: Vec<super::source::SourceEdit>,
    pub(crate) steps: Vec<Step>,
    pub(crate) inverse: Vec<Step>,
    pub(crate) maps: Vec<StepMap>,
    pub(crate) selection_before: BlockSelection,
    pub(crate) selection_after: BlockSelection,
    pub(crate) origin: EditOrigin,
}

impl Transaction {
    /// Map a selection through every step; `None` if an endpoint's block
    /// was removed.
    pub(crate) fn map_selection(&self, selection: &BlockSelection) -> Option<BlockSelection> {
        let map = |mut p| {
            for step_map in &self.maps {
                p = step_map.map(p)?;
            }
            Some(p)
        };
        match selection {
            BlockSelection::Text { anchor, head } => Some(BlockSelection::Text {
                anchor: map(*anchor)?,
                head: map(*head)?,
            }),
            BlockSelection::Blocks { .. } | BlockSelection::Cells { .. } => Some(selection.clone()),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Re-apply recorded steps (redo).
    pub(crate) fn replay(steps: &[Step], doc: &mut EditorDocument) -> Result<(), StepError> {
        Self::replay_iter(steps.iter(), doc)
    }

    /// Re-apply inverse steps stored in forward-application order (undo).
    pub(crate) fn replay_rev(steps: &[Step], doc: &mut EditorDocument) -> Result<(), StepError> {
        Self::replay_iter(steps.iter().rev(), doc)
    }

    fn replay_iter<'a>(
        steps: impl IntoIterator<Item = &'a Step>,
        doc: &mut EditorDocument,
    ) -> Result<(), StepError> {
        for step in steps {
            step.apply(doc)?;
        }
        if doc.footnotes_dirty {
            doc.footnote_numbers.borrow_mut().take();
        }
        doc.footnotes_dirty = false;
        doc.revision += 1;
        doc.refresh_order();
        doc.finalize_leaf_edits();
        Ok(())
    }
}

/// Builds a transaction against the live document. Every change goes
/// through [`TransactionBuilder::step`], which records the step and its
/// inverse.
pub(crate) struct TransactionBuilder<'a> {
    containers: Vec<super::source_structure::Container>,
    pub(crate) source_edits: Vec<super::source::SourceEdit>,
    pub(crate) doc: &'a mut EditorDocument,
    steps: Vec<Step>,
    inverse: Vec<Step>,
    maps: Vec<StepMap>,
    /// `None` forces a full-tree normalization walk (used on document import);
    /// `Some(ids)` limits structural checks to containers touched by this
    /// transaction so edits in long documents stay O(1).
    dirty_containers: Option<Vec<BlockId>>,
    /// `(parent, around_index)` hints for adjacent same-type list merging
    /// without scanning every child of a large root container.
    dirty_list_neighbors: Vec<(BlockId, usize)>,
}

impl<'a> TransactionBuilder<'a> {
    pub(crate) fn new(doc: &'a mut EditorDocument) -> Self {
        Self {
            containers: Vec::new(),
            source_edits: Vec::new(),
            doc,
            steps: Vec::new(),
            inverse: Vec::new(),
            maps: Vec::new(),
            dirty_containers: Some(Vec::new()),
            dirty_list_neighbors: Vec::new(),
        }
    }

    pub(crate) fn new_full(doc: &'a mut EditorDocument) -> Self {
        Self {
            containers: Vec::new(),
            source_edits: Vec::new(),
            doc,
            steps: Vec::new(),
            inverse: Vec::new(),
            maps: Vec::new(),
            dirty_containers: None,
            dirty_list_neighbors: Vec::new(),
        }
    }

    fn mark_dirty_container(&mut self, id: BlockId) {
        if let Some(dirty) = &mut self.dirty_containers
            && !dirty.contains(&id)
        {
            dirty.push(id);
        }
    }

    fn mark_dirty_subtree_containers(&mut self, block: &DetachedBlock) {
        if let super::step::DetachedContent::Children(children) = &block.content {
            self.mark_dirty_container(block.id);
            for child in children {
                self.mark_dirty_subtree_containers(child);
            }
        }
    }

    fn record_step_dirty(&mut self, step: &Step) {
        if self.dirty_containers.is_none() {
            return;
        }
        match step {
            Step::ReplaceText { .. } | Step::ReplacePlain { .. } => {}
            Step::InsertBlocks {
                parent,
                index,
                blocks,
            } => {
                self.mark_dirty_container(*parent);
                if let Some(grandparent) = self.doc.parent(*parent) {
                    self.mark_dirty_container(grandparent);
                }
                for block in blocks {
                    self.mark_dirty_subtree_containers(block);
                }
                self.dirty_list_neighbors.push((*parent, *index));
                if blocks.len() > 1 {
                    self.dirty_list_neighbors
                        .push((*parent, index + blocks.len() - 1));
                }
            }
            Step::RemoveBlocks { parent, range } => {
                self.mark_dirty_container(*parent);
                if let Some(grandparent) = self.doc.parent(*parent) {
                    self.mark_dirty_container(grandparent);
                }
                self.dirty_list_neighbors.push((*parent, range.start));
            }
            Step::SetKind { block, .. } | Step::SetStyle { block, .. } => {
                self.mark_dirty_container(*block);
                if let Some(parent) = self.doc.parent(*block) {
                    self.mark_dirty_container(parent);
                    if let Some((_, ix)) = self.doc.index_in_parent(*block) {
                        self.dirty_list_neighbors.push((parent, ix));
                    }
                }
            }
        }
    }

    pub(crate) fn step(&mut self, step: Step) -> Result<StepMap, StepError> {
        if let Step::RemoveBlocks { parent, .. } | Step::InsertBlocks { parent, .. }
            | Step::SetKind { block: parent, kind: BlockKindData::List { .. } } = &step
            && self.dirty_containers.is_some()
            && let Some(id) = self.doc.top_level_ancestor(*parent)
            && !self.containers.iter().any(|c| c.id == id)
            && let Some(container) = super::source_structure::Container::capture(self.doc, id)
        {
            self.containers.push(container);
        }
        let (inverse, map) = step.apply(self.doc)?;
        self.record_step_dirty(&step);
        self.steps.push(step);
        self.inverse.push(inverse);
        self.maps.push(map.clone());
        Ok(map)
    }

    pub(crate) fn replace_text(
        &mut self,
        block: BlockId,
        range: Range<usize>,
        insert: InlineText,
    ) -> Result<(), StepError> {
        if range.is_empty() && insert.is_empty() {
            return Ok(());
        }
        self.step(Step::ReplaceText {
            block,
            range,
            insert,
        })
        .map(|_| ())
    }

    pub(crate) fn replace_plain(
        &mut self,
        block: BlockId,
        range: Range<usize>,
        insert: &str,
    ) -> Result<(), StepError> {
        if range.is_empty() && insert.is_empty() {
            return Ok(());
        }
        self.step(Step::ReplacePlain {
            block,
            range,
            insert: insert.to_string(),
        })
        .map(|_| ())
    }

    pub(crate) fn insert(
        &mut self,
        parent: BlockId,
        index: usize,
        blocks: Vec<DetachedBlock>,
    ) -> Result<(), StepError> {
        if blocks.is_empty() {
            return Ok(());
        }
        self.step(Step::InsertBlocks {
            parent,
            index,
            blocks,
        })
        .map(|_| ())
    }

    /// Remove blocks and return copies of them (ids kept) so callers can
    /// re-insert them elsewhere: a move is remove + insert.
    pub(crate) fn remove(
        &mut self,
        parent: BlockId,
        range: Range<usize>,
    ) -> Result<Vec<DetachedBlock>, StepError> {
        if range.is_empty() {
            return Ok(Vec::new());
        }
        self.step(Step::RemoveBlocks { parent, range })?;
        match self.inverse.last() {
            Some(Step::InsertBlocks { blocks, .. }) => Ok(blocks.clone()),
            _ => Err(StepError::OutOfRange),
        }
    }

    pub(crate) fn remove_block(&mut self, id: BlockId) -> Result<DetachedBlock, StepError> {
        let (parent, index) = self
            .doc
            .index_in_parent(id)
            .ok_or(StepError::UnknownBlock(id))?;
        self.remove(parent, index..index + 1)?
            .pop()
            .ok_or(StepError::OutOfRange)
    }

    /// Move `id` (keeping ids) to `index` of `parent`, where `index` counts
    /// the target's children *after* the block has been taken out.
    pub(crate) fn move_block(
        &mut self,
        id: BlockId,
        parent: BlockId,
        index: usize,
    ) -> Result<(), StepError> {
        let block = self.remove_block(id)?;
        self.insert(parent, index, vec![block])
    }

    pub(crate) fn set_kind(
        &mut self,
        block: BlockId,
        kind: BlockKindData,
    ) -> Result<(), StepError> {
        if self.doc.kind(block) == Some(&kind) {
            return Ok(());
        }
        self.step(Step::SetKind { block, kind }).map(|_| ())
    }

    pub(crate) fn set_style(
        &mut self,
        block: BlockId,
        style: super::style::BlockStyle,
    ) -> Result<(), StepError> {
        if self.doc.block_style(block) == style {
            return Ok(());
        }
        self.step(Step::SetStyle { block, style }).map(|_| ())
    }

    /// Structural normalization (design §5.1), appended as ordinary steps so
    /// undo stays exact:
    /// - a `List` holds only `ListItem`s,
    /// - a `ListItem` starts with a leaf,
    /// - a fold starts with an editable title paragraph,
    /// - no container other than `Root` is empty,
    /// - adjacent sibling lists of the same type are merged (Markdown cannot
    ///   write them apart),
    /// - there is at least one caret leaf.
    pub(crate) fn normalize(&mut self) -> Result<(), StepError> {
        // Pure leaf text/plain edits cannot violate structural invariants.
        if !self.doc.structure_dirty {
            return Ok(());
        }
        loop {
            let Some(fix) = self.find_violation() else {
                return Ok(());
            };
            match fix {
                Fix::RemoveEmpty(id) => {
                    self.remove_block(id)?;
                }
                Fix::WrapInItem(id) => {
                    let (parent, index) = self
                        .doc
                        .index_in_parent(id)
                        .ok_or(StepError::UnknownBlock(id))?;
                    let block = self.remove_block(id)?;
                    let item = DetachedBlock::container(
                        BlockKindData::ListItem {
                            checked: None,
                            spread: false,
                        },
                        vec![block],
                    );
                    self.insert(parent, index, vec![item])?;
                }
                Fix::LeadingParagraph(item) => {
                    self.insert(item, 0, vec![DetachedBlock::paragraph(InlineText::new())])?;
                }
                Fix::MergeLists(first, second) => {
                    let count = self.doc.children(second).len();
                    let items = self.remove(second, 0..count)?;
                    let len = self.doc.children(first).len();
                    self.insert(first, len, items)?;
                    self.remove_block(second)?;
                }
                Fix::UnwrapContainer(id) => {
                    let (parent, index) = self
                        .doc
                        .index_in_parent(id)
                        .ok_or(StepError::UnknownBlock(id))?;
                    let count = self.doc.children(id).len();
                    let moved = self.remove(id, 0..count)?;
                    self.remove_block(id)?;
                    if !moved.is_empty() {
                        self.insert(parent, index, moved)?;
                    }
                }
                Fix::UnwrapSingleColumn(columns_id) => {
                    let (parent, index) = self
                        .doc
                        .index_in_parent(columns_id)
                        .ok_or(StepError::UnknownBlock(columns_id))?;
                    let col_id = self.doc.children(columns_id)[0];
                    let count = self.doc.children(col_id).len();
                    let moved = self.remove(col_id, 0..count)?;
                    self.remove_block(columns_id)?;
                    if !moved.is_empty() {
                        self.insert(parent, index, moved)?;
                    }
                }
                Fix::EjectNonColumn(stray) => {
                    let (columns_id, _) = self
                        .doc
                        .index_in_parent(stray)
                        .ok_or(StepError::UnknownBlock(stray))?;
                    let (parent, index) = self
                        .doc
                        .index_in_parent(columns_id)
                        .ok_or(StepError::UnknownBlock(columns_id))?;
                    let block = self.remove_block(stray)?;
                    self.insert(parent, index + 1, vec![block])?;
                }
                Fix::MergeOverflowColumn(columns_id) => {
                    let children = self.doc.children(columns_id);
                    let len = children.len();
                    let target = children[len - 2];
                    let extra = children[len - 1];
                    let count = self.doc.children(extra).len();
                    let moved = self.remove(extra, 0..count)?;
                    let dst_len = self.doc.children(target).len();
                    if !moved.is_empty() {
                        self.insert(target, dst_len, moved)?;
                    }
                    self.remove_block(extra)?;
                }
                Fix::NormalizeColumnWidths(columns_id) => {
                    let cols: Vec<BlockId> = self.doc.children(columns_id).to_vec();
                    let raw: Vec<u16> = cols
                        .iter()
                        .map(|c| match self.doc.kind(*c) {
                            Some(BlockKindData::Column { width }) => *width,
                            _ => 0,
                        })
                        .collect();
                    let normalized = super::kind::normalize_column_widths(&raw);
                    for (col_id, width) in cols.into_iter().zip(normalized) {
                        self.set_kind(col_id, BlockKindData::Column { width })?;
                    }
                }
                Fix::NoLeaf => {
                    let root = self.doc.root;
                    let len = self.doc.children(root).len();
                    self.insert(root, len, vec![DetachedBlock::paragraph(InlineText::new())])?;
                }
            }
        }
    }

    fn check_container(&self, id: BlockId, check_all_windows: bool) -> Option<Fix> {
        let doc = &*self.doc;
        let entry = doc.get(id)?;
        let BlockContent::Children(children) = &entry.content else {
            return None;
        };
        if matches!(entry.kind, BlockKindData::Fold { .. })
            && !children
                .first()
                .is_some_and(|child| matches!(doc.kind(*child), Some(BlockKindData::Paragraph)))
        {
            return Some(Fix::LeadingParagraph(id));
        }
        // A row may be entirely covered by cells starting above it.
        if children.is_empty()
            && !matches!(
                entry.kind,
                BlockKindData::Root | BlockKindData::HtmlTableRow(_)
            )
        {
            return Some(Fix::RemoveEmpty(id));
        }
        if let BlockKindData::List { .. } = entry.kind
            && let Some(stray) = children
                .iter()
                .find(|c| !matches!(doc.kind(**c), Some(BlockKindData::ListItem { .. })))
        {
            return Some(Fix::WrapInItem(*stray));
        }
        if let BlockKindData::ListItem { .. } = entry.kind
            && !children.first().is_some_and(|c| doc.is_caret_leaf(*c))
        {
            return Some(Fix::LeadingParagraph(id));
        }
        if matches!(entry.kind, BlockKindData::Columns) {
            if doc.parent(id) != Some(doc.root) {
                return Some(Fix::UnwrapContainer(id));
            }
            if let Some(&stray) = children
                .iter()
                .find(|c| !matches!(doc.kind(**c), Some(BlockKindData::Column { .. })))
            {
                return Some(Fix::EjectNonColumn(stray));
            }
            if children.len() == 1 {
                return Some(Fix::UnwrapSingleColumn(id));
            }
            if children.len() > super::kind::MAX_COLUMNS {
                return Some(Fix::MergeOverflowColumn(id));
            }
            let raw: Vec<u16> = children
                .iter()
                .map(|c| match doc.kind(*c) {
                    Some(BlockKindData::Column { width }) => *width,
                    _ => 0,
                })
                .collect();
            let normalized = super::kind::normalize_column_widths(&raw);
            if raw != normalized {
                return Some(Fix::NormalizeColumnWidths(id));
            }
        }
        if matches!(entry.kind, BlockKindData::Column { .. })
            && !doc
                .parent(id)
                .is_some_and(|p| matches!(doc.kind(p), Some(BlockKindData::Columns)))
        {
            return Some(Fix::UnwrapContainer(id));
        }
        if check_all_windows {
            for pair in children.windows(2) {
                if let (
                    Some(BlockKindData::List { ordered: a, .. }),
                    Some(BlockKindData::List { ordered: b, .. }),
                ) = (doc.kind(pair[0]), doc.kind(pair[1]))
                    && a == b
                {
                    return Some(Fix::MergeLists(pair[0], pair[1]));
                }
            }
        }
        None
    }

    fn find_violation(&self) -> Option<Fix> {
        let doc = &*self.doc;
        if let Some(dirty) = &self.dirty_containers {
            for &id in dirty {
                if let Some(fix) = self.check_container(id, id != doc.root) {
                    return Some(fix);
                }
            }
            for &(parent, idx) in &self.dirty_list_neighbors {
                let children = doc.children(parent);
                let lo = idx.saturating_sub(1);
                let hi = (idx + 2).min(children.len());
                if lo < hi {
                    for pair in children[lo..hi].windows(2) {
                        if let (
                            Some(BlockKindData::List { ordered: a, .. }),
                            Some(BlockKindData::List { ordered: b, .. }),
                        ) = (doc.kind(pair[0]), doc.kind(pair[1]))
                            && a == b
                        {
                            return Some(Fix::MergeLists(pair[0], pair[1]));
                        }
                    }
                }
            }
            if doc.leaf_count == 0 {
                return Some(Fix::NoLeaf);
            }
            return None;
        }
        let mut stack = vec![doc.root];
        while let Some(id) = stack.pop() {
            if let Some(fix) = self.check_container(id, true) {
                return Some(fix);
            }
            if let Some(BlockContent::Children(children)) = doc.get(id).map(|e| &e.content) {
                stack.extend(children.iter().copied());
            }
        }
        if doc.leaf_count == 0 {
            return Some(Fix::NoLeaf);
        }
        None
    }

    pub(crate) fn finish(
        mut self,
        origin: EditOrigin,
        selection_before: BlockSelection,
        selection_after: BlockSelection,
    ) -> Result<Transaction, StepError> {
        self.normalize()?;
        if !self.steps.is_empty() {
            self.doc.revision += 1;
        }
        self.doc.refresh_order();
        self.doc.finalize_leaf_edits();
        debug_assert_eq!(self.doc.check_invariants(), Ok(()));
        let mut inverse = self.inverse;
        inverse.reverse();
        Ok(Transaction {
            containers: self.containers,
            source_edits: self.source_edits,
            steps: self.steps,
            inverse,
            maps: self.maps,
            selection_before,
            selection_after,
            origin,
        })
    }

    /// Undo whatever was applied so far (used when a command fails halfway).
    pub(crate) fn rollback(self) {
        for step in self.inverse.iter().rev() {
            step.apply(self.doc).expect("recorded inverse restores the applied step");
        }
        self.doc.pending_leaf_edits.clear();
        self.doc.footnotes_dirty = false;
        self.doc.refresh_order();
    }
}

enum Fix {
    RemoveEmpty(BlockId),
    WrapInItem(BlockId),
    LeadingParagraph(BlockId),
    MergeLists(BlockId, BlockId),
    UnwrapContainer(BlockId),
    UnwrapSingleColumn(BlockId),
    EjectNonColumn(BlockId),
    MergeOverflowColumn(BlockId),
    NormalizeColumnWidths(BlockId),
    NoLeaf,
}
