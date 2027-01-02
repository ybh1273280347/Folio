//! Card Wall ("灵感集") independent browsing, quick capture, filtering, and in-place editing view.

use super::model::{
    CARD_CHAR_LIMIT, CardColor, CardDocument, format_card_time, measure_card_length,
};
use super::sticky::{StickyCardStyle, StickySurfaceMode, paper_color_dot, render_sticky_body};
use crate::i18n::cards as copy;
use crate::math::{MathDisplaySize, MathRenderer};
use crate::model::AppSettings;
use crate::theme::color as rgb;
use crate::ui::{RADIUS, SPACING, SearchField, with_folio_tooltip};
use gpui_kit::{
    assets::IconName,
    base::{
        StyledExt,
        input::{InputEvent, InputState, TextareaState},
    },
    component::{Icon, input::Textarea},
    prelude::FluentBuilder,
    *,
};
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
    },
    SaveCard {
        rel_path: String,
        body: String,
        color: CardColor,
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
    original_body: String,
    original_color: CardColor,
}

pub struct CardWallPane {
    focus: FocusHandle,
    math: Entity<MathRenderer>,
    cards: Vec<CardDocument>,
    sort_order: CardSortOrder,
    search_open: bool,
    filter_open: bool,
    search_input: Entity<InputState>,
    selected_tag: Option<String>,
    selected_color: Option<CardColor>,
    composer_open: bool,
    composer_input: Entity<TextareaState>,
    composer_color: CardColor,
    editing: Option<InlineEditSession>,
    edit_input: Entity<TextareaState>,
    use_handwritten_font: bool,
    markdown_font: String,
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
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(copy::SEARCH_PLACEHOLDER.get())
        });
        let composer_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(copy::COMPOSER_PLACEHOLDER.get())
                .auto_grow(3, 10)
        });
        let edit_input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 14));

        let sub_search = cx.subscribe(&search_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_composer = cx.subscribe(&composer_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let sub_edit = cx.subscribe(&edit_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });

        Self {
            focus,
            math,
            cards: Vec::new(),
            sort_order: CardSortOrder::NewestFirst,
            search_open: false,
            filter_open: false,
            search_input,
            selected_tag: None,
            selected_color: None,
            composer_open: false,
            composer_input,
            composer_color: CardColor::Wheat,
            editing: None,
            edit_input,
            use_handwritten_font: settings.card_use_handwritten_font,
            markdown_font: settings.markdown_font.clone(),
            has_workspace: false,
            _subscriptions: vec![sub_search, sub_composer, sub_edit],
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    pub fn apply_settings(&mut self, settings: &AppSettings, cx: &mut Context<Self>) {
        let changed = self.use_handwritten_font != settings.card_use_handwritten_font
            || self.markdown_font != settings.markdown_font;
        self.use_handwritten_font = settings.card_use_handwritten_font;
        self.markdown_font = settings.markdown_font.clone();
        if changed {
            cx.notify();
        }
    }

    pub fn refresh_locale(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(copy::SEARCH_PLACEHOLDER.get(), window, cx);
        });
        self.composer_input.update(cx, |input, cx| {
            input.set_placeholder(copy::COMPOSER_PLACEHOLDER.get(), window, cx);
        });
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
        if let Some(tag) = &self.selected_tag {
            let exists = self.cards.iter().any(|c| {
                c.tags
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(tag))
            });
            if !exists {
                self.selected_tag = None;
            }
        }
        cx.notify();
    }

    pub fn open_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.composer_open = true;
        let input = self.composer_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |state, cx| state.focus(window, cx));
        });
        cx.notify();
    }

    fn cancel_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer_open = false;
        self.composer_input.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
        });
        cx.notify();
    }

    fn submit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.composer_input.read(cx).value().trim().to_owned();
        if body.is_empty() {
            return;
        }
        let color = self.composer_color;
        self.composer_input.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
        });
        self.composer_open = false;
        cx.emit(CardWallEvent::CreateCard { body, color });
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
        self.editing = Some(InlineEditSession {
            rel_path: card.rel_path.clone(),
            color: card.color,
            original_body: card.body.clone(),
            original_color: card.color,
        });
        let body = card.body.clone();
        let edit_input = self.edit_input.clone();
        edit_input.update(cx, |state, cx| {
            state.set_value(body, window, cx);
        });
        window.defer(cx, move |window, cx| {
            edit_input.update(cx, |state, cx| state.focus(window, cx));
        });
        cx.notify();
    }

    fn cancel_editing(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        cx.notify();
    }

    fn commit_editing(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.editing.take() else {
            return;
        };
        let body = self.edit_input.read(cx).value().trim_end().to_owned();
        if body == session.original_body.trim_end() && session.color == session.original_color {
            cx.notify();
            return;
        }
        cx.emit(CardWallEvent::SaveCard {
            rel_path: session.rel_path,
            body,
            color: session.color,
        });
        cx.notify();
    }

    fn all_tags(&self) -> Vec<(String, usize)> {
        let mut counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
        for card in &self.cards {
            for tag in &card.tags {
                let key = tag.to_ascii_lowercase();
                counts
                    .entry(key)
                    .and_modify(|(_, count)| *count += 1)
                    .or_insert_with(|| (tag.clone(), 1));
            }
        }
        let mut list: Vec<(String, usize)> = counts.into_values().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        list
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
                if let Some(tag) = &self.selected_tag {
                    if !card.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                        return false;
                    }
                }
                if !query.is_empty() {
                    let body_match = card.body.to_ascii_lowercase().contains(&query);
                    let tag_match = card
                        .tags
                        .iter()
                        .any(|t| t.to_ascii_lowercase().contains(&query));
                    let path_match = card.rel_path.to_ascii_lowercase().contains(&query);
                    if !body_match && !tag_match && !path_match {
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
            || self.selected_tag.is_some()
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

    /// Rough visual weight used to distribute masonry items across columns cleanly.
    fn estimate_card_height(card: &CardDocument) -> usize {
        let lines = card.body.lines().count().max(1);
        let wrapped_chars = card.metrics.visible_chars / 22;
        let media = card.metrics.images * 8 + card.metrics.block_math * 4;
        3 + lines.max(wrapped_chars) + media
    }

    fn render_header(&self, shown: usize, total: usize, cx: &mut Context<Self>) -> AnyElement {
        let palette = crate::theme::palette();
        let filtered = self.has_active_filters(cx);
        let filter_active = self.selected_tag.is_some() || self.selected_color.is_some();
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
                                Icon::new(IconName::LayoutGrid)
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
                        icon_btn("cards-toggle-search", IconName::Search, self.search_open, copy::SEARCH_TOOLTIP.get())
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
                        icon_btn("cards-toggle-sort", sort_icon, false, sort_tip)
                            .on_click(cx.listener(|pane, _, _, cx| {
                                pane.sort_order = pane.sort_order.toggle();
                                cx.notify();
                            })),
                    )
                    .when(self.has_workspace, |bar| {
                        bar.child(
                            icon_btn("cards-new-btn", IconName::Plus, self.composer_open, copy::NEW_CARD_TOOLTIP.get())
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
                        icon_btn("cards-close-wall", IconName::Close, false, copy::CLOSE_WALL_TOOLTIP.get())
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
        let tags = self.all_tags();

        Some(
            div()
                .w_full()
                .pt(SPACING.stack)
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .when(self.search_open || !self.search_input.read(cx).value().is_empty(), |col| {
                    col.child(
                        div().max_w(px(360.)).child(
                            SearchField::new("cards-wall-search", &self.search_input)
                                .surface_bg(),
                        ),
                    )
                })
                .when(self.filter_open || self.selected_tag.is_some() || self.selected_color.is_some(), |col| {
                    let mut bar = div()
                        .w_full()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(SPACING.inline);

                    // Paper color filter dots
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
                            SharedString::from(format!("cards-filter-color-tip-{}", color.as_key())),
                            color.label(),
                            paper_color_dot(
                                SharedString::from(format!("cards-filter-color-{}", color.as_key())),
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

                    // Tag chips
                    for (tag, count) in tags.iter().take(18) {
                        let active = self
                            .selected_tag
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case(tag));
                        let tag_clone = tag.clone();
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
                                .id(SharedString::from(format!("cards-filter-tag-{tag}")))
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
                                        .selected_tag
                                        .as_deref()
                                        .is_some_and(|t| t.eq_ignore_ascii_case(&tag_clone));
                                    pane.selected_tag = if same { None } else { Some(tag_clone.clone()) };
                                    cx.notify();
                                }))
                                .child(format!("#{tag} · {count}")),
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
                                    pane.selected_tag = None;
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
                })
                .into_any_element(),
        )
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.composer_open || !self.has_workspace {
            return None;
        }
        let palette = crate::theme::palette();
        let style = StickyCardStyle::resolve(
            self.composer_color,
            palette,
            self.use_handwritten_font,
            &self.markdown_font,
            StickySurfaceMode::Wall,
        );
        let draft = self.composer_input.read(cx).value();
        let metrics = measure_card_length(&draft);
        let can_submit = !draft.trim().is_empty();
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
                    cx.notify();
                })),
            ));
        }

        Some(
            div()
                .id("cards-quick-composer")
                .w_full()
                .mt(SPACING.inset)
                .p(SPACING.inset)
                .rounded(px(10.))
                .bg(style.bg())
                .border_1()
                .border_color(palette.accent_alpha(0.45))
                .shadow(style.shadow(true))
                .flex()
                .flex_col()
                .gap(SPACING.stack)
                .on_key_down(cx.listener(|pane, event: &KeyDownEvent, window, cx| {
                    let key = event.keystroke.key.as_str();
                    if key == "escape" {
                        pane.cancel_composer(window, cx);
                        cx.stop_propagation();
                    } else if key == "enter"
                        && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform)
                    {
                        pane.submit_composer(window, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .font_family(style.font_family.clone())
                        .text_size(px(style.body_size))
                        .line_height(relative(1.62))
                        .text_color(style.text())
                        .child(
                            Textarea::new(&self.composer_input)
                                .appearance(false)
                                .bordered(false)
                                .font_family(style.font_family.clone())
                                .text_size(px(style.body_size)),
                        ),
                )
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
                                                .child(format!("{}/{}", metrics.effective_chars, CARD_CHAR_LIMIT)),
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
                                        .hover(|s| s.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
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

    fn render_card_tile(&self, card: &CardDocument, index: usize, cx: &mut Context<Self>) -> AnyElement {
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
        let style = StickyCardStyle::resolve(
            active_color,
            palette,
            self.use_handwritten_font,
            &self.markdown_font,
            StickySurfaceMode::Wall,
        );

        if is_editing {
            return self.render_editing_card(card, index, &style, cx);
        }

        let group_name: SharedString = format!("card-tile-{index}").into();
        let rel_path_edit = card.clone();
        let rel_path_open = card.rel_path.clone();
        let rel_path_convert = card.rel_path.clone();
        let rel_path_delete = card.rel_path.clone();
        let rel_path_link = card.rel_path.clone();

        let extensions = crate::markdown::extensions::preview_markdown_extensions(
            &self.math,
            MathDisplaySize::Markdown,
            cx,
        );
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

        // Hover action bar: color dots + edit + open source + convert to .md + delete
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
            .opacity(0.)
            .group_hover(group_name.clone(), |s| s.opacity(1.))
            .child(color_dots)
            .child(
                action_icon(format!("card-edit-{index}"), IconName::PencilLine, false, copy::ACTION_EDIT.get())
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

        // Footer: #tags · relative time (+ subtle over-limit indicator when needed)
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

        for (tag_idx, tag) in card.tags.iter().enumerate() {
            let tag_filter = tag.clone();
            let text_hover = style.text();
            meta_left = meta_left.child(
                div()
                    .id(SharedString::from(format!("card-{index}-tag-{tag_idx}")))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(text_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |pane, _, _, cx| {
                        cx.stop_propagation();
                        pane.selected_tag = Some(tag_filter.clone());
                        pane.filter_open = true;
                        cx.notify();
                    }))
                    .child(format!("#{tag}")),
            );
        }
        if !time_label.is_empty() {
            if !card.tags.is_empty() {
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
            .border_color(style.border())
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
        let current_text = self.edit_input.read(cx).value();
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
                    cx.notify();
                })),
            ));
        }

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
            .on_key_down(cx.listener(|pane, event: &KeyDownEvent, _window, cx| {
                let key = event.keystroke.key.as_str();
                if key == "escape" {
                    pane.cancel_editing(cx);
                    cx.stop_propagation();
                } else if key == "enter"
                    && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform)
                {
                    pane.commit_editing(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .font_family(style.font_family.clone())
                    .text_size(px(style.body_size))
                    .line_height(relative(1.62))
                    .text_color(style.text())
                    .child(
                        Textarea::new(&self.edit_input)
                            .appearance(false)
                            .bordered(false)
                            .font_family(style.font_family.clone())
                            .text_size(px(style.body_size)),
                    ),
            )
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
                                        .id(SharedString::from(format!("card-edit-convert-{index}")))
                                        .size(px(24.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(palette.accent))
                                        .hover(|s| s.bg(rgb(palette.hover)))
                                        .on_click(cx.listener(move |pane, _, _, cx| {
                                            pane.commit_editing(cx);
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
                                    .hover(|s| s.bg(rgb(palette.hover)).text_color(rgb(palette.text)))
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.cancel_editing(cx);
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
                                    .on_click(cx.listener(|pane, _, _, cx| {
                                        pane.commit_editing(cx);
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
            .child(
                div()
                    .text_size(px(13.))
                    .child(copy::NEW_CARD_TILE.get()),
            )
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
                    Icon::new(IconName::LayoutGrid)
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
                    Icon::new(IconName::LayoutGrid)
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

        // Place the dashed "+ Capture a new thought" tile at the bottom of the shortest column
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
