//! Shared GPUI controls used by Folio and its owned document views.

mod dropdown_search;
mod radius;
mod selection_indicator;
mod spacing;

pub use dropdown_search::{DropdownSearch, DropdownSearchField};
pub use selection_indicator::{
    SELECTION_ANIMATION_DURATION, SharedSelectionIndicator, SharedSelectionIndicatorLayer,
};
pub use radius::{
    RADIUS, RADIUS_CARD_PX, RADIUS_CHIP_PX, RADIUS_CONTROL_PX, RADIUS_DIALOG_PX, RadiusTokens,
};
pub use spacing::{SPACING, SpacingTokens};
