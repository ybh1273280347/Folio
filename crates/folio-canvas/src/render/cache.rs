//! Element-level geometry and text shaping caches keyed by in-process fingerprints.

use std::{cell::RefCell, collections::HashMap, hash::{DefaultHasher, Hasher}, sync::Arc};

use gpui::Pixels;
use uuid::Uuid;

use crate::camera::Camera;
use crate::render::rough::{WorldGeom, ReadyPath, paint_colored};
use crate::scene::{Element, ElementId, ElementKind, LineType, TextAlign, WPoint};

#[derive(Default)]
struct Fingerprint(DefaultHasher);

impl Fingerprint {
    fn write(&mut self, bytes: &[u8]) {
        self.0.write(bytes);
    }

    fn write_u64(&mut self, v: u64) {
        self.0.write_u64(v);
    }

    fn write_f64(&mut self, v: f64) {
        self.write_u64(v.to_bits());
    }

    fn write_bool(&mut self, v: bool) {
        self.write(&[u8::from(v)]);
    }

    fn write_str(&mut self, s: &str) {
        self.write(s.as_bytes());
        self.write(&[0xff]);
    }

    fn write_opt_f64(&mut self, v: Option<f64>) {
        match v {
            Some(x) => {
                self.write(&[1]);
                self.write_f64(x);
            }
            None => self.write(&[0]),
        }
    }

    fn write_opt_uuid(&mut self, v: Option<Uuid>) {
        match v {
            Some(u) => {
                self.write(&[1]);
                self.write(u.as_bytes());
            }
            None => self.write(&[0]),
        }
    }
}

fn hash_points(h: &mut Fingerprint, points: &[WPoint]) {
    h.write_u64(points.len() as u64);
    for p in points {
        h.write_f64(p.x);
        h.write_f64(p.y);
    }
}

fn fingerprint_into(h: &mut Fingerprint, el: &Element) {
    h.write(el.id.as_bytes());
    h.write_u64(el.seed);
    for v in [el.bounds.w, el.bounds.h] {
        h.write_f64(v);
    }
    let s = &el.style;
    h.write_u64(u64::from(s.stroke));
    h.write_bool(s.stroke_none);
    match s.background {
        Some(c) => {
            h.write_bool(true);
            h.write_u64(u64::from(c));
        }
        None => h.write_bool(false),
    }
    h.write_f64(s.stroke_width);
    h.write_f64(f64::from(s.roughness));
    h.write_u64(match s.stroke_style {
        crate::scene::StrokeStyle::Solid => 0,
        crate::scene::StrokeStyle::Dashed => 1,
        crate::scene::StrokeStyle::Dotted => 2,
    });
    h.write_bool(s.line_type == LineType::Curved);
    h.write_u64(match s.fill_style {
        crate::scene::FillStyle::Hachure => 0,
        crate::scene::FillStyle::CrossHatch => 1,
        crate::scene::FillStyle::Solid => 2,
    });
    h.write_u64(match s.corner_style {
        crate::scene::CornerStyle::Sharp => 0,
        crate::scene::CornerStyle::Rounded => 1,
    });
    h.write_u64(match s.brush {
        None => 0,
        Some(crate::scene::Brush::Ink) => 1,
        Some(crate::scene::Brush::Pencil) => 2,
        Some(crate::scene::Brush::DryBrush) => 3,
    });
    for v in [
        s.hachure_gap,
        s.fill_weight,
        s.hachure_angle,
        s.dry_density,
        s.dry_width,
    ] {
        h.write_opt_f64(v);
    }
    h.write_f64(f64::from(s.opacity));
    match s.shadow {
        Some(sh) => {
            h.write_bool(true);
            h.write_f64(sh.dx);
            h.write_f64(sh.dy);
        }
        None => h.write_bool(false),
    }
    match &el.kind {
        ElementKind::Rectangle => h.write_u64(1),
        ElementKind::Ellipse => h.write_u64(2),
        ElementKind::Diamond => h.write_u64(3),
        ElementKind::Line { points, .. } => {
            h.write_u64(4);
            hash_points(h, points);
        }
        ElementKind::Arrow {
            points,
            end_arrowhead,
            start_arrowhead,
            ..
        } => {
            h.write_u64(5);
            hash_points(h, points);
            h.write_bool(*end_arrowhead);
            h.write_bool(*start_arrowhead);
        }
        ElementKind::Freedraw { points, widths } => {
            h.write_u64(6);
            // The sampled brush wobble has a world-x phase, unlike pressure ribbons.
            if (widths.is_empty() || s.brush.is_some()) && s.roughness >= 0.01 {
                h.write_f64(el.bounds.x);
            }
            hash_points(h, points);
            for w in widths {
                h.write_f64(*w);
            }
        }
        ElementKind::Polygon { points, smooth } => {
            h.write_u64(8);
            h.write_bool(*smooth);
            hash_points(h, points);
        }
        ElementKind::Image { asset } => {
            h.write_u64(9);
            h.write_str(asset);
        }
        ElementKind::NoteCard { anchor, note, file } => {
            h.write_u64(11);
            h.write_str(anchor.target_path());
            h.write_str(anchor.kind_label());
            if let Some(excerpt) = anchor.excerpt_text() {
                h.write_str(excerpt);
            }
            if let Some(n) = note {
                h.write_str(n);
            }
            if let Some(f) = file {
                h.write_str(f);
            }
        }
        ElementKind::LinkCard { url, title, note } => {
            h.write_u64(12);
            h.write_str(url);
            if let Some(t) = title {
                h.write_str(t);
            }
            if let Some(n) = note {
                h.write_str(n);
            }
        }
        ElementKind::Text {
            text,
            font_size,
            font_family,
            wrap_width,
            min_height,
            container_id,
            text_align,
            ..
        } => {
            h.write_u64(7);
            h.write_str(text);
            h.write_f64(*font_size);
            h.write_str(font_family);
            h.write_opt_f64(*wrap_width);
            h.write_opt_f64(*min_height);
            h.write_opt_uuid(*container_id);
            h.write_u64(match text_align {
                TextAlign::Left => 0,
                TextAlign::Center => 1,
                TextAlign::Right => 2,
            });
        }
    }
}

pub fn fingerprint(el: &Element) -> u64 {
    let mut h = Fingerprint::default();
    fingerprint_into(&mut h, el);
    h.0.finish()
}

fn text_fingerprint(
    text: &str,
    font_size_world: f64,
    font_family: &str,
    font_cfg: &super::CanvasFontConfig,
    wrap_width_world: Option<f64>,
    color: gpui::Hsla,
    camera: &Camera,
) -> (u64, u64) {
    let mut h = Fingerprint::default();
    h.write_str(text);
    h.write_f64(font_size_world);
    h.write_str(font_family);
    h.write_str(&font_cfg.ui_font);
    h.write_str(&font_cfg.cjk_fallback);
    h.write_str(&font_cfg.handwritten_font);
    h.write_opt_f64(wrap_width_world);
    let layout = h.0.finish();
    h.write_f64(f64::from(color.h));
    h.write_f64(f64::from(color.s));
    h.write_f64(f64::from(color.l));
    h.write_f64(f64::from(color.a));
    h.write_f64(camera.zoom);
    (layout, h.0.finish())
}

const MAX_ENTRIES: usize = 8192;

struct GeometryEntry {
    source: std::sync::Weak<Element>,
    fingerprint: u64,
    geom: Arc<WorldGeom>,
    paths: Option<(PaintKey, Vec<ReadyPath>)>,
}

#[derive(PartialEq)]
struct PaintKey {
    x: f64,
    y: f64,
    zoom: f64,
    origin: gpui::Point<Pixels>,
    opacity: f32,
    stroke: u32,
}

#[derive(Default)]
pub struct RenderCache {
    entries: RefCell<HashMap<ElementId, GeometryEntry>>,
}

impl RenderCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn geometry(&self, el: &Element) -> Arc<WorldGeom> {
        let fp = fingerprint(el);
        if let Some(hit) = self.entries.borrow().get(&el.id)
            && hit.fingerprint == fp
        {
            return hit.geom.clone();
        }
        let geom = Arc::new(super::rough::world_geometry(el));
        let mut entries = self.entries.borrow_mut();
        if entries.len() >= MAX_ENTRIES {
            entries.clear();
        }
        entries.insert(
            el.id,
            GeometryEntry {
                source: Default::default(),
                fingerprint: fp,
                geom: geom.clone(),
                paths: None,
            },
        );
        geom
    }

    pub fn paths(&self, el: &Arc<Element>, camera: &Camera, origin: gpui::Point<Pixels>,
        opacity: f32, stroke: u32) -> (Arc<WorldGeom>, Vec<ReadyPath>) {
        // Arc::make_mut dissociates weak references before any write.
        let unchanged = self.entries.borrow().get(&el.id)
            .filter(|entry| entry.source.as_ptr() == Arc::as_ptr(el))
            .map(|entry| entry.geom.clone());
        let geom = unchanged.unwrap_or_else(|| self.geometry(el));
        // GPUI paths use logical pixels. Window::paint_path applies the current DPI.
        let key = PaintKey { x: camera.x - el.bounds.x, y: camera.y - el.bounds.y,
            zoom: camera.zoom, origin, opacity, stroke };
        let mut entries = self.entries.borrow_mut();
        let entry = entries.get_mut(&el.id).unwrap();
        entry.source = Arc::downgrade(el);
        if let Some((old, paths)) = &entry.paths && *old == key {
            return (geom, paths.clone());
        }
        let paths = paint_colored(&geom, el, camera, origin, opacity, stroke);
        entry.paths = Some((key, paths.clone()));
        (geom, paths)
    }

    pub fn retain_scene(&self, scene: &crate::Scene) {
        self.entries.borrow_mut().retain(|id, _| scene.get(*id).is_some());
    }
}

#[derive(Clone)]
pub struct ShapedText {
    pub first_line: usize,
    pub lines: Arc<Vec<super::ShapedTextLine>>,
    pub line_height: Pixels,
}

#[test]
fn painted_ribbon_tracks_translation_camera_and_changed_tip() {
    use crate::{ElementStyle, WBounds};
    use gpui::{point, px};
    let mut ink = Arc::new(Element::new(
        ElementKind::Freedraw {
            points: vec![WPoint::new(0., 0.), WPoint::new(40., 0.)],
            widths: vec![1., 1.],
        },
        WBounds::new(10., 10., 40., 0.),
        ElementStyle::default(),
    ));
    let cache = RenderCache::new();
    let bounds = |el: &Arc<Element>, x| {
        let cam = Camera { x, y: 0., zoom: 2. };
        cache.paths(el, &cam, point(px(4.), px(8.)), 1., el.style.stroke).1[0].path.bounds()
    };
    let initial = bounds(&ink, 0.);
    Arc::make_mut(&mut ink).translate(20., 0.);
    assert_eq!(bounds(&ink, 20.), initial);
    assert!((bounds(&ink, 0.).origin.x - initial.origin.x - px(40.)).abs() < px(0.001));
    Arc::make_mut(&mut ink).set_absolute_point(1, WPoint::new(120., 10.));
    assert!(bounds(&ink, 0.).size.width > initial.size.width + px(90.));
}

#[derive(Default)]
pub struct TextCache {
    entries: RefCell<HashMap<(u64, std::ops::Range<usize>), ShapedText>>,
    breaks: RefCell<HashMap<u64, super::LineBreaks>>,
}

impl TextCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&self) {
        self.entries.borrow_mut().clear();
        self.breaks.borrow_mut().clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn shaped(
        &self,
        text: &str,
        font_size_world: f64,
        font_family: &str,
        font_cfg: &super::CanvasFontConfig,
        wrap_width_world: Option<f64>,
        color: gpui::Hsla,
        camera: &Camera,
        window: &gpui::Window,
    ) -> ShapedText {
        self.shaped_in_view(text, font_size_world, font_family, font_cfg, wrap_width_world,
            color, camera, window, None)
    }

    /// Vertical clip is relative to the text origin in logical pixels. Editors
    /// request all rows so selection and caret math keep full document indices.
    #[allow(clippy::too_many_arguments)]
    pub fn shaped_in_view(
        &self,
        text: &str,
        font_size_world: f64,
        font_family: &str,
        font_cfg: &super::CanvasFontConfig,
        wrap_width_world: Option<f64>,
        color: gpui::Hsla,
        camera: &Camera,
        window: &gpui::Window,
        clip: Option<std::ops::Range<Pixels>>,
    ) -> ShapedText {
        let (layout, fp) = text_fingerprint(
            text,
            font_size_world,
            font_family,
            font_cfg,
            wrap_width_world,
            color,
            camera,
        );
        let mut breaks = self.breaks.borrow_mut();
        if breaks.len() >= MAX_ENTRIES && !breaks.contains_key(&layout) {
            breaks.clear();
        }
        let breaks = breaks.entry(layout).or_default();
        // Include one extra row for glyph overhang, then align to groups of
        // eight so a small pan doesn't invalidate all visible lines.
        let rows = clip.map_or(0..usize::MAX, |clip| {
            let height = super::screen_font_size(camera, font_size_world) * crate::scene::LINE_HEIGHT as f32;
            let start = ((clip.start / height - 1.) / 8.).floor() * 8.;
            let end = ((clip.end / height + 1.) / 8.).ceil() * 8.;
            start as usize..end as usize
        });
        let key = |count: usize| (fp, rows.start.min(count)..rows.end.min(count));
        if let Some(ranges) = breaks.get()
            && let Some(hit) = self.entries.borrow().get(&key(ranges.len()))
        {
            return hit.clone();
        }
        let (lines, line_height) = super::shape_with_breaks(
            text,
            font_size_world,
            camera,
            color,
            wrap_width_world,
            font_family,
            font_cfg,
            window,
            breaks,
            rows.clone(),
        );
        let key = key(breaks.get().unwrap().len());
        let shaped = ShapedText {
            first_line: key.1.start,
            lines: Arc::new(lines),
            line_height,
        };
        let mut entries = self.entries.borrow_mut();
        if entries.len() >= MAX_ENTRIES {
            entries.clear();
        }
        entries.insert(key, shaped.clone());
        shaped
    }
}
