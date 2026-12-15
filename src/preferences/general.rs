//! General preferences page: language, link opening behavior, and interactive extension chips.

use super::{
    Preferences,
    components::{
        RowSpec, TypeScale, reset_icon_btn, segmented_control, settings_group, settings_section,
    },
};
use crate::i18n::{Locale, preferences as p};
use crate::model::{AppSettings, InternalLinkOpenTarget};
use crate::theme::color as rgb;
use gpui_kit::{assets::IconName, prelude::FluentBuilder, *};

impl Preferences {
    pub(super) fn render_general(&self, scale: TypeScale, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.settings.theme.palette;
        let defaults = AppSettings::default();

        let locale_options: Vec<(Locale, &'static str)> =
            Locale::ALL.iter().map(|&loc| (loc, loc.label())).collect();
        let locale_row = RowSpec::new(p::LANGUAGE_LABEL.get())
            .desc(p::LANGUAGE_DESC.get())
            .highlighted(self.is_highlighted("locale"))
            .reset((self.settings.locale != defaults.locale).then(|| {
                reset_icon_btn("reset-locale", palette)
                    .on_click(cx.listener(|panel, _, _, cx| {
                        panel.settings.locale = AppSettings::default().locale;
                        panel.changed(cx);
                    }))
                    .into_any_element()
            }))
            .control(segmented_control(
                "interface-locale",
                &locale_options,
                self.settings.locale,
                palette,
                scale,
                cx,
                |panel, next, _, cx| {
                    if panel.settings.locale != next {
                        panel.settings.locale = next;
                        panel.changed(cx);
                    }
                },
            ))
            .render(palette, scale);

        let link_options = [
            (InternalLinkOpenTarget::MainEditor, p::TARGET_MAIN_EDITOR.get()),
            (InternalLinkOpenTarget::SplitPane, p::TARGET_SPLIT_PANE.get()),
        ];
        let link_row = RowSpec::new(p::INTERNAL_LINK_TARGET.get())
            .desc(p::INTERNAL_LINK_TARGET_DESC.get())
            .highlighted(self.is_highlighted("internal-link-target"))
            .reset(
                (self.settings.internal_link_open_target != defaults.internal_link_open_target)
                    .then(|| {
                        reset_icon_btn("reset-link-target", palette)
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.settings.internal_link_open_target =
                                    AppSettings::default().internal_link_open_target;
                                panel.changed(cx);
                            }))
                            .into_any_element()
                    }),
            )
            .control(segmented_control(
                "internal-link-target",
                &link_options,
                self.settings.internal_link_open_target,
                palette,
                scale,
                cx,
                |panel, next, _, cx| {
                    if panel.settings.internal_link_open_target != next {
                        panel.settings.internal_link_open_target = next;
                        panel.changed(cx);
                    }
                },
            ))
            .render(palette, scale);

        let chips = (!self.settings.extra_text_extensions.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .children(self.settings.extra_text_extensions.iter().cloned().map(|ext| {
                    let remove_ext = ext.clone();
                    div()
                        .id(SharedString::from(format!("ext-chip-{ext}")))
                        .px_2()
                        .py(px(3.))
                        .rounded(px(6.))
                        .bg(palette.paper_header())
                        .border_1()
                        .border_color(palette.subtle_border())
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .font_family("Consolas")
                        .text_size(scale.base)
                        .text_color(rgb(palette.text))
                        .child(format!(".{ext}"))
                        .child(
                            div()
                                .id(SharedString::from(format!("remove-ext-{ext}")))
                                .w(px(16.))
                                .h(px(16.))
                                .rounded(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(rgb(palette.muted))
                                .hover(|s| s.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
                                .child(crate::ui::icon(IconName::X).size(px(10.5)))
                                .on_click(cx.listener(move |panel, _, window, cx| {
                                    panel
                                        .settings
                                        .extra_text_extensions
                                        .retain(|item| item != &remove_ext);
                                    let formatted = crate::files::format_extra_text_extensions(
                                        &panel.settings.extra_text_extensions,
                                    );
                                    panel.extra_text_extensions.update(cx, |input, cx| {
                                        input.set_value(formatted, window, cx);
                                    });
                                    panel.changed(cx);
                                })),
                        )
                }))
        });

        let ext_row = RowSpec::new(p::EXTRA_TEXT_EXTENSIONS.get())
            .desc(p::EXTRA_TEXT_EXTENSIONS_DESC.get())
            .highlighted(self.is_highlighted("extra-text-extensions"))
            .reset(
                (self.settings.extra_text_extensions != defaults.extra_text_extensions).then(|| {
                    reset_icon_btn("reset-extra-ext", palette)
                        .on_click(cx.listener(|panel, _, window, cx| {
                            panel.settings.extra_text_extensions =
                                AppSettings::default().extra_text_extensions;
                            panel.extra_text_extensions.update(cx, |input, cx| {
                                input.set_value(String::new(), window, cx);
                            });
                            panel.changed(cx);
                        }))
                        .into_any_element()
                }),
            )
            .body(
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        crate::ui::TextField::new(&self.extra_text_extensions)
                            .surface_bg()
                            .text_size(scale.base),
                    )
                    .when_some(chips, |col, chips_row| col.child(chips_row)),
            )
            .render(palette, scale);

        div()
            .flex()
            .flex_col()
            .gap_7()
            .child(settings_section(
                p::SECTION_GENERAL_APP.get(),
                None,
                None,
                settings_group(vec![locale_row], palette),
                palette,
                scale,
            ))
            .child(settings_section(
                p::SECTION_GENERAL_FILES.get(),
                None,
                None,
                settings_group(vec![link_row, ext_row], palette),
                palette,
                scale,
            ))
            .into_any_element()
    }
}
