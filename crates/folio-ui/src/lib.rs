//! Shared GPUI controls used by Folio and its owned document views.

mod disclosure;
mod dropdown_search;
mod find_bar;
pub mod hover_intent;
pub mod motion;
mod question_badge;
mod radius;
mod reorder_motion;
mod scrollbar;
mod selection_indicator;
mod spacing;
mod toggle_switch;
pub mod tooltip;

pub use disclosure::{disclosure_body, fold_chevron, sample_disclosure};
pub use dropdown_search::{DropdownSearch, DropdownSearchField};
pub use find_bar::{FindBar, FindBarColors, FindBarReplace, FindBarToggle, floating_find_bar};
pub use hover_intent::{
    CARD_ENTER_MS, CARD_EXIT_MS, CARD_LEAVE_GRACE_MS, CARD_OPEN_DELAY_MS,
    FAST_POINTER_SPEED_PX_PER_MS, HoverIntentClock, InPlaceSwap, LABEL_ENTER_MS, LABEL_EXIT_MS,
    LABEL_OPEN_DELAY_MS, LABEL_WARM_WINDOW_MS, MINIMAP_ENTER_MS, MINIMAP_EXIT_MS,
    MINIMAP_LEAVE_GRACE_MS, MINIMAP_OPEN_DELAY_MS, PEEK_LEAVE_GRACE_MS, PEEK_OPEN_DELAY_MS,
    PREVIEW_ENTER_MS, PREVIEW_EXIT_MS, PREVIEW_LEAVE_GRACE_MS, PREVIEW_OPEN_DELAY_MS,
    PointerVelocityTracker, SUBMENU_ENTER_MS, SUBMENU_EXIT_MS, SUBMENU_LEAVE_GRACE_MS,
    SUBMENU_OPEN_DELAY_MS, SWAP_CROSSFADE_MS, SWAP_FAST_DWELL_MS, SWAP_SLOW_DWELL_MS, SafeTriangle,
    VELOCITY_WINDOW_MS, is_instant_hover_modifier, on_instant_hover_press, point_in_triangle,
};
pub use question_badge::question_badge;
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
pub use tooltip::{
    FolioTooltipExt, FolioTooltipTheme, TruncationProbe, hide_window_tooltip, init_tooltips,
    measure_text_truncation, set_tooltip_theme, with_folio_tooltip,
};
