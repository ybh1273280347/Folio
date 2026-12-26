use std::sync::Arc;

use folio_pdf::{Document, rasterize_page_bgra};
use gpui_kit::gpui::RenderImage;
use image::{Frame, RgbaImage};

/// Convert an opaque BGRA page to a GPUI image for the viewer or a preview.
pub fn render_page(doc: &Document, idx: usize, scale: f32) -> Result<Arc<RenderImage>, String> {
    let (w, h, bgra) = rasterize_page_bgra(doc, idx, scale)?;
    let buf = RgbaImage::from_raw(w, h, bgra).ok_or_else(|| "bad pixel buffer".to_string())?;
    Ok(Arc::new(RenderImage::new(vec![Frame::new(buf)])))
}

#[cfg(test)]
pub(super) fn is_pdf(src: &str) -> bool {
    let src = src.trim_end();
    let path = src.split('?').next().unwrap_or(src);
    path.to_lowercase().ends_with(".pdf")
}
