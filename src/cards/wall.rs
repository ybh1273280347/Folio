//! Card Wall ("灵感集") independent browsing, quick capture, inline tag editing,
//! and lightweight tweet-grade WYSIWYG card editing view.

use super::model::{
    CARD_CHAR_LIMIT, CardColor, CardDocument, format_card_time, measure_card_length,
    push_topics_from_input,
};
use super::sticky::{
    StickyCardStyle, StickySurfaceMode, card_math_extensions, new_tweet_card_editor,
    paper_color_dot, render_sticky_body, sync_tweet_card_editor_style,
};
use crate::i18n::cards as copy;
use crate::math::MathRenderer;
use crate::model::AppSettings;
use crate::theme::color as rgb;
use crate::ui::{RADIUS, SPACING, SearchField, with_folio_tooltip};
use gpui_kit::{
    assets::IconName,
    base::{
        StyledExt,
        input::{InputEvent, InputState},
    },
    component::{Icon, input::Input},
    prelude::FluentBuilder,
    *,
};
use markdown_editor::{BlockEditor, BlockEditorEvent, BlockEditorState};
use std::collections::BTreeMap;

mod compose;
mod filters;
mod tiles;

fn wall_tip(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    child: impl IntoElement,
) -> impl IntoElement {
    with_folio_tooltip(id, "card-wall", text, child)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardSortOrder {
    #[default]
    NewestFirst,
    OldestFirst,
}

impl CardSortOrder {
    fn toggle(self) -> Self {
        match self {
            Self::NewestFirst => Self::OldestFirst,
            Self::OldestFirst => Self::NewestFirst,
        }
    }
}

#[derive(Clone, Debug)]
pub enum CardWallEvent {
    CreateCard {
        body: String,
        color: CardColor,
        topics: Vec<String>,
    },
    SaveCard(crate::cards::CardEdit),
    UpdateTopics {
        revision: String,
        rel_path: String,
        topics: Vec<String>,
    },
    ChangeColor {
        rel_path: String,
        color: CardColor,
    },
    OpenSource {
        rel_path: String,
    },
    ConvertToMarkdown {
        rel_path: String,
    },
    DeleteCard {
        rel_path: String,
    },
    OpenLink {
        source_rel_path: String,
        url: String,
    },
    Close,
}

struct InlineEditSession {
    revision: String,
    rel_path: String,
    color: CardColor,
    topics: Vec<String>,
    original_body: String,
    original_color: CardColor,
    original_topics: Vec<String>,
}

pub struct CardWallPane {
    focus: FocusHandle,
    math: Entity<MathRenderer>,
    cards: Vec<CardDocument>,
    sort_order: CardSortOrder,
    search_open: bool,
    filter_open: bool,
    search_input: Entity<InputState>,
    selected_topic: Option<String>,
    selected_color: Option<CardColor>,
    composer_open: bool,
    composer_editor: Entity<BlockEditorState>,
    composer_color: CardColor,
    composer_topics: Vec<String>,
    composer_topic_input: Entity<InputState>,
    editing: Option<InlineEditSession>,
    edit_editor: Entity<BlockEditorState>,
    edit_topic_input: Entity<InputState>,
    /// Card currently showing inline quick topic editing in read-only mode (by `rel_path`).
    quick_topic_target: Option<String>,
    quick_topic_input: Entity<InputState>,
    use_handwritten_font: bool,
    markdown_font: String,
    last_dark: bool,
    has_workspace: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CardWallEvent> for CardWallPane {}

impl Focusable for CardWallPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CardWallPane {
    pub fn new(
        math: Entity<MathRenderer>,
        settings: &AppSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let palette = crate::theme::palette();
        let default_style = StickyCardStyle::resolve(
            CardColor::Wheat,
            palette,
            settings.card_use_handwritten_font,
            &settings.markdown_font,
            StickySurfaceMode::Wall,
        );

        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(copy::SEARCH_PLACEHOLDER.get())
        });
        let composer_editor = new_tweet_card_editor(&math, &default_style, palette, window, cx);
        let edit_editor = new_tweet_card_editor(&math, &default_style, palette, window, cx);
        let composer_topic_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(copy::TOPIC_INPUT_PLACEHOLDER.get())
        });
        let edit_topic_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(copy::TOPIC_INPUT_PLACEHOLDER.get())
        });
        let quick_topic_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(copy::TOPIC_INPUT_PLACEHOLDER.get())
        });

        let sub_search = cx.subscribe(&search_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_composer_editor = cx.subscribe_in(
            &composer_editor,
            window,
            |pane, _, event: &BlockEditorEvent, window, cx| match event {
                BlockEditorEvent::Changed { .. } => cx.notify(),
                BlockEditorEvent::SubmitRequested => pane.submit_composer(window, cx),
                _ => {}
            },
        );
        let sub_edit_editor = cx.subscribe_in(
            &edit_editor,
            window,
            |pane, _, event: &BlockEditorEvent, window, cx| match event {
                BlockEditorEvent::Changed { .. } => cx.notify(),
                BlockEditorEvent::SubmitRequested => pane.commit_editing(window, cx),
                _ => {}
            },
        );
        let sub_composer_topic = cx.subscribe_in(
            &composer_topic_input,
            window,
            |pane, input, event: &InputEvent, window, cx| {
                super::sticky::commit_topic_input(input, event, &mut pane.composer_topics, window, cx);
                cx.notify();
            },
        );
        let sub_edit_topic = cx.subscribe_in(
            &edit_topic_input,
            window,
            |pane, input, event: &InputEvent, window, cx| {
                if let Some(session) = pane.editing.as_mut() {
                    super::sticky::commit_topic_input(input, event, &mut session.topics, window, cx);
                    cx.notify();
                }
            },
        );
        let sub_quick_topic = cx.subscribe_in(
            &quick_topic_input,
            window,
            |pane, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let val = input.read(cx).value();
                    if val.contains([',', '，', ';', '；'])
                        || (val.ends_with(' ') && !val.trim().is_empty())
                    {
                        pane.commit_quick_topic_input(window, cx);
                    } else {
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    pane.commit_quick_topic_input(window, cx);
                }
                _ => {}
            },
        );

        Self {
            focus,
            math,
            cards: Vec::new(),
            sort_order: CardSortOrder::NewestFirst,
            search_open: false,
            filter_open: false,
            search_input,
            selected_topic: None,
            selected_color: None,
            composer_open: false,
            composer_editor,
            composer_color: CardColor::Wheat,
            composer_topics: Vec::new(),
            composer_topic_input,
            editing: None,
            edit_editor,
            edit_topic_input,
            quick_topic_target: None,
            quick_topic_input,
            use_handwritten_font: settings.card_use_handwritten_font,
            markdown_font: settings.markdown_font.clone(),
            last_dark: palette.is_dark(),
            has_workspace: false,
            _subscriptions: vec![
                sub_search,
                sub_composer_editor,
                sub_edit_editor,
                sub_composer_topic,
                sub_edit_topic,
                sub_quick_topic,
            ],
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    fn resolve_style(&self, color: CardColor) -> StickyCardStyle {
        StickyCardStyle::resolve(
            color,
            crate::theme::palette(),
            self.use_handwritten_font,
            &self.markdown_font,
            StickySurfaceMode::Wall,
        )
    }

    fn sync_editors_style(&self, cx: &mut App) {
        let palette = crate::theme::palette();
        let composer_style = self.resolve_style(self.composer_color);
        sync_tweet_card_editor_style(&self.composer_editor, &composer_style, palette, cx);
        if let Some(session) = &self.editing {
            let edit_style = self.resolve_style(session.color);
            sync_tweet_card_editor_style(&self.edit_editor, &edit_style, palette, cx);
        }
    }

    pub fn apply_settings(&mut self, settings: &AppSettings, cx: &mut Context<Self>) {
        self.use_handwritten_font = settings.card_use_handwritten_font;
        self.markdown_font = settings.markdown_font.clone();
        self.last_dark = crate::theme::palette().is_dark();
        self.sync_editors_style(cx);
        cx.notify();
    }

    pub fn refresh_locale(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(copy::SEARCH_PLACEHOLDER.get(), window, cx);
        });
        for input in [
            &self.composer_topic_input,
            &self.edit_topic_input,
            &self.quick_topic_input,
        ] {
            input.update(cx, |state, cx| {
                state.set_placeholder(copy::TOPIC_INPUT_PLACEHOLDER.get(), window, cx);
            });
        }
    }

    pub fn set_cards(
        &mut self,
        cards: Vec<CardDocument>,
        has_workspace: bool,
        cx: &mut Context<Self>,
    ) {
        self.has_workspace = has_workspace;
        self.cards = cards;
        if let Some(editing) = &self.editing {
            if !self.cards.iter().any(|c| c.rel_path == editing.rel_path) {
                self.editing = None;
            }
        }
        if let Some(target) = &self.quick_topic_target {
            if !self.cards.iter().any(|c| c.rel_path == *target) {
                self.quick_topic_target = None;
            }
        }
        if let Some(topic) = &self.selected_topic {
            let exists = self
                .cards
                .iter()
                .any(|c| c.topics.iter().any(|t| t.eq_ignore_ascii_case(topic)));
            if !exists {
                self.selected_topic = None;
            }
        }
        cx.notify();
    }

    pub fn open_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.quick_topic_target = None;
        self.composer_open = true;
        let palette = crate::theme::palette();
        let style = self.resolve_style(self.composer_color);
        sync_tweet_card_editor_style(&self.composer_editor, &style, palette, cx);
        let editor = self.composer_editor.clone();
        window.defer(cx, move |window, cx| {
            editor.update(cx, |state, cx| state.focus(window, cx));
        });
        cx.notify();
    }

    pub(crate) fn cancel_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer_open = false;
        self.composer_topics.clear();
        self.composer_editor.update(cx, |state, cx| {
            let _ = state.set_source("", cx);
        });
        self.composer_topic_input.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
        });
        cx.notify();
    }

    fn submit_composer(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let body = self.composer_editor.read(cx).source().trim().to_owned();
        if body.is_empty() {
            return;
        }
        let pending_topic = self.composer_topic_input.read(cx).value();
        push_topics_from_input(&mut self.composer_topics, &pending_topic);

        let color = self.composer_color;
        let topics = self.composer_topics.clone();
        cx.emit(CardWallEvent::CreateCard { body, color, topics });
        cx.notify();
    }

    fn start_editing(&mut self, card: &CardDocument, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .editing
            .as_ref()
            .is_some_and(|session| session.rel_path == card.rel_path)
        {
            return;
        }
        self.quick_topic_target = None;
        self.editing = Some(InlineEditSession {
            revision: card.revision.clone(),
            rel_path: card.rel_path.clone(),
            color: card.color,
            topics: card.topics.clone(),
            original_body: card.body.clone(),
            original_color: card.color,
            original_topics: card.topics.clone(),
        });
        let palette = crate::theme::palette();
        let style = self.resolve_style(card.color);
        sync_tweet_card_editor_style(&self.edit_editor, &style, palette, cx);

        let body = card.body.clone();
        self.edit_editor.update(cx, |state, cx| {
            let _ = state.set_source(&body, cx);
        });
        self.edit_topic_input.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
        });
        let edit_editor = self.edit_editor.clone();
        window.defer(cx, move |window, cx| {
            edit_editor.update(cx, |state, cx| state.focus(window, cx));
        });
        cx.notify();
    }

    pub(crate) fn cancel_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.edit_topic_input.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
        });
        cx.notify();
    }

    fn commit_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.editing.as_mut() else {
            return;
        };
        let pending_topic = self.edit_topic_input.read(cx).value();
        push_topics_from_input(&mut session.topics, &pending_topic);
        self.edit_topic_input.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
        });

        let body = self.edit_editor.read(cx).source().trim_end().to_owned();
        if body == session.original_body.trim_end()
            && session.color == session.original_color
            && session.topics == session.original_topics
        {
            self.cancel_editing(window, cx);
            return;
        }
        cx.emit(CardWallEvent::SaveCard(crate::cards::CardEdit {
            revision: session.revision.clone(),
            rel_path: session.rel_path.clone(),
            body,
            color: session.color,
            topics: session.topics.clone(),
        }));
        cx.notify();
    }

    fn open_quick_topic_edit(&mut self, rel_path: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_topic_target.as_deref() == Some(rel_path.as_str()) {
            self.quick_topic_target = None;
            cx.notify();
            return;
        }
        self.quick_topic_target = Some(rel_path);
        self.quick_topic_input.update(cx, |s, cx| {
            s.set_value(String::new(), window, cx);
        });
        let input = self.quick_topic_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |s, cx| s.focus(window, cx));
        });
        cx.notify();
    }

    fn commit_quick_topic_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rel_path) = self.quick_topic_target.clone() else {
            return;
        };
        let raw = self.quick_topic_input.read(cx).value();
        let Some(card) = self.cards.iter().find(|c| c.rel_path == rel_path) else {
            return;
        };
        let mut next_topics = card.topics.clone();
        if push_topics_from_input(&mut next_topics, &raw) {
            self.quick_topic_input.update(cx, |s, cx| {
                s.set_value(String::new(), window, cx);
            });
            cx.emit(CardWallEvent::UpdateTopics {
                revision: card.revision.clone(),
                rel_path,
                topics: next_topics,
            });
        }
        cx.notify();
    }

    fn quick_add_existing_topic(&mut self, rel_path: &str, topic: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.cards.iter().find(|c| c.rel_path == rel_path) else {
            return;
        };
        let mut next_topics = card.topics.clone();
        if push_topics_from_input(&mut next_topics, topic) {
            self.quick_topic_input.update(cx, |s, cx| {
                s.set_value(String::new(), window, cx);
            });
            cx.emit(CardWallEvent::UpdateTopics {
                revision: card.revision.clone(),
                rel_path: rel_path.to_owned(),
                topics: next_topics,
            });
        }
        cx.notify();
    }

    fn quick_remove_topic(&mut self, rel_path: &str, topic: &str, cx: &mut Context<Self>) {
        let Some(card) = self.cards.iter().find(|c| c.rel_path == rel_path) else {
            return;
        };
        let next_topics: Vec<String> = card
            .topics
            .iter()
            .filter(|t| !t.eq_ignore_ascii_case(topic))
            .cloned()
            .collect();
        cx.emit(CardWallEvent::UpdateTopics {
            revision: card.revision.clone(),
            rel_path: rel_path.to_owned(),
            topics: next_topics,
        });
        cx.notify();
    }

    fn all_topics(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
        for card in &self.cards {
            for topic in &card.topics {
                let key = topic.to_ascii_lowercase();
                counts
                    .entry(key)
                    .and_modify(|(_, count)| *count += 1)
                    .or_insert_with(|| (topic.clone(), 1));
            }
        }
        let mut list: Vec<(String, usize)> = counts.into_values().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        list
    }

    /// Suggest existing card topics not already on the card, filtered by the current input query.
    fn topic_suggestions(&self, existing: &[String], query: &str) -> Vec<String> {
        let q = query.trim().trim_start_matches('#').to_ascii_lowercase();
        self.all_topics()
            .into_iter()
            .map(|(topic, _)| topic)
            .filter(|topic| {
                !existing.iter().any(|e| e.eq_ignore_ascii_case(topic))
                    && (q.is_empty() || topic.to_ascii_lowercase().contains(&q))
            })
            .take(6)
            .collect()
    }

    fn filtered_cards(&self, cx: &App) -> Vec<CardDocument> {
        let query = self.search_input.read(cx).value().trim().to_ascii_lowercase();
        let mut items: Vec<CardDocument> = self
            .cards
            .iter()
            .filter(|card| {
                if let Some(color) = self.selected_color {
                    if card.color != color {
                        return false;
                    }
                }
                if let Some(topic) = &self.selected_topic {
                    if !card.topics.iter().any(|t| t.eq_ignore_ascii_case(topic)) {
                        return false;
                    }
                }
                if !query.is_empty() {
                    let body_match = card.body.to_ascii_lowercase().contains(&query);
                    let topic_match = card
                        .topics
                        .iter()
                        .any(|t| t.to_ascii_lowercase().contains(&query));
                    let path_match = card.rel_path.to_ascii_lowercase().contains(&query);
                    if !body_match && !topic_match && !path_match {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();

        items.sort_by(|a, b| match self.sort_order {
            CardSortOrder::NewestFirst => b
                .sort_timestamp
                .cmp(&a.sort_timestamp)
                .then_with(|| b.rel_path.cmp(&a.rel_path)),
            CardSortOrder::OldestFirst => a
                .sort_timestamp
                .cmp(&b.sort_timestamp)
                .then_with(|| a.rel_path.cmp(&b.rel_path)),
        });
        items
    }

    fn has_active_filters(&self, cx: &App) -> bool {
        !self.search_input.read(cx).value().trim().is_empty()
            || self.selected_topic.is_some()
            || self.selected_color.is_some()
    }

    fn column_count(&self, window: &Window) -> usize {
        let vw = f32::from(window.viewport_size().width);
        if vw >= 1280.0 {
            3
        } else if vw >= 820.0 {
            2
        } else {
            1
        }
    }

    fn estimate_card_height(card: &CardDocument) -> usize {
        let lines = card.body.lines().count().max(1);
        let wrapped_chars = card.metrics.visible_chars / 22;
        let media = card.metrics.images * 8 + card.metrics.block_math * 4;
        3 + lines.max(wrapped_chars) + media
    }

    fn render_new_thought_tile(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let hover_bg: Hsla = palette.paper_header().into();
        let hover_border: Hsla = palette.accent_alpha(0.45).into();
        let hover_text: Hsla = rgb(palette.text).into();
        div()
            .id("cards-new-thought-tile")
            .w_full()
            .min_h(px(92.))
            .px(px(18.))
            .py(px(20.))
            .rounded(px(10.))
            .border_1()
            .border_dashed()
            .border_color(rgb(palette.border))
            .cursor_pointer()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(SPACING.inline_tight)
            .text_color(rgb(palette.muted))
            .hover(move |s| {
                s.bg(hover_bg)
                    .border_color(hover_border)
                    .text_color(hover_text)
            })
            .on_click(cx.listener(|pane, _, window, cx| {
                pane.open_composer(window, cx);
            }))
            .child(Icon::new(IconName::Plus).size(px(16.)))
            .child(div().text_size(px(13.)).child(copy::NEW_CARD_TILE.get()))
            .into_any_element()
    }

    fn render_masonry(
        &self,
        items: &[CardDocument],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = crate::theme::palette();
        if !self.has_workspace {
            return div()
                .w_full()
                .py(px(72.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(SPACING.inline)
                .child(
                    Icon::new(IconName::StickyNotes)
                        .size(px(26.))
                        .text_color(rgb(palette.muted)),
                )
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(rgb(palette.muted))
                        .child(copy::err_no_workspace_for_cards()),
                )
                .into_any_element();
        }

        if items.is_empty() && !self.composer_open {
            let filtered = self.has_active_filters(cx);
            return div()
                .w_full()
                .py(px(56.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(SPACING.stack)
                .child(
                    Icon::new(IconName::StickyNotes)
                        .size(px(26.))
                        .text_color(rgb(palette.muted)),
                )
                .child(
                    div()
                        .text_size(px(15.))
                        .font_medium()
                        .text_color(rgb(palette.text))
                        .child(if filtered {
                            copy::EMPTY_FILTER_TITLE.get()
                        } else {
                            copy::EMPTY_TITLE.get()
                        }),
                )
                .when(!filtered, |col| {
                    col.child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(palette.muted))
                            .child(copy::EMPTY_HINT.get()),
                    )
                    .child(
                        div()
                            .w(px(280.))
                            .mt(SPACING.inline)
                            .child(self.render_new_thought_tile(cx)),
                    )
                })
                .into_any_element();
        }

        let col_count = self.column_count(window).max(1);
        let mut columns: Vec<Vec<(usize, &CardDocument)>> = vec![Vec::new(); col_count];
        let mut heights: Vec<usize> = vec![0; col_count];

        for (idx, card) in items.iter().enumerate() {
            let shortest = heights
                .iter()
                .enumerate()
                .min_by_key(|&(_, h)| *h)
                .map_or(0, |(i, _)| i);
            heights[shortest] += Self::estimate_card_height(card);
            columns[shortest].push((idx, card));
        }

        let add_tile_col = if self.has_workspace && !self.composer_open {
            heights
                .iter()
                .enumerate()
                .min_by_key(|&(_, h)| *h)
                .map(|(i, _)| i)
        } else {
            None
        };

        let mut grid = div()
            .w_full()
            .pt(SPACING.inset)
            .flex()
            .flex_row()
            .items_start()
            .gap(SPACING.inset);

        for (col_idx, col_items) in columns.into_iter().enumerate() {
            let mut col = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(SPACING.inset);
            for (item_idx, card) in col_items {
                col = col.child(self.render_card_tile(card, item_idx, cx));
            }
            if add_tile_col == Some(col_idx) {
                col = col.child(self.render_new_thought_tile(cx));
            }
            grid = grid.child(col);
        }

        grid.into_any_element()
    }
}

impl Render for CardWallPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = crate::theme::palette();
        if self.last_dark != palette.is_dark() {
            self.last_dark = palette.is_dark();
            self.sync_editors_style(cx);
        }
        let items = self.filtered_cards(cx);
        let total = self.cards.len();
        let shown = items.len();
        let header = self.render_header(shown, total, cx);
        let filters = self.render_search_and_filters(cx);
        let composer = self.render_composer(cx);
        let masonry = self.render_masonry(&items, window, cx);

        div()
            .id("card-wall-pane")
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(palette.background))
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .px(px(28.))
                    .py(px(24.))
                    .child(
                        div()
                            .w_full()
                            .max_w(px(1160.))
                            .flex()
                            .flex_col()
                            .child(header)
                            .when_some(filters, |col, el| col.child(el))
                            .when_some(composer, |col, el| col.child(el))
                            .child(masonry),
                    ),
            )
    }
}
