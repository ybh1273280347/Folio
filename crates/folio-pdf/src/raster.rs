//! Low-level pure-Rust hayro PDF parsing, decryption, page metrics, and BGRA rasterization.

use std::sync::Arc;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};

use crate::outline::{self, OutlineItem, PdfLink};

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
pub fn rasterize_page_bgra(doc: &Document, idx: usize, scale: f32) -> Result<(u32, u32, Vec<u8>), String> {
    let pixmaps = hayro::render_pdf(doc, scale, InterpreterSettings::default(), Some(idx..=idx))
        .ok_or_else(|| format!("render page {idx}"))?;
    let pixmap = pixmaps
        .into_iter()
        .next()
        .ok_or_else(|| format!("no page {idx}"))?;

    let (w, h) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    let src = pixmap.data_as_u8_slice(); // premultiplied RGBA8, row-major
    let mut bgra = vec![0u8; src.len()];
    for (out, p) in bgra
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.as_chunks::<4>().0)
    {
        // Composite premultiplied src over white (out = src + 255-a; src ≤ a so no
        // overflow), then RGBA→BGRA (gpui's RenderImage is BGRA).
        let add = 255 - p[3];
        out[0] = p[2].saturating_add(add); // B
        out[1] = p[1].saturating_add(add); // G
        out[2] = p[0].saturating_add(add); // R
        out[3] = 255;
    }
    Ok((w, h, bgra))
}
