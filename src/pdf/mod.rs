//! Folio's PDF pane, virtualized hayro renderer, text/layout engine, and outline extraction.

mod layout;
mod outline;
mod pane;
mod silhouette;
mod text;
mod viewer;

pub use pane::{PdfPane, PdfPaneEvent};
pub use text::{NormRect, Selection, extract_page_text};
pub use viewer::{Document, Highlight, PdfStyle, PdfView, page_dims, parse, render_page};
