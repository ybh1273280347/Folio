//! Document-centric database views (`.base` files and instant folder/tag views).

pub mod board_view;
pub mod cell_editor;
pub use folio_database::{model, query};
pub mod pane;
mod scroll;
pub mod store;
pub(crate) mod strings;
pub mod table_view;
pub mod toolbar;

pub use pane::{DatabaseEvent, DatabasePane};

pub(crate) fn document_kind(kind: crate::files::FileKind) -> model::DocumentKind {
    match kind {
        crate::files::FileKind::Text => model::DocumentKind::Text,
        crate::files::FileKind::Markdown => model::DocumentKind::Markdown,
        crate::files::FileKind::Canvas => model::DocumentKind::Canvas,
        crate::files::FileKind::Base => model::DocumentKind::Base,
        crate::files::FileKind::Pdf => model::DocumentKind::Pdf,
        crate::files::FileKind::Html => model::DocumentKind::Html,
        crate::files::FileKind::Drawio => model::DocumentKind::Drawio,
        crate::files::FileKind::Image => model::DocumentKind::Image,
    }
}

pub(crate) fn file_kind(kind: model::DocumentKind) -> crate::files::FileKind {
    match kind {
        model::DocumentKind::Text => crate::files::FileKind::Text,
        model::DocumentKind::Markdown => crate::files::FileKind::Markdown,
        model::DocumentKind::Canvas => crate::files::FileKind::Canvas,
        model::DocumentKind::Base => crate::files::FileKind::Base,
        model::DocumentKind::Pdf => crate::files::FileKind::Pdf,
        model::DocumentKind::Html => crate::files::FileKind::Html,
        model::DocumentKind::Drawio => crate::files::FileKind::Drawio,
        model::DocumentKind::Image => crate::files::FileKind::Image,
    }
}
