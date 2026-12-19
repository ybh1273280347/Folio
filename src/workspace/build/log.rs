//! Read-only foreground build output with selection and clipboard copy.
use crate::theme::color as rgb;
use crate::ui::SPACING;
use gpui_kit::{assets::IconName, component::text::TextView, *};

pub(super) fn panel(
    logs: String,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let scroll = window
        .use_keyed_state("build-log-scroll", cx, |_, _| ScrollHandle::new())
        .read(cx)
        .clone();
    let copied = logs.clone();
    div()
        .id("build-log")
        .size_full()
        .min_w_0()
        .flex()
        .flex_col()
        .bg(rgb(0xffffff))
        .border_l_1()
        .border_color(gpui_kit::rgb(crate::theme::palette().divider))
        .overflow_hidden()
        .font_family("Consolas")
        .text_xs()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .px(SPACING.inset)
                .py(SPACING.stack_tight)
                .child(crate::i18n::media::BUILD_LOG_TITLE.get())
                .child(
                    div()
                        .flex()
                        .gap(SPACING.inline)
                        .child(
                            crate::ui::button_secondary("copy-build-log", crate::i18n::media::BUILD_LOG_COPY_ALL.get()).on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copied.clone(),
                                    ));
                                },
                            ),
                        )
                        .child(crate::ui::control("close-logs", IconName::Close).on_click(close)),
                ),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(
                    div()
                        .id("build-log-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .p(SPACING.inset)
                        .pr(px(16.))
                        .child(
                            TextView::markdown("build-log-text", format!("````text\n{logs}\n````"))
                                .selectable(true),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(crate::ui::scrollbar_vertical(&scroll)),
                ),
        )
        .into_any_element()
}
