//! The canvas scene: ordered elements, endpoint bindings, z-order operations, and `.canvas` v2 JSON format.

pub mod element;

pub use element::*;

use crate::camera::Camera;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const SCENE_TYPE: &str = "folio-canvas";
pub const SCENE_VERSION: u32 = 2;

#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// z-order: later elements are painted on top.
    pub elements: Vec<Element>,
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, element: Element) -> ElementId {
        let id = element.id;
        self.elements.push(element);
        id
    }

    pub fn remove(&mut self, id: ElementId) -> Option<Element> {
        let idx = self.elements.iter().position(|e| e.id == id)?;
        Some(self.elements.remove(idx))
    }

    pub fn get(&self, id: ElementId) -> Option<&Element> {
        self.elements.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: ElementId) -> Option<&mut Element> {
        self.elements.iter_mut().find(|e| e.id == id)
    }

    pub fn find_by_id_str(&self, id_str: &str) -> Option<ElementId> {
        if let Ok(uuid) = uuid::Uuid::parse_str(id_str)
            && self.get(uuid).is_some()
        {
            return Some(uuid);
        }
        self.elements
            .iter()
            .find(|e| e.id.to_string().starts_with(id_str))
            .map(|e| e.id)
    }

    pub fn hit_test(&self, p: WPoint, tol: f64) -> Option<ElementId> {
        self.elements
            .iter()
            .rev()
            .find(|e| e.hit_test(p, tol))
            .map(|e| e.id)
    }

    /// Topmost bindable shape/NoteCard at `p` (within `tol`) for arrow snapping.
    pub fn hit_bindable(&self, p: WPoint, tol: f64, exclude: Option<ElementId>) -> Option<ElementId> {
        self.elements
            .iter()
            .rev()
            .find(|e| Some(e.id) != exclude && e.is_bindable() && e.bounds.inflate(tol, tol).contains(p))
            .map(|e| e.id)
    }

    pub fn elements_in(&self, bounds: &WBounds) -> Vec<ElementId> {
        self.elements
            .iter()
            .filter(|e| bounds.intersects(&e.bounds))
            .map(|e| e.id)
            .collect()
    }

    pub fn content_bounds(&self) -> Option<WBounds> {
        let mut iter = self.elements.iter();
        let first = iter.next()?;
        Some(iter.fold(first.bounds, |acc, e| acc.union(&e.bounds)))
    }

    pub fn next_free_origin(&self) -> WPoint {
        match self.content_bounds() {
            Some(b) => WPoint::new(b.x, b.bottom() + 48.0),
            None => WPoint::new(80.0, 80.0),
        }
    }

    /// Find bound label element belonging to `container_id`, if any.
    pub fn bound_label_of(&self, container_id: ElementId) -> Option<ElementId> {
        self.elements
            .iter()
            .find(|e| e.container_id() == Some(container_id))
            .map(|e| e.id)
    }

    /// Re-sync any Line/Arrow endpoints bound to elements in `moved_ids`.
    pub fn sync_bindings_for(&mut self, moved_ids: &[ElementId]) {
        if moved_ids.is_empty() {
            return;
        }
        let target_bounds: HashMap<ElementId, WBounds> = moved_ids
            .iter()
            .filter_map(|id| self.get(*id).map(|e| (*id, e.bounds)))
            .collect();
        if target_bounds.is_empty() {
            return;
        }
        for el in &mut self.elements {
            let (start_b, end_b, count) = match &el.kind {
                ElementKind::Line {
                    points,
                    start_binding,
                    end_binding,
                }
                | ElementKind::Arrow {
                    points,
                    start_binding,
                    end_binding,
                    ..
                } => (*start_binding, *end_binding, points.len()),
                _ => continue,
            };
            if count < 2 {
                continue;
            }
            if let Some(sb) = start_b
                && let Some(bounds) = target_bounds.get(&sb.element_id)
            {
                el.set_absolute_point(0, bounds.anchor_point(sb.rel_x, sb.rel_y));
            }
            if let Some(eb) = end_b
                && let Some(bounds) = target_bounds.get(&eb.element_id)
            {
                let last = count - 1;
                el.set_absolute_point(last, bounds.anchor_point(eb.rel_x, eb.rel_y));
            }
        }
    }

    /// Detach any endpoint bindings pointing to removed elements.
    pub fn clear_bindings_to(&mut self, deleted_ids: &[ElementId]) {
        if deleted_ids.is_empty() {
            return;
        }
        for el in &mut self.elements {
            match &mut el.kind {
                ElementKind::Line {
                    start_binding,
                    end_binding,
                    ..
                }
                | ElementKind::Arrow {
                    start_binding,
                    end_binding,
                    ..
                } => {
                    if start_binding.is_some_and(|b| deleted_ids.contains(&b.element_id)) {
                        *start_binding = None;
                    }
                    if end_binding.is_some_and(|b| deleted_ids.contains(&b.element_id)) {
                        *end_binding = None;
                    }
                }
                _ => {}
            }
        }
    }

    /// Remaps all NoteCard target paths after file/folder moves.
    pub fn relocate_paths(&mut self, moves: &[(String, String)], is_folder: bool) -> bool {
        let mut changed = false;
        for el in &mut self.elements {
            if el.relocate_paths(moves, is_folder) {
                changed = true;
            }
        }
        changed
    }

    // --- Z-order operations --------------------------------------------

    pub fn move_to_front(&mut self, ids: &[ElementId]) {
        self.elements.sort_by_key(|e| ids.contains(&e.id));
    }

    pub fn send_to_back(&mut self, ids: &[ElementId]) {
        self.elements.sort_by_key(|e| !ids.contains(&e.id));
    }

    pub fn bring_forward(&mut self, ids: &[ElementId]) {
        for i in (0..self.elements.len().saturating_sub(1)).rev() {
            if ids.contains(&self.elements[i].id) && !ids.contains(&self.elements[i + 1].id) {
                self.elements.swap(i, i + 1);
            }
        }
    }

    pub fn send_backward(&mut self, ids: &[ElementId]) {
        for i in 1..self.elements.len() {
            if ids.contains(&self.elements[i].id) && !ids.contains(&self.elements[i - 1].id) {
                self.elements.swap(i, i - 1);
            }
        }
    }

    pub fn can_front(&self, ids: &[ElementId]) -> bool {
        self.elements
            .iter()
            .rev()
            .take_while(|e| ids.contains(&e.id))
            .count()
            < ids
                .iter()
                .filter(|id| self.elements.iter().any(|e| e.id == **id))
                .count()
    }

    pub fn can_back(&self, ids: &[ElementId]) -> bool {
        self.elements
            .iter()
            .take_while(|e| ids.contains(&e.id))
            .count()
            < ids
                .iter()
                .filter(|id| self.elements.iter().any(|e| e.id == **id))
                .count()
    }

    pub fn can_forward(&self, ids: &[ElementId]) -> bool {
        (0..self.elements.len().saturating_sub(1))
            .any(|i| ids.contains(&self.elements[i].id) && !ids.contains(&self.elements[i + 1].id))
    }

    pub fn can_backward(&self, ids: &[ElementId]) -> bool {
        (1..self.elements.len())
            .any(|i| ids.contains(&self.elements[i].id) && !ids.contains(&self.elements[i - 1].id))
    }
}

/// On-disk Folio `.canvas` v2 JSON format.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneFile {
    pub r#type: String,
    pub version: u32,
    #[serde(default)]
    pub camera: Camera,
    #[serde(default)]
    pub elements: Vec<Element>,
    #[serde(default)]
    pub show_grid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<u32>,
}

impl Default for SceneFile {
    fn default() -> Self {
        Self {
            r#type: SCENE_TYPE.to_string(),
            version: SCENE_VERSION,
            camera: Camera::default(),
            elements: Vec::new(),
            show_grid: false,
            background: None,
        }
    }
}

impl SceneFile {
    pub fn new(scene: &Scene, camera: Camera, show_grid: bool, background: Option<u32>) -> Self {
        Self {
            r#type: SCENE_TYPE.to_string(),
            version: SCENE_VERSION,
            camera,
            elements: scene.elements.clone(),
            show_grid,
            background,
        }
    }

    pub fn empty_json() -> String {
        serde_json::to_string_pretty(&Self::default()).expect("empty SceneFile serializes")
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Parse a Folio `.canvas` v2 file. Blank or `{}` input initializes an empty canvas.
    pub fn parse(json: &str) -> Result<Self, String> {
        let trimmed = json.trim();
        if trimmed.is_empty() || trimmed == "{}" {
            return Ok(Self::default());
        }
        let file: SceneFile = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
        if file.r#type != SCENE_TYPE && file.r#type != "boundless-scene" {
            return Err(format!("不支持的画布格式 (type = {:?})", file.r#type));
        }
        if file.version > SCENE_VERSION {
            return Err(format!(
                "画布文件版本 {} 高于当前支持的版本 {}",
                file.version, SCENE_VERSION
            ));
        }
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_file_roundtrip_and_bindings_sync() {
        let mut scene = Scene::new();
        let rect = Element::new(
            ElementKind::Rectangle,
            WBounds::new(100.0, 100.0, 120.0, 80.0),
            ElementStyle::default(),
        );
        let rect_id = scene.add(rect);
        let arrow = Element::from_absolute_points(
            |points| ElementKind::Arrow {
                points,
                end_arrowhead: true,
                start_arrowhead: false,
                start_binding: None,
                end_binding: Some(EndpointBinding {
                    element_id: rect_id,
                    rel_x: 0.0,
                    rel_y: 0.5,
                }),
            },
            vec![WPoint::new(0.0, 140.0), WPoint::new(100.0, 140.0)],
            ElementStyle::default(),
        );
        let arrow_id = scene.add(arrow);

        // Move the rectangle and ensure the bound arrow tip follows.
        scene.get_mut(rect_id).unwrap().translate(50.0, 30.0);
        scene.sync_bindings_for(&[rect_id]);
        let pts = scene.get(arrow_id).unwrap().absolute_points();
        assert_eq!(pts[1], WPoint::new(150.0, 170.0));

        let file = SceneFile::new(&scene, Camera::default(), true, None);
        let json = file.to_json_pretty().unwrap();
        let parsed = SceneFile::parse(&json).unwrap();
        assert_eq!(parsed.elements.len(), 2);
        assert!(parsed.show_grid);
    }
}
