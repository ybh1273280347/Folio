//! **Text layer** (`markup` feature): pull a page's text, per-glyph rectangles,
//! and compact vector-ink boxes out of the PDF by running a custom [`hayro`]
//! [`Device`] over it — no rasterization, no heavyweight PDF library (only
//! `kurbo` geometry, already in hayro's tree).
//!
//! Layout analysis, column-sticky drag hit-testing, obstacle-safe highlight
//! grouping, and clean paragraph text reconstruction are powered by [`super::layout`]
//! and [`super::silhouette`] (adapted from `textglide`).

use std::collections::{HashMap, HashSet};

use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, TransformExt, interpret_page,
};
use kurbo::{BezPath, Point, Rect, Shape};

use super::Document;
use super::layout::{ObstacleGrid, PageLayout, RawRun, build_page_layout, overlap_1d};
use super::silhouette::{HighlightBoxInput, expand_rects_to_vector_ink, group_highlight_rects};

/// A rectangle in normalized page coordinates: each component is a fraction (0..1) of
/// the page's width/height, origin at the top-left. Resolution- and zoom-independent,
/// so a host maps it to the on-screen page rect at paint time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl NormRect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub(crate) fn center_y(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

/// A point in normalized page coordinates (0..1 of width/height, top-left origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormPoint {
    pub x: f32,
    pub y: f32,
}

/// The result of a drag selection: the selected text (as a single-line quote), which
/// occurrence of that quote on the page it is (so it re-locates unambiguously), and
/// the obstacle-safe grouped rects to draw while selecting.
#[derive(Clone, Debug)]
pub struct Selection {
    pub quote: String,
    pub occurrence: usize,
    pub rects: Vec<NormRect>,
}

/// Sticky caret snapshot returned during active drag selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DragCaret {
    pub run_index: usize,
    pub block_id: usize,
    pub line_id: usize,
}

/// A device that records every glyph (with its outline bbox and baseline angle)
/// and every compact vector path (stretched math brackets, radicals, fraction bars)
/// in one non-rasterizing interpret pass.
struct Collector<'b> {
    origins: Option<Vec<(char, NormPoint)>>,
    search_only: bool,
    bounds: &'b mut HashMap<u128, Rect>,
    runs: Vec<RawRun>,
    vector_ink: Vec<NormRect>,
    pending_space: bool,
    has_explicit_spaces: bool,
    page_w: f32,
    page_h: f32,
}

impl<'a> Device<'a> for Collector<'_> {
    fn draw_path(&mut self, path: &BezPath, props: DrawProps<'a>, _draw_mode: &DrawMode) {
        if self.search_only || self.page_w <= 0.0 || self.page_h <= 0.0 {
            return;
        }
        let pb = path.bounding_box();
        if pb.width() <= 0.0 && pb.height() <= 0.0 {
            return;
        }
        let m = props.transform;
        let corners = [
            m * Point::new(pb.x0, pb.y0),
            m * Point::new(pb.x1, pb.y0),
            m * Point::new(pb.x1, pb.y1),
            m * Point::new(pb.x0, pb.y1),
        ];
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for c in corners {
            min_x = min_x.min(c.x);
            min_y = min_y.min(c.y);
            max_x = max_x.max(c.x);
            max_y = max_y.max(c.y);
        }
        let x0 = (min_x as f32 / self.page_w).clamp(0.0, 1.0);
        let y0 = (min_y as f32 / self.page_h).clamp(0.0, 1.0);
        let x1 = (max_x as f32 / self.page_w).clamp(0.0, 1.0);
        let y1 = (max_y as f32 / self.page_h).clamp(0.0, 1.0);
        let w = x1 - x0;
        let h = y1 - y0;
        if w <= 1e-4 || h <= 1e-4 {
            return;
        }
        // Keep compact vector paths (math brackets, radicals, fraction bars); skip page
        // backgrounds, large filled panels, and full-page frames.
        let is_large_panel = (w > 0.35 && h > 0.12) || w > 0.60 || h > 0.50;
        if !is_large_panel {
            self.vector_ink.push(NormRect { x: x0, y: y0, w, h });
        }
    }

    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(
        &mut self,
        run: &GlyphRun<'_, 'a>,
        props: DrawProps<'a>,
        // Record *all* glyphs, including `Invisible` ones (OCR text layers over scans).
        _draw_mode: &DrawMode,
    ) {
        for glyph in run.glyphs() {
            self.glyph(glyph, props.transform * glyph.transform());
        }
    }
}

impl Collector<'_> {
    fn glyph(&mut self, glyph: &Glyph<'_>, m: kurbo::Affine) {
        let text = match glyph.as_unicode() {
            Some(BfString::Char(c)) => c.to_string(),
            Some(BfString::String(s)) => s,
            None => return,
        };
        if let Some(origins) = &mut self.origins {
            let p = m.translation();
            origins.extend(text.chars().map(|c| (c, NormPoint {
                x: p.x as f32 / self.page_w,
                y: p.y as f32 / self.page_h,
            })));
            return;
        }
        if text.chars().all(char::is_whitespace) {
            self.pending_space = true;
            self.has_explicit_spaces = true;
            return;
        }
        if self.page_w <= 0.0 || self.page_h <= 0.0 {
            return;
        }
        let bbox = match glyph {
            Glyph::Outline(o) => {
                let gb = self.bounds.entry(o.identifier().cache_key()).or_insert_with(|| o.outline().bounding_box());
                let corners = [
                    m * Point::new(gb.x0, gb.y0),
                    m * Point::new(gb.x1, gb.y0),
                    m * Point::new(gb.x1, gb.y1),
                    m * Point::new(gb.x0, gb.y1),
                ];
                let mut min = corners[0];
                let mut max = corners[0];
                for c in &corners[1..] {
                    min.x = min.x.min(c.x);
                    min.y = min.y.min(c.y);
                    max.x = max.x.max(c.x);
                    max.y = max.y.max(c.y);
                }
                Rect::new(min.x, min.y, max.x, max.y)
            }
            Glyph::Type3(_) => {
                let p = m.translation();
                Rect::new(p.x, p.y - 1.0, p.x + 1.0, p.y)
            }
        };
        let x0 = (bbox.x0 as f32 / self.page_w).clamp(0.0, 1.0);
        let y0 = (bbox.y0 as f32 / self.page_h).clamp(0.0, 1.0);
        let x1 = (bbox.x1 as f32 / self.page_w).clamp(0.0, 1.0);
        let y1 = (bbox.y1 as f32 / self.page_h).clamp(0.0, 1.0);
        let w = (x1 - x0).max(0.0);
        let h = (y1 - y0).max(0.0);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let coeffs = m.as_coeffs();
        let angle = coeffs[1].atan2(coeffs[0]).to_degrees().rem_euclid(360.0) as f32;
        let explicit_space_before = std::mem::take(&mut self.pending_space);
        self.runs.push(RawRun {
            text,
            rect: NormRect { x: x0, y: y0, w, h },
            angle,
            explicit_space_before,
            rtl: false,
        });
    }
}

/// Extract the text layer of page `index` (0-based). Runs a non-rasterizing
/// interpret pass — cheaper than rendering, but still parses the page, so a host
/// should cache the result. Returns `None` if the page doesn't exist.
pub fn extract_page_text(doc: &Document, index: usize) -> Option<PageText> {
    TextExtractor::new(doc).extract(index)
}

/// Interpreter resources reference the document and must never cross a reload.
pub struct TextExtractor<'a> {
    doc: &'a Document,
    cache: InterpreterCache<'a>,
    bounds: HashMap<u128, Rect>,
}

impl<'a> TextExtractor<'a> {
    pub fn new(doc: &'a Document) -> Self {
        Self { doc, cache: InterpreterCache::new(), bounds: HashMap::new() }
    }

    pub fn extract(&mut self, index: usize) -> Option<PageText> {
        self.collect(index, false)
    }

    /// Preserve layout order and dehyphenation but skip vector paths and byte owners.
    pub fn search_text(&mut self, index: usize) -> Option<String> {
        self.collect(index, true).map(|page| page.letters)
    }

    fn collect(&mut self, index: usize, search_only: bool) -> Option<PageText> {
        let collector = self.interpret(index, search_only, None)?;
        Some(PageText::from_raw(
            collector.runs,
            collector.vector_ink,
            collector.has_explicit_spaces,
            (collector.page_w, collector.page_h),
            search_only,
        ))
    }

    pub(crate) fn glyph_origins(&mut self, index: usize) -> Vec<(char, NormPoint)> {
        self.interpret(index, true, Some(Vec::new())).unwrap().origins.unwrap()
    }

    fn interpret(&mut self, index: usize, search_only: bool, origins: Option<Vec<(char, NormPoint)>>) -> Option<Collector<'_>> {
        let page = self.doc.pages().get(index)?;
        let (page_w, page_h) = page.render_dimensions();
        let initial = page.initial_transform(true).to_kurbo();
        let mut ctx = Context::new(
            initial,
            Rect::new(0.0, 0.0, page_w as f64, page_h as f64),
            &self.cache,
            page.xref(),
            InterpreterSettings::default(),
        );
        let mut collector = Collector {
            origins,
            bounds: &mut self.bounds,
            search_only,
            runs: Vec::new(),
            vector_ink: Vec::new(),
            pending_space: false,
            has_explicit_spaces: false,
            page_w,
            page_h,
        };
        interpret_page(page, &mut ctx, &mut collector);
        Some(collector)
    }
}

fn expand_ligature(c: char) -> Option<&'static str> {
    match c {
        '\u{FB00}' => Some("ff"),
        '\u{FB01}' => Some("fi"),
        '\u{FB02}' => Some("fl"),
        '\u{FB03}' => Some("ffi"),
        '\u{FB04}' => Some("ffl"),
        '\u{FB05}' | '\u{FB06}' => Some("st"),
        _ => None,
    }
}

fn is_spacing_accent(c: char) -> bool {
    matches!(
        c,
        '\u{02C7}' | '\u{00B4}' | '\u{02DA}' | '\u{00A8}' | '\u{02C6}' | '\u{02DC}' | '\u{0060}' | '\u{00AF}'
    )
}

fn is_acute_base(c: char) -> bool {
    matches!(
        c,
        'A' | 'E' | 'I' | 'O' | 'U' | 'Y' | 'a' | 'e' | 'i' | 'o' | 'u' | 'y'
            | 'C' | 'c' | 'L' | 'l' | 'N' | 'n' | 'R' | 'r' | 'S' | 's' | 'Z' | 'z' | '\u{0131}'
    )
}

fn combine_accent(mark: char, base: char) -> Option<char> {
    let base = match base {
        '\u{0131}' => 'i',
        '\u{0237}' => 'j',
        other => other,
    };
    match (mark, base) {
        // Acute ´
        ('\u{00B4}', 'A') => Some('Á'),
        ('\u{00B4}', 'E') => Some('É'),
        ('\u{00B4}', 'I') => Some('Í'),
        ('\u{00B4}', 'O') => Some('Ó'),
        ('\u{00B4}', 'U') => Some('Ú'),
        ('\u{00B4}', 'Y') => Some('Ý'),
        ('\u{00B4}', 'a') => Some('á'),
        ('\u{00B4}', 'e') => Some('é'),
        ('\u{00B4}', 'i') => Some('í'),
        ('\u{00B4}', 'o') => Some('ó'),
        ('\u{00B4}', 'u') => Some('ú'),
        ('\u{00B4}', 'y') => Some('ý'),
        ('\u{00B4}', 'C') => Some('Ć'),
        ('\u{00B4}', 'c') => Some('ć'),
        ('\u{00B4}', 'N') => Some('Ń'),
        ('\u{00B4}', 'n') => Some('ń'),
        ('\u{00B4}', 'S') => Some('Ś'),
        ('\u{00B4}', 's') => Some('ś'),
        ('\u{00B4}', 'Z') => Some('Ź'),
        ('\u{00B4}', 'z') => Some('ź'),
        // Caron ˇ
        ('\u{02C7}', 'C') => Some('Č'),
        ('\u{02C7}', 'c') => Some('č'),
        ('\u{02C7}', 'D') => Some('Ď'),
        ('\u{02C7}', 'd') => Some('ď'),
        ('\u{02C7}', 'E') => Some('Ě'),
        ('\u{02C7}', 'e') => Some('ě'),
        ('\u{02C7}', 'N') => Some('Ň'),
        ('\u{02C7}', 'n') => Some('ň'),
        ('\u{02C7}', 'R') => Some('Ř'),
        ('\u{02C7}', 'r') => Some('ř'),
        ('\u{02C7}', 'S') => Some('Š'),
        ('\u{02C7}', 's') => Some('š'),
        ('\u{02C7}', 'T') => Some('Ť'),
        ('\u{02C7}', 't') => Some('ť'),
        ('\u{02C7}', 'Z') => Some('Ž'),
        ('\u{02C7}', 'z') => Some('ž'),
        // Ring ˚
        ('\u{02DA}', 'A') => Some('Å'),
        ('\u{02DA}', 'a') => Some('å'),
        ('\u{02DA}', 'U') => Some('Ů'),
        ('\u{02DA}', 'u') => Some('ů'),
        // Diaeresis ¨
        ('\u{00A8}', 'A') => Some('Ä'),
        ('\u{00A8}', 'E') => Some('Ë'),
        ('\u{00A8}', 'I') => Some('Ï'),
        ('\u{00A8}', 'O') => Some('Ö'),
        ('\u{00A8}', 'U') => Some('Ü'),
        ('\u{00A8}', 'a') => Some('ä'),
        ('\u{00A8}', 'e') => Some('ë'),
        ('\u{00A8}', 'i') => Some('ï'),
        ('\u{00A8}', 'o') => Some('ö'),
        ('\u{00A8}', 'u') => Some('ü'),
        ('\u{00A8}', 'y') => Some('ÿ'),
        // Circumflex ˆ
        ('\u{02C6}', 'A') => Some('Â'),
        ('\u{02C6}', 'E') => Some('Ê'),
        ('\u{02C6}', 'I') => Some('Î'),
        ('\u{02C6}', 'O') => Some('Ô'),
        ('\u{02C6}', 'U') => Some('Û'),
        ('\u{02C6}', 'a') => Some('â'),
        ('\u{02C6}', 'e') => Some('ê'),
        ('\u{02C6}', 'i') => Some('î'),
        ('\u{02C6}', 'o') => Some('ô'),
        ('\u{02C6}', 'u') => Some('û'),
        // Tilde ˜
        ('\u{02DC}', 'A') => Some('Ã'),
        ('\u{02DC}', 'N') => Some('Ñ'),
        ('\u{02DC}', 'O') => Some('Õ'),
        ('\u{02DC}', 'a') => Some('ã'),
        ('\u{02DC}', 'n') => Some('ñ'),
        ('\u{02DC}', 'o') => Some('õ'),
        // Grave `
        ('\u{0060}', 'A') => Some('À'),
        ('\u{0060}', 'E') => Some('È'),
        ('\u{0060}', 'I') => Some('Ì'),
        ('\u{0060}', 'O') => Some('Ò'),
        ('\u{0060}', 'U') => Some('Ù'),
        ('\u{0060}', 'a') => Some('à'),
        ('\u{0060}', 'e') => Some('è'),
        ('\u{0060}', 'i') => Some('ì'),
        ('\u{0060}', 'o') => Some('ò'),
        ('\u{0060}', 'u') => Some('ù'),
        // Macron ¯
        ('\u{00AF}', 'A') => Some('Ā'),
        ('\u{00AF}', 'E') => Some('Ē'),
        ('\u{00AF}', 'I') => Some('Ī'),
        ('\u{00AF}', 'O') => Some('Ō'),
        ('\u{00AF}', 'U') => Some('Ū'),
        ('\u{00AF}', 'a') => Some('ā'),
        ('\u{00AF}', 'e') => Some('ē'),
        ('\u{00AF}', 'i') => Some('ī'),
        ('\u{00AF}', 'o') => Some('ō'),
        ('\u{00AF}', 'u') => Some('ū'),
        _ => None,
    }
}

/// Normalize PDF ligatures (`ﬁ` → `fi`) and TeX split spacing accents (`´a` → `á`).
pub(crate) fn normalize_pdf_text(text: &str) -> String {
    let mut expanded = String::with_capacity(text.len());
    for c in text.chars() {
        if let Some(lig) = expand_ligature(c) {
            expanded.push_str(lig);
        } else {
            expanded.push(c);
        }
    }

    let chars: Vec<char> = expanded.chars().collect();
    let mut out = String::with_capacity(expanded.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];

        // Preserve acute accent used as apostrophe in English contractions (e.g. `it´s` -> `it's`).
        if c == '\u{00B4}'
            && i > 0
            && chars[i - 1].is_ascii_alphabetic()
            && i + 1 < chars.len()
        {
            let rest: String = chars[i + 1..].iter().take(3).collect();
            let is_contraction = (rest.starts_with('s')
                || rest.starts_with('t')
                || rest.starts_with('m')
                || rest.starts_with('d'))
                && !chars.get(i + 2).is_some_and(|ch| ch.is_ascii_alphabetic())
                || (rest.starts_with("re") || rest.starts_with("ve") || rest.starts_with("ll"))
                    && !chars.get(i + 3).is_some_and(|ch| ch.is_ascii_alphabetic());
            if is_contraction {
                out.push('\'');
                i += 1;
                continue;
            }
        }

        // 1. TeX \accent places spacing diacritic BEFORE its base letter.
        if is_spacing_accent(c)
            && i + 1 < chars.len()
            && (c != '\u{00B4}' || is_acute_base(chars[i + 1]))
            && let Some(combined) = combine_accent(c, chars[i + 1])
        {
            out.push(combined);
            i += 2;
            continue;
        }

        // 2. Fallback for engines placing spacing accent AFTER base at span end.
        if i + 1 < chars.len()
            && is_spacing_accent(chars[i + 1])
            && !chars.get(i + 2).is_some_and(|ch| ch.is_ascii_alphabetic())
            && (chars[i + 1] != '\u{00B4}' || is_acute_base(c))
            && let Some(combined) = combine_accent(chars[i + 1], c)
        {
            out.push(combined);
            i += 2;
            continue;
        }

        out.push(c);
        i += 1;
    }
    out
}

fn is_hyphen_char(c: char) -> bool {
    matches!(c, '-' | '\u{00AD}' | '\u{2010}')
}

fn ends_with_lower_hyphen(text: &str) -> bool {
    let mut rev = text.chars().rev();
    let Some(last) = rev.next() else {
        return false;
    };
    let Some(prev) = rev.next() else {
        return false;
    };
    is_hyphen_char(last) && prev.is_lowercase()
}

fn starts_with_lower(text: &str) -> bool {
    text.chars().next().is_some_and(char::is_lowercase)
}

fn ends_with_sentence_punct(text: &str) -> bool {
    text.chars()
        .last()
        .is_some_and(|c| matches!(c, '.' | '!' | '?' | ':' | '"' | '\'' | ')' | ']' | '。' | '！' | '？'))
}

fn is_math_symbol(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c,
            '=' | '+'
                | '×'
                | '÷'
                | '∑'
                | '∫'
                | '√'
                | '≤'
                | '≥'
                | '≠'
                | '∞'
                | '⟨'
                | '⟩'
                | '∂'
                | '∇'
                | 'λ'
                | 'μ'
                | 'σ'
                | 'π'
                | 'φ'
                | 'ω'
                | 'Γ'
                | 'Δ'
        )
    })
}

/// A page's extracted text in structured visual reading order (XY-Cut columns,
/// baseline-clustered lines, paragraphs), plus a normalized search index for
/// robust quote matching and obstacle-safe highlight geometry.
pub struct PageText {
    layout: PageLayout,
    page_dims: (f32, f32),
    /// Lowercased, whitespace-removed, ligature-expanded concatenation of every run's text.
    letters: String,
    /// `owner[b]` is the layout run index that produced byte `b` of `letters`.
    owner: Vec<usize>,
}

impl PageText {
    fn from_raw(
        raw_runs: Vec<RawRun>,
        vector_ink: Vec<NormRect>,
        has_explicit_spaces: bool,
        page_dims: (f32, f32),
        search_only: bool,
    ) -> Self {
        let layout = build_page_layout(raw_runs, vector_ink, has_explicit_spaces);

        // Build search index with ligature expansion and line-end hyphen joining so
        // clean de-hyphenated quotes re-locate reliably.
        let mut letters = String::new();
        let mut owner = Vec::new();
        for (ri, run) in layout.runs.iter().enumerate() {
            let mut norm = normalize_pdf_text(&run.text);
            let next_wraps_lower = layout.runs.get(ri + 1).is_some_and(|next| {
                next.block_id == run.block_id
                    && next.line_id != run.line_id
                    && next.text.chars().next().is_some_and(char::is_lowercase)
            });
            if next_wraps_lower {
                let single_hyphen_after_lower = norm.chars().count() == 1
                    && norm.chars().next().is_some_and(is_hyphen_char)
                    && letters.chars().last().is_some_and(char::is_lowercase);
                if single_hyphen_after_lower || ends_with_lower_hyphen(&norm) {
                    norm.pop();
                }
            }
            for ch in norm.chars() {
                if ch.is_whitespace() || ch == '\u{00AD}' {
                    continue;
                }
                for lc in ch.to_lowercase() {
                    let before = letters.len();
                    letters.push(lc);
                    if !search_only {
                        owner.extend(std::iter::repeat_n(ri, letters.len() - before));
                    }
                }
            }
        }

        Self {
            layout,
            page_dims: (page_dims.0.max(1.0), page_dims.1.max(1.0)),
            letters,
            owner,
        }
    }

    /// Whether the page has any extractable text (false for pure scans with no OCR
    /// layer — the host should then fall back to area markup).
    pub fn is_empty(&self) -> bool {
        self.layout.runs.is_empty()
    }

    /// Median body text height in normalized `0.0..=1.0` page units.
    pub fn median_em(&self) -> f32 {
        self.layout.median_em
    }

    /// Whether `pt` lies on or immediately adjacent to a foreground glyph run.
    /// Used to distinguish left-drag text selection from blank-space rectangular box selection.
    pub fn hits_text(&self, pt: NormPoint) -> bool {
        const PAD_X: f32 = 0.004;
        const PAD_Y: f32 = 0.004;
        self.layout.runs.iter().any(|r| {
            !r.is_background
                && pt.x >= r.rect.x - PAD_X
                && pt.x <= r.rect.right() + PAD_X
                && pt.y >= r.rect.y - PAD_Y
                && pt.y <= r.rect.bottom() + PAD_Y
        })
    }

    /// Resolve a pointer position to a column-sticky, line-locked drag caret.
    pub fn resolve_caret(
        &self,
        pt: NormPoint,
        preferred_block: Option<usize>,
        previous_line: Option<usize>,
    ) -> Option<DragCaret> {
        let r = self
            .layout
            .resolve_caret(pt, preferred_block, previous_line, false)?;
        Some(DragCaret {
            run_index: r.run_index,
            block_id: r.block_id,
            line_id: r.line_id,
        })
    }

    /// The whitespace-stripped, lowercased, ligature-normalized search key for `s`.
    pub fn search_key(s: &str) -> String {
        normalize_pdf_text(s)
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '\u{00AD}')
            .flat_map(|c| c.to_lowercase())
            .collect()
    }

    /// Clean human-readable reconstruction of the entire page text in visual reading order.
    pub fn text(&self) -> String {
        if self.layout.runs.is_empty() {
            return String::new();
        }
        let ids: Vec<usize> = self
            .layout
            .runs
            .iter()
            .filter(|r| !r.is_background)
            .map(|r| r.run_index)
            .collect();
        self.extract_clean_text_for_ids(&ids)
    }

    /// Clean human-readable text reconstruction (paragraph breaks, line-wrap joining,
    /// de-hyphenation, column continuation, ligature & accent normalization).
    fn extract_clean_text_for_ids(&self, run_ids: &[usize]) -> String {
        let mut clean = String::new();
        let mut prev_run_idx: Option<usize> = None;

        for &ri in run_ids {
            let run = &self.layout.runs[ri];
            let part = run.text.as_str();
            if part.is_empty() {
                continue;
            }

            if let Some(pri) = prev_run_idx {
                let prev = &self.layout.runs[pri];
                let same_block = prev.block_id == run.block_id;
                let same_paragraph = prev.paragraph_id == run.paragraph_id;
                let same_line = prev.line_id == run.line_id;

                if !same_block {
                    let prev_block = &self.layout.blocks[prev.block_id];
                    let next_block = &self.layout.blocks[run.block_id];
                    let trimmed_part = part.trim_start_matches([' ', '\t']);
                    let is_col_cont = next_block.rect.x
                        > prev_block.rect.x + prev_block.rect.w * 0.6
                        && overlap_1d(
                            prev_block.rect.y,
                            prev_block.rect.bottom(),
                            next_block.rect.y,
                            next_block.rect.bottom(),
                        ) > 0.0;
                    let next_line = &self.layout.lines[run.line_id];
                    let next_indented =
                        next_line.rect.x - next_block.rect.x >= self.layout.median_em * 0.9;

                    if is_col_cont
                        && !next_indented
                        && !ends_with_sentence_punct(clean.trim_end())
                    {
                        if ends_with_lower_hyphen(&clean) && starts_with_lower(trimmed_part) {
                            clean.pop();
                            clean.push_str(trimmed_part);
                        } else {
                            if !clean.is_empty()
                                && !clean.ends_with(char::is_whitespace)
                                && !trimmed_part.starts_with(char::is_whitespace)
                            {
                                clean.push(' ');
                            }
                            clean.push_str(trimmed_part);
                        }
                        prev_run_idx = Some(ri);
                        continue;
                    }

                    let trimmed_len = clean.trim_end().len();
                    clean.truncate(trimmed_len);
                    if !clean.is_empty() && !clean.ends_with('\n') {
                        clean.push_str("\n\n");
                    }
                    clean.push_str(trimmed_part);
                    prev_run_idx = Some(ri);
                    continue;
                }

                if !same_paragraph {
                    let trimmed_part = part.trim_start_matches([' ', '\t']);
                    let trimmed_len = clean.trim_end().len();
                    clean.truncate(trimmed_len);
                    if !clean.is_empty() && !clean.ends_with('\n') {
                        clean.push_str("\n\n");
                    }
                    clean.push_str(trimmed_part);
                    prev_run_idx = Some(ri);
                    continue;
                }

                if !same_line {
                    let trimmed_part = part.trim_start_matches([' ', '\t']);
                    if ends_with_lower_hyphen(&clean) && starts_with_lower(trimmed_part) {
                        clean.pop();
                        clean.push_str(trimmed_part);
                    } else {
                        if !clean.is_empty()
                            && !clean.ends_with(char::is_whitespace)
                            && !trimmed_part.starts_with(char::is_whitespace)
                        {
                            clean.push(' ');
                        }
                        clean.push_str(trimmed_part);
                    }
                    prev_run_idx = Some(ri);
                    continue;
                }

                // Same visual line.
                let first_ch = part.chars().next();
                let prev_last = clean.chars().last();
                if run.space_before
                    && !prev_last.is_some_and(char::is_whitespace)
                    && !first_ch.is_some_and(char::is_whitespace)
                    && !first_ch.is_some_and(|c| matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}'))
                    && !prev_last.is_some_and(|c| matches!(c, '(' | '[' | '{'))
                {
                    clean.push(' ');
                }
            }

            clean.push_str(part);
            prev_run_idx = Some(ri);
        }

        let normalized = normalize_pdf_text(&clean);
        // Clean trailing spaces before newlines and collapse 3+ newlines.
        let mut out = String::with_capacity(normalized.len());
        let mut newline_run = 0usize;
        for line in normalized.split('\n') {
            let trimmed = line.trim_end_matches([' ', '\t']);
            if trimmed.is_empty() {
                if !out.is_empty() && newline_run < 2 {
                    out.push('\n');
                    newline_run += 1;
                }
            } else {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(trimmed);
                newline_run = 1;
            }
        }
        out.trim().to_string()
    }

    /// Compute obstacle-safe grouped highlight rects and nearby unselected obstacle rects
    /// for a set of selected run indices.
    fn compute_geometry_for_ids(
        &self,
        run_ids: &[usize],
        page_w: f32,
        page_h: f32,
        expand_ink: bool,
    ) -> (Vec<NormRect>, Vec<NormRect>, ObstacleGrid) {
        if run_ids.is_empty() {
            return (Vec::new(), Vec::new(), ObstacleGrid::new(&[], 1.));
        }

        let mut horizontal: Vec<HighlightBoxInput> = Vec::new();
        let mut vertical: Vec<HighlightBoxInput> = Vec::new();

        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        for &ri in run_ids {
            let run = &self.layout.runs[ri];
            let r = run.rect;
            min_x = min_x.min(r.x);
            min_y = min_y.min(r.y);
            max_x = max_x.max(r.right());
            max_y = max_y.max(r.bottom());

            let is_narrow_math = run.rect.h < self.layout.median_em * 0.84
                || (run.rect.w < 0.25 && is_math_symbol(&run.text));
            let box_in = HighlightBoxInput {
                rect: r,
                math_like: is_narrow_math,
                block_id: Some(run.block_id),
            };
            if run.vertical {
                vertical.push(box_in);
            } else {
                horizontal.push(box_in);
            }
        }

        let pad = (self.layout.median_em * 2.0).max(0.018);
        let mut obstacles: Vec<NormRect> = Vec::new();
        let mut nearby: Vec<_> = self.layout.run_bands.between(min_y - pad, max_y + pad).collect();
        nearby.sort_unstable();
        nearby.dedup();
        for idx in nearby {
            let run = &self.layout.runs[idx];
            if run.is_background || (idx >= run_ids[0] && idx <= run_ids[run_ids.len()-1]
                && (expand_ink || run_ids.binary_search(&idx).is_ok())) {
                continue;
            }
            let r = run.rect;
            if r.right() < min_x - pad
                || r.x > max_x + pad
                || r.bottom() < min_y - pad
                || r.y > max_y + pad
            {
                continue;
            }
            obstacles.push(r);
        }

        let ref_em_px = (self.layout.median_em > 0.0).then_some(self.layout.median_em * page_h);
        let grid = ObstacleGrid::pixels(&obstacles, page_w, page_h, (pad * page_h).max(8.));
        let mut grouped =
            group_highlight_rects(&horizontal, page_w, page_h, &grid, false, ref_em_px);
        if !vertical.is_empty() {
            grouped.extend(group_highlight_rects(
                &vertical,
                page_w,
                page_h,
                &grid,
                true,
                ref_em_px,
            ));
        }
        if expand_ink && !self.layout.vector_ink.is_empty() {
            grouped = expand_rects_to_vector_ink(
                grouped,
                &self.layout.vector_ink,
                &self.layout.ink_bands,
                page_w,
                page_h,
                self.layout.median_em,
                &grid,
            );
        }

        (grouped, obstacles, grid)
    }

    /// Collect nearby unselected foreground run boxes around an existing highlight's rects
    /// (for obstacle-safe silhouette padding/bridging of saved highlights).
    pub fn obstacles_around(&self, rects: &[NormRect]) -> Vec<NormRect> {
        if rects.is_empty() || self.layout.runs.is_empty() {
            return Vec::new();
        }
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for r in rects {
            min_x = min_x.min(r.x);
            min_y = min_y.min(r.y);
            max_x = max_x.max(r.right());
            max_y = max_y.max(r.bottom());
        }
        let pad = (self.layout.median_em * 2.0).max(0.018);
        let mut obstacles = Vec::new();
        for run in &self.layout.runs {
            if run.is_background {
                continue;
            }
            let r = run.rect;
            if r.right() < min_x - pad
                || r.x > max_x + pad
                || r.bottom() < min_y - pad
                || r.y > max_y + pad
            {
                continue;
            }
            let covered = rects.iter().any(|hr| {
                let ox = overlap_1d(hr.x, hr.right(), r.x, r.right());
                let oy = overlap_1d(hr.y, hr.bottom(), r.y, r.bottom());
                ox > r.w * 0.25 && oy > r.h * 0.25
            });
            if !covered {
                obstacles.push(r);
            }
        }
        obstacles
    }

    /// Locate the `occurrence`-th (0-based) case- and whitespace-insensitive match of
    /// `needle` on the page and return obstacle-safe grouped highlight rects.
    pub fn locate(&self, needle: &str, occurrence: usize) -> Vec<NormRect> {
        let key = Self::search_key(needle);
        if key.is_empty() {
            return Vec::new();
        }
        let mut from = 0;
        let mut hit = None;
        for _ in 0..=occurrence {
            match self.letters[from..].find(&key) {
                Some(rel) => {
                    let start = from + rel;
                    hit = Some(start);
                    from = start + 1;
                }
                None => {
                    hit = None;
                    break;
                }
            }
        }
        let Some(start) = hit else {
            return Vec::new();
        };
        let end = start + key.len();
        let mut run_ids: Vec<usize> = self.owner[start..end].to_vec();
        run_ids.dedup();
        let (rects, _, _) =
            self.compute_geometry_for_ids(&run_ids, self.page_dims.0, self.page_dims.1, false);
        rects
    }

    /// Every (non-overlapping) case- and whitespace-insensitive match of `needle` on
    /// the page, each as grouped highlight rects in reading order.
    pub fn find_matches(&self, needle: &str) -> Vec<Vec<NormRect>> {
        let key = Self::search_key(needle);
        if key.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(rel) = self.letters[from..].find(&key) {
            let start = from + rel;
            let end = start + key.len();
            let mut rects: Vec<NormRect> = Vec::new();
            let mut line = None;
            for &id in &self.owner[start..end] {
                let run = &self.layout.runs[id];
                let r = run.rect;
                let key = (run.block_id, run.line_id);
                if line == Some(key) {
                    let b = rects.last_mut().unwrap();
                    let x = b.x.min(r.x);
                    let y = b.y.min(r.y);
                    *b = NormRect { x, y, w: b.right().max(r.right()) - x, h: b.bottom().max(r.bottom()) - y };
                } else {
                    rects.push(r);
                    line = Some(key);
                }
            }
            out.push(rects);
            from = end;
        }
        out
    }

    /// Single-line quote text for run indices `ids`, suitable for storing in `pdf-marks.json`.
    fn runs_quote(&self, ids: &[usize]) -> String {
        let clean = self.extract_clean_text_for_ids(ids);
        clean.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Which occurrence (0-based) of `quote` on the page the run at `lo` begins.
    fn occurrence_at(&self, lo: usize, quote: &str) -> usize {
        let key = Self::search_key(quote);
        if key.is_empty() {
            return 0;
        }
        let start = self.owner.iter().position(|&r| r == lo).unwrap_or(0);
        self.letters
            .get(..start)
            .map_or(0, |s| s.matches(&key).count())
    }

    fn range_run_ids(&self, lo: usize, hi: usize) -> Vec<usize> {
        let include_bg = lo == hi;
        (lo..=hi)
            .filter(|&ri| {
                self.layout
                    .runs
                    .get(ri)
                    .is_some_and(|r| include_bg || !r.is_background)
            })
            .collect()
    }

    /// Paint a live text drag without reconstructing a quote or counting earlier occurrences.
    pub fn drag_contours(&self, anchor: usize, focus: usize, w: f32, h: f32) -> Vec<super::SilhouetteContour> {
        let ids = self.range_run_ids(anchor.min(focus), anchor.max(focus));
        let (rects, _, grid) = self.compute_geometry_for_ids(&ids, w, h, true);
        super::silhouette::silhouette_with_grid(&rects, w, h, Some(self.median_em() * h), &grid)
    }

    /// Resolve a sticky run-index range (`anchor_run..=focus_run`) into a [`Selection`]
    /// plus nearby unselected `obstacles` for single-contour silhouette painting.
    pub fn select_range_with_obstacles(
        &self,
        anchor_run: usize,
        focus_run: usize,
        page_w: f32,
        page_h: f32,
    ) -> Option<(Selection, Vec<NormRect>)> {
        if self.layout.runs.is_empty() {
            return None;
        }
        let max_idx = self.layout.runs.len() - 1;
        let lo = anchor_run.min(focus_run).min(max_idx);
        let hi = anchor_run.max(focus_run).min(max_idx);
        let ids = self.range_run_ids(lo, hi);
        if ids.is_empty() {
            return None;
        }
        let quote = self.runs_quote(&ids);
        if quote.trim().is_empty() {
            return None;
        }
        let occurrence = self.occurrence_at(ids[0], &quote);
        let (rects, obstacles, _) =
            self.compute_geometry_for_ids(&ids, page_w.max(1.0), page_h.max(1.0), true);
        if rects.is_empty() {
            return None;
        }
        Some((
            Selection {
                quote,
                occurrence,
                rects,
            },
            obstacles,
        ))
    }

    /// Clean human-readable text for a sticky run-index range (`anchor_run..=focus_run`).
    pub fn selected_text_range(&self, anchor_run: usize, focus_run: usize) -> Option<String> {
        if self.layout.runs.is_empty() {
            return None;
        }
        let max_idx = self.layout.runs.len() - 1;
        let lo = anchor_run.min(focus_run).min(max_idx);
        let hi = anchor_run.max(focus_run).min(max_idx);
        let ids = self.range_run_ids(lo, hi);
        let text = self.extract_clean_text_for_ids(&ids);
        (!text.trim().is_empty()).then_some(text)
    }

    /// Clean human-readable text covered by a drag from `from` to `to`.
    pub fn selected_text(&self, from: NormPoint, to: NormPoint) -> Option<String> {
        let c0 = self.resolve_caret(from, None, None)?;
        let c1 = self.resolve_caret(to, Some(c0.block_id), Some(c0.line_id))?;
        self.selected_text_range(c0.run_index, c1.run_index)
    }

    /// Resolve a drag from `from` to `to` into a [`Selection`] (obstacle-safe grouped rects).
    #[allow(dead_code)]
    pub fn select(&self, from: NormPoint, to: NormPoint) -> Option<Selection> {
        let c0 = self.resolve_caret(from, None, None)?;
        let c1 = self.resolve_caret(to, Some(c0.block_id), Some(c0.line_id))?;
        self.select_range_with_obstacles(
            c0.run_index,
            c1.run_index,
            self.page_dims.0,
            self.page_dims.1,
        )
        .map(|(sel, _)| sel)
    }

    /// Collect indices of runs whose glyph box lies inside or substantially overlaps `rect`.
    fn runs_in_rect(&self, rect: NormRect) -> Vec<usize> {
        let rx0 = rect.x;
        let ry0 = rect.y;
        let rx1 = rect.right();
        let ry1 = rect.bottom();
        self.layout
            .runs
            .iter()
            .filter_map(|run| {
                if run.is_background {
                    return None;
                }
                let r = run.rect;
                let cx = r.x + r.w * 0.5;
                let cy = r.y + r.h * 0.5;
                let center_in = cx >= rx0 && cx <= rx1 && cy >= ry0 && cy <= ry1;
                if center_in {
                    return Some(run.run_index);
                }
                let ox = (rx1.min(r.right()) - rx0.max(r.x)).max(0.0);
                let oy = (ry1.min(r.bottom()) - ry0.max(r.y)).max(0.0);
                let w_ok = r.w <= 0.0001 || ox >= r.w * 0.35;
                let h_ok = r.h <= 0.0001 || oy >= r.h * 0.35;
                (ox > 0.0 && oy > 0.0 && w_ok && h_ok).then_some(run.run_index)
            })
            .collect()
    }

    /// Extract the effective text and tight grouped rectangles inside a rectangular box `rect`.
    pub fn select_in_rect(&self, rect: NormRect) -> Option<Selection> {
        let ids = self.runs_in_rect(rect);
        if ids.is_empty() {
            return None;
        }
        let quote = self.runs_quote(&ids);
        if quote.trim().is_empty() {
            return None;
        }
        let occurrence = self.occurrence_at(ids[0], &quote);
        let (rects, _, _) =
            self.compute_geometry_for_ids(&ids, self.page_dims.0, self.page_dims.1, false);
        if rects.is_empty() {
            return None;
        }
        Some(Selection {
            quote,
            occurrence,
            rects,
        })
    }

    /// Clean multi-line text inside `rect`, for copying a box selection.
    pub fn selected_text_in_rect(&self, rect: NormRect) -> Option<String> {
        let ids = self.runs_in_rect(rect);
        if ids.is_empty() {
            return None;
        }
        let text = self.extract_clean_text_for_ids(&ids);
        (!text.trim().is_empty()).then_some(text)
    }

    /// Subtract `erase_rects` from a stored highlight's runs and return the remaining
    /// contiguous segments (0 = fully erased, 1 = trimmed, 2+ = split).
    /// Returns `None` if `erase_rects` does not overlap the target highlight.
    pub fn subtract_selection(
        &self,
        target_quote: &str,
        target_occurrence: usize,
        target_rects: &[NormRect],
        erase_rects: &[NormRect],
    ) -> Option<Vec<Selection>> {
        if erase_rects.is_empty() {
            return None;
        }
        let source_rects: Vec<NormRect> = if !target_rects.is_empty() {
            target_rects.to_vec()
        } else {
            self.locate(target_quote, target_occurrence)
        };
        if source_rects.is_empty() {
            return None;
        }
        let mut target_ids: Vec<usize> = Vec::new();
        for &r in &source_rects {
            target_ids.extend(self.runs_in_rect(r));
        }
        target_ids.sort_unstable();
        target_ids.dedup();
        if target_ids.is_empty() {
            return None;
        }

        let mut erased: HashSet<usize> = HashSet::new();
        for &er in erase_rects {
            for id in self.runs_in_rect(er) {
                erased.insert(id);
            }
        }
        if !target_ids.iter().any(|id| erased.contains(id)) {
            return None;
        }

        let mut segments: Vec<Vec<usize>> = Vec::new();
        let mut current: Vec<usize> = Vec::new();
        for id in target_ids {
            if erased.contains(&id) {
                if !current.is_empty() {
                    segments.push(std::mem::take(&mut current));
                }
            } else {
                current.push(id);
            }
        }
        if !current.is_empty() {
            segments.push(current);
        }

        let mut remaining = Vec::new();
        for seg in segments {
            let quote = self.runs_quote(&seg);
            if quote.trim().is_empty() {
                continue;
            }
            let occurrence = self.occurrence_at(seg[0], &quote);
            let (rects, _, _) =
                self.compute_geometry_for_ids(&seg, self.page_dims.0, self.page_dims.1, false);
            if !rects.is_empty() {
                remaining.push(Selection {
                    quote,
                    occurrence,
                    rects,
                });
            }
        }
        Some(remaining)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::silhouette::build_highlight_silhouette;

    fn run(text: &str, x: f32, y: f32, w: f32, h: f32) -> RawRun {
        RawRun {
            text: text.to_string(),
            rect: NormRect { x, y, w, h },
            angle: 0.0,
            explicit_space_before: false,
            rtl: false,
        }
    }

    fn build(runs: Vec<RawRun>) -> PageText {
        build_with_ink(runs, Vec::new(), false)
    }

    fn build_with_ink(
        runs: Vec<RawRun>,
        vector_ink: Vec<NormRect>,
        has_explicit_spaces: bool,
    ) -> PageText {
        PageText::from_raw(runs, vector_ink, has_explicit_spaces, (612.0, 792.0), false)
    }

    // "Hello World" on one line, then "second" on a tightly spaced next line (same paragraph).
    fn sample() -> PageText {
        build(vec![
            run("Hello", 0.10, 0.10, 0.10, 0.02),
            run("World", 0.22, 0.10, 0.10, 0.02),
            run("second", 0.10, 0.125, 0.12, 0.02),
        ])
    }

    #[test]
    fn locate_ignores_case_and_whitespace() {
        let pt = sample();
        let rects = pt.locate("hello world", 0);
        assert_eq!(rects.len(), 1);
        let r = rects[0];
        assert!((r.x - 0.10).abs() < 1e-4);
        assert!((r.right() - 0.32).abs() < 1e-4);
    }

    #[test]
    fn selected_text_rejoins_wrapped_paragraph_lines() {
        let pt = sample();
        let from = NormPoint { x: 0.11, y: 0.11 };
        let to = NormPoint { x: 0.2, y: 0.135 };
        assert_eq!(
            pt.selected_text(from, to).as_deref(),
            Some("Hello World second")
        );
    }

    #[test]
    fn selected_text_preserves_paragraph_breaks_and_dehyphenates() {
        let pt = build(vec![
            run("algo-", 0.10, 0.10, 0.09, 0.02),
            run("rithm", 0.10, 0.124, 0.09, 0.02),
            run("ﬁgure", 0.21, 0.124, 0.09, 0.02),
            // Large gap (> 0.78 * em) => new paragraph
            run("Next", 0.10, 0.18, 0.08, 0.02),
        ]);
        let text = pt
            .selected_text(
                NormPoint { x: 0.11, y: 0.11 },
                NormPoint { x: 0.15, y: 0.19 },
            )
            .unwrap();
        assert_eq!(text, "algorithm figure\n\nNext");
        // Clean de-hyphenated & ligature-expanded quote still re-locates reliably.
        assert!(!pt.locate("algorithm figure", 0).is_empty());
    }

    #[test]
    fn locate_missing_is_empty() {
        assert!(sample().locate("absent", 0).is_empty());
    }

    #[test]
    fn locate_occurrence_index() {
        let pt = build(vec![
            run("cat", 0.1, 0.1, 0.06, 0.02),
            run("cat", 0.1, 0.2, 0.06, 0.02),
        ]);
        assert_eq!(pt.locate("cat", 0)[0].y, 0.1);
        assert_eq!(pt.locate("cat", 1)[0].y, 0.2);
        assert!(pt.locate("cat", 2).is_empty());
    }

    #[test]
    fn multi_line_match_yields_a_rect_per_line() {
        let pt = build(vec![
            run("Hello", 0.10, 0.10, 0.10, 0.02),
            run("World", 0.22, 0.10, 0.10, 0.02),
            run("second", 0.10, 0.14, 0.12, 0.02),
        ]);
        let rects = pt.locate("HelloWorldsecond", 0);
        assert_eq!(rects.len(), 2);
        assert!(rects[0].y < rects[1].y);
    }

    #[test]
    fn letter_spacing_keeps_words_whole_and_recorded_space_breaks_them() {
        let mut runs = Vec::new();
        for (i, c) in "Counters".chars().enumerate() {
            runs.push(run(
                &c.to_string(),
                0.10 + i as f32 * 0.025,
                0.10,
                0.02,
                0.02,
            ));
        }
        for (i, c) in "for".chars().enumerate() {
            let mut r = run(&c.to_string(), 0.31 + i as f32 * 0.025, 0.10, 0.02, 0.02);
            if i == 0 {
                r.explicit_space_before = true;
            }
            runs.push(r);
        }
        let pt = build_with_ink(runs, Vec::new(), true);
        assert_eq!(pt.text(), "Counters for");
        let sel = pt
            .select(
                NormPoint { x: 0.105, y: 0.11 },
                NormPoint { x: 0.370, y: 0.11 },
            )
            .unwrap();
        assert_eq!(sel.quote, "Counters for");
    }

    #[test]
    fn two_column_xy_cut_keeps_reading_order_and_column_stickiness() {
        let mut runs = Vec::new();
        // Spanning title across the top
        runs.push(run("Paper Title Across Columns", 0.15, 0.05, 0.70, 0.024));
        // Left column: 5 lines in x = 0.08..0.44
        for row in 0..5 {
            let y = 0.14 + row as f32 * 0.03;
            runs.push(run(&format!("Left{row}A"), 0.08, y, 0.16, 0.018));
            runs.push(run(&format!("Left{row}B"), 0.26, y, 0.18, 0.018));
        }
        // Right column: 5 lines in x = 0.56..0.92
        for row in 0..5 {
            let y = 0.14 + row as f32 * 0.03;
            runs.push(run(&format!("Right{row}A"), 0.56, y, 0.16, 0.018));
            runs.push(run(&format!("Right{row}B"), 0.74, y, 0.18, 0.018));
        }
        let pt = build(runs);

        // Anchor on Left0A, drag down into the gutter (x = 0.50, not yet touching Right column at 0.56).
        let anchor = pt
            .resolve_caret(NormPoint { x: 0.10, y: 0.148 }, None, None)
            .unwrap();
        let focus_gutter = pt
            .resolve_caret(
                NormPoint { x: 0.50, y: 0.208 },
                Some(anchor.block_id),
                Some(anchor.line_id),
            )
            .unwrap();
        assert_eq!(focus_gutter.block_id, anchor.block_id);
        let text = pt
            .selected_text_range(anchor.run_index, focus_gutter.run_index)
            .unwrap();
        assert!(text.contains("Left0A") && text.contains("Left2B"));
        assert!(!text.contains("Right"));
    }

    #[test]
    fn diagonal_watermark_is_excluded_from_body_selection() {
        let mut runs = vec![
            run("First line", 0.10, 0.20, 0.30, 0.018),
            run("Second line", 0.10, 0.24, 0.30, 0.018),
            run("Third line", 0.10, 0.28, 0.30, 0.018),
        ];
        runs.push(RawRun {
            text: "CONFIDENTIAL".to_string(),
            rect: NormRect {
                x: 0.08,
                y: 0.15,
                w: 0.60,
                h: 0.50,
            },
            angle: 45.0,
            explicit_space_before: false,
            rtl: false,
        });
        let pt = build(runs);
        let sel = pt
            .select(
                NormPoint { x: 0.11, y: 0.205 },
                NormPoint { x: 0.35, y: 0.285 },
            )
            .unwrap();
        assert!(!sel.quote.contains("CONFIDENTIAL"));
        assert!(sel.quote.contains("First line") && sel.quote.contains("Third line"));
    }

    #[test]
    fn silhouette_merges_two_lines_into_single_contour() {
        let rects = vec![
            NormRect {
                x: 0.10,
                y: 0.10,
                w: 0.40,
                h: 0.02,
            },
            NormRect {
                x: 0.10,
                y: 0.125,
                w: 0.28,
                h: 0.02,
            },
        ];
        let contours = build_highlight_silhouette(&rects, 612.0, 792.0, Some(15.84), &[]);
        assert_eq!(contours.len(), 1);
        assert!(contours[0].is_outer);
        // L-shaped two-line union has 6 corners.
        assert_eq!(contours[0].corners.len(), 6);
    }

    #[test]
    fn vector_ink_hugs_adjacent_math_bracket_without_covering_obstacle() {
        let runs = vec![
            run("x", 0.25, 0.20, 0.02, 0.02),
            run("outside", 0.10, 0.20, 0.08, 0.02),
        ];
        // Stretched left bracket just to the left of `x`, far from `outside`.
        let ink = vec![NormRect {
            x: 0.232,
            y: 0.195,
            w: 0.008,
            h: 0.03,
        }];
        let pt = build_with_ink(runs, ink, false);
        let c = pt
            .resolve_caret(NormPoint { x: 0.26, y: 0.21 }, None, None)
            .unwrap();
        let (sel, _) = pt
            .select_range_with_obstacles(c.run_index, c.run_index, 612.0, 792.0)
            .unwrap();
        assert_eq!(sel.rects.len(), 1);
        assert!(sel.rects[0].x < 0.235, "expected rect to hug bracket on left: {:?}", sel.rects[0]);
        assert!(sel.rects[0].x > 0.18, "must not touch unselected obstacle");
    }

    #[test]
    fn select_spans_runs_into_a_quote() {
        let pt = sample();
        let sel = pt
            .select(
                NormPoint { x: 0.12, y: 0.11 },
                NormPoint { x: 0.27, y: 0.11 },
            )
            .unwrap();
        assert_eq!(sel.quote, "Hello World");
        assert_eq!(sel.occurrence, 0);
        assert_eq!(sel.rects.len(), 1);
    }

    #[test]
    fn select_occurrence_counts_earlier_matches() {
        let pt = build(vec![
            run("cat", 0.1, 0.1, 0.06, 0.02),
            run("cat", 0.1, 0.2, 0.06, 0.02),
        ]);
        let sel = pt
            .select(NormPoint { x: 0.12, y: 0.2 }, NormPoint { x: 0.14, y: 0.2 })
            .unwrap();
        assert_eq!(sel.quote, "cat");
        assert_eq!(sel.occurrence, 1);
    }

    #[test]
    fn find_matches_returns_all_occurrences_in_reading_order() {
        let pt = build(vec![
            run("foo", 0.1, 0.1, 0.06, 0.02),
            run("bar", 0.2, 0.1, 0.06, 0.02),
            run("foo", 0.1, 0.2, 0.06, 0.02),
        ]);
        let matches = pt.find_matches("foo");
        assert_eq!(matches.len(), 2);
        assert!(matches[0][0].y < matches[1][0].y);
    }

    #[test]
    fn subtract_selection_trims_splits_and_clears_highlights() {
        let pt = build(vec![
            run("Alpha", 0.10, 0.10, 0.10, 0.02),
            run("Beta", 0.22, 0.10, 0.10, 0.02),
            run("Gamma", 0.34, 0.10, 0.10, 0.02),
        ]);
        let target_rects = vec![NormRect {
            x: 0.10,
            y: 0.10,
            w: 0.34,
            h: 0.02,
        }];
        let split = pt
            .subtract_selection(
                "Alpha Beta Gamma",
                0,
                &target_rects,
                &[NormRect {
                    x: 0.21,
                    y: 0.095,
                    w: 0.12,
                    h: 0.03,
                }],
            )
            .expect("overlapping erase should modify highlight");
        assert_eq!(split.len(), 2);
        assert_eq!(split[0].quote, "Alpha");
        assert_eq!(split[1].quote, "Gamma");

        let trimmed = pt
            .subtract_selection(
                "Alpha Beta Gamma",
                0,
                &target_rects,
                &[NormRect {
                    x: 0.33,
                    y: 0.095,
                    w: 0.12,
                    h: 0.03,
                }],
            )
            .expect("trailing erase should trim highlight");
        assert_eq!(trimmed.len(), 1);
        assert_eq!(trimmed[0].quote, "Alpha Beta");

        let cleared = pt
            .subtract_selection(
                "Alpha Beta Gamma",
                0,
                &target_rects,
                &[NormRect {
                    x: 0.09,
                    y: 0.095,
                    w: 0.36,
                    h: 0.03,
                }],
            )
            .expect("full erase should clear highlight");
        assert!(cleared.is_empty());

        assert!(
            pt.subtract_selection(
                "Alpha Beta Gamma",
                0,
                &target_rects,
                &[NormRect {
                    x: 0.10,
                    y: 0.30,
                    w: 0.10,
                    h: 0.02,
                }],
            )
            .is_none()
        );
    }
}
