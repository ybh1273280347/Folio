//! Document-centric database views (`.base` files and instant folder/tag views).

pub mod model;
pub mod pane;
pub mod query;
pub mod store;

pub use pane::{DatabaseEvent, DatabasePane};
