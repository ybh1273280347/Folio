//! Keyboard shortcuts preferences page with live filter, grouped cards, and modern keycap badges.

use super::{
    Preferences,
    components::{
        BadgeTone, TypeScale, kbd_cap, reset_icon_btn, settings_group, settings_section,
        status_badge,
    },
};
use crate::i18n::preferences as p;
use crate::model::{AppSettings, SHORTCUT_DEFS};
use crate::theme::color as rgb;
use crate::ui::{RADIUS, SPACING};
use gpui_kit::{assets::IconName, base::StyledExt, prelude::FluentBuilder, *};

impl Preferences {
    pub(super) fn render_shortcuts(&self, scale: TypeScale, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.settings.theme.palette;
        let query = self.shortcut_filter_query.trim().to_ascii_lowercase();

        let filter_bar = div()
            .h(px(34.))
            .px(SPACING.inset)
            .rounded(RADIUS.control)
            .bg(palette.settings_card_bg())
            .border_1()
            .border_color(palette.card_border())
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(
                crate::ui::icon(IconName::Search)
                    .size(px(14.))
                    .text_color(rgb(palette.muted))
                    .flex_shrink_0(),
            )
            .child(
                div().flex_1().min_w_0().child(
                    gpui_kit::component::input::Input::new(&self.shortcut_filter)
                        .appearance(false)
                        .text_size(scale.base),
                ),
            )
            .when(!query.is_empty(), |bar| {
                bar.child(
                    div()
                        .id("clear-shortcut-filter")
                        .w(px(20.))
                        .h(px(20.))
                        .rounded(RADIUS.chip)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_color(rgb(palette.muted))
                        .hover(|s| s.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
                        .child(crate::ui::icon(IconName::X).size(px(11.5)))
                        .on_click(cx.listener(|panel, _, window, cx| {
                            panel.shortcut_filter_query.clear();
                            panel.shortcut_filter.update(cx, |input, cx| {
                                input.set_value(String::new(), window, cx);
                            });
                            cx.notify();
                        })),
                )
            });

        let mut categories: Vec<crate::i18n::BiText> = Vec::new();
        for def in SHORTCUT_DEFS {
            if !categories.contains(&def.category) {
                categories.push(def.category);
            }
        }

        let mut sections: Vec<Div> = Vec::new();
        for (cat_idx, cat) in categories.into_iter().enumerate() {
            let matching_defs: Vec<_> = SHORTCUT_DEFS
                .iter()
                .filter(|def| def.category == cat)
                .filter(|def| {
                    if query.is_empty() {
                        return true;
                    }
                    let current = self.settings.key_for(def.id);
                    let badge = AppSettings::format_key_badge(&current).to_ascii_lowercase();
                    def.label.zh.to_ascii_lowercase().contains(&query)
                        || def.label.en.to_ascii_lowercase().contains(&query)
                        || current.to_ascii_lowercase().contains(&query)
                        || badge.contains(&query)
                })
                .collect();

            if matching_defs.is_empty() {
                continue;
            }

            let rows: Vec<AnyElement> = matching_defs
                .into_iter()
                .map(|def| {
                    let id = def.id;
                    let current = self.settings.key_for(id);
                    let is_recording = self.recording == Some(id);
                    let is_modified = self.settings.keybindings.contains_key(id)
                        && current != def.default_key;
                    let conflict = SHORTCUT_DEFS
                        .iter()
                        .find(|other| {
                            other.id != id
                                && self
                                    .settings
                                    .key_for(other.id)
                                    .eq_ignore_ascii_case(&current)
                        })
                        .map(|other| other.label.get());

                    let formatted = AppSettings::format_key_badge(&current);
                    let key_parts: Vec<String> = formatted
                        .split('+')
                        .map(|part| part.trim().to_owned())
                        .filter(|part| !part.is_empty())
                        .collect();

                    div()
                        .mx(-SPACING.inset)
                        .px(SPACING.inset)
                        .py(SPACING.stack)
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.group_tight)
                        .hover(|s| s.bg(palette.paper_hover()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(scale.base)
                                        .text_color(rgb(palette.text))
                                        .child(def.label.get()),
                                )
                                .when(is_modified, |row| {
                                    row.child(
                                        reset_icon_btn(
                                            SharedString::from(format!("reset-key-{id}")),
                                            palette,
                                        )
                                        .on_click(cx.listener(
                                            move |panel, _, _, cx| {
                                                panel.settings.keybindings.remove(id);
                                                panel.recording = None;
                                                panel.changed(cx);
                                            },
                                        )),
                                    )
                                })
                                .when_some(conflict, |row, other| {
                                    row.child(status_badge(
                                        p::shortcut_conflict(other),
                                        BadgeTone::Warning,
                                        palette,
                                        scale,
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("record-key-{id}")))
                                .flex_shrink_0()
                                .min_h(px(30.))
                                .px(SPACING.inset_compact)
                                .py(SPACING.inline_tight)
                                .rounded(RADIUS.control)
                                .border_1()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(SPACING.inline_tight)
                                .when(is_recording, |badge| {
                                    badge
                                        .bg(palette.accent_alpha(if palette.is_dark() {
                                            0.20
                                        } else {
                                            0.10
                                        }))
                                        .border_color(rgb(palette.accent))
                                        .text_size(scale.base)
                                        .font_medium()
                                        .text_color(rgb(palette.accent))
                                        .child(p::PRESS_SHORTCUT_PROMPT.get())
                                })
                                .when(!is_recording, |badge| {
                                    badge
                                        .border_color(transparent_black())
                                        .hover(|s| {
                                            s.bg(rgb(palette.hover))
                                                .border_color(palette.subtle_border())
                                        })
                                        .active(|s| s.bg(rgb(palette.pressed)))
                                        .children(
                                            key_parts
                                                .into_iter()
                                                .map(|cap| kbd_cap(cap, palette, scale)),
                                        )
                                })
                                .on_click(cx.listener(move |panel, _, window, cx| {
                                    panel.recording = if panel.recording == Some(id) {
                                        None
                                    } else {
                                        Some(id)
                                    };
                                    window.focus(&panel.focus, cx);
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                })
                .collect();

            sections.push(settings_section(
                cat.get(),
                (cat_idx == 0 && query.is_empty()).then(|| p::SHORTCUTS_HINT.get()),
                None,
                settings_group(rows, palette),
                palette,
                scale,
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap(SPACING.group)
            .child(filter_bar)
            .when(sections.is_empty(), |col| {
                col.child(
                    div()
                        .py(SPACING.page)
                        .text_center()
                        .text_size(scale.sub)
                        .text_color(rgb(palette.muted))
                        .child(p::SHORTCUTS_EMPTY.get()),
                )
            })
            .children(sections)
            .into_any_element()
    }
}
