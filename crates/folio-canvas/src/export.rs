//! Whole-canvas and selection export to SVG, PNG (via `resvg`), and PDF (via `krilla`).

use base64::Engine as _;
use roughr::core::OpSetType;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::render::rough::{WorldGeom, world_geometry};
use crate::render::{CanvasFontConfig, HANDWRITTEN_CJK_FONT, HANDWRITTEN_FONT, SYSTEM_FONT};
use crate::scene::{
    Element, ElementId, ElementKind, LINE_HEIGHT, Scene, StrokeStyle, TextAlign,
};

const EXPORT_PAD: f64 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Svg,
    Png,
    Pdf,
}

impl ExportFormat {
    pub fn ext(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Png => "png",
            Self::Pdf => "pdf",
        }
    }
}

/// Pre-resolved sticky card payload passed from the host into Canvas SVG/PNG/PDF export.
#[derive(Clone, Debug)]
pub struct StickyCardExport {
    pub badge: String,
    pub bg: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub lines: Vec<String>,
    pub topics: Vec<String>,
    pub use_handwritten: bool,
}

pub struct ExportOptions<'a> {
    pub canvas_dir: &'a Path,
    pub default_bg: u32,
    pub dark_mode: bool,
    pub selected: &'a [ElementId],
    pub font_cfg: &'a CanvasFontConfig,
    pub sticky_cards: Option<&'a HashMap<String, StickyCardExport>>,
}

/// Collect elements to export: selected elements (plus their bound labels) or the whole scene.
pub fn collect_export_elements<'a>(scene: &'a Scene, selected: &[ElementId]) -> Vec<&'a Element> {
    if selected.is_empty() {
        return scene.elements.iter().map(AsRef::as_ref).collect();
    }
    let mut keep: HashSet<ElementId> = selected.iter().copied().collect();
    for el in &scene.elements {
        if let Some(cid) = el.container_id() {
            if keep.contains(&cid) {
                keep.insert(el.id);
            } else if keep.contains(&el.id) {
                keep.insert(cid);
            }
        }
    }
    scene
        .elements
        .iter()
        .filter(|el| keep.contains(&el.id))
        .map(AsRef::as_ref)
        .collect()
}

pub fn render_svg(
    scene: &Scene,
    background: Option<u32>,
    opts: &ExportOptions<'_>,
) -> Result<String, String> {
    let elements = collect_export_elements(scene, opts.selected);
    if elements.is_empty() {
        return Err("画布中没有可导出的内容。".to_owned());
    }

    let mut bounds = elements[0].bounds;
    for el in elements.iter().skip(1) {
        bounds = bounds.union(&el.bounds);
    }
    let min_x = bounds.x - EXPORT_PAD;
    let min_y = bounds.y - EXPORT_PAD;
    let width = (bounds.w + EXPORT_PAD * 2.0).max(64.0);
    let height = (bounds.h + EXPORT_PAD * 2.0).max(64.0);
    let bg_color = background.unwrap_or(opts.default_bg);

    let mut body = String::new();
    let _ = writeln!(
        body,
        r#"  <rect x="{min_x:.2}" y="{min_y:.2}" width="{width:.2}" height="{height:.2}" fill="{}"/>"#,
        hex_color(bg_color)
    );

    for el in elements {
        let stroke = el.effective_stroke(opts.dark_mode, background);
        let group = (el.is_card() || matches!(el.kind, ElementKind::Image { .. }))
            && el.style.opacity < 1.0;
        if group {
            let _ = writeln!(body, r#"<g opacity="{:.3}">"#, el.style.opacity.clamp(0.0, 1.0));
        }
        match &el.kind {
            ElementKind::Image { asset } => {
                let uri = load_image_data_uri(opts.canvas_dir, asset)?;
                let b = &el.bounds;
                let _ = writeln!(
                    body,
                    r#"  <image x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" href="{}" preserveAspectRatio="none"/>"#,
                    b.x, b.y, b.w, b.h, uri
                );
            }
            ElementKind::NoteCard { anchor, note, .. } => {
                let target_key = anchor.target_path().replace('\\', "/");
                if let Some(sticky) = opts
                    .sticky_cards
                    .and_then(|map| map.get(&target_key).or_else(|| map.get(anchor.target_path())))
                {
                    write_sticky_card_svg(&mut body, el, sticky, opts.font_cfg);
                } else {
                    write_note_card_svg(
                        &mut body,
                        el,
                        anchor,
                        note.as_deref(),
                        opts.dark_mode,
                        opts.font_cfg,
                    );
                }
            }
            ElementKind::LinkCard { url, title, note } => {
                write_link_card_svg(
                    &mut body,
                    el,
                    url,
                    title.as_deref(),
                    note.as_deref(),
                    opts.dark_mode,
                    opts.font_cfg,
                );
            }
            ElementKind::Text {
                text,
                font_size,
                font_family,
                text_align,
                ..
            } => {
                write_text_svg(
                    &mut body,
                    el,
                    text,
                    *font_size,
                    font_family,
                    *text_align,
                    opts.font_cfg,
                    stroke,
                );
            }
            _ => {
                write_vector_svg(&mut body, el, stroke);
            }
        }
        if group {
            body.push_str("</g>\n");
        }
    }

    let mut svg = String::with_capacity(body.len() + 256);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width:.2}" height="{height:.2}" viewBox="{min_x:.2} {min_y:.2} {width:.2} {height:.2}">"#
    );
    svg.push_str(&body);
    svg.push_str("</svg>\n");
    Ok(svg)
}

pub fn export_to_file(
    scene: &Scene,
    background: Option<u32>,
    opts: &ExportOptions<'_>,
    format: ExportFormat,
    output_path: &Path,
    usvg_options: &usvg::Options<'_>,
) -> Result<(), String> {
    let svg = render_svg(scene, background, opts)?;
    match format {
        ExportFormat::Svg => fs::write(output_path, svg).map_err(|e| e.to_string()),
        ExportFormat::Png => {
            let png = svg_to_png(&svg, usvg_options)?;
            fs::write(output_path, png).map_err(|e| e.to_string())
        }
        ExportFormat::Pdf => {
            let pdf = svg_to_pdf(&svg, usvg_options)?;
            fs::write(output_path, pdf).map_err(|e| e.to_string())
        }
    }
}

pub fn svg_to_png(svg: &str, usvg_options: &usvg::Options<'_>) -> Result<Vec<u8>, String> {
    let tree = usvg::Tree::from_str(svg, usvg_options).map_err(|e| format!("SVG parse: {e}"))?;
    let pixmap = folio_svg::rasterize_pixmap(&tree, 2.0, 4096.0)
        .ok_or_else(|| "Pixmap allocation failed".to_owned())?;
    pixmap.encode_png().map_err(|e| format!("PNG encode: {e}"))
}

pub fn svg_to_pdf(svg: &str, usvg_options: &usvg::Options<'_>) -> Result<Vec<u8>, String> {
    let tree = usvg::Tree::from_str(svg, usvg_options).map_err(|e| format!("SVG parse: {e}"))?;
    let size = tree.size();
    let page_w = size.width().max(1.0);
    let page_h = size.height().max(1.0);
    let mut doc = krilla::Document::new();
    let krilla_size = krilla::geom::Size::from_wh(page_w, page_h)
        .ok_or_else(|| "Invalid PDF page size".to_owned())?;
    let settings = krilla::page::PageSettings::new(krilla_size);
    let mut page = doc.start_page_with(settings);
    let mut surface = page.surface();
    krilla_svg::SurfaceExt::draw_svg(
        &mut surface,
        &tree,
        krilla_size,
        krilla_svg::SvgSettings::default(),
    );
    surface.finish();
    page.finish();
    doc.finish().map_err(|e| format!("PDF finish: {e:?}"))
}

fn write_vector_svg(body: &mut String, el: &Element, stroke: u32) {
    let geom = world_geometry(el);
    let _ = writeln!(body, r#"<g transform="translate({} {})">"#, el.bounds.x, el.bounds.y);
    write_local_geometry(body, el, stroke, &geom);
    body.push_str("</g>\n");
}

fn write_local_geometry(body: &mut String, el: &Element, stroke: u32, geom: &WorldGeom) {
    let style = &el.style;
    let opacity = style.opacity.clamp(0.0, 1.0);
    let stroke_hex = hex_color(stroke);
    let stroke_visible = !style.stroke_none;

    match geom {
        WorldGeom::Empty => {}
        WorldGeom::Rough(sets) => {
            for set in sets {
                match set.op_set_type {
                    OpSetType::FillPath => {
                        let d = bez_to_svg_d(&set.ops);
                        if d.is_empty() {
                            continue;
                        }
                        let fill_attr = style
                            .background
                            .map(hex_color)
                            .unwrap_or_else(|| stroke_hex.clone());
                        let _ = writeln!(
                            body,
                            r#"  <path d="{d}" fill="{fill_attr}" fill-opacity="{opacity:.3}" fill-rule="nonzero" stroke="none"/>"#
                        );
                    }
                    OpSetType::FillSketch => {
                        let d = bez_to_svg_d(&set.ops);
                        if d.is_empty() {
                            continue;
                        }
                        let color_hex = style
                            .background
                            .map(hex_color)
                            .unwrap_or_else(|| stroke_hex.clone());
                        let w = set
                            .paint
                            .as_ref()
                            .and_then(|p| p.width)
                            .unwrap_or(style.stroke_width * 0.5)
                            .max(0.5);
                        let _ = writeln!(
                            body,
                            r#"  <path d="{d}" fill="none" stroke="{color_hex}" stroke-opacity="{opacity:.3}" stroke-width="{w:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#
                        );
                    }
                    OpSetType::Path => {
                        if !stroke_visible {
                            continue;
                        }
                        let d = bez_to_svg_d(&set.ops);
                        if d.is_empty() {
                            continue;
                        }
                        let w = set
                            .paint
                            .as_ref()
                            .and_then(|p| p.width)
                            .unwrap_or(style.stroke_width)
                            .max(0.5);
                        let dash_attr = match style.stroke_style {
                            StrokeStyle::Solid => String::new(),
                            StrokeStyle::Dashed => r#" stroke-dasharray="12 8""#.to_owned(),
                            StrokeStyle::Dotted => {
                                let dot = style.stroke_width.max(1.5);
                                let gap = (style.stroke_width * 2.5).max(5.0);
                                format!(r#" stroke-dasharray="{dot:.2} {gap:.2}""#)
                            }
                        };
                        let _ = writeln!(
                            body,
                            r#"  <path d="{d}" fill="none" stroke="{stroke_hex}" stroke-opacity="{opacity:.3}" stroke-width="{w:.2}" stroke-linecap="round" stroke-linejoin="round"{dash_attr}/>"#
                        );
                    }
                }
            }
        }
        WorldGeom::Sampled(passes) => {
            if !stroke_visible {
                return;
            }
            for pass in passes.runs(style) {
                let opacity = pass.paint.as_ref().and_then(|p| p.color).map_or(opacity, |c| c.a);
                if pass.points.len() < 2 {
                    continue;
                }
                let mut d = String::new();
                for (i, p) in pass.points.iter().enumerate() {
                    let cmd = if i == 0 { 'M' } else { 'L' };
                    let _ = write!(d, "{cmd}{:.2} {:.2} ", p.x, p.y);
                }
                let w = pass
                    .paint
                    .as_ref()
                    .and_then(|p| p.width)
                    .unwrap_or(style.stroke_width)
                    .max(0.5);
                let _ = writeln!(
                    body,
                    r#"  <path d="{}" fill="none" stroke="{stroke_hex}" stroke-opacity="{opacity:.3}" stroke-width="{w:.2}" stroke-linecap="round" stroke-linejoin="round"/>"#,
                    d.trim_end()
                );
            }
        }
        WorldGeom::Outline(pts) => {
            if pts.len() < 3 || !stroke_visible {
                return;
            }
            let mut d = String::new();
            for (i, p) in pts.iter().enumerate() {
                let cmd = if i == 0 { 'M' } else { 'L' };
                let _ = write!(d, "{cmd}{:.2} {:.2} ", p.x, p.y);
            }
            d.push('Z');
            let _ = writeln!(
                body,
                r#"  <path d="{d}" fill="{stroke_hex}" fill-opacity="{opacity:.3}" fill-rule="nonzero" stroke="none"/>"#
            );
        }
    }
}

fn write_text_svg(
    body: &mut String,
    el: &Element,
    text: &str,
    font_size: f64,
    font_family: &str,
    text_align: TextAlign,
    font_cfg: &CanvasFontConfig,
    color: u32,
) {
    let fill_hex = hex_color(color);
    let opacity = el.style.opacity.clamp(0.0, 1.0);
    let family_attr = svg_font_family(font_family, font_cfg);
    let line_h = font_size * LINE_HEIGHT;
    let (anchor, x) = match text_align {
        TextAlign::Left => ("start", el.bounds.x),
        TextAlign::Center => ("middle", el.bounds.x + el.bounds.w * 0.5),
        TextAlign::Right => ("end", el.bounds.right()),
    };
    for (idx, line) in text.split('\n').enumerate() {
        let y = el.bounds.y + (idx as f64 + 0.82) * line_h;
        let _ = writeln!(
            body,
            r#"  <text x="{x:.2}" y="{y:.2}" fill="{fill_hex}" fill-opacity="{opacity:.3}" font-family="{}" font-size="{font_size:.2}px" text-anchor="{anchor}">{}</text>"#,
            escape_xml(&family_attr),
            escape_xml(line)
        );
    }
}

fn write_sticky_card_svg(
    body: &mut String,
    el: &Element,
    card: &StickyCardExport,
    font_cfg: &CanvasFontConfig,
) {
    let b = &el.bounds;
    let card_bg = hex_color(card.bg);
    let border = hex_color(card.border);
    let text_color = hex_color(card.text);
    let muted_color = hex_color(card.muted);
    let ui_font = escape_xml(&svg_font_family(SYSTEM_FONT, font_cfg));
    let body_font = escape_xml(&svg_font_family(
        if card.use_handwritten {
            HANDWRITTEN_FONT
        } else {
            SYSTEM_FONT
        },
        font_cfg,
    ));

    let _ = writeln!(
        body,
        r#"  <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="8" ry="8" fill="{card_bg}" stroke="{border}" stroke-width="1"/>"#,
        b.x, b.y, b.w, b.h
    );

    let mut y = b.y + 22.0;
    let _ = writeln!(
        body,
        r#"  <text x="{:.2}" y="{y:.2}" fill="{muted_color}" font-family="{ui_font}" font-size="11.5px">{}</text>"#,
        b.x + 14.0,
        escape_xml(&card.badge)
    );
    y += 8.0;

    let max_chars = ((b.w - 28.0) / 8.5).max(10.0) as usize;
    let topic_reserve = if card.topics.is_empty() { 12.0 } else { 30.0 };
    for raw_line in &card.lines {
        for wrapped in wrap_simple(raw_line, max_chars) {
            y += 20.0;
            if y > b.bottom() - topic_reserve {
                break;
            }
            let _ = writeln!(
                body,
                r#"  <text x="{:.2}" y="{y:.2}" fill="{text_color}" font-family="{body_font}" font-size="13.5px">{}</text>"#,
                b.x + 14.0,
                escape_xml(&wrapped)
            );
        }
        if y > b.bottom() - topic_reserve {
            break;
        }
    }

    if !card.topics.is_empty() && b.h >= 100.0 {
        let footer = card
            .topics
            .iter()
            .take(4)
            .map(|t| format!("#{t}"))
            .collect::<Vec<_>>()
            .join(" ");
        let _ = writeln!(
            body,
            r#"  <text x="{:.2}" y="{:.2}" fill="{muted_color}" font-family="{ui_font}" font-size="11px">{}</text>"#,
            b.x + 14.0,
            b.bottom() - 12.0,
            escape_xml(&footer)
        );
    }
}

fn write_note_card_svg(
    body: &mut String,
    el: &Element,
    anchor: &crate::anchor::KnowledgeAnchor,
    note: Option<&str>,
    dark_mode: bool,
    font_cfg: &CanvasFontConfig,
) {
    let b = &el.bounds;
    let card_bg = el
        .style
        .background
        .map(hex_color)
        .unwrap_or_else(|| if dark_mode { "#262523".into() } else { "#ffffff".into() });
    let border = if dark_mode { "#3d3b37" } else { "#dcdad5" };
    let text_color = if dark_mode { "#eceae6" } else { "#1e1e1e" };
    let muted_color = if dark_mode { "#a09d96" } else { "#6b7280" };
    let accent = if dark_mode { "#5b93e6" } else { "#1a5fd7" };
    let ui_font = escape_xml(&svg_font_family(SYSTEM_FONT, font_cfg));

    let _ = writeln!(
        body,
        r#"  <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="10" ry="10" fill="{card_bg}" stroke="{border}" stroke-width="1"/>"#,
        b.x, b.y, b.w, b.h
    );

    let file_name = Path::new(anchor.target_path())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(anchor.target_path());
    let badge = format!("{} · {file_name}", anchor.kind_label().to_uppercase());
    let mut y = b.y + 22.0;
    let _ = writeln!(
        body,
        r#"  <text x="{:.2}" y="{y:.2}" fill="{accent}" font-family="{ui_font}" font-size="11px" font-weight="600">{}</text>"#,
        b.x + 14.0,
        escape_xml(&badge)
    );
    y += 10.0;
    let max_chars = ((b.w - 28.0) / 8.0).max(10.0) as usize;
    if let Some(n) = note.map(str::trim).filter(|s| !s.is_empty()) {
        for line in wrap_simple(n, max_chars).into_iter().take(3) {
            y += 18.0;
            if y > b.bottom() - 10.0 {
                break;
            }
            let _ = writeln!(
                body,
                r#"  <text x="{:.2}" y="{y:.2}" fill="{text_color}" font-family="{ui_font}" font-size="13px" font-weight="600">{}</text>"#,
                b.x + 14.0,
                escape_xml(&line)
            );
        }
        y += 6.0;
    }
    if let Some(excerpt) = anchor.excerpt_text() {
        for line in wrap_simple(excerpt, max_chars) {
            y += 18.0;
            if y > b.bottom() - 10.0 {
                break;
            }
            let _ = writeln!(
                body,
                r#"  <text x="{:.2}" y="{y:.2}" fill="{muted_color}" font-family="{ui_font}" font-size="12.5px">{}</text>"#,
                b.x + 14.0,
                escape_xml(&line)
            );
        }
    }
}

fn write_link_card_svg(
    body: &mut String,
    el: &Element,
    url: &str,
    title: Option<&str>,
    note: Option<&str>,
    dark_mode: bool,
    font_cfg: &CanvasFontConfig,
) {
    let b = &el.bounds;
    let card_bg = el
        .style
        .background
        .map(hex_color)
        .unwrap_or_else(|| if dark_mode { "#262523".into() } else { "#ffffff".into() });
    let border = if dark_mode { "#3d3b37" } else { "#dcdad5" };
    let text_color = if dark_mode { "#eceae6" } else { "#1e1e1e" };
    let muted_color = if dark_mode { "#a09d96" } else { "#6b7280" };
    let accent = if dark_mode { "#5b93e6" } else { "#1a5fd7" };
    let ui_font = escape_xml(&svg_font_family(SYSTEM_FONT, font_cfg));

    let _ = writeln!(
        body,
        r#"  <rect x="{:.2}" y="{:.2}" width="{:.2}" height="{:.2}" rx="10" ry="10" fill="{card_bg}" stroke="{border}" stroke-width="1"/>"#,
        b.x, b.y, b.w, b.h
    );

    let headline = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(url);
    let mut y = b.y + 24.0;
    let _ = writeln!(
        body,
        r#"  <text x="{:.2}" y="{y:.2}" fill="{accent}" font-family="{ui_font}" font-size="11px" font-weight="600">LINK</text>"#,
        b.x + 14.0,
    );
    let max_chars = ((b.w - 28.0) / 8.0).max(10.0) as usize;
    y += 18.0;
    let _ = writeln!(
        body,
        r#"  <text x="{:.2}" y="{y:.2}" fill="{text_color}" font-family="{ui_font}" font-size="13px" font-weight="600">{}</text>"#,
        b.x + 14.0,
        escape_xml(&wrap_simple(headline, max_chars).into_iter().next().unwrap_or_default())
    );
    if title.is_some() {
        y += 17.0;
        if y <= b.bottom() - 10.0 {
            let _ = writeln!(
                body,
                r#"  <text x="{:.2}" y="{y:.2}" fill="{muted_color}" font-family="{ui_font}" font-size="11.5px">{}</text>"#,
                b.x + 14.0,
                escape_xml(&wrap_simple(url, max_chars).into_iter().next().unwrap_or_default())
            );
        }
    }
    if let Some(n) = note.map(str::trim).filter(|s| !s.is_empty()) {
        for line in wrap_simple(n, max_chars) {
            y += 18.0;
            if y > b.bottom() - 10.0 {
                break;
            }
            let _ = writeln!(
                body,
                r#"  <text x="{:.2}" y="{y:.2}" fill="{muted_color}" font-family="{ui_font}" font-size="12.5px">{}</text>"#,
                b.x + 14.0,
                escape_xml(&line)
            );
        }
    }
}

fn wrap_simple(text: &str, max_units: usize) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let mut cur = String::new();
        let mut units = 0usize;
        for ch in raw.chars() {
            let w = if ch.is_ascii() { 1 } else { 2 };
            if units + w > max_units && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                units = 0;
            }
            cur.push(ch);
            units += w;
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

fn svg_font_family(font_family: &str, font_cfg: &CanvasFontConfig) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if font_family == HANDWRITTEN_FONT {
        let custom = font_cfg.handwritten_font.trim();
        if !custom.is_empty() {
            parts.push(custom);
        }
        if !parts.contains(&HANDWRITTEN_FONT) {
            parts.push(HANDWRITTEN_FONT);
        }
        if !parts.contains(&HANDWRITTEN_CJK_FONT) {
            parts.push(HANDWRITTEN_CJK_FONT);
        }
        if custom.is_empty() {
            parts.push("KaiTi");
        }
        let cjk = font_cfg.cjk_fallback.trim();
        if !cjk.is_empty() && !parts.contains(&cjk) {
            parts.push(cjk);
        }
    } else if font_family == SYSTEM_FONT || font_family.trim().is_empty() {
        let ui = font_cfg.ui_font.trim();
        if !ui.is_empty() && ui != SYSTEM_FONT {
            parts.push(ui);
        }
        let cjk = font_cfg.cjk_fallback.trim();
        if !cjk.is_empty() && !parts.contains(&cjk) {
            parts.push(cjk);
        }
        if !parts.contains(&"Microsoft YaHei") {
            parts.push("Microsoft YaHei");
        }
        if !parts.contains(&"Segoe UI") {
            parts.push("Segoe UI");
        }
    } else {
        parts.push(font_family.trim());
        let cjk = font_cfg.cjk_fallback.trim();
        if !cjk.is_empty() && !parts.contains(&cjk) {
            parts.push(cjk);
        }
        if !parts.contains(&"Microsoft YaHei") {
            parts.push("Microsoft YaHei");
        }
    }
    parts.push("sans-serif");
    parts.join(", ")
}

fn bez_to_svg_d(bez: &kurbo::BezPath) -> String {
    let mut d = String::new();
    for el in bez.elements() {
        match *el {
            kurbo::PathEl::MoveTo(p) => {
                let _ = write!(d, "M{:.2} {:.2} ", p.x, p.y);
            }
            kurbo::PathEl::LineTo(p) => {
                let _ = write!(d, "L{:.2} {:.2} ", p.x, p.y);
            }
            kurbo::PathEl::QuadTo(c, p) => {
                let _ = write!(d, "Q{:.2} {:.2} {:.2} {:.2} ", c.x, c.y, p.x, p.y);
            }
            kurbo::PathEl::CurveTo(c1, c2, p) => {
                let _ = write!(
                    d,
                    "C{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} ",
                    c1.x, c1.y, c2.x, c2.y, p.x, p.y
                );
            }
            kurbo::PathEl::ClosePath => d.push_str("Z "),
        }
    }
    d.trim_end().to_owned()
}

fn hex_color(rgb: u32) -> String {
    format!("#{:06x}", rgb & 0x00ff_ffff)
}

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn load_image_data_uri(canvas_dir: &Path, rel_or_abs: &str) -> Result<String, String> {
    let path = canvas_dir.join(rel_or_abs);
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        _ => return Err(format!("不支持的画布图片格式：{}", path.display())),
    };
    let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{b64}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anchor::KnowledgeAnchor;
    use crate::scene::{CornerStyle, ElementStyle, FillStyle, WBounds, WPoint};

    #[test]
    fn exports_svg_png_and_pdf_for_shapes_and_cards() {
        let mut scene = Scene::new();
        scene.add(Element::new(
            ElementKind::Rectangle,
            WBounds::new(10.0, 20.0, 140.0, 80.0),
            ElementStyle {
                background: Some(0xa5d8ff),
                fill_style: FillStyle::CrossHatch,
                corner_style: CornerStyle::Rounded,
                stroke_style: StrokeStyle::Dotted,
                ..Default::default()
            },
        ));
        scene.add(Element::new_note_card(
            WPoint::new(200.0, 20.0),
            KnowledgeAnchor::MarkdownQuote {
                path: "notes/demo.md".into(),
                quote: "Folio boundless export check".into(),
                occurrence: 0,
                heading_path: vec![],
                line_hint: Some(1),
            },
            Some("Note".into()),
            ElementStyle::default(),
        ));
        scene.add(Element::new_link_card(
            WPoint::new(200.0, 160.0),
            "https://github.com/tsingliuwin/boundless".into(),
            Some("Boundless Repo".into()),
            Some("Reference whiteboard".into()),
            ElementStyle::default(),
        ));
        let font_cfg = CanvasFontConfig {
            ui_font: "Segoe UI".into(),
            cjk_fallback: "Microsoft YaHei".into(),
            handwritten_font: String::new(),
        };
        assert!(svg_font_family(HANDWRITTEN_FONT, &font_cfg).starts_with("Excalifont, Xiaolai"));
        let custom_cfg = CanvasFontConfig {
            handwritten_font: "LXGW WenKai".into(),
            ..font_cfg.clone()
        };
        assert!(svg_font_family(HANDWRITTEN_FONT, &custom_cfg).starts_with("LXGW WenKai, Excalifont"));
        let mut sticky_cards = HashMap::new();
        sticky_cards.insert(
            "Cards/idea.card.md".to_owned(),
            StickyCardExport {
                badge: "随想".to_owned(),
                bg: 0xF7F0DB,
                border: 0xEAE0C0,
                text: 0x2D271B,
                muted: 0x81755A,
                lines: vec!["优先复用成熟的 Agent Loop。".to_owned()],
                topics: vec!["Agent".to_owned(), "架构".to_owned()],
                use_handwritten: true,
            },
        );
        scene.add(Element::new_note_card(
            WPoint::new(200.0, 290.0),
            KnowledgeAnchor::MarkdownFile {
                path: "Cards/idea.card.md".into(),
            },
            None,
            ElementStyle::default(),
        ));
        let opts = ExportOptions {
            canvas_dir: Path::new("."),
            default_bg: 0xf7f7f5,
            dark_mode: false,
            selected: &[],
            font_cfg: &font_cfg,
            sticky_cards: Some(&sticky_cards),
        };
        let svg = render_svg(&scene, None, &opts).unwrap();
        assert!(svg.contains("<svg "));
        assert!(svg.contains("stroke-dasharray"));
        assert!(svg.contains("demo.md"));
        assert!(svg.contains("Boundless Repo"));
        assert!(svg.contains("#f7f0db"));
        assert!(svg.contains("优先复用成熟的 Agent Loop。"));
        assert!(svg.contains("#Agent #架构"));

        let usvg_opts = usvg::Options::default();
        let png = svg_to_png(&svg, &usvg_opts).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let pdf = svg_to_pdf(&svg, &usvg_opts).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));

        let dark = render_svg(&scene, None, &ExportOptions { dark_mode: true, ..opts }).unwrap();
        assert!(dark.contains(r##"stroke="#eceae6""##));
        scene.add(Element::new(
            ElementKind::Image { asset: "missing.png".into() },
            WBounds::new(0.0, 0.0, 20.0, 20.0),
            ElementStyle::default(),
        ));
        let error = render_svg(&scene, None, &ExportOptions {
            canvas_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml").as_path(),
            ..opts
        }).unwrap_err();
        assert!(error.contains("missing.png"));
    }
}
