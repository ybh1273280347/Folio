//! Typography preferences page using precision steppers, clear code rows, and live previews.

use super::{
    Preferences,
    components::{
        RowSpec, TypeScale, advanced_fold, reset_icon_btn, settings_group, settings_section,
        settings_select, stepper,
    },
};
use crate::i18n::preferences as p;
use crate::model::{
    AppSettings, BODY_FONT_SIZE, CJK_FONT_SCALE, CODE_FONT_SCALE, INTERFACE_FONT_SIZE,
    MATH_FONT_SCALE, monospace_family,
};
use crate::theme::color as rgb;
use crate::ui::SPACING;
use gpui_kit::*;

impl Preferences {
    pub(super) fn render_fonts(
        &self,
        scale: TypeScale,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let settings = &self.settings;
        let palette = settings.theme.palette;
        let defaults = AppSettings::default();

        // --- Surface Fonts (Select + Precision Stepper) ---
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
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().w(px(196.)).child(settings_select(&self.interface_font, palette, scale)))
                    .child(stepper(
                        "step-interface-size",
                        format!("{} px", settings.interface_font_size),
                        settings.interface_font_size > *INTERFACE_FONT_SIZE.start(),
                        settings.interface_font_size < *INTERFACE_FONT_SIZE.end(),
                        palette,
                        scale,
                        cx,
                        |panel, _, cx| {
                            panel.settings.interface_font_size = panel
                                .settings
                                .interface_font_size
                                .saturating_sub(1)
                                .max(*INTERFACE_FONT_SIZE.start());
                            panel.changed(cx);
                        },
                        |panel, _, cx| {
                            panel.settings.interface_font_size = panel
                                .settings
                                .interface_font_size
                                .saturating_add(1)
                                .min(*INTERFACE_FONT_SIZE.end());
                            panel.changed(cx);
                        },
                    )),
            )
            .render(palette, scale);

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
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().w(px(196.)).child(settings_select(&self.markdown_font, palette, scale)))
                    .child(stepper(
                        "step-markdown-size",
                        format!("{} px", settings.markdown_font_size),
                        settings.markdown_font_size > *BODY_FONT_SIZE.start(),
                        settings.markdown_font_size < *BODY_FONT_SIZE.end(),
                        palette,
                        scale,
                        cx,
                        |panel, _, cx| {
                            panel.settings.markdown_font_size = panel
                                .settings
                                .markdown_font_size
                                .saturating_sub(1)
                                .max(*BODY_FONT_SIZE.start());
                            panel.changed(cx);
                        },
                        |panel, _, cx| {
                            panel.settings.markdown_font_size = panel
                                .settings
                                .markdown_font_size
                                .saturating_add(1)
                                .min(*BODY_FONT_SIZE.end());
                            panel.changed(cx);
                        },
                    )),
            )
            .render(palette, scale);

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
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().w(px(196.)).child(settings_select(&self.ai_font, palette, scale)))
                    .child(stepper(
                        "step-ai-size",
                        format!("{} px", settings.ai_font_size),
                        settings.ai_font_size > *BODY_FONT_SIZE.start(),
                        settings.ai_font_size < *BODY_FONT_SIZE.end(),
                        palette,
                        scale,
                        cx,
                        |panel, _, cx| {
                            panel.settings.ai_font_size = panel
                                .settings
                                .ai_font_size
                                .saturating_sub(1)
                                .max(*BODY_FONT_SIZE.start());
                            panel.changed(cx);
                        },
                        |panel, _, cx| {
                            panel.settings.ai_font_size = panel
                                .settings
                                .ai_font_size
                                .saturating_add(1)
                                .min(*BODY_FONT_SIZE.end());
                            panel.changed(cx);
                        },
                    )),
            )
            .render(palette, scale);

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
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().w(px(196.)).child(settings_select(&self.editor_font, palette, scale)))
                    .child(stepper(
                        "step-editor-size",
                        format!("{} px", settings.editor_font_size),
                        settings.editor_font_size > *BODY_FONT_SIZE.start(),
                        settings.editor_font_size < *BODY_FONT_SIZE.end(),
                        palette,
                        scale,
                        cx,
                        |panel, _, cx| {
                            panel.settings.editor_font_size = panel
                                .settings
                                .editor_font_size
                                .saturating_sub(1)
                                .max(*BODY_FONT_SIZE.start());
                            panel.changed(cx);
                        },
                        |panel, _, cx| {
                            panel.settings.editor_font_size = panel
                                .settings
                                .editor_font_size
                                .saturating_add(1)
                                .min(*BODY_FONT_SIZE.end());
                            panel.changed(cx);
                        },
                    )),
            )
            .body(
                div()
                    .px(SPACING.inset_surface)
                    .py(SPACING.stack)
                    .rounded(px(8.))
                    .bg(palette.paper_header())
                    .border_1()
                    .border_color(palette.subtle_border())
                    .font_family(monospace_family(&settings.editor_font).to_owned())
                    .text_size(px(settings.editor_font_size as f32))
                    .text_color(rgb(palette.text))
                    .child(p::EDITOR_FONT_SAMPLE.get()),
            )
            .render(palette, scale);

        // --- Shared Code & Math Typography (separate clean rows, no duplicate labels) ---
        let inline_code_row = RowSpec::new(p::INLINE_CODE_FONT.get())
            .desc(p::INLINE_CODE_DESC.get())
            .highlighted(self.is_highlighted("font-code-inline"))
            .reset(
                (settings.inline_code_font != defaults.inline_code_font
                    || (settings.inline_code_scale - defaults.inline_code_scale).abs() > 1e-4)
                    .then(|| {
                        reset_icon_btn("reset-inline-code", palette)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                let def = AppSettings::default();
                                panel.settings.inline_code_font = def.inline_code_font;
                                panel.settings.inline_code_scale = def.inline_code_scale;
                                panel.changed(cx);
                                let next = panel.settings.clone();
                                panel.sync(&next, window, cx);
                            }))
                            .into_any_element()
                    }),
            )
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().w(px(196.)).child(settings_select(&self.inline_code_font, palette, scale)))
                    .child(stepper(
                        "step-inline-code-scale",
                        format!("{:.1}%", settings.inline_code_scale * 100.),
                        settings.inline_code_scale > *CODE_FONT_SCALE.start() + 1e-4,
                        settings.inline_code_scale < *CODE_FONT_SCALE.end() - 1e-4,
                        palette,
                        scale,
                        cx,
                        |panel, _, cx| {
                            let next = ((panel.settings.inline_code_scale - 0.025) * 40.).round() / 40.;
                            panel.settings.inline_code_scale =
                                next.clamp(*CODE_FONT_SCALE.start(), *CODE_FONT_SCALE.end());
                            panel.changed(cx);
                        },
                        |panel, _, cx| {
                            let next = ((panel.settings.inline_code_scale + 0.025) * 40.).round() / 40.;
                            panel.settings.inline_code_scale =
                                next.clamp(*CODE_FONT_SCALE.start(), *CODE_FONT_SCALE.end());
                            panel.changed(cx);
                        },
                    )),
            )
            .render(palette, scale);

        let md_size = px(settings.markdown_font_size as f32);
        let preview_style = crate::ui::apply_inline_code_style(
            gpui_kit::base::text::TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx)),
            crate::ui::inline_code_style(settings, md_size),
        )
            .with_code_block(crate::ui::block_code_style(settings, md_size));

        let block_code_row = RowSpec::new(p::BLOCK_CODE_FONT.get())
            .desc(p::BLOCK_CODE_DESC.get())
            .highlighted(self.is_highlighted("font-code-block"))
            .reset(
                (settings.block_code_font != defaults.block_code_font
                    || (settings.block_code_scale - defaults.block_code_scale).abs() > 1e-4)
                    .then(|| {
                        reset_icon_btn("reset-block-code", palette)
                            .on_click(cx.listener(|panel, _, window, cx| {
                                let def = AppSettings::default();
                                panel.settings.block_code_font = def.block_code_font;
                                panel.settings.block_code_scale = def.block_code_scale;
                                panel.changed(cx);
                                let next = panel.settings.clone();
                                panel.sync(&next, window, cx);
                            }))
                            .into_any_element()
                    }),
            )
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(div().w(px(196.)).child(settings_select(&self.block_code_font, palette, scale)))
                    .child(stepper(
                        "step-block-code-scale",
                        format!("{:.1}%", settings.block_code_scale * 100.),
                        settings.block_code_scale > *CODE_FONT_SCALE.start() + 1e-4,
                        settings.block_code_scale < *CODE_FONT_SCALE.end() - 1e-4,
                        palette,
                        scale,
                        cx,
                        |panel, _, cx| {
                            let next = ((panel.settings.block_code_scale - 0.025) * 40.).round() / 40.;
                            panel.settings.block_code_scale =
                                next.clamp(*CODE_FONT_SCALE.start(), *CODE_FONT_SCALE.end());
                            panel.changed(cx);
                        },
                        |panel, _, cx| {
                            let next = ((panel.settings.block_code_scale + 0.025) * 40.).round() / 40.;
                            panel.settings.block_code_scale =
                                next.clamp(*CODE_FONT_SCALE.start(), *CODE_FONT_SCALE.end());
                            panel.changed(cx);
                        },
                    )),
            )
            .body(
                div()
                    .px(SPACING.inset_surface)
                    .py(SPACING.stack)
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
            )
            .render(palette, scale);

        // --- Advanced: Math & CJK Fallback ---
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
            .control(div().w(px(210.)).child(settings_select(&self.math_font, palette, scale)))
            .body(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.group)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .text_size(scale.base)
                                    .text_color(rgb(palette.muted))
                                    .child(p::INLINE_MATH_SCALE.get()),
                            )
                            .child(stepper(
                                "step-inline-math",
                                format!("{:.1}×", settings.inline_math_scale),
                                settings.inline_math_scale > *MATH_FONT_SCALE.start() + 1e-4,
                                settings.inline_math_scale < *MATH_FONT_SCALE.end() - 1e-4,
                                palette,
                                scale,
                                cx,
                                |panel, _, cx| {
                                    let next = ((panel.settings.inline_math_scale - 0.1) * 10.).round() / 10.;
                                    panel.settings.inline_math_scale =
                                        next.clamp(*MATH_FONT_SCALE.start(), *MATH_FONT_SCALE.end());
                                    panel.changed(cx);
                                },
                                |panel, _, cx| {
                                    let next = ((panel.settings.inline_math_scale + 0.1) * 10.).round() / 10.;
                                    panel.settings.inline_math_scale =
                                        next.clamp(*MATH_FONT_SCALE.start(), *MATH_FONT_SCALE.end());
                                    panel.changed(cx);
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .text_size(scale.base)
                                    .text_color(rgb(palette.muted))
                                    .child(p::BLOCK_MATH_SCALE.get()),
                            )
                            .child(stepper(
                                "step-block-math",
                                format!("{:.1}×", settings.math_scale),
                                settings.math_scale > *MATH_FONT_SCALE.start() + 1e-4,
                                settings.math_scale < *MATH_FONT_SCALE.end() - 1e-4,
                                palette,
                                scale,
                                cx,
                                |panel, _, cx| {
                                    let next = ((panel.settings.math_scale - 0.1) * 10.).round() / 10.;
                                    panel.settings.math_scale =
                                        next.clamp(*MATH_FONT_SCALE.start(), *MATH_FONT_SCALE.end());
                                    panel.changed(cx);
                                },
                                |panel, _, cx| {
                                    let next = ((panel.settings.math_scale + 0.1) * 10.).round() / 10.;
                                    panel.settings.math_scale =
                                        next.clamp(*MATH_FONT_SCALE.start(), *MATH_FONT_SCALE.end());
                                    panel.changed(cx);
                                },
                            )),
                    ),
            )
            .render(palette, scale);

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
                    .gap(SPACING.inline)
                    .child(div().w(px(196.)).child(settings_select(&self.cjk_fallback_font, palette, scale)))
                    .child(stepper(
                        "step-cjk-scale",
                        format!("{:.0}%", settings.cjk_font_scale * 100.),
                        settings.cjk_font_scale > *CJK_FONT_SCALE.start() + 1e-4,
                        settings.cjk_font_scale < *CJK_FONT_SCALE.end() - 1e-4,
                        palette,
                        scale,
                        cx,
                        |panel, _, cx| {
                            let next = ((panel.settings.cjk_font_scale - 0.02) * 50.).round() / 50.;
                            panel.settings.cjk_font_scale =
                                next.clamp(*CJK_FONT_SCALE.start(), *CJK_FONT_SCALE.end());
                            panel.changed(cx);
                        },
                        |panel, _, cx| {
                            let next = ((panel.settings.cjk_font_scale + 0.02) * 50.).round() / 50.;
                            panel.settings.cjk_font_scale =
                                next.clamp(*CJK_FONT_SCALE.start(), *CJK_FONT_SCALE.end());
                            panel.changed(cx);
                        },
                    )),
            )
            .body(
                div()
                    .px(SPACING.inset_surface)
                    .py(SPACING.stack)
                    .rounded(px(8.))
                    .bg(palette.paper_header())
                    .border_1()
                    .border_color(palette.subtle_border())
                    .text_size(scale.base)
                    .text_color(rgb(palette.text))
                    .child(p::FALLBACK_FONT_SAMPLE.get()),
            )
            .render(palette, scale);

        let advanced_typography = advanced_fold(
            "typography-advanced-fold",
            self.typography_advanced_open,
            vec![math_row, cjk_row],
            palette,
            scale,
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
            .gap(SPACING.section)
            .child(settings_section(
                p::SECTION_SURFACE_FONTS.get(),
                Some(p::SECTION_SURFACE_FONTS_DESC.get()),
                None,
                settings_group(
                    vec![interface_row, markdown_row, ai_row, editor_row],
                    palette,
                ),
                palette,
                scale,
            ))
            .child(settings_section(
                p::SECTION_SHARED_TYPOGRAPHY.get(),
                Some(p::SECTION_SHARED_TYPOGRAPHY_DESC.get()),
                None,
                settings_group(
                    vec![inline_code_row, block_code_row, advanced_typography],
                    palette,
                ),
                palette,
                scale,
            ))
            .into_any_element()
    }
}
