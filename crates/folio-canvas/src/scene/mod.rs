//! The canvas scene: ordered elements, endpoint bindings, z-order operations, and `.canvas` v2 JSON format.

pub mod element;
mod spatial;

pub use element::*;

use crate::camera::Camera;
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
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
    index_by_id: OnceCell<HashMap<ElementId, usize>>,
    bindings: OnceCell<Bindings>,
}

#[derive(Debug, Default)]
struct Bindings {
    labels: HashMap<ElementId, Vec<usize>>,
    lines: HashMap<ElementId, Vec<usize>>,
}

impl Bindings {
    fn insert(&mut self, i: usize, e: &Element) {
        if let Some(id) = e.container_id() {
            self.labels.entry(id).or_default().push(i);
        }
        if let ElementKind::Line { start_binding, end_binding, .. }
            | ElementKind::Arrow { start_binding, end_binding, .. } = &e.kind
        {
            for b in [start_binding, end_binding].into_iter().flatten() {
                self.lines.entry(b.element_id).or_default().push(i);
            }
        }
    }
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
        self.index_by_id.take();
        self.bindings.take();
    }

    fn index(&self, id: ElementId) -> Option<usize> {
        self.index_by_id.get_or_init(|| self.elements.iter().enumerate()
            .map(|(i, el)| (el.id, i)).collect()).get(&id).copied()
    }

    fn bindings(&self) -> &Bindings {
        self.bindings.get_or_init(|| {
            let mut bindings = Bindings::default();
            for (i, el) in self.elements.iter().enumerate() {
                bindings.insert(i, el);
            }
            bindings
        })
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, element: Element) -> ElementId {
        let id = element.id;
        if let Some(map) = self.index_by_id.get_mut() {
            map.insert(id, self.elements.len());
        }
        if let Some(bindings) = self.bindings.get_mut() {
            bindings.insert(self.elements.len(), &element);
        }
        self.elements.push(Arc::new(element));
        id
    }

    pub fn remove(&mut self, id: ElementId) -> Option<Element> {
        let idx = self.index(id)?;
        let removed = self.elements.remove(idx);
        self.remove_selection(&HashSet::from([id]));
        Some(Arc::unwrap_or_clone(removed))
    }

    pub fn get(&self, id: ElementId) -> Option<&Element> {
        Some(&self.elements[self.index(id)?])
    }

    pub fn get_mut(&mut self, id: ElementId) -> Option<&mut Element> {
        let i = self.index(id)?;
        self.bindings.take();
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
        let i = *self.bindings().labels.get(&container_id)?.first()?;
        Some(self.elements[i].id)
    }

    pub fn resize_selection(&mut self, originals: &HashMap<ElementId, Element>, sx: f64, sy: f64,
        pivot: WPoint, place_label: impl Fn(&mut WBounds, WBounds, TextAlign)) {
        let mut resized = HashMap::with_capacity(originals.len());
        self.bindings();
        for (&id, orig) in originals {
            let Some(i) = self.index(id) else { continue };
            let mut updated = orig.clone();
            updated.rescale(sx, sy, pivot);
            resized.insert(id, updated.bounds);
            self.grid.get_mut().mark(i);
            self.elements[i] = Arc::new(updated);
        }
        for (&id, &bounds) in &resized {
            if let Some(labels) = self.bindings.get().unwrap().labels.get(&id) {
                for &i in labels {
                    self.grid.get_mut().mark(i);
                    let label = Arc::make_mut(&mut self.elements[i]);
                    let align = label.text_align();
                    place_label(&mut label.bounds, bounds, align);
                }
            }
        }
        self.sync_bindings(&resized);
    }

    pub fn translate_selection(&mut self, ids: &[ElementId], dx: f64, dy: f64) {
        let mut indices = Vec::with_capacity(ids.len());
        let labels = &self.bindings().labels;
        for &id in ids {
            if let Some(i) = self.index(id) && self.elements[i].container_id().is_none() {
                indices.push(i);
            }
            if let Some(bound) = labels.get(&id) {
                indices.extend_from_slice(bound);
            }
        }
        indices.sort_unstable();
        indices.dedup();
        let mut bounds = HashMap::with_capacity(ids.len());
        for i in indices {
            self.grid.get_mut().mark(i);
            let el = Arc::make_mut(&mut self.elements[i]);
            el.translate(dx, dy);
            if self.bindings.get().unwrap().lines.contains_key(&el.id)
                || matches!(el.kind, ElementKind::Line { .. } | ElementKind::Arrow { .. }) {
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
        let mut affected = Vec::new();
        let lines = &self.bindings().lines;
        for &id in target_bounds.keys() {
            if let Some(bound) = lines.get(&id) {
                affected.extend_from_slice(bound);
            }
            if let Some(i) = self.index(id) {
                affected.push(i);
            }
        }
        affected.sort_unstable();
        affected.dedup();
        for i in affected {
            let el = &mut self.elements[i];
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
            if target_bounds.contains_key(&el.id) && [start_b, end_b].into_iter().flatten()
                .any(|b| !target_bounds.contains_key(&b.element_id)) {
                self.bindings.take();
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
        self.drop_indexes();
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
        self.drop_indexes();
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    pub fn same_elements(&self, elements: &[Arc<Element>]) -> bool {
        self.elements.len() == elements.len() && self.elements.iter().zip(elements)
            .all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
    }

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
    fn both_ends_move_once_and_deleted_target_stays_detached() {
        let mut scene = Scene::new();
        let a = scene.add(Element::new(ElementKind::Rectangle, WBounds::new(0.,0.,10.,10.), ElementStyle::default()));
        let b = scene.add(Element::new(ElementKind::Rectangle, WBounds::new(50.,0.,10.,10.), ElementStyle::default()));
        let line = scene.add(Element::from_absolute_points(|points| ElementKind::Line {
            points,
            start_binding: Some(EndpointBinding { element_id: a, rel_x: 1., rel_y: 0.5 }),
            end_binding: Some(EndpointBinding { element_id: b, rel_x: 0., rel_y: 0.5 }),
        }, vec![WPoint::new(10.,5.), WPoint::new(50.,5.)], ElementStyle::default()));
        scene.translate_selection(&[a,b,line], 1., 2.);
        assert_eq!(scene.get(line).unwrap().absolute_points(), [WPoint::new(11.,7.),WPoint::new(51.,7.)]);
        let removed = scene.remove(a).unwrap();
        scene.add(removed);
        scene.translate_selection(&[a,b], 0., 5.);
        assert_eq!(scene.get(line).unwrap().absolute_points(), [WPoint::new(11.,7.),WPoint::new(51.,12.)]);
    }

    #[test]
    fn indexed_curves_and_ellipse_tolerance_extend_beyond_their_knots() {
        let mut scene = Scene::from_elements((0..32).map(|i| Arc::new(Element::new(
            ElementKind::Rectangle, WBounds::new(i as f64 * 128., 600., 80., 80.),
            ElementStyle::default(),
        ))).collect());
        let curve = scene.add(Element::from_absolute_points(
            |points| ElementKind::Line { points, start_binding: None, end_binding: None },
            vec![WPoint::new(0., 4.), WPoint::new(100., 4.), WPoint::new(200., 104.)],
            ElementStyle { line_type: LineType::Curved, ..Default::default() },
        ));
        let ellipse = scene.add(Element::new(ElementKind::Ellipse,
            WBounds::new(-200., 250., 200., 4.), ElementStyle::default()));
        assert_eq!(scene.hit_test(WPoint::new(64., -3.), 0.), Some(curve));
        assert_eq!(scene.hit_test(WPoint::new(140., 252.), 1.), Some(ellipse));
        assert_eq!(scene.hit_test(WPoint::new(160., 252.), 1.), None);
        scene.get_mut(curve).unwrap().translate(0., -512.);
        assert_eq!(scene.hit_test(WPoint::new(64., -3.), 0.), None);
        assert_eq!(scene.hit_test(WPoint::new(64., -515.), 0.), Some(curve));
    }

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
