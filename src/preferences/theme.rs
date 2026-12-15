//! Theme & Backdrop preferences page with visual theme swatch cards and palette editor.

use super::{
    Preferences,
    components::{
        BadgeTone, RowSpec, action_btn, reset_icon_btn, settings_group, settings_section,
        status_badge, value_pill,
    },
};
use crate::i18n::preferences as p;
use crate::model::AppSettings;
use crate::theme::{ColorRole, Palette, color as rgb};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{color_picker::ColorPicker, slider::Slider},
    prelude::FluentBuilder,
    *,
};

impl Preferences {
    pub(super) fn render_theme(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.settings.theme.palette;
        let defaults = AppSettings::default();
        let active = &self.settings.theme.active;
        let unsaved_custom = active == "自定义（未保存）";

        // Build theme preset list with resolved preview palettes.
        let mut entries: Vec<(String, &'static str, Palette)> = vec![
            (
                "浅色".to_owned(),
                p::THEME_LIGHT_SUBTITLE.get(),
                self.settings
                    .theme
                    .saved
                    .get("浅色")
                    .copied()
                    .unwrap_or_else(Palette::light),
            ),
            (
                "深色".to_owned(),
                p::THEME_DARK_SUBTITLE.get(),
                self.settings
                    .theme
                    .saved
                    .get("深色")
                    .copied()
                    .unwrap_or_else(Palette::dark),
            ),
        ];
        for (name, saved_palette) in &self.settings.theme.saved {
            if !matches!(name.as_str(), "浅色" | "深色") {
                entries.push((name.clone(), p::THEME_CUSTOM_SUBTITLE.get(), *saved_palette));
            }
        }

        let theme_cards = entries.into_iter().map(|(name, subtitle, preview)| {
            let selected = self.settings.theme.active == name;
            let select_name = name.clone();
            div()
                .id(SharedString::from(format!("theme-card-{name}")))
                .w(px(164.))
                .flex()
                .flex_col()
                .rounded(px(10.))
                .overflow_hidden()
                .border_1()
                .border_color(if selected {
                    rgb(palette.accent)
                } else {
                    palette.card_border()
                })
                .bg(palette.settings_card_bg())
                .cursor_pointer()
                .hover(|s| {
                    s.border_color(if selected {
                        rgb(palette.accent)
                    } else {
                        rgb(palette.muted)
                    })
                })
                .child(render_theme_wireframe(preview, selected))
                .child(
                    div()
                        .px_2p5()
                        .py_2()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .border_t_1()
                        .border_color(palette.divider())
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(rgb(palette.text))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.muted))
                                        .child(subtitle),
                                ),
                        )
                        .when(selected, |row| {
                            row.child(
                                div()
                                    .w(px(18.))
                                    .h(px(18.))
                                    .rounded_full()
                                    .bg(rgb(palette.accent))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        crate::ui::icon(IconName::Check)
                                            .size(px(11.))
                                            .text_color(rgb(palette.on_accent)),
                                    ),
                            )
                        }),
                )
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.select_theme(&select_name, window, cx);
                }))
        });

        let custom_selected = !matches!(active.as_str(), "浅色" | "深色")
            && self.settings.theme.saved.contains_key(active);

        let palette_grid = div()
            .flex()
            .flex_wrap()
            .gap_x_4()
            .gap_y_2()
            .children(
                self.theme_colors
                    .iter()
                    .zip(ColorRole::ALL)
                    .map(|((_, picker), (_, label))| {
                        div()
                            .w(px(310.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(7.))
                            .bg(palette.paper_header())
                            .border_1()
                            .border_color(palette.subtle_border())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette.text))
                                    .child(label.get()),
                            )
                            .child(ColorPicker::new(picker))
                    }),
            );

        let theme_picker_body = div()
            .px_4()
            .py_4()
            .flex()
            .flex_col()
            .gap_4()
            .when(self.is_highlighted("theme-presets"), |el| {
                el.bg(palette.accent_alpha(if palette.is_dark() { 0.14 } else { 0.08 }))
            })
            .child(div().flex().flex_wrap().gap_3().children(theme_cards))
            .when(unsaved_custom, |col| {
                col.child(
                    div().flex().items_center().gap_2().child(status_badge(
                        p::THEME_UNSAVED_HINT.get(),
                        BadgeTone::Warning,
                        palette,
                    )),
                )
            })
            .into_any_element();

        let customize_row = RowSpec::new(p::EDIT_COLORS.get())
            .control(
                action_btn(
                    "edit-theme",
                    if self.editing_theme {
                        p::COLLAPSE_COLORS.get()
                    } else {
                        p::EDIT_COLORS.get()
                    },
                )
                .on_click(cx.listener(|panel, _, _, cx| {
                    panel.editing_theme = !panel.editing_theme;
                    cx.notify();
                })),
            )
            .body(
                div()
                    .when(!self.editing_theme, |el| el.hidden())
                    .when(self.editing_theme, |el| {
                        el.flex()
                            .flex_col()
                            .gap_3()
                            .pt_1()
                            .child(palette_grid)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                crate::ui::TextField::new(&self.theme_name)
                                                    .surface_bg(),
                                            ),
                                    )
                                    .child(
                                        crate::ui::button_primary("save-theme", p::SAVE_THEME.get())
                                            .px_3()
                                            .min_h(px(28.))
                                            .text_xs()
                                            .on_click(cx.listener(|panel, _, _, cx| {
                                                let name = panel
                                                    .theme_name
                                                    .read(cx)
                                                    .value()
                                                    .to_string();
                                                match panel.settings.theme.save(&name) {
                                                    Ok(()) => {
                                                        panel.error = None;
                                                        panel.changed(cx);
                                                    }
                                                    Err(error) => {
                                                        panel.error = Some(error.into());
                                                        cx.notify();
                                                    }
                                                }
                                            })),
                                    )
                                    .when(custom_selected, |row| {
                                        row.child(
                                            crate::ui::button_danger(
                                                "delete-theme",
                                                p::DELETE_THEME.get(),
                                            )
                                            .px_3()
                                            .min_h(px(28.))
                                            .text_xs()
                                            .on_click(cx.listener(|panel, _, window, cx| {
                                                panel
                                                    .settings
                                                    .theme
                                                    .saved
                                                    .remove(&panel.settings.theme.active);
                                                panel.select_theme("浅色", window, cx);
                                            })),
                                        )
                                    }),
                            )
                    }),
            )
            .render(palette);

        // Backdrop image section
        let has_image = self.settings.background_image.is_some();
        let backdrop_row = RowSpec::new(p::BACKGROUND_IMAGE.get())
            .desc(p::BACKGROUND_IMAGE_DESC.get())
            .highlighted(self.is_highlighted("background-image"))
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        action_btn("choose-background-image", p::CHOOSE_IMAGE.get()).on_click(
                            cx.listener(|_, _, window, cx| {
                                let dialog = rfd::AsyncFileDialog::new()
                                    .set_parent(window)
                                    .set_title(p::CHOOSE_BACKGROUND_TITLE.get())
                                    .add_filter(
                                        p::IMAGE_FILTER.get(),
                                        &["png", "jpg", "jpeg", "webp", "bmp"],
                                    );
                                cx.spawn(async move |this, cx| {
                                    if let Some(file) = dialog.pick_file().await {
                                        let _ = this.update(cx, |panel, cx| {
                                            panel.settings.background_image =
                                                Some(file.path().to_path_buf());
                                            panel.changed(cx);
                                        });
                                    }
                                })
                                .detach();
                            }),
                        ),
                    )
                    .when(has_image, |actions| {
                        actions.child(
                            action_btn("remove-background-image", p::REMOVE_IMAGE.get()).on_click(
                                cx.listener(|panel, _, _, cx| {
                                    panel.settings.background_image = None;
                                    panel.changed(cx);
                                }),
                            ),
                        )
                    }),
            )
            .body(
                div()
                    .when(!has_image && self.background_image_error.is_none(), |el| el.hidden())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when_some(self.settings.background_image.as_ref(), |col, path| {
                        col.child(
                            div()
                                .px_2p5()
                                .py_1p5()
                                .rounded(px(6.))
                                .bg(palette.paper_header())
                                .border_1()
                                .border_color(palette.subtle_border())
                                .text_xs()
                                .font_family("Consolas")
                                .text_color(rgb(palette.muted))
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(path.display().to_string()),
                        )
                    })
                    .when_some(self.background_image_error.as_ref(), |col, error| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(rgb(palette.danger))
                                .child(error.clone()),
                        )
                    }),
            )
            .render(palette);

        let mut backdrop_rows = vec![backdrop_row];
        if has_image {
            backdrop_rows.push(
                RowSpec::new(p::IMAGE_OPACITY.get())
                    .desc(p::IMAGE_OPACITY_DESC.get())
                    .reset(
                        (self.settings.background_image_opacity
                            != defaults.background_image_opacity)
                            .then(|| {
                                reset_icon_btn("reset-backdrop-opacity", palette)
                                    .on_click(cx.listener(|panel, _, window, cx| {
                                        let default_opacity =
                                            AppSettings::default().background_image_opacity;
                                        panel.settings.background_image_opacity = default_opacity;
                                        panel.background_image_opacity.update(cx, |s, cx| {
                                            s.set_value(f32::from(default_opacity), window, cx);
                                        });
                                        panel.changed(cx);
                                    }))
                                    .into_any_element()
                            }),
                    )
                    .control(
                        div()
                            .w(px(210.))
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(value_pill(
                                format!("{}%", self.settings.background_image_opacity),
                                palette,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Slider::new(&self.background_image_opacity)),
                            ),
                    )
                    .render(palette),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap_7()
            .child(settings_section(
                p::SECTION_THEME_PRESETS.get(),
                Some(p::SECTION_THEME_PRESETS_DESC.get()),
                None,
                settings_group(vec![theme_picker_body, customize_row], palette),
                palette,
            ))
            .child(settings_section(
                p::SECTION_BACKDROP.get(),
                None,
                None,
                settings_group(backdrop_rows, palette),
                palette,
            ))
            .into_any_element()
    }
}

/// Miniature workspace wireframe previewing a palette's sidebar, surface, ink, and accent.
fn render_theme_wireframe(preview: Palette, _selected: bool) -> Div {
    div()
        .h(px(64.))
        .w_full()
        .bg(gpui_kit::rgb(preview.background))
        .p_2()
        .flex()
        .gap_1p5()
        .child(
            // Mini sidebar
            div()
                .w(px(34.))
                .h_full()
                .rounded(px(5.))
                .bg(preview.settings_sidebar_bg())
                .border_1()
                .border_color(gpui_kit::rgb(preview.border))
                .p_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .h(px(4.))
                        .w(px(20.))
                        .rounded_full()
                        .bg(gpui_kit::rgb(preview.accent)),
                )
                .child(
                    div()
                        .h(px(3.))
                        .w(px(16.))
                        .rounded_full()
                        .bg(gpui_kit::rgb(preview.muted))
                        .opacity(0.55),
                )
                .child(
                    div()
                        .h(px(3.))
                        .w(px(18.))
                        .rounded_full()
                        .bg(gpui_kit::rgb(preview.muted))
                        .opacity(0.35),
                ),
        )
        .child(
            // Mini document surface
            div()
                .flex_1()
                .h_full()
                .rounded(px(5.))
                .bg(gpui_kit::rgb(preview.surface))
                .border_1()
                .border_color(gpui_kit::rgb(preview.border))
                .p_1p5()
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .h(px(4.))
                                .w(px(54.))
                                .rounded_full()
                                .bg(gpui_kit::rgb(preview.text))
                                .opacity(0.85),
                        )
                        .child(
                            div()
                                .h(px(3.))
                                .w(px(76.))
                                .rounded_full()
                                .bg(gpui_kit::rgb(preview.muted))
                                .opacity(0.55),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .h(px(10.))
                                .w(px(44.))
                                .rounded(px(3.))
                                .bg(gpui_kit::rgb(preview.code_background)),
                        )
                        .child(
                            div()
                                .h(px(10.))
                                .w(px(20.))
                                .rounded(px(3.))
                                .bg(gpui_kit::rgb(preview.accent)),
                        ),
                ),
        )
}
