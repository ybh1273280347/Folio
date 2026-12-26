use gpui::{Div, InteractiveElement, ParentElement, Pixels, Point, Stateful, Styled, div, px};

/// One-based question number positioned relative to the annotated content.
pub fn question_badge(number: usize, position: Point<Pixels>) -> Stateful<Div> {
    div()
        .id(("question-badge", number))
        .absolute()
        .left(position.x)
        .top(position.y)
        .h(px(21.))
        .min_w(px(21.))
        .px(px(4.))
        .rounded_full()
        .rounded_bl(px(3.))
        .bg(gpui_kit::rgb(0x0786ff))
        .text_color(gpui_kit::rgb(0xffffff))
        .text_size(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(number.to_string())
}
