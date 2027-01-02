use super::*;

impl CanvasPane {
    pub(super) fn begin_sticky_card_edit(
        &mut self,
        element_id: ElementId,
        rel_path: String,
        initial_card: Option<crate::cards::CardDocument>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_excerpt_preview(cx);
        let Some(doc) = initial_card.or_else(|| self.resolve_card_doc(&rel_path, cx)) else {
            cx.emit(CanvasEvent::Notice(crate::i18n::cards::READ_FAILED.get().into()));
            return;
        };
        let color = doc.color;
        let timestamp = doc.sort_timestamp;
        let topics = doc.topics;
        let initial_body = doc.body;
        let palette = active_palette();
        let style = crate::cards::sticky::StickyCardStyle::resolve(
            color,
            palette,
            self.card_use_handwritten,
            &self.markdown_font,
            crate::cards::sticky::StickySurfaceMode::CanvasNode,
        );
        let editor = crate::cards::sticky::new_tweet_card_editor(
            &self.math,
            &style,
            palette,
            window,
            cx,
        );
        editor.update(cx, |ed, cx| {
            let _ = ed.set_source(&initial_body, cx);
        });
        let sub = cx.subscribe_in(
            &editor,
            window,
            |pane, _, ev: &markdown_editor::BlockEditorEvent, window, cx| match ev {
                markdown_editor::BlockEditorEvent::SubmitRequested => {
                    pane.commit_sticky_card_edit(true, window, cx);
                }
                markdown_editor::BlockEditorEvent::Changed { .. } => cx.notify(),
                _ => {}
            },
        );
        let topic_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::cards::TOPIC_INPUT_PLACEHOLDER.get())
        });
        let topic_sub = cx.subscribe_in(&topic_input, window, |pane, input, event: &InputEvent, window, cx| {
            if let Some(session) = pane.sticky_card_editor.as_mut()
                && crate::cards::sticky::commit_topic_input(input, event, &mut session.topics, window, cx)
            {
                let keep_focus = input.clone();
                window.defer(cx, move |window, cx| {
                    keep_focus.update(cx, |state, cx| state.focus(window, cx));
                });
            }
            cx.notify();
        });
        self.sticky_card_editor = Some(StickyCardEditSession {
            revision: doc.revision,
            element_id,
            rel_path: doc.rel_path,
            color,
            timestamp,
            topics,
            editor: editor.clone(),
            topic_input,
            _sub: sub,
            _topic_sub: topic_sub,
        });
        window.defer(cx, move |window, cx| {
            editor.update(cx, |ed, cx| ed.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn set_sticky_card_edit_color(
        &mut self,
        color: crate::cards::CardColor,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.sticky_card_editor.as_mut() else {
            return;
        };
        session.color = color;
        let palette = active_palette();
        let style = crate::cards::sticky::StickyCardStyle::resolve(
            color,
            palette,
            self.card_use_handwritten,
            &self.markdown_font,
            crate::cards::sticky::StickySurfaceMode::CanvasNode,
        );
        crate::cards::sticky::sync_tweet_card_editor_style(&session.editor, &style, palette, cx);
        cx.notify();
    }

    pub(super) fn remove_sticky_card_edit_topic(&mut self, topic: &str, cx: &mut Context<Self>) {
        let Some(session) = self.sticky_card_editor.as_mut() else {
            return;
        };
        session.topics.retain(|t| !t.eq_ignore_ascii_case(topic));
        cx.notify();
    }

    pub(crate) fn commit_sticky_card_edit(
        &mut self,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.sticky_card_editor.as_mut() else {
            return;
        };
        if save {
            let pending = session.topic_input.read(cx).value();
            crate::cards::push_topics_from_input(&mut session.topics, &pending);
            let body = session.editor.read(cx).model().source();
            cx.emit(CanvasEvent::SaveCardNote(crate::cards::CardEdit {
                rel_path: session.rel_path.clone(),
                revision: session.revision.clone(),
                body,
                color: session.color,
                topics: session.topics.clone(),
            }));
            return;
        }
        self.sticky_card_editor = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }
}
