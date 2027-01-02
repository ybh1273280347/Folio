//! ChatPane state initialization, session sync, slash commands, paste, and prompt submission.

use super::*;

impl ChatPane {
    pub fn new(
        session: Rc<RefCell<Session>>,
        settings: AppSettings,
        math: Entity<MathRenderer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mermaid = cx.new(|cx| MermaidRenderer::new(true, cx));
        let find = find::TranscriptFind::new(window, cx);
        let md_extensions = crate::markdown::extensions::preview_markdown_extensions(
            &math, MathDisplaySize::Ai, cx,
        )
            .plugin(mermaid.read(cx).plugin(mermaid.downgrade()));
        let sub_math = cx.subscribe(&math, |_, _, event: &MathReady, cx| {
            if matches!(event, MathReady::Ready) {
                cx.notify();
            }
        });
        let sub_mermaid = cx.subscribe(&mermaid, |_, _, event: &MermaidEvent, cx| match event {
            MermaidEvent::Ready => cx.notify(),
            MermaidEvent::OpenLightbox { tree, image } => {
                cx.emit(AiPaneEvent::OpenMermaidLightbox {
                    tree: Arc::clone(tree),
                    image: Arc::clone(image),
                });
            }
        });
        let quote_view = cx.entity().downgrade();
        let quote_window = window.window_handle();
        let sub_pane_keys = cx.intercept_keystrokes(move |event, window, cx| {
            let modifiers = event.keystroke.modifiers;
            if window.window_handle() == quote_window
                && event.keystroke.key == "l"
                && modifiers.control
                && modifiers.number_of_modifiers() == 1
            {
                let _ = quote_view.update(cx, |pane, cx| {
                    if pane.quote_popover.is_some() {
                        pane.insert_answer_quote(window, cx);
                        cx.stop_propagation();
                    }
                });
            }
            if window.window_handle() == quote_window
                && event.keystroke.key == "escape"
                && event.keystroke.modifiers.number_of_modifiers() == 0
            {
                let _ = quote_view.update(cx, |pane, cx| {
                    if pane.overlay.is_some() && pane.overlay_focus.contains_focused(window, cx) {
                        pane.close_overlay(window, cx);
                        cx.stop_propagation();
                    } else if pane.editing_entry.is_some()
                        && pane.edit_input.read(cx).focus_handle(cx).contains_focused(window, cx)
                    {
                        if !pane.session.borrow().is_rewinding {
                            pane.editing_entry = None;
                            pane.focus(window, cx);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    } else if pane.question_overflow.take().is_some() {
                        cx.notify();
                        cx.stop_propagation();
                    } else if pane.editing_question.is_some() {
                        pane.cancel_editing_question(window, cx);
                        cx.stop_propagation();
                    } else if pane.minimap_hover_index.is_some()
                        || pane.minimap_pending_index.is_some()
                        || pane.minimap_rail_hovered
                    {
                        pane.minimap_clock.cancel();
                        pane.minimap_hover_index = None;
                        pane.minimap_pending_index = None;
                        pane.minimap_rail_hovered = false;
                        pane.minimap_dragging = false;
                        pane.minimap_warm_until = None;
                        cx.notify();
                        cx.stop_propagation();
                    } else if pane.quote_popover.is_some() {
                        pane.dismiss_quote(cx);
                        cx.stop_propagation();
                    }
                });
            }
        });
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 7)
                .submit_on_enter(true)
        });
        let edit_input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 7).submit_on_enter(true));
        let sub_edit = cx.subscribe_in(&edit_input, window, |pane, _, event: &InputEvent, _, cx| {
            match event {
                InputEvent::PressEnter { shift: false, .. } => pane.submit_inline_edit(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        });
        let model_search_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::ai::MODEL_SEARCH_PLACEHOLDER.get()));
        let ext_input = cx.new(|cx| InputState::new(window, cx).placeholder(crate::i18n::ai::EXT_INPUT_PLACEHOLDER.get()));
        let ext_textarea = cx.new(|cx| TextareaState::new(window, cx).placeholder(crate::i18n::ai::EXT_TEXTAREA_PLACEHOLDER.get()));

        let sub_input = cx.subscribe_in(
            &input,
            window,
            |pane, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let input = state.read(cx);
                    if !input.is_composing() {
                        if input.value().is_empty() && matches!(pane.prompt_display, composer::PromptDisplay::Expanded) {
                            pane.prompt_display = composer::PromptDisplay::Auto;
                        } else if pane.prompt_display.should_fold(&input.value()) {
                            let full = pane.prompt_display.content(input.content());
                            pane.prompt_display = composer::PromptDisplay::Folded(full);
                            state.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                    }
                    let val = state.read(cx).value().to_string();
                    if val != pane.last_input_text {
                        pane.last_input_text = val.clone();
                        pane.slash_index = 0;
                    }
                    if pane.dismissed_slash_text.as_deref() != Some(val.as_str()) {
                        pane.dismissed_slash_text = None;
                    }
                    let is_open = pane
                        .slash_query(cx)
                        .is_some_and(|q| !pane.filtered_slash_items(&q).is_empty());
                    if is_open && !pane.slash_was_open {
                        pane.slash_anim_gen = pane.slash_anim_gen.wrapping_add(1);
                    }
                    pane.slash_was_open = is_open;
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } => {
                    if let Some(q) = pane.slash_query(cx)
                        && !pane.filtered_slash_items(&q).is_empty()
                    {
                        return;
                    }
                    pane.send_prompt(window, cx);
                }
                _ => {}
            },
        );
        let sub_model_search = cx.subscribe(&model_search_input, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        let sub_ext = cx.subscribe_in(
            &ext_input,
            window,
            |pane, _, event: &InputEvent, _window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    pane.submit_pending_ext_text(false, cx);
                }
            },
        );

        let question_input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 5).submit_on_enter(true)
            .placeholder(crate::i18n::ai::ASK_SELECTION.get()));
        let sub_question = cx.subscribe_in(&question_input, window, |pane, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::PressEnter { shift: false, .. } => pane.confirm_question(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        });
        let mut pane = Self {
            questions: Rc::default(),
            answer_views: RefCell::default(),
            find,
            submitted_questions: Vec::new(),
            question_input,
            question_bounds: Rc::default(),
            editing_question: None,
            question_overflow: None,
            question_scroll: ScrollHandle::new(),
            session,
            project_name: None,
            settings,
            active_file: None,
            attach_active_file: false,
            quote_popover: None,
            quote_drag: None,
            quote_bounds: Rc::new(Cell::new(Bounds::default())),
            links: Default::default(),
            link_velocity: Default::default(),
            pasted_images: Vec::new(),
            overlay: None,
            overlay_open: false,
            overlay_presence: crate::ui::MotionPresence::default(),
            overlay_focus: cx.focus_handle(),
            editing_entry: None,
            edit_input,
            next_image_id: 1,
            pending_ext_prefill: None,
            pending_composer_text: None,
            submitted_draft: composer::SubmittedDraft::Empty,
            ext_input,
            ext_textarea,
            toast: None,
            toast_task: Task::ready(()),
            toast_anim_gen: 0,
            transcript_reset_gen: 0,
            startup_error_task: Task::ready(()),
            error_dismiss_tasks: HashMap::new(),
            minimap_hover_index: None,
            minimap_pending_index: None,
            minimap_display_index: None,
            minimap_rail_hovered: false,
            minimap_dragging: false,
            minimap_rail_bounds: Rc::new(Cell::new(Bounds::default())),
            minimap_clock: crate::ui::HoverIntentClock::new(),
            minimap_presence: std::cell::RefCell::new(crate::ui::MotionPresence::default()),
            minimap_velocity: crate::ui::PointerVelocityTracker::new(),
            minimap_warm_until: None,
            model_popover_open: false,
            model_popover_anim_gen: 0,
            model_search_input,
            favorite_models: load_favorite_models(),
            slash_anim_gen: 0,
            slash_was_open: false,
            slash_index: 0,
            slash_scroll: ScrollHandle::new(),
            last_input_text: String::new(),
            prompt_display: composer::PromptDisplay::Auto,
            dismissed_slash_text: None,
            collapsed_tool_groups: HashSet::new(),
            expanded_thinking: HashSet::new(),
            expanded_diffs: HashSet::new(),
            expanded_tag_receipts: HashSet::new(),
            expanded_approval_groups: HashSet::new(),
            toggled_task_processes: HashSet::new(),
            viewed_diff_files: HashSet::new(),
            turn_changes: HashMap::new(),
            turn_diff_cache: HashMap::new(),
            expanded_turn_cards: HashSet::new(),
            turn_changes_loaded: false,
            turn_changes_gen: 0,
            turn_changes_task: Task::ready(()),
            input,
            _math: math,
            _mermaid: mermaid,
            md_extensions,
            cached_md_style: None,
            transcript_layout: Rc::new(RefCell::new(TranscriptHeightIndex::new(f32::from(
                SPACING.group_tight,
            )))),
            mounted_item_slots: HashMap::new(),
            message_to_item: Vec::new(),
            turn_preview_cache: HashMap::new(),
            header_height_px: Rc::new(Cell::new(0.0)),
            scroll: ScrollHandle::new(),
            stick_to_bottom: true,
            scroll_glide: ScrollGlide::default(),
            scroll_glide_target: None,
            stream_pacers: HashMap::new(),
            waiting_state: waiting::WaitingState::default(),
            waiting_visual: None,
            last_stream_frame: None,
            stream_epoch: std::time::Instant::now(),
            action_bar_reveal: HashMap::new(),
            _subscriptions: vec![
                sub_question,
                sub_input,
                sub_edit,
                sub_model_search,
                sub_ext,
                sub_math,
                sub_mermaid,
                sub_pane_keys,
            ],
        };
        if pane.session.borrow().startup_error.is_some() {
            pane.schedule_startup_error_auto_dismiss(cx);
        }
        if pane.session.borrow().messages.iter().any(|m| {
            matches!(m, ChatMessage::User { entry_id: Some(_), .. })
        }) {
            pane.refresh_turn_changes(None, cx);
        }
        pane
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window, cx);
        cx.notify();
    }

    pub(super) fn refresh_turn_changes(&mut self, only_turn: Option<String>, cx: &mut Context<Self>) {
        let (cwd, session_id) = {
            let session = self.session.borrow();
            (session.cwd.clone(), session.runtime_id.clone())
        };
        self.turn_changes_gen = self.turn_changes_gen.wrapping_add(1);
        if session_id.is_empty() {
            return;
        }
        let target_turn = if self.turn_changes_loaded {
            only_turn
        } else {
            None
        };
        // A superseding refresh must include the turn whose task it cancels.
        self.turn_changes_loaded = false;
        let generation = self.turn_changes_gen;
        let mut cache = self.turn_diff_cache.clone();
        self.turn_changes_task = cx.spawn(async move |this, cx| {
            let target_for_bg = target_turn.clone();
            let (loaded, updated_cache) = cx
                .background_executor()
                .spawn(async move {
                    let map = turn_changes::load_turn_changes(
                        &cwd,
                        &session_id,
                        target_for_bg.as_deref(),
                        &mut cache,
                    );
                    (map, cache)
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.turn_changes_gen != generation {
                    return;
                }
                let loaded = match loaded {
                    Ok(map) => map,
                    Err(error) => {
                        log::warn!("读取本轮修改失败：{error:#}");
                        return;
                    }
                };
                pane.turn_changes_loaded = true;
                if updated_cache.len() <= turn_changes::MAX_DIFF_CACHE_ENTRIES {
                    pane.turn_diff_cache = updated_cache;
                } else {
                    pane.turn_diff_cache.clear();
                }
                if let Some(turn_id) = target_turn {
                    match loaded.into_iter().next() {
                        Some((_, summary)) => {
                            pane.turn_changes.insert(turn_id, summary);
                        }
                        None => {
                            pane.turn_changes.remove(&turn_id);
                        }
                    }
                } else {
                    pane.turn_changes = loaded;
                }
                cx.notify();
            });
        });
    }

    pub(super) fn apply_session_changes(&mut self, changes: SessionChanges, cx: &mut Context<Self>) {
        if changes.reset_transcript || changes.answer_replaced {
            self.turn_preview_cache.clear();
        }
        if changes.reset_transcript {
            self.transcript_reset_gen = self.transcript_reset_gen.wrapping_add(1);
            self.error_dismiss_tasks.clear();
            self.find.reset();
            self.links = LinkPopover::default();
            self.answer_views.get_mut().clear();
            self.transcript_layout.borrow_mut().clear();
            self.mounted_item_slots.clear();
            self.message_to_item.clear();
            self.header_height_px.set(0.0);
            self.collapsed_tool_groups.clear();
            self.expanded_thinking.clear();
            self.expanded_diffs.clear();
            self.expanded_tag_receipts.clear();
            self.expanded_approval_groups.clear();
            self.toggled_task_processes.clear();
            self.viewed_diff_files.clear();
            self.turn_changes.clear();
            self.expanded_turn_cards.clear();
            self.turn_changes_loaded = false;
            self.quote_popover = None;
            self.quote_drag = None;
            self.stream_pacers.clear();
            self.waiting_state.reset();
            self.waiting_visual = None;
            self.last_stream_frame = None;
            self.action_bar_reveal.clear();
            self.refresh_turn_changes(None, cx);
        }
        if changes.agent_settled && !changes.reset_transcript {
            let latest_turn = self.session.borrow().messages.iter().rev().find_map(|msg| {
                match msg {
                    ChatMessage::User { entry_id: Some(id), .. } => Some(id.clone()),
                    _ => None,
                }
            });
            if let Some(turn_id) = latest_turn {
                self.refresh_turn_changes(Some(turn_id), cx);
            }
        }
        if changes.follow_output && !self.find.open {
            self.scroll_to_bottom();
        }
        if let Some((text, is_error)) = changes.toast {
            self.show_toast(text, is_error, cx);
        }
        if changes.startup_error_set {
            self.schedule_startup_error_auto_dismiss(cx);
        }
        for idx in changes.new_error_notices {
            self.schedule_notice_auto_dismiss(idx, cx);
        }
        for idx in changes.new_assistant_errors {
            self.schedule_assistant_error_auto_dismiss(idx, cx);
        }
        if let Some(prefill) = changes.extension_prefill {
            self.pending_ext_prefill = Some(prefill);
        }
        if let Some(text) = changes.composer_text {
            self.pending_composer_text = Some(text);
        }
        if let Some(accepted) = changes.prompt_accepted {
            self.submitted_draft.acknowledge(accepted);
            if !accepted && !self.submitted_questions.is_empty() {
                self.submitted_questions.append(Rc::make_mut(&mut self.questions));
                self.questions = Rc::new(std::mem::take(&mut self.submitted_questions));
                cx.emit(AiPaneEvent::QuestionsChanged);
            }
            self.submitted_questions.clear();
        }
        if changes.edit_applied {
            self.editing_entry = None;
            self.stick_to_bottom = true;
        }
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let handle = self.input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    pub(super) fn open_overlay(&mut self, image: Arc<gpui::Image>, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = Some((image, window.focused(cx)));
        self.overlay_open = true;
        window.focus(&self.overlay_focus, cx);
        cx.notify();
    }

    pub(super) fn submit_inline_edit(&mut self, cx: &mut Context<Self>) {
        let (body, _) = encode_prompt_body(&self.edit_input.read(cx).content());
        let result = {
            let mut session = self.session.borrow_mut();
            let Some(entry_id) = self.editing_entry.as_deref() else { return };
            let Some(ChatMessage::User { prompt_prefix, images, .. }) = session.messages.iter().find(
                |message| matches!(message, ChatMessage::User { entry_id: Some(id), .. } if id == entry_id),
            ) else { return };
            if body.is_empty() && prompt_prefix.is_empty() && images.is_empty() {
                return;
            }
            let payload = format!("{prompt_prefix}{body}");
            session.edit_message(entry_id, &payload, &decode_prompt_body(&body).text().replace('\u{2063}', ""))
        };
        if let Err(error) = result {
            self.show_toast(crate::i18n::ai::command_failed(crate::i18n::ai::EDIT_MESSAGE.get(), &error), true, cx);
        }
        cx.notify();
    }

    pub(super) fn retry_turn(&mut self, run_start: usize, cx: &mut Context<Self>) {
        let result = {
            let mut session = self.session.borrow_mut();
            if session.is_streaming {
                return;
            }
            let target = session.messages[..run_start].iter().rev().find_map(|msg| {
                if let ChatMessage::User {
                    entry_id: Some(id),
                    body,
                    prompt_prefix,
                    ..
                } = msg
                {
                    let (encoded, _) = encode_prompt_body(&body.input);
                    let title = decode_prompt_body(&encoded).text().replace('\u{2063}', "");
                    Some((id.clone(), format!("{prompt_prefix}{encoded}"), title))
                } else {
                    None
                }
            });
            let Some((entry_id, payload, title)) = target else {
                return;
            };
            session.edit_message(&entry_id, &payload, &title)
        };
        if let Err(error) = result {
            self.show_toast(
                crate::i18n::ai::command_failed(crate::i18n::ai::RETRY_ANSWER.get(), &error),
                true,
                cx,
            );
        } else {
            self.stick_to_bottom = true;
            self.stream_pacers.clear();
            self.waiting_state.reset();
            self.waiting_visual = None;
            self.action_bar_reveal.remove(&run_start);
        }
        cx.notify();
    }

    pub(super) fn step_stream_presentation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        let dt = self
            .last_stream_frame
            .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .min(stream::MAX_FRAME_DT);
        let reduced_motion = cx.reduce_motion();
        let detailed_tools = self.settings.tool_execution_view == ToolExecutionView::Detailed;

        let (is_waiting_first_chunk, has_any_streaming) = {
            let session = self.session.borrow();
            let msgs = &session.messages;
            let last_assistant_start = msgs
                .iter()
                .rposition(|m| !matches!(m, ChatMessage::Assistant { .. }))
                .map(|i| i + 1)
                .unwrap_or(0);

            let mut waiting_first = false;
            let mut any_streaming = session.is_streaming;

            if last_assistant_start < msgs.len() {
                let mut total_parts = 0usize;
                for (m_idx, msg) in msgs.iter().enumerate().skip(last_assistant_start) {
                    let ChatMessage::Assistant {
                        parts, streaming, ..
                    } = msg
                    else {
                        continue;
                    };
                    if *streaming {
                        any_streaming = true;
                    }
                    let msg_streaming = *streaming || session.is_streaming;
                    for (p_idx, part) in parts.iter().enumerate() {
                        total_parts += 1;
                        match part {
                            AssistantPart::Text(text) => {
                                let key = StreamPartKey::Text(m_idx, p_idx);
                                if msg_streaming || self.stream_pacers.contains_key(&key) {
                                    let pacer = self.stream_pacers.entry(key).or_insert_with(|| {
                                        if msg_streaming {
                                            stream::StreamPacer::new(stream::ReleaseUnit::Word, 0.0)
                                        } else {
                                            stream::StreamPacer::settled(
                                                text.as_str(),
                                                stream::ReleaseUnit::Word,
                                                0.0,
                                            )
                                        }
                                    });
                                    pacer.sync_source(text.as_str(), msg_streaming);
                                }
                            }
                            AssistantPart::Thinking {
                                text,
                                streaming: p_stream,
                                ..
                            } => {
                                let key = StreamPartKey::Thinking(m_idx, p_idx);
                                let overshoot = 2.4 * stream::SOFT_EDGE_CHARS;
                                if *p_stream || self.stream_pacers.contains_key(&key) {
                                    let pacer = self.stream_pacers.entry(key).or_insert_with(|| {
                                        if *p_stream {
                                            stream::StreamPacer::new(
                                                stream::ReleaseUnit::Word,
                                                overshoot,
                                            )
                                        } else {
                                            stream::StreamPacer::settled(
                                                text,
                                                stream::ReleaseUnit::Word,
                                                overshoot,
                                            )
                                        }
                                    });
                                    pacer.sync_source(text, *p_stream);
                                }
                            }
                            AssistantPart::Tool(block) if detailed_tools => {
                                let running = !block.done;
                                let overshoot = stream::DECODE_TAIL_CHARS as f32;
                                if !block.args.is_null() {
                                    let key = StreamPartKey::ToolArgs(m_idx, p_idx);
                                    if running || self.stream_pacers.contains_key(&key) {
                                        if let Some(json) = block.args_pretty() {
                                            let pacer =
                                                self.stream_pacers.entry(key).or_insert_with(|| {
                                                    if running {
                                                        stream::StreamPacer::new(
                                                            stream::ReleaseUnit::Letter,
                                                            overshoot,
                                                        )
                                                    } else {
                                                        stream::StreamPacer::settled(
                                                            json.as_ref(),
                                                            stream::ReleaseUnit::Letter,
                                                            overshoot,
                                                        )
                                                    }
                                                });
                                            pacer.sync_source(json.as_ref(), running);
                                        }
                                    }
                                }
                                if !block.output.is_empty() {
                                    let key = StreamPartKey::ToolOutput(m_idx, p_idx);
                                    if running || self.stream_pacers.contains_key(&key) {
                                        let pacer =
                                            self.stream_pacers.entry(key).or_insert_with(|| {
                                                if running {
                                                    stream::StreamPacer::new(
                                                        stream::ReleaseUnit::Letter,
                                                        overshoot,
                                                    )
                                                } else {
                                                    stream::StreamPacer::settled(
                                                        &block.output,
                                                        stream::ReleaseUnit::Letter,
                                                        overshoot,
                                                    )
                                                }
                                            });
                                        pacer.sync_source(&block.output, running);
                                    }
                                }
                            }
                            AssistantPart::Tool(_) => {}
                        }
                    }
                }
                if any_streaming && total_parts == 0 {
                    waiting_first = true;
                }
            }
            (waiting_first, any_streaming)
        };

        let mut any_pacer_active = false;
        let mut any_text_advanced = false;
        for pacer in self.stream_pacers.values_mut() {
            let prev_len = pacer.visible_text().len();
            if pacer.advance(dt, reduced_motion) {
                any_pacer_active = true;
            }
            if pacer.visible_text().len() > prev_len {
                any_text_advanced = true;
            }
        }

        // Prune settled pacers once the stream is completely over so history stays zero-cost.
        if !has_any_streaming && !any_pacer_active {
            self.stream_pacers.retain(|_, p| !p.is_settled());
        }

        self.waiting_visual =
            self.waiting_state
                .sample(is_waiting_first_chunk, now, reduced_motion);
        let waiting_active = self
            .waiting_state
            .needs_animation_frame(is_waiting_first_chunk, reduced_motion);

        // Action bar fade-in (200ms) after a run finishes.
        let mut action_fade_active = false;
        self.action_bar_reveal.retain(|_, started| {
            let elapsed = now.saturating_duration_since(*started).as_secs_f32();
            if !reduced_motion && elapsed < 0.20 {
                action_fade_active = true;
                true
            } else {
                false
            }
        });

        if any_text_advanced && self.stick_to_bottom && !self.scroll_glide.is_moving() {
            self.scroll.scroll_to_bottom();
        }

        if any_pacer_active || waiting_active || action_fade_active || (has_any_streaming && !reduced_motion) {
            self.last_stream_frame = Some(now);
            window.request_animation_frame();
        } else {
            self.last_stream_frame = None;
        }
    }

    pub(super) fn run_has_active_pacers(&self, run_start: usize, run_end: usize) -> bool {
        self.stream_pacers.iter().any(|(key, pacer)| {
            if pacer.is_settled() {
                return false;
            }
            let msg_idx = match *key {
                StreamPartKey::Text(m, _)
                | StreamPartKey::Thinking(m, _)
                | StreamPartKey::ToolArgs(m, _)
                | StreamPartKey::ToolOutput(m, _) => m,
            };
            msg_idx >= run_start && msg_idx < run_end && pacer.is_draining()
        })
    }

    pub(super) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.overlay_open {
            return;
        }
        self.overlay_open = false;
        // Return to the composer or document that had focus before the modal opened.
        if let Some((_, previous_focus)) = &mut self.overlay {
            if let Some(previous_focus) = previous_focus.take() {
                window.focus(&previous_focus, cx);
            } else {
                window.blur(cx);
            }
        }
        cx.notify();
    }

    pub(super) fn dismiss_quote(&mut self, cx: &mut Context<Self>) {
        self.quote_drag = None;
        if self.quote_popover.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn insert_answer_quote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.quote_popover.take() else { return };
        if pending.scroll_offset == self.scroll.offset() {
            self.insert_quote(pending.quote, window, cx);
            TextSelection::clear(window, cx);
        }
        self.quote_drag = None;
        cx.notify();
    }

    pub(super) fn insert_quote(&mut self, quote: SelectionQuote, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            // The input owns the selection even while the source pane has focus.
            input.replace_with_token(quote.token(), window, cx)
                .expect("valid quote token in the AI composer");
            input.focus(window, cx);
        });
    }

    pub(super) fn render_quote_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.quote_popover.as_ref()?;
        let bounds = self.quote_bounds.get();
        let width = px(320.).min((bounds.size.width - px(8.)).max(px(0.)));
        let x = pending.position.x.min(bounds.right() - width - px(4.)).max(bounds.left() + px(4.));
        let above = pending.position.y - bounds.top() > px(188.);
        let y = if above { pending.position.y - px(32.) } else { pending.end.y + px(24.) };
        let measured = self.question_bounds.clone();
        Some(deferred(anchored().position(point(x, y))
            .anchor(if above { Anchor::BottomLeft } else { Anchor::TopLeft })
            .snap_to_window_with_margin(SPACING.inline)
            .child(question_input(&self.question_input, cx, cx.listener(|pane, _, window, cx| pane.confirm_question(window, cx)))
                .folio_tooltip("ai-selection", format!("{}  Ctrl+L", crate::i18n::ai::QUOTE_SELECTION.get()))
                .w(width)
                .child(canvas(move |bounds, _, _| measured.set(bounds), |_, (), _, _| {}).absolute().inset_0())),
        ).with_priority(4).into_any_element())
    }

    pub(super) fn render_question_edit_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = self.editing_question.as_ref()?;
        if edit.placement != questions::QuestionEditPlacement::AnswerBadge {
            return None;
        }
        let q = self.questions.iter().find(|q| q.id == edit.id)?;
        let scroll_bounds = self.scroll.bounds();
        let end = self.answer_position(q, cx)? + scroll_bounds.origin + self.scroll.offset();
        if !scroll_bounds.contains(&end) {
            return None;
        }
        let bounds = self.quote_bounds.get();
        let width = px(320.).min((bounds.size.width - px(8.)).max(px(0.)));
        let x = end.x.min(bounds.right() - width - px(4.)).max(bounds.left() + px(4.));
        let above = end.y - bounds.top() > px(188.);
        let y = if above { end.y - px(32.) } else { end.y + px(4.) };
        let measured = self.question_bounds.clone();
        Some(
            deferred(
                anchored()
                    .position(point(x, y))
                    .anchor(if above { Anchor::BottomLeft } else { Anchor::TopLeft })
                    .snap_to_window_with_margin(SPACING.inline)
                    .child(
                        question_editor(
                            &self.question_input,
                            cx,
                            cx.listener(|pane, _, window, cx| pane.confirm_question(window, cx)),
                            cx.listener(|pane, _, window, cx| {
                                pane.cancel_editing_question(window, cx)
                            }),
                            cx.listener(|pane, _, window, cx| {
                                pane.remove_editing_question(window, cx)
                            }),
                        )
                        .w(width)
                        .child(
                            canvas(move |bounds, _, _| measured.set(bounds), |_, (), _, _| {})
                                .absolute()
                                .inset_0(),
                        ),
                    ),
            )
            .with_priority(4)
            .into_any_element(),
        )
    }

    pub(super) fn assistant_run_full_answer(&self, run_start: usize, run_end: usize) -> String {
        let session = self.session.borrow();
        let end = run_end.min(session.messages.len());
        let start = run_start.min(end);
        let mut pieces: Vec<&str> = Vec::new();
        for msg in &session.messages[start..end] {
            if let ChatMessage::Assistant { parts, .. } = msg {
                for part in parts {
                    if let AssistantPart::Text(t) = part
                        && !t.as_str().trim().is_empty()
                    {
                        pieces.push(t.as_str());
                    }
                }
            }
        }
        pieces.join("\n\n")
    }

    pub(super) fn export_assistant_run(
        &mut self,
        run_start: usize,
        run_end: usize,
        cx: &mut Context<Self>,
    ) {
        let markdown = self.assistant_run_full_answer(run_start, run_end);
        if !markdown.is_empty() {
            self.export_answer(&markdown, cx);
        }
    }

    pub(super) fn export_answer(&mut self, markdown: &str, cx: &mut Context<Self>) {
        // This view owns its project's cwd, so exports stay with the source conversation.
        let title: String = self.session.borrow().session_name.as_deref().unwrap_or(crate::i18n::ai::DEFAULT_NOTE_TITLE.get())
            .chars()
            .filter(|ch| !ch.is_control() && !r#"<>:"/\|?*"#.contains(*ch))
            .take(48)
            .collect();
        let title = title.trim_matches([' ', '.']);
        let title = if title.is_empty() { crate::i18n::ai::DEFAULT_NOTE_TITLE.get() } else { title };
        let filename = format!("{title}-{}.md", chrono::Local::now().format("%Y%m%d-%H%M%S-%3f"));
        let path = self.session.borrow().cwd.join(&filename);
        let result = std::fs::OpenOptions::new().write(true).create_new(true).open(&path)
            .and_then(|mut file| file.write_all(markdown.as_bytes()));
        match result {
            Ok(()) => {
                self.show_toast(crate::i18n::ai::export_note_ok(&filename), false, cx);
                cx.emit(AiPaneEvent::OpenFile(path));
            }
            Err(error) => self.show_toast(crate::i18n::ai::export_note_err(&error), true, cx),
        }
    }

    pub fn set_project_name(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        let name = name.filter(|s| !s.trim().is_empty());
        if self.project_name == name {
            return;
        }
        self.project_name = name;
        cx.notify();
    }

    pub fn refresh_locale(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.model_search_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::ai::MODEL_SEARCH_PLACEHOLDER.get(), window, cx);
        });
        self.ext_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::ai::EXT_INPUT_PLACEHOLDER.get(), window, cx);
        });
        self.ext_textarea.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::ai::EXT_TEXTAREA_PLACEHOLDER.get(), window, cx);
        });
    }

    pub fn sync_settings(&mut self, settings: &AppSettings, cx: &mut Context<Self>) {
        if self.settings.tool_execution_view != settings.tool_execution_view {
            self.toggled_task_processes.clear();
            if settings.tool_execution_view == ToolExecutionView::Detailed {
                self.collapsed_tool_groups.clear();
                self.expanded_approval_groups.clear();
            }
        }
        self.settings = settings.clone();
        cx.notify();
    }

    pub fn set_active_file(&mut self, file: Option<AttachedFile>, cx: &mut Context<Self>) {
        if self.active_file == file {
            return;
        }
        if file.is_none() {
            self.attach_active_file = false;
        }
        self.active_file = file;
        cx.notify();
    }

    pub fn attach_selection(
        &mut self,
        source: String,
        file: Option<AttachedFile>,
        page: Option<usize>,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            let mut source = file.as_ref().map_or(source, |file| {
                path_for_prompt(&self.session.borrow().cwd, &file.path)
            });
            if let Some(page) = page {
                source.push_str(&format!("#page={page}"));
            }
            self.insert_quote(SelectionQuote {
                source,
                text: trimmed.to_owned(),
            }, window, cx);
        }
        if let Some(f) = file {
            self.active_file = Some(f);
            self.attach_active_file = true;
        }
        self.open(window, cx);
    }

    pub(super) fn effective_attached_file(&self) -> Option<&AttachedFile> {
        self.active_file
            .as_ref()
            .filter(|_| self.attach_active_file)
    }

    pub(super) fn show_toast(&mut self, text: String, is_error: bool, cx: &mut Context<Self>) {
        self.toast = Some((text, is_error));
        self.toast_anim_gen = self.toast_anim_gen.wrapping_add(1);
        self.toast_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(3200))
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.toast = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    pub(super) fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        if self.toast.is_none() {
            return;
        }
        self.toast = None;
        self.toast_task = Task::ready(());
        cx.notify();
    }

    pub(super) fn dismiss_notice(&mut self, msg_idx: usize, cx: &mut Context<Self>) {
        self.error_dismiss_tasks.remove(&(0, msg_idx));
        if self.session.borrow_mut().dismiss_notice(msg_idx) {
            self.transcript_layout.borrow_mut().clear();
            self.mounted_item_slots.clear();
            cx.notify();
        }
    }

    pub(super) fn dismiss_assistant_error(&mut self, msg_idx: usize, cx: &mut Context<Self>) {
        self.error_dismiss_tasks.remove(&(1, msg_idx));
        if self.session.borrow_mut().dismiss_assistant_error(msg_idx) {
            self.transcript_layout.borrow_mut().clear();
            self.mounted_item_slots.clear();
            cx.notify();
        }
    }

    pub(super) fn dismiss_startup_error(&mut self, cx: &mut Context<Self>) {
        self.startup_error_task = Task::ready(());
        if self.session.borrow_mut().dismiss_startup_error() {
            self.header_height_px.set(0.0);
            cx.notify();
        }
    }

    pub(super) fn retry_connect(&mut self, cx: &mut Context<Self>) {
        let changes = {
            let mut session = self.session.borrow_mut();
            session.connect();
            session.take_changes()
        };
        if self.session.borrow().startup_error.is_none() {
            self.startup_error_task = Task::ready(());
            self.header_height_px.set(0.0);
        }
        self.apply_session_changes(changes, cx);
        cx.notify();
    }

    fn schedule_notice_auto_dismiss(&mut self, msg_idx: usize, cx: &mut Context<Self>) {
        let reset_gen = self.transcript_reset_gen;
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(6))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.transcript_reset_gen == reset_gen {
                    pane.dismiss_notice(msg_idx, cx);
                }
            });
        });
        self.error_dismiss_tasks.insert((0, msg_idx), task);
    }

    fn schedule_assistant_error_auto_dismiss(&mut self, msg_idx: usize, cx: &mut Context<Self>) {
        let reset_gen = self.transcript_reset_gen;
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(6))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.transcript_reset_gen == reset_gen {
                    pane.dismiss_assistant_error(msg_idx, cx);
                }
            });
        });
        self.error_dismiss_tasks.insert((1, msg_idx), task);
    }

    pub(super) fn schedule_startup_error_auto_dismiss(&mut self, cx: &mut Context<Self>) {
        self.startup_error_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(6))
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.dismiss_startup_error(cx);
            });
        });
    }

    pub(super) fn respond_confirm(
        &mut self,
        id: &str,
        confirmed: bool,
        auto_allow_shell: bool,
        cx: &mut Context<Self>,
    ) {
        self.session.borrow_mut().respond_confirm(id, confirmed, auto_allow_shell);
        cx.notify();
    }

    pub(super) fn respond_select(&mut self, option: String, cx: &mut Context<Self>) {
        self.session.borrow_mut().respond_extension(Some(&option));
        cx.notify();
    }

    pub(super) fn submit_pending_ext_text(&mut self, multiline: bool, cx: &mut Context<Self>) {
        let value = if multiline {
            self.ext_textarea.read(cx).value().to_string()
        } else {
            self.ext_input.read(cx).value().to_string()
        };
        self.session.borrow_mut().respond_extension(Some(&value));
        cx.notify();
    }

    pub(super) fn cancel_pending_ext(&mut self, cx: &mut Context<Self>) {
        self.session.borrow_mut().respond_extension(None);
        cx.notify();
    }

    pub(super) fn slash_span_and_query(&self, cx: &App) -> Option<(Range<usize>, String)> {
        let state = self.input.read(cx);
        let content = state.content();
        let text = content.text().as_ref();
        if self.dismissed_slash_text.as_deref() == Some(text) {
            return None;
        }
        let cursor = state.selected_range().start.min(text.len());
        if !text.is_char_boundary(cursor) {
            return None;
        }
        if content
            .tokens()
            .iter()
            .any(|sp| sp.range().start < cursor && cursor < sp.range().end)
        {
            return None;
        }
        let min_start = content
            .tokens()
            .iter()
            .filter(|sp| sp.range().end <= cursor)
            .map(|sp| sp.range().end)
            .max()
            .unwrap_or(0);
        let slice = text.get(min_start..cursor)?;
        let word_rel_start = slice
            .char_indices()
            .rfind(|(_, ch)| ch.is_whitespace())
            .map(|(idx, ch)| idx + ch.len_utf8())
            .unwrap_or(0);
        let word_start = min_start + word_rel_start;
        let word = text.get(word_start..cursor)?;
        let query = word.strip_prefix('/')?;
        if query.contains(char::is_whitespace) {
            return None;
        }
        Some((word_start..cursor, query.to_ascii_lowercase()))
    }

    pub(super) fn slash_query(&self, cx: &App) -> Option<String> {
        self.slash_span_and_query(cx).map(|(_, q)| q)
    }

    pub(super) fn current_slash_items(&self, cx: &App) -> Vec<SlashItem> {
        self.slash_query(cx)
            .as_deref()
            .map(|q| self.filtered_slash_items(q))
            .unwrap_or_default()
    }

    pub(super) fn slash_items(&self) -> Vec<SlashItem> {
        let pct_label = self.session.borrow().context_usage
            .as_ref()
            .and_then(|cu| cu.percent)
            .map(|pct| format!("{pct}%"))
            .unwrap_or_default();

        let mut items = Vec::new();
        if let Some(file) = &self.active_file {
            if self.attach_active_file {
                items.push(SlashItem {
                    id: "detach-active-context".into(),
                    title: crate::i18n::ai::DETACH_CURRENT_CTX_TITLE.get().into(),
                    subtitle: format!("@{}", file.display),
                    icon: IconName::FileText,
                    action: SlashAction::ToggleActiveContext,
                });
            } else {
                items.push(SlashItem {
                    id: "attach-active-context".into(),
                    title: crate::i18n::ai::ATTACH_CURRENT_CTX_TITLE.get().into(),
                    subtitle: format!("@{}", file.display),
                    icon: IconName::FileText,
                    action: SlashAction::ToggleActiveContext,
                });
            }
        }
        items.push(SlashItem {
            id: "compact".into(),
            title: crate::i18n::ai::COMPACT_TITLE.get().into(),
            subtitle: pct_label,
            icon: IconName::CircleDot,
            action: SlashAction::Compact,
        });

        for cmd in &self.session.borrow().commands {
            if cmd.source != "skill" {
                continue;
            }
            let display_name = cmd
                .name
                .strip_prefix("skill:")
                .unwrap_or(&cmd.name)
                .to_owned();
            items.push(SlashItem {
                id: cmd.name.clone(),
                title: display_name,
                subtitle: cmd.description.clone(),
                icon: IconName::Sparkles,
                action: SlashAction::MountSkill(cmd.name.clone()),
            });
        }
        items
    }

    pub(super) fn filtered_slash_items(&self, query: &str) -> Vec<SlashItem> {
        self.slash_items()
            .into_iter()
            .filter(|item| {
                query.is_empty()
                    || item.id.to_ascii_lowercase().contains(query)
                    || item.title.to_ascii_lowercase().contains(query)
                    || item.subtitle.to_ascii_lowercase().contains(query)
            })
            .collect()
    }

    pub(super) fn execute_slash_item(
        &mut self,
        item: SlashItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismissed_slash_text = None;
        self.slash_index = 0;
        self.slash_was_open = false;
        let slash_range = self.slash_span_and_query(cx).map(|(r, _)| r);
        let clear_slash_span = |pane: &Self, window: &mut Window, cx: &mut Context<Self>| {
            pane.input.update(cx, |input, cx| {
                if let Some(range) = slash_range.clone() {
                    replace_utf8_range(input, range, "", window, cx);
                } else {
                    input.set_value(String::new(), window, cx);
                }
                input.focus(window, cx);
            });
        };

        match item.action {
            SlashAction::ToggleActiveContext => {
                self.attach_active_file = !self.attach_active_file;
                clear_slash_span(self, window, cx);
            }
            SlashAction::Compact => {
                clear_slash_span(self, window, cx);
                self.compact_context(cx);
            }
            SlashAction::MountSkill(skill) => {
                let short = skill.strip_prefix("skill:").unwrap_or(&skill).to_owned();
                let token_id = format!("skill:{short}");
                let token_text = format!("/skill:{short}");
                let token = InlineToken::new(token_id, token_text).with_label(short);
                self.input.update(cx, |input, cx| {
                    let range = slash_range.unwrap_or_else(|| input.selected_range());
                    if input
                        .replace_range_with_token(range, token, window, cx)
                        .is_ok()
                    {
                        input.insert(" ", window, cx);
                    }
                    input.focus(window, cx);
                });
            }
        }
        cx.notify();
    }

    pub(super) fn insert_path_tokens(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        self.input.update(cx, |input, cx| {
            for path in paths {
                let rel = path_for_prompt(&self.session.borrow().cwd, path);
                if rel.trim().is_empty() {
                    continue;
                }
                let is_dir = path.is_dir();
                let base_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| rel.clone());
                let label = if is_dir && !base_name.ends_with('/') {
                    format!("{base_name}/")
                } else {
                    base_name
                };
                let prefix = if is_dir { "dir" } else { "file" };
                let token = InlineToken::new(format!("{prefix}:{rel}"), format!("@{rel}"))
                    .with_label(label);
                let sel = input.selected_range();
                if input
                    .replace_range_with_token(sel, token, window, cx)
                    .is_ok()
                {
                    input.insert(" ", window, cx);
                }
            }
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_directory(&self.session.borrow().cwd)
            .set_title(crate::i18n::ai::DIALOG_PICK_ATTACHMENT.get());
        cx.spawn_in(window, async move |this, cx| {
            let Some(files) = dialog.pick_files().await else {
                return;
            };
            let paths: Vec<PathBuf> = files.into_iter().map(|f| f.path().to_path_buf()).collect();
            let _ = this.update_in(cx, |pane, window, cx| {
                pane.insert_path_tokens(&paths, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn handle_paste(
        &mut self,
        item: &gpui::ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut handled = false;
        let mut attach_paths: Vec<PathBuf> = Vec::new();
        let mut added_images = false;
        let mut had_error: Option<String> = None;

        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(img) => {
                    let id = self.next_image_id;
                    self.next_image_id += 1;
                    match clipboard_image_to_pasted(id, img) {
                        Ok(pasted) => {
                            self.pasted_images.push(pasted);
                            added_images = true;
                            handled = true;
                        }
                        Err(err) => {
                            had_error = Some(err);
                            handled = true;
                        }
                    }
                }
                ClipboardEntry::ExternalPaths(ext) => {
                    for p in ext.paths() {
                        if is_image_file_path(p) {
                            let id = self.next_image_id;
                            self.next_image_id += 1;
                            match file_path_to_pasted_image(id, p) {
                                Ok(pasted) => {
                                    self.pasted_images.push(pasted);
                                    added_images = true;
                                }
                                Err(err) => {
                                    had_error = Some(err);
                                }
                            }
                        } else {
                            attach_paths.push(p.clone());
                        }
                    }
                    handled = true;
                }
                ClipboardEntry::String(_) => {}
            }
        }

        if !attach_paths.is_empty() {
            self.insert_path_tokens(&attach_paths, window, cx);
        }
        if let Some(err) = had_error {
            self.show_toast(err, true, cx);
        } else if added_images {
            cx.notify();
        }
        handled
    }

    pub(super) fn toggle_favorite_model(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.favorite_models.remove(key) {
            self.favorite_models.insert(key.to_owned());
        }
        save_favorite_models(&self.favorite_models);
        cx.notify();
    }

    pub(super) fn replace_prompt(&mut self, content: InputContent, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_display = composer::PromptDisplay::Auto;
        self.input.update(cx, |input, cx| {
            if self.prompt_display.should_fold(content.text()) {
                self.prompt_display = composer::PromptDisplay::Folded(content);
                input.set_value("", window, cx);
            } else {
                input.set_value(content, window, cx);
            }
        });
    }

    pub(super) fn send_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let session = self.session.borrow();
        if session.is_streaming || session.is_rewinding {
            return;
        }
        drop(session);
        let content = self.prompt_display.content(self.input.read(cx).content());
        let raw_text = content.text().as_ref();
        let trimmed = raw_text.trim();
        if trimmed.is_empty() && self.pasted_images.is_empty() && self.questions.is_empty() {
            return;
        }

        if trimmed == "/compact" && self.pasted_images.is_empty() && self.questions.is_empty() {
            self.prompt_display = composer::PromptDisplay::Auto;
            self.input.update(cx, |i, cx| i.set_value(String::new(), window, cx));
            self.compact_context(cx);
            return;
        }

        let (wire_body, skills) = encode_prompt_body(&content);
        let body = decode_prompt_body(&wire_body);

        let attached = self.effective_attached_file().cloned();
        // Keep all draft attachments until the host accepts the request.
        let rpc_images: Vec<RpcImage> = self.pasted_images
            .iter()
            .map(|p| RpcImage {
                data: p.data_b64.clone(),
                mime_type: p.mime_type.clone(),
            })
            .collect();
        let msg_images: Vec<Arc<gpui::Image>> = self.pasted_images.iter().map(|p| p.image.clone()).collect();

        let mut payload = String::new();
        if let Some(first_skill) = skills.first() {
            // `pi` splits `/skill:<name> <args>` on the first ASCII space.
            payload.push('/');
            payload.push_str(first_skill);
            payload.push_str(" \n");
        }
        if let Some(file) = &attached
            && !wire_body.starts_with('/')
        {
            let rel = path_for_prompt(&self.session.borrow().cwd, &file.path);
            payload.push('@');
            payload.push_str(&rel);
            payload.push_str("\n\n");
        }
        let mut sent_questions = self.questions.as_ref().clone();
        for question in &mut sent_questions {
            if let QuestionSource::Markdown { path, .. }
                | QuestionSource::Pdf { path, .. }
                | QuestionSource::Source { path, .. } = &mut question.source
            {
                *path = path_for_prompt(&self.session.borrow().cwd, path).into();
            }
            question.rects.clear();
            question.answer_position = None;
        }
        questions::append_questions(&mut payload, &sent_questions);
        let prompt_prefix = payload.clone();
        payload.push_str(&wire_body);

        let title = if body.text().is_empty() && !self.questions.is_empty() {
            self.questions[0].annotation.clone()
        } else {
            body.text().replace('\u{2063}', "")
        };
        let message = ChatMessage::User {
            entry_id: None,
            body: UserMessageBody::new(body, sent_questions),
            prompt_prefix,
            timestamp_ms: Some(chrono::Utc::now().timestamp_millis()),
            attached_file: attached.map(|f| f.display),
            mounted_skills: skills,
            quotes: Vec::new(),
            images: msg_images,
        };
        let result = self.session.borrow_mut().submit_prompt(&payload, &rpc_images, &title, message);
        match result {
            Ok(true) => {}
            Ok(false) => {
                cx.notify();
                return;
            }
            Err(err) => {
                self.show_toast(crate::i18n::ai::send_failed(&err), true, cx);
                return;
            }
        }
        // A successful write to the host pipe is not yet a durable Pi message.
        self.submitted_draft = composer::SubmittedDraft::Pending(content, std::mem::take(&mut self.pasted_images));
        self.submitted_questions = Rc::unwrap_or_clone(std::mem::take(&mut self.questions));
        self.question_overflow = None;
        cx.emit(AiPaneEvent::QuestionsChanged);
        self.editing_question = None;
        self.prompt_display = composer::PromptDisplay::Auto;
        self.quote_popover = None;
        self.input.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
        });
        self.stick_to_bottom = true;
        self.scroll_to_bottom();
        cx.notify();
    }

    pub(super) fn abort(&mut self, cx: &mut Context<Self>) {
        if let Some(client) = &self.session.borrow().client {
            let _ = client.abort();
        }
        cx.notify();
    }

    pub(super) fn compact_context(&mut self, cx: &mut Context<Self>) {
        self.session.borrow_mut().compact();
        cx.notify();
    }

    pub(super) fn scroll_to_bottom(&self) {
        if self.stick_to_bottom && !self.scroll_glide.is_moving() {
            self.scroll.scroll_to_bottom();
        }
    }

    pub(super) fn cancel_scroll_glide(&mut self) {
        self.scroll_glide.cancel();
        self.scroll_glide_target = None;
    }

    pub(super) fn transcript_header_offset(&self) -> f32 {
        let pad_top = f32::from(SPACING.inset_surface);
        let has_err = self.session.borrow().startup_error.is_some();
        if has_err {
            let err_h = self.header_height_px.get().max(48.0);
            pad_top + err_h + f32::from(SPACING.group_tight)
        } else {
            pad_top
        }
    }

    /// Screen-relative `(top, bottom)` Y coordinates for logical transcript item `item`.
    /// Uses exact GPUI `bounds_for_item` when mounted and falls back to `TranscriptHeightIndex`
    /// when off-screen so the minimap stays accurate across virtualized conversations.
    pub(super) fn turn_bounds_y(&self, item: usize) -> Option<(f32, f32)> {
        let scroll_y = f32::from(self.scroll.offset().y);
        if let Some(&child_slot) = self.mounted_item_slots.get(&item)
            && let Some(bounds) = self.scroll.bounds_for_item(child_slot)
        {
            let top = f32::from(bounds.top()) + scroll_y;
            let bottom = f32::from(bounds.bottom()) + scroll_y;
            return Some((top, bottom));
        }
        let layout = self.transcript_layout.borrow();
        let top_rel = layout.item_top(item)?;
        let height = layout.item_height(item)?;
        let view_top = f32::from(self.scroll.bounds().top());
        let header = self.transcript_header_offset();
        let top = view_top + header + top_rel + scroll_y;
        Some((top, top + height))
    }

    pub(super) fn turn_scroll_offset(&self, item: usize) -> Option<f32> {
        // Prefer exact GPUI pixel-snapped child bounds whenever the logical item is mounted.
        if let Some(&child_slot) = self.mounted_item_slots.get(&item)
            && let Some(bounds) = self.scroll.bounds_for_item(child_slot)
        {
            return Some(f32::from(self.scroll.bounds().top() + px(14.) - bounds.top()));
        }
        let top_rel = self.transcript_layout.borrow().item_top(item)?;
        let content_top = self.transcript_header_offset() + top_rel;
        Some(14.0 - content_top)
    }

    pub(super) fn smooth_scroll_to_item(&mut self, item: usize, cx: &mut Context<Self>) {
        self.stick_to_bottom = false;
        let max_y = f32::from(self.scroll.max_offset().y).max(0.0);
        let current_y = f32::from(self.scroll.offset().y);
        let Some(target_y) = self.turn_scroll_offset(item) else {
            self.cancel_scroll_glide();
            if let Some(&child_slot) = self.mounted_item_slots.get(&item) {
                self.scroll.scroll_to_top_of_item(child_slot);
            }
            cx.notify();
            return;
        };
        let target_y = target_y.clamp(-max_y, 0.0);
        if (target_y - current_y).abs() <= 0.5 {
            self.cancel_scroll_glide();
            cx.notify();
            return;
        }
        if cx.reduce_motion() {
            self.cancel_scroll_glide();
            let offset = self.scroll.offset();
            self.scroll.set_offset(point(offset.x, px(target_y)));
        } else {
            self.scroll_glide_target = Some(ScrollGlideTarget::Item(item));
            self.scroll_glide.to(
                current_y,
                target_y,
                std::time::Instant::now(),
                ScrollGlide::JUMP_DURATION,
            );
        }
        cx.notify();
    }

    pub(super) fn smooth_scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        let max_y = f32::from(self.scroll.max_offset().y).max(0.0);
        let current_y = f32::from(self.scroll.offset().y);
        let target_y = -max_y;
        if (target_y - current_y).abs() <= 0.5 || cx.reduce_motion() {
            self.cancel_scroll_glide();
            self.stick_to_bottom = true;
            self.scroll.scroll_to_bottom();
        } else {
            self.stick_to_bottom = false;
            self.scroll_glide_target = Some(ScrollGlideTarget::Bottom);
            self.scroll_glide.to(
                current_y,
                target_y,
                std::time::Instant::now(),
                ScrollGlide::JUMP_DURATION,
            );
        }
        cx.notify();
    }

    pub(super) fn step_scroll_glide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.scroll_glide.is_moving() {
            return;
        }
        let now = std::time::Instant::now();
        let offset = self.scroll.offset();
        let current_y = f32::from(offset.y);
        let max_y = f32::from(self.scroll.max_offset().y).max(0.0);
        if self.scroll_glide.sync_external(current_y) {
            self.scroll_glide_target = None;
            return;
        }
        let target = match self.scroll_glide_target {
            Some(ScrollGlideTarget::Item(item)) => self.turn_scroll_offset(item),
            Some(ScrollGlideTarget::Bottom) => Some(-max_y),
            None => None,
        };
        if let Some(target) = target {
            self.scroll_glide
                .to(current_y, target.clamp(-max_y, 0.0), now, ScrollGlide::JUMP_DURATION);
        }
        let animate = !cx.reduce_motion();
        let (next_y, moving) = self.scroll_glide.step(current_y, -max_y, 0.0, now, animate);
        if (next_y - current_y).abs() > 0.05 {
            self.scroll.set_offset(point(offset.x, px(next_y)));
        }
        if moving {
            let this = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        } else {
            let reached_bottom = self.scroll_glide_target == Some(ScrollGlideTarget::Bottom);
            self.scroll_glide_target = None;
            if reached_bottom {
                self.stick_to_bottom = true;
            }
        }
    }

}

fn replace_utf8_range(
    input: &mut TextareaState,
    range: Range<usize>,
    replacement: &str,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) {
    let text = input.value();
    let start = range.start.min(text.len());
    let end = range.end.min(text.len());
    if start > end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return;
    }
    let start_u16 = text[..start].encode_utf16().count();
    let end_u16 = start_u16 + text[start..end].encode_utf16().count();
    EntityInputHandler::replace_text_in_range(
        input,
        Some(start_u16..end_u16),
        replacement,
        window,
        cx,
    );
}
