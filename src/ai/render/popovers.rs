//! Pending extension UI, slash command menu, model picker, and toast popovers.

use super::super::*;
use crate::ui::{RADIUS, SPACING};
use folio_ui::DropdownSearchField;

impl ChatPane {
    pub(super) fn render_pending_ui(
        &self,
        pending: &PendingExtensionUi,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let typo = AiTypography::from_settings(&self.settings);
        let warn_bg = mix_color(palette.surface, palette.accent, 0.08);
        let card = || {
            div()
                .mx(SPACING.stack)
                .mb(SPACING.inline)
                .p(SPACING.inset)
                .rounded(RADIUS.card)
                .border_1()
                .border_color(gpui_kit::rgb(palette.accent))
                .bg(warn_bg)
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .text_size(typo.sm)
                        .font_semibold()
                        .text_color(gpui_kit::rgb(palette.text))
                        .child(crate::ui::icon(IconName::ShieldAlert).w(px(13.)).h(px(13.)))
                        .child(pending.title.clone()),
                )
        };

        let card = match &pending.kind {
            PendingUiKind::Confirm(content) => {
                return self.render_confirmation(pending, content, palette, typo, window, cx);
            }
            PendingUiKind::Select { options } => card().child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(SPACING.inline)
                    .children(options.iter().enumerate().map(|(idx, opt)| {
                        let choice = opt.clone();
                        crate::ui::button_secondary(("ext-opt", idx), opt.clone())
                            .text_size(typo.sm)
                            .min_h(px(26.))
                            .px(SPACING.inset)
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                pane.respond_select(choice.clone(), cx);
                            }))
                    }))
                    .child(
                        crate::ui::button("ext-select-cancel", crate::i18n::common::CANCEL.get())
                            .text_size(typo.sm)
                            .min_h(px(26.))
                            .px(SPACING.inset)
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.cancel_pending_ext(cx);
                            })),
                    ),
            ),
            PendingUiKind::TextInput {
                placeholder,
                multiline,
            } => {
                let is_multi = *multiline;
                card()
                    .when(!placeholder.is_empty() && is_multi, |c| {
                        c.child(
                            div()
                                .text_size(typo.sm)
                                .text_color(gpui_kit::rgb(palette.muted))
                                .child(placeholder.clone()),
                        )
                    })
                    .child(if is_multi {
                        crate::ui::TextAreaField::new(&self.ext_textarea)
                            .h(px(80.))
                            .text_size(typo.sm)
                            .into_any_element()
                    } else {
                        crate::ui::TextField::new(&self.ext_input)
                            .compact()
                            .text_size(typo.sm)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(SPACING.inline)
                            .child(
                                crate::ui::button_secondary(
                                    "ext-input-cancel",
                                    crate::i18n::common::CANCEL.get(),
                                )
                                .text_size(typo.sm)
                                .min_h(px(26.))
                                .px(SPACING.inset)
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.cancel_pending_ext(cx);
                                })),
                            )
                            .child(
                                crate::ui::button_primary(
                                    "ext-input-submit",
                                    crate::i18n::common::SUBMIT.get(),
                                )
                                .text_size(typo.sm)
                                .min_h(px(26.))
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    pane.submit_pending_ext_text(is_multi, cx);
                                })),
                            ),
                    )
            }
        };
        crate::ui::popover_enter(card, "ai-pending-ui-pop", crate::ui::PopoverDirection::Up)
            .into_any_element()
    }

    pub(super) fn render_slash_popover(
        &self,
        items: Vec<SlashItem>,
        palette: Palette,
        ui_font: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = items.len();
        let active_idx = self.slash_index.min(count.saturating_sub(1));
        let typo = AiTypography::from_settings(&self.settings);
        let sel_bg = mix_color(
            palette.hover,
            palette.accent,
            if palette.is_dark() { 0.14 } else { 0.08 },
        );
        let _ = window;
        div()
            .relative()
            .w_full()
            .rounded(RADIUS.card)
            .border_1()
            .border_color(subtle_border(palette.border))
            .bg(gpui_kit::rgb(palette.surface))
            .shadow(popover_shadow(palette.is_dark()))
            .font_family(ui_font)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("ai-slash-popover")
                    .track_scroll(&self.slash_scroll)
                    .w_full()
                    .max_h(px(268.))
                    .overflow_y_scroll()
                    // 4px popover padding keeps inner menu rows concentric: 12 - 4 = 8.
                    .p(SPACING.inline_tight)
                    .pr(px(10.))
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .children(items.into_iter().enumerate().map(|(idx, item)| {
                let selected = idx == active_idx;
                let item_click = item.clone();
                let icon_box_bg = if selected {
                    mix_color(
                        palette.surface,
                        palette.accent,
                        if palette.is_dark() { 0.22 } else { 0.12 },
                    )
                } else {
                    gpui_kit::rgb(palette.background)
                };
                div()
                    .id(("ai-slash-item", idx))
                    .px(SPACING.inset_compact)
                    .py(SPACING.inline)
                    .rounded(RADIUS.control)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .when(selected, |row| row.bg(sel_bg))
                    .when(!selected, |row| {
                        row.hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                    })
                    .on_click(cx.listener(move |pane, _, window, cx| {
                        pane.execute_slash_item(item_click.clone(), window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(22.))
                                    .rounded(RADIUS.chip)
                                    .flex_shrink_0()
                                    .bg(icon_box_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        crate::ui::icon(item.icon)
                                            .w(px(12.))
                                            .h(px(12.))
                                            .text_color(gpui_kit::rgb(if selected {
                                                palette.accent
                                            } else {
                                                palette.muted
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(typo.sm)
                                    .font_medium()
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .flex_shrink_0()
                                    .child(item.title),
                            )
                            .when(!item.subtitle.is_empty(), |row| {
                                row.child(
                                    div()
                                        .text_size(typo.sm)
                                        .text_color(gpui_kit::rgb(palette.muted))
                                        .text_ellipsis()
                                        .child(item.subtitle),
                                )
                            }),
                    )
            })),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(crate::ui::scrollbar_vertical_popover(&self.slash_scroll)),
            )
            .with_animation(
                ("ai-slash-pop", self.slash_anim_gen),
                Animation::new(Duration::from_millis(145)).with_easing(ease_out_quint()),
                |el, t| el.opacity(t).mb(px((1. - t) * -6.)),
            )
            .into_any_element()
    }

    pub(super) fn render_model_popover(
        &self,
        palette: Palette,
        ui_font: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let model_scroll = window
            .use_keyed_state(("ai-model-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let think_scroll = window
            .use_keyed_state(("ai-think-scroll", cx.entity_id()), cx, |_, _| {
                ScrollHandle::new()
            })
            .read(cx)
            .clone();
        let typo = AiTypography::from_settings(&self.settings);
        let search_q = self
            .model_search_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let session = self.session.borrow();
        let current_id = session.current_model.as_ref().map(|m| m.id.as_str());
        let supports_thinking = session.current_model.as_ref().is_none_or(|m| m.reasoning);

        let mut models: Vec<(bool, ModelInfo)> = self
            .session
            .borrow()
            .available_models
            .iter()
            .filter(|m| {
                search_q.is_empty()
                    || m.name.to_ascii_lowercase().contains(&search_q)
                    || m.id.to_ascii_lowercase().contains(&search_q)
                    || m.provider.to_ascii_lowercase().contains(&search_q)
            })
            .cloned()
            .map(|m| {
                let key = format!("{}/{}", m.provider, m.id);
                let fav = self.favorite_models.contains(&key);
                (fav, m)
            })
            .collect();
        models.sort_by_key(|(fav, _)| !*fav);

        let sel_bg = mix_color(
            palette.hover,
            palette.accent,
            if palette.is_dark() { 0.16 } else { 0.09 },
        );

        div()
            .id("ai-model-popover")
            .w_full()
            .h(px(292.))
            .rounded(RADIUS.card)
            .border_1()
            .border_color(subtle_border(palette.border))
            .bg(gpui_kit::rgb(palette.surface))
            .shadow(popover_shadow(palette.is_dark()))
            .font_family(ui_font.clone())
            .overflow_hidden()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .border_b_1()
                    .border_color(subtle_border(palette.divider))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .border_r_1()
                            .border_color(subtle_border(palette.divider))
                            .p(SPACING.inset_compact)
                            .child(
                                DropdownSearchField::new(&self.model_search_input)
                                    .font_family(ui_font.clone())
                                    .text_size(typo.sm),
                            ),
                    )
                    .child(
                        div()
                            .w(px(136.))
                            .flex_shrink_0()
                            .px(SPACING.inset)
                            .py(SPACING.inline)
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .text_size(typo.xs)
                                    .font_semibold()
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .child("Effort"),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .border_r_1()
                            .border_color(subtle_border(palette.divider))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .id("ai-model-list")
                                            .size_full()
                                            .overflow_y_scroll()
                                            .track_scroll(&model_scroll)
                                            // 4px list padding keeps inner rows concentric: 12 - 4 = 8.
                                            .p(SPACING.inline_tight)
                                            .pr(px(10.))
                                            .flex()
                                            .flex_col()
                                            .gap(SPACING.inline_tight)
                                    .when(models.is_empty(), |list| {
                                        list.child(
                                            div()
                                                .px(SPACING.inset)
                                                .py(SPACING.group_tight)
                                                .text_size(typo.sm)
                                                .text_color(gpui_kit::rgb(palette.muted))
                                                .child(
                                                    if self
                                                        .session
                                                        .borrow()
                                                        .available_models
                                                        .is_empty()
                                                    {
                                                        crate::i18n::ai::NO_MODELS_AVAILABLE.get()
                                                    } else {
                                                        crate::i18n::ai::NO_MATCHING_MODELS.get()
                                                    },
                                                ),
                                        )
                                    })
                                    .children(models.into_iter().enumerate().map(
                                        |(idx, (fav, m))| {
                                            let selected = current_id == Some(m.id.as_str());
                                            let provider = m.provider.clone();
                                            let model_id = m.id.clone();
                                            let fav_key = format!("{}/{}", m.provider, m.id);
                                            let full_name = m.name.clone();
                                            div()
                                                .id(("ai-model-row", idx))
                                                .w_full()
                                                .min_w_0()
                                                .px(SPACING.inset_compact)
                                                .py(SPACING.inline)
                                                .rounded(RADIUS.control)
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(SPACING.inline)
                                                .when(selected, |r| r.bg(sel_bg))
                                                .when(!selected, |r| {
                                                    r.hover(move |s| {
                                                        s.bg(gpui_kit::rgb(palette.hover))
                                                    })
                                                })
                                                .tooltip(move |window, cx| {
                                                    Tooltip::new(full_name.clone())
                                                        .build(window, cx)
                                                })
                                                .on_click(cx.listener(move |pane, _, _, cx| {
                                                    if let Some(client) =
                                                        &pane.session.borrow().client
                                                    {
                                                        let _ =
                                                            client.set_model(&provider, &model_id);
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(SPACING.inline)
                                                        .min_w_0()
                                                        .flex_1()
                                                        .overflow_hidden()
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .flex()
                                                                .items_center()
                                                                .child(render_model_icon(
                                                                    Some(&m),
                                                                    px(13.),
                                                                    if selected {
                                                                        palette.accent
                                                                    } else {
                                                                        palette.muted
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .flex_1()
                                                                .overflow_hidden()
                                                                .whitespace_nowrap()
                                                                .text_size(typo.sm)
                                                                .font_medium()
                                                                .text_color(gpui_kit::rgb(
                                                                    palette.text,
                                                                ))
                                                                .text_ellipsis()
                                                                .child(m.name),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(SPACING.inline_tight)
                                                        .flex_shrink_0()
                                                        .when(selected, |r| {
                                                            r.child(
                                                                crate::ui::icon(IconName::Check)
                                                                    .w(px(12.))
                                                                    .h(px(12.))
                                                                    .text_color(gpui_kit::rgb(
                                                                        palette.accent,
                                                                    )),
                                                            )
                                                        })
                                                        .child(
                                                            div()
                                                                .id(("ai-model-fav", idx))
                                                                .size(px(20.))
                                                                .rounded(RADIUS.chip)
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .text_color(gpui_kit::rgb(if fav {
                                                                    palette.accent
                                                                } else {
                                                                    palette.muted
                                                                }))
                                                                .opacity(if fav {
                                                                    1.0
                                                                } else {
                                                                    0.45
                                                                })
                                                                .hover(move |s| {
                                                                    s.opacity(1.0).bg(
                                                                        gpui_kit::rgb(
                                                                            palette.pressed,
                                                                        ),
                                                                    )
                                                                })
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    |_, _, cx| {
                                                                        cx.stop_propagation();
                                                                    },
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |pane, _, _, cx| {
                                                                        pane.toggle_favorite_model(
                                                                            &fav_key, cx,
                                                                        );
                                                                        cx.stop_propagation();
                                                                    },
                                                                ))
                                                                .child(
                                                                    crate::ui::icon(IconName::Star)
                                                                        .w(px(11.))
                                                                        .h(px(11.)),
                                                                ),
                                                        ),
                                                )
                                        },
                                    )),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .child(crate::ui::scrollbar_vertical_popover(&model_scroll)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(136.))
                            .flex_shrink_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .id("ai-think-list")
                                            .size_full()
                                            .overflow_y_scroll()
                                            .track_scroll(&think_scroll)
                                            // 4px list padding keeps inner rows concentric: 12 - 4 = 8.
                                            .p(SPACING.inline_tight)
                                            .pr(px(10.))
                                            .flex()
                                            .flex_col()
                                            .gap(SPACING.inline_tight)
                                    .when(!supports_thinking, |col| {
                                        col.child(
                                            div()
                                                .px(SPACING.inset_compact)
                                                .py(SPACING.stack_tight)
                                                .text_size(typo.xs)
                                                .text_color(gpui_kit::rgb(palette.muted))
                                                .child(
                                                    crate::i18n::ai::MODEL_NO_THINKING_LEVEL.get(),
                                                ),
                                        )
                                    })
                                    .when(supports_thinking, |col| {
                                        col.children(
                                            self.session
                                                .borrow()
                                                .thinking_levels
                                                .iter()
                                                .enumerate()
                                                .map(|(idx, lvl)| {
                                                    let checked =
                                                        self.session.borrow().current_thinking
                                                            == *lvl;
                                                    let lvl_set = lvl.clone();
                                                    div()
                                                        .id(("ai-think-row", idx))
                                                        .px(SPACING.inset_compact)
                                                        .py(SPACING.inline)
                                                        .rounded(RADIUS.control)
                                                        .cursor_pointer()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap(SPACING.inline)
                                                        .when(checked, |r| r.bg(sel_bg))
                                                        .when(!checked, |r| {
                                                            r.hover(move |s| {
                                                                s.bg(gpui_kit::rgb(palette.hover))
                                                            })
                                                        })
                                                        .on_click(cx.listener(
                                                            move |pane, _, _, cx| {
                                                                pane.session
                                                                    .borrow_mut()
                                                                    .set_thinking(&lvl_set);
                                                                pane.model_popover_open = false;
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(
                                                            div()
                                                                .text_size(typo.sm)
                                                                .font_medium()
                                                                .text_color(gpui_kit::rgb(
                                                                    palette.text,
                                                                ))
                                                                .child(thinking_short_label(lvl)),
                                                        )
                                                        .when(checked, |r| {
                                                            r.child(
                                                                crate::ui::icon(IconName::Check)
                                                                    .w(px(12.))
                                                                    .h(px(12.))
                                                                    .text_color(gpui_kit::rgb(
                                                                        palette.accent,
                                                                    )),
                                                            )
                                                        })
                                                }),
                                        )
                                    }),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .child(crate::ui::scrollbar_vertical_popover(&think_scroll)),
                                    ),
                            ),
                    ),
            )
            .with_animation(
                ("ai-model-pop", self.model_popover_anim_gen),
                Animation::new(Duration::from_millis(145)).with_easing(ease_out_quint()),
                |el, t| el.opacity(t).mb(px((1. - t) * -6.)),
            )
            .into_any_element()
    }

    pub(super) fn render_toast_popover(
        &self,
        msg: String,
        is_err: bool,
        palette: Palette,
        ui_font: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let typo = AiTypography::from_settings(&self.settings);
        div()
            .id("ai-toast-popover")
            .w_full()
            .px(SPACING.inset)
            .py(SPACING.stack_tight)
            .rounded(RADIUS.card)
            .border_1()
            .border_color(if is_err {
                gpui_kit::rgb(palette.danger)
            } else {
                subtle_border(palette.border)
            })
            .bg(gpui_kit::rgb(palette.surface))
            .shadow(popover_shadow(palette.is_dark()))
            .font_family(ui_font)
            .flex()
            .items_center()
            .justify_between()
            .gap(SPACING.inline)
            .text_size(typo.sm)
            .text_color(gpui_kit::rgb(if is_err {
                palette.danger
            } else {
                palette.text
            }))
            .child(div().min_w_0().text_ellipsis().child(msg))
            .child(
                div()
                    .id("ai-toast-close")
                    .size(px(18.))
                    .rounded(RADIUS.chip)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(gpui_kit::rgb(palette.muted))
                    .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                    .on_click(cx.listener(|pane, _, _, cx| {
                        pane.toast = None;
                        cx.notify();
                    }))
                    .child(crate::ui::icon(IconName::Close).w(px(11.)).h(px(11.))),
            )
            .with_animation(
                ("ai-toast-pop", self.toast_anim_gen),
                Animation::new(Duration::from_millis(140)).with_easing(ease_out_quint()),
                |el, t| el.opacity(t).mb(px((1. - t) * -6.)),
            )
            .into_any_element()
    }
}