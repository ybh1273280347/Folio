//! The ink pipeline: handwriting-quality freehand strokes with simulated or hardware pressure.

pub mod collector;
pub mod outline;
pub mod pressure;
pub mod smooth;

pub use collector::InkCollector;
pub use outline::{dot_outline, ribbon_outline};
