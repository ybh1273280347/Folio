//! The canvas scene: ordered elements, endpoint bindings, z-order operations, and `.canvas` v2 JSON format.

pub mod element;
mod spatial;

pub use element::*;

use crate::camera::Camera;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const SCENE_TYPE: &str = "folio-canvas";
pub const SCENE_VERSION: u32 = 2;

#[derive(Debug, Default)]
pub struct Scene {
    /// z-order: later elements are painted on top.
    /// History shares unchanged elements. Only acquire mutable access after matching a write.
    pub(crate) elements: Vec<Arc<Element>>,
    grid: std::cell::RefCell<spatial::Grid>,
}

impl Clone for Scene {
    fn clone(&self) -> Self {
        Self::from_elements(self.elements.clone())
    }
}

impl Scene {
    pub fn from_elements(elements: Vec<Arc<Element>>) -> Self {
        Self { elements, ..Self::default() }
    }

    pub fn elements(&self) -> &[Arc<Element>] { &self.elements }

    pub fn into_elements(self) -> Vec<Arc<Element>> { self.elements }

    pub fn elements_mut(&mut self) -> &mut [Arc<Element>] {
        self.drop_indexes();
        &mut self.elements
    }

    pub(crate) fn drop_indexes(&mut self) {
        *self.grid.get_mut() = Default::default();
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, element: Element) -> ElementId {
        let id = element.id;
        self.elements.push(Arc::new(element));
        id
    }

    pub fn remove(&mut self, id: ElementId) -> Option<Element> {
        let idx = self.elements.iter().position(|e| e.id == id)?;
        *self.grid.get_mut() = Default::default();
        Some(Arc::unwrap_or_clone(self.elements.remove(idx)))
    }

    pub fn get(&self, id: ElementId) -> Option<&Element> {
        self.elements.iter().find(|e| e.id == id).map(Arc::as_ref)
    }

    pub fn get_mut(&mut self, id: ElementId) -> Option<&mut Element> {
        let i = self.elements.iter().position(|e| e.id == id)?;
        self.grid.get_mut().mark(i);
        Some(Arc::make_mut(&mut self.elements[i]))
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
        self.hit_where(p, tol, |_| true)
    }

    fn hit_where(&self, p: WPoint, tol: f64, accept: impl Fn(&Element) -> bool) -> Option<ElementId> {
        if self.elements.len() < 32 {
            return self.elements.iter().rev().find(|e| accept(e) && e.hit_test(p, tol)).map(|e| e.id);
        }
        let mut grid = self.grid.borrow_mut();
        let area = WBounds::new(p.x, p.y, 0., 0.).inflate(2. * tol, 2. * tol);
        grid.candidates(&self.elements, area).into_iter().rev().find_map(|i| {
            let e = &self.elements[i];
            (accept(e) && e.hit_with_padding(p, tol, grid.padding(i))).then_some(e.id)
        })
    }

    pub fn in_rect(&self, area: WBounds) -> impl Iterator<Item = &Element> {
        self.grid.borrow_mut().candidates(&self.elements, area).into_iter()
            .map(|i| self.elements[i].as_ref()).filter(move |e| area.intersects(&e.bounds))
    }

    /// Topmost bindable shape/NoteCard at `p` (within `tol`) for arrow snapping.
    pub fn hit_bindable(
        &self,
        p: WPoint,
        tol: f64,
        exclude: Option<ElementId>,
    ) -> Option<ElementId> {
        self.hit_where(p, tol, |e| Some(e.id) != exclude && e.is_bindable())
    }

    pub fn content_bounds(&self) -> Option<WBounds> {
        let mut iter = self.elements.iter();
        let first = iter.next()?;
        Some(iter.fold(first.bounds, |acc, e| acc.union(&e.bounds)))
    }

    pub fn selected(&self, ids: &[ElementId]) -> Vec<&Element> {
        match ids {
            [] => Vec::new(),
            [id] => self.get(*id).into_iter().collect(),
            _ => {
                let selected: HashSet<_> = ids.iter().copied().collect();
                self.elements
                    .iter()
                    .filter(|el| selected.contains(&el.id))
                    .map(Arc::as_ref)
                    .collect()
            }
        }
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

    pub fn translate_selection(&mut self, ids: &[ElementId], dx: f64, dy: f64) {
        let selected: HashSet<_> = ids.iter().copied().collect();
        let mut bounds = HashMap::with_capacity(ids.len());
        for (i, el) in self.elements.iter_mut().enumerate() {
            if selected.contains(&el.container_id().unwrap_or(el.id)) {
                self.grid.get_mut().mark(i);
                Arc::make_mut(el).translate(dx, dy);
                bounds.insert(el.id, el.bounds);
            }
        }
        self.sync_bindings(&bounds);
    }

    pub fn paste(&mut self, copied: &[Element], dx: f64, dy: f64) -> Vec<ElementId> {
        let ids: HashMap<_, _> = copied
            .iter()
            .map(|e| (e.id, uuid::Uuid::new_v4()))
            .collect();
        let mut selection = Vec::new();
        for mut el in copied.iter().cloned() {
            el.id = ids[&el.id];
            el.seed = new_seed();
            el.translate(dx, dy);
            match &mut el.kind {
                ElementKind::Text { container_id, .. } => {
                    *container_id = container_id.and_then(|id| ids.get(&id).copied());
                }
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
                    for binding in [start_binding, end_binding] {
                        *binding = binding.and_then(|mut b| {
                            b.element_id = *ids.get(&b.element_id)?;
                            Some(b)
                        });
                    }
                }
                _ => {}
            }
            if el.container_id().is_none() {
                selection.push(el.id);
            }
            self.add(el);
        }
        selection
    }

    /// Moving a connector away from a stationary target detaches that endpoint.
    pub fn sync_bindings(&mut self, target_bounds: &HashMap<ElementId, WBounds>) {
        if target_bounds.is_empty() {
            return;
        }
        for (i, el) in self.elements.iter_mut().enumerate() {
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
            self.grid.get_mut().mark(i);
            if target_bounds.contains_key(&el.id) {
                Arc::make_mut(el).detach_bindings(|id| !target_bounds.contains_key(&id));
            }
            if let Some(sb) = start_b
                && let Some(bounds) = target_bounds.get(&sb.element_id)
            {
                Arc::make_mut(el).set_absolute_point(0, bounds.anchor_point(sb.rel_x, sb.rel_y));
            }
            if let Some(eb) = end_b
                && let Some(bounds) = target_bounds.get(&eb.element_id)
            {
                let last = count - 1;
                Arc::make_mut(el).set_absolute_point(last, bounds.anchor_point(eb.rel_x, eb.rel_y));
            }
        }
    }

    pub fn remove_selection(&mut self, deleted_ids: &HashSet<ElementId>) {
        *self.grid.get_mut() = Default::default();
        self.elements.retain(|el| {
            !deleted_ids.contains(&el.id)
                && !el
                    .container_id()
                    .is_some_and(|id| deleted_ids.contains(&id))
        });
        for el in &mut self.elements {
            match &el.kind {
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
                    if start_binding.is_some_and(|b| deleted_ids.contains(&b.element_id))
                        || end_binding.is_some_and(|b| deleted_ids.contains(&b.element_id))
                    {
                        Arc::make_mut(el).detach_bindings(|id| deleted_ids.contains(&id));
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
            if let Some(next) = el.relocated(moves, is_folder) {
                *el = Arc::new(next);
                changed = true;
            }
        }
        changed
    }

    // --- Z-order operations --------------------------------------------

    // A container and its text occupy one layer, even in files where they are separated.
    fn reorder(
        &mut self,
        ids: &[ElementId],
        change: impl FnOnce(&mut [ElementId], &HashSet<ElementId>),
    ) {
        let selected = ids.iter().copied().collect();
        let mut layers: Vec<_> = self
            .elements
            .iter()
            .filter(|e| e.container_id().is_none())
            .map(|e| e.id)
            .collect();
        change(&mut layers, &selected);
        let ranks: HashMap<_, _> = layers
            .into_iter()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect();
        *self.grid.get_mut() = Default::default();
        self.elements.sort_by_cached_key(|e| {
            let parent = e.container_id();
            (
                ranks.get(&parent.unwrap_or(e.id)).copied(),
                parent.is_some(),
            )
        });
    }

    pub fn move_to_front(&mut self, ids: &[ElementId]) {
        self.reorder(ids, |layers, selected| {
            layers.sort_by_key(|id| selected.contains(id))
        });
    }

    pub fn send_to_back(&mut self, ids: &[ElementId]) {
        self.reorder(ids, |layers, selected| {
            layers.sort_by_key(|id| !selected.contains(id))
        });
    }

    pub fn bring_forward(&mut self, ids: &[ElementId]) {
        self.reorder(ids, |layers, selected| {
            for i in (1..layers.len()).rev() {
                if selected.contains(&layers[i - 1]) && !selected.contains(&layers[i]) {
                    layers.swap(i - 1, i);
                }
            }
        });
    }

    pub fn send_backward(&mut self, ids: &[ElementId]) {
        self.reorder(ids, |layers, selected| {
            for i in 1..layers.len() {
                if selected.contains(&layers[i]) && !selected.contains(&layers[i - 1]) {
                    layers.swap(i, i - 1);
                }
            }
        });
    }

    pub fn layer_moves(&self, ids: &[ElementId]) -> (bool, bool) {
        let selected: HashSet<_> = ids.iter().copied().collect();
        let mut up = false;
        let mut down = false;
        let mut previous = None;
        for el in self.elements.iter().filter(|e| e.container_id().is_none()) {
            let current = selected.contains(&el.id);
            up |= previous == Some(true) && !current;
            down |= previous == Some(false) && current;
            previous = Some(current);
        }
        (up, down)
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
    pub elements: Vec<Arc<Element>>,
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
        if file.camera.zoom <= 0.0 {
            return Err("画布缩放比例必须大于零".into());
        }
        let mut ids = HashSet::with_capacity(file.elements.len());
        for el in &file.elements {
            if !ids.insert(el.id) {
                return Err(format!("画布元素 ID 重复 ({})", el.id));
            }
        }
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_queries_follow_layers_edits_and_history() {
        let mut scene = Scene::from_elements((0..32).map(|i| Arc::new(Element::new(
            ElementKind::Rectangle, WBounds::new(i as f64 * 128., 600., 80., 80.),
            ElementStyle::default(),
        ))).collect());
        let p = WPoint::new(-130., -5.);
        let a = scene.add(Element::new(ElementKind::Rectangle,
            WBounds::new(-20000., -10., 40000., 20.), ElementStyle::default()));
        let b = scene.add(Element::new(ElementKind::Rectangle,
            WBounds::new(-140., -10., 30., 20.), ElementStyle::default()));
        assert_eq!(scene.hit_test(p, 0.), Some(b));
        scene.send_to_back(&[b]);
        assert_eq!(scene.hit_test(p, 0.), Some(a));
        scene.remove(a).unwrap();
        assert_eq!(scene.hit_test(p, 0.), Some(b));
        let mut history = crate::History::new();
        history.record(&scene);
        scene.translate_selection(&[b], 512., 0.);
        assert_eq!(scene.hit_test(p, 0.), None);
        assert!(history.undo(&mut scene));
        assert_eq!(scene.hit_test(p, 0.), Some(b));
        assert!(history.redo(&mut scene));
        assert_eq!(scene.hit_test(WPoint::new(382., -5.), 0.), Some(b));
    }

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
        scene.translate_selection(&[rect_id], 50.0, 30.0);
        let pts = scene.get(arrow_id).unwrap().absolute_points();
        assert_eq!(pts[1], WPoint::new(150.0, 170.0));

        let file = SceneFile::new(&scene, Camera::default(), true, None);
        let json = file.to_json_pretty().unwrap();
        let parsed = SceneFile::parse(&json).unwrap();
        assert_eq!(parsed.elements.len(), 2);
        assert!(parsed.show_grid);

        let mut copy = Scene::new();
        let copied: Vec<_> = parsed.elements.iter().map(|el| (**el).clone()).collect();
        let pasted = copy.paste(&copied, 24.0, 24.0);
        copy.translate_selection(&[pasted[0]], 10.0, 0.0);
        assert_eq!(
            copy.elements[1].absolute_points()[1],
            WPoint::new(184.0, 194.0)
        );
        copy.remove_selection(&HashSet::from([pasted[0]]));
        assert!(matches!(
            copy.elements[0].kind,
            ElementKind::Arrow {
                end_binding: None,
                ..
            }
        ));
        copy.paste(&copied[1..], 24.0, 24.0);
        assert!(matches!(
            copy.elements[1].kind,
            ElementKind::Arrow {
                end_binding: None,
                ..
            }
        ));
        scene.translate_selection(&[arrow_id], 12.0, 0.0);
        scene.translate_selection(&[rect_id], 50.0, 0.0);
        assert_eq!(file.to_json_pretty().unwrap(), json);
        assert_eq!(
            scene.get(arrow_id).unwrap().absolute_points()[1],
            WPoint::new(162.0, 170.0)
        );
    }

    #[test]
    fn layer_steps_keep_labels_with_their_containers() {
        let mut scene = Scene::new();
        let a = scene.add(Element::new(
            ElementKind::Rectangle,
            WBounds::default(),
            ElementStyle::default(),
        ));
        let b = scene.add(Element::new(
            ElementKind::Ellipse,
            WBounds::default(),
            ElementStyle::default(),
        ));
        let label = Element::new(
            ElementKind::Text {
                text: "标题".into(),
                font_size: 16.0,
                font_family: String::new(),
                wrap_width: None,
                min_height: None,
                container_id: Some(a),
                text_align: TextAlign::Center,
                anchor: None,
            },
            WBounds::default(),
            ElementStyle::default(),
        );
        let text = scene.add(label);
        scene.bring_forward(&[a]);
        assert_eq!(
            scene.elements.iter().map(|e| e.id).collect::<Vec<_>>(),
            [b, a, text]
        );
        assert_eq!(scene.layer_moves(&[a]), (false, true));
        scene.send_backward(&[a]);
        assert_eq!(
            scene.elements.iter().map(|e| e.id).collect::<Vec<_>>(),
            [a, text, b]
        );
        scene.remove_selection(&HashSet::from([a]));
        assert_eq!(scene.elements.len(), 1);
        assert_eq!(scene.elements[0].id, b);
    }

    #[test]
    fn rejects_unsafe_viewport_and_ambiguous_element_identity() {
        let mut file = SceneFile::default();
        file.camera.zoom = 0.0;
        assert!(SceneFile::parse(&file.to_json_pretty().unwrap()).is_err());
        file.camera.zoom = 1.0;
        let rect = Element::new(
            ElementKind::Rectangle,
            WBounds::default(),
            ElementStyle::default(),
        );
        let rect = Arc::new(rect);
        file.elements = vec![rect.clone(), rect];
        assert!(SceneFile::parse(&file.to_json_pretty().unwrap()).is_err());
    }
}
