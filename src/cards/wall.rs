//! Card Wall ("灵感集") independent browsing, quick capture, inline tag editing,
//! and lightweight tweet-grade WYSIWYG card editing view.

use super::model::{
    CARD_CHAR_LIMIT, CardColor, CardDocument, format_card_time, measure_card_length,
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
    SaveCard {
        rel_path: String,
        body: String,
        color: CardColor,
        topics: Vec<String>,
    },
    UpdateTopics {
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
    rel_path: String,
    color: CardColor,
    topics: Vec<String>,
    original_body: String,
    original_color: CardColor,
    original_topics: Vec<String>,
}

/// Parse one or more comma-separated topic tokens and append non-duplicate entries.
fn push_topics_from_input(topics: &mut Vec<String>, raw: &str) -> bool {
    let mut added = false;
    for part in raw.split([',', '，', ';', '；']) {
        let cleaned = part.trim().trim_start_matches('#').trim();
        if cleaned.is_empty() {
            continue;
        }
        if !topics.iter().any(|t| t.eq_ignore_ascii_case(cleaned)) {
            topics.push(cleaned.to_owned());
            added = true;
        }
    }
    added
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
            |pane, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let val = input.read(cx).value();
                    if val.contains([',', '，']) {
                        push_topics_from_input(&mut pane.composer_topics, &val);
                        input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let val = input.read(cx).value();
                    if push_topics_from_input(&mut pane.composer_topics, &val) {
                        input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                        cx.notify();
                    }
                }
                _ => {}
            },
        );
        let sub_edit_topic = cx.subscribe_in(
            &edit_topic_input,
            window,
            |pane, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let val = input.read(cx).value();
                    if val.contains([',', '，']) {
                        if let Some(session) = pane.editing.as_mut() {
                            push_topics_from_input(&mut session.topics, &val);
                        }
                        input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let val = input.read(cx).value();
                    let changed = pane
                        .editing
                        .as_mut()
                        .is_some_and(|session| push_topics_from_input(&mut session.topics, &val));
                    if changed {
                        input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
                        cx.notify();
                    }
                }
                _ => {}
            },
        );
        let sub_quick_topic = cx.subscribe_in(
            &quick_topic_input,
            window,
            |pane, input, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let val = input.read(cx).value();
                    if val.contains([',', '，']) {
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

    fn cancel_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn submit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.composer_editor.read(cx).source().trim().to_owned();
        if body.is_empty() {
            return;
        }
        let pending_topic = self.composer_topic_input.read(cx).value();
        push_topics_from_input(&mut self.composer_topics, &pending_topic);

        let color = self.composer_color;
        let topics = std::mem::take(&mut self.composer_topics);
        self.composer_editor.update(cx, |state, cx| {
            let _ = state.set_source("", cx);
        });
        self.composer_topic_input.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
        });
        self.composer_open = false;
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

    fn cancel_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.edit_topic_input.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
        });
        cx.notify();
    }

    fn commit_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut session) = self.editing.take() else {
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
            cx.notify();
            return;
        }
        cx.emit(CardWallEvent::SaveCard {
            rel_path: session.rel_path,
            body,
            color: session.color,
            topics: session.topics,
        });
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

    /// Reusable borderless inline topic editor row (chips with `×`, inline `+ Topic…` input,
    /// and clickable suggestions from existing card topics).
    #[allow(clippy::too_many_arguments)]
    fn render_topic_editor_row(
        &self,
        id_prefix: &str,
        topics: &[String],
        input: &Entity<InputState>,
        style: &StickyCardStyle,
        on_remove: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + Clone + 'static,
        on_pick_suggestion: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>)
            + Clone
            + 'static,
        trailing: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chip_bg: Hsla = if style.is_dark {
            gpui_kit::rgba(0xffffff12).into()
        } else {
            gpui_kit::rgba(0x0000000b).into()
        };
        let chip_hover: Hsla = if style.is_dark {
            gpui_kit::rgba(0xffffff1e).into()
        } else {
            gpui_kit::rgba(0x00000014).into()
        };
        let query = input.read(cx).value();
        let suggestions = self.topic_suggestions(topics, &query);

        let mut row = div()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(6.))
            .gap_y(px(5.));

        for (idx, topic) in topics.iter().enumerate() {
            let topic_remove = topic.clone();
            let remove_cb = on_remove.clone();
            let muted = style.muted();
            let text_col = style.text();
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id_prefix}-chip-{idx}")))
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(RADIUS.chip)
                    .bg(chip_bg)
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(11.5))
                    .text_color(text_col)
                    .child(format!("#{topic}"))
                    .child(
                        div()
                            .id(SharedString::from(format!("{id_prefix}-rm-{idx}")))
                            .cursor_pointer()
                            .text_color(muted)
                            .hover(move |s| s.text_color(text_col))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                cx.stop_propagation();
                                remove_cb(pane, topic_remove.clone(), window, cx);
                            }))
                            .child(Icon::new(IconName::Close).size(px(10.))),
                    ),
            );
        }

        row = row.child(
            div()
                .w(px(92.))
                .min_w(px(72.))
                .text_size(px(11.5))
                .text_color(style.text())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(input)
                        .appearance(false)
                        .bordered(false)
                        .px_0()
                        .py_0()
                        .h(px(20.)),
                ),
        );

        if let Some(trailing_el) = trailing {
            row = row.child(trailing_el);
        }

        let suggestion_row = (!suggestions.is_empty()).then(|| {
            let mut srow = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.));
            for (sidx, sug) in suggestions.iter().enumerate() {
                let sug_pick = sug.clone();
                let pick_cb = on_pick_suggestion.clone();
                let muted = style.muted();
                let text_col = style.text();
                srow = srow.child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-sug-{sidx}")))
                        .px(px(6.))
                        .py(px(1.5))
                        .rounded(RADIUS.chip)
                        .border_1()
                        .border_color(style.border())
                        .text_size(px(11.))
                        .text_color(muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(chip_hover).text_color(text_col))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |pane, _, window, cx| {
                            cx.stop_propagation();
                            pick_cb(pane, sug_pick.clone(), window, cx);
                        }))
                        .child(format!("+{sug}")),
                );
            }
            srow
        });

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(row)
            .when_some(suggestion_row, |col, srow| col.child(srow))
            .into_any_element()
    }

    fn render_header(&self, shown: usize, total: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let filtered = self.has_active_filters(cx);
        let filter_active = self.selected_topic.is_some() || self.selected_color.is_some();
        let sort_icon = match self.sort_order {
            CardSortOrder::NewestFirst => IconName::ArrowDown,
            CardSortOrder::OldestFirst => IconName::ArrowUp,
        };
        let sort_tip = match self.sort_order {
            CardSortOrder::NewestFirst => copy::SORT_NEWEST_TOOLTIP.get(),
            CardSortOrder::OldestFirst => copy::SORT_OLDEST_TOOLTIP.get(),
        };

        let icon_btn = |id: &'static str, icon: IconName, active: bool, tip: &'static str| {
            let fg: Hsla = if active {
                rgb(palette.accent).into()
            } else {
                rgb(palette.muted).into()
            };
            let bg: Hsla = if active {
                palette.accent_alpha(0.12).into()
            } else {
                gpui_kit::rgba(0x00000000).into()
            };
            let hover_bg: Hsla = rgb(palette.hover).into();
            let hover_fg: Hsla = rgb(palette.text).into();
            div()
                .id(id)
                .size(px(28.))
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(bg)
                .text_color(fg)
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .child(Icon::new(icon).size(px(15.)))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                })
        };

        div()
            .w_full()
            .pb(SPACING.inset)
            .border_b_1()
            .border_color(palette.subtle_divider())
            .flex()
            .items_start()
            .justify_between()
            .gap(SPACING.inset)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                Icon::new(IconName::StickyNotes)
                                    .size(px(18.))
                                    .text_color(rgb(palette.text)),
                            )
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_semibold()
                                    .text_color(rgb(palette.text))
                                    .child(copy::WALL_TITLE.get()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(palette.muted))
                            .child(copy::card_count_label(shown, total, filtered)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline_tight)
                    .child(
                        icon_btn(
                            "cards-toggle-search",
                            IconName::Search,
                            self.search_open,
                            copy::SEARCH_TOOLTIP.get(),
                        )
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.search_open = !pane.search_open;
                            if pane.search_open {
                                let input = pane.search_input.clone();
                                window.defer(cx, move |window, cx| {
                                    input.update(cx, |s, cx| s.focus(window, cx));
                                });
                            } else {
                                pane.search_input.update(cx, |s, cx| {
                                    s.set_value(String::new(), window, cx);
                                });
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .relative()
                            .child(
                                icon_btn(
                                    "cards-toggle-filter",
                                    IconName::SlidersHorizontal,
                                    self.filter_open || filter_active,
                                    copy::FILTER_TOOLTIP.get(),
                                )
                                .on_click(cx.listener(|pane, _, _, cx| {
                                    pane.filter_open = !pane.filter_open;
                                    cx.notify();
                                })),
                            )
                            .when(filter_active, |wrap| {
                                wrap.child(
                                    div()
                                        .absolute()
                                        .top(px(3.))
                                        .right(px(3.))
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(rgb(palette.accent)),
                                )
                            }),
                    )
                    .child(
                        icon_btn("cards-toggle-sort", sort_icon, false, sort_tip).on_click(
                            cx.listener(|pane, _, _, cx| {
                                pane.sort_order = pane.sort_order.toggle();
                                cx.notify();
                            }),
                        ),
                    )
                    .when(self.has_workspace, |bar| {
                        bar.child(
                            icon_btn(
                                "cards-new-btn",
                                IconName::Plus,
                                self.composer_open,
                                copy::NEW_CARD_TOOLTIP.get(),
                            )
                            .on_click(cx.listener(|pane, _, window, cx| {
                                if pane.composer_open {
                                    pane.cancel_composer(window, cx);
                                } else {
                                    pane.open_composer(window, cx);
                                }
                            })),
                        )
                    })
                    .child(
                        icon_btn(
                            "cards-close-wall",
                            IconName::Close,
                            false,
                            copy::CLOSE_WALL_TOOLTIP.get(),
                        )
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.emit(CardWallEvent::Close);
                        })),
                    ),
            )
            .into_any_element()
    }

    fn render_search_and_filters(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let has_filters = self.has_active_filters(cx);
        if !self.search_open && !self.filter_open && !has_filters {
            return None;
        }
        let palette = crate::theme::palette();
        let is_dark = palette.is_dark();
        let topics = self.all_topics();

        Some(
            div()
                .w_full()
                .pt(SPACING.stack)
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .when(
                    self.search_open || !self.search_input.read(cx).value().is_empty(),
                    |col| {
                        col.child(
                            div().max_w(px(360.)).child(
                                SearchField::new("cards-wall-search", &self.search_input)
                                    .surface_bg(),
                            ),
                        )
                    },
                )
                .when(
                    self.filter_open || self.selected_topic.is_some() || self.selected_color.is_some(),
                    |col| {
                        let mut bar = div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(SPACING.inline);

                        let mut color_group = div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .pr(SPACING.inline)
                            .border_r_1()
                            .border_color(palette.subtle_divider());
                        for color in CardColor::ALL {
                            let active = self.selected_color == Some(color);
                            color_group = color_group.child(wall_tip(
                                SharedString::from(format!(
                                    "cards-filter-color-tip-{}",
                                    color.as_key()
                                )),
                                color.label(),
                                paper_color_dot(
                                    SharedString::from(format!(
                                        "cards-filter-color-{}",
                                        color.as_key()
                                    )),
                                    color,
                                    active,
                                    is_dark,
                                    palette.accent,
                                )
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    pane.selected_color = if pane.selected_color == Some(color) {
                                        None
                                    } else {
                                        Some(color)
                                    };
                                    cx.notify();
                                })),
                            ));
                        }
                        bar = bar.child(color_group);

                        for (topic, count) in topics.iter().take(18) {
                            let active = self
                                .selected_topic
                                .as_deref()
                                .is_some_and(|t| t.eq_ignore_ascii_case(topic));
                            let topic_clone = topic.clone();
                            let bg: Hsla = if active {
                                palette.accent_alpha(0.16).into()
                            } else {
                                palette.paper_header().into()
                            };
                            let fg: Hsla = if active {
                                rgb(palette.accent).into()
                            } else {
                                rgb(palette.muted).into()
                            };
                            let hover_bg: Hsla = rgb(palette.hover).into();
                            bar = bar.child(
                                div()
                                    .id(SharedString::from(format!("cards-filter-topic-{topic}")))
                                    .px(px(9.))
                                    .py(px(3.))
                                    .rounded(RADIUS.chip)
                                    .bg(bg)
                                    .text_size(px(12.))
                                    .text_color(fg)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(move |pane, _, _, cx| {
                                        let same = pane
                                            .selected_topic
                                            .as_deref()
                                            .is_some_and(|t| t.eq_ignore_ascii_case(&topic_clone));
                                        pane.selected_topic =
                                            if same { None } else { Some(topic_clone.clone()) };
                                        cx.notify();
                                    }))
                                    .child(format!("#{topic} · {count}")),
                            );
                        }

                        if has_filters {
                            let hover_fg: Hsla = rgb(palette.text).into();
                            bar = bar.child(
                                div()
                                    .id("cards-clear-filters")
                                    .px(px(8.))
                                    .py(px(3.))
                                    .rounded(RADIUS.control)
                                    .text_size(px(12.))
                                    .text_color(rgb(palette.muted))
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(hover_fg))
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.selected_topic = None;
                                        pane.selected_color = None;
                                        pane.search_input.update(cx, |s, cx| {
                                            s.set_value(String::new(), window, cx);
                                        });
                                        cx.notify();
                                    }))
                                    .child(copy::CLEAR_FILTERS.get()),
                            );
                        }

                        col.child(bar)
                    },
                )
                .into_any_element(),
        )
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.composer_open || !self.has_workspace {
            return None;
        }
        let palette = crate::theme::palette();
        let style = self.resolve_style(self.composer_color);
        let draft = self.composer_editor.read(cx).source();
        let is_empty = draft.trim().is_empty();
        let metrics = measure_card_length(&draft);
        let can_submit = !is_empty;
        let over_limit = metrics.exceeds_limit();

        let count_color: Hsla = if over_limit {
            rgb(palette.danger).into()
        } else {
            style.muted()
        };

        let mut color_row = div().flex().items_center().gap(px(7.));
        for color in CardColor::ALL {
            color_row = color_row.child(wall_tip(
                SharedString::from(format!("cards-composer-color-tip-{}", color.as_key())),
                color.label(),
                paper_color_dot(
                    SharedString::from(format!("cards-composer-color-{}", color.as_key())),
                    color,
                    color == self.composer_color,
                    style.is_dark,
                    palette.accent,
                )
                .on_click(cx.listener(move |pane, _, _, cx| {
                    pane.composer_color = color;
                    pane.sync_editors_style(cx);
                    cx.notify();
                })),
            ));
        }

        let topic_row = self.render_topic_editor_row(
            "composer-topics",
            &self.composer_topics,
            &self.composer_topic_input,
            &style,
            |pane, topic, _, cx| {
                pane.composer_topics
                    .retain(|t| !t.eq_ignore_ascii_case(&topic));
                cx.notify();
            },
            |pane, topic, window, cx| {
                push_topics_from_input(&mut pane.composer_topics, &topic);
                pane.composer_topic_input
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                cx.notify();
            },
            None,
            cx,
        );

        Some(
            div()
                .id("cards-quick-composer")
                .w_full()
                .mt(SPACING.inset)
                .px(px(18.))
                .py(px(16.))
                .rounded(px(10.))
                .bg(style.bg())
                .border_1()
                .border_color(palette.accent_alpha(0.45))
                .shadow(style.shadow(true))
                .flex()
                .flex_col()
                .gap(SPACING.stack)
                .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key.as_str() == "escape" {
                        pane.cancel_composer(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .relative()
                        .w_full()
                        .min_w_0()
                        .min_h(px(72.))
                        .font_family(style.font_family.clone())
                        .text_size(px(style.body_size))
                        .line_height(relative(1.62))
                        .text_color(style.text())
                        .when(is_empty, |area| {
                            area.child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .text_color(style.muted())
                                    .opacity(0.75)
                                    .child(copy::COMPOSER_PLACEHOLDER.get()),
                            )
                        })
                        .child(
                            BlockEditor::new(&self.composer_editor)
                                .min_h(px(72.))
                                .with_content_background_opacity(0.0),
                        ),
                )
                .child(topic_row)
                .child(
                    div()
                        .w_full()
                        .pt(SPACING.inline)
                        .border_t_1()
                        .border_color(style.border())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(SPACING.inline)
                        .child(color_row)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .when(over_limit, |row| {
                                            row.child(
                                                div()
                                                    .size(px(6.))
                                                    .rounded_full()
                                                    .bg(rgb(palette.danger)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(count_color)
                                                .child(format!(
                                                    "{}/{}",
                                                    metrics.effective_chars, CARD_CHAR_LIMIT
                                                )),
                                        ),
                                )
                                .child(wall_tip(
                                    "cards-composer-cancel-tip",
                                    copy::ACTION_CANCEL.get(),
                                    div()
                                        .id("cards-composer-cancel")
                                        .size(px(26.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(style.muted())
                                        .hover(|s| {
                                            s.bg(rgb(palette.hover)).text_color(rgb(palette.text))
                                        })
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            pane.cancel_composer(window, cx);
                                        }))
                                        .child(Icon::new(IconName::Close).size(px(14.))),
                                ))
                                .child(wall_tip(
                                    "cards-composer-save-tip",
                                    copy::ACTION_SAVE.get(),
                                    div()
                                        .id("cards-composer-save")
                                        .size(px(26.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(can_submit, |btn| {
                                            btn.cursor_pointer()
                                                .bg(rgb(palette.accent))
                                                .text_color(crate::theme::on_accent())
                                                .on_click(cx.listener(|pane, _, window, cx| {
                                                    pane.submit_composer(window, cx);
                                                }))
                                        })
                                        .when(!can_submit, |btn| {
                                            btn.bg(palette.paper_header())
                                                .text_color(style.muted())
                                                .opacity(0.55)
                                        })
                                        .child(Icon::new(IconName::Check).size(px(14.))),
                                )),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_card_tile(
        &self,
        card: &CardDocument,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = crate::theme::palette();
        let is_editing = self
            .editing
            .as_ref()
            .is_some_and(|session| session.rel_path == card.rel_path);
        let active_color = if is_editing {
            self.editing.as_ref().map_or(card.color, |s| s.color)
        } else {
            card.color
        };
        let style = self.resolve_style(active_color);

        if is_editing {
            return self.render_editing_card(card, index, &style, cx);
        }

        let is_quick_topicking =
            self.quick_topic_target.as_deref() == Some(card.rel_path.as_str());
        let group_name: SharedString = format!("card-tile-{index}").into();
        let rel_path_edit = card.clone();
        let rel_path_topics = card.rel_path.clone();
        let rel_path_open = card.rel_path.clone();
        let rel_path_convert = card.rel_path.clone();
        let rel_path_delete = card.rel_path.clone();
        let rel_path_link = card.rel_path.clone();

        let extensions = card_math_extensions(&self.math, cx);
        let entity = cx.entity().downgrade();
        let body_el = render_sticky_body(
            SharedString::from(format!("card-body-{index}")),
            &card.body,
            &style,
            extensions,
            move |url, _window, cx| {
                if url.starts_with("http://") || url.starts_with("https://") {
                    cx.open_url(url);
                } else if let Some(view) = entity.upgrade() {
                    let source_rel_path = rel_path_link.clone();
                    let url = url.to_owned();
                    view.update(cx, |_, cx| {
                        cx.emit(CardWallEvent::OpenLink {
                            source_rel_path,
                            url,
                        });
                    });
                }
            },
            cx,
        );

        let action_icon = |id: String, icon: IconName, danger: bool, tip: &'static str| {
            let hover_fg: Hsla = if danger {
                rgb(palette.danger).into()
            } else {
                style.text()
            };
            let hover_bg: Hsla = if style.is_dark {
                gpui_kit::rgba(0xffffff14).into()
            } else {
                gpui_kit::rgba(0x0000000d).into()
            };
            div()
                .id(SharedString::from(id))
                .size(px(24.))
                .rounded(RADIUS.control)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(style.muted())
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .child(Icon::new(icon).size(px(13.)))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx)
                })
        };

        let mut color_dots = div().flex().items_center().gap(px(5.)).mr(px(4.));
        for color in CardColor::ALL {
            let rel_for_color = card.rel_path.clone();
            color_dots = color_dots.child(wall_tip(
                SharedString::from(format!("card-{index}-color-tip-{}", color.as_key())),
                color.label(),
                paper_color_dot(
                    SharedString::from(format!("card-{index}-color-{}", color.as_key())),
                    color,
                    color == card.color,
                    style.is_dark,
                    palette.accent,
                )
                .size(px(11.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(CardWallEvent::ChangeColor {
                        rel_path: rel_for_color.clone(),
                        color,
                    });
                })),
            ));
        }

        let card_for_edit_btn = card.clone();
        let hover_actions = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .opacity(if is_quick_topicking { 1. } else { 0. })
            .group_hover(group_name.clone(), |s| s.opacity(1.))
            .child(color_dots)
            .child(
                action_icon(
                    format!("card-topics-{index}"),
                    IconName::Hash,
                    false,
                    copy::ACTION_EDIT_TOPICS.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |pane, _, window, cx| {
                    cx.stop_propagation();
                    pane.open_quick_topic_edit(rel_path_topics.clone(), window, cx);
                })),
            )
            .child(
                action_icon(
                    format!("card-edit-{index}"),
                    IconName::PencilLine,
                    false,
                    copy::ACTION_EDIT.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |pane, _, window, cx| {
                    cx.stop_propagation();
                    pane.start_editing(&card_for_edit_btn, window, cx);
                })),
            )
            .child(
                action_icon(
                    format!("card-open-{index}"),
                    IconName::ExternalLink,
                    false,
                    copy::ACTION_OPEN_SOURCE.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(CardWallEvent::OpenSource {
                        rel_path: rel_path_open.clone(),
                    });
                })),
            )
            .child(
                action_icon(
                    format!("card-convert-{index}"),
                    IconName::FileText,
                    false,
                    copy::ACTION_CONVERT_TO_MD.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(CardWallEvent::ConvertToMarkdown {
                        rel_path: rel_path_convert.clone(),
                    });
                })),
            )
            .child(
                action_icon(
                    format!("card-delete-{index}"),
                    IconName::Trash,
                    true,
                    copy::ACTION_DELETE.get(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(CardWallEvent::DeleteCard {
                        rel_path: rel_path_delete.clone(),
                    });
                })),
            );

        // Quick inline topic editor drawer inside the card footer when active
        let quick_topic_section = is_quick_topicking.then(|| {
            let rel_rm = card.rel_path.clone();
            let rel_pick = card.rel_path.clone();
            let done_btn = wall_tip(
                SharedString::from(format!("card-qtopic-done-tip-{index}")),
                copy::ACTION_DONE.get(),
                div()
                    .id(SharedString::from(format!("card-qtopic-done-{index}")))
                    .size(px(20.))
                    .rounded(RADIUS.control)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(rgb(palette.accent))
                    .hover(|s| s.bg(rgb(palette.hover)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|pane, _, window, cx| {
                        cx.stop_propagation();
                        pane.commit_quick_topic_input(window, cx);
                        pane.quick_topic_target = None;
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::Check).size(px(12.))),
            )
            .into_any_element();

            div()
                .w_full()
                .pt(SPACING.inline)
                .border_t_1()
                .border_color(style.border())
                .on_key_down(cx.listener(|pane, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key.as_str() == "escape" {
                        pane.quick_topic_target = None;
                        cx.notify();
                        cx.stop_propagation();
                    }
                }))
                .child(self.render_topic_editor_row(
                    &format!("card-qtopic-{index}"),
                    &card.topics,
                    &self.quick_topic_input,
                    &style,
                    move |pane, topic, _, cx| pane.quick_remove_topic(&rel_rm, &topic, cx),
                    move |pane, topic, window, cx| {
                        pane.quick_add_existing_topic(&rel_pick, &topic, window, cx)
                    },
                    Some(done_btn),
                    cx,
                ))
        });

        let time_label = format_card_time(card.sort_timestamp);
        let mut meta_left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(7.))
            .gap_y(px(2.))
            .text_size(px(12.))
            .text_color(style.muted());

        if !is_quick_topicking {
            for (topic_idx, topic) in card.topics.iter().enumerate() {
                let topic_filter = topic.clone();
                let text_hover = style.text();
                meta_left = meta_left.child(
                    div()
                        .id(SharedString::from(format!("card-{index}-topic-{topic_idx}")))
                        .cursor_pointer()
                        .hover(move |s| s.text_color(text_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            cx.stop_propagation();
                            pane.selected_topic = Some(topic_filter.clone());
                            pane.filter_open = true;
                            cx.notify();
                        }))
                        .child(format!("#{topic}")),
                );
            }
        }
        if !time_label.is_empty() {
            if !is_quick_topicking && !card.topics.is_empty() {
                meta_left = meta_left.child("·");
            }
            meta_left = meta_left.child(time_label);
        }
        if card.dirty {
            meta_left = meta_left.child(
                div()
                    .size(px(5.))
                    .rounded_full()
                    .bg(rgb(palette.accent)),
            );
        }

        let over_limit = card.metrics.exceeds_limit();
        let over_badge = over_limit.then(|| {
            wall_tip(
                SharedString::from(format!("card-over-tip-{index}")),
                copy::OVER_LIMIT_TOOLTIP.get(),
                div()
                    .id(SharedString::from(format!("card-over-{index}")))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(11.))
                    .text_color(rgb(palette.danger))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(palette.danger)))
                    .child(format!("{}/{}", card.metrics.effective_chars, CARD_CHAR_LIMIT)),
            )
        });

        let elevated_shadow = style.shadow(true);
        div()
            .id(SharedString::from(format!("card-wall-item-{index}")))
            .group(group_name)
            .w_full()
            .px(px(18.))
            .py(px(16.))
            .rounded(px(10.))
            .bg(style.bg())
            .border_1()
            .border_color(if is_quick_topicking {
                palette.accent_alpha(0.45).into()
            } else {
                style.border()
            })
            .shadow(style.shadow(false))
            .hover(move |s| s.shadow(elevated_shadow))
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .on_click(cx.listener(move |pane, event: &ClickEvent, window, cx| {
                if event.click_count() >= 2 {
                    pane.start_editing(&rel_path_edit, window, cx);
                }
            }))
            .child(body_el)
            .when_some(quick_topic_section, |card_el, el| card_el.child(el))
            .child(
                div()
                    .w_full()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(meta_left)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .when_some(over_badge, |r, badge| r.child(badge))
                            .child(hover_actions),
                    ),
            )
            .into_any_element()
    }

    fn render_editing_card(
        &self,
        card: &CardDocument,
        index: usize,
        style: &StickyCardStyle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = crate::theme::palette();
        let active_color = self.editing.as_ref().map_or(card.color, |s| s.color);
        let active_topics: Vec<String> = self
            .editing
            .as_ref()
            .map_or_else(|| card.topics.clone(), |s| s.topics.clone());
        let current_text = self.edit_editor.read(cx).source();
        let metrics = measure_card_length(&current_text);
        let over_limit = metrics.exceeds_limit();
        let count_color: Hsla = if over_limit {
            rgb(palette.danger).into()
        } else {
            style.muted()
        };
        let rel_path_convert = card.rel_path.clone();

        let mut color_row = div().flex().items_center().gap(px(6.));
        for color in CardColor::ALL {
            color_row = color_row.child(wall_tip(
                SharedString::from(format!("card-edit-{index}-color-tip-{}", color.as_key())),
                color.label(),
                paper_color_dot(
                    SharedString::from(format!("card-edit-{index}-color-{}", color.as_key())),
                    color,
                    color == active_color,
                    style.is_dark,
                    palette.accent,
                )
                .on_click(cx.listener(move |pane, _, _, cx| {
                    if let Some(session) = pane.editing.as_mut() {
                        session.color = color;
                    }
                    pane.sync_editors_style(cx);
                    cx.notify();
                })),
            ));
        }

        let topic_row = self.render_topic_editor_row(
            &format!("card-edit-topics-{index}"),
            &active_topics,
            &self.edit_topic_input,
            style,
            |pane, topic, _, cx| {
                if let Some(session) = pane.editing.as_mut() {
                    session.topics.retain(|t| !t.eq_ignore_ascii_case(&topic));
                }
                cx.notify();
            },
            |pane, topic, window, cx| {
                if let Some(session) = pane.editing.as_mut() {
                    push_topics_from_input(&mut session.topics, &topic);
                }
                pane.edit_topic_input
                    .update(cx, |s, cx| s.set_value(String::new(), window, cx));
                cx.notify();
            },
            None,
            cx,
        );

        div()
            .id(SharedString::from(format!("card-editing-{index}")))
            .w_full()
            .px(px(18.))
            .py(px(16.))
            .rounded(px(10.))
            .bg(style.bg())
            .border_1()
            .border_color(palette.accent_alpha(0.55))
            .shadow(style.shadow(true))
            .flex()
            .flex_col()
            .gap(SPACING.stack)
            .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key.as_str() == "escape" {
                    pane.cancel_editing(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .min_h(px(52.))
                    .font_family(style.font_family.clone())
                    .text_size(px(style.body_size))
                    .line_height(relative(1.62))
                    .text_color(style.text())
                    .child(
                        BlockEditor::new(&self.edit_editor)
                            .min_h(px(52.))
                            .with_content_background_opacity(0.0),
                    ),
            )
            .child(topic_row)
            .child(
                div()
                    .w_full()
                    .pt(SPACING.inline)
                    .border_t_1()
                    .border_color(style.border())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.inline)
                    .child(color_row)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .when(over_limit, |row| {
                                        row.child(
                                            div()
                                                .size(px(6.))
                                                .rounded_full()
                                                .bg(rgb(palette.danger)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(count_color)
                                            .child(format!(
                                                "{}/{}",
                                                metrics.effective_chars, CARD_CHAR_LIMIT
                                            )),
                                    ),
                            )
                            .when(over_limit, |row| {
                                row.child(wall_tip(
                                    SharedString::from(format!("card-edit-convert-tip-{index}")),
                                    copy::ACTION_CONVERT_TO_MD.get(),
                                    div()
                                        .id(SharedString::from(format!(
                                            "card-edit-convert-{index}"
                                        )))
                                        .size(px(24.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(palette.accent))
                                        .hover(|s| s.bg(rgb(palette.hover)))
                                        .on_click(cx.listener(move |pane, _, window, cx| {
                                            pane.commit_editing(window, cx);
                                            cx.emit(CardWallEvent::ConvertToMarkdown {
                                                rel_path: rel_path_convert.clone(),
                                            });
                                        }))
                                        .child(Icon::new(IconName::FileText).size(px(13.))),
                                ))
                            })
                            .child(wall_tip(
                                SharedString::from(format!("card-edit-cancel-tip-{index}")),
                                copy::ACTION_CANCEL.get(),
                                div()
                                    .id(SharedString::from(format!("card-edit-cancel-{index}")))
                                    .size(px(24.))
                                    .rounded(RADIUS.control)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(style.muted())
                                    .hover(|s| {
                                        s.bg(rgb(palette.hover)).text_color(rgb(palette.text))
                                    })
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.cancel_editing(window, cx);
                                    }))
                                    .child(Icon::new(IconName::Close).size(px(13.))),
                            ))
                            .child(wall_tip(
                                SharedString::from(format!("card-edit-save-tip-{index}")),
                                copy::ACTION_SAVE.get(),
                                div()
                                    .id(SharedString::from(format!("card-edit-save-{index}")))
                                    .size(px(24.))
                                    .rounded(RADIUS.control)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .bg(rgb(palette.accent))
                                    .text_color(crate::theme::on_accent())
                                    .on_click(cx.listener(|pane, _, window, cx| {
                                        pane.commit_editing(window, cx);
                                    }))
                                    .child(Icon::new(IconName::Check).size(px(13.))),
                            )),
                    ),
            )
            .into_any_element()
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
