//! Snapshot-based undo/redo history for the canvas scene.

use crate::scene::Scene;
use std::collections::HashMap;
use std::sync::Arc;

const HISTORY_LIMIT: usize = 100;

#[derive(Default)]
pub struct History {
    undo_stack: Vec<Scene>,
    redo_stack: Vec<Scene>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record the current scene state BEFORE a mutation is applied.
    pub fn record(&mut self, scene: &Scene) {
        self.undo_stack.push(scene.clone());
        if self.undo_stack.len() > HISTORY_LIMIT {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn relocate_paths(&mut self, moves: &[(String, String)], is_folder: bool) {
        // One ID may have several historical versions. Remap each shared version only once.
        let mut relocated = HashMap::new();
        for el in self
            .undo_stack
            .iter_mut()
            .chain(&mut self.redo_stack)
            .flat_map(|scene| &mut scene.elements)
        {
            let next = relocated
                .entry(Arc::as_ptr(el))
                .or_insert_with(|| el.relocated(moves, is_folder).map(Arc::new));
            if let Some(next) = next {
                *el = next.clone();
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self, scene: &mut Scene) -> bool {
        if let Some(previous) = self.undo_stack.pop() {
            scene.drop_indexes();
            self.redo_stack.push(std::mem::replace(scene, previous));
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self, scene: &mut Scene) -> bool {
        if let Some(next) = self.redo_stack.pop() {
            scene.drop_indexes();
            self.undo_stack.push(std::mem::replace(scene, next));
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Element, ElementKind, ElementStyle, WBounds};

    fn rect() -> Element {
        Element::new(
            ElementKind::Rectangle,
            WBounds::new(0.0, 0.0, 10.0, 10.0),
            ElementStyle::default(),
        )
    }

    #[test]
    fn undo_and_redo_follow_renamed_documents() {
        use crate::{ElementLink, KnowledgeAnchor};
        let mut scene = Scene::new();
        let mut history = History::new();
        let mut shape = rect();
        shape.link = Some(ElementLink::document(KnowledgeAnchor::MarkdownFile {
            path: "old/a.md".into(),
        }));
        let id = scene.add(shape);
        history.record(&scene);
        scene.translate_selection(&[id], 15.0, 0.0);
        history.record(&scene);
        scene.add(rect());
        assert!(history.undo(&mut scene));
        history.relocate_paths(&[("old".into(), "new".into())], true);
        let expected = Some(ElementLink::document(KnowledgeAnchor::MarkdownFile {
            path: "new/a.md".into(),
        }));
        assert!(history.redo(&mut scene));
        assert_eq!(scene.elements[0].link, expected);
        assert_eq!(scene.elements[0].bounds.x, 15.0);
        assert!(history.undo(&mut scene));
        assert!(history.undo(&mut scene));
        assert_eq!(scene.elements[0].link, expected);
        assert_eq!(scene.elements[0].bounds.x, 0.0);
    }

    #[test]
    fn undo_redo_roundtrip() {
        let mut scene = Scene::new();
        let mut history = History::new();

        history.record(&scene);
        scene.add(rect());
        assert_eq!(scene.elements.len(), 1);

        history.record(&scene);
        scene.add(rect());
        assert_eq!(scene.elements.len(), 2);

        assert!(history.undo(&mut scene));
        assert_eq!(scene.elements.len(), 1);
        assert!(history.undo(&mut scene));
        assert_eq!(scene.elements.len(), 0);
        assert!(!history.undo(&mut scene));

        assert!(history.redo(&mut scene));
        assert!(history.redo(&mut scene));
        assert_eq!(scene.elements.len(), 2);
        assert!(!history.redo(&mut scene));
    }

    #[test]
    fn new_mutation_clears_redo() {
        let mut scene = Scene::new();
        let mut history = History::new();
        history.record(&scene);
        scene.add(rect());
        assert!(history.undo(&mut scene));
        history.record(&scene);
        scene.add(rect());
        assert!(!history.can_redo());
    }
}
