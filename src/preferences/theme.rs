//! Theme & Backdrop preferences page with visual theme swatch cards and grouped palette editor.

use super::{
    Preferences,
    components::{
        BadgeTone, RowSpec, TypeScale, action_btn, reset_icon_btn, settings_group,
        settings_section, settings_slider, status_badge, value_pill,
    },
};
use crate::i18n::preferences as p;
use crate::model::AppSettings;
use crate::theme::{ColorRole, Palette, color as rgb};
use crate::ui::{RADIUS, SPACING};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::color_picker::ColorPicker,
    prelude::FluentBuilder,
    *,
};

const PALETTE_GROUPS: &[(crate::i18n::BiText, &[ColorRole])] = &[
    (
        p::PALETTE_GROUP_SURFACES,
        &[
            ColorRole::Background,
            ColorRole::Surface,
            ColorRole::Code,
            ColorRole::Terminal,
            ColorRole::Selection,
        ],
    ),
    (
        p::PALETTE_GROUP_INK,
        &[
            ColorRole::Text,
            ColorRole::Muted,
            ColorRole::Border,
            ColorRole::Divider,
            ColorRole::Danger,
        ],
    ),
    (
        p::PALETTE_GROUP_INTERACTION,
        &[
            ColorRole::Accent,
            ColorRole::OnAccent,
            ColorRole::Hover,
            ColorRole::Pressed,
        ],
    ),
];

impl Preferences {
    fn request_theme_delete(&mut self, name: &str, cx: &mut Context<Self>) {
        self.theme_delete_name = Some(name.to_owned());
        self.theme_delete_open = true;
        cx.notify();
    }

    pub(super) fn render_theme(
        &self,
        scale: TypeScale,
        window_width: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.settings.theme.palette;
        let defaults = AppSettings::default();
        let active = &self.settings.theme.active;
        let unsaved_custom = active == "自定义（未保存）";

        let mut entries: Vec<(String, &'static str, Palette, bool)> = vec![
            (
                "浅色".to_owned(),
                p::THEME_LIGHT_SUBTITLE.get(),
                self.settings
                    .theme
                    .saved
                    .get("浅色")
                    .copied()
                    .unwrap_or_else(Palette::light),
                false,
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
                false,
            ),
        ];
        for (name, saved_palette) in &self.settings.theme.saved {
            if !matches!(name.as_str(), "浅色" | "深色") {
                entries.push((
                    name.clone(),
                    p::THEME_CUSTOM_SUBTITLE.get(),
                    *saved_palette,
                    true,
                ));
            }
        }
        let theme_cards = entries.into_iter().map(|(name, subtitle, preview, is_custom)| {
            let selected = self.settings.theme.active == name;
            let select_name = name.clone();
            let delete_name = name.clone();
            div()
                .id(SharedString::from(format!("theme-card-{name}")))
                .w_full()
                .flex()
                .flex_col()
                .rounded(RADIUS.card)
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
                .child(render_theme_wireframe(preview))
                .child(
                    div()
                        .px(SPACING.inset)
                        .py(SPACING.stack_tight)
                        .rounded_b(RADIUS.card)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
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
                                        .text_size(scale.base)
                                        .font_semibold()
                                        .text_color(rgb(palette.text))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_size(scale.group)
                                        .text_color(rgb(palette.muted))
                                        .child(subtitle),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .when(is_custom, |actions| {
                                    actions.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "quick-delete-theme-{delete_name}"
                                            )))
                                            .w(px(22.))
                                            .h(px(22.))
                                            .rounded(RADIUS.chip)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(rgb(palette.muted))
                                            .hover(|s| {
                                                s.bg(palette.danger_surface())
                                                    .text_color(rgb(palette.danger))
                                            })
                                            .child(crate::ui::icon(IconName::Trash).size(px(12.)))
                                            .on_click(cx.listener(move |panel, _, _, cx| {
                                                cx.stop_propagation();
                                                panel.request_theme_delete(&delete_name, cx);
                                            })),
                                    )
                                })
                                .when(selected, |actions| {
                                    actions.child(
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
                        ),
                )
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.select_theme(&select_name, window, cx);
                }))
        });

        let custom_selected = !matches!(active.as_str(), "浅色" | "深色")
            && self.settings.theme.saved.contains_key(active);

        let palette_groups = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(SPACING.group_tight)
            .children(PALETTE_GROUPS.iter().map(|(group_label, roles)| {
                let items = roles.iter().filter_map(|&target_role| {
                    let (_, picker) = self
                        .theme_colors
                        .iter()
                        .find(|(role, _)| std::mem::discriminant(role) == std::mem::discriminant(&target_role))?;
                    let (_, label) = ColorRole::ALL
                        .iter()
                        .find(|(role, _)| std::mem::discriminant(role) == std::mem::discriminant(&target_role))?;
                    let hex = palette.get(target_role);
                    Some(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .px(SPACING.inset)
                            .py(SPACING.stack_tight)
                            .rounded(RADIUS.control)
                            .bg(palette.paper_header())
                            .border_1()
                            .border_color(palette.subtle_border())
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(scale.base)
                                            .text_color(rgb(palette.text))
                                            .child(label.get()),
                                    )
                                    .child(
                                        div()
                                            .font_family("Consolas")
                                            .text_size(scale.group)
                                            .text_color(rgb(palette.muted))
                                            .child(format!("#{hex:06X}")),
                                    ),
                            )
                            .child(ColorPicker::new(picker)),
                    )
                });
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .text_size(scale.group)
                            .font_medium()
                            .text_color(rgb(palette.muted))
                            .child(group_label.get()),
                    )
                    .child(div().w_full().grid().grid_cols(2).gap(SPACING.stack).children(items))
            }));

        let theme_picker_body = div()
            .pt(SPACING.inline)
            .pb(SPACING.inset_surface)
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .when(self.is_highlighted("theme-presets"), |el| {
                el.mx(-SPACING.inset)
                    .px(SPACING.inset)
                    .rounded(RADIUS.control)
                    .bg(palette.accent_alpha(if palette.is_dark() { 0.16 } else { 0.09 }))
            })
            .child(
                div()
                    .w_full()
                    .grid()
                    .when(window_width < px(1000.), |el| el.grid_cols(2))
                    .when(window_width >= px(1000.), |el| el.grid_cols(3))
                    .gap(SPACING.stack)
                    .children(theme_cards),
            )
            .when(unsaved_custom, |col| {
                col.child(
                    div().flex().items_center().gap(SPACING.inline).child(status_badge(
                        p::THEME_UNSAVED_HINT.get(),
                        BadgeTone::Warning,
                        palette,
                        scale,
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
                    scale,
                )
                .on_click(cx.listener(|panel, _, _, cx| {
                    panel.editing_theme = !panel.editing_theme;
                    cx.notify();
                })),
            )
            .body(
                div()
                    .w_full()
                    .when(!self.editing_theme, |el| el.hidden())
                    .when(self.editing_theme, |el| {
                        el.flex()
                            .flex_col()
                            .gap(SPACING.group_tight)
                            .pt(SPACING.inline_tight)
                            .child(palette_groups)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .child(
                                                crate::ui::TextField::new(&self.theme_name)
                                                    .surface_bg()
                                                    .text_size(scale.base),
                                            ),
                                    )
                                    .child(
                                        crate::ui::button_primary("save-theme", p::SAVE_THEME.get())
                                            .h(px(32.))
                                            .text_size(scale.base)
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
                                            .h(px(32.))
                                            .text_size(scale.base)
                                            .on_click(cx.listener(|panel, _, _, cx| {
                                                let name = panel.settings.theme.active.clone();
                                                panel.request_theme_delete(&name, cx);
                                            })),
                                        )
                                    }),
                            )
                    }),
            )
            .render(palette, scale);

        let has_image = self.settings.background_image.is_some();
        let backdrop_row = RowSpec::new(p::BACKGROUND_IMAGE.get())
            .desc(p::BACKGROUND_IMAGE_DESC.get())
            .highlighted(self.is_highlighted("background-image"))
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .child(
                        action_btn("choose-background-image", p::CHOOSE_IMAGE.get(), scale)
                            .on_click(cx.listener(|_, _, window, cx| {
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
                            })),
                    )
                    .when(has_image, |actions| {
                        actions.child(
                            action_btn("remove-background-image", p::REMOVE_IMAGE.get(), scale)
                                .on_click(cx.listener(|panel, _, _, cx| {
                                    panel.settings.background_image = None;
                                    panel.changed(cx);
                                })),
                        )
                    }),
            )
            .body(
                div()
                    .when(!has_image && self.background_image_error.is_none(), |el| {
                        el.hidden()
                    })
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .when_some(self.settings.background_image.as_ref(), |col, path| {
                        col.child(
                            div()
                                .px(SPACING.inset)
                                .py(SPACING.stack_tight)
                                .rounded(RADIUS.control)
                                .bg(palette.paper_header())
                                .border_1()
                                .border_color(palette.subtle_border())
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    crate::ui::icon(IconName::Image)
                                        .size(px(14.))
                                        .text_color(rgb(palette.muted))
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .font_family("Consolas")
                                        .text_size(scale.sub)
                                        .text_color(rgb(palette.muted))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(path.display().to_string()),
                                ),
                        )
                    })
                    .when_some(self.background_image_error.as_ref(), |col, error| {
                        col.child(
                            div()
                                .text_size(scale.sub)
                                .text_color(rgb(palette.danger))
                                .child(error.clone()),
                        )
                    }),
            )
            .render(palette, scale);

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
                            .w(px(236.))
                            .flex()
                            .items_center()
                            .gap(SPACING.stack)
                            .child(value_pill(
                                format!("{}%", self.settings.background_image_opacity),
                                palette,
                                scale,
                            ))
                            .child(div().flex_1().min_w_0().child(settings_slider(
                                &self.background_image_opacity,
                                palette,
                                cx,
                            ))),
                    )
                    .render(palette, scale),
            );
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(SPACING.section)
            .child(settings_section(
                p::SECTION_THEME_PRESETS.get(),
                Some(p::SECTION_THEME_PRESETS_DESC.get()),
                None,
                settings_group(vec![theme_picker_body, customize_row], palette),
                palette,
                scale,
            ))
            .child(settings_section(
                p::SECTION_BACKDROP.get(),
                None,
                None,
                settings_group(backdrop_rows, palette),
                palette,
                scale,
            ))
            .into_any_element()
    }
}

/// Miniature workspace wireframe previewing a palette's sidebar, surface, ink, and accent.
fn render_theme_wireframe(preview: Palette) -> Div {
    div()
        .h(px(68.))
        .w_full()
        .rounded_t(RADIUS.card)
        .bg(gpui_kit::rgb(preview.background))
        .p(SPACING.inset_compact)
        .flex()
        .gap(SPACING.inline)
        .child(
            div()
                .w(px(38.))
                .h_full()
                .rounded(RADIUS.chip)
                .bg(preview.settings_sidebar_bg())
                .border_1()
                .border_color(gpui_kit::rgb(preview.border))
                .p(SPACING.inset_compact)
                .flex()
                .flex_col()
                .gap(SPACING.inline_tight)
                .child(
                    div()
                        .h(px(4.))
                        .w(px(22.))
                        .rounded_full()
                        .bg(gpui_kit::rgb(preview.accent)),
                )
                .child(
                    div()
                        .h(px(3.))
                        .w(px(18.))
                        .rounded_full()
                        .bg(gpui_kit::rgb(preview.muted))
                        .opacity(0.55),
                )
                .child(
                    div()
                        .h(px(3.))
                        .w(px(20.))
                        .rounded_full()
                        .bg(gpui_kit::rgb(preview.muted))
                        .opacity(0.35),
                ),
        )
        .child(
            div()
                .flex_1()
                .h_full()
                .rounded(RADIUS.chip)
                .bg(gpui_kit::rgb(preview.surface))
                .border_1()
                .border_color(gpui_kit::rgb(preview.border))
                .p(SPACING.inset_compact)
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACING.inline_tight)
                        .child(
                            div()
                                .h(px(4.))
                                .w(px(62.))
                                .rounded_full()
                                .bg(gpui_kit::rgb(preview.text))
                                .opacity(0.85),
                        )
                        .child(
                            div()
                                .h(px(3.))
                                .w(px(88.))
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
                                .h(px(11.))
                                .w(px(52.))
                                .rounded(RADIUS.chip)
                                .bg(gpui_kit::rgb(preview.code_background)),
                        )
                        .child(
                            div()
                                .h(px(11.))
                                .w(px(22.))
                                .rounded(RADIUS.chip)
                                .bg(gpui_kit::rgb(preview.accent)),
                        ),
                ),
        )
}
