//! PDF loading, page rasterization, text layout and selection without a window system.

pub mod edit;
mod layout;
pub mod ops;
mod outline;
mod raster;
mod silhouette;
mod text;

pub use outline::{LinkTarget, OutlineItem, PdfLink};
pub use raster::{
    Document, LoadError, Prepared, Rasterizer, page_dims, parse, parse_with_password, prepare,
    rasterize_page_bgra, rasterize_region_bgra,
};
pub use silhouette::{RoundedCorner, SilhouetteContour, build_highlight_silhouette};
pub use text::{DragCaret, NormPoint, NormRect, PageText, Selection, TextExtractor, extract_page_text};
