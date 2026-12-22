//! Folio's Markdown content extensions, editor pane, and PDF publication.

/// Net text width inside the editor column, excluding horizontal padding.
pub(crate) const LIMITED_LINE_WIDTH: f32 = 735.;
/// Horizontal padding applied internally by gpui-kit's source Editor/Input.
pub(crate) const SOURCE_EDITOR_INNER_PADDING_X: f32 = 10.;

pub(crate) mod extensions;
pub(crate) mod frontmatter;
#[cfg(test)]
mod kernel_tests;
pub(crate) mod links;
mod pane;
pub(crate) mod pdf;
mod table_lightbox;

pub(crate) use pane::{FindInDocument, MarkdownEvent, MarkdownPane, ReplaceInDocument, ToggleSource};
pub(crate) use table_lightbox::{TableLightbox, TableLightboxClose};
