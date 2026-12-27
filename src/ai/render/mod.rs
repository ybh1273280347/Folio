//! Top-level ChatPane rendering, welcome screen, context usage ring, and inline user quote tokens.

mod composer;
mod message;
mod minimap;
mod popovers;

use super::*;
use folio_ui::question_badge;
use crate::ui::{RADIUS, SPACING};

pub(super) fn inline_quote_token(
    context: &gpui_kit::component::input::InlineTokenContext,
    quote: SelectionQuote,
    palette: Palette,
    font_size: Pixels,
) -> AnyElement {
    let tip = quote.tooltip();
    div()
        .id(("ai-inline-quote", context.range().start))
        .folio_tooltip("ai-message", tip)
        .child(
            InputToken::new(context)
                .px(px(2.))
                .h(context.line_height() - px(2.))
                .text_size(font_size - px(1.))
                .border_color(gpui::transparent_black())
                .when(!context.is_selected(), |token| token.bg(gpui::transparent_black()))
                .text_color(gpui_kit::rgb(palette.accent)),
        )
        .into_any_element()
}

const QUOTE_LINK: &str = "folio-inline-quote:";

#[derive(Clone)]
pub(super) struct UserMessageBody {
    pub(super) questions: Rc<[Question]>,
    pub(super) input: InputContent,
    markdown: SharedString,
    quote_tooltips: Arc<[String]>,
}

impl UserMessageBody {
    pub(super) fn new(input: InputContent, questions: Vec<Question>) -> Self {
        let (markdown, quote_tooltips) = if input.tokens().is_empty() {
            (input.text().clone(), Arc::default())
        } else {
            quoted_markdown(&input)
        };
        Self { input, markdown, quote_tooltips, questions: questions.into() }
    }

    pub(super) fn render(&self, message_index: usize) -> TextView {
        let id = SharedString::from(format!("ai-user-md-{message_index}"));
        let view = TextView::markdown(id, self.markdown.clone());
        if self.quote_tooltips.is_empty() {
            return view;
        }
        let tips = self.quote_tooltips.clone();
        view.link_tooltip(move |url, window, cx| {
            let tip = url.strip_prefix(QUOTE_LINK)
                .and_then(|index| index.parse::<usize>().ok())
                .and_then(|index| tips.get(index))
                .cloned()
                .unwrap_or_else(|| url.to_string());
            Tooltip::new(tip).build(window, cx)
        })
        .on_link_click(|url, _, _, cx| {
            if !url.starts_with(QUOTE_LINK) {
                cx.open_url(url);
            }
        })
    }
}

fn quoted_markdown(body: &InputContent) -> (SharedString, Arc<[String]>) {
    // Markdown still owns wrapping and formatting of the text between quote tokens.
    let mut markdown = String::new();
    let mut tips = Vec::new();
    let mut excerpts = Vec::new();
    let mut cursor = 0;
    for span in body.tokens() {
        let range = span.range();
        let quote = SelectionQuote::from_token(span.token()).expect("sent quote token");
        markdown.push_str(&body.text()[cursor..range.start]);
        let start = markdown.len();
        markdown.push('[');
        // A citation token is one atomic composer item. Preserve its visible
        // spaces while preventing the Markdown link label from being split
        // across two lines by the text shaper.
        for ch in span.token().label().chars() {
            if ch.is_whitespace() {
                markdown.push('\u{00a0}');
                continue;
            }
            if ch.is_ascii_punctuation() {
                markdown.push('\\');
            }
            markdown.push(ch);
        }
        use std::fmt::Write as _;
        write!(markdown, "]({QUOTE_LINK}{})", tips.len()).expect("writing to a string");
        excerpts.push((start..markdown.len(), span.token().label()));
        tips.push(quote.tooltip());
        cursor = range.end;
    }
    markdown.push_str(&body.text()[cursor..]);

    // A quote inside literal Markdown, such as a code span, remains a visible excerpt.
    // Do not show the generated Markdown link syntax in a context that cannot parse it.
    let mut recognized = std::collections::BTreeSet::new();
    if let Ok(root) = gpui_kit::base::text::editor_host::parse_mdast(&markdown, &::markdown::ParseOptions::gfm()) {
        let mut nodes = vec![&root];
        while let Some(node) = nodes.pop() {
            if let ::markdown::mdast::Node::Link(link) = node
                && link.url.starts_with(QUOTE_LINK)
                && let Some(position) = &link.position
            {
                recognized.insert(position.start.offset);
            }
            nodes.extend(node.children().into_iter().flatten());
        }
    }
    for (range, label) in excerpts.into_iter().rev() {
        if !recognized.contains(&range.start) {
            markdown.replace_range(range, label);
        }
    }
    (markdown.into(), tips.into())
}

impl Render for ChatPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let overlay_open = self.overlay_open;
        let overlay_visible = self.overlay.is_some()
            && self.overlay_presence.should_render(overlay_open);
        let overlay_sample = if overlay_visible {
            if cx.reduce_motion() {
                self.overlay_presence.snap(overlay_open);
            }
            let sample = crate::ui::sample_presence(
                &mut self.overlay_presence,
                overlay_open,
                crate::ui::motion::MODAL,
                window,
            );
            if !overlay_open && !sample.active && sample.raw <= 0.0 {
                self.overlay = None;
                None
            } else {
                Some(sample)
            }
        } else {
            if self.overlay.is_some() && !overlay_open {
                self.overlay = None;
            }
            None
        };
        if let Some((text, multiline)) = self.pending_ext_prefill.take() {
            if multiline {
                self.ext_textarea.update(cx, |input, cx| {
                    input.set_value(text, window, cx);
                    input.focus(window, cx);
                });
            } else {
                self.ext_input.update(cx, |input, cx| {
                    input.set_value(text, window, cx);
                    input.focus(window, cx);
                });
            }
        }
        if let Some(text) = self.pending_composer_text.take() {
            self.replace_prompt(InputContent::new(text), window, cx);
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        if let Some(restored) = self.submitted_draft.restore(
            || self.prompt_display.content(self.input.read(cx).content()),
            &mut self.pasted_images,
        ) {
            self.replace_prompt(restored, window, cx);
        }

        let palette = active_palette();
        let typo = AiTypography::from_settings(&self.settings);
        let ui_font = crate::ui::sans_font(&self.settings.ai_font);

        let is_welcome = self.session.borrow().messages.is_empty()
            && self.session.borrow().startup_error.is_none()
            && self.session.borrow().pending_ui.is_none()
            && self.session.borrow().ext_widgets.is_empty();
        let md_style = self.md_style(typo.body, cx);
        let total_msgs = self.session.borrow().messages.len();
        let can_rewind = self.session.borrow().can_rewind();

        let user_bubble_bg = mix_color(
            palette.surface,
            palette.accent,
            if palette.is_dark() { 0.16 } else { 0.08 },
        );
        let user_bubble_border = mix_color(
            palette.border,
            palette.accent,
            if palette.is_dark() { 0.28 } else { 0.18 },
        );
        let drag_tint = mix_color(
            palette.surface,
            palette.accent,
            if palette.is_dark() { 0.12 } else { 0.06 },
        );

        if self.quote_popover.as_ref().is_some_and(|quote| quote.scroll_offset != self.scroll.offset()) {
            self.quote_popover = None;
        }
        let quote_bounds = self.quote_bounds.clone();
        let popover_bounds = self.question_bounds.clone();
        let quote_view = cx.entity().downgrade();

        div()
            .id("folio-ai-pane")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .rounded(px(crate::ui::PANEL_RADIUS))
            .bg(gpui_kit::rgb(palette.surface))
            .capture_any_mouse_down(cx.listener(move |pane, event: &MouseDownEvent, _, cx| {
                pane.quote_drag = None;
                // Capture also sees scrollbar/button presses that stop bubbling inside the pane.
                if !popover_bounds.get().contains(&event.position) {
                    pane.dismiss_quote(cx);
                }
            }))
            .capture_any_mouse_up(cx.listener(|pane, event: &MouseUpEvent, window, cx| {
                if event.button != MouseButton::Left {
                    return;
                }
                let Some((anchor, message, part)) = pane.quote_drag.take() else { return };
                let end = if event.position.y + px(6.) < anchor.y
                    || ((event.position.y - anchor.y).abs() < px(6.) && event.position.x < anchor.x)
                { anchor } else { event.position };
                let position = point(
                    anchor.x.min(event.position.x),
                    anchor.y.min(event.position.y),
                );
                let view = cx.entity().downgrade();
                // A selection can end in a different block or over a child control.
                // Capture the release here, then read the window selection after dispatch.
                window.defer(cx, move |window, cx| {
                    let text = TextSelection::selected_text(window, cx);
                    let text = text.trim();
                    if text.is_empty() {
                        return;
                    }
                    let _ = view.update(cx, |pane, cx| {
                        pane.stick_to_bottom = false;
                        pane.editing_question = None;
                        pane.question_input.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                            input.focus(window, cx);
                        });
                        pane.quote_popover = Some(AnswerQuotePopover {
                            range: pane.answer_views.borrow().get(&(message, part))
                                .and_then(|view| view.state.read(cx).selected_source_range()),
                            message, part, end,
                            quote: SelectionQuote {
                                source: crate::i18n::ai::AI_ANSWER_SOURCE.get().into(),
                                text: text.to_owned(),
                            },
                            position,
                            scroll_offset: pane.scroll.offset(),
                        });
                        cx.notify();
                    });
                });
            }))
            .text_color(gpui_kit::rgb(palette.text))
            .font_family(ui_font.clone())
            .text_size(typo.body)
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .drag_over::<DraggedPaths>(move |style, _, _, _| {
                style
                    .bg(drag_tint)
                    .border_color(gpui_kit::rgb(palette.accent))
            })
            .drag_over::<DraggedFolder>(move |style, _, _, _| {
                style
                    .bg(drag_tint)
                    .border_color(gpui_kit::rgb(palette.accent))
            })
            .drag_over::<ExternalPaths>(move |style, _, _, _| {
                style
                    .bg(drag_tint)
                    .border_color(gpui_kit::rgb(palette.accent))
            })
            .on_drop(cx.listener(|pane, dragged: &DraggedPaths, window, cx| {
                pane.insert_path_tokens(&dragged.0, window, cx);
            }))
            .on_drop(cx.listener(|pane, dragged: &DraggedFolder, window, cx| {
                let full = pane.session.borrow().cwd.join(&dragged.0);
                pane.insert_path_tokens(&[full], window, cx);
            }))
            .on_drop(cx.listener(|pane, external: &ExternalPaths, window, cx| {
                pane.insert_path_tokens(external.paths(), window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pane, _, _, cx| {
                    let mut changed = false;
                    if pane.model_popover_open {
                        pane.model_popover_open = false;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down_out(cx.listener(|pane, _, _, cx| pane.dismiss_quote(cx)))
            .when(is_welcome, |root| {
                root.child(self.render_welcome(palette, typo, &ui_font, window, cx))
            })
            .when(!is_welcome, |root| {
                self.step_scroll_glide(window, cx);
                self.step_stream_presentation(window, cx);
                if (self.session.borrow().is_streaming || self.last_stream_frame.is_some())
                    && self.stick_to_bottom
                    && !self.scroll_glide.is_moving()
                {
                    self.scroll.scroll_to_bottom();
                }
                let mut navigation = Vec::new();

                root.child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("ai-message-stream")
                                .track_scroll(&self.scroll)
                                .size_full()
                                .overflow_y_scroll()
                                .on_scroll(cx.listener(|pane, event: &ScrollEvent, _, cx| {
                                    pane.cancel_scroll_glide();
                                    let delta_y = f32::from(event.delta.pixel_delta(px(20.)).y);
                                    let max_y = f32::from(pane.scroll.max_offset().y);
                                    let cur_y = -f32::from(pane.scroll.offset().y);
                                    let prev_stick = pane.stick_to_bottom;
                                    if delta_y > 0.5 {
                                        pane.stick_to_bottom = false;
                                    } else if cur_y >= (max_y - 28.0).max(0.0) {
                                        pane.stick_to_bottom = true;
                                    }
                                    if pane.stick_to_bottom != prev_stick {
                                        cx.notify();
                                    }
                                }))
                                .pl(px(42.))
                                .pr(SPACING.inset_surface)
                                .py(SPACING.inset_surface)
                                .flex()
                                .flex_col()
                                .gap(SPACING.group_tight)
                                .when_some(self.session.borrow().startup_error.clone(), |stream, err| {
                                    stream.child(
                                        div()
                                            .p(SPACING.inset)
                                            .rounded(RADIUS.card)
                                            .bg(gpui_kit::rgb(palette.surface))
                                            .border_1()
                                            .border_color(gpui_kit::rgb(palette.danger))
                                            .shadow(card_shadow(palette.is_dark()))
                                            .text_size(typo.sm)
                                            .text_color(gpui_kit::rgb(palette.danger))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(SPACING.inline)
                                            .child(err)
                                            .child(
                                                Button::new("ai-retry-start")
                                                    .ghost()
                                                    .compact()
                                                    .label(crate::i18n::common::RETRY.get())
                                                    .on_click(cx.listener(|pane, _, _, cx| {
                                                        pane.session.borrow_mut().connect();
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                })
                    .children({
                        let mut rendered_messages: Vec<AnyElement> = Vec::new();
                        let mut msg_idx = 0usize;
                        while msg_idx < total_msgs {
                            // The startup banner is also an immediate scroll child and must count toward jump indices.
                            let item = rendered_messages.len() + usize::from(self.session.borrow().startup_error.is_some());
                            match &self.session.borrow().messages[msg_idx] {
                                ChatMessage::User {
                                    entry_id,
                                    prompt_prefix: _,
                                    body,
                                    timestamp_ms: _,
                                    attached_file,
                                    mounted_skills,
                                    quotes,
                                    images,
                                } => {
                                    let editing = entry_id.is_some() && self.editing_entry == *entry_id;
                                    let display_text = body.input.text();
                                    let text = if !display_text.is_empty() {
                                        display_text.as_ref()
                                    } else if let Some(question) = body.questions.first() {
                                        &question.annotation
                                    } else if let Some(quote) = quotes.first() {
                                        quote.text.as_str()
                                    } else {
                                        attached_file.as_deref().unwrap_or(crate::i18n::ai::IMAGE_MESSAGE.get())
                                    };
                                    let preview = text.lines().map(str::trim)
                                        .find(|line| !line.is_empty()).unwrap_or_default();
                                    navigation.push(TurnAnchor {
                                        item,
                                        preview: preview.chars().take(160).collect(),
                                        assistant_preview: None,
                                    });
                                    rendered_messages.push(
                                        div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .items_end()
                                .when(!body.questions.is_empty(), |col| {
                                    col.child(questions::sent_preview(body.questions.clone(), palette, typo))
                                })
                                .when(editing || !display_text.is_empty() || !images.is_empty()
                                    || attached_file.is_some() || !mounted_skills.is_empty() || !quotes.is_empty(), |col| col.child(
                                    div()
                                        .when(!body.questions.is_empty(), |bubble| bubble.mt(SPACING.inline))
                                        .max_w(relative(0.9))
                                        .min_w_0()
                                        .overflow_hidden()
                                        .px(SPACING.inset_surface)
                                        .py(SPACING.stack_tight)
                                        .rounded(RADIUS.card)
                                        .bg(user_bubble_bg)
                                        .border_1()
                                        .border_color(user_bubble_border)
                                        .shadow_2xs()
                                        .flex()
                                        .flex_col()
                                        .gap(SPACING.inline)
                                        .when(!images.is_empty(), |b| {
                                            b.child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .gap(SPACING.inline)
                                                    .children(images.iter().enumerate().map(|(index, im)| {
                                                        let preview = im.clone();
                                                        div()
                                                            .id(SharedString::from(format!("ai-image-{msg_idx}-{index}")))
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(move |pane, _, window, cx| {
                                                                pane.open_overlay(preview.clone(), window, cx);
                                                            }))
                                                            .child(
                                                                img(im.clone())
                                                                    .w(px(72.))
                                                                    .h(px(72.))
                                                                    .rounded(RADIUS.control)
                                                                    .object_fit(ObjectFit::Cover),
                                                            )
                                                    })),
                                            )
                                        })
                                        .when(
                                            attached_file.is_some() || !mounted_skills.is_empty(),
                                            |b| {
                                                b.child(
                                                    div()
                                                        .min_w_0()
                                                        .max_w_full()
                                                        .flex()
                                                        .flex_wrap()
                                                        .items_center()
                                                        .gap(SPACING.inline_tight)
                                                        .when_some(attached_file.as_ref(), |r, f| {
                                                            r.child(
                                                                div()
                                                                    .max_w_full()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .px(SPACING.inset_compact)
                                                                    .py(SPACING.inline_tight)
                                                                    .rounded(RADIUS.chip)
                                                                    .bg(gpui_kit::rgb(
                                                                        palette.surface,
                                                                    ))
                                                                    .border_1()
                                                                    .border_color(subtle_border(
                                                                        palette.border,
                                                                    ))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(SPACING.inline_tight)
                                                                    .text_size(typo.xs)
                                                                    .text_color(gpui_kit::rgb(
                                                                        palette.accent,
                                                                    ))
                                                                    .child(
                                                                        crate::ui::icon(
                                                                            IconName::FileText,
                                                                        )
                                                                        .w(px(11.))
                                                                        .h(px(11.))
                                                                        .flex_shrink_0(),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .min_w_0()
                                                                            .flex_shrink(1.)
                                                                            .overflow_hidden()
                                                                            .whitespace_nowrap()
                                                                            .text_ellipsis()
                                                                            .child(format!("@{f}")),
                                                                    ),
                                                            )
                                                        })
                                                        .children(mounted_skills.iter().map(
                                                            |sk| {
                                                                let lbl = sk
                                                                    .strip_prefix("skill:")
                                                                    .unwrap_or(sk)
                                                                    .to_owned();
                                                                div()
                                                                    .px(SPACING.inset_compact)
                                                                    .py(SPACING.inline_tight)
                                                                    .rounded(RADIUS.chip)
                                                                    .bg(gpui_kit::rgb(
                                                                        palette.surface,
                                                                    ))
                                                                    .border_1()
                                                                    .border_color(subtle_border(
                                                                        palette.border,
                                                                    ))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(SPACING.inline_tight)
                                                                    .text_size(typo.xs)
                                                                    .text_color(gpui_kit::rgb(
                                                                        palette.muted,
                                                                    ))
                                                                    .child(
                                                                        crate::ui::icon(
                                                                            IconName::Sparkles,
                                                                        )
                                                                        .w(px(10.))
                                                                        .h(px(10.))
                                                                        .text_color(gpui_kit::rgb(
                                                                            palette.accent,
                                                                        )),
                                                                    )
                                                                    .child(lbl)
                                                            },
                                                        )),
                                                )
                                            },
                                        )
                                        .children(quotes.iter().map(|q| {
                                                div()
                                                    .px(SPACING.inset_compact)
                                                    .py(SPACING.inline_tight)
                                                    .rounded(RADIUS.chip)
                                                    .bg(gpui_kit::rgb(palette.surface))
                                                    .border_l_2()
                                                    .border_color(gpui_kit::rgb(palette.accent))
                                                    .text_size(typo.sm)
                                                    .text_color(gpui_kit::rgb(palette.muted))
                                                    .child(format!(
                                                        "{}: {}",
                                                        q.source,
                                                        q.text
                                                            .chars()
                                                            .take(160)
                                                            .collect::<String>()
                                                    ))
                                        }))
                                        .when(editing, |b| {
                                            b.w(relative(0.9)).child(
                                                Textarea::new(&self.edit_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .aria_label(crate::i18n::ai::EDIT_MESSAGE.get())
                                                    .font_family(ui_font.clone())
                                                    .text_size(typo.body)
                                                    .token(move |ctx, _, _| {
                                                        let quote = SelectionQuote::from_token(ctx.token())
                                                            .expect("message editor contains only quote tokens");
                                                        inline_quote_token(ctx, quote, palette, typo.body)
                                                    }),
                                            )
                                        })
                                        .when(!editing && !display_text.is_empty(), |b| {
                                            b.when_some(
                                                self.settings.markdown_line_height.ratio(),
                                                |el, ratio| el.line_height(relative(ratio)),
                                            )
                                            .child(
                                                body.render(msg_idx)
                                                .selectable(true)
                                                .style(md_style.clone())
                                                .font_family(ui_font.clone())
                                                .text_size(typo.body),
                                            )
                                        }),
                                ))
                                .when(editing || !display_text.is_empty() || (can_rewind && entry_id.is_some()), |col| {
                                    col.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .pt(SPACING.inline_tight)
                                            .gap(SPACING.inline_tight)
                                            .when(!editing && !display_text.is_empty(), |row| row.child(ai_copy_button(
                                                SharedString::from(format!(
                                                    "ai-copy-user-{msg_idx}"
                                                )),
                                                crate::i18n::ai::COPY_MESSAGE.get(),
                                                crate::i18n::common::COPIED.get(),
                                                display_text.replace('\u{2063}', ""),
                                            )))
                                            .when(editing, |row| row.children(
                                                [
                                                    (false, IconName::Close, crate::i18n::common::CANCEL.get()),
                                                    (true, IconName::Check, crate::i18n::common::SAVE.get()),
                                                ].map(|(save, icon, label)| {
                                                    with_folio_tooltip(
                                                        SharedString::from(format!("ai-edit-{save}-tip-{msg_idx}")),
                                                        "ai-message",
                                                        label,
                                                        Button::new(SharedString::from(format!("ai-edit-{save}-{msg_idx}")))
                                                            .ghost().compact().with_size(px(16.)).w(px(22.)).h(px(22.))
                                                            .icon(crate::ui::icon(icon))
                                                            .accessibility_label(label)
                                                            .on_click(cx.listener(move |pane, _, window, cx| {
                                                                if save {
                                                                    pane.submit_inline_edit(cx);
                                                                } else if !pane.session.borrow().is_rewinding {
                                                                    pane.editing_entry = None;
                                                                    pane.focus(window, cx);
                                                                    cx.notify();
                                                                }
                                                            })),
                                                    )
                                                })
                                            ))
                                            .when_some(entry_id.as_ref().filter(|_| !editing && can_rewind), |row, entry_id| {
                                                let entry_id = entry_id.clone();
                                                let body = body.input.clone();
                                                row.child(with_folio_tooltip(
                                                    SharedString::from(format!("ai-edit-message-tip-{msg_idx}")),
                                                    "ai-message",
                                                    crate::i18n::ai::EDIT_MESSAGE.get(),
                                                    Button::new(SharedString::from(format!("ai-edit-message-{msg_idx}")))
                                                        .ghost().compact().with_size(px(16.)).w(px(22.)).h(px(22.))
                                                        .icon(crate::ui::icon(IconName::PencilLine))
                                                        .accessibility_label(crate::i18n::ai::EDIT_MESSAGE.get())
                                                        .on_click(cx.listener(move |pane, _, window, cx| {
                                                            pane.stick_to_bottom = false;
                                                            pane.editing_entry = Some(entry_id.clone());
                                                            pane.edit_input.update(cx, |input, cx| {
                                                                input.set_value(body.clone(), window, cx);
                                                                input.focus(window, cx);
                                                            });
                                                            cx.notify();
                                                        })),
                                                ))
                                            }),
                                    )
                                })
                                            .into_any_element(),
                                    );
                                    msg_idx += 1;
                                }
                                ChatMessage::Assistant { .. } => {
                                    let run_start = msg_idx;
                                    let mut run_end = msg_idx + 1;
                                    while matches!(
                                        self.session.borrow().messages.get(run_end),
                                        Some(ChatMessage::Assistant { .. })
                                    ) {
                                        run_end += 1;
                                    }
                                    if let Some(last_turn) = navigation.last_mut() {
                                        let session = self.session.borrow();
                                        let summary = session.messages[run_start..run_end]
                                            .iter()
                                            .rev()
                                            .find_map(|msg| match msg {
                                                ChatMessage::Assistant { parts, .. } => parts.iter().rev().find_map(|p| match p {
                                                    AssistantPart::Text(t) => {
                                                        let normalized: String = t
                                                            .as_str()
                                                            .split_whitespace()
                                                            .collect::<Vec<_>>()
                                                            .join(" ");
                                                        if normalized.is_empty() {
                                                            None
                                                        } else {
                                                            Some(normalized.chars().take(240).collect())
                                                        }
                                                    }
                                                    _ => None,
                                                }),
                                                _ => None,
                                            });
                                        if summary.is_some() {
                                            last_turn.assistant_preview = summary;
                                        }
                                    }
                                    rendered_messages.push(self.render_assistant_run(
                                        run_start,
                                        run_end,
                                        total_msgs,
                                        &md_style,
                                        &ui_font,
                                        palette,
                                        typo,
                                        window,
                                        cx,
                                    ));
                                    msg_idx = run_end;
                                }
                                ChatMessage::Notice { text, is_error } => {
                                    rendered_messages.push(
                                        div()
                                            .px(SPACING.inset)
                                            .py(SPACING.inline)
                                            .rounded(RADIUS.card)
                                            .bg(gpui_kit::rgb(palette.surface))
                                            .border_1()
                                            .border_color(if *is_error {
                                                gpui_kit::rgb(palette.danger)
                                            } else {
                                                subtle_border(palette.border)
                                            })
                                            .text_size(typo.sm)
                                            .text_color(gpui_kit::rgb(if *is_error {
                                                palette.danger
                                            } else {
                                                palette.muted
                                            }))
                                            .child(text.clone())
                                            .into_any_element(),
                                    );
                                    msg_idx += 1;
                                }
                            }
                        }
                        rendered_messages
                    }),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical(&self.scroll)),
                    )
                    .when(navigation.len() >= 2, |container| {
                        container.child(self.render_turn_navigation(&navigation, palette, typo, &ui_font, window, cx))
                    })
                    .when(
                        {
                            let max_y = f32::from(self.scroll.max_offset().y);
                            let cur_y = -f32::from(self.scroll.offset().y);
                            max_y > 20.0
                                && cur_y < (max_y - 28.0).max(0.0)
                                && self.scroll_glide_target != Some(ScrollGlideTarget::Bottom)
                        },
                        |container| {
                            container.child(
                                div()
                                    .absolute()
                                    .bottom(px(12.))
                                    .left_0()
                                    .right_0()
                                    .flex()
                                    .justify_center()
                                    .child(
                                        div()
                                            .id("ai-scroll-to-bottom")
                                            .size(px(32.))
                                            .rounded_full()
                                            .bg(gpui_kit::rgb(palette.surface))
                                            .border_1()
                                            .border_color(subtle_border(palette.border))
                                            .shadow(card_shadow(palette.is_dark()))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(gpui_kit::rgb(palette.hover)))
                                            .active(|s| s.bg(gpui_kit::rgb(palette.pressed)))
                                            .folio_tooltip("ai-chat", crate::i18n::ai::SCROLL_TO_BOTTOM.get())
                                            .child(
                                                crate::ui::icon(IconName::ArrowDown)
                                                    .w(px(15.))
                                                    .h(px(15.))
                                                    .text_color(gpui_kit::rgb(palette.text)),
                                            )
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.smooth_scroll_to_bottom(cx);
                                            })),
                                    ),
                            )
                        },
                    ),
                )
            })
            .when_some(self.session.borrow().pending_ui.as_ref(), |root, pending| {
                root.child(self.render_pending_ui(pending, palette, window, cx))
            })
            .when(!self.session.borrow().ext_widgets.is_empty(), |root| {
                root.child(
                    div()
                        .mx(SPACING.stack)
                        .mb(SPACING.inline_tight)
                        .p(SPACING.inset_compact)
                        .rounded(RADIUS.card)
                        .bg(gpui_kit::rgb(palette.surface))
                        .border_1()
                        .border_color(subtle_border(palette.border))
                        .text_size(typo.sm)
                        .text_color(gpui_kit::rgb(palette.muted))
                        .children(
                            self.session.borrow().ext_widgets
                                .values()
                                .flat_map(|lines| lines.iter().cloned())
                                .map(|l| div().child(l)),
                        ),
                )
            })
            .when(!is_welcome, |root| {
                root.child(
                    div()
                        .flex_shrink_0()
                        .w_full()
                        .px(SPACING.inset)
                        .pb(SPACING.stack)
                        .pt(SPACING.inline)
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(
                            div()
                                .w_full()
                                .max_w(AI_COMPOSER_MAX_WIDTH)
                                .child(self.render_composer(palette, typo, &ui_font, window, cx)),
                        ),
                )
            })
            .child(canvas(move |bounds, _, _| quote_bounds.set(bounds), move |bounds, (), window, _| {
                let view = quote_view.clone();
                window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                    if phase.capture() && bounds.contains(&event.position) {
                        let _ = view.update(cx, |pane, cx| {
                            // Scrolling moves the visible popover, but an active selection can continue.
                            if !pane.question_bounds.get().contains(&event.position) && pane.quote_popover.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                });
            })
                .absolute().inset_0())
            .children(self.questions.iter().enumerate().filter_map(|(index, q)| {
                let bounds = self.scroll.bounds();
                let end = self.answer_position(q, cx)? + bounds.origin + self.scroll.offset();
                if !bounds.contains(&end) { return None; }
                let pos = end - self.quote_bounds.get().origin - point(px(2.), px(26.));
                Some(
                    question_badge(index + 1, pos)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            pane.edit_question(
                                index,
                                questions::QuestionEditPlacement::AnswerBadge,
                                window,
                                cx,
                            );
                        })),
                )
            }))
            .when_some(self.quote_popover.as_ref(), |root, pending| {
                let pos = pending.end - self.quote_bounds.get().origin - point(px(2.), px(26.));
                root.child(question_badge(self.questions.len() + 1, pos))
            })
            .children(self.render_quote_popover(cx))
            .children(self.render_question_edit_popover(cx))
            .when_some(overlay_sample, |root, sample| {
                let Some((image, _)) = self.overlay.as_ref() else {
                    return root;
                };
                let panel = self.quote_bounds.get().size;
                let limit = 0.88;
                let border = px(1.);
                let card = div()
                    .relative()
                    .when_some(image.clone().use_render_image(window, cx), |card, decoded| {
                        let size = decoded.size(0).map(|d| Pixels::from(u32::from(d)));
                        let available = panel.map(|d| d * limit - border * 2.);
                        let scale = (available.width / size.width)
                            .min(available.height / size.height)
                            .clamp(0., 1.);
                        card.w(size.width * scale + border * 2.)
                            .h(size.height * scale + border * 2.)
                    })
                    .max_w(relative(limit))
                    .max_h(relative(limit))
                    .rounded(RADIUS.card)
                    .overflow_hidden()
                    .border(border)
                    .border_color(palette.card_border())
                    .bg(palette.elevated_surface())
                    .shadow(palette.modal_shadow())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        img(image.clone())
                            .id("ai-image-preview")
                            .size_full()
                            .rounded(RADIUS.card - border)
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div().absolute().top_2().right_2().child(
                            crate::ui::control_sized("close-ai-image-preview", IconName::Close, 26., 14.)
                                .bg(palette.elevated_surface())
                                .border_1()
                                .border_color(palette.card_border())
                                .folio_tooltip("ai-quote-popover", crate::i18n::common::CLOSE.get())
                                .on_click(cx.listener(|pane, _, window, cx| pane.close_overlay(window, cx))),
                        ),
                    );
                root.child(
                    deferred(
                        crate::ui::modal_presence_shell(
                            "ai-image-preview-backdrop",
                            card,
                            overlay_open,
                            sample,
                        )
                        .track_focus(&self.overlay_focus)
                        .on_action(cx.listener(|pane, _: &Escape, window, cx| {
                            pane.close_overlay(window, cx);
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|pane, _, window, cx| pane.close_overlay(window, cx)),
                        ),
                    )
                    .with_priority(10),
                )
            })
    }
}

impl ChatPane {
    pub(super) fn render_context_ring(&self, palette: Palette) -> AnyElement {
        let pct = self
            .session
            .borrow()
            .context_usage
            .as_ref()
            .and_then(|cu| cu.percent)
            .unwrap_or(0)
            .min(100);
        let tip = match &self.session.borrow().context_usage {
            Some(cu) => {
                let used = cu.tokens.unwrap_or(0) / 1000;
                let total = cu.context_window / 1000;
                let rem = 100u64.saturating_sub(pct);
                crate::i18n::ai::context_window_stats(pct, rem, used as usize, total as usize)
            }
            None => crate::i18n::ai::CONTEXT_WINDOW_EMPTY.get().to_owned(),
        };

        let track_color: Rgba = gpui_kit::rgb(palette.border);
        let arc_color: Rgba = if pct >= 85 {
            gpui_kit::rgb(palette.danger)
        } else {
            gpui_kit::rgb(palette.accent)
        };
        let fraction = match &self.session.borrow().context_usage {
            Some(cu) if cu.context_window > 0 => cu
                .tokens
                .map(|t| (t as f32 / cu.context_window as f32).clamp(0.0, 1.0))
                .unwrap_or_else(|| (pct as f32 / 100.0).clamp(0.0, 1.0)),
            _ => (pct as f32 / 100.0).clamp(0.0, 1.0),
        };

        div()
            .id("ai-context-ring")
            .size(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .folio_tooltip("ai-message", tip)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        let cx_pos = bounds.center().x;
                        let cy_pos = bounds.center().y;
                        let r = (bounds.size.width.min(bounds.size.height) * 0.5) - px(2.5);
                        if r <= px(1.) {
                            return;
                        }
                        let segments = 28usize;
                        let mut track = gpui_kit::PathBuilder::stroke(px(1.8));
                        for i in 0..=segments {
                            let angle = -std::f32::consts::FRAC_PI_2
                                + (i as f32 / segments as f32) * std::f32::consts::TAU;
                            let pt = point(cx_pos + r * angle.cos(), cy_pos + r * angle.sin());
                            if i == 0 {
                                track.move_to(pt);
                            } else {
                                track.line_to(pt);
                            }
                        }
                        if let Ok(path) = track.build() {
                            window.paint_path(path, track_color);
                        }

                        if fraction > 0.0 {
                            let active_steps = ((segments as f32) * fraction).ceil() as usize;
                            let mut arc = gpui_kit::PathBuilder::stroke(px(1.8));
                            for i in 0..=active_steps.max(1) {
                                let t = (i as f32 / segments as f32).min(fraction);
                                let angle =
                                    -std::f32::consts::FRAC_PI_2 + t * std::f32::consts::TAU;
                                let pt = point(cx_pos + r * angle.cos(), cy_pos + r * angle.sin());
                                if i == 0 {
                                    arc.move_to(pt);
                                } else {
                                    arc.line_to(pt);
                                }
                            }
                            if let Ok(path) = arc.build() {
                                window.paint_path(path, arc_color);
                            }
                        }
                    },
                )
                .size(px(16.)),
            )
            .into_any_element()
    }

    pub(super) fn render_welcome(
        &self,
        palette: Palette,
        typo: AiTypography,
        ui_font: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title_el = if let Some(name) = self
            .project_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            div()
                .mt(AI_WELCOME_ICON_TITLE_GAP)
                .max_w_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(22.))
                .font_medium()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(fg_alpha(palette.text, 0.72))
                        .child(crate::i18n::ai::HERO_PREFIX.get()),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .font_semibold()
                        .text_color(gpui_kit::rgb(palette.text))
                        .child(name.to_owned()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(fg_alpha(palette.text, 0.72))
                        .child(crate::i18n::ai::HERO_SUFFIX.get()),
                )
                .into_any_element()
        } else {
            div()
                .mt(AI_WELCOME_ICON_TITLE_GAP)
                .max_w_full()
                .text_center()
                .text_size(px(22.))
                .font_medium()
                .text_color(gpui_kit::rgb(palette.text))
                .child(crate::i18n::ai::HERO_EMPTY.get())
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .px(SPACING.inset)
            .flex()
            .flex_col()
            .items_center()
            .child(div().flex_grow(2.0).flex_basis(px(0.)))
            .child(
                div()
                    .w_full()
                    .max_w(AI_COMPOSER_MAX_WIDTH)
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        img("brand/ai-mascot.png")
                            .size(AI_WELCOME_ICON_SIZE)
                            .object_fit(ObjectFit::Contain)
                            .flex_shrink_0(),
                    )
                    .child(title_el)
                    .child(
                        div()
                            .w_full()
                            .mt(SPACING.group)
                            .child(self.render_composer(palette, typo, ui_font, window, cx)),
                    ),
            )
            .child(div().flex_grow(3.0).flex_basis(px(0.)))
            .into_any_element()
    }
}
