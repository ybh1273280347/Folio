//! Shared SVG input compatibility and font resolution for Folio's renderers.

mod compat;
mod fonts;

pub use compat::{PreprocessedSvg, preprocess_svg_bytes};
pub use fonts::{configure_generic_families, usvg_options};
use resvg::tiny_skia::Pixmap;

pub fn bounded_raster_density(tree: &usvg::Tree, density: f32, max_dimension: f32) -> f32 {
    let size = tree.size();
    density.min(max_dimension / size.width().max(size.height()).max(1.0))
}

/// Fit both axes before rounding so an oversized request never crops the drawing.
pub fn rasterize_pixmap(tree: &usvg::Tree, density: f32, max_dimension: f32) -> Option<Pixmap> {
    let density = bounded_raster_density(tree, density, max_dimension);
    let size = tree.size();
    let width = (size.width() * density).ceil().clamp(1.0, max_dimension) as u32;
    let height = (size.height() * density).ceil().clamp(1.0, max_dimension) as u32;
    let mut pixmap = Pixmap::new(width, height)?;
    resvg::render(
        tree,
        resvg::tiny_skia::Transform::from_scale(density, density),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

/// Convert premultiplied RGBA to premultiplied BGRA in place.
pub fn into_bgra(pixmap: Pixmap) -> Vec<u8> {
    let mut bytes = pixmap.take();
    for pixel in bytes.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    bytes
}

/// Strip trailing NUL bytes that Windows clipboard providers (e.g. Chromium/draw.io)
/// often append to `image/svg+xml` buffers.
pub fn sanitize_svg_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == 0 {
        end -= 1;
    }
    bytes[..end].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitting_keeps_both_edges_and_premultiplied_bgra() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4">
            <rect width="4" height="4" fill="red" opacity="0.5"/>
            <rect x="4" width="4" height="4" fill="blue"/>
        </svg>"#;
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
        let pixmap = rasterize_pixmap(&tree, 2.0, 2.0).unwrap();
        assert_eq!((pixmap.width(), pixmap.height()), (2, 1));
        assert_eq!(into_bgra(pixmap), [0, 0, 128, 128, 255, 0, 0, 255]);
    }
}
