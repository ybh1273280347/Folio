//! Relation-based spacing tokens for Folio application chrome.
//!
//! The base grid is 4 px. Call sites should use the semantic role that matches
//! the relationship between elements instead of choosing a numeric step.
use gpui::{Pixels, px};

#[derive(Clone, Copy, Debug)]
pub struct SpacingTokens {
    pub none: Pixels,
    pub inline_tight: Pixels,
    pub inline: Pixels,
    pub stack_tight: Pixels,
    pub stack: Pixels,
    pub inset_compact: Pixels,
    pub inset: Pixels,
    pub inset_surface: Pixels,
    pub group_tight: Pixels,
    pub group: Pixels,
    pub section: Pixels,
    pub page: Pixels,
    pub canvas: Pixels,
}

pub const SPACING: SpacingTokens = SpacingTokens {
    none: px(0.),
    inline_tight: px(4.),
    inline: px(8.),
    stack_tight: px(8.),
    stack: px(12.),
    inset_compact: px(8.),
    inset: px(12.),
    inset_surface: px(16.),
    group_tight: px(16.),
    group: px(24.),
    section: px(32.),
    page: px(48.),
    canvas: px(64.),
};
