//! Snapshot-based undo/redo history supporting single-step coalesced transactions.

use super::model::CanvasDocument;

const MAX_HISTORY_ENTRIES: usize = 100;

#[derive(Default)]
pub struct CanvasHistory {
    undo_stack: Vec<CanvasDocument>,
    redo_stack: Vec<CanvasDocument>,
}

impl CanvasHistory {
    pub fn record(&mut self, before: CanvasDocument) {
        if self.undo_stack.last().is_some_and(|prev| *prev == before) {
            return;
        }
        self.undo_stack.push(before);
        if self.undo_stack.len() > MAX_HISTORY_ENTRIES {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self, current: &CanvasDocument) -> Option<CanvasDocument> {
        let prev = self.undo_stack.pop()?;
        self.redo_stack.push(current.clone());
        Some(prev)
    }

    pub fn redo(&mut self, current: &CanvasDocument) -> Option<CanvasDocument> {
        let next = self.redo_stack.pop()?;
        self.undo_stack.push(current.clone());
        Some(next)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn relocate_paths(&mut self, moves: &[(String, String)], is_folder: bool) {
        // Undoing a canvas edit must not undo a workspace file move.
        for snapshot in self.undo_stack.iter_mut().chain(&mut self.redo_stack) {
            snapshot.relocate_paths(moves, is_folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::model::CanvasOp;

    #[test]
    fn undoing_a_batch_deletion_restores_the_tree_without_undoing_a_file_move() {
        let mut history = CanvasHistory::default();
        let mut doc = CanvasDocument::from_json_str(r#"{
            "nodes": [
                {"id":"parent","type":"text","text":"Parent","x":0,"y":0,"width":240,"height":84},
                {"id":"other","type":"text","text":"Other","x":0,"y":0,"width":240,"height":84},
                {"id":"child","type":"file","file":"notes/a.md","x":0,"y":0,"width":240,"height":84,"folio":{"parentId":"parent"}}
            ],
            "edges": [{"id":"hierarchy","fromNode":"parent","toNode":"child","folio":{"kind":"hierarchy"}}]
        }"#).unwrap();
        let (next, report) = doc.with_ops_applied(&[
            CanvasOp::DeleteNode { id: "parent".into(), cascade: false },
            CanvasOp::DeleteNode { id: "other".into(), cascade: false },
        ]).unwrap();
        history.record(std::mem::replace(&mut doc, next));
        assert_eq!(report.deleted_node_ids, ["parent", "other"]);
        assert_eq!(report.deleted_edge_ids, ["hierarchy"]);
        assert_eq!(doc.node("child").unwrap().parent_id(), None);

        let moves = [("notes/a.md".into(), "archive/a.md".into())];
        doc.relocate_paths(&moves, false);
        history.relocate_paths(&moves, false);
        let restored = history.undo(&doc).unwrap();
        assert_eq!(restored.node("child").unwrap().parent_id(), Some("parent"));
        assert_eq!(restored.node("child").unwrap().file.as_deref(), Some("archive/a.md"));
        assert!(restored.edge("hierarchy").is_some());
        assert!(!history.can_undo(), "both deletions belong to one undo step");
        assert_eq!(history.redo(&restored).unwrap(), doc);
    }
}
