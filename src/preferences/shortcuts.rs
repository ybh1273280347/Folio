//! Keyboard shortcuts preferences page with grouped cards and modern keycap badges.

use super::{
    Preferences,
    components::{
        BadgeTone, kbd_cap, reset_icon_btn, settings_group, settings_section, status_badge,
    },
};
use crate::i18n::preferences as p;
use crate::model::{AppSettings, SHORTCUT_DEFS};
use crate::theme::color as rgb;
use gpui_kit::{base::StyledExt, prelude::FluentBuilder, *};

impl Preferences {
    pub(super) fn render_shortcuts(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.settings.theme.palette;
        let mut categories: Vec<crate::i18n::BiText> = Vec::new();
        for def in SHORTCUT_DEFS {
            if !categories.contains(&def.category) {
                categories.push(def.category);
            }
        }

        let sections = categories.into_iter().enumerate().map(|(cat_idx, cat)| {
            let rows: Vec<AnyElement> = SHORTCUT_DEFS
                .iter()
                .filter(|def| def.category == cat)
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
                        .px_4()
                        .py_2p5()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .hover(|s| s.bg(palette.paper_hover()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(13.5))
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
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("record-key-{id}")))
                                .flex_shrink_0()
                                .min_h(px(28.))
                                .px_2()
                                .py_1()
                                .rounded(px(7.))
                                .border_1()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap_1()
                                .when(is_recording, |badge| {
                                    badge
                                        .bg(palette.accent_alpha(if palette.is_dark() {
                                            0.20
                                        } else {
                                            0.10
                                        }))
                                        .border_color(rgb(palette.accent))
                                        .text_xs()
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
                                                .map(|cap| kbd_cap(cap, palette)),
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

            settings_section(
                cat.get(),
                (cat_idx == 0).then(|| p::SHORTCUTS_HINT.get()),
                None,
                settings_group(rows, palette),
                palette,
            )
        });

        div()
            .flex()
            .flex_col()
            .gap_7()
            .children(sections)
            .into_any_element()
    }
}
