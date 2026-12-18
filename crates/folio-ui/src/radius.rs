//! Concentric corner radius tokens for Folio's desktop chrome.
//!
//! The base grid is 4 px. Radii follow the concentric rule `r = R - p`: a child
//! nested inside a container of radius `R` with padding `p` takes `R - p`,
//! never below [`RadiusTokens::chip`] (4 px). Pills and circles keep
//! `rounded_full` (standard arcs, matching `corner-shape: round`).
//!
//! Current GPUI only renders circular-arc corners, so every surface uses these
//! standard radii instead of hand-drawn superellipse paths.
use gpui::{Pixels, px};

/// Raw 4 px-grid radii in pixels, for call sites that still store `f32`.
pub const RADIUS_CHIP_PX: f32 = 4.0;
pub const RADIUS_CONTROL_PX: f32 = 8.0;
pub const RADIUS_CARD_PX: f32 = 12.0;
pub const RADIUS_DIALOG_PX: f32 = 20.0;

#[derive(Clone, Copy, Debug)]
pub struct RadiusTokens {
    /// Chips, badges, compact inputs, compact toolbar buttons, dense rows.
    pub chip: Pixels,
    /// Standard inputs, buttons, menu items, settings rows.
    pub control: Pixels,
    /// Cards, panels, popover shells; with 4 px padding the inner control is 8 px,
    /// with 8 px padding the inner compact item is 4 px.
    pub card: Pixels,
    /// Modal dialogs; with `SPACING.inset` (12 px) padding the inner control is
    /// `20 - 12 = 8 px`.
    pub dialog: Pixels,
}

pub const RADIUS: RadiusTokens = RadiusTokens {
    chip: px(RADIUS_CHIP_PX),
    control: px(RADIUS_CONTROL_PX),
    card: px(RADIUS_CARD_PX),
    dialog: px(RADIUS_DIALOG_PX),
};
