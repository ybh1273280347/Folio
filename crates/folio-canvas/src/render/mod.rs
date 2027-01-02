//! Painting helpers: dot grid, text shaping with Xiaolai CJK fallback, resize/vertex handle geometry.

pub mod cache;
pub mod rough;

use gpui::{
    Bounds, Font, Hsla, PathBuilder, Pixels, Point, ShapedLine, Size, TextRun, Window, point,
    px,
};

use crate::camera::Camera;
use crate::scene::{LINE_HEIGHT, WBounds, WPoint};

/// Embedded Latin hand-drawn font family name.
pub const HANDWRITTEN_FONT: &str = "Excalifont";
/// Embedded CJK hand-drawn font family name (fallback for Excalifont).
pub const HANDWRITTEN_CJK_FONT: &str = "Xiaolai";
/// Logical sentinel meaning "use the host application's configured UI font + CJK fallback".
pub const SYSTEM_FONT: &str = ".SystemUIFont";

/// Host-supplied typography configuration (read from Folio's `AppSettings`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanvasFontConfig {
    pub ui_font: String,
    pub cjk_fallback: String,
    /// Custom hand-drawn font family. Empty uses the bundled Excalifont + Xiaolai pair.
    pub handwritten_font: String,
}

impl Default for CanvasFontConfig {
    fn default() -> Self {
        Self {
            ui_font: "Segoe UI".to_string(),
            cjk_fallback: String::new(),
            handwritten_font: String::new(),
        }
    }
}

/// Resolve a font alias to a concrete font family name.
pub fn resolve_font_family(alias: &str) -> String {
    match alias.trim().to_ascii_lowercase().as_str() {
        "kai" | "楷体" | "kaishu" | "楷" => "KaiTi".to_string(),
        "hei" | "黑体" | "simhei" | "bold" => "SimHei".to_string(),
        "song" | "宋体" | "simsun" | "serif" => "SimSun".to_string(),
        "handwritten" | "hand" | "excalifont" => HANDWRITTEN_FONT.to_string(),
        "system" | "ui" | "default" | "sans" => SYSTEM_FONT.to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => SYSTEM_FONT.to_string(),
    }
}

pub fn canvas_font_with(family: &str, font_cfg: &CanvasFontConfig) -> Font {
    if family == HANDWRITTEN_FONT {
        let custom = font_cfg.handwritten_font.trim();
        let (primary, mut fallbacks) = if custom.is_empty() {
            (
                HANDWRITTEN_FONT.to_string(),
                vec![HANDWRITTEN_CJK_FONT.to_string(), "KaiTi".to_string()],
            )
        } else {
            (
                custom.to_string(),
                vec![
                    HANDWRITTEN_FONT.to_string(),
                    HANDWRITTEN_CJK_FONT.to_string(),
                ],
            )
        };
        if !font_cfg.cjk_fallback.trim().is_empty() {
            fallbacks.push(font_cfg.cjk_fallback.trim().to_string());
        } else {
            fallbacks.push("Microsoft YaHei".to_string());
        }
        let mut f = gpui::font(primary);
        f.fallbacks = Some(gpui::FontFallbacks::from_fonts(fallbacks));
        return f;
    }

    let primary = if family == SYSTEM_FONT || family.trim().is_empty() {
        let configured = font_cfg.ui_font.trim();
        if configured.is_empty() {
            SYSTEM_FONT
        } else {
            configured
        }
    } else {
        family.trim()
    };

    let mut f = gpui::font(primary.to_string());
    let cjk = font_cfg.cjk_fallback.trim();
    if !cjk.is_empty() {
        f.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![cjk.to_string()]));
    } else {
        f.fallbacks = None;
    }
    f
}

pub const GRID_SPACING: f64 = 20.0;

/// One logical-pixel path per row, retained for the current viewport only.
#[derive(Default)]
pub struct DotGrid {
    rows: std::cell::RefCell<Option<(Camera, Bounds<Pixels>, Vec<gpui::Path>)>>,
}

impl DotGrid {
    pub fn paths(&self, camera: &Camera, viewport: Bounds<Pixels>, color: Hsla) -> Vec<rough::ReadyPath> {
        let mut rows = self.rows.borrow_mut();
        if rows.as_ref().is_none_or(|(cam, bounds, _)| cam != camera || *bounds != viewport) {
            *rows = Some((*camera, viewport, dot_grid(camera, viewport)));
        }
        rows.as_ref().unwrap().2.iter().map(|path| rough::ReadyPath {
            path: path.clone(), color: color.into(),
        }).collect()
    }
}

fn dot_grid(camera: &Camera, viewport: Bounds<Pixels>) -> Vec<gpui::Path> {
    let mut spacing = GRID_SPACING;
    while spacing * camera.zoom < 14.0 {
        spacing *= 2.0;
    }
    while spacing * camera.zoom > 56.0 {
        spacing /= 2.0;
    }

    let r = px(1.);
    let origin = viewport.origin;
    // Step in viewport pixels. At large world coordinates adding spacing can round to zero.
    let step = spacing * camera.zoom;
    let start_x = -camera.x.rem_euclid(spacing) * camera.zoom;
    let start_y = -camera.y.rem_euclid(spacing) * camera.zoom;
    let mut rows = Vec::new();
    let mut wy = start_y;
    while wy <= f64::from(viewport.size.height) {
        let mut wx = start_x;
        let mut row = PathBuilder::fill();
        while wx <= f64::from(viewport.size.width) {
            let s = point(origin.x + px(wx as f32), origin.y + px(wy as f32));
            row.move_to(point(s.x-r, s.y-r));
            row.line_to(point(s.x+r, s.y-r));
            row.line_to(point(s.x+r, s.y+r));
            row.line_to(point(s.x-r, s.y+r));
            row.close();
            wx += step;
        }
        rows.push(row.build().expect("closed grid squares"));
        wy += step;
    }
    rows
}

/// One shaped line of canvas text.
pub struct ShapedTextLine {
    pub line: ShapedLine,
    pub byte_range: std::ops::Range<usize>,
    pub width: Pixels,
}

#[allow(clippy::too_many_arguments)]
pub fn shape_text(
    text: &str,
    font_size_world: f64,
    camera: &Camera,
    color: Hsla,
    wrap_width_world: Option<f64>,
    font_family: &str,
    font_cfg: &CanvasFontConfig,
    window: &Window,
) -> (Vec<ShapedTextLine>, Pixels) {
    shape_with_breaks(
        text, font_size_world, camera, color, wrap_width_world, font_family, font_cfg,
        window, &Default::default(), 0..usize::MAX,
    )
}

type LineBreaks = std::cell::OnceCell<Vec<std::ops::Range<usize>>>;

fn screen_font_size(camera: &Camera, world: f64) -> Pixels {
    camera.scale(world).max(px(1.0))
}

#[allow(clippy::too_many_arguments)]
fn shape_with_breaks(
    text: &str,
    font_size_world: f64,
    camera: &Camera,
    color: Hsla,
    wrap_width_world: Option<f64>,
    font_family: &str,
    font_cfg: &CanvasFontConfig,
    window: &Window,
    breaks: &LineBreaks,
    rows: std::ops::Range<usize>,
) -> (Vec<ShapedTextLine>, Pixels) {
    let font_size = screen_font_size(camera, font_size_world);
    let line_height = font_size * LINE_HEIGHT as f32;
    let wrap_px = wrap_width_world.map(|w| px(w as f32).max(px(1.0)));
    let font = canvas_font_with(font_family, font_cfg);
    // On Windows DirectWrite, embedded fonts do not participate in system fallback chains,
    // so split CJK runs onto Xiaolai explicitly when the default bundled handwritten pair is active.
    let cjk_font = (font_family == HANDWRITTEN_FONT && font_cfg.handwritten_font.trim().is_empty())
        .then(|| canvas_font_with(HANDWRITTEN_CJK_FONT, font_cfg));
    let text_system = window.text_system();

    let shape_one = |s: &str, font_size| {
        let line_text = if s.is_empty() { " " } else { s };
        let runs = match &cjk_font {
            Some(cjk) => build_script_runs(line_text, &font, cjk, color),
            None => vec![TextRun {
                len: line_text.len(),
                font: font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
        };
        let shaped = text_system.shape_line(line_text.to_string().into(), font_size, &runs, None);
        if s.is_empty() {
            shaped.with_len(0)
        } else {
            shaped
        }
    };

    // Only the world font and width determine line breaks. Shape each visible
    // line at the exact screen size so caret positions follow fractional zoom.
    let ranges = breaks.get_or_init(|| {
        let world_size = px(font_size_world as f32).max(px(1.));
        let mut ranges = Vec::new();
        let mut offset = 0;
        for raw in text.split('\n') {
            for seg in wrap_segment(raw, wrap_px, &|s| shape_one(s, world_size)) {
                ranges.push(offset..offset + seg.len());
                offset += seg.len();
            }
            offset += 1;
        }
        ranges
    });
    let visible = &ranges[rows.start.min(ranges.len())..rows.end.min(ranges.len())];
    let lines = visible.iter().map(|range| {
        let line = shape_one(&text[range.clone()], font_size);
        ShapedTextLine { width: line.width, line, byte_range: range.clone() }
    }).collect();
    (lines, line_height)
}

fn is_cjk_char(c: char) -> bool {
    let u = c as u32;
    (0x1100..=0x11FF).contains(&u)
        || (0x2E80..=0x9FFF).contains(&u)
        || (0xAC00..=0xD7AF).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFE30..=0xFE4F).contains(&u)
        || (0xFF00..=0xFFEF).contains(&u)
        || matches!(u, 0x2014 | 0x2026 | 0x2018..=0x201D)
}

fn build_script_runs(
    line_text: &str,
    base_font: &Font,
    cjk_font: &Font,
    color: Hsla,
) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    let mut last_cjk: Option<bool> = None;
    for c in line_text.chars() {
        let is_cjk = is_cjk_char(c);
        let len = c.len_utf8();
        if let (Some(run), Some(last)) = (runs.last_mut(), last_cjk)
            && last == is_cjk
        {
            run.len += len;
            continue;
        }
        runs.push(TextRun {
            len,
            font: if is_cjk {
                cjk_font.clone()
            } else {
                base_font.clone()
            },
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        last_cjk = Some(is_cjk);
    }
    runs
}

fn wrap_segment<'a>(
    s: &'a str,
    wrap_px: Option<Pixels>,
    shape: &impl Fn(&str) -> ShapedLine,
) -> Vec<&'a str> {
    use unicode_segmentation::UnicodeSegmentation;
    let Some(wrap) = wrap_px else {
        return vec![s];
    };
    if s.is_empty() {
        return vec![s];
    }
    let line = shape(s);
    if line.width <= wrap { return vec![s]; }
    // A ligature or composed grapheme may span multiple scalar values.
    let mut glyphs = line.runs.iter().flat_map(|run| run.glyphs.iter()).peekable();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut start_x = px(0.);
    let mut prev = (0, px(0.));
    let mut last_space = None;
    for (i, cluster) in s.grapheme_indices(true) {
        let end = i + cluster.len();
        while glyphs.peek().is_some_and(|g| g.index < end) { glyphs.next(); }
        let x = match glyphs.peek() {
            Some(g) if g.index == end => g.position.x,
            _ if end == s.len() => line.width,
            _ => continue,
        };
        if x - start_x > wrap && prev.0 > start {
            let (at, origin) = last_space.take().unwrap_or(prev);
            out.push(&s[start..at]);
            start = at;
            start_x = origin;
            if x - start_x > wrap && prev.0 > start {
                out.push(&s[start..prev.0]);
                (start, start_x) = prev;
            }
        }
        prev = (end, x);
        if cluster == " " { last_space = Some(prev); }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

pub fn measure_text(
    text: &str,
    font_size_world: f64,
    wrap_width: Option<f64>,
    min_height: Option<f64>,
    font_family: &str,
    font_cfg: &CanvasFontConfig,
    window: &Window,
) -> (f64, f64) {
    let camera = Camera {
        x: 0.0,
        y: 0.0,
        zoom: 1.0,
    };
    let (lines, line_height) = shape_text(
        text,
        font_size_world,
        &camera,
        gpui::hsla(0., 0., 0., 1.),
        wrap_width,
        font_family,
        font_cfg,
        window,
    );
    let max_width = lines
        .iter()
        .map(|l| f64::from(l.width))
        .fold(0.0f64, f64::max);
    let content_height = lines.len() as f64 * f64::from(line_height);
    let height = min_height.map_or(content_height, |mh| content_height.max(mh));
    (max_width, height)
}

/// The eight resize handles of a selection box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
}

pub const HANDLES: [Handle; 8] = [
    Handle::Nw,
    Handle::N,
    Handle::Ne,
    Handle::E,
    Handle::Se,
    Handle::S,
    Handle::Sw,
    Handle::W,
];

impl Handle {
    pub fn fraction(&self) -> (f64, f64) {
        match self {
            Handle::Nw => (0.0, 0.0),
            Handle::N => (0.5, 0.0),
            Handle::Ne => (1.0, 0.0),
            Handle::E => (1.0, 0.5),
            Handle::Se => (1.0, 1.0),
            Handle::S => (0.5, 1.0),
            Handle::Sw => (0.0, 1.0),
            Handle::W => (0.0, 0.5),
        }
    }

    pub fn resize_bounds(&self, original: WBounds, to: WPoint) -> WBounds {
        let (fx, fy) = self.fraction();
        let anchor = WPoint::new(
            original.x + original.w * (1.0 - fx),
            original.y + original.h * (1.0 - fy),
        );
        let mut b = WBounds::from_corners(anchor, to);
        match self {
            Handle::N | Handle::S => {
                b.x = original.x;
                b.w = original.w;
            }
            Handle::E | Handle::W => {
                b.y = original.y;
                b.h = original.h;
            }
            _ => {}
        }
        b
    }
}

pub fn handle_rects(screen_bounds: Bounds<Pixels>) -> Vec<(Handle, Bounds<Pixels>)> {
    let hs = px(8.0);
    HANDLES
        .iter()
        .map(|h| {
            let (fx, fy) = h.fraction();
            let cx = screen_bounds.origin.x + screen_bounds.size.width * fx as f32;
            let cy = screen_bounds.origin.y + screen_bounds.size.height * fy as f32;
            (
                *h,
                Bounds {
                    origin: point(cx - hs * 0.5, cy - hs * 0.5),
                    size: Size {
                        width: hs,
                        height: hs,
                    },
                },
            )
        })
        .collect()
}

pub fn point_handle_rects(
    screen_points: &[Point<Pixels>],
    curved: bool,
) -> Vec<(crate::tools::PointTarget, Bounds<Pixels>)> {
    let vs = px(8.0);
    let ms = px(6.0);
    let mut out = Vec::with_capacity(screen_points.len() * 2);
    for (i, p) in screen_points.iter().enumerate() {
        out.push((
            crate::tools::PointTarget::Vertex(i),
            Bounds {
                origin: point(p.x - vs * 0.5, p.y - vs * 0.5),
                size: Size {
                    width: vs,
                    height: vs,
                },
            },
        ));
    }
    for seg in 0..screen_points.len().saturating_sub(1) {
        let mid = if curved {
            curve_segment_midpoint(screen_points, seg)
        } else {
            let a = screen_points[seg];
            let b = screen_points[seg + 1];
            point((a.x + b.x) * 0.5, (a.y + b.y) * 0.5)
        };
        out.push((
            crate::tools::PointTarget::Midpoint(seg),
            Bounds {
                origin: point(mid.x - ms * 0.5, mid.y - ms * 0.5),
                size: Size {
                    width: ms,
                    height: ms,
                },
            },
        ));
    }
    out
}

fn curve_segment_midpoint(pts: &[Point<Pixels>], seg: usize) -> Point<Pixels> {
    let last = pts.len() - 1;
    let get = |i: usize| {
        let p = pts[i.min(last)];
        (f32::from(p.x), f32::from(p.y))
    };
    let p0 = get(seg.saturating_sub(1));
    let p1 = get(seg);
    let p2 = get(seg + 1);
    let p3 = get(seg + 2);
    let c1 = (p1.0 + (p2.0 - p0.0) / 6.0, p1.1 + (p2.1 - p0.1) / 6.0);
    let c2 = (p2.0 - (p3.0 - p1.0) / 6.0, p2.1 - (p3.1 - p1.1) / 6.0);
    point(
        px((p1.0 + 3.0 * c1.0 + 3.0 * c2.0 + p2.0) / 8.0),
        px((p1.1 + 3.0 * c1.1 + 3.0 * c2.1 + p2.1) / 8.0),
    )
}
