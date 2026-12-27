//! Application font resources and GPUI preview images.

use gpui_kit::RenderImage;
use std::sync::{Arc, LazyLock};

pub(crate) const PREVIEW_LIMIT: f32 = 4096.0;

pub(crate) fn usvg_options() -> usvg::Options<'static> {
    static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
        let mut database = usvg::fontdb::Database::new();
        database.load_system_fonts();
        let canvas_font_dirs = folio_canvas::fonts::standard_font_dirs(Some(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/fonts").as_path(),
        ));
        folio_canvas::fonts::load_into_usvg_db(&canvas_font_dirs, &mut database);
        folio_svg::configure_generic_families(&mut database);
        Arc::new(database)
    });
    folio_svg::usvg_options(FONTS.clone())
}

pub(crate) fn rasterize_tree(tree: &usvg::Tree, density: f32) -> Option<Arc<RenderImage>> {
    let pixmap = folio_svg::rasterize_pixmap(tree, density, PREVIEW_LIMIT)?;
    let image = image::RgbaImage::from_raw(pixmap.width(), pixmap.height(), folio_svg::into_bgra(pixmap))
        .expect("pixmap dimensions match its bytes");
    Some(Arc::new(RenderImage::new([image::Frame::new(image)])))
}
