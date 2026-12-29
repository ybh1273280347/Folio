//! Bottom prompt composer, attachments, model/thinking controls, and submit/abort actions.

use super::super::*;
use crate::ui::{RADIUS, SPACING};

impl ChatPane {
    pub(super) fn render_composer(
        &self,
        palette: Palette,
        typo: AiTypography,
        ui_font: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = self.session.borrow();
        let model_label = session
            .current_model
            .as_ref()
            .map(|m| short_model_name(&m.name))
            .unwrap_or_else(|| crate::i18n::ai::MODEL_FALLBACK.get().to_owned());
        let selected_model = session.current_model.as_ref();
        let supports_thinking = self
            .session
            .borrow()
            .current_model
            .as_ref()
            .is_none_or(|m| m.reasoning);
        let attached_chip = self.effective_attached_file().cloned();
        let has_chips = attached_chip.is_some() || !self.pasted_images.is_empty();
        let slash_items = self.current_slash_items(cx);
        let has_slash_items = !slash_items.is_empty();
        let input_empty = self.input.read(cx).value().is_empty();
        let folded = match &self.prompt_display {
            composer::PromptDisplay::Folded(content) => Some(content.text().trim()),
            _ => None,
        };
        let can_send = !self.session.borrow().is_rewinding
            && (!self.input.read(cx).value().trim().is_empty()
                || folded.is_some_and(|text| !text.is_empty())
                || !self.questions.is_empty()
                || !self.pasted_images.is_empty());
        let pane_paste = cx.entity();

        let subtle_btn = |cx: &App| {
            ButtonCustomVariant::new(cx)
                .foreground(gpui_kit::rgb(palette.muted).into())
                .hover(gpui_kit::rgb(palette.hover).into())
                .active(gpui_kit::rgb(palette.pressed).into())
        };
        let skill_token_bg = mix_color(
            palette.surface,
            palette.accent,
            if palette.is_dark() { 0.22 } else { 0.11 },
        );
        let skill_token_border = mix_color(
            palette.border,
            palette.accent,
            if palette.is_dark() { 0.45 } else { 0.35 },
        );
        div()
            .relative()
            .w_full()
            .capture_action::<MoveUp>(cx.listener(|pane, _: &MoveUp, _, cx| {
                let items = pane.current_slash_items(cx);
                if !items.is_empty() {
                    let count = items.len();
                    pane.slash_index = (pane.slash_index.min(count - 1) + count - 1) % count;
                    pane.slash_scroll.scroll_to_item(pane.slash_index);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action::<MoveDown>(cx.listener(|pane, _: &MoveDown, _, cx| {
                let items = pane.current_slash_items(cx);
                if !items.is_empty() {
                    let count = items.len();
                    pane.slash_index = (pane.slash_index.min(count - 1) + 1) % count;
                    pane.slash_scroll.scroll_to_item(pane.slash_index);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .capture_action::<IndentInline>(cx.listener(|pane, _: &IndentInline, window, cx| {
                let items = pane.current_slash_items(cx);
                if !items.is_empty() {
                    let chosen = items[pane.slash_index.min(items.len() - 1)].clone();
                    cx.stop_propagation();
                    pane.execute_slash_item(chosen, window, cx);
                }
            }))
            .capture_action::<Enter>(cx.listener(|pane, ev: &Enter, window, cx| {
                if ev.shift || ev.secondary {
                    return;
                }
                let items = pane.current_slash_items(cx);
                if !items.is_empty() {
                    let chosen = items[pane.slash_index.min(items.len() - 1)].clone();
                    cx.stop_propagation();
                    pane.execute_slash_item(chosen, window, cx);
                }
            }))
            .capture_action::<Escape>(cx.listener(|pane, _: &Escape, _, cx| {
                let items = pane.current_slash_items(cx);
                if !items.is_empty() {
                    pane.dismissed_slash_text = Some(pane.input.read(cx).value().to_string());
                    pane.slash_was_open = false;
                    cx.stop_propagation();
                    cx.notify();
                } else if pane.model_popover_open {
                    pane.model_popover_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .when(
                has_slash_items || self.model_popover_open || self.toast.is_some(),
                |wrap| {
                    let toast_item = self.toast.clone();
                    wrap.child(
                        deferred(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_full()
                                .mb(SPACING.inline)
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline)
                                .when_some(toast_item, |col, (msg, is_err)| {
                                    col.child(self.render_toast_popover(
                                        msg,
                                        is_err,
                                        palette,
                                        ui_font.clone(),
                                        cx,
                                    ))
                                })
                                .when(self.model_popover_open && !has_slash_items, |col| {
                                    col.child(self.render_model_popover(
                                        palette,
                                        ui_font.clone(),
                                        window,
                                        cx,
                                    ))
                                })
                                .when(has_slash_items, |col| {
                                    col.child(self.render_slash_popover(
                                        slash_items,
                                        palette,
                                        ui_font.clone(),
                                        window,
                                        cx,
                                    ))
                                }),
                        )
                        .with_priority(3),
                    )
                },
            )
            .child(
                confirmation::conversation_surface(palette)
                    .px(SPACING.inset)
                    .pt(SPACING.stack_tight)
                    .pb(SPACING.inline)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .when(!self.questions.is_empty(), |card| {
                        if self.editing_question.as_ref().is_some_and(|edit| {
                            edit.placement == questions::QuestionEditPlacement::Composer
                        }) {
                            return card.child(question_editor(
                                &self.question_input,
                                cx,
                                cx.listener(|pane, _, window, cx| {
                                    pane.confirm_question(window, cx);
                                }),
                                cx.listener(|pane, _, window, cx| {
                                    pane.cancel_editing_question(window, cx);
                                }),
                                cx.listener(|pane, _, window, cx| {
                                    pane.remove_editing_question(window, cx);
                                }),
                            ));
                        }
                        let width = self.quote_bounds.get().size.width.min(AI_COMPOSER_MAX_WIDTH) - px(64.);
                        card.child(self.question_row(width, palette, typo, cx))
                    })
                    .when_some(folded, |card, text| {
                        let preview = text.lines().next().unwrap_or_default();
                        let mut title: String = preview.chars().take(24).collect();
                        if title.is_empty() {
                            title = crate::i18n::ai::PASTED_TEXT.get().to_string();
                        } else if title.len() < text.len() {
                            title.push('…');
                        }
                        card.child(
                            div()
                                .id("ai-folded-prompt")
                                .relative()
                                .group("ai-folded-prompt")
                                .folio_tooltip("ai-composer", crate::i18n::ai::PASTED_TEXT.get())
                                .w_full()
                                .max_w(px(240.))
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .p(SPACING.inline)
                                .rounded(px(10.))
                                .border_1()
                                .border_color(subtle_border(palette.border))
                                .cursor_pointer()
                                .on_click(cx.listener(|pane, _, window, cx| {
                                    let full = pane.prompt_display.content(pane.input.read(cx).content());
                                    pane.prompt_display = composer::PromptDisplay::Expanded;
                                    pane.input.update(cx, |input, cx| {
                                        input.set_value(full, window, cx);
                                        input.focus(window, cx);
                                    });
                                    cx.notify();
                                }))
                                .child(
                                    div().flex().items_center().justify_center()
                                        .size(px(36.)).flex_shrink_0().rounded(px(8.))
                                        .bg(fg_alpha(palette.text, 0.05))
                                        .text_color(gpui_kit::rgb(palette.muted))
                                        .child(crate::ui::icon(IconName::FileText).size(px(18.))),
                                )
                                .child(
                                    div().flex().flex_col().min_w_0().text_size(typo.sm)
                                        .text_color(gpui_kit::rgb(palette.text))
                                        .child(div().text_ellipsis().child(title))
                                        .child(
                                            div().flex().items_center().gap(SPACING.inline_tight)
                                                .text_color(gpui_kit::rgb(palette.muted))
                                                .child(div().underline().child(crate::i18n::ai::SHOW_IN_INPUT.get()))
                                                .child(crate::ui::icon(IconName::ChevronRight).size(px(12.))),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("ai-remove-folded-prompt")
                                        .absolute()
                                        .top(px(-5.))
                                        .right(px(-5.))
                                        .size(px(16.))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .bg(gpui_kit::rgb(0x686868))
                                        .text_color(gpui_kit::rgb(0xffffff))
                                        .opacity(0.)
                                        .group_hover("ai-folded-prompt", |s| s.opacity(1.))
                                        .hover(|s| s.opacity(1.).bg(gpui_kit::rgb(0x484848)))
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            cx.stop_propagation();
                                            pane.prompt_display = composer::PromptDisplay::Auto;
                                            pane.input.update(cx, |input, cx| input.focus(window, cx));
                                            cx.notify();
                                        }))
                                        .child(crate::ui::icon(IconName::Close).size(px(10.))),
                                ),
                        )
                    })
                    .when(has_chips, |card| {
                        card.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(SPACING.inline_tight)
                                .when_some(attached_chip, |row, file| {
                                    let open_path = file.path.clone();
                                    row.child(
                                        div()
                                            .max_w_full()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .flex()
                                            .items_center()
                                            .gap(SPACING.inline_tight)
                                            .px(SPACING.inset_compact)
                                            .py(SPACING.inline_tight)
                                            .rounded(RADIUS.chip)
                                            .bg(gpui_kit::rgb(palette.background))
                                            .border_1()
                                            .border_color(subtle_border(palette.border))
                                            .text_size(typo.sm)
                                            .child(
                                                div()
                                                    .id("ai-attached-file")
                                                    .flex_shrink(1.)
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .flex()
                                                    .items_center()
                                                    .gap(SPACING.inline_tight)
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |_, _, _, cx| {
                                                        cx.emit(AiPaneEvent::OpenFile(
                                                            open_path.clone(),
                                                        ));
                                                    }))
                                                    .child(
                                                        crate::ui::icon(IconName::FileText)
                                                            .w(px(11.))
                                                            .h(px(11.))
                                                            .flex_shrink_0()
                                                            .text_color(gpui_kit::rgb(
                                                                palette.accent,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_shrink(1.)
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .text_ellipsis()
                                                            .child(format!("@{}", file.display)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("ai-detach-file")
                                                    .flex_shrink_0()
                                                    .cursor_pointer()
                                                    .text_color(gpui_kit::rgb(palette.muted))
                                                    .on_click(cx.listener(|pane, _, _, cx| {
                                                        pane.attach_active_file = false;
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        crate::ui::icon(IconName::Close)
                                                            .w(px(11.))
                                                            .h(px(11.)),
                                                    ),
                                            ),
                                    )
                                })
                                .children(self.pasted_images.iter().map(|p| {
                                    let rm_id = p.id;
                                    let preview = p.image.clone();
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(SPACING.inline)
                                        .pl(SPACING.inline_tight)
                                        .pr(SPACING.inline)
                                        .py(SPACING.inline_tight)
                                        .rounded(RADIUS.chip)
                                        .bg(gpui_kit::rgb(palette.background))
                                        .border_1()
                                        .border_color(subtle_border(palette.border))
                                        .text_size(typo.xs)
                                        .child(
                                            div()
                                                .id(("ai-preview-draft-img", rm_id as usize))
                                                .flex()
                                                .items_center()
                                                .gap(SPACING.inline)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |pane, _, window, cx| {
                                                    pane.open_overlay(preview.clone(), window, cx);
                                                }))
                                                .child(
                                                    img(p.image.clone())
                                                        .size(px(24.))
                                                        .rounded(RADIUS.chip)
                                                        .object_fit(ObjectFit::Cover),
                                                )
                                                .child(
                                                    div()
                                                        .max_w(px(110.))
                                                        .text_ellipsis()
                                                        .text_color(gpui_kit::rgb(palette.muted))
                                                        .child(p.label.clone()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(("ai-rm-img", rm_id as usize))
                                                .cursor_pointer()
                                                .text_color(gpui_kit::rgb(palette.muted))
                                                .on_click(cx.listener(move |pane, _, _, cx| {
                                                    pane.pasted_images.retain(|im| im.id != rm_id);
                                                    cx.notify();
                                                }))
                                                .child(
                                                    crate::ui::icon(IconName::Close)
                                                        .w(px(11.))
                                                        .h(px(11.)),
                                                ),
                                        )
                                })),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .child(
                                Textarea::new(&self.input)
                                    .appearance(false)
                                    .bordered(false)
                                    .aria_label(crate::i18n::ai::INPUT_PLACEHOLDER.get())
                                    .font_family(ui_font.clone())
                                    .text_size(typo.body)
                                    .on_paste(move |item, window, cx| {
                                        pane_paste.update(cx, |pane, cx| {
                                            pane.handle_paste(item, window, cx)
                                        })
                                    })
                                    .token(move |ctx, _, _| {
                                        let id = ctx.token().id();
                                        if let Some(quote) = SelectionQuote::from_token(ctx.token()) {
                                            inline_quote_token(ctx, quote, palette, typo.body)
                                        } else if id.starts_with("skill:") {
                                            InputToken::new(ctx)
                                                .icon(IconName::Sparkles)
                                                .bg(skill_token_bg)
                                                .border_color(skill_token_border)
                                                .text_color(gpui_kit::rgb(palette.accent))
                                                .into_any_element()
                                        } else if id.starts_with("dir:") {
                                            InputToken::new(ctx)
                                                .icon(IconName::FolderOpen)
                                                .bg(gpui_kit::rgb(palette.background))
                                                .border_color(subtle_border(palette.border))
                                                .text_color(gpui_kit::rgb(palette.text))
                                                .into_any_element()
                                        } else {
                                            InputToken::new(ctx)
                                                .icon(IconName::FileText)
                                                .bg(gpui_kit::rgb(palette.background))
                                                .border_color(subtle_border(palette.border))
                                                .text_color(gpui_kit::rgb(palette.text))
                                                .into_any_element()
                                        }
                                    })
                                    .on_token_click(cx.listener(
                                        |pane,
                                         ev: &gpui_kit::component::input::InlineTokenClickEvent,
                                         _,
                                         cx| {
                                            if let Some(rel) = ev.token().id().strip_prefix("file:")
                                            {
                                                let target =
                                                    pane.session.borrow().resolve_tool_path(rel);
                                                cx.emit(AiPaneEvent::OpenFile(target));
                                            }
                                        },
                                    )),
                            )
                            .when(input_empty, |box_wrap| {
                                box_wrap.child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .right_0()
                                        .px(px(10.))
                                        .py(px(8.))
                                        .font_family(ui_font.clone())
                                        .text_size(typo.body)
                                        .line_height(rems(1.25))
                                        .text_color(fg_alpha(palette.text, 0.40))
                                        .child(crate::i18n::ai::INPUT_PLACEHOLDER.get()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline_tight)
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(with_folio_tooltip(
                                        "ai-pick-files-tip",
                                        "ai-composer",
                                        crate::i18n::ai::TOOLTIP_ATTACH_FILE.get(),
                                        Button::new("ai-pick-files")
                                            .custom(subtle_btn(cx))
                                            .compact()
                                            .w(px(26.))
                                            .h(px(26.))
                                            .icon(crate::ui::icon(IconName::Plus))
                                            .accessibility_label(
                                                crate::i18n::ai::TOOLTIP_ATTACH_FILE.get(),
                                            )
                                            .on_click(cx.listener(|pane, _, window, cx| {
                                                pane.pick_files(window, cx);
                                            })),
                                    ))
                                    .child({
                                        let has_file = self.active_file.is_some();
                                        let active_ctx = has_file && self.attach_active_file;
                                        let ctx_tip = match &self.active_file {
                                            Some(f) if active_ctx => {
                                                crate::i18n::ai::attached_file_tooltip(&f.display)
                                            }
                                            Some(f) => {
                                                crate::i18n::ai::attach_current_file_tooltip(
                                                    &f.display,
                                                )
                                            }
                                            None => crate::i18n::ai::NO_OPEN_FILE.get().to_owned(),
                                        };
                                        div()
                                            .id("ai-toggle-active-context")
                                            .size(px(26.))
                                            .rounded(RADIUS.chip)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(has_file, |el| {
                                                el.cursor_pointer().hover(move |s| {
                                                    s.bg(gpui_kit::rgb(palette.hover))
                                                })
                                            })
                                            .when(!has_file, |el| el.opacity(0.42))
                                            .folio_tooltip("ai-composer", ctx_tip.clone())
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                if pane.active_file.is_some() {
                                                    pane.attach_active_file =
                                                        !pane.attach_active_file;
                                                    cx.notify();
                                                }
                                            }))
                                            .child(
                                                crate::ui::icon(IconName::Paperclip)
                                                    .w(px(13.))
                                                    .h(px(13.))
                                                    .text_color(gpui_kit::rgb(if active_ctx {
                                                        palette.accent
                                                    } else {
                                                        palette.muted
                                                    })),
                                            )
                                    })
                                    .child({
                                        let auto_approve = self.session.borrow().auto_approve_shell;
                                        let perm_tip =
                                            crate::i18n::ai::perm_mode_tooltip(auto_approve);
                                        div()
                                            .id("ai-perm-toggle")
                                            .size(px(26.))
                                            .rounded(RADIUS.chip)
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(gpui_kit::rgb(if auto_approve {
                                                palette.danger
                                            } else {
                                                palette.muted
                                            }))
                                            .hover(move |s| s.bg(gpui_kit::rgb(palette.hover)))
                                            .folio_tooltip("ai-composer", perm_tip.clone())
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                let mut session = pane.session.borrow_mut();
                                                session.auto_approve_shell =
                                                    !session.auto_approve_shell;
                                                cx.notify();
                                            }))
                                            .child(
                                                crate::ui::icon(if auto_approve {
                                                    IconName::ShieldAlert
                                                } else {
                                                    IconName::Shield
                                                })
                                                .w(px(13.5))
                                                .h(px(13.5)),
                                            )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(SPACING.inline_tight)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .child(self.render_context_ring(palette)),
                                    )
                                    .child({
                                        let open = self.model_popover_open;
                                        let hover_bg = fg_alpha(palette.text, 0.06);
                                        let full_model_name =
                                            selected_model.map(|m| m.name.clone());
                                        div()
                                            .id("ai-model-effort-pill")
                                            .group("ai-model-effort-pill")
                                            .min_w_0()
                                            .flex_shrink(1.)
                                            .overflow_hidden()
                                            .h(px(26.))
                                            .px(SPACING.inset_compact)
                                            .rounded(RADIUS.control)
                                            .when(open, |el| el.bg(hover_bg))
                                            .flex()
                                            .items_center()
                                            .gap(SPACING.inline_tight)
                                            .cursor_pointer()
                                            .text_size(typo.sm)
                                            .text_color(gpui_kit::rgb(palette.text))
                                            .hover(move |s| s.bg(hover_bg))
                                            .when(!open, |el| {
                                                el.when_some(full_model_name, |el, name| {
                                                    el.folio_tooltip("ai-composer", name)
                                                })
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(|pane, _, window, cx| {
                                                pane.model_popover_open = !pane.model_popover_open;
                                                if pane.model_popover_open {
                                                    pane.model_popover_anim_gen =
                                                        pane.model_popover_anim_gen.wrapping_add(1);
                                                    pane.model_search_input.update(
                                                        cx,
                                                        |input, cx| {
                                                            input.set_value(
                                                                String::new(),
                                                                window,
                                                                cx,
                                                            );
                                                            input.focus(window, cx);
                                                        },
                                                    );
                                                }
                                                cx.notify();
                                            }))
                                            .child(
                                                div().flex_shrink_0().child(render_model_icon(
                                                    selected_model,
                                                    px(13.),
                                                    palette.muted,
                                                )),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_shrink(1.)
                                                    .whitespace_nowrap()
                                                    .overflow_hidden()
                                                    .text_ellipsis()
                                                    .font_medium()
                                                    .text_color(gpui_kit::rgb(palette.text))
                                                    .child(model_label),
                                            )
                                            .when(supports_thinking, |btn| {
                                                btn.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .whitespace_nowrap()
                                                        .text_color(fg_alpha(palette.text, 0.40))
                                                        .child(thinking_short_label(
                                                            &self.session.borrow().current_thinking,
                                                        )),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .flex_shrink_0()
                                                    .text_color(fg_alpha(
                                                        palette.text,
                                                        if open { 0.85 } else { 0.38 },
                                                    ))
                                                    .group_hover("ai-model-effort-pill", move |s| {
                                                        s.text_color(fg_alpha(palette.text, 0.85))
                                                    })
                                                    .child(
                                                        crate::ui::icon(if open {
                                                            IconName::ChevronUp
                                                        } else {
                                                            IconName::ChevronDown
                                                        })
                                                        .w(px(12.))
                                                        .h(px(12.)),
                                                    ),
                                            )
                                    })
                                    .child(if self.session.borrow().is_streaming {
                                        div()
                                            .id("ai-abort")
                                            .flex_shrink_0()
                                            .size(px(28.))
                                            .rounded_full()
                                            .bg(gpui_kit::rgb(palette.danger))
                                            .text_color(gpui_kit::rgb(palette.on_accent))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.abort(cx);
                                            }))
                                            .child(
                                                crate::ui::icon(IconName::Square)
                                                    .w(px(11.))
                                                    .h(px(11.)),
                                            )
                                            .into_any_element()
                                    } else {
                                        div()
                                            .id("ai-send")
                                            .flex_shrink_0()
                                            .size(px(28.))
                                            .rounded_full()
                                            .bg(gpui_kit::rgb(if can_send {
                                                palette.accent
                                            } else {
                                                palette.hover
                                            }))
                                            .text_color(gpui_kit::rgb(if can_send {
                                                palette.on_accent
                                            } else {
                                                palette.muted
                                            }))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(can_send, |btn| btn.cursor_pointer())
                                            .on_click(cx.listener(|pane, _, window, cx| {
                                                pane.send_prompt(window, cx);
                                            }))
                                            .child(
                                                crate::ui::icon(IconName::ArrowUp)
                                                    .w(px(14.))
                                                    .h(px(14.)),
                                            )
                                            .into_any_element()
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }
}
