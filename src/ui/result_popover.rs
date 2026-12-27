//! Presentation shared by anchored selection results.
use super::{FolioTooltipExt as _, RADIUS, SPACING};
use crate::theme::color as rgb;
use gpui_kit::{assets::IconName, *};

const WIDTH: f32 = 368.;

pub fn header(title: Div, actions: Div) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(SPACING.inline)
        .child(title)
        .child(
            actions
                .flex()
                .items_center()
                .gap(SPACING.inline_tight)
                .flex_shrink_0(),
        )
}

pub fn button(id: impl Into<ElementId>, icon: IconName, tip: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(24.))
        .rounded(RADIUS.chip)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(rgb(0x5b5b58))
        .hover(|s| s.bg(rgb(0xf2f3f5)))
        .active(|s| s.bg(rgb(super::PRESSED_BG)))
        .folio_tooltip("result-popover", tip)
        .child(super::icon(icon).size(px(13.)))
}

pub fn body(id: impl Into<ElementId>, scroll: &ScrollHandle, content: Div) -> Div {
    div()
        .relative()
        .child(
            content
                .id(id)
                .max_h(px(260.))
                .overflow_y_scroll()
                .track_scroll(scroll)
                .pr(px(16.))
                .flex()
                .flex_col()
                .gap(SPACING.inline),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .child(super::scrollbar_vertical_popover(scroll)),
        )
}

pub fn card(prefix: &'static str) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("{prefix}-card")))
        .w(px(WIDTH))
        .max_h(px(420.))
        .p(SPACING.inset)
        .rounded(RADIUS.card)
        .bg(rgb(0xffffff))
        .border_1()
        .border_color(rgb(0xe2e4e8))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(SPACING.inline)
        .occlude()
        .on_scroll(|_, _, cx| cx.stop_propagation())
}

pub fn place(
    prefix: &'static str,
    card: Stateful<Div>,
    anchor: Option<Point<Pixels>>,
    pane_size: Option<Size<Pixels>>,
) -> AnyElement {
    let animated = super::popover_enter(
        card,
        SharedString::from(format!("{prefix}-pop")),
        super::PopoverDirection::Down,
    );
    let host = match (anchor, pane_size) {
        (Some(anchor), Some(size)) => {
            let max_x = (size.width - px(WIDTH + 16.)).max(px(16.));
            let max_y = (size.height - px(280.)).max(px(16.));
            div()
                .absolute()
                .left(anchor.x.clamp(px(16.), max_x))
                .top(anchor.y.clamp(px(16.), max_y))
                .child(animated)
                .into_any_element()
        }
        // Without pane geometry the anchor is in window coordinates.
        (Some(anchor), None) => anchored()
            .position(anchor + point(px(8.), px(8.)))
            .child(animated)
            .into_any_element(),
        (None, _) => div()
            .absolute()
            .top(px(44.))
            .right(px(20.))
            .child(animated)
            .into_any_element(),
    };
    deferred(host).with_priority(2).into_any_element()
}
