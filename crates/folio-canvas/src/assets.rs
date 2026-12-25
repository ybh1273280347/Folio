//! Lazy BGRA image decoding cache for embedded canvas images (raster + SVG).

use gpui::RenderImage;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Default)]
pub struct ImageCache {
    cache: RefCell<HashMap<PathBuf, Arc<RenderImage>>>,
}

impl ImageCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolve `asset` relative to `canvas_dir`, decode into GPUI's BGRA8 `RenderImage`, and cache it.
    pub fn load(&self, canvas_dir: &Path, asset: &str) -> Option<Arc<RenderImage>> {
        let path = {
            let p = Path::new(asset);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                canvas_dir.join(asset)
            }
        };
        if let Some(hit) = self.cache.borrow().get(&path) {
            return Some(hit.clone());
        }
        let bytes = std::fs::read(&path).ok()?;
        let is_svg = path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        let mut rgba = if is_svg {
            rasterize_svg(&bytes)?
        } else {
            image::load_from_memory(&bytes).ok()?.to_rgba8()
        };
        // GPUI's texture atlas expects BGRA8Unorm bytes.
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let render = Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]));
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(path, render.clone());
        Some(render)
    }

    pub fn clear(&self) {
        self.cache.borrow_mut().clear();
    }
}

/// Measure an image's natural `(width, height)` in pixels without uploading to the GPU atlas.
pub fn probe_image_dimensions(path: &Path) -> Option<(f64, f64)> {
    let is_svg = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    if is_svg {
        let bytes = std::fs::read(path).ok()?;
        let tree = usvg::Tree::from_data(&bytes, &usvg::Options::default()).ok()?;
        let size = tree.size();
        return Some((f64::from(size.width()).max(1.0), f64::from(size.height()).max(1.0)));
    }
    let (w, h) = image::image_dimensions(path).ok()?;
    Some((f64::from(w).max(1.0), f64::from(h).max(1.0)))
}

fn rasterize_svg(bytes: &[u8]) -> Option<image::RgbaImage> {
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let max_dim = 2048.0f32;
    let scale = (2.0f32).min(max_dim / size.width().max(size.height()).max(1.0));
    let w = (size.width() * scale).ceil().clamp(1.0, max_dim) as u32;
    let h = (size.height() * scale).ceil().clamp(1.0, max_dim) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    image::RgbaImage::from_raw(w, h, pixmap.take())
}
