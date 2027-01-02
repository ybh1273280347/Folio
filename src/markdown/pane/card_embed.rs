use super::*;

impl MarkdownPane {
    pub fn with_card_resolver(self, resolver: crate::cards::CardContentResolver) -> Self {
        *self.card_resolver.write().expect("card resolver lock") = Some(resolver);
        self
    }

    pub(super) fn resolve_card_doc(
        &self,
        rel_path: &str,
        cx: &App,
    ) -> Option<crate::cards::CardDocument> {
        let resolver = self
            .card_resolver
            .read()
            .expect("card resolver lock")
            .clone()?;
        resolver(rel_path, cx)
    }

    /// Refresh embedded `.card.md` sticky note blocks when any card note changes.
    pub fn notify_card_embeds_changed(&mut self, cx: &mut Context<Self>) {
        self.wiki_menu_cache.get_mut().take();
        self.visual_editor.update(cx, |editor, cx| {
            editor.clear_projection_cache();
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn begin_card_embed_edit(
        &mut self,
        block_id: BlockId,
        doc: crate::cards::CardDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reading || self.source {
            return;
        }
        let palette = crate::theme::palette();
        let style = crate::cards::sticky::StickyCardStyle::resolve(
            doc.color,
            palette,
            self.settings.card_use_handwritten_font,
            &self.settings.markdown_font,
            crate::cards::sticky::StickySurfaceMode::MarkdownEmbed,
        );
        let editor = crate::cards::sticky::new_tweet_card_editor(
            &self.math,
            &style,
            palette,
            window,
            cx,
        );
        editor.update(cx, |ed, cx| {
            let _ = ed.set_source(&doc.body, cx);
        });
        let sub = cx.subscribe_in(&editor, window, |pane, _, ev: &BlockEditorEvent, window, cx| {
            match ev {
                BlockEditorEvent::SubmitRequested => pane.commit_card_embed_edit(true, window, cx),
                BlockEditorEvent::Changed { .. } => cx.notify(),
                _ => {}
            }
        });
        let topic_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::cards::TOPIC_INPUT_PLACEHOLDER.get())
        });
        let topic_sub = cx.subscribe_in(&topic_input, window, |pane, input, event: &InputEvent, window, cx| {
            if let Some(session) = pane.editing_card_embed.as_mut()
                && crate::cards::sticky::commit_topic_input(input, event, &mut session.topics, window, cx)
            {
                pane.visual_editor.update(cx, |ed, cx| {
                    ed.clear_projection_cache();
                    cx.notify();
                });
                let keep_focus = input.clone();
                window.defer(cx, move |window, cx| {
                    keep_focus.update(cx, |state, cx| state.focus(window, cx));
                });
            }
            cx.notify();
        });
        self.editing_card_embed = Some(CardEmbedEditSession {
            revision: doc.revision,
            block_id,
            rel_path: doc.rel_path,
            color: doc.color,
            timestamp: doc.sort_timestamp,
            topics: doc.topics,
            editor: editor.clone(),
            topic_input,
            _sub: sub,
            _topic_sub: topic_sub,
        });
        self.visual_editor.update(cx, |ed, cx| {
            let _ = ed.set_selection(BlockSelection::caret(BlockPosition::new(block_id, 0)), cx);
            ed.clear_projection_cache();
            cx.notify();
        });
        window.defer(cx, move |window, cx| {
            editor.update(cx, |ed, cx| ed.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn set_card_embed_edit_color(
        &mut self,
        color: crate::cards::CardColor,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.editing_card_embed.as_mut() else {
            return;
        };
        session.color = color;
        let palette = crate::theme::palette();
        let style = crate::cards::sticky::StickyCardStyle::resolve(
            color,
            palette,
            self.settings.card_use_handwritten_font,
            &self.settings.markdown_font,
            crate::cards::sticky::StickySurfaceMode::MarkdownEmbed,
        );
        crate::cards::sticky::sync_tweet_card_editor_style(&session.editor, &style, palette, cx);
        self.visual_editor.update(cx, |ed, cx| {
            ed.clear_projection_cache();
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn remove_card_embed_edit_topic(&mut self, topic: &str, cx: &mut Context<Self>) {
        let Some(session) = self.editing_card_embed.as_mut() else {
            return;
        };
        session.topics.retain(|t| !t.eq_ignore_ascii_case(topic));
        self.visual_editor.update(cx, |ed, cx| {
            ed.clear_projection_cache();
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn commit_card_embed_edit(
        &mut self,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.editing_card_embed.as_mut() else {
            return;
        };
        if save {
            let pending = session.topic_input.read(cx).value();
            crate::cards::push_topics_from_input(&mut session.topics, &pending);
            let body = session.editor.read(cx).model().source();
            cx.emit(MarkdownEvent::SaveCardNote(crate::cards::CardEdit {
                rel_path: session.rel_path.clone(),
                revision: session.revision.clone(),
                body,
                color: session.color,
                topics: session.topics.clone(),
            }));
            return;
        }
        self.editing_card_embed = None;
        self.visual_editor.update(cx, |ed, cx| {
            ed.clear_projection_cache();
            ed.focus(window, cx);
            cx.notify();
        });
        cx.notify();
    }

    /// Insert a freshly created `.card.md` embed at the caret and immediately enter in-place editing.
    ///
    /// Receives the pre-resolved `CardDocument` from `Workspace` so we never re-entrantly
    /// read `Workspace` while it is already being updated.
    pub fn insert_and_edit_card_embed(
        &mut self,
        card: crate::cards::CardDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.source || self.reading {
            return;
        }
        self.card_embed_only = false;
        let current_rel = self.current_rel_path().unwrap_or_default();
        let url = crate::markdown::links::format_relative_link_url(&current_rel, &card.rel_path, None);
        let alt = crate::cards::card_preview_title(
            &card.body,
            crate::i18n::cards::EMBED_BADGE.get(),
        );
        let markdown = format!("![{alt}]({url})");

        let mut inserted_block: Option<BlockId> = None;
        self.visual_editor.update(cx, |editor, cx| {
            let before_ids: std::collections::HashSet<BlockId> = editor
                .model()
                .document()
                .leaves()
                .map(|b| b.id())
                .collect();
            editor.replace_selected_markdown(&markdown, cx);
            inserted_block = editor
                .model()
                .document()
                .leaves()
                .find(|b| !before_ids.contains(&b.id()) && b.kind() == BlockKind::Image)
                .or_else(|| {
                    editor
                        .model()
                        .document()
                        .leaves()
                        .filter(|b| b.kind() == BlockKind::Image)
                        .last()
                })
                .map(|b| b.id());
        });

        if let Some(block_id) = inserted_block {
            self.begin_card_embed_edit(block_id, card, window, cx);
        } else {
            self.visual_editor.update(cx, |ed, cx| ed.focus(window, cx));
        }
        cx.notify();
    }
}
