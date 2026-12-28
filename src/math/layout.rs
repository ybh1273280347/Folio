//! In-process OpenType MATH layout; editor and PDF paint the same glyph positions.
use crate::model::MathFont;
use gpui_kit::*;
use latex_rust::{BoxContent, Dim, MathBox};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock},
};

type LayoutError = Box<dyn std::error::Error>;
type FontFaceData = (Vec<u8>, u32);
const EM: f32 = 10.;
const FONTS: [(&str, &[u8]); 7] = [
    (
        "STIXTwoMath-Regular.otf",
        include_bytes!("../../resources/fonts/STIXTwoMath-Regular.otf"),
    ),
    (
        "STIXTwoText-Regular.otf",
        include_bytes!("../../resources/fonts/STIXTwoText-Regular.otf"),
    ),
    (
        "STIXTwoText-Italic.otf",
        include_bytes!("../../resources/fonts/STIXTwoText-Italic.otf"),
    ),
    (
        "STIXTwoText-Bold.otf",
        include_bytes!("../../resources/fonts/STIXTwoText-Bold.otf"),
    ),
    (
        "STIXTwoText-BoldItalic.otf",
        include_bytes!("../../resources/fonts/STIXTwoText-BoldItalic.otf"),
    ),
    (
        "latinmodern-math.otf",
        include_bytes!("../../resources/fonts/latinmodern-math.otf"),
    ),
    (
        "texgyrepagella-math.otf",
        include_bytes!("../../resources/fonts/texgyrepagella-math.otf"),
    ),
];

pub fn register_font(selected: MathFont, cx: &App) {
    static REGISTERED: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut registered = REGISTERED
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .expect("registered math fonts lock");
    let needed: &[&str] = match selected {
        MathFont::StixTwo => &[
            "STIXTwoMath-Regular.otf",
            "STIXTwoText-Regular.otf",
            "STIXTwoText-Italic.otf",
            "STIXTwoText-Bold.otf",
            "STIXTwoText-BoldItalic.otf",
        ],
        MathFont::LatinModern => &["latinmodern-math.otf"],
        MathFont::TexGyrePagella => &["texgyrepagella-math.otf"],
    };
    let to_load: Vec<_> = FONTS
        .iter()
        .filter(|(name, _)| needed.contains(name) && registered.insert(*name))
        .map(|(_, bytes)| std::borrow::Cow::Borrowed(*bytes))
        .collect();
    if !to_load.is_empty() {
        cx.text_system()
            .add_fonts(to_load)
            .expect("bundled math fonts load");
    }
}

/// Parse each font once per worker, rather than once per formula.
/// CJK fallback glyph metrics are cached per `(FontId, char)` while raw fallback
/// font bytes (which can be 15-25 MB for CJK `.ttc` collections) are released
/// when the worker has drained its current queue of formulas.
pub struct Typesetter {
    text_system: Arc<TextSystem>,
    fonts: HashMap<(&'static str, FontId), latex_rust::MathFont>,
    fallback_metrics: Arc<Mutex<HashMap<(FontId, char), Option<latex_rust::GlyphMetrics>>>>,
    active_fallback_faces: Arc<Mutex<HashMap<FontId, Result<FontFaceData, String>>>>,
}
impl Typesetter {
    pub fn new(text_system: Arc<TextSystem>) -> Self {
        Self {
            text_system,
            fonts: HashMap::new(),
            fallback_metrics: Arc::new(Mutex::new(HashMap::new())),
            active_fallback_faces: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(crate) fn release_fallback_faces(&mut self) {
        self.active_fallback_faces
            .lock()
            .expect("active fallback faces lock")
            .clear();
    }

    pub fn typeset(
        &mut self,
        latex: &str,
        display: bool,
        selected: MathFont,
        fallback: FontId,
    ) -> Result<MathLayout, LayoutError> {
        let font_key = (selected.filename(), fallback);
        if !self.fonts.contains_key(&font_key) {
            // Keep only the active math font parsed in memory when switching families.
            self.fonts.clear();
            let bytes = FONTS
                .iter()
                .find(|(file, _)| *file == selected.filename())
                .expect("bundled math font")
                .1;
            // Fallback metrics must participate in layout, including fractions and accents.
            let text_system = self.text_system.clone();
            let metrics_cache = Arc::clone(&self.fallback_metrics);
            let active_faces = Arc::clone(&self.active_fallback_faces);
            let font = latex_rust::MathFont::from_bytes(bytes)?.with_glyph_fallback(move |ch| {
                if let Some(cached) = metrics_cache
                    .lock()
                    .expect("fallback metrics lock")
                    .get(&(fallback, ch))
                    .cloned()
                {
                    return Ok(cached);
                }
                // Load the exact face and collection index only for cache misses.
                let mut faces = active_faces.lock().expect("active fallback faces lock");
                let entry = faces.entry(fallback).or_insert_with(|| {
                    text_system
                        .font_data(fallback)
                        .map_err(|error| error.to_string())
                });
                let (bytes, index) = entry.as_ref().map_err(|message| latex_rust::FontError::Fallback {
                    message: crate::i18n::media::cjk_font_load_failed(message),
                })?;
                let cjk = ttf_parser::Face::parse(bytes, *index)
                    .map_err(|_| latex_rust::FontError::InvalidFace)?;
                let metric = cjk.glyph_index(ch).map(|id| {
                    let bounds = cjk.glyph_bounding_box(id);
                    let advance_fu = cjk.glyph_hor_advance(id).expect("horizontal CJK font");
                    let em = cjk.units_per_em();
                    latex_rust::GlyphMetrics {
                        fallback_font: true,
                        ch,
                        glyph_id: id.0,
                        advance_fu,
                        advance: Dim::from_font_units(advance_fu.into(), em),
                        height: Dim::from_font_units(
                            bounds.map_or(0, |b| b.y_max.max(0)).into(),
                            em,
                        ),
                        depth: Dim::from_font_units(
                            bounds.map_or(0, |b| (-b.y_min).max(0)).into(),
                            em,
                        ),
                    }
                });
                drop(faces);
                let mut cache = metrics_cache.lock().expect("fallback metrics lock");
                if cache.len() >= 4096 {
                    cache.clear();
                }
                cache.insert((fallback, ch), metric.clone());
                Ok(metric)
            });
            self.fonts.insert(font_key, font);
        }
        let ast = latex_rust::parse(latex).map_err(latex_rust::Error::from)?;
        let style = if display {
            latex_rust::MathStyle::Display
        } else {
            latex_rust::MathStyle::Text
        };
        let boxed = latex_rust::layout(&ast, &self.fonts[&font_key], style)?;
        let mut layout = MathLayout {
            font: selected,
            fallback_font: fallback,
            latex: latex.to_owned(),
            operations: Vec::new(),
            width: dim(&boxed.width),
            height: dim(&boxed.height) + dim(&boxed.depth),
            baseline: dim(&boxed.height),
        };
        // Default ink follows the current text color at paint time; explicit TeX
        // colors stay in the cached geometry and survive theme changes.
        layout.place(&boxed, 0., layout.baseline, None);
        Ok(layout)
    }
}

enum Operation {
    Glyph {
        ch: char,
        id: u16,
        fallback: bool,
        x: f32,
        y: f32,
        size: f32,
        color: Option<Hsla>,
    },
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: Option<Hsla>,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        thickness: f32,
        color: Option<Hsla>,
    },
}
pub struct MathLayout {
    font: MathFont,
    fallback_font: FontId,
    latex: String,
    operations: Vec<Operation>,
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
}
fn dim(value: &Dim) -> f32 {
    f32::from_bits(value.to_ieee32_bits()) * EM
}
fn color(value: &latex_rust::Color) -> Hsla {
    rgb((value.r as u32) << 16 | (value.g as u32) << 8 | value.b as u32).into()
}

impl MathLayout {
    // Coordinates are baseline-relative; positive shift raises a child.
    fn place(&mut self, b: &MathBox, x: f32, parent_y: f32, ink: Option<Hsla>) {
        let y = parent_y - dim(&b.shift);
        let (w, h, d) = (dim(&b.width), dim(&b.height), dim(&b.depth));
        match &b.content {
            BoxContent::Empty | BoxContent::Kern(_) => {}
            BoxContent::Glyph {
                ch,
                glyph_id,
                scale,
                fallback_font,
                ..
            } => self.operations.push(Operation::Glyph {
                ch: *ch,
                id: *glyph_id,
                fallback: *fallback_font,
                x,
                y,
                size: dim(scale),
                color: ink,
            }),
            BoxContent::Rule => self.rect(x, y - h, w, h + d, ink),
            BoxContent::HList(children) => {
                let mut left = x;
                for child in children {
                    self.place(child, left, y, ink);
                    left += dim(&child.width);
                }
            }
            BoxContent::VList(children) => {
                if let Some(first) = children.first() {
                    self.place(first, x, y, ink);
                    let mut bottom = y + dim(&first.depth);
                    for child in children.iter().skip(1) {
                        self.place(child, x, bottom + dim(&child.height), ink);
                        bottom += dim(&child.height) + dim(&child.depth);
                    }
                }
            }
            BoxContent::Overlap(children) => {
                for child in children {
                    self.place(child, x, y, ink);
                }
            }
            BoxContent::Color(c, inner) => self.place(inner, x, y, Some(color(c))),
            BoxContent::BackColor(c, inner) => {
                self.rect(x, y - h, w, h + d, Some(color(c)));
                self.place(inner, x, y, ink);
            }
            BoxContent::Line {
                x1,
                y1,
                x2,
                y2,
                thickness,
            } => self.operations.push(Operation::Line {
                x1: x + dim(x1),
                y1: y - dim(y1),
                x2: x + dim(x2),
                y2: y - dim(y2),
                thickness: dim(thickness),
                color: ink,
            }),
            BoxContent::Frame {
                thickness,
                stroke,
                inner,
            } => {
                let t = dim(thickness);
                let c = stroke.as_ref().map(color).or(ink);
                self.rect(x, y - h, w, t, c);
                self.rect(x, y + d - t, w, t, c);
                self.rect(x, y - h, t, h + d, c);
                self.rect(x + w - t, y - h, t, h + d, c);
                self.place(inner, x, y, ink);
            }
        }
    }
    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: Option<Hsla>) {
        self.operations.push(Operation::Rect {
            x,
            y,
            width,
            height,
            color,
        });
    }
    pub fn paint(&self, origin: Point<Pixels>, scale: f32, window: &mut Window, cx: &App) {
        self.paint_with_alpha(origin, scale, 1.0, window, cx);
    }
    pub fn paint_with_alpha(
        &self,
        origin: Point<Pixels>,
        scale: f32,
        alpha: f32,
        window: &mut Window,
        cx: &App,
    ) {
        let main = cx.text_system().resolve_font(&font(self.font.family()));
        let default_color = window.text_style().color;
        let tint = |color: Option<Hsla>| {
            let mut c = color.unwrap_or(default_color);
            c.a *= alpha;
            c
        };
        for op in &self.operations {
            match *op {
                Operation::Glyph {
                    ch,
                    id,
                    fallback: other,
                    x,
                    y,
                    size,
                    color,
                } => {
                    if window.is_vector_capture() {
                        window.set_vector_text(ch.to_string());
                    }
                    let face = if other { self.fallback_font } else { main };
                    if let Err(error) = window.paint_glyph(
                        origin + point(px(x * scale), px(y * scale)),
                        face,
                        GlyphId(id.into()),
                        px(size * scale),
                        tint(color),
                    ) {
                        log::error!(
                            "Failed to paint native math glyph {ch:?} ({id}) in formula {:?}: {error:#}",
                            self.latex
                        );
                        return;
                    }
                }
                Operation::Rect {
                    x,
                    y,
                    width,
                    height,
                    color,
                } => window.paint_quad(fill(
                    Bounds::new(
                        origin + point(px(x * scale), px(y * scale)),
                        size(px(width * scale), px(height * scale)),
                    ),
                    tint(color),
                )),
                Operation::Line {
                    x1,
                    y1,
                    x2,
                    y2,
                    thickness,
                    color,
                } => {
                    let mut path = PathBuilder::stroke(px(thickness * scale));
                    path.move_to(origin + point(px(x1 * scale), px(y1 * scale)));
                    path.line_to(origin + point(px(x2 * scale), px(y2 * scale)));
                    window.paint_path(path.build().expect("formula line"), tint(color));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FONTS;

    #[test]
    fn extended_mod_and_starred_envs_layout() {
        let bytes = FONTS
            .iter()
            .find(|(file, _)| *file == "STIXTwoMath-Regular.otf")
            .expect("bundled STIX Two Math")
            .1;
        let font = latex_rust::MathFont::from_bytes(bytes).expect("load STIX Two Math");
        for tex in [
            r"a \equiv b \pmod{n}",
            r"a \equiv b \pmod{\frac{p-1}{2}}",
            r"a \bmod b",
            r"a \equiv b \pod{n}",
            r"a \equiv b \mod{n}",
            r"\begin{align*} a &= b \\ c &= d \end{align*}",
            r"\begin{gather*} x = 1 \\ y = 2 \end{gather*}",
            r"\begin{equation*} E = mc^2 \end{equation*}",
            r"\begin{multline*} a + b \\ + c \end{multline*}",
        ] {
            let ast = latex_rust::parse(tex).unwrap_or_else(|e| panic!("parse {tex}: {e}"));
            let boxed = latex_rust::layout(&ast, &font, latex_rust::MathStyle::Display)
                .unwrap_or_else(|e| panic!("layout {tex}: {e}"));
            assert!(!boxed.width.is_zero(), "empty box for {tex}");
        }
    }
}
