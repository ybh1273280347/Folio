//! Editor preferences page: switches, line height mode, custom stepper, and live prose preview.

use super::{
    Preferences,
    components::{
        RowSpec, TypeScale, action_btn, reset_icon_btn, segmented_control, settings_group,
        settings_section, toggle_switch,
    },
    format_line_height, step_line_height,
};
use crate::i18n::preferences as p;
use crate::model::{AppSettings, MarkdownLineHeight};
use crate::theme::color as rgb;
use crate::ui::SPACING;
use gpui_kit::{base::StyledExt, prelude::FluentBuilder, *};

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineHeightChoice {
    Standard,
    Relaxed,
    Custom,
}

impl Preferences {
    pub(super) fn render_editor(&self, scale: TypeScale, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.settings.theme.palette;
        let defaults = AppSettings::default();

        let line_numbers_row = RowSpec::new(p::SHOW_LINE_NUMBERS.get())
            .desc(p::SHOW_LINE_NUMBERS_DESC.get())
            .highlighted(self.is_highlighted("show-line-numbers"))
            .reset(
                (self.settings.show_line_numbers != defaults.show_line_numbers).then(|| {
                    reset_icon_btn("reset-line-numbers", palette)
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.settings.show_line_numbers =
                                AppSettings::default().show_line_numbers;
                            panel.changed(cx);
                        }))
                        .into_any_element()
                }),
            )
            .control(
                toggle_switch("show-line-numbers", self.settings.show_line_numbers, palette)
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.settings.show_line_numbers = !panel.settings.show_line_numbers;
                        panel.changed(cx);
                    })),
            )
            .render(palette, scale);

        let smooth_caret_row = RowSpec::new(p::SMOOTH_CARET.get())
            .desc(p::SMOOTH_CARET_DESC.get())
            .highlighted(self.is_highlighted("smooth-caret"))
            .reset(
                (self.settings.smooth_caret != defaults.smooth_caret).then(|| {
                    reset_icon_btn("reset-smooth-caret", palette)
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.settings.smooth_caret = AppSettings::default().smooth_caret;
                            panel.changed(cx);
                        }))
                        .into_any_element()
                }),
            )
            .control(
                toggle_switch("smooth-caret", self.settings.smooth_caret, palette).on_click(
                    cx.listener(|panel, _, _, cx| {
                        panel.settings.smooth_caret = !panel.settings.smooth_caret;
                        panel.changed(cx);
                    }),
                ),
            )
            .render(palette, scale);

        let limit_width_row = RowSpec::new(p::LIMIT_LINE_WIDTH.get())
            .desc(p::LIMIT_LINE_WIDTH_DESC.get())
            .highlighted(self.is_highlighted("limit-line-width"))
            .reset(
                (self.settings.line_width_limited != defaults.line_width_limited).then(|| {
                    reset_icon_btn("reset-limit-width", palette)
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.settings.line_width_limited =
                                AppSettings::default().line_width_limited;
                            panel.changed(cx);
                        }))
                        .into_any_element()
                }),
            )
            .control(
                toggle_switch("limit-width", self.settings.line_width_limited, palette).on_click(
                    cx.listener(|panel, _, _, cx| {
                        panel.settings.line_width_limited = !panel.settings.line_width_limited;
                        panel.changed(cx);
                    }),
                ),
            )
            .render(palette, scale);

        let line_height_choice = match self.settings.markdown_line_height {
            MarkdownLineHeight::Standard => LineHeightChoice::Standard,
            MarkdownLineHeight::Relaxed => LineHeightChoice::Relaxed,
            MarkdownLineHeight::Custom(_) => LineHeightChoice::Custom,
        };
        let line_height_options = [
            (LineHeightChoice::Standard, p::LINE_HEIGHT_STANDARD.get()),
            (LineHeightChoice::Relaxed, p::LINE_HEIGHT_RELAXED.get()),
            (LineHeightChoice::Custom, p::LINE_HEIGHT_CUSTOM.get()),
        ];

        let custom_height_panel = match self.settings.markdown_line_height {
            MarkdownLineHeight::Custom(current) => Some(
                div()
                    .w_full()
                    .px(SPACING.inset_surface)
                    .py(SPACING.stack)
                    .rounded(px(8.))
                    .bg(palette.paper_header())
                    .border_1()
                    .border_color(palette.subtle_border())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.stack)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .text_size(scale.base)
                                    .font_medium()
                                    .text_color(rgb(palette.text))
                                    .child(p::LINE_HEIGHT_CUSTOM_LABEL.get()),
                            )
                            .child(
                                div()
                                    .text_size(scale.sub)
                                    .text_color(rgb(palette.muted))
                                    .child(p::LINE_HEIGHT_CUSTOM_DESC.get()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .flex_shrink_0()
                            .child(
                                action_btn("line-height-dec", "−", scale)
                                    .px(SPACING.inset_compact)
                                    .on_click(cx.listener(move |panel, _, window, cx| {
                                        let next = step_line_height(current, -0.05);
                                        panel.settings.markdown_line_height =
                                            MarkdownLineHeight::Custom(next);
                                        panel.line_height_input.update(cx, |input, cx| {
                                            input.set_value(format_line_height(next), window, cx);
                                        });
                                        panel.changed(cx);
                                    })),
                            )
                            .child(
                                div().w(px(76.)).child(
                                    crate::ui::TextField::new(&self.line_height_input)
                                        .surface_bg()
                                        .text_size(scale.base),
                                ),
                            )
                            .child(
                                action_btn("line-height-inc", "+", scale)
                                    .px(SPACING.inset_compact)
                                    .on_click(cx.listener(move |panel, _, window, cx| {
                                        let next = step_line_height(current, 0.05);
                                        panel.settings.markdown_line_height =
                                            MarkdownLineHeight::Custom(next);
                                        panel.line_height_input.update(cx, |input, cx| {
                                            input.set_value(format_line_height(next), window, cx);
                                        });
                                        panel.changed(cx);
                                    })),
                            ),
                    ),
            ),
            _ => None,
        };

        let preview_ratio = self
            .settings
            .markdown_line_height
            .ratio()
            .unwrap_or(crate::ui::MD_LINE_HEIGHT_RATIO);
        let preview_size = f32::from(self.settings.markdown_font_size).clamp(13., 18.);
        let line_height_preview = div()
            .w_full()
            .px(SPACING.inset_surface)
            .py(SPACING.stack)
            .rounded(px(8.))
            .bg(palette.paper_header())
            .border_1()
            .border_color(palette.subtle_border())
            .font_family(crate::ui::sans_font(&self.settings.markdown_font))
            .text_size(px(preview_size))
            .line_height(px(preview_size * preview_ratio))
            .text_color(rgb(palette.text))
            .child(p::LINE_HEIGHT_PREVIEW_TEXT.get());

        let line_height_row = RowSpec::new(p::LINE_HEIGHT_LABEL.get())
            .desc(p::LINE_HEIGHT_DESC.get())
            .highlighted(self.is_highlighted("line-height"))
            .reset(
                (self.settings.markdown_line_height != defaults.markdown_line_height).then(|| {
                    reset_icon_btn("reset-line-height", palette)
                        .on_click(cx.listener(|panel, _, _, cx| {
                            panel.settings.markdown_line_height =
                                AppSettings::default().markdown_line_height;
                            panel.changed(cx);
                        }))
                        .into_any_element()
                }),
            )
            .control(segmented_control(
                "line-height-mode",
                &line_height_options,
                line_height_choice,
                palette,
                scale,
                cx,
                |panel, choice, window, cx| {
                    panel.settings.markdown_line_height = match choice {
                        LineHeightChoice::Standard => MarkdownLineHeight::Standard,
                        LineHeightChoice::Relaxed => MarkdownLineHeight::Relaxed,
                        LineHeightChoice::Custom => {
                            let val = match panel.settings.markdown_line_height {
                                MarkdownLineHeight::Custom(v) => v,
                                _ => super::parse_line_height(
                                    &panel.line_height_input.read(cx).value(),
                                )
                                .unwrap_or(crate::ui::MD_LINE_HEIGHT_RATIO),
                            };
                            panel.line_height_input.update(cx, |input, cx| {
                                input.set_value(format_line_height(val), window, cx);
                            });
                            MarkdownLineHeight::Custom(val)
                        }
                    };
                    panel.changed(cx);
                },
            ))
            .body(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.stack)
                    .when_some(custom_height_panel, |col, panel| col.child(panel))
                    .child(line_height_preview),
            )
            .render(palette, scale);

        div()
            .flex()
            .flex_col()
            .gap(SPACING.section)
            .child(settings_section(
                p::SECTION_EDITOR_BEHAVIOR.get(),
                None,
                None,
                settings_group(vec![line_numbers_row, smooth_caret_row], palette),
                palette,
                scale,
            ))
            .child(settings_section(
                p::SECTION_EDITOR_LAYOUT.get(),
                None,
                None,
                settings_group(vec![limit_width_row, line_height_row], palette),
                palette,
                scale,
            ))
            .into_any_element()
    }
}
