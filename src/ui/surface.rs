//! Shared surface containers and scrollbars.
use folio_ui::{RADIUS_CARD_PX, Scrollbar, ScrollbarTheme};
use gpui_kit::*;

/// Corner radius for the shared document and panel surfaces (`RADIUS.card`).
pub(crate) const PANEL_RADIUS: f32 = RADIUS_CARD_PX;

/// Floating popover card matching Folio's paper-chrome aesthetic:
/// `10px` radius, `elevated_surface`, crisp `1px card_border`, and tight dual-layer shadow.
pub fn popover_card(id: impl Into<ElementId>) -> Stateful<Div> {
    selectable_popover_card(id)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// TextView selection needs mouse-down to bubble to the window root.
pub(crate) fn selectable_popover_card(id: impl Into<ElementId>) -> Stateful<Div> {
    let palette = crate::theme::palette();
    div()
        .id(id)
        .rounded(px(10.))
        .bg(palette.elevated_surface())
        .border_1()
        .border_color(palette.card_border())
        .shadow(palette.popover_shadow())
        .text_color(gpui_kit::rgb(palette.text))
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
}

/// Shared overlay scrollbar theme projected from the active Folio palette.
pub fn scrollbar_theme() -> ScrollbarTheme {
    let palette = crate::theme::palette();
    ScrollbarTheme::new(
        gpui_kit::rgb(palette.text).into(),
        gpui_kit::rgb(palette.surface).into(),
    )
}

/// Shared overlay vertical scrollbar driven by the active `Palette`.
#[track_caller]
pub fn scrollbar_vertical(handle: &ScrollHandle) -> Scrollbar {
    Scrollbar::vertical(handle).theme(scrollbar_theme())
}

/// Vertical scrollbar for menus and popovers: 10 px inner channel, centered thumb.
#[track_caller]
pub fn scrollbar_vertical_popover(handle: &ScrollHandle) -> Scrollbar {
    Scrollbar::vertical(handle)
        .theme(scrollbar_theme())
        .popover()
}

/// Shared overlay horizontal scrollbar driven by the active `Palette`.
#[track_caller]
pub fn scrollbar_horizontal(handle: &ScrollHandle) -> Scrollbar {
    Scrollbar::horizontal(handle).theme(scrollbar_theme())
}

/// Shared overlay horizontal scrollbar backed by a custom [`ScrollbarHandle`].
#[track_caller]
pub fn scrollbar_horizontal_handle(
    handle: std::rc::Rc<dyn gpui_kit::base::ScrollbarHandle>,
) -> Scrollbar {
    Scrollbar::horizontal_handle(handle).theme(scrollbar_theme())
}

/// Wraps a scrollable element with the shared overlay scrollbar. The caller
/// keeps ownership of the actual `overflow_*_scroll` + `track_scroll`.
#[track_caller]
pub fn scroll_with_bar(
    content: impl IntoElement,
    handle: &ScrollHandle,
    popover: bool,
) -> Div {
    let bar = if popover {
        scrollbar_vertical_popover(handle)
    } else {
        scrollbar_vertical(handle)
    };
    div()
        .relative()
        .child(content)
        .child(div().absolute().inset_0().child(bar))
}
