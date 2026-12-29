use super::{
    selection::BlockSelection,
    step::Step,
    transaction::{EditOrigin, Transaction},
};

const MAX_UNDO_ENTRIES: usize = 1000;

/// Mirrors `input::base::undo_manager::EditIntent` (D11).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum EditIntent {
    Typing,
    Backspace,
    DeleteForward,
    WordBackspace,
    WordDelete,
    Atomic,
}

impl From<EditOrigin> for EditIntent {
    fn from(origin: EditOrigin) -> Self {
        match origin {
            EditOrigin::Typing => Self::Typing,
            EditOrigin::Backspace => Self::Backspace,
            EditOrigin::DeleteForward => Self::DeleteForward,
            EditOrigin::WordBackspace => Self::WordBackspace,
            EditOrigin::WordDelete => Self::WordDelete,
            _ => Self::Atomic,
        }
    }
}

#[derive(Debug)]
pub(crate) struct UndoEntry {
    pub(crate) source_before: super::source::SourceDocument,
    pub(crate) source_after: super::source::SourceDocument,
    intent: EditIntent,
    /// Forward steps, in application order (for redo).
    pub(crate) steps: Vec<Step>,
    /// Inverse steps stored in forward-application order so coalescing appends
    /// in O(1) amortized; undo replays `inverse_rev.iter().rev()`.
    pub(crate) inverse_rev: Vec<Step>,
    pub(crate) selection_before: BlockSelection,
    pub(crate) selection_after: BlockSelection,
}

impl UndoEntry {
    fn absorb(&mut self, tx: Transaction, after: super::source::SourceDocument) {
        self.source_after = after;
        self.steps.extend(tx.steps);
        self.inverse_rev.extend(tx.inverse.into_iter().rev());
        self.selection_after = tx.selection_after;
    }
}

/// History with `UndoManager`'s semantics over block transactions: adjacent
/// edits with the same non-atomic intent coalesce until an explicit boundary
/// (caret move, blur); nested begin/commit brackets group edits.
#[derive(Debug, Default)]
pub(crate) struct BlockUndoManager {
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
    boundary: bool,
    depth: usize,
    pending: Option<UndoEntry>,
}

impl BlockUndoManager {
    /// Whether recording a non-empty transaction with `origin` will coalesce into
    /// the current top undo/pending entry (so `source_before` is not needed and
    /// the previous `source_after` can be dropped before mutating `SourceDocument`).
    pub(crate) fn will_coalesce(&self, origin: EditOrigin) -> bool {
        if self.depth > 0 {
            return self.pending.is_some();
        }
        let intent = EditIntent::from(origin);
        !self.boundary
            && intent != EditIntent::Atomic
            && self.undo.last().is_some_and(|last| last.intent == intent)
    }

    /// Drop the superseded `source_after` on the coalescing target before mutating
    /// the live `SourceDocument`, allowing `Arc::make_mut` to edit in place.
    pub(crate) fn release_coalesced_after(&mut self, origin: EditOrigin) {
        if !self.will_coalesce(origin) {
            return;
        }
        let dummy = super::source::SourceDocument::empty();
        if self.depth > 0 {
            if let Some(pending) = &mut self.pending {
                pending.source_after = dummy;
            }
        } else if let Some(last) = self.undo.last_mut() {
            last.source_after = dummy;
        }
    }

    pub(crate) fn record(&mut self, tx: Transaction, before: Option<super::source::SourceDocument>, after: super::source::SourceDocument) {
        if tx.is_empty() {
            self.break_coalescing();
            return;
        }
        let intent = EditIntent::from(tx.origin);
        if self.depth > 0 {
            match &mut self.pending {
                Some(pending) => pending.absorb(tx, after),
                None => self.pending = Some(Self::entry(
                    tx,
                    EditIntent::Atomic,
                    before.expect("non-coalesced transaction captures source_before"),
                    after,
                )),
            }
            return;
        }
        self.redo.clear();
        match self.undo.last_mut() {
            Some(last)
                if !self.boundary && intent != EditIntent::Atomic && last.intent == intent =>
            {
                last.absorb(tx, after)
            }
            _ => {
                self.undo.push(Self::entry(
                    tx,
                    intent,
                    before.expect("non-coalesced transaction captures source_before"),
                    after,
                ));
                if self.undo.len() > MAX_UNDO_ENTRIES {
                    self.undo.remove(0);
                }
            }
        }
        self.boundary = intent == EditIntent::Atomic;
    }

    fn entry(tx: Transaction, intent: EditIntent, source_before: super::source::SourceDocument, source_after: super::source::SourceDocument) -> UndoEntry {
        let mut inverse_rev = tx.inverse;
        inverse_rev.reverse();
        UndoEntry {
            source_before,
            source_after,
            intent,
            steps: tx.steps,
            inverse_rev,
            selection_before: tx.selection_before,
            selection_after: tx.selection_after,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn begin_transaction(&mut self) {
        self.depth += 1;
    }

    #[allow(dead_code)]
    pub(crate) fn commit_transaction(&mut self) {
        self.depth = self.depth.saturating_sub(1);
        if self.depth == 0
            && let Some(entry) = self.pending.take()
        {
            self.redo.clear();
            self.undo.push(entry);
            self.boundary = true;
        }
    }

    pub(crate) fn break_coalescing(&mut self) {
        self.boundary = true;
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(crate) fn pop_undo(&mut self) -> Option<UndoEntry> {
        self.boundary = true;
        self.undo.pop()
    }

    pub(crate) fn push_redo(&mut self, entry: UndoEntry) {
        self.redo.push(entry);
    }

    pub(crate) fn pop_redo(&mut self) -> Option<UndoEntry> {
        self.boundary = true;
        self.redo.pop()
    }

    pub(crate) fn push_undo(&mut self, entry: UndoEntry) {
        self.undo.push(entry);
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub(crate) fn last_undo_steps(&self) -> Option<&[Step]> {
        self.undo.last().map(|entry| entry.steps.as_slice())
    }
}
