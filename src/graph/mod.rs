//! Native GPUI knowledge graph built from Markdown/Canvas backlinks and tags.

pub mod layout;
pub(crate) mod project;
pub mod pane;
pub(crate) mod query;

pub use pane::{GraphPane, GraphPaneEvent};
