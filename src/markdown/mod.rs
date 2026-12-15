//! Folio's Markdown content extensions, editor pane, and PDF publication.

pub(crate) const LIMITED_LINE_WIDTH: f32 = 735.;
pub(crate) const EDITOR_INNER_PADDING_X: f32 = 10.;

pub(crate) mod extensions;
pub(crate) mod frontmatter;
pub(crate) mod links;
mod pane;
pub(crate) mod pdf;

pub(crate) use pane::{FindInDocument, MarkdownEvent, MarkdownPane, ReplaceInDocument, ToggleSource};
