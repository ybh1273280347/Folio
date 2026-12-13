//! Vector PDF publication consumes GPUI's document paint operations, without a second layout engine.
use crate::build::{BuildResult, BuildStatus};
use crate::export_provenance::{self, DERIVED_PDF_KEYWORD};
use gpui_kit::*;
use krilla::{
    Document,
    geom::{PathBuilder, Rect, Transform},
    metadata::Metadata,
    num::NormalizedF32,
    page::PageSettings,
    paint::Fill,
    text::{Font as PdfFont, GlyphId as PdfGlyphId, KrillaGlyph},
};
use krilla_svg::{SurfaceExt, SvgSettings};
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

const PAGE_WIDTH: f32 = 595.276;
const PAGE_HEIGHT: f32 = 841.89;
/// Blocks taller than this fraction of a page (e.g. long lists, code blocks,
/// tables, callouts) split across pages at glyph/row boundaries instead of
/// leaving large empty gaps at the bottom of the previous page.
const MAX_INDIVISIBLE_BLOCK_RATIO: f32 = 0.35;

pub(crate) struct ExportRequest {
    pub root: PathBuf,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub preview: PathBuf,
    pub cancelled: Arc<AtomicBool>,
    pub complete: Box<dyn FnOnce(io::Result<BuildResult>) + Send>,
    pub started: Instant,
}
pub type FontFaces = HashMap<FontId, (Vec<u8>, u32)>;

pub fn fonts(ops: &[VectorPaint], cx: &App) -> io::Result<FontFaces> {
    let mut faces = HashMap::new();
    for op in ops {
        if let VectorPaint::Glyph { font_id, .. } = op {
            if !faces.contains_key(font_id) {
                faces.insert(
                    *font_id,
                    cx.text_system()
                        .font_data(*font_id)
                        .map_err(io::Error::other)?,
                );
            }
        }
    }
    Ok(faces)
}

pub fn publish(
    request: ExportRequest,
    ops: Vec<VectorPaint>,
    size: Size<Pixels>,
    background: Hsla,
    faces: io::Result<FontFaces>,
) {
    let result = faces.and_then(|faces| write(&request, &ops, size, background, faces));
    (request.complete)(result);
}

fn write(
    request: &ExportRequest,
    ops: &[VectorPaint],
    size: Size<Pixels>,
    background: Hsla,
    faces: FontFaces,
) -> io::Result<BuildResult> {
    let cancelled = || BuildResult {
        status: BuildStatus::Cancelled,
        elapsed: request.started.elapsed(),
        log: crate::i18n::media::MD_PDF_CANCELLED.get().into(),
        preview: None,
    };
    if request.cancelled.load(Ordering::Relaxed) {
        return Ok(cancelled());
    }
    let mut fonts = HashMap::new();
    let mut characters = HashMap::new();
    let mut glyph_bounds = HashMap::new();
    for (id, (bytes, index)) in faces {
        // Most paint calls carry original text. Reverse cmap covers standalone UI marks.
        let face = ttf_parser::Face::parse(&bytes, index).map_err(io::Error::other)?;
        for op in ops {
            if let VectorPaint::Glyph {
                font_id, glyph_id, ..
            } = op
            {
                if *font_id == id {
                    if let Some(b) = face.glyph_bounding_box(ttf_parser::GlyphId(glyph_id.0 as u16))
                    {
                        let em = face.units_per_em() as f32;
                        glyph_bounds.insert(
                            (id, *glyph_id),
                            (
                                b.x_min as f32 / em,
                                -(b.y_max as f32) / em,
                                (b.x_max - b.x_min) as f32 / em,
                                (b.y_max - b.y_min) as f32 / em,
                            ),
                        );
                    }
                }
            }
        }
        let mut cmap = HashMap::new();
        for table in face
            .tables()
            .cmap
            .into_iter()
            .flat_map(|cmap| cmap.subtables)
        {
            if table.is_unicode() {
                table.codepoints(|code| {
                    if let (Some(ch), Some(glyph)) = (char::from_u32(code), table.glyph_index(code))
                    {
                        cmap.entry(glyph.0 as u32).or_insert(ch);
                    }
                });
            }
        }
        characters.insert(id, cmap);
        fonts.insert(
            id,
            PdfFont::new(bytes.into(), index)
                .ok_or_else(|| io::Error::other(crate::i18n::media::MD_PDF_FONT_EMBED.get()))?,
        );
    }
    let mut document = Document::new();
    document.set_metadata(
        Metadata::new()
            .creator("Folio".to_owned())
            .producer("Folio-Markdown".to_owned())
            .keywords(vec![DERIVED_PDF_KEYWORD.to_owned()]),
    );
    let scale = PAGE_WIDTH / f32::from(size.width);
    let page_height = PAGE_HEIGHT / scale;
    let doc_height = f32::from(size.height);
    let content_height = visible_content_bottom(ops, size, &glyph_bounds);
    let height = if content_height > 0.0 {
        content_height.min(doc_height)
    } else {
        doc_height.min(page_height).max(1.0)
    };
    let mut top = 0.;
    while top < height {
        if request.cancelled.load(Ordering::Relaxed) {
            return Ok(cancelled());
        }
        let bottom = next_page_bottom(ops, &glyph_bounds, top, height, page_height);
        let mut page = document.start_page_with(PageSettings::from_wh(PAGE_WIDTH, PAGE_HEIGHT).unwrap());
        let mut surface = page.surface();
        // Page fill uses PDF coordinates before document transforms and clipping.
        // Content backgrounds stop at page breaks or the document's final line;
        // the remaining paper area must use the same captured theme color.
        set_fill(&mut surface, background);
        surface.draw_path(&rectangle(0., 0., PAGE_WIDTH, PAGE_HEIGHT).unwrap());
        surface.push_transform(&Transform::from_scale(scale, scale));
        surface.push_transform(&Transform::from_translate(0., -top));
        let page_clip = rectangle(0., top, f32::from(size.width), bottom - top).unwrap();
        surface.push_clip_path(&page_clip, &Default::default());
        for op in ops {
            // Do not emit off-page text: PDF readers can extract clipped text as duplicates.
            let (start, end) = match op {
                VectorPaint::Glyph {
                    origin,
                    font_id,
                    glyph_id,
                    font_size,
                    ..
                } => {
                    let (_, y, _, h) = glyph_bounds
                        .get(&(*font_id, *glyph_id))
                        .copied()
                        .unwrap_or((0., 0., 0., 0.001));
                    let start = f32::from(origin.y) + y * f32::from(*font_size);
                    (start, start + h * f32::from(*font_size))
                }
                VectorPaint::Quad { quad, .. } => (
                    f32::from(quad.bounds.top()),
                    f32::from(quad.bounds.bottom()),
                ),
                VectorPaint::Path { path, .. } => {
                    let b = path.bounds();
                    (f32::from(b.top()), f32::from(b.bottom()))
                }
                VectorPaint::Image { bounds, .. } => {
                    (f32::from(bounds.top()), f32::from(bounds.bottom()))
                }
                VectorPaint::Mask { bounds, .. } => {
                    (f32::from(bounds.top()), f32::from(bounds.bottom()))
                }
                VectorPaint::Svg { bounds, .. } => {
                    (f32::from(bounds.top()), f32::from(bounds.bottom()))
                }
                _ => continue,
            };
            if end <= top || start >= bottom {
                continue;
            }
            let bounds = match op {
                VectorPaint::Glyph { clip, .. }
                | VectorPaint::Quad { clip, .. }
                | VectorPaint::Image { clip, .. }
                | VectorPaint::Mask { clip, .. }
                | VectorPaint::Svg { clip, .. }
                | VectorPaint::Path { clip, .. } => *clip,
                VectorPaint::Block(_) | VectorPaint::PendingImage => continue,
            };
            let Some(clip) = rectangle(
                f32::from(bounds.left()),
                f32::from(bounds.top()),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            ) else {
                continue;
            };
            surface.push_clip_path(&clip, &Default::default());
            match op {
                VectorPaint::Glyph {
                    origin,
                    font_id,
                    glyph_id,
                    font_size,
                    color,
                    text,
                    ..
                } => {
                    let fallback = characters[font_id]
                        .get(&glyph_id.0)
                        .map(char::to_string)
                        .unwrap_or_default();
                    let text = text.as_deref().unwrap_or(&fallback);
                    set_fill(&mut surface, *color);
                    surface.draw_glyphs(
                        krilla::geom::Point::from_xy(f32::from(origin.x), f32::from(origin.y)),
                        &[KrillaGlyph::new(
                            PdfGlyphId::new(glyph_id.0),
                            0.,
                            0.,
                            0.,
                            0.,
                            0..text.len(),
                            None,
                        )],
                        fonts[font_id].clone(),
                        text,
                        f32::from(*font_size),
                        false,
                    );
                }
                VectorPaint::Quad { quad, .. } => {
                    let b = quad.bounds;
                    let (x, y, w, h) = (
                        f32::from(b.left()),
                        f32::from(b.top()),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                    );
                    let color = quad
                        .background
                        .as_solid()
                        .ok_or_else(|| io::Error::other(crate::i18n::media::MD_PDF_GRADIENT_BG.get()))?;
                    let outline = rounded_rectangle(b, quad.corner_radii);
                    surface.push_clip_path(&outline, &Default::default());
                    if color.a > 0. {
                        set_fill(&mut surface, color);
                        surface.draw_path(&outline);
                    }
                    set_fill(&mut surface, quad.border_color);
                    for (x, y, w, h) in [
                        (x, y, w, f32::from(quad.border_widths.top)),
                        (
                            x,
                            y + h - f32::from(quad.border_widths.bottom),
                            w,
                            f32::from(quad.border_widths.bottom),
                        ),
                        (x, y, f32::from(quad.border_widths.left), h),
                        (
                            x + w - f32::from(quad.border_widths.right),
                            y,
                            f32::from(quad.border_widths.right),
                            h,
                        ),
                    ] {
                        if let Some(path) = rectangle(x, y, w, h) {
                            surface.draw_path(&path);
                        }
                    }
                    surface.pop();
                }
                VectorPaint::Path { path, color, .. } => {
                    let color = color
                        .as_solid()
                        .ok_or_else(|| io::Error::other(crate::i18n::media::MD_PDF_GRADIENT_PATH.get()))?;
                    set_fill(&mut surface, color);
                    let mut p = PathBuilder::new();
                    let mut current: Option<(f32, f32)> = None;
                    for curve in path.curves() {
                        let (from, to) = if curve.sign >= 0.0 {
                            (curve.p0, curve.p1)
                        } else {
                            (curve.p1, curve.p0)
                        };
                        let need_move = match current {
                            Some((cx, cy)) => (cx - from.x).abs() > 1e-3 || (cy - from.y).abs() > 1e-3,
                            None => true,
                        };
                        if need_move {
                            if current.is_some() {
                                p.close();
                            }
                            p.move_to(from.x, from.y);
                        }
                        if curve.a.x.abs() > 1e-6 || curve.a.y.abs() > 1e-6 {
                            let ctrl_x = curve.p0.x + 0.5 * curve.b.x;
                            let ctrl_y = curve.p0.y + 0.5 * curve.b.y;
                            p.quad_to(ctrl_x, ctrl_y, to.x, to.y);
                        } else {
                            p.line_to(to.x, to.y);
                        }
                        current = Some((to.x, to.y));
                    }
                    if current.is_some() {
                        p.close();
                    }
                    if let Some(finished) = p.finish() {
                        surface.draw_path(&finished);
                    }
                }
                VectorPaint::Image {
                    bounds,
                    data,
                    frame,
                    grayscale,
                    ..
                } => {
                    let mut rgba = data
                        .copy_bytes(*frame)
                        .ok_or_else(|| io::Error::other(format!("Could not restore image {:?}", data.id)))?;
                    for pixel in rgba.chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                        if *grayscale {
                            let value = (pixel[0] as f32 * 0.2126
                                + pixel[1] as f32 * 0.7152
                                + pixel[2] as f32 * 0.0722)
                                as u8;
                            pixel[..3].fill(value);
                        }
                    }
                    let dims = data.size(*frame);
                    draw_image(&mut surface, *bounds, rgba, dims);
                }
                VectorPaint::Mask {
                    bounds,
                    size,
                    alpha,
                    color,
                    transformation,
                    ..
                } => {
                    let rgba: Rgba = (*color).into();
                    let pixels = alpha
                        .iter()
                        .flat_map(|alpha| {
                            [
                                (rgba.r * 255.) as u8,
                                (rgba.g * 255.) as u8,
                                (rgba.b * 255.) as u8,
                                (*alpha as f32 * rgba.a) as u8,
                            ]
                        })
                        .collect();
                    let m = transformation.rotation_scale;
                    surface.push_transform(&Transform::from_row(
                        m[0][0],
                        m[1][0],
                        m[0][1],
                        m[1][1],
                        transformation.translation[0],
                        transformation.translation[1],
                    ));
                    draw_image(&mut surface, *bounds, pixels, *size);
                    surface.pop();
                }
                VectorPaint::Svg { bounds, svg, .. } => {
                    let options = crate::svg::usvg_options();
                    let tree = usvg::Tree::from_str(svg, &options).map_err(|error| {
                        io::Error::other(crate::i18n::media::md_pdf_mermaid_svg(&error))
                    })?;
                    let size = krilla::geom::Size::from_wh(
                        f32::from(bounds.size.width),
                        f32::from(bounds.size.height),
                    )
                    .ok_or_else(|| io::Error::other(crate::i18n::media::MD_PDF_MERMAID_SIZE.get()))?;
                    surface.push_transform(&Transform::from_translate(
                        f32::from(bounds.left()),
                        f32::from(bounds.top()),
                    ));
                    surface
                        .draw_svg(&tree, size, SvgSettings::default())
                        .ok_or_else(|| io::Error::other(crate::i18n::media::MD_PDF_MERMAID_DRAW.get()))?;
                    surface.pop();
                }
                _ => unreachable!(),
            }
            surface.pop();
        }
        surface.pop();
        surface.pop();
        surface.pop();
        surface.finish();
        page.finish();
        top = bottom;
    }
    let pdf = document
        .finish()
        .map_err(|error| io::Error::other(crate::i18n::media::md_pdf_write_failed(&error)))?;
    if request.cancelled.load(Ordering::Relaxed) {
        return Ok(cancelled());
    }
    std::fs::create_dir_all(request.preview.parent().expect("preview parent"))?;
    std::fs::write(&request.preview, &pdf)?;
    std::fs::write(&request.destination, &pdf)?;
    let _ = export_provenance::record_derived_pdf(
        &request.root,
        &request.source,
        &request.destination,
        &pdf,
        "markdown",
    );
    Ok(BuildResult {
        status: BuildStatus::Success,
        elapsed: request.started.elapsed(),
        log: crate::i18n::media::md_pdf_exported(&request.destination),
        preview: Some(request.preview.clone()),
    })
}
fn rectangle(x: f32, y: f32, w: f32, h: f32) -> Option<krilla::geom::Path> {
    if w <= 0. || h <= 0. {
        return None;
    }
    let mut p = PathBuilder::new();
    p.push_rect(Rect::from_xywh(x, y, w, h)?);
    p.finish()
}
fn rounded_rectangle(bounds: Bounds<Pixels>, corners: Corners<Pixels>) -> krilla::geom::Path {
    let (x, y, w, h) = (
        f32::from(bounds.left()),
        f32::from(bounds.top()),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    );
    let r = corners.clamp_radii_for_quad_size(bounds.size);
    let (tl, tr, br, bl) = (
        f32::from(r.top_left),
        f32::from(r.top_right),
        f32::from(r.bottom_right),
        f32::from(r.bottom_left),
    );
    let k = 0.5522848;
    let mut p = PathBuilder::new();
    p.move_to(x + tl, y);
    p.line_to(x + w - tr, y);
    p.cubic_to(
        x + w - tr + k * tr,
        y,
        x + w,
        y + tr - k * tr,
        x + w,
        y + tr,
    );
    p.line_to(x + w, y + h - br);
    p.cubic_to(
        x + w,
        y + h - br + k * br,
        x + w - br + k * br,
        y + h,
        x + w - br,
        y + h,
    );
    p.line_to(x + bl, y + h);
    p.cubic_to(
        x + bl - k * bl,
        y + h,
        x,
        y + h - bl + k * bl,
        x,
        y + h - bl,
    );
    p.line_to(x, y + tl);
    p.cubic_to(x, y + tl - k * tl, x + tl - k * tl, y, x + tl, y);
    p.close();
    p.finish().expect("painted quad bounds")
}
fn draw_image(
    surface: &mut krilla::surface::Surface<'_>,
    bounds: Bounds<Pixels>,
    pixels: Vec<u8>,
    size: Size<DevicePixels>,
) {
    let image = krilla::image::Image::from_rgba8(pixels, size.width.0 as u32, size.height.0 as u32);
    surface.push_transform(&Transform::from_translate(
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
    ));
    surface.draw_image(
        image,
        krilla::geom::Size::from_wh(f32::from(bounds.size.width), f32::from(bounds.size.height))
            .unwrap(),
    );
    surface.pop();
}
fn set_fill(surface: &mut krilla::surface::Surface<'_>, color: Hsla) {
    let rgba: Rgba = color.into();
    surface.set_fill(Some(Fill {
        paint: krilla::color::rgb::Color::new(
            (rgba.r * 255.) as u8,
            (rgba.g * 255.) as u8,
            (rgba.b * 255.) as u8,
        )
        .into(),
        opacity: NormalizedF32::new(color.a).unwrap(),
        rule: Default::default(),
    }));
}

type GlyphBoundsMap = HashMap<(FontId, GlyphId), (f32, f32, f32, f32)>;

fn visible_content_bottom(
    ops: &[VectorPaint],
    doc_size: Size<Pixels>,
    glyph_bounds: &GlyphBoundsMap,
) -> f32 {
    let doc_w = f32::from(doc_size.width);
    let doc_h = f32::from(doc_size.height);
    let mut max_bottom = 0.0_f32;
    for op in ops {
        let bottom = match op {
            VectorPaint::Glyph {
                origin,
                font_id,
                glyph_id,
                font_size,
                ..
            } => {
                let (_, y, _, h) = glyph_bounds
                    .get(&(*font_id, *glyph_id))
                    .copied()
                    .unwrap_or((0., 0., 0., 0.001));
                f32::from(origin.y) + (y + h) * f32::from(*font_size)
            }
            VectorPaint::Quad { quad, .. } => {
                let b = quad.bounds;
                let is_root_bg = f32::from(b.left()) <= 0.5
                    && f32::from(b.top()) <= 0.5
                    && f32::from(b.size.width) >= doc_w - 1.0
                    && f32::from(b.size.height) >= doc_h - 1.0;
                if is_root_bg {
                    continue;
                }
                f32::from(b.bottom())
            }
            VectorPaint::Path { path, .. } => f32::from(path.bounds().bottom()),
            VectorPaint::Image { bounds, .. }
            | VectorPaint::Mask { bounds, .. }
            | VectorPaint::Svg { bounds, .. } => f32::from(bounds.bottom()),
            VectorPaint::Block(_) | VectorPaint::PendingImage => continue,
        };
        if bottom > max_bottom {
            max_bottom = bottom;
        }
    }
    max_bottom
}

fn next_page_bottom(
    ops: &[VectorPaint],
    glyph_bounds: &GlyphBoundsMap,
    top: f32,
    height: f32,
    page_height: f32,
) -> f32 {
    let mut bottom = (top + page_height).min(height);
    if bottom >= height {
        return height;
    }
    let max_indivisible_block = page_height * MAX_INDIVISIBLE_BLOCK_RATIO;
    loop {
        let prev = bottom;
        for op in ops {
            match op {
                VectorPaint::Block(bounds) => {
                    let start = f32::from(bounds.top());
                    let end = f32::from(bounds.bottom());
                    let h = f32::from(bounds.size.height);
                    if start > top && start < bottom && end > bottom && h <= max_indivisible_block {
                        bottom = start;
                    }
                }
                VectorPaint::Image { bounds, .. } | VectorPaint::Svg { bounds, .. } => {
                    let start = f32::from(bounds.top());
                    let end = f32::from(bounds.bottom());
                    let h = f32::from(bounds.size.height);
                    if start > top && start < bottom && end > bottom && h < page_height {
                        bottom = start;
                    }
                }
                VectorPaint::Glyph {
                    origin,
                    font_id,
                    glyph_id,
                    font_size,
                    ..
                } => {
                    if let Some((_, y, _, h)) = glyph_bounds.get(&(*font_id, *glyph_id)) {
                        let start = f32::from(origin.y) + y * f32::from(*font_size);
                        let end = start + h * f32::from(*font_size);
                        if start > top && start < bottom && end > bottom {
                            bottom = start;
                        }
                    }
                }
                _ => {}
            }
        }
        if (prev - bottom).abs() < 1e-4 {
            break;
        }
    }
    bottom
}

#[cfg(test)]
mod tests {
    use super::{next_page_bottom, visible_content_bottom};
    use gpui_kit::{Bounds, Hsla, Pixels, Point, Size, VectorPaint, fill, px};
    use std::collections::HashMap;

    fn rect(top: f32, bottom: f32) -> Bounds<Pixels> {
        Bounds::new(
            Point::new(px(0.), px(top)),
            Size::new(px(800.), px(bottom - top)),
        )
    }

    #[test]
    fn trailing_padding_does_not_emit_blank_page() {
        let doc_size = Size::new(px(800.), px(1240.));
        let ops = vec![
            VectorPaint::Quad {
                quad: fill(Bounds::new(Point::default(), doc_size), Hsla::white()),
                clip: Bounds::new(Point::default(), doc_size),
            },
            VectorPaint::Quad {
                quad: fill(rect(24., 1190.), Hsla::black()),
                clip: Bounds::new(Point::default(), doc_size),
            },
        ];
        let content_h = visible_content_bottom(&ops, doc_size, &HashMap::new());
        assert!((content_h - 1190.).abs() < 0.01);
        let bottom = next_page_bottom(&ops, &HashMap::new(), 0., content_h, 1200.);
        assert!((bottom - 1190.).abs() < 0.01);
    }

    #[test]
    fn short_block_moves_whole_while_tall_block_splits() {
        let short = VectorPaint::Block(rect(1100., 1300.)); // height 200 <= 0.35 * 1200 (420)
        let tall = VectorPaint::Block(rect(500., 1300.)); // height 800 > 420
        let bottom_short = next_page_bottom(&[short], &HashMap::new(), 0., 2000., 1200.);
        assert!((bottom_short - 1100.).abs() < 0.01);

        let bottom_tall = next_page_bottom(&[tall], &HashMap::new(), 0., 2000., 1200.);
        assert!((bottom_tall - 1200.).abs() < 0.01);
    }

    #[test]
    fn tall_svg_remains_indivisible_when_smaller_than_page() {
        let svg = VectorPaint::Svg {
            bounds: rect(700., 1350.), // height 650 < 1200
            clip: rect(0., 2000.),
            svg: "<svg/>".into(),
        };
        let bottom = next_page_bottom(&[svg], &HashMap::new(), 0., 2000., 1200.);
        assert!((bottom - 700.).abs() < 0.01);
    }
}
