//! Shared GPUI controls used by Folio and its owned document views.

mod dropdown_search;
mod selection_indicator;
mod spacing;

pub use dropdown_search::{DropdownSearch, DropdownSearchField};
pub use selection_indicator::{
    SELECTION_ANIMATION_DURATION, SharedSelectionIndicator, SharedSelectionIndicatorLayer,
};
pub use spacing::{SPACING, SpacingTokens};
