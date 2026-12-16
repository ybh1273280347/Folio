//! General preferences page: language and link opening behavior.

use super::{
    Preferences,
    components::{
        RowSpec, TypeScale, reset_icon_btn, segmented_control, settings_group, settings_section,
    },
};
use crate::i18n::{Locale, preferences as p};
use crate::model::{AppSettings, InternalLinkOpenTarget};
use crate::ui::SPACING;
use gpui_kit::*;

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

        div()
            .flex()
            .flex_col()
            .gap(SPACING.section)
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
                settings_group(vec![link_row], palette),
                palette,
                scale,
            ))
            .into_any_element()
    }
}
