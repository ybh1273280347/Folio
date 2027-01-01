//! Low-level pure-Rust hayro PDF parsing, decryption, page metrics, and BGRA rasterization.

use std::sync::Arc;

use hayro::hayro_interpret::{InterpreterSettings, TransformExt};
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};

use crate::outline::{self, OutlineItem, PdfLink};
use crate::text::NormRect;

/// Parsed once and shared across background render tasks via `Arc`.
pub type Document = Pdf;

/// Why loading a PDF failed.
#[derive(Debug)]
pub enum LoadError {
    /// The PDF is encrypted and the supplied password was missing or wrong — the
    /// caller can prompt for a password and retry via [`parse_with_password`].
    Locked,
    /// Any other failure (malformed file, unsupported encryption, …).
    Other(String),
}

/// Parse a PDF's bytes into a reusable [`Document`]. The `Document` owns the bytes,
/// so the caller can drop its own copy. Returns [`LoadError::Locked`] for a
/// password-protected file (retry with [`parse_with_password`]).
pub fn parse(bytes: Arc<Vec<u8>>) -> Result<Arc<Document>, LoadError> {
    parse_with_password(bytes, "")
}

/// Like [`parse`], but supplies a decryption `password` for an encrypted PDF.
/// Returns [`LoadError::Locked`] if the file is password-protected and `password`
/// is missing or incorrect.
pub fn parse_with_password(
    bytes: Arc<Vec<u8>>,
    password: &str,
) -> Result<Arc<Document>, LoadError> {
    match Pdf::new_with_password(bytes, password) {
        Ok(pdf) => Ok(Arc::new(pdf)),
        Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected)) => Err(LoadError::Locked),
        Err(e) => Err(LoadError::Other(format!("parse PDF: {e:?}"))),
    }
}

/// Document and navigation data ready for display.
pub struct Prepared {
    pub doc: Arc<Document>,
    pub dims: Vec<(f32, f32)>,
    pub toc: Vec<OutlineItem>,
    pub links: Vec<Vec<PdfLink>>,
}

/// Parse and measure on initial load, password retry or replacement.
pub fn prepare(bytes: Arc<Vec<u8>>, password: &str) -> Result<Prepared, LoadError> {
    let doc = parse_with_password(bytes, password)?;
    let dims = page_dims(&doc);
    let pages = outline::build_page_index(&doc);
    let toc = outline::outline(&doc, &pages);
    let links = outline::page_links(&doc, &pages);
    Ok(Prepared {
        doc,
        dims,
        toc,
        links,
    })
}

/// Each page's `(width, height)` in points — cheap to read (no rasterization), so a
/// viewer can lay out correctly-sized page slots before any page renders.
pub fn page_dims(doc: &Document) -> Vec<(f32, f32)> {
    doc.pages().iter().map(|p| p.render_dimensions()).collect()
}

/// Render a zero-based page to (width, height, opaque row-major BGRA8 pixels).
pub fn rasterize_page_bgra(
    doc: &Document,
    idx: usize,
    scale: f32,
) -> Result<(u32, u32, Vec<u8>), String> {
    Rasterizer::new(doc).render(idx, scale)
}

/// Render only the pixel-aligned sub-rectangle `rect` (normalized page coordinates) of a page.
/// Returns the exact pixel-snapped normalized rect alongside `(width, height, opaque BGRA8)`.
pub fn rasterize_region_bgra(
    doc: &Document,
    idx: usize,
    rect: NormRect,
    scale: f32,
) -> Result<(NormRect, (u32, u32, Vec<u8>)), String> {
    let page = doc
        .pages()
        .get(idx)
        .ok_or_else(|| format!("no page {idx}"))?;
    let (pw, ph) = page.render_dimensions();
    let full_w = (pw * scale).max(1.0);
    let full_h = (ph * scale).max(1.0);
    let x0 = (rect.x.clamp(0.0, 1.0) * full_w).floor().clamp(0.0, full_w - 1.0);
    let y0 = (rect.y.clamp(0.0, 1.0) * full_h).floor().clamp(0.0, full_h - 1.0);
    let x1 = (rect.right().clamp(0.0, 1.0) * full_w).ceil().clamp(x0 + 1.0, full_w);
    let y1 = (rect.bottom().clamp(0.0, 1.0) * full_h).ceil().clamp(y0 + 1.0, full_h);
    let cw = ((x1 - x0).round() as u32).clamp(1, u16::MAX as u32) as u16;
    let ch = ((y1 - y0).round() as u32).clamp(1, u16::MAX as u32) as u16;

    let cache = hayro::RenderCache::new();
    let mut ctx = hayro::vello_cpu::RenderContext::new(cw, ch);
    let transform = kurbo::Affine::translate((-x0 as f64, -y0 as f64))
        * kurbo::Affine::scale(scale as f64)
        * page.initial_transform(true).to_kurbo();
    hayro::render_into(
        page,
        &cache,
        &InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &mut ctx,
        transform,
    );
    ctx.flush();

    let mut pixmap = hayro::vello_cpu::Pixmap::new(cw, ch);
    ctx.render_with(
        &mut pixmap,
        &mut hayro::vello_cpu::Resources::default(),
        hayro::vello_cpu::RasterizerSettings {
            target_init: hayro::vello_cpu::TargetInit::Clear(
                hayro::vello_cpu::color::palette::css::WHITE,
            ),
            ..Default::default()
        },
    );
    let mut bgra =
        pixmap.take_rgba8(hayro::vello_cpu::peniko::ImageAlphaType::AlphaPremultiplied);
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let snapped = NormRect {
        x: x0 / full_w,
        y: y0 / full_h,
        w: f32::from(cw) / full_w,
        h: f32::from(ch) / full_h,
    };
    Ok((snapped, (u32::from(cw), u32::from(ch), bgra)))
}

/// A cache borrows one document and stays on its rendering thread.
pub struct Rasterizer<'a> {
    doc: &'a Document,
    cache: hayro::RenderCache<'a>,
}

impl<'a> Rasterizer<'a> {
    pub fn new(doc: &'a Document) -> Self {
        Self {
            doc,
            cache: hayro::RenderCache::new(),
        }
    }

    pub fn render(&self, idx: usize, scale: f32) -> Result<(u32, u32, Vec<u8>), String> {
        let page = self
            .doc
            .pages()
            .get(idx)
            .ok_or_else(|| format!("no page {idx}"))?;
        let pixmap = hayro::render(
            page,
            &self.cache,
            &InterpreterSettings::default(),
            &hayro::RenderSettings::default(),
            &hayro::PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        let (w, h) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
        let mut bgra =
            pixmap.take_rgba8(hayro::vello_cpu::peniko::ImageAlphaType::AlphaPremultiplied);
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok((w, h, bgra))
    }
}
