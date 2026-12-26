//! PDF pane and virtualized GPUI viewer.

mod pane;
mod viewer;

pub use pane::{PdfPane, PdfPaneEvent};
pub use viewer::render_page;
