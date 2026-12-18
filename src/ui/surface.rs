//! Shared surface containers, scrollbars, and compact tooltips.
use super::{RADIUS, SPACING};
use folio_ui::RADIUS_CARD_PX;
use gpui_kit::{
    base::{Scrollbar, ScrollbarMode},
    component::tooltip::Tooltip,
    *,
};

/// Corner radius for the shared document and panel surfaces (`RADIUS.card`).
pub(crate) const PANEL_RADIUS: f32 = RADIUS_CARD_PX;

/// Floating popover card matching Folio's paper-chrome aesthetic:
/// `12px` (`RADIUS.card`) radius, `elevated_surface`, crisp `1px card_border`, and tight dual-layer shadow.
pub fn popover_card(id: impl Into<ElementId>) -> Stateful<Div> {
    let palette = crate::theme::palette();
    div()
        .id(id)
        .rounded(RADIUS.card)
        .bg(palette.elevated_surface())
        .border_1()
        .border_color(palette.card_border())
        .shadow(palette.popover_shadow())
        .text_color(gpui_kit::rgb(palette.text))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
}

/// Unified 5px hover-fade vertical scrollbar driven by the active `Palette`.
pub fn scrollbar_vertical(handle: &ScrollHandle) -> Scrollbar {
    let palette = crate::theme::palette();
    Scrollbar::vertical(handle)
        .mode(ScrollbarMode::Hover)
        .styles(move |styles| {
            styles
                .thumb(move |s| {
                    s.bg(palette.scroll_thumb())
                        .width(px(5.))
                        .inset(px(1.))
                        // Clamped to half the 5px thumb width: a full pill.
                        .radius(px(999.))
                        .min_length(px(24.))
                })
                .thumb_hover(move |s| {
                    s.bg(palette.scroll_thumb_hover())
                        .width(px(5.))
                        .inset(px(1.))
                        .radius(px(999.))
                })
                .thumb_active(move |s| {
                    s.bg(palette.scroll_thumb_active())
                        .width(px(5.))
                        .inset(px(1.))
                        .radius(px(999.))
                })
        })
}

/// Compact Folio tooltip aligned with the active palette's border and shadow tokens.
pub fn tooltip(text: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> AnyView {
    let palette = crate::theme::palette();
    Tooltip::new(text.into())
        .text_size(px(11.5))
        .rounded(RADIUS.control)
        .px(SPACING.inline)
        .py(SPACING.inline_tight)
        .border_color(palette.card_border())
        .shadow(palette.popover_shadow())
        .build(window, cx)
}
