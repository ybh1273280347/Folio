//! Element data model: shapes, arrows, freedraw, text, images, and Folio NoteCards in world coordinates.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::anchor::{KnowledgeAnchor, estimate_note_card_size, remap_project_path};

pub type ElementId = Uuid;

pub const DEFAULT_FONT_SIZE: f64 = 18.0;
pub const LINE_HEIGHT: f64 = 1.35;

/// A point in world coordinates (f64 for stability at deep zoom).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WPoint {
    pub x: f64,
    pub y: f64,
}

impl WPoint {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn distance(self, other: WPoint) -> f64 {
        (self - other).hypot()
    }

    fn hypot(self) -> f64 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
}

impl std::ops::Sub for WPoint {
    type Output = WPoint;
    fn sub(self, rhs: WPoint) -> WPoint {
        WPoint::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl std::ops::Add for WPoint {
    type Output = WPoint;
    fn add(self, rhs: WPoint) -> WPoint {
        WPoint::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl std::ops::Mul<f64> for WPoint {
    type Output = WPoint;
    fn mul(self, k: f64) -> WPoint {
        WPoint::new(self.x * k, self.y * k)
    }
}

/// An axis-aligned bounding box in world coordinates. `w`/`h` are always >= 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WBounds {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl WBounds {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_corners(a: WPoint, b: WPoint) -> Self {
        let x = a.x.min(b.x);
        let y = a.y.min(b.y);
        Self {
            x,
            y,
            w: (a.x - b.x).abs(),
            h: (a.y - b.y).abs(),
        }
    }

    pub fn from_points(points: &[WPoint]) -> Self {
        if points.is_empty() {
            return Self::default();
        }
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for p in points {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
        Self {
            x: min_x,
            y: min_y,
            w: max_x - min_x,
            h: max_y - min_y,
        }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn center(&self) -> WPoint {
        WPoint::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn contains(&self, p: WPoint) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }

    pub fn intersects(&self, other: &WBounds) -> bool {
        self.x <= other.right()
            && other.x <= self.right()
            && self.y <= other.bottom()
            && other.y <= self.bottom()
    }

    pub fn inflate(&self, dx: f64, dy: f64) -> Self {
        Self {
            x: self.x - dx,
            y: self.y - dy,
            w: self.w + 2.0 * dx,
            h: self.h + 2.0 * dy,
        }
    }

    pub fn union(&self, other: &WBounds) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            w: self.right().max(other.right()) - x,
            h: self.bottom().max(other.bottom()) - y,
        }
    }

    /// World point corresponding to normalized anchor coordinates `(rel_x, rel_y)` in `0..=1`.
    pub fn anchor_point(&self, rel_x: f64, rel_y: f64) -> WPoint {
        WPoint::new(self.x + self.w * rel_x, self.y + self.h * rel_y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrokeStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineType {
    #[default]
    Straight,
    Curved,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillStyle {
    #[default]
    Hachure,
    CrossHatch,
    Solid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CornerStyle {
    Sharp,
    #[default]
    Rounded,
}

/// Optional external URL or local Folio document link attached directly to any canvas element.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ElementLink {
    External {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Document {
        anchor: KnowledgeAnchor,
    },
}

impl ElementLink {
    pub fn external(url: String, title: Option<String>) -> Self {
        let clean_title = title
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        Self::External {
            url: url.trim().to_owned(),
            title: clean_title,
        }
    }

    pub fn document(anchor: KnowledgeAnchor) -> Self {
        Self::Document { anchor }
    }

    pub fn external_url(&self) -> Option<&str> {
        match self {
            Self::External { url, .. } => Some(url.as_str()),
            Self::Document { .. } => None,
        }
    }

    pub fn document_anchor(&self) -> Option<&KnowledgeAnchor> {
        match self {
            Self::Document { anchor } => Some(anchor),
            Self::External { .. } => None,
        }
    }

    pub fn display_label(&self) -> String {
        match self {
            Self::External { url, title } => title
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(url.as_str())
                .to_owned(),
            Self::Document { anchor } => std::path::Path::new(anchor.target_path())
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(anchor.target_path())
                .to_owned(),
        }
    }

    pub fn relocate_paths(&mut self, moves: &[(String, String)], is_folder: bool) -> bool {
        match self {
            Self::Document { anchor } => anchor.relocate_paths(moves, is_folder),
            Self::External { .. } => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Brush {
    #[default]
    Ink,
    Pencil,
    DryBrush,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shadow {
    pub dx: f64,
    pub dy: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Optional binding attaching a line/arrow endpoint to a shape or NoteCard.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EndpointBinding {
    pub element_id: ElementId,
    /// Relative position along target bounds (0.0..=1.0).
    pub rel_x: f64,
    pub rel_y: f64,
}

/// Visual style shared by all elements. Colors are 0xRRGGBB.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElementStyle {
    pub stroke: u32,
    #[serde(default)]
    pub stroke_none: bool,
    pub background: Option<u32>,
    pub stroke_width: f64,
    pub roughness: f32,
    pub stroke_style: StrokeStyle,
    pub opacity: f32,
    #[serde(default)]
    pub line_type: LineType,
    #[serde(default)]
    pub fill_style: FillStyle,
    #[serde(default)]
    pub corner_style: CornerStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<Shadow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brush: Option<Brush>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hachure_gap: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_weight: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hachure_angle: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_density: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry_width: Option<f64>,
}

impl Default for ElementStyle {
    fn default() -> Self {
        Self {
            stroke: 0x1e1e1e,
            stroke_none: false,
            background: None,
            stroke_width: 2.0,
            // Folio defaults to clean architectural lines; users can switch roughness in the style panel.
            roughness: 0.0,
            stroke_style: StrokeStyle::Solid,
            opacity: 1.0,
            line_type: LineType::Straight,
            fill_style: FillStyle::Hachure,
            corner_style: CornerStyle::Rounded,
            shadow: None,
            brush: None,
            hachure_gap: None,
            fill_weight: None,
            hachure_angle: None,
            dry_density: None,
            dry_width: None,
        }
    }
}

/// Pen-up tail taper for ink stroke width ratios so strokes end softly.
pub fn taper_widths_tail(widths: &mut Vec<f64>) {
    if widths.is_empty() {
        return;
    }
    let n = widths.len();
    if n < 3 {
        return;
    }
    let m = n.min(4);
    for j in 0..m {
        let f = 0.45 + 0.55 * (j as f64 / m as f64);
        widths[n - 1 - j] *= f;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ElementKind {
    Rectangle,
    Ellipse,
    Diamond,
    Line {
        points: Vec<WPoint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_binding: Option<EndpointBinding>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_binding: Option<EndpointBinding>,
    },
    Arrow {
        points: Vec<WPoint>,
        #[serde(default = "default_true")]
        end_arrowhead: bool,
        #[serde(default)]
        start_arrowhead: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_binding: Option<EndpointBinding>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_binding: Option<EndpointBinding>,
    },
    Freedraw {
        points: Vec<WPoint>,
        #[serde(default)]
        widths: Vec<f64>,
    },
    Polygon {
        points: Vec<WPoint>,
        #[serde(default)]
        smooth: bool,
    },
    /// Embedded raster/SVG image referenced relative to the `.canvas` file's parent directory.
    Image {
        asset: String,
    },
    Text {
        text: String,
        font_size: f64,
        #[serde(default = "default_font_family")]
        font_family: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wrap_width: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_height: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        container_id: Option<ElementId>,
        #[serde(default)]
        text_align: TextAlign,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor: Option<String>,
    },
    /// First-class Folio knowledge reference card linking back to a Markdown note, PDF page/annotation, or KB hit.
    NoteCard {
        anchor: KnowledgeAnchor,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// First-class external web link card (`http://` / `https://`) with optional title and user note.
    LinkCard {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
}

fn default_true() -> bool {
    true
}

fn default_font_family() -> String {
    crate::render::SYSTEM_FONT.to_string()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Element {
    pub id: ElementId,
    #[serde(flatten)]
    pub bounds: WBounds,
    pub seed: u64,
    #[serde(flatten)]
    pub style: ElementStyle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<ElementLink>,
    #[serde(flatten)]
    pub kind: ElementKind,
}

pub fn new_seed() -> u64 {
    Uuid::new_v4().as_u128() as u64
}

impl Element {
    pub fn effective_stroke(&self, dark: bool, background: Option<u32>) -> u32 {
        if self.style.stroke_none {
            return if dark { 0xeceae6 } else { 0x1e1e1e };
        }
        match (background, dark, self.style.stroke) {
            (None, true, 0x1e1e1e) => 0xeceae6,
            (None, false, 0xffffff | 0xf1f3f5) => 0x1e1e1e,
            (_, _, stroke) => stroke,
        }
    }

    pub fn new(kind: ElementKind, bounds: WBounds, style: ElementStyle) -> Self {
        Self {
            id: Uuid::new_v4(),
            bounds,
            seed: new_seed(),
            style,
            link: None,
            kind,
        }
    }

    pub fn new_with_id(id: Uuid, kind: ElementKind, bounds: WBounds, style: ElementStyle) -> Self {
        Self {
            id,
            bounds,
            seed: new_seed(),
            style,
            link: None,
            kind,
        }
    }

    pub fn from_absolute_points(
        kind_builder: impl FnOnce(Vec<WPoint>) -> ElementKind,
        points: Vec<WPoint>,
        style: ElementStyle,
    ) -> Self {
        Self::from_absolute_points_with_id(Uuid::new_v4(), kind_builder, points, style)
    }

    pub fn from_absolute_points_with_id(
        id: Uuid,
        kind_builder: impl FnOnce(Vec<WPoint>) -> ElementKind,
        mut points: Vec<WPoint>,
        style: ElementStyle,
    ) -> Self {
        let bounds = WBounds::from_points(&points);
        for p in &mut points {
            p.x -= bounds.x;
            p.y -= bounds.y;
        }
        Self::new_with_id(id, kind_builder(points), bounds, style)
    }

    pub fn new_text(
        origin: WPoint,
        text: String,
        font_size: f64,
        font_family: String,
        text_align: TextAlign,
        style: ElementStyle,
    ) -> Self {
        let mut el = Self::new(
            ElementKind::Text {
                text,
                font_size,
                font_family,
                wrap_width: None,
                min_height: None,
                container_id: None,
                text_align,
                anchor: None,
            },
            WBounds::new(origin.x, origin.y, 0.0, font_size * LINE_HEIGHT),
            style,
        );
        el.style.roughness = 0.0;
        el
    }

    pub fn new_note_card(
        origin: WPoint,
        anchor: KnowledgeAnchor,
        note: Option<String>,
        style: ElementStyle,
    ) -> Self {
        let clean_note = note
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty());
        let (w, h) = estimate_note_card_size(&anchor, clean_note.as_deref());
        let file = Some(anchor.target_path().to_owned());
        Self::new(
            ElementKind::NoteCard {
                anchor,
                note: clean_note,
                file,
            },
            WBounds::new(origin.x, origin.y, w, h),
            style,
        )
    }

    pub fn new_link_card(
        origin: WPoint,
        url: String,
        title: Option<String>,
        note: Option<String>,
        style: ElementStyle,
    ) -> Self {
        let clean_url = url.trim().to_owned();
        let clean_title = title
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        let clean_note = note
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty());
        let h = if let Some(n) = &clean_note {
            let lines = n.lines().count().clamp(1, 5);
            98.0 + lines as f64 * 20.0
        } else {
            92.0
        };
        Self::new(
            ElementKind::LinkCard {
                url: clean_url,
                title: clean_title,
                note: clean_note,
            },
            WBounds::new(origin.x, origin.y, 288.0, h),
            style,
        )
    }

    pub fn is_point_based(&self) -> bool {
        matches!(
            self.kind,
            ElementKind::Line { .. }
                | ElementKind::Arrow { .. }
                | ElementKind::Freedraw { .. }
                | ElementKind::Polygon { .. }
        )
    }

    pub fn is_text(&self) -> bool {
        matches!(self.kind, ElementKind::Text { .. })
    }

    pub fn is_note_card(&self) -> bool {
        matches!(self.kind, ElementKind::NoteCard { .. })
    }

    pub fn is_link_card(&self) -> bool {
        matches!(self.kind, ElementKind::LinkCard { .. })
    }

    pub fn is_card(&self) -> bool {
        self.is_note_card() || self.is_link_card()
    }

    /// True for shapes/connectors that can carry a bound text label.
    pub fn is_container(&self) -> bool {
        matches!(
            self.kind,
            ElementKind::Rectangle
                | ElementKind::Ellipse
                | ElementKind::Diamond
                | ElementKind::Arrow { .. }
                | ElementKind::Line { .. }
        )
    }

    /// True for elements that an arrow/line endpoint can snap-bind onto.
    pub fn is_bindable(&self) -> bool {
        matches!(
            self.kind,
            ElementKind::Rectangle
                | ElementKind::Ellipse
                | ElementKind::Diamond
                | ElementKind::NoteCard { .. }
                | ElementKind::LinkCard { .. }
                | ElementKind::Image { .. }
        )
    }

    pub fn container_id(&self) -> Option<ElementId> {
        match &self.kind {
            ElementKind::Text { container_id, .. } => *container_id,
            _ => None,
        }
    }

    pub fn text_align(&self) -> TextAlign {
        match &self.kind {
            ElementKind::Text { text_align, .. } => *text_align,
            _ => TextAlign::Left,
        }
    }

    pub fn wrap_width(&self) -> Option<f64> {
        match &self.kind {
            ElementKind::Text { wrap_width, .. } => *wrap_width,
            _ => None,
        }
    }

    pub fn is_center_anchored(&self) -> bool {
        matches!(&self.kind, ElementKind::Text { anchor: Some(a), .. } if a == "center")
    }

    pub fn min_height(&self) -> Option<f64> {
        match &self.kind {
            ElementKind::Text { min_height, .. } => *min_height,
            _ => None,
        }
    }

    pub fn font_family(&self) -> &str {
        match &self.kind {
            ElementKind::Text { font_family, .. } => font_family,
            _ => crate::render::SYSTEM_FONT,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            ElementKind::Text { text, .. } => Some(text),
            _ => None,
        }
    }

    pub fn note_card_anchor(&self) -> Option<&KnowledgeAnchor> {
        match &self.kind {
            ElementKind::NoteCard { anchor, .. } => Some(anchor),
            _ => None,
        }
    }

    pub fn note_card_display_label(&self) -> String {
        match &self.kind {
            ElementKind::NoteCard { anchor, note, .. } => {
                if let Some(n) = note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    return n.lines().next().unwrap_or("").chars().take(48).collect();
                }
                if let Some(excerpt) = anchor.excerpt_text() {
                    return excerpt
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(48)
                        .collect();
                }
                std::path::Path::new(anchor.target_path())
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(anchor.target_path())
                    .to_owned()
            }
            _ => String::new(),
        }
    }

    pub fn absolute_points(&self) -> Vec<WPoint> {
        let origin = WPoint::new(self.bounds.x, self.bounds.y);
        match &self.kind {
            ElementKind::Line { points, .. }
            | ElementKind::Arrow { points, .. }
            | ElementKind::Freedraw { points, .. }
            | ElementKind::Polygon { points, .. } => points.iter().map(|p| origin + *p).collect(),
            _ => Vec::new(),
        }
    }

    pub fn translate(&mut self, dx: f64, dy: f64) {
        self.bounds.x += dx;
        self.bounds.y += dy;
    }

    pub fn rescale(&mut self, sx: f64, sy: f64, pivot: WPoint) {
        let is_text = matches!(self.kind, ElementKind::Text { .. });
        let (esx, esy) = if is_text {
            let s = (sx.abs() + sy.abs()) / 2.0;
            (s, s)
        } else {
            (sx.abs(), sy.abs())
        };
        self.bounds.x = pivot.x + (self.bounds.x - pivot.x) * esx;
        self.bounds.y = pivot.y + (self.bounds.y - pivot.y) * esy;
        self.bounds.w *= esx;
        self.bounds.h *= esy;
        if self.is_card() {
            self.bounds.w = self.bounds.w.max(160.0);
            self.bounds.h = self.bounds.h.max(76.0);
        }
        match &mut self.kind {
            ElementKind::Line { points, .. }
            | ElementKind::Arrow { points, .. }
            | ElementKind::Freedraw { points, .. }
            | ElementKind::Polygon { points, .. } => {
                for p in points.iter_mut() {
                    p.x *= sx.abs();
                    p.y *= sy.abs();
                }
            }
            ElementKind::Text {
                font_size,
                wrap_width,
                ..
            } => {
                *font_size = (*font_size * esx.max(0.05)).clamp(4.0, 400.0);
                if let Some(w) = wrap_width {
                    *w = (*w * esx).max(4.0);
                }
            }
            _ => {}
        }
    }

    pub fn normalize_point_bounds(&mut self) {
        if !self.is_point_based() {
            return;
        }
        let old_origin = WPoint::new(self.bounds.x, self.bounds.y);
        let abs = self.absolute_points();
        if abs.is_empty() {
            return;
        }
        let new_bounds = WBounds::from_points(&abs);
        let new_origin = WPoint::new(new_bounds.x, new_bounds.y);
        if let ElementKind::Line { points, .. }
        | ElementKind::Arrow { points, .. }
        | ElementKind::Freedraw { points, .. }
        | ElementKind::Polygon { points, .. } = &mut self.kind
        {
            for p in points.iter_mut() {
                *p = old_origin + *p - new_origin;
            }
        }
        self.bounds = new_bounds;
    }

    pub fn set_absolute_point(&mut self, index: usize, p: WPoint) {
        let origin = WPoint::new(self.bounds.x, self.bounds.y);
        match &mut self.kind {
            ElementKind::Line { points, .. }
            | ElementKind::Arrow { points, .. }
            | ElementKind::Freedraw { points, .. }
            | ElementKind::Polygon { points, .. } => match points.get_mut(index) {
                Some(pt) => *pt = p - origin,
                None => return,
            },
            _ => return,
        }
        self.normalize_point_bounds();
    }

    pub fn insert_absolute_point_after(&mut self, seg: usize, p: WPoint) {
        let origin = WPoint::new(self.bounds.x, self.bounds.y);
        match &mut self.kind {
            ElementKind::Line { points, .. } | ElementKind::Arrow { points, .. } => {
                if seg + 1 > points.len() {
                    return;
                }
                points.insert(seg + 1, p - origin);
            }
            ElementKind::Freedraw { points, widths } => {
                if seg + 1 > points.len() {
                    return;
                }
                let parallel = widths.len() == points.len();
                points.insert(seg + 1, p - origin);
                if parallel {
                    let w = widths
                        .get(seg + 1)
                        .copied()
                        .or_else(|| widths.last().copied());
                    if let Some(w) = w {
                        widths.insert(seg + 1, w);
                    }
                }
            }
            _ => return,
        }
        self.normalize_point_bounds();
    }

    pub fn remove_point(&mut self, index: usize) {
        match &mut self.kind {
            ElementKind::Line { points, .. } | ElementKind::Arrow { points, .. } => {
                if points.len() <= 2 || index >= points.len() {
                    return;
                }
                points.remove(index);
            }
            ElementKind::Freedraw { points, widths } => {
                if points.len() <= 2 || index >= points.len() {
                    return;
                }
                points.remove(index);
                if widths.len() == points.len() + 1 {
                    widths.remove(index);
                }
            }
            _ => return,
        }
        self.normalize_point_bounds();
    }

    pub fn set_absolute_points(&mut self, points: Vec<WPoint>) -> bool {
        if !self.is_point_based() {
            return false;
        }
        if points.len() < 2 || points.iter().any(|p| !(p.x.is_finite() && p.y.is_finite())) {
            return false;
        }
        let old_widths = match &self.kind {
            ElementKind::Freedraw { widths, .. } => Some(widths.clone()),
            _ => None,
        };
        let old_kind = std::mem::replace(&mut self.kind, ElementKind::Rectangle);
        self.kind = match old_kind {
            ElementKind::Line {
                start_binding,
                end_binding,
                ..
            } => ElementKind::Line {
                points,
                start_binding,
                end_binding,
            },
            ElementKind::Arrow {
                end_arrowhead,
                start_arrowhead,
                start_binding,
                end_binding,
                ..
            } => ElementKind::Arrow {
                points,
                end_arrowhead,
                start_arrowhead,
                start_binding,
                end_binding,
            },
            ElementKind::Freedraw { .. } => {
                let widths = match old_widths {
                    Some(w) if w.len() == points.len() => w,
                    _ => vec![1.0; points.len()],
                };
                ElementKind::Freedraw { points, widths }
            }
            ElementKind::Polygon { smooth, .. } => ElementKind::Polygon { points, smooth },
            _ => unreachable!("is_point_based guard"),
        };
        self.bounds = WBounds::default();
        self.normalize_point_bounds();
        true
    }

    pub(super) fn hit_bounds(&self, padding: f64) -> WBounds {
        let b = self.bounds;
        match self.kind {
            // The two cubic controls can extend 1/6 of the point span beyond the knots.
            ElementKind::Line { .. } | ElementKind::Arrow { .. }
                if self.style.line_type == LineType::Curved =>
                b.inflate(padding + b.w / 6., padding + b.h / 6.),
            ElementKind::Ellipse if b.w.min(b.h) > 0. => {
                let scale = padding / b.w.min(b.h);
                b.inflate(b.w * scale, b.h * scale)
            }
            _ => b.inflate(padding, padding),
        }
    }

    pub fn hit_test(&self, p: WPoint, tol: f64) -> bool {
        self.hit_with_padding(p, tol, (self.effective_stroke_width() / 2.).max(2.))
    }

    pub(super) fn hit_with_padding(&self, p: WPoint, tol: f64, padding: f64) -> bool {
        let stroke_tol = padding + tol;
        if !self.hit_bounds(stroke_tol).contains(p) {
            return false;
        }
        let local = p - WPoint::new(self.bounds.x, self.bounds.y);
        match &self.kind {
            ElementKind::Polygon { points, .. } => {
                point_in_polygon(local, points) || near_path(local, points, true, stroke_tol)
            }
            ElementKind::Rectangle => self.bounds.inflate(tol, tol).contains(p),
            ElementKind::Diamond => {
                let poly = diamond_polygon(&self.bounds);
                point_in_polygon(p, &poly)
                    || near_path(p, &poly, true, stroke_tol)
            }
            ElementKind::Ellipse => {
                point_near_ellipse(p, &self.bounds, stroke_tol, true)
            }
            ElementKind::Line { points, .. } | ElementKind::Arrow { points, .. }
                if self.style.line_type == LineType::Curved && points.len() >= 2 => {
                let mut prev = points[0];
                curve_steps(points, 16).any(|next| {
                    let a = std::mem::replace(&mut prev, next);
                    segment_distance_sq(local, a, next) <= stroke_tol * stroke_tol
                })
            }
            ElementKind::Line { points, .. } | ElementKind::Arrow { points, .. }
            | ElementKind::Freedraw { points, .. } => near_path(local, points, false, stroke_tol),
            ElementKind::Text { .. }
            | ElementKind::Image { .. }
            | ElementKind::NoteCard { .. }
            | ElementKind::LinkCard { .. } => self.bounds.inflate(tol, tol).contains(p),
        }
    }

    pub fn effective_stroke_width(&self) -> f64 {
        let base = self.style.stroke_width;
        match &self.kind {
            ElementKind::Freedraw { widths, .. } if !widths.is_empty() => {
                base * widths.iter().cloned().fold(0.0f64, f64::max)
            }
            _ => base,
        }
    }

    pub fn ink_widths(&self) -> &[f64] {
        match &self.kind {
            ElementKind::Freedraw { widths, .. } => widths,
            _ => &[],
        }
    }

    pub(super) fn detach_bindings(&mut self, detach: impl Fn(ElementId) -> bool) {
        if let ElementKind::Line { start_binding, end_binding, .. }
            | ElementKind::Arrow { start_binding, end_binding, .. } = &mut self.kind
        {
            for binding in [start_binding, end_binding] {
                if binding.is_some_and(|b| detach(b.element_id)) {
                    *binding = None;
                }
            }
        }
    }

    pub(crate) fn relocated(&self, moves: &[(String, String)], is_folder: bool) -> Option<Self> {
        if !self.is_note_card() && !matches!(self.link, Some(ElementLink::Document { .. })) {
            return None;
        }
        let mut next = self.clone();
        next.relocate_paths(moves, is_folder).then_some(next)
    }

    /// Remaps target paths inside NoteCards and attached document links when files or folders move.
    pub fn relocate_paths(&mut self, moves: &[(String, String)], is_folder: bool) -> bool {
        let mut changed = false;
        if let ElementKind::NoteCard { anchor, file, .. } = &mut self.kind {
            if anchor.relocate_paths(moves, is_folder) {
                changed = true;
            }
            if let Some(f) = file.as_deref()
                && let Some(next) = remap_project_path(f, moves, is_folder)
            {
                *file = Some(next);
                changed = true;
            }
        }
        if let Some(link) = &mut self.link
            && link.relocate_paths(moves, is_folder)
        {
            changed = true;
        }
        changed
    }

    /// Compute the closest boundary anchor `(rel_x, rel_y)` on this element's bounds for a world point.
    pub fn nearest_boundary_anchor(&self, p: WPoint) -> (f64, f64) {
        if self.bounds.w <= 1e-6 || self.bounds.h <= 1e-6 {
            return (0.5, 0.5);
        }
        let rx = ((p.x - self.bounds.x) / self.bounds.w).clamp(0.0, 1.0);
        let ry = ((p.y - self.bounds.y) / self.bounds.h).clamp(0.0, 1.0);
        let dx = rx - 0.5;
        let dy = ry - 0.5;
        let radius = match self.kind {
            ElementKind::Ellipse => dx.hypot(dy),
            ElementKind::Diamond => dx.abs() + dy.abs(),
            _ => 0.0,
        };
        if radius > 0.0 {
            return (0.5 + 0.5 * dx / radius, 0.5 + 0.5 * dy / radius);
        }
        // Compare actual world distances on non-square shapes.
        let dists = [
            (ry * self.bounds.h, (rx, 0.0)),
            ((1.0 - ry) * self.bounds.h, (rx, 1.0)),
            (rx * self.bounds.w, (0.0, ry)),
            ((1.0 - rx) * self.bounds.w, (1.0, ry)),
        ];
        dists
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, anchor)| anchor)
            .unwrap_or((0.5, 0.5))
    }
}

pub fn diamond_polygon(b: &WBounds) -> [WPoint; 4] {
    [
        WPoint::new(b.x + b.w / 2.0, b.y),
        WPoint::new(b.right(), b.y + b.h / 2.0),
        WPoint::new(b.x + b.w / 2.0, b.bottom()),
        WPoint::new(b.x, b.y + b.h / 2.0),
    ]
}

fn point_near_ellipse(p: WPoint, b: &WBounds, tol: f64, filled: bool) -> bool {
    let rx = b.w / 2.0;
    let ry = b.h / 2.0;
    if rx <= 0.0 || ry <= 0.0 {
        return false;
    }
    let c = b.center();
    let nx = (p.x - c.x) / rx;
    let ny = (p.y - c.y) / ry;
    let d = (nx * nx + ny * ny).sqrt();
    if filled && d <= 1.0 {
        return true;
    }
    let approx_world_dist = (d - 1.0).abs() * rx.min(ry);
    approx_world_dist <= tol
}

pub fn point_in_polygon(p: WPoint, poly: &[WPoint]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let a = poly[i];
        let b = poly[j];
        if ((a.y > p.y) != (b.y > p.y)) && (p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn point_segment_distance(p: WPoint, a: WPoint, b: WPoint) -> f64 {
    segment_distance_sq(p, a, b).sqrt()
}

fn segment_distance_sq(p: WPoint, a: WPoint, b: WPoint) -> f64 {
    let ab = b - a;
    let len_sq = ab.x * ab.x + ab.y * ab.y;
    if len_sq <= f64::EPSILON {
        let d = p - a;
        return d.x * d.x + d.y * d.y;
    }
    let t = (((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    let d = p - proj;
    d.x * d.x + d.y * d.y
}

fn near_path(p: WPoint, pts: &[WPoint], closed: bool, tol: f64) -> bool {
    let near = |a, b| segment_distance_sq(p, a, b) <= tol * tol;
    match pts {
        [] => false,
        [a] => near(*a, *a),
        [a, .., b] => pts.windows(2).any(|s| near(s[0], s[1])) || (closed && near(*a, *b)),
    }
}

pub fn distance_to_polygon(p: WPoint, pts: &[WPoint], closed: bool) -> f64 {
    if pts.is_empty() {
        return f64::INFINITY;
    }
    if pts.len() == 1 {
        return p.distance(pts[0]);
    }
    let mut min = f64::INFINITY;
    for w in pts.windows(2) {
        min = min.min(point_segment_distance(p, w[0], w[1]));
    }
    if closed {
        min = min.min(point_segment_distance(p, *pts.last().unwrap(), pts[0]));
    }
    min
}

pub fn curve_samples(points: &[WPoint], samples_per_seg: usize) -> Vec<WPoint> {
    let n = points.len();
    if n < 2 || samples_per_seg == 0 {
        return points.to_vec();
    }
    let last = n - 1;
    let mut out = Vec::with_capacity(last * samples_per_seg + 1);
    out.push(points[0]);
    out.extend(curve_steps(points, samples_per_seg));
    out
}

fn curve_steps(points: &[WPoint], samples_per_seg: usize) -> impl Iterator<Item = WPoint> + '_ {
    let last = points.len() - 1;
    (0..last).flat_map(move |seg| {
        let p0 = points[seg.saturating_sub(1)];
        let p1 = points[seg];
        let p2 = points[seg + 1];
        let p3 = points[(seg + 2).min(last)];
        let c1 = WPoint::new(p1.x + (p2.x - p0.x) / 6.0, p1.y + (p2.y - p0.y) / 6.0);
        let c2 = WPoint::new(p2.x - (p3.x - p1.x) / 6.0, p2.y - (p3.y - p1.y) / 6.0);
        (1..=samples_per_seg).map(move |k| {
            let t = k as f64 / samples_per_seg as f64;
            let u = 1.0 - t;
            let x = u * u * u * p1.x
                + 3.0 * u * u * t * c1.x
                + 3.0 * u * t * t * c2.x
                + t * t * t * p2.x;
            let y = u * u * u * p1.y
                + 3.0 * u * u * t * c1.y
                + 3.0 * u * t * t * c2.y
                + t * t * t * p2.y;
            WPoint::new(x, y)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_card_serde_and_relocate() {
        let anchor = KnowledgeAnchor::MarkdownQuote {
            path: "notes/ch1/intro.md".into(),
            quote: "Important insight".into(),
            occurrence: 0,
            heading_path: vec!["Chapter 1".into()],
            line_hint: Some(12),
        };
        let mut el = Element::new_note_card(
            WPoint::new(100.0, 200.0),
            anchor,
            Some("My comment".into()),
            ElementStyle::default(),
        );
        let json = serde_json::to_string_pretty(&el).unwrap();
        let back: Element = serde_json::from_str(&json).unwrap();
        assert_eq!(el, back);
        assert!(el.relocate_paths(&[("notes/ch1".into(), "archive/ch1".into())], true));
        assert_eq!(
            el.note_card_anchor().unwrap().target_path(),
            "archive/ch1/intro.md"
        );
    }

    #[test]
    fn arrow_binding_roundtrips() {
        let target = Uuid::new_v4();
        let arrow = Element::from_absolute_points(
            |points| ElementKind::Arrow {
                points,
                end_arrowhead: true,
                start_arrowhead: false,
                start_binding: None,
                end_binding: Some(EndpointBinding {
                    element_id: target,
                    rel_x: 0.0,
                    rel_y: 0.5,
                }),
            },
            vec![WPoint::new(0.0, 0.0), WPoint::new(100.0, 50.0)],
            ElementStyle::default(),
        );
        let json = serde_json::to_string(&arrow).unwrap();
        let back: Element = serde_json::from_str(&json).unwrap();
        assert_eq!(arrow, back);
    }

    #[test]
    fn link_card_and_attached_document_link_roundtrip_and_relocate() {
        let link_card = Element::new_link_card(
            WPoint::new(40.0, 50.0),
            "https://github.com/tsingliuwin/boundless".into(),
            Some("Boundless".into()),
            Some("Whiteboard base".into()),
            ElementStyle::default(),
        );
        let lc_json = serde_json::to_string(&link_card).unwrap();
        let lc_back: Element = serde_json::from_str(&lc_json).unwrap();
        assert_eq!(link_card, lc_back);

        let mut rect = Element::new(
            ElementKind::Rectangle,
            WBounds::new(0.0, 0.0, 120.0, 80.0),
            ElementStyle::default(),
        );
        rect.link = Some(ElementLink::document(KnowledgeAnchor::MarkdownFile {
            path: "notes/a.md".into(),
        }));
        let r_json = serde_json::to_string(&rect).unwrap();
        let mut r_back: Element = serde_json::from_str(&r_json).unwrap();
        assert_eq!(rect, r_back);
        assert!(r_back.relocate_paths(&[("notes/a.md".into(), "docs/b.md".into())], false));
        assert_eq!(
            r_back
                .link
                .as_ref()
                .and_then(|l| l.document_anchor())
                .map(|a| a.target_path()),
            Some("docs/b.md")
        );
    }
}
