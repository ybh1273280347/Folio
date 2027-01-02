//! Shared Lucide controls use the same restrained icon treatment as Folio's web UI.

#[cfg(test)]
mod appearance_tests;
mod approval;
mod assets;
mod confirmation;
mod controls;
mod editor_brackets;
pub(crate) mod find_markers;
mod input;
pub(crate) mod loading;
mod menu;
mod overlay;
mod property_pills;
pub(crate) mod result_popover;
mod surface;

pub use approval::*;
pub use assets::{Assets, file_icon};
pub use confirmation::confirmation_modal;
pub use controls::*;
pub use editor_brackets::attach_editor_bracket_highlight;
pub use folio_ui::{
    FindBar, FindBarColors, FindBarReplace, FindBarToggle, disclosure_body, floating_find_bar,
    fold_chevron, motion, sample_disclosure,
    FolioTooltipExt, HoverIntentClock, InPlaceSwap, PointerVelocityTracker, RADIUS, SPACING,
    SafeTriangle, SharedSelectionIndicator, ToggleSwitch, ToggleSwitchColors, TruncationProbe,
    hide_window_tooltip, is_instant_hover_modifier, measure_text_truncation,
    on_instant_hover_press, with_folio_tooltip,
};
pub use input::{SearchField, TextAreaField, TextField};
pub use menu::{
    FolioContextMenuExt, FolioDropdownMenuExt, FolioMenu, FolioMenuItem, has_open_context_menu,
    populate_editor_context_menu,
};
pub use motion::{FoldClip, MotionPresence, MotionSample, MotionSpec};
pub use overlay::*;
pub(crate) use property_pills::{pill_colors, property_type_icon, render_colored_pill};
pub(crate) use surface::{PANEL_RADIUS, selectable_popover_card};
pub use surface::{
    popover_card, scroll_with_bar, scrollbar_horizontal, scrollbar_horizontal_handle,
    scrollbar_theme, scrollbar_vertical, scrollbar_vertical_popover,
};

use crate::theme::color as rgb;
use gpui_kit::*;

pub fn init(cx: &mut App) {
    folio_ui::init_tooltips(cx);
    menu::init(cx);
}

pub const TITLEBAR_HEIGHT: f32 = 36.0;
pub const PANE_HEADER_HEIGHT: f32 = 36.0;
pub const TAB_HEIGHT: f32 = 27.0;

pub fn sans_font(family: &str) -> SharedString {
    crate::model::sans_family(family).to_owned().into()
}

pub fn toggle_switch_colors(palette: crate::theme::Palette) -> ToggleSwitchColors {
    ToggleSwitchColors {
        track_on: rgb(palette.accent),
        track_off: if palette.is_dark() {
            rgb(palette.pressed)
        } else {
            rgb(palette.border)
        },
        thumb_on: rgb(palette.on_accent),
        thumb_off: rgb(palette.surface),
    }
}

pub fn find_bar_colors(palette: crate::theme::Palette) -> FindBarColors {
    FindBarColors {
        surface: palette.elevated_surface().into(),
        card_border: palette.card_border().into(),
        input_bg: gpui_kit::rgb(palette.background).into(),
        input_border: gpui_kit::rgb(palette.border).into(),
        divider: gpui_kit::rgb(palette.divider).into(),
        text: gpui_kit::rgb(palette.text).into(),
        muted: gpui_kit::rgb(palette.muted).into(),
        hover: gpui_kit::rgb(palette.hover).into(),
        pressed: gpui_kit::rgb(palette.pressed).into(),
        accent: gpui_kit::rgb(palette.accent).into(),
        danger: gpui_kit::rgb(palette.danger).into(),
        is_dark: palette.is_dark(),
    }
}
