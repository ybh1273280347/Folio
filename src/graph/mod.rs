//! Native GPUI knowledge graph built from Markdown/Canvas backlinks and tags.

pub mod layout;
pub mod model;
pub mod pane;
pub(crate) mod query;

pub use pane::{GraphPane, GraphPaneEvent};
