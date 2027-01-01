//! Assistant transcript run, Markdown block, process group, tool detail, and diff card rendering.

use super::super::*;
use crate::ui::{RADIUS, SPACING};
use crate::markdown::links::{MarkdownLinkTarget, classify_link_from_dir};

impl LinkHost for ChatPane {
    fn links(&self) -> &LinkPopover { &self.links }
    fn links_mut(&mut self) -> &mut LinkPopover { &mut self.links }
    fn link_pointer(&self) -> (Option<Point<Pixels>>, &crate::ui::PointerVelocityTracker) {
        (self.link_velocity.last_position(), &self.link_velocity)
    }
    fn can_preview(&self, _: &App) -> bool {
        self.quote_drag.is_none() && self.quote_popover.is_none()
    }
    fn classify_link(&self, raw: &str) -> MarkdownLinkTarget {
        let session = self.session.borrow();
        let cleaned;
        let raw = if raw.starts_with("./") && let Some((path, query)) = raw.split_once('?') {
            if let Some((_, fragment)) = query.split_once('#') {
                cleaned = format!("{path}#{fragment}");
                &cleaned
            } else {
                path
            }
        } else { raw };
        classify_link_from_dir(&session.cwd, Some(&session.cwd), raw)
    }
    fn preview_root(&self) -> Option<PathBuf> { Some(self.session.borrow().cwd.clone()) }
    fn preview_style(&self) -> (&AppSettings, &MarkdownExtensions) {
        (&self.settings, &self.md_extensions)
    }
    fn open_link(&mut self, url: &str, _: &mut Window, cx: &mut Context<Self>) {
        match self.classify_link(url) {
            MarkdownLinkTarget::Local { path, anchor } => cx.emit(AiPaneEvent::OpenLink(path, anchor)),
            MarkdownLinkTarget::External(url) => cx.open_url(&url),
            MarkdownLinkTarget::Invalid(_) => self.show_toast(
                crate::i18n::ai::ERR_RESOLVE_FILE_REF.get().into(), true, cx,
            ),
        }
    }
}

fn is_answer_file_link(url: &str) -> bool {
    !url.starts_with('#') && (url.starts_with("file://")
        || url::Url::parse(url).map_or(true, |parsed| parsed.scheme().len() == 1))
}

impl ChatPane {
    pub(super) fn cached_md_style(
        &mut self,
        palette: Palette,
        body_size: Pixels,
        cx: &App,
    ) -> TextViewStyle {
        let key = MdStyleKey {
            is_dark: palette.is_dark(),
            surface: palette.surface,
            text: palette.text,
            muted: palette.muted,
            accent: palette.accent,
            border: palette.border,
            code_bg: palette.code_background,
            settings_code_bg: self.settings.theme.palette.code_background,
            body_size_bits: f32::from(body_size).to_bits(),
            inline_code_scale_bits: self.settings.inline_code_scale.to_bits(),
            block_code_scale_bits: self.settings.block_code_scale.to_bits(),
            inline_code_font: self.settings.inline_code_font.clone(),
            block_code_font: self.settings.block_code_font.clone(),
        };
        if let Some((cached_key, cached_style)) = &self.cached_md_style
            && *cached_key == key
        {
            return cached_style.clone();
        }
        let base = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
        let soft_selection = base.selection().alpha(0.3);
        let built = crate::ui::apply_inline_code_style(
            markdown_editor::markdown_table_style(base),
            crate::ui::inline_code_style(&self.settings, body_size),
        )
        .with_code_block(crate::ui::block_code_style(&self.settings, body_size))
        .with_heading(move |level| crate::ui::markdown_heading_style(body_size, level))
        .with_selection(soft_selection);
        self.cached_md_style = Some((key, built.clone()));
        built
    }

    pub(super) fn render_diff_card(
        &self,
        id: SharedString,
        diff: &FileDiff,
        code_font: &SharedString,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(patch) = &diff.patch {
            return DiffPatchView {
                id,
                patch: patch.clone(),
            }
            .into_any_element();
        }
        let scroll = window
            .use_keyed_state((id.clone(), 1usize), cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let add_tint = mix_color(palette.surface, 0x22c55e, 0.14);
        let add_fg = theme_color(0x16a34a);
        let del_tint = mix_color(palette.surface, palette.danger, 0.14);
        let del_fg = gpui_kit::rgb(palette.danger);
        let muted = gpui_kit::rgb(palette.muted);
        let typo = AiTypography::from_settings(&self.settings);

        div()
            .min_w_0()
            .rounded(RADIUS.control)
            .border_1()
            .border_color(gpui_kit::rgb(palette.border))
            .overflow_hidden()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id(id)
                            .max_h(px(280.))
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .pr(px(16.))
                            .font_family(code_font.clone())
                    .text_size(typo.sm)
                    .line_height(relative(1.4))
                    .children(diff.lines.iter().take(120).map(|line| {
                        let (number, text, marker, fg, bg) = match line {
                            DiffLine::Context(n, s) => (n, s, "", muted, None),
                            DiffLine::Removed(n, s) => (n, s, "−", del_fg, Some(del_tint)),
                            DiffLine::Added(n, s) => (n, s, "+", add_fg, Some(add_tint)),
                            DiffLine::Ellipsis => {
                                return div()
                                    .h(px(3.))
                                    .bg(gpui_kit::rgb(palette.divider))
                                    .into_any_element();
                            }
                        };
                        div()
                            .flex()
                            .min_h(typo.sm * 1.4)
                            .pr(SPACING.inline)
                            .text_color(fg)
                            .when_some(bg, |el, bg| el.bg(bg))
                            .when_some(*number, |el, n| {
                                el.child(
                                    div()
                                        .w(typo.sm * 4.6)
                                        .pr(SPACING.inline)
                                        .flex_shrink_0()
                                        .text_right()
                                        .child(n.to_string()),
                                )
                            })
                            .child(div().w_5().flex_shrink_0().text_center().child(marker))
                            .child(div().min_w_0().flex_1().child(text.clone()))
                            .into_any_element()
                    }))
                    .when(diff.lines.len() > 120, |el| {
                        el.child(
                            div()
                                .px(SPACING.inset_compact)
                                .py(SPACING.inline_tight)
                                .text_color(muted)
                                .child(crate::i18n::ai::PREVIEW_FIRST_120_LINES.get()),
                        )
                    }),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical(&scroll)),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_markdown_block(
        &self,
        text: &markdown_editor::StreamingMath,
        msg_idx: usize,
        part_idx: usize,
        md_style: &TextViewStyle,
        ui_font: &SharedString,
        palette: Palette,
        typo: AiTypography,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_pacer = self
            .stream_pacers
            .get(&StreamPartKey::Text(msg_idx, part_idx))
            .filter(|p| !p.is_settled());
        let normalized: SharedString = if let Some(pacer) = active_pacer {
            pacer.normalized_markdown()
        } else {
            text.normalized()
        };
        let stream_motion = active_pacer.map(|_| {
            TextViewMotion::default()
                .with_stream_fade(Duration::from_millis(stream::BLUR_IN_DURATION_MS))
                .with_stream_fade_easing(Easing::EaseOut)
                .with_blur_in(true)
                .with_code_decode(true)
                .with_reduced_motion_fade(Duration::from_millis(stream::REDUCED_MOTION_FADE_MS))
        });
        let chat = cx.entity().downgrade();
        let hover_chat = chat.clone();
        let chat_for_table = chat.clone();
        let mut views = self.answer_views.borrow_mut();
        let view = views.entry((msg_idx, part_idx)).or_insert_with(|| questions::AnswerView {
            state: self.find.state((msg_idx, part_idx), &normalized, cx),
            text: normalized.clone(),
            ranges: Vec::new(),
        });
        if view.text.as_ptr() != normalized.as_ptr() || view.text.len() != normalized.len() {
            view.state.update(cx, |state, cx| {
                if let Some(motion) = &stream_motion {
                    state.set_motion(motion.clone());
                }
                state.set_text(&normalized, cx);
            });
            view.text = normalized;
        }
        let mut ranges = self.questions.iter().filter_map(|q| match &q.source {
            QuestionSource::Answer { message_id, part, range } if (*message_id, *part) == (msg_idx, part_idx) => range.clone(),
            _ => None,
        }).collect::<Vec<_>>();
        if let Some(pending) = &self.quote_popover
            && (pending.message, pending.part) == (msg_idx, part_idx)
        {
            ranges.extend(pending.range.clone());
        }
        if ranges != view.ranges {
            view.ranges = ranges;
            self.find.paint((msg_idx, part_idx), &view.state, &view.ranges, cx);
        }
        let answer = view.state.downgrade();
        let mut tv = self.find.view((msg_idx, part_idx), &view.state, cx)
            .selectable(true)
            .markdown_extensions(self.md_extensions.clone());
        if let Some(motion) = stream_motion {
            tv = tv.motion(motion);
        }
        div()
            .id(SharedString::from(format!(
                "ai-quote-source-{msg_idx}-{part_idx}"
            )))
            .capture_any_mouse_down(cx.listener(move |pane, event: &MouseDownEvent, _, _| {
                if event.button == MouseButton::Left {
                    // Streaming must not scroll the paragraph away while a selection is being made.
                    pane.stick_to_bottom = false;
                    pane.quote_drag = Some((event.position, msg_idx, part_idx));
                }
            }))
            .font_family(ui_font.clone())
            .text_embolden(crate::model::stroke_strength(self.settings.ai_font_weight))
            .text_size(typo.body)
            .when_some(self.settings.markdown_line_height.ratio(), |el, ratio| {
                el.line_height(relative(ratio))
            })
            .text_color(gpui_kit::rgb(palette.text))
            .child(
                tv
                    .on_link_hover(move |url, window, cx| {
                        let id = answer.entity_id();
                        let trigger = url.filter(|url| is_answer_file_link(url)).and_then(|url| {
                            let view = answer.upgrade()?;
                            let state = view.read(cx);
                            let hit = state.source_offset_for_point(window.mouse_position())?;
                            let bounds = state.bounds_for_source_offset(hit.offset(), hit.affinity())?;
                            Some(LinkTrigger::answer(id, url.clone(), bounds))
                        });
                        let _ = hover_chat.update(cx, |pane, cx| {
                            if trigger.is_some() || pane.links.tracks_answer(id) {
                                pane.hover_link(trigger, crate::ui::is_instant_hover_modifier(window.modifiers()), cx);
                            }
                        });
                    })
                    .on_link_click(move |url, event, window, cx| {
                        let local = is_answer_file_link(url);
                        let activate = match event {
                            ClickEvent::Mouse(click) if local => {
                                click.up.button == MouseButton::Left && if cfg!(target_os = "macos") {
                                    click.down.modifiers.platform
                                } else {
                                    click.down.modifiers.control
                                }
                            }
                            ClickEvent::Mouse(click) => {
                                matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
                            }
                            ClickEvent::Keyboard(_) => !local,
                            ClickEvent::Touch(click) => !local && !click.long_press,
                        };
                        if !activate {
                            return;
                        }
                        if !local {
                            cx.open_url(url);
                            return;
                        }
                        let _ = chat.update(cx, |pane, cx| {
                            pane.dismiss_link_hover(cx);
                            pane.open_link(url, window, cx);
                        });
                    })
                    .style(md_style.clone())
                    .font_family(ui_font.clone())
                    .text_size(typo.body)
                    .code_block_actions(move |block, _, _| {
                        let code = block.code();
                        let lang = block.lang().filter(|l| !l.is_empty());
                        let span_start = block.span.as_ref().map(|s| s.start).unwrap_or(0);
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .when_some(lang, |row, lang| {
                                row.child(
                                    div()
                                        .pl(SPACING.inline)
                                        .text_size(typo.xs)
                                        .text_color(gpui_kit::rgb(palette.muted))
                                        .child(lang),
                                )
                            })
                            .child(ai_copy_button(
                                SharedString::from(format!(
                                    "ai-copy-code-{msg_idx}-{part_idx}-{span_start}"
                                )),
                                crate::i18n::ai::COPY_CODE.get(),
                                crate::i18n::common::COPIED.get(),
                                code,
                            ))
                    })
                    .table_actions(move |table, _, _| {
                        let md = table.markdown.clone();
                        let preview_md: SharedString = md.clone().into();
                        let span_start = table.span.as_ref().map(|s| s.start).unwrap_or(0);
                        let chat = chat_for_table.clone();
                        let idle_fg = fg_alpha(palette.text, 0.55);
                        let hover_fg = fg_alpha(palette.text, 0.85);
                        let hover_bg = fg_alpha(palette.text, 0.06);
                        let expand_btn = div()
                            .id(SharedString::from(format!(
                                "ai-preview-table-{msg_idx}-{part_idx}-{span_start}"
                            )))
                            .size(AI_COPY_BUTTON_SIZE)
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(idle_fg)
                            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                            .child(
                                crate::ui::icon(IconName::Maximize2)
                                    .w(AI_COPY_ICON_SIZE)
                                    .h(AI_COPY_ICON_SIZE),
                            )
                            .folio_tooltip("ai-message", crate::i18n::ai::PREVIEW_TABLE.get())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| {
                                let _ = chat.update(cx, |_, cx| {
                                    cx.emit(AiPaneEvent::OpenTableLightbox {
                                        markdown: preview_md.clone(),
                                    });
                                });
                            });

                        div()
                            .w_full()
                            .flex()
                            .justify_end()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .px(px(4.))
                                    .py(px(2.))
                                    .rounded_full()
                                    .bg(crate::theme::color(palette.surface))
                                    .border_1()
                                    .border_color(crate::theme::color(palette.border))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(ai_copy_button(
                                        SharedString::from(format!(
                                            "ai-copy-table-{msg_idx}-{part_idx}-{span_start}"
                                        )),
                                        crate::i18n::ai::COPY_TABLE.get(),
                                        crate::i18n::common::COPIED.get(),
                                        md,
                                    ))
                                    .child(expand_btn),
                            )
                    }),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_assistant_run(
        &self,
        run_start: usize,
        run_end: usize,
        total_msgs: usize,
        turn_id: Option<&str>,
        md_style: &TextViewStyle,
        ui_font: &SharedString,
        palette: Palette,
        typo: AiTypography,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ps = ProcessStyle::from_theme(palette, typo);
        let (code_font, _) = crate::theme::tool_typography(&self.settings);

        let session = self.session.borrow();
        let mut all_parts: Vec<(usize, usize, &AssistantPart)> = Vec::new();
        let mut run_streaming = false;
        let mut errors: Vec<String> = Vec::new();
        let mut recorded_duration_ms: Option<u64> = None;

        for (m_idx, msg) in session.messages[run_start..run_end].iter().enumerate() {
            let abs_msg_idx = run_start + m_idx;
            if let ChatMessage::Assistant {
                parts,
                error,
                streaming,
                duration_ms,
            } = msg
            {
                if *streaming {
                    run_streaming = true;
                }
                if let Some(err) = error.as_ref().filter(|e| !e.is_empty()) {
                    errors.push(err.clone());
                }
                if let Some(ms) = *duration_ms {
                    recorded_duration_ms =
                        Some(recorded_duration_ms.unwrap_or(0).saturating_add(ms));
                }
                for (p_idx, part) in parts.iter().enumerate() {
                    all_parts.push((abs_msg_idx, p_idx, part));
                }
            }
        }

        let is_last_run = run_end == total_msgs;
        let any_tool_running = all_parts
            .iter()
            .any(|(_, _, p)| matches!(p, AssistantPart::Tool(b) if !b.done));
        let any_thinking_running = all_parts
            .iter()
            .any(|(_, _, p)| matches!(p, AssistantPart::Thinking { streaming, .. } if *streaming));
        let is_task_running = run_streaming
            || any_tool_running
            || any_thinking_running
            || (is_last_run && self.session.borrow().is_streaming)
            || self.run_has_active_pacers(run_start, run_end);
        let can_retry = is_last_run && session.can_rewind();
        let waiting_visual = is_last_run.then_some(self.waiting_visual).flatten();
        let reduced_motion = cx.reduce_motion();
        let rose_elapsed = (!reduced_motion).then(|| self.stream_epoch.elapsed().as_secs_f32());

        let run_has_error = !errors.is_empty()
            || all_parts
                .iter()
                .any(|(_, _, p)| matches!(p, AssistantPart::Tool(b) if b.is_error));

        // Only a trailing text block is an answer; tools/thinking after earlier prose must remain in the timeline.
        let final_text_pos = all_parts
            .last()
            .filter(|(_, _, p)| matches!(p, AssistantPart::Text(t) if !t.as_str().trim().is_empty()))
            .map(|_| all_parts.len() - 1);

        enum TimelineNode<'a> {
            Group(Vec<ProcessStep<'a>>),
            Approval(&'a ToolBlock),
            Prose {
                msg_idx: usize,
                part_idx: usize,
                text: &'a markdown_editor::StreamingMath,
            },
        }

        let split_at = final_text_pos.unwrap_or(all_parts.len());
        let process_slice = &all_parts[..split_at];
        let mut timeline: Vec<TimelineNode<'_>> = Vec::new();
        let mut pending_steps: Vec<ProcessStep<'_>> = Vec::new();
        let mut process_step_count = 0usize;
        let mut sum_tool_ms = 0u64;
        let mut sum_think_ms = 0u64;
        let mut tool_step_count = 0usize;
        let mut thinking_step_count = 0usize;

        for &(m_idx, p_idx, part) in process_slice {
            match part {
                AssistantPart::Thinking {
                    text,
                    duration_ms,
                    streaming,
                } => {
                    if text.trim().is_empty() && !*streaming {
                        continue;
                    }
                    process_step_count += 1;
                    thinking_step_count += 1;
                    if let Some(ms) = *duration_ms {
                        sum_think_ms = sum_think_ms.saturating_add(ms);
                    }
                    pending_steps.push(ProcessStep::Thinking {
                        msg_idx: m_idx,
                        part_idx: p_idx,
                        text,
                        duration_ms: *duration_ms,
                        streaming: *streaming,
                    });
                }
                AssistantPart::Tool(block) if block.approval.is_some() => {
                    if !pending_steps.is_empty() {
                        timeline.push(TimelineNode::Group(std::mem::take(&mut pending_steps)));
                    }
                    timeline.push(TimelineNode::Approval(block));
                }
                AssistantPart::Tool(block) => {
                    process_step_count += 1;
                    tool_step_count += 1;
                    if let Some(ms) = block.duration_ms {
                        sum_tool_ms = sum_tool_ms.saturating_add(ms);
                    }
                    pending_steps.push(ProcessStep::Tool {
                        msg_idx: m_idx,
                        part_idx: p_idx,
                        block,
                    });
                }
                AssistantPart::Text(text) => {
                    if text.as_str().trim().is_empty() {
                        continue;
                    }
                    if !pending_steps.is_empty() {
                        timeline.push(TimelineNode::Group(std::mem::take(&mut pending_steps)));
                    }
                    timeline.push(TimelineNode::Prose {
                        msg_idx: m_idx,
                        part_idx: p_idx,
                        text,
                    });
                }
            }
        }
        if !pending_steps.is_empty() {
            timeline.push(TimelineNode::Group(pending_steps));
        }

        // If task finished cleanly and has intermediate steps before final text (or pure process),
        // allow collapsing the entire process area into one sleek single line ("用时 1m 58s").
        let has_process_area = timeline
            .iter()
            .any(|node| !matches!(node, TimelineNode::Approval(_)));
        let has_timeline = !timeline.is_empty();
        let show_tool_details =
            self.settings.tool_execution_view == ToolExecutionView::Detailed && tool_step_count > 0;
        let collapse_eligible = !is_task_running && !run_has_error && has_process_area;
        // A manual toggle reverses the current mode's expansion default.
        let task_expanded = self.find.in_process(run_start..run_end, final_text_pos.map(|i| (all_parts[i].0, all_parts[i].1)))
            || !collapse_eligible
            || (show_tool_details != self.toggled_task_processes.contains(&run_start));

        let total_elapsed_ms = recorded_duration_ms.or_else(|| {
            if is_last_run && self.session.borrow().is_streaming {
                session
                    .active_run_start
                    .map(|t| t.elapsed().as_millis() as u64)
            } else {
                let summed = sum_tool_ms.saturating_add(sum_think_ms);
                (summed > 0).then_some(summed)
            }
        });

        let task_summary_label =
            if thinking_step_count == 1 && tool_step_count == 0 && timeline.len() == 1 {
                match total_elapsed_ms {
                    Some(ms) => crate::i18n::ai::worked_for(&format_thinking_duration(ms)),
                    None => crate::i18n::ai::WORK_PROCESS.get().to_owned(),
                }
            } else if let Some(ms) = total_elapsed_ms {
                crate::i18n::ai::elapsed_for(&format_duration_compact(ms))
            } else {
                crate::i18n::ai::completed_steps(process_step_count)
            };

        let mut rendered_process: Vec<AnyElement> = Vec::new();
        let mut applied_run: Vec<&ToolBlock> = Vec::new();
        let flush_applied = |this: &Self,
                             run: &mut Vec<&ToolBlock>,
                             out: &mut Vec<AnyElement>,
                             window: &mut Window,
                             cx: &mut Context<Self>| {
            if run.is_empty() {
                return;
            }
            if run.len() == 1 {
                out.push(this.render_tag_approval(run[0], palette, typo, ui_font, window, cx));
            } else {
                out.push(this.render_applied_approval_group(
                    run, palette, typo, ui_font, window, cx,
                ));
            }
            run.clear();
        };
        for node in timeline
            .into_iter()
            .filter(|node| task_expanded || matches!(node, TimelineNode::Approval(_)))
        {
            match node {
                TimelineNode::Approval(block)
                    if block.approval.as_ref().is_some_and(|a| {
                        matches!(a.state, ApprovalState::Applied | ApprovalState::Undone)
                    }) =>
                {
                    applied_run.push(block);
                }
                TimelineNode::Approval(block) => {
                    flush_applied(self, &mut applied_run, &mut rendered_process, window, cx);
                    rendered_process.push(self.render_tag_approval(
                        block, palette, typo, ui_font, window, cx,
                    ));
                }
                TimelineNode::Group(steps) => {
                    flush_applied(self, &mut applied_run, &mut rendered_process, window, cx);
                    rendered_process.push(self.render_process_group(
                        &steps,
                        ui_font,
                        &code_font,
                        palette,
                        ps,
                        rose_elapsed,
                        window,
                        cx,
                    ));
                }
                TimelineNode::Prose {
                    msg_idx,
                    part_idx,
                    text,
                } => {
                    flush_applied(self, &mut applied_run, &mut rendered_process, window, cx);
                    rendered_process.push(
                        div()
                            .pt(SPACING.inline_tight)
                            .pb(SPACING.inline_tight)
                            .child(self.render_markdown_block(
                                text,
                                msg_idx,
                                part_idx,
                                md_style,
                                ui_font,
                                palette,
                                typo,
                                cx,
                            ))
                            .into_any_element(),
                    );
                }
            }
        }
        flush_applied(self, &mut applied_run, &mut rendered_process, window, cx);

        let final_answer_el = final_text_pos.map(|pos| {
            let (m_idx, p_idx, part) = all_parts[pos];
            let text = match part {
                AssistantPart::Text(t) => t,
                _ => unreachable!("final text part"),
            };
            self.render_markdown_block(
                text,
                m_idx,
                p_idx,
                md_style,
                ui_font,
                palette,
                typo,
                cx,
            )
        });

        // Check presence in O(parts) without concatenating or cloning full answers during render.
        let has_answer = !is_task_running
            && all_parts.iter().any(|(_, _, p)| {
                matches!(p, AssistantPart::Text(t) if !t.as_str().trim().is_empty())
            });
        let turn_changes_card = (!is_task_running)
            .then_some(turn_id)
            .flatten()
            .and_then(|id| {
                let summary = self.turn_changes.get(id)?;
                (!summary.files.is_empty()).then(|| {
                    self.render_turn_changes_card(
                        id,
                        summary,
                        &session.runtime_id,
                        &session.cwd,
                        ui_font,
                        &code_font,
                        palette,
                        typo,
                        cx,
                    )
                })
            });
        let pane_for_copy = cx.entity().downgrade();

        div()
            .flex()
            .flex_col()
            .when(has_timeline, |root| {
                root.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(ps.row_gap)
                        .when(collapse_eligible, |col| {
                            col.child(
                                render_process_header(
                                    SharedString::from(format!("ai-task-toggle-{run_start}")),
                                    None,
                                    task_summary_label,
                                    false,
                                    false,
                                    task_expanded,
                                    None,
                                    ps,
                                )
                                .on_click(cx.listener(
                                    move |pane, _, _, cx| {
                                        if !pane.toggled_task_processes.remove(&run_start) {
                                            pane.toggled_task_processes.insert(run_start);
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                        })
                        .children(rendered_process),
                )
            })
            .when_some(waiting_visual, |root, visual| {
                root.child(waiting::render_waiting_indicator(
                    visual,
                    ps.header_size,
                    ui_font.clone(),
                    palette.text,
                    reduced_motion,
                ))
            })
            .when_some(final_answer_el, |root, answer| {
                root.child(
                    div()
                        .when(has_timeline, |el| el.mt(ps.section_gap))
                        .child(answer),
                )
            })
            .when_some(turn_changes_card, |root, card| {
                root.child(div().mt(SPACING.stack_tight).child(card))
            })
            .when(has_answer, |root| {
                let actions = div()
                    .flex()
                    .items_center()
                    .justify_start()
                    .gap(SPACING.inline_tight)
                    .pt(SPACING.inline_tight)
                    .child(ai_copy_button_lazy(
                        SharedString::from(format!("ai-copy-msg-{run_start}")),
                        crate::i18n::ai::COPY_ANSWER.get(),
                        crate::i18n::common::COPIED.get(),
                        move |cx| {
                            pane_for_copy
                                .read_with(cx, |pane, _| {
                                    pane.assistant_run_full_answer(run_start, run_end)
                                })
                                .unwrap_or_default()
                        },
                    ))
                    .when(can_retry, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("ai-retry-msg-{run_start}")))
                                .size(AI_COPY_BUTTON_SIZE)
                                .rounded(AI_COPY_BUTTON_RADIUS)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(fg_alpha(palette.text, 0.55))
                                .hover(move |style| {
                                    style
                                        .bg(fg_alpha(palette.text, 0.06))
                                        .text_color(fg_alpha(palette.text, 0.85))
                                })
                                .child(
                                    crate::ui::icon(IconName::RotateCcw)
                                        .w(AI_COPY_ICON_SIZE)
                                        .h(AI_COPY_ICON_SIZE),
                                )
                                .folio_tooltip("ai-message", crate::i18n::ai::RETRY_ANSWER.get())
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    pane.retry_turn(run_start, cx)
                                })),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("ai-export-note-{run_start}")))
                            .size(AI_COPY_BUTTON_SIZE)
                            .rounded(AI_COPY_BUTTON_RADIUS)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(fg_alpha(palette.text, 0.55))
                            .hover(move |style| {
                                style
                                    .bg(fg_alpha(palette.text, 0.06))
                                    .text_color(fg_alpha(palette.text, 0.85))
                            })
                            .child(
                                crate::ui::icon(IconName::NotebookPen)
                                    .w(AI_COPY_ICON_SIZE)
                                    .h(AI_COPY_ICON_SIZE),
                            )
                            .folio_tooltip("ai-message", crate::i18n::ai::EXPORT_AS_NOTE.get())
                            .on_click(cx.listener(move |pane, _, _, cx| {
                                pane.export_assistant_run(run_start, run_end, cx)
                            })),
                    );
                if reduced_motion {
                    root.child(actions)
                } else {
                    root.child(actions.with_animation(
                        ("ai-actions-fade", run_start),
                        Animation::new(Duration::from_millis(200))
                            .with_easing(stream::ease_out_cubic_bezier),
                        |el, t| el.opacity(t),
                    ))
                }
            })
            .children(errors.into_iter().map(|err| {
                div()
                    .mt(SPACING.stack_tight)
                    .px(SPACING.inset)
                    .py(SPACING.stack_tight)
                    .rounded(RADIUS.card)
                    .border_1()
                    .border_color(ps.error_fg)
                    .text_size(ps.detail_size)
                    .text_color(ps.error_fg)
                    .child(err)
            }))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_turn_changes_card(
        &self,
        turn_id: &str,
        summary: &turn_changes::TurnChangeSummary,
        session_id: &str,
        root_dir: &Path,
        ui_font: &SharedString,
        code_font: &SharedString,
        palette: Palette,
        typo: AiTypography,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const COLLAPSED_LIMIT: usize = 3;
        let expanded = self.expanded_turn_cards.contains(turn_id);
        let total = summary.files.len();
        let visible_files = if expanded || total <= COLLAPSED_LIMIT {
            &summary.files[..]
        } else {
            &summary.files[..COLLAPSED_LIMIT]
        };

        let header_bg = mix_color(
            palette.surface,
            palette.text,
            if palette.is_dark() { 0.04 } else { 0.02 },
        );
        let icon_bg = fg_alpha(palette.text, if palette.is_dark() { 0.08 } else { 0.05 });
        let row_hover = fg_alpha(palette.text, if palette.is_dark() { 0.05 } else { 0.03 });
        let btn_hover = fg_alpha(palette.text, if palette.is_dark() { 0.08 } else { 0.05 });
        let border = subtle_border(palette.border);
        let add_fg = theme_color(if palette.is_dark() { 0x4ade80 } else { 0x16a34a });
        let add_tint = mix_color(palette.surface, 0x22c55e, 0.14);
        let del_fg = gpui_kit::rgb(palette.danger);

        let session_header = session_id.to_owned();
        let turn_header = turn_id.to_owned();
        let root_header = root_dir.to_path_buf();

        let session_view = session_id.to_owned();
        let turn_view = turn_id.to_owned();
        let root_view = root_dir.to_path_buf();

        let session_undo = session_id.to_owned();
        let turn_undo = turn_id.to_owned();
        let root_undo = root_dir.to_path_buf();

        let turn_toggle = turn_id.to_owned();

        div()
            .w_full()
            .min_w_0()
            .rounded(RADIUS.card)
            .border_1()
            .border_color(border)
            .bg(gpui_kit::rgb(palette.surface))
            .overflow_hidden()
            .font_family(ui_font.clone())
            .flex()
            .flex_col()
            .child(
                // Card header band
                div()
                    .w_full()
                    .px(SPACING.inset)
                    .py(SPACING.stack_tight)
                    .bg(header_bg)
                    .border_b_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(
                        div()
                            .id(SharedString::from(format!("turn-card-head-{turn_id}")))
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap(SPACING.inset_compact)
                            .cursor_pointer()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(AiPaneEvent::ReviewTurn {
                                    session: session_header.clone(),
                                    turn: turn_header.clone(),
                                    root: root_header.clone(),
                                    focus_path: None,
                                });
                            }))
                            .child(
                                div()
                                    .w(px(34.))
                                    .h(px(34.))
                                    .flex_shrink_0()
                                    .rounded(RADIUS.control)
                                    .bg(icon_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        crate::ui::icon(IconName::FileDiff)
                                            .w(px(16.))
                                            .h(px(16.))
                                            .text_color(fg_alpha(palette.text, 0.72)),
                                    ),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .text_size(typo.sm)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(gpui_kit::rgb(palette.text))
                                            .child(crate::i18n::ai::edited_files_count(total)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(typo.xs)
                                            .text_color(gpui_kit::rgb(palette.muted))
                                            .child(crate::i18n::ai::VIEW_CHANGES.get())
                                            .child(
                                                crate::ui::icon(IconName::ExternalLink)
                                                    .w(px(11.))
                                                    .h(px(11.)),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .flex_shrink_0()
                            .when(summary.all_restored, |row| {
                                row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .px(SPACING.inline)
                                        .py(px(4.))
                                        .text_size(typo.xs)
                                        .text_color(gpui_kit::rgb(palette.muted))
                                        .child(
                                            crate::ui::icon(IconName::Check)
                                                .w(px(12.))
                                                .h(px(12.)),
                                        )
                                        .child(crate::i18n::ai::TURN_UNDONE.get()),
                                )
                            })
                            .when(!summary.all_restored, |row| {
                                row.child(
                                    div()
                                        .id(SharedString::from(format!("turn-card-undo-{turn_id}")))
                                        .px(SPACING.inline)
                                        .py(px(5.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .cursor_pointer()
                                        .text_size(typo.sm)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(gpui_kit::rgb(palette.text))
                                        .hover(move |s| s.bg(btn_hover))
                                        .child(crate::i18n::ai::UNDO_TURN.get())
                                        .child(
                                            crate::ui::icon(IconName::RotateCcw)
                                                .w(px(13.))
                                                .h(px(13.)),
                                        )
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.emit(AiPaneEvent::UndoTurn {
                                                session: session_undo.clone(),
                                                turn: turn_undo.clone(),
                                                root: root_undo.clone(),
                                            });
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("turn-card-review-{turn_id}")))
                                    .px(SPACING.inset_compact)
                                    .py(px(5.))
                                    .rounded(RADIUS.control)
                                    .bg(gpui_kit::rgb(palette.surface))
                                    .border_1()
                                    .border_color(border)
                                    .cursor_pointer()
                                    .text_size(typo.sm)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui_kit::rgb(palette.text))
                                    .hover(move |s| s.bg(btn_hover))
                                    .child(crate::i18n::ai::VIEW_CHANGES.get())
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(AiPaneEvent::ReviewTurn {
                                            session: session_view.clone(),
                                            turn: turn_view.clone(),
                                            root: root_view.clone(),
                                            focus_path: None,
                                        });
                                    })),
                            ),
                    ),
            )
            .child(
                // Edited file rows
                div()
                    .w_full()
                    .py(SPACING.inline_tight)
                    .flex()
                    .flex_col()
                    .children(visible_files.iter().enumerate().map(|(idx, file)| {
                        let session = session_id.to_owned();
                        let turn = turn_id.to_owned();
                        let root = root_dir.to_path_buf();
                        let focus_path = file.path.clone();
                        div()
                            .id(SharedString::from(format!("turn-card-file-{turn_id}-{idx}")))
                            .w_full()
                            .px(SPACING.inset)
                            .py(px(7.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .hover(move |s| s.bg(row_hover))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(AiPaneEvent::ReviewTurn {
                                    session: session.clone(),
                                    turn: turn.clone(),
                                    root: root.clone(),
                                    focus_path: Some(focus_path.clone()),
                                });
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .items_baseline()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(typo.sm)
                                            .when(!file.dir_prefix.is_empty(), |row| {
                                                row.child(
                                                    div()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .text_color(gpui_kit::rgb(palette.muted))
                                                        .child(file.dir_prefix.clone()),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(gpui_kit::rgb(palette.text))
                                                    .child(file.file_name.clone()),
                                            ),
                                    )
                                    .when(file.created, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(RADIUS.chip)
                                                .bg(add_tint)
                                                .text_size(typo.xs)
                                                .text_color(add_fg)
                                                .child(crate::i18n::ai::FILE_CREATED_BADGE.get()),
                                        )
                                    })
                                    .when(file.conflict, |row| {
                                        row.child(
                                            crate::ui::icon(IconName::ShieldAlert)
                                                .w(px(12.))
                                                .h(px(12.))
                                                .flex_shrink_0()
                                                .text_color(del_fg),
                                        )
                                    })
                                    .when(file.restored && !summary.all_restored, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(typo.xs)
                                                .text_color(gpui_kit::rgb(palette.muted))
                                                .child(crate::i18n::ai::TURN_UNDONE.get()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .flex_shrink_0()
                                    .font_family(code_font.clone())
                                    .text_size(typo.sm)
                                    .font_weight(FontWeight::MEDIUM)
                                    .when(file.added > 0 || file.removed == 0, |row| {
                                        row.child(
                                            div()
                                                .text_color(add_fg)
                                                .child(format!("+{}", file.added)),
                                        )
                                    })
                                    .when(file.removed > 0, |row| {
                                        row.child(
                                            div()
                                                .text_color(del_fg)
                                                .child(format!("-{}", file.removed)),
                                        )
                                    }),
                            )
                    })),
            )
            .when(total > COLLAPSED_LIMIT, |card| {
                let label = if expanded {
                    crate::i18n::ai::COLLAPSE_FILES.get().to_owned()
                } else {
                    crate::i18n::ai::show_more_files(total - COLLAPSED_LIMIT)
                };
                let chevron = if expanded {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronRight
                };
                card.child(
                    div()
                        .id(SharedString::from(format!("turn-card-more-{turn_id}")))
                        .w_full()
                        .px(SPACING.inset)
                        .py(px(8.))
                        .border_t_1()
                        .border_color(border)
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .text_size(typo.sm)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(gpui_kit::rgb(palette.text))
                        .hover(move |s| s.bg(row_hover))
                        .child(label)
                        .child(
                            crate::ui::icon(chevron)
                                .w(px(13.))
                                .h(px(13.))
                                .text_color(gpui_kit::rgb(palette.muted)),
                        )
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            if !pane.expanded_turn_cards.remove(&turn_toggle) {
                                pane.expanded_turn_cards.insert(turn_toggle.clone());
                            }
                            cx.notify();
                        })),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_process_group(
        &self,
        steps: &[ProcessStep<'_>],
        ui_font: &SharedString,
        code_font: &SharedString,
        palette: Palette,
        ps: ProcessStyle,
        rose_elapsed: Option<f32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(first) = steps.first() else {
            return div().into_any_element();
        };
        let (first_msg, first_part) = first.ids();
        let group_key = (first_msg, first_part);

        // Single standalone thinking step renders cleanly as one line without double nesting.
        if steps.len() == 1
            && let ProcessStep::Thinking {
                msg_idx,
                part_idx,
                text,
                duration_ms,
                streaming,
            } = first
        {
            let title = if *streaming {
                crate::i18n::ai::STILL_THINKING.get().to_owned()
            } else if let Some(ms) = *duration_ms {
                crate::i18n::ai::thought_for(&format_thinking_duration(ms))
            } else {
                crate::i18n::ai::THINKING_PROCESS.get().to_owned()
            };
            let msg_idx = *msg_idx;
            let part_idx = *part_idx;
            let running = *streaming;
            let expanded = running || self.expanded_thinking.contains(&(msg_idx, part_idx));
            return div()
                .flex()
                .flex_col()
                .gap(ps.row_gap)
                .child(
                    render_process_header(
                        SharedString::from(format!("ai-think-hdr-{msg_idx}-{part_idx}")),
                        Some(IconName::Brain),
                        title,
                        *streaming,
                        false,
                        expanded,
                        rose_elapsed,
                        ps,
                    )
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        if !running && !pane.expanded_thinking.remove(&(msg_idx, part_idx)) {
                            pane.expanded_thinking.insert((msg_idx, part_idx));
                        }
                        cx.notify();
                    })),
                )
                .when(expanded && !text.trim().is_empty(), |col| {
                    let (visible_text, front_chars) = self
                        .stream_pacers
                        .get(&StreamPartKey::Thinking(msg_idx, part_idx))
                        .filter(|p| *streaming && !p.is_settled())
                        .map(|p| (p.visible_text().to_owned(), Some(p.front_chars())))
                        .unwrap_or_else(|| ((*text).to_owned(), None));
                    col.child(
                        div()
                            .ml(SPACING.stack)
                            .pl(SPACING.inset)
                            .border_l_1()
                            .border_color(ps.guide_line)
                            .child(render_thinking_detail(
                                SharedString::from(format!("ai-think-body-{msg_idx}-{part_idx}")),
                                visible_text,
                                *streaming,
                                front_chars,
                                palette.is_dark(),
                                cx.reduce_motion(),
                                ui_font,
                                ps,
                            )),
                    )
                })
                .into_any_element();
        }

        let any_running = steps.iter().any(|s| match s {
            ProcessStep::Thinking { streaming, .. } => *streaming,
            ProcessStep::Tool { block, .. } => !block.done,
        });
        let any_error = steps.iter().any(|s| match s {
            ProcessStep::Thinking { .. } => false,
            ProcessStep::Tool { block, .. } => block.is_error,
        });
        let group_expanded = !self.collapsed_tool_groups.contains(&group_key);
        let title = process_group_title(steps, any_running);
        let header_icon = process_group_icon(steps);

        div()
            .flex()
            .flex_col()
            .gap(ps.row_gap)
            .child(
                render_process_header(
                    SharedString::from(format!("ai-proc-grp-{first_msg}-{first_part}")),
                    Some(header_icon),
                    title,
                    any_running,
                    any_error,
                    group_expanded,
                    rose_elapsed,
                    ps,
                )
                .on_click(cx.listener(move |pane, _, _, cx| {
                    if !pane.collapsed_tool_groups.remove(&group_key) {
                        pane.collapsed_tool_groups.insert(group_key);
                    }
                    cx.notify();
                })),
            )
            .when(group_expanded, |col| {
                col.child(
                    div()
                        .ml(SPACING.stack)
                        .pl(SPACING.inset)
                        .border_l_1()
                        .border_color(ps.guide_line)
                        .flex()
                        .flex_col()
                        .gap(ps.row_gap)
                        .children(steps.iter().map(|step| match step {
                            ProcessStep::Thinking {
                                msg_idx,
                                part_idx,
                                text,
                                duration_ms,
                                streaming,
                            } => {
                                let msg_idx = *msg_idx;
                                let part_idx = *part_idx;
                                let running = *streaming;
                                let expanded = running
                                    || self.expanded_thinking.contains(&(msg_idx, part_idx));
                                let label = if *streaming {
                                    crate::i18n::ai::STILL_THINKING.get().to_owned()
                                } else if let Some(ms) = *duration_ms {
                                    crate::i18n::ai::thought_for(&format_thinking_duration(ms))
                                } else {
                                    crate::i18n::ai::THINKING_PROCESS.get().to_owned()
                                };
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(ps.row_gap)
                                    .child(
                                        render_process_header(
                                            SharedString::from(format!(
                                                "ai-think-sub-{msg_idx}-{part_idx}"
                                            )),
                                            Some(IconName::Brain),
                                            label,
                                            *streaming,
                                            false,
                                            expanded,
                                            rose_elapsed,
                                            ps,
                                        )
                                        .on_click(
                                            cx.listener(move |pane, _, _, cx| {
                                                if !running
                                                    && !pane
                                                        .expanded_thinking
                                                        .remove(&(msg_idx, part_idx))
                                                {
                                                    pane.expanded_thinking
                                                        .insert((msg_idx, part_idx));
                                                }
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .when(expanded && !text.trim().is_empty(), |box_| {
                                        let (visible_text, front_chars) = self
                                            .stream_pacers
                                            .get(&StreamPartKey::Thinking(msg_idx, part_idx))
                                            .filter(|p| *streaming && !p.is_settled())
                                            .map(|p| {
                                                (p.visible_text().to_owned(), Some(p.front_chars()))
                                            })
                                            .unwrap_or_else(|| ((*text).to_owned(), None));
                                        box_.child(render_thinking_detail(
                                            SharedString::from(format!(
                                                "ai-think-subbody-{msg_idx}-{part_idx}"
                                            )),
                                            visible_text,
                                            *streaming,
                                            front_chars,
                                            palette.is_dark(),
                                            cx.reduce_motion(),
                                            ui_font,
                                            ps,
                                        ))
                                    })
                                    .into_any_element()
                            }
                            ProcessStep::Tool {
                                msg_idx,
                                part_idx,
                                block,
                            } => self.render_tool_step_detail(
                                *msg_idx, *part_idx, block, ui_font, code_font, palette, ps,
                                window, cx,
                            ),
                        })),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_tool_step_detail(
        &self,
        msg_idx: usize,
        part_idx: usize,
        block: &ToolBlock,
        ui_font: &SharedString,
        code_font: &SharedString,
        palette: Palette,
        ps: ProcessStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_file_edit = matches!(block.name.as_str(), "edit" | "write" | "apply_edits");
        let is_shell = matches!(block.name.as_str(), "bash" | "powershell");
        let is_cmd = is_shell || block.name == "run_python";
        let mode = self.settings.tool_execution_view;
        let icon = if is_cmd {
            IconName::Terminal
        } else if is_file_edit {
            IconName::PencilLine
        } else if matches!(block.name.as_str(), "read" | "batch_search" | "quick_outline" | "read_slices") {
            IconName::FileText
        } else {
            IconName::Wrench
        };
        let row_id = SharedString::from(format!("ai-cmd-row-{msg_idx}-{part_idx}"));
        if mode == ToolExecutionView::Minimal {
            let text = crate::i18n::ai::tool_status_label(&block.name, block.done, block.is_error);
            return render_command_detail_row(
                row_id,
                icon,
                text,
                block.done,
                block.is_error,
                None,
                ui_font,
                code_font,
                ps,
            )
            .into_any_element();
        }

        // The two payloads belong to the tool call, even when its summary is a file diff.
        let details = (mode == ToolExecutionView::Detailed
            && (!block.args.is_null() || !block.output.is_empty()))
        .then(|| {
            div().flex().flex_col().gap(ps.row_gap).children(
                [
                    (
                        "input",
                        crate::i18n::ai::INPUT_ARGS_LABEL.get(),
                        block.args_pretty(),
                        ps.fg_secondary,
                    ),
                    (
                        "output",
                        crate::i18n::ai::OUTPUT_LABEL.get(),
                        (!block.output.is_empty()).then(|| SharedString::from(block.output.clone())),
                        if block.is_error {
                            ps.error_fg
                        } else {
                            ps.fg_secondary
                        },
                    ),
                ]
                .into_iter()
                .filter_map(|(kind, title, text, color)| {
                    let text = text?;
                    let key = if kind == "input" {
                        StreamPartKey::ToolArgs(msg_idx, part_idx)
                    } else {
                        StreamPartKey::ToolOutput(msg_idx, part_idx)
                    };
                    let decode_content = self
                        .stream_pacers
                        .get(&key)
                        .filter(|p| !p.is_settled() && !cx.reduce_motion())
                        .map(|p| {
                            let tick = self.stream_epoch.elapsed().as_millis() as u64
                                / stream::DECODE_FLICKER_MS;
                            let base_style = TextStyle {
                                font_family: code_font.clone(),
                                font_size: ps.detail_size.into(),
                                color: color.into(),
                                ..Default::default()
                            };
                            stream::build_decode_styled_text_known_chars(
                                p.visible_text(),
                                p.revealed_chars(),
                                p.front_chars(),
                                &base_style,
                                tick,
                                palette.is_dark(),
                            )
                        });
                    Some(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(
                                div()
                                    .text_size(ps.meta_size)
                                    .text_color(ps.fg_tertiary)
                                    .child(title),
                            )
                            .child({
                                let scroll = window
                                    .use_keyed_state(
                                        (SharedString::from(format!(
                                            "tool-scroll-{kind}-{msg_idx}-{part_idx}"
                                        )), 2usize),
                                        cx,
                                        |_, _| ScrollHandle::new(),
                                    )
                                    .read(cx)
                                    .clone();
                                div()
                                    .relative()
                                    .on_scroll(|_, _, cx| cx.stop_propagation())
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "tool-{kind}-{msg_idx}-{part_idx}"
                                            )))
                                            .p(SPACING.inset_compact)
                                            .pr(px(16.))
                                            .max_h(px(180.))
                                            .overflow_y_scroll()
                                            .track_scroll(&scroll)
                                            .rounded(RADIUS.control)
                                            .bg(gpui_kit::rgb(palette.code_background))
                                            .font_family(code_font.clone())
                                            .text_size(ps.detail_size)
                                            .text_color(color)
                                            .map(|box_| match decode_content {
                                                Some(styled) => box_.child(styled),
                                                None => box_.child(text),
                                            }),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .child(crate::ui::scrollbar_vertical(&scroll)),
                                    )
                            }),
                    )
                }),
            )
        });

        if is_file_edit && !block.diffs.is_empty() {
            return div()
                .flex()
                .flex_col()
                .gap(ps.row_gap)
                .children(block.diffs.iter().enumerate().map(|(diff_idx, diff)| {
                    let target = self.session.borrow().resolve_tool_path(&diff.path);
                    let diff_key = format!("{msg_idx}:{part_idx}:{diff_idx}:{}", diff.path);
                    let unviewed = !self.viewed_diff_files.contains(&diff_key);
                    let is_created = diff.created || (block.name == "write" && diff.removed == 0 && diff.added > 0);
                    let row = render_file_edit_row(
                        SharedString::from(format!("ai-file-row-{msg_idx}-{part_idx}-{diff_idx}")),
                        diff,
                        is_created,
                        block.is_error,
                        unviewed,
                        code_font,
                        palette,
                        ps,
                        cx.listener({
                            let diff_key = diff_key.clone();
                            let target = target.clone();
                            move |pane, _, _, cx| {
                                pane.viewed_diff_files.insert(diff_key.clone());
                                cx.emit(AiPaneEvent::OpenFile(target.clone()));
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }),
                        cx.listener({
                            let diff_key = diff_key.clone();
                            move |pane, _, _, cx| {
                                pane.viewed_diff_files.insert(diff_key.clone());
                                if !pane.expanded_diffs.remove(&(msg_idx, part_idx)) {
                                    pane.expanded_diffs.insert((msg_idx, part_idx));
                                }
                                cx.notify();
                            }
                        }),
                    );
                    div().min_w_0().flex().flex_col().child(row).when(
                        self.expanded_diffs.contains(&(msg_idx, part_idx))
                            && (!diff.lines.is_empty()
                                || diff
                                    .patch
                                    .as_ref()
                                    .is_some_and(|patch| !patch.line_numbers.is_empty())),
                        |el| {
                            el.child(
                                self.render_diff_card(
                                    format!("ai-diff-{msg_idx}-{part_idx}-{diff_idx}-{}", block.id)
                                        .into(),
                                    diff,
                                    code_font,
                                    palette,
                                    window,
                                    cx,
                                ),
                            )
                        },
                    )
                }))
                .children(details)
                .into_any_element();
        }

        let text = if is_shell {
            let raw = block
                .args
                .get("command")
                .and_then(|v| v.as_str())
                .map(|c| c.lines().next().unwrap_or(c).trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| block.summary.clone());
            if block.is_error {
                format!("Command failed ({raw})")
            } else {
                raw
            }
        } else {
            block.summary.clone()
        };

        let detail_font = if is_shell { code_font } else { ui_font };
        let row = render_command_detail_row(
            row_id.clone(),
            icon,
            text,
            block.done,
            block.is_error,
            block.duration_ms,
            detail_font,
            code_font,
            ps,
        )
        .with_animation(
            (row_id, 2usize),
            Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
            |el, t| el.opacity(t).top(px(4.0 * (1.0 - t))),
        );

        div()
            .flex()
            .flex_col()
            .gap(ps.row_gap)
            .child(row)
            .children(details)
            .into_any_element()
    }
}
