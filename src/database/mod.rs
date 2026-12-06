//! Document-centric database views (`.base` files and instant folder/tag views).

pub mod cell_editor;
pub mod model;
pub mod pane;
pub mod query;
pub mod store;
pub(crate) mod strings;
pub mod table_view;
pub mod toolbar;

pub use pane::{DatabaseEvent, DatabasePane};
