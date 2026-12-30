//! Folio's Markdown content extensions, editor pane, and PDF publication.

/// Net text width inside the editor column, excluding horizontal padding.
pub(crate) const LIMITED_LINE_WIDTH: f32 = 735.;

mod embeds;
pub(crate) mod extensions;
pub(crate) mod frontmatter;
#[cfg(test)]
mod kernel_tests;
pub(crate) mod links;
pub(crate) use pane::link_popover::{LinkHost, LinkPopover, LinkPopoverView, LinkTrigger};
mod pane;
pub(crate) mod pdf;
mod table_lightbox;

pub(crate) use pane::{FindInDocument, MarkdownEvent, MarkdownPane, ReplaceInDocument, ToggleSource};
pub(crate) use table_lightbox::{TableLightbox, TableLightboxClose};
