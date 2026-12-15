//! Typography preferences page: surface fonts, code/math typography, and CJK fallback.

use super::{
    Preferences,
    components::{
        RowSpec, advanced_fold, reset_icon_btn, settings_group, settings_section, value_pill,
    },
};
use crate::i18n::preferences as p;
use crate::model::{AppSettings, monospace_family};
use crate::theme::color as rgb;
use gpui_kit::{
    base::StyledExt,
    component::{
        select::{SearchableVec, Select, SelectState},
        slider::{Slider, SliderState},
    },
    *,
};

impl Preferences {
    pub(super) fn render_fonts(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let settings = &self.settings;
        let palette = settings.theme.palette;
        let defaults = AppSettings::default();
        let [interface_size, editor_size, markdown_size, ai_size] = &self.sizes;

        let font_control = |family: &Entity<SelectState<SearchableVec<String>>>,
                            slider: &Entity<SliderState>,
                            size_px: u8| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().w(px(190.)).child(Select::new(family).w_full()))
                .child(value_pill(format!("{size_px} px"), palette))
                .child(div().w(px(104.)).child(Slider::new(slider)))
        };

        let interface_row = RowSpec::new(p::FONT_INTERFACE.get())
            .desc(p::FONT_INTERFACE_DESC.get())
            .highlighted(self.is_highlighted("font-interface"))
            .reset(
                (settings.interface_font != defaults.interface_font
                    || settings.interface_font_size != defaults.interface_font_size)
                    .then(|| {
                        reset_icon_btn("reset-font-interface", palette)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                let def = AppSettings::default();
                                panel.settings.interface_font = def.interface_font;
                                panel.settings.interface_font_size = def.interface_font_size;
                                panel.changed(cx);
                                let next = panel.settings.clone();
                                panel.sync(&next, window, cx);
                            }))
                            .into_any_element()
                    }),
            )
            .control(font_control(
                &self.interface_font,
                interface_size,
                settings.interface_font_size,
            ))
            .render(palette);

        let markdown_row = RowSpec::new(p::FONT_MARKDOWN.get())
            .desc(p::FONT_MARKDOWN_DESC.get())
            .highlighted(self.is_highlighted("font-markdown"))
            .reset(
                (settings.markdown_font != defaults.markdown_font
                    || settings.markdown_font_size != defaults.markdown_font_size)
                    .then(|| {
                        reset_icon_btn("reset-font-markdown", palette)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                let def = AppSettings::default();
                                panel.settings.markdown_font = def.markdown_font;
                                panel.settings.markdown_font_size = def.markdown_font_size;
                                panel.changed(cx);
                                let next = panel.settings.clone();
                                panel.sync(&next, window, cx);
                            }))
                            .into_any_element()
                    }),
            )
            .control(font_control(
                &self.markdown_font,
                markdown_size,
                settings.markdown_font_size,
            ))
            .render(palette);

        let ai_row = RowSpec::new(p::FONT_AI.get())
            .desc(p::FONT_AI_DESC.get())
            .highlighted(self.is_highlighted("font-ai"))
            .reset(
                (settings.ai_font != defaults.ai_font
                    || settings.ai_font_size != defaults.ai_font_size)
                    .then(|| {
                        reset_icon_btn("reset-font-ai", palette)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                let def = AppSettings::default();
                                panel.settings.ai_font = def.ai_font;
                                panel.settings.ai_font_size = def.ai_font_size;
                                panel.changed(cx);
                                let next = panel.settings.clone();
                                panel.sync(&next, window, cx);
                            }))
                            .into_any_element()
                    }),
            )
            .control(font_control(&self.ai_font, ai_size, settings.ai_font_size))
            .render(palette);

        let editor_row = RowSpec::new(p::FONT_EDITOR.get())
            .desc(p::FONT_EDITOR_DESC.get())
            .highlighted(self.is_highlighted("font-editor"))
            .reset(
                (settings.editor_font != defaults.editor_font
                    || settings.editor_font_size != defaults.editor_font_size)
                    .then(|| {
                        reset_icon_btn("reset-font-editor", palette)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                let def = AppSettings::default();
                                panel.settings.editor_font = def.editor_font;
                                panel.settings.editor_font_size = def.editor_font_size;
                                panel.changed(cx);
                                let next = panel.settings.clone();
                                panel.sync(&next, window, cx);
                            }))
                            .into_any_element()
                    }),
            )
            .control(font_control(
                &self.editor_font,
                editor_size,
                settings.editor_font_size,
            ))
            .body(
                div()
                    .px_3()
                    .py_2p5()
                    .rounded(px(8.))
                    .bg(palette.paper_header())
                    .border_1()
                    .border_color(palette.subtle_border())
                    .font_family(monospace_family(&settings.editor_font).to_owned())
                    .text_size(px(settings.editor_font_size as f32))
                    .text_color(rgb(palette.text))
                    .child(p::EDITOR_FONT_SAMPLE.get()),
            )
            .render(palette);

        let terminal_row = RowSpec::new(p::FONT_TERMINAL.get())
            .desc(p::FONT_TERMINAL_DESC.get())
            .highlighted(self.is_highlighted("font-terminal"))
            .reset(
                (settings.terminal.font_family != defaults.terminal.font_family
                    || settings.terminal.font_size != defaults.terminal.font_size)
                    .then(|| {
                        reset_icon_btn("reset-font-terminal", palette)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                let def = AppSettings::default().terminal;
                                panel.settings.terminal.font_family = def.font_family;
                                panel.settings.terminal.font_size = def.font_size;
                                panel.changed(cx);
                                let next = panel.settings.clone();
                                panel.sync(&next, window, cx);
                            }))
                            .into_any_element()
                    }),
            )
            .control(font_control(
                &self.terminal_font_family,
                &self.terminal_font_size,
                settings.terminal.font_size,
            ))
            .render(palette);

        // Shared code typography + live Markdown preview
        let md_size = px(settings.markdown_font_size as f32);
        let preview_style =
            gpui_kit::base::text::TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx))
                .with_inline_code_style(crate::ui::inline_code_style(settings, md_size))
                .with_code_block(crate::ui::block_code_style(settings, md_size));

        let code_modified = settings.inline_code_font != defaults.inline_code_font
            || settings.block_code_font != defaults.block_code_font
            || (settings.inline_code_scale - defaults.inline_code_scale).abs() > 1e-4
            || (settings.block_code_scale - defaults.block_code_scale).abs() > 1e-4;

        let code_row = RowSpec::new(p::INLINE_CODE_FONT.get())
            .desc(p::SECTION_SHARED_TYPOGRAPHY_DESC.get())
            .highlighted(self.is_highlighted("font-code-shared"))
            .reset(code_modified.then(|| {
                reset_icon_btn("reset-code-fonts", palette)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        let def = AppSettings::default();
                        panel.settings.inline_code_font = def.inline_code_font;
                        panel.settings.block_code_font = def.block_code_font;
                        panel.settings.inline_code_scale = def.inline_code_scale;
                        panel.settings.block_code_scale = def.block_code_scale;
                        panel.changed(cx);
                        let next = panel.settings.clone();
                        panel.sync(&next, window, cx);
                    }))
                    .into_any_element()
            }))
            .body(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_medium()
                                                    .text_color(rgb(palette.muted))
                                                    .child(p::INLINE_CODE_FONT.get()),
                                            )
                                            .child(value_pill(
                                                format!("{:.1}%", settings.inline_code_scale * 100.),
                                                palette,
                                            )),
                                    )
                                    .child(Select::new(&self.inline_code_font).w_full())
                                    .child(Slider::new(&self.inline_code_scale)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_medium()
                                                    .text_color(rgb(palette.muted))
                                                    .child(p::BLOCK_CODE_FONT.get()),
                                            )
                                            .child(value_pill(
                                                format!("{:.1}%", settings.block_code_scale * 100.),
                                                palette,
                                            )),
                                    )
                                    .child(Select::new(&self.block_code_font).w_full())
                                    .child(Slider::new(&self.block_code_scale)),
                            ),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2p5()
                            .rounded(px(8.))
                            .bg(palette.paper_header())
                            .border_1()
                            .border_color(palette.subtle_border())
                            .font_family(crate::ui::sans_font(&settings.markdown_font))
                            .text_size(md_size)
                            .child(
                                gpui_kit::base::text::markdown(p::MARKDOWN_FONT_SAMPLE.get())
                                    .style(preview_style),
                            ),
                    ),
            )
            .render(palette);

        // Advanced: Math font & scales + CJK fallback
        let math_modified = settings.math_font != defaults.math_font
            || (settings.inline_math_scale - defaults.inline_math_scale).abs() > 1e-4
            || (settings.math_scale - defaults.math_scale).abs() > 1e-4;
        let math_row = RowSpec::new(p::MATH_FONT_LABEL.get())
            .desc(p::MATH_FONT_DESC.get())
            .highlighted(self.is_highlighted("font-math"))
            .reset(math_modified.then(|| {
                reset_icon_btn("reset-math-fonts", palette)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        let def = AppSettings::default();
                        panel.settings.math_font = def.math_font;
                        panel.settings.inline_math_scale = def.inline_math_scale;
                        panel.settings.math_scale = def.math_scale;
                        panel.changed(cx);
                        let next = panel.settings.clone();
                        panel.sync(&next, window, cx);
                    }))
                    .into_any_element()
            }))
            .control(div().w(px(210.)).child(Select::new(&self.math_font).w_full()))
            .body(
                div()
                    .flex()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(palette.muted))
                                            .child(p::INLINE_MATH_SCALE.get()),
                                    )
                                    .child(value_pill(
                                        format!("{:.1}×", settings.inline_math_scale),
                                        palette,
                                    )),
                            )
                            .child(Slider::new(&self.inline_math_scale)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(palette.muted))
                                            .child(p::BLOCK_MATH_SCALE.get()),
                                    )
                                    .child(value_pill(
                                        format!("{:.1}×", settings.math_scale),
                                        palette,
                                    )),
                            )
                            .child(Slider::new(&self.math_scale)),
                    ),
            )
            .render(palette);

        let cjk_modified = settings.cjk_fallback_font != defaults.cjk_fallback_font
            || (settings.cjk_font_scale - defaults.cjk_font_scale).abs() > 1e-4;
        let cjk_row = RowSpec::new(p::CJK_FALLBACK_LABEL.get())
            .desc(p::CJK_FALLBACK_DESC.get())
            .highlighted(self.is_highlighted("font-cjk-fallback"))
            .reset(cjk_modified.then(|| {
                reset_icon_btn("reset-cjk-fallback", palette)
                    .on_click(cx.listener(|panel, _, window, cx| {
                        let def = AppSettings::default();
                        panel.settings.cjk_fallback_font = def.cjk_fallback_font;
                        panel.settings.cjk_font_scale = def.cjk_font_scale;
                        panel.changed(cx);
                        let next = panel.settings.clone();
                        panel.sync(&next, window, cx);
                    }))
                    .into_any_element()
            }))
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(190.)).child(Select::new(&self.cjk_fallback_font).w_full()))
                    .child(value_pill(
                        format!("{:.0}%", settings.cjk_font_scale * 100.),
                        palette,
                    ))
                    .child(div().w(px(104.)).child(Slider::new(&self.cjk_font_scale))),
            )
            .body(
                div()
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .bg(palette.paper_header())
                    .border_1()
                    .border_color(palette.subtle_border())
                    .text_sm()
                    .text_color(rgb(palette.text))
                    .child(p::FALLBACK_FONT_SAMPLE.get()),
            )
            .render(palette);

        let advanced_typography = advanced_fold(
            "typography-advanced-fold",
            self.typography_advanced_open,
            vec![math_row, cjk_row],
            palette,
            window,
            cx,
            |panel, cx| {
                panel.typography_advanced_open = !panel.typography_advanced_open;
                cx.notify();
            },
        );

        div()
            .flex()
            .flex_col()
            .gap_7()
            .child(settings_section(
                p::SECTION_SURFACE_FONTS.get(),
                Some(p::SECTION_SURFACE_FONTS_DESC.get()),
                None,
                settings_group(
                    vec![
                        interface_row,
                        markdown_row,
                        ai_row,
                        editor_row,
                        terminal_row,
                    ],
                    palette,
                ),
                palette,
            ))
            .child(settings_section(
                p::SECTION_SHARED_TYPOGRAPHY.get(),
                None,
                None,
                settings_group(vec![code_row, advanced_typography], palette),
                palette,
            ))
            .into_any_element()
    }
}
