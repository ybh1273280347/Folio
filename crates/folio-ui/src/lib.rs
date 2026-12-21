//! Shared GPUI controls used by Folio and its owned document views.

mod dropdown_search;
mod radius;
mod reorder_motion;
mod scrollbar;
mod selection_indicator;
mod spacing;
mod toggle_switch;

pub use dropdown_search::{DropdownSearch, DropdownSearchField};
pub use radius::{
    RADIUS, RADIUS_CARD_PX, RADIUS_CHIP_PX, RADIUS_CONTROL_PX, RADIUS_DIALOG_PX, RadiusTokens,
};
pub use reorder_motion::{
    CANCEL_OUTSIDE_MARGIN_PX, DROP_INDICATOR_ALPHA, DROP_INDICATOR_THICKNESS_PX,
    DropIndicatorMotion, HORIZONTAL_LIFT_TOP_OFFSET_PX, LIFT_POP_DURATION_SECS, PointerFollower,
    REORDER_DRAG_CURSOR, REORDER_HOVER_CURSOR, RIPPLE_DECAY, RIPPLE_STAGGER_MS, RippleField,
    RipplePreset, SPRING_SETTLE_DURATION_SECS, SampledDropIndicator, Spring1D,
    VERTICAL_LIFT_SCALE, VERTICAL_LIFT_SIDE_OFFSET_PX, is_outside_cancel_bounds, lift_pop_curve,
    paint_drop_indicator, spring_settle_progress,
};
pub use scrollbar::{
    ActiveSticky, Scrollbar, ScrollbarAxis, ScrollbarTheme, StickyId, StickyViewport,
    StickyViewportGuard, current_sticky_viewport,
};
pub use selection_indicator::{
    SELECTION_ANIMATION_DURATION, SharedSelectionIndicator, SharedSelectionIndicatorLayer,
};
pub use spacing::{SPACING, SpacingTokens};
pub use toggle_switch::{ToggleSwitch, ToggleSwitchColors, ToggleSwitchSize};
