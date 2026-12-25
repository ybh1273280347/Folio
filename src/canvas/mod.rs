//! Native GPUI infinite whiteboard powered by `folio-canvas` (Boundless engine)
//! with Folio bidirectional document anchors and SQLite backlink indexing.

pub mod board;
pub mod index;

pub use board::{
    CanvasEvent, CanvasExcerptDrag, CanvasExcerptDragView, CanvasPane, bind_shortcuts,
};
pub use folio_canvas::KnowledgeAnchor;
pub use folio_canvas::anchor;
pub use index::CanvasBacklink;
