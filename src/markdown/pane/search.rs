use super::MarkdownPane;
use gpui_kit::{Context, Window};

#[derive(Default)]
pub(super) struct SearchState {
    open: bool,
    replace: bool,
    case_sensitive: bool,
    whole_word: bool,
    matched_index: usize,
    total: usize,
    query: String,
}

impl SearchState {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }
    pub(super) fn replacing(&self) -> bool {
        self.replace
    }
    pub(super) fn case_sensitive(&self) -> bool {
        self.case_sensitive
    }
    pub(super) fn whole_word(&self) -> bool {
        self.whole_word
    }
    pub(super) fn count_label(&self, query: &str) -> Option<String> {
        (!query.is_empty()).then(|| format!("{}/{}", self.matched_index, self.total))
    }
    pub(super) fn dismiss(&mut self) {
        self.open = false;
        self.replace = false;
    }
    fn occurrence(&self) -> isize {
        self.matched_index.saturating_sub(1) as isize
    }
    fn set_matches(&mut self, index: usize, total: usize) {
        self.matched_index = if total == 0 { 0 } else { index };
        self.total = total;
    }

    fn begin_query(&mut self, query: &str) -> isize {
        if self.query != query {
            self.query.clear();
            self.query.push_str(query);
            self.matched_index = 0;
        }
        self.occurrence()
    }
}

impl MarkdownPane {
    pub(super) fn run_search(&mut self, query: &str, index: isize, cx: &mut Context<Self>) {
        if query.is_empty() {
            self.search.query.clear();
            self.search.set_matches(0, 0);
            return;
        }
        let index = if self.search.query == query {
            index
        } else {
            self.search.begin_query(query)
        };
        let case_sensitive = self.search.case_sensitive;
        let whole_word = self.search.whole_word;
        let (matched_index, total) = self.visual_editor.update(cx, |editor, cx| {
            editor.search_occurrence_with(query, index, case_sensitive, whole_word, cx)
        });
        self.search.set_matches(matched_index, total);
    }

    pub(super) fn step_search(&mut self, query: &str, delta: isize, cx: &mut Context<Self>) {
        if query.is_empty() {
            self.run_search(query, 0, cx);
            return;
        }
        let next = self.search.occurrence() + delta;
        self.run_search(query, next, cx);
    }

    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source {
            return;
        }
        let selected = self
            .visual_editor
            .read(cx)
            .selected_plain_text()
            .unwrap_or_default();
        self.search.open = true;
        self.search_selection_or_query(&selected, cx);
        let search_input = self.search_input.clone();
        window.defer(cx, move |window, cx| {
            search_input.update(cx, |input, cx| {
                if !selected.is_empty() {
                    input.set_value(selected, window, cx);
                }
                input.focus(window, cx);
            });
        });
        cx.notify();
    }

    pub(super) fn open_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source {
            return;
        }
        let selected = self
            .visual_editor
            .read(cx)
            .selected_plain_text()
            .unwrap_or_default();
        self.search.open = true;
        self.search.replace = true;
        self.search_selection_or_query(&selected, cx);
        let has_query = !selected.is_empty() || !self.search_input.read(cx).value().is_empty();
        let search_input = self.search_input.clone();
        let replace_input = self.replace_input.clone();
        window.defer(cx, move |window, cx| {
            if !selected.is_empty() {
                search_input.update(cx, |input, cx| input.set_value(selected, window, cx));
            }
            if has_query {
                replace_input.update(cx, |input, cx| input.focus(window, cx));
            } else {
                search_input.update(cx, |input, cx| input.focus(window, cx));
            }
        });
        cx.notify();
    }

    fn search_selection_or_query(&mut self, selection: &str, cx: &mut Context<Self>) {
        if selection.is_empty() {
            let existing = self.search_input.read(cx).value().to_string();
            self.run_search(&existing, self.search.occurrence(), cx);
        } else {
            self.run_search(selection, 0, cx);
        }
    }

    pub(super) fn toggle_search_case(&mut self, cx: &mut Context<Self>) {
        self.search.case_sensitive = !self.search.case_sensitive;
        self.restart_search(cx);
    }

    pub(super) fn toggle_search_word(&mut self, cx: &mut Context<Self>) {
        self.search.whole_word = !self.search.whole_word;
        self.restart_search(cx);
    }

    fn restart_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        self.run_search(&query, 0, cx);
        cx.notify();
    }

    pub(super) fn toggle_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.replace = !self.search.replace;
        if self.search.replace {
            let replace_input = self.replace_input.clone();
            window.defer(cx, move |window, cx| {
                replace_input.update(cx, |input, cx| input.focus(window, cx));
            });
        }
        cx.notify();
    }

    pub(super) fn replace_current(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        let index = self.search.occurrence();
        let case_sensitive = self.search.case_sensitive;
        let whole_word = self.search.whole_word;
        let (matched_index, total) = self.visual_editor.update(cx, |editor, cx| {
            editor.replace_search_occurrence(
                &query,
                &replacement,
                index,
                case_sensitive,
                whole_word,
                cx,
            )
        });
        self.search.set_matches(matched_index, total);
        cx.notify();
    }

    pub(super) fn replace_all(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        let case_sensitive = self.search.case_sensitive;
        let whole_word = self.search.whole_word;
        self.visual_editor.update(cx, |editor, cx| {
            editor.replace_all_search_occurrences(
                &query,
                &replacement,
                case_sensitive,
                whole_word,
                cx,
            )
        });
        self.search.set_matches(0, 0);
        cx.notify();
    }

    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.dismiss();
        self.defer_focus_visual(window, cx);
        cx.notify();
    }
}

impl super::MarkdownPane {
    pub(super) fn render_search_bar(
        &self,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> gpui_kit::AnyElement {
        use super::*;
                        let palette = crate::theme::palette();
                        let query = self.search_input.read(cx).value().to_string();
                        let count_label = self.search.count_label(&query);
                        let right_offset = px(16.);
                        let active_bg = gpui_kit::rgb(palette.accent).opacity(if palette.is_dark() {
                            0.22
                        } else {
                            0.14
                        });
                        let active_text = gpui_kit::rgb(palette.accent);
                        let muted_text = gpui_kit::rgb(palette.muted);
                        let case_on = self.search.case_sensitive();
                        let word_on = self.search.whole_word();
                        let replace_on = self.search.replacing();
                        let replace_open = replace_on && !self.reading;
                        let replace_sample = crate::ui::sample_disclosure(
                            ("md-search-replace-fold", cx.entity_id().as_u64() as usize),
                            replace_open,
                            window,
                            cx,
                        );
                        let replace_rendered = replace_open || replace_sample.open > 0.001;

                        let search_card = div()
                            .id("md-search-bar")
                            .px(SPACING.inset_compact)
                            .py(SPACING.stack_tight)
                            .rounded(RADIUS.card)
                            .bg(palette.elevated_surface())
                            .border_1()
                            .border_color(palette.card_border())
                            .shadow_md()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        div()
                                            .w(px(230.))
                                            .h(px(26.))
                                            .px(SPACING.inset_compact)
                                            .rounded(RADIUS.chip)
                                            .bg(gpui_kit::rgb(palette.background))
                                            .border_1()
                                            .border_color(gpui_kit::rgb(palette.border))
                                            .flex()
                                            .items_center()
                                            .gap(SPACING.inline_tight)
                                            .child(
                                                Input::new(&self.search_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .xsmall()
                                                    .h(px(22.))
                                                    .text_size(px(12.))
                                                    .flex_1()
                                                    .min_w_0(),
                                            )
                                            .child(
                                                crate::ui::control("toggle-md-case", IconName::CaseSensitive)
                                                    .size(px(20.))
                                                    .rounded(RADIUS.chip)
                                                    .when(case_on, |s| s.bg(active_bg).text_color(active_text))
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new(crate::i18n::markdown::FIND_CASE_SENSITIVE.get()).build(window, cx)
                                                    })
                                                    .on_click(cx.listener(|pane, _, _, cx| {
                                                        pane.toggle_search_case(cx);
                                                    })),
                                            )
                                            .child(
                                                crate::ui::control("toggle-md-word", IconName::WholeWord)
                                                    .size(px(20.))
                                                    .rounded(RADIUS.chip)
                                                    .when(word_on, |s| s.bg(active_bg).text_color(active_text))
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new(crate::i18n::markdown::FIND_WHOLE_WORD.get()).build(window, cx)
                                                    })
                                                    .on_click(cx.listener(|pane, _, _, cx| {
                                                        pane.toggle_search_word(cx);
                                                    })),
                                            ),
                                    )
                                    .when(!self.reading, |row| {
                                        row.child(
                                            crate::ui::control("toggle-md-replace", IconName::Replace)
                                                .size(px(22.))
                                                .when(replace_on, |s| s.bg(active_bg).text_color(active_text))
                                                .tooltip(|window, cx| {
                                                    Tooltip::new(crate::i18n::markdown::FIND_TOGGLE_REPLACE.get()).build(window, cx)
                                                })
                                                .on_click(cx.listener(|pane, _, window, cx| {
                                                    pane.toggle_replace(window, cx);
                                                })),
                                        )
                                    })
                                    .child(
                                        div()
                                            .w(px(1.))
                                            .h(px(14.))
                                            .mx(SPACING.inline_tight)
                                            .bg(gpui_kit::rgb(palette.divider)),
                                    )
                                    .child(
                                        crate::ui::control("prev-md-search", IconName::ChevronLeft)
                                            .size(px(20.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::FIND_PREV.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                let q = pane.search_input.read(cx).value().to_string();
                                                pane.step_search(&q, -1, cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        crate::ui::control("next-md-search", IconName::ChevronRight)
                                            .size(px(20.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::FIND_NEXT.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                let q = pane.search_input.read(cx).value().to_string();
                                                pane.step_search(&q, 1, cx);
                                                cx.notify();
                                            })),
                                    )
                                    .when_some(count_label, |row, label| {
                                        row.child(
                                            div()
                                                .px(SPACING.inline_tight)
                                                .text_size(px(11.))
                                                .text_color(muted_text)
                                                .flex_shrink_0()
                                                .child(label),
                                        )
                                    })
                                    .child(
                                        crate::ui::control("close-md-search", IconName::Close)
                                            .size(px(20.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::FIND_CLOSE.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, window, cx| {
                                                pane.close_search(window, cx);
                                            })),
                                    ),
                            )
                            .when(replace_rendered, |col| {
                                let replace_row = div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .child(
                                        div()
                                            .w(px(230.))
                                            .h(px(26.))
                                            .px(SPACING.inset_compact)
                                            .rounded(RADIUS.chip)
                                            .bg(gpui_kit::rgb(palette.background))
                                            .border_1()
                                            .border_color(gpui_kit::rgb(palette.border))
                                            .flex()
                                            .items_center()
                                            .child(
                                                Input::new(&self.replace_input)
                                                    .appearance(false)
                                                    .bordered(false)
                                                    .xsmall()
                                                    .h(px(22.))
                                                    .text_size(px(12.))
                                                    .flex_1()
                                                    .min_w_0(),
                                            ),
                                    )
                                    .child(
                                        crate::ui::control("replace-md-one", IconName::Replace)
                                            .size(px(22.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::REPLACE_ONE.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.replace_current(cx);
                                            })),
                                    )
                                    .child(
                                        crate::ui::control("replace-md-all", IconName::ReplaceAll)
                                            .size(px(22.))
                                            .tooltip(|window, cx| {
                                                Tooltip::new(crate::i18n::markdown::REPLACE_ALL.get()).build(window, cx)
                                            })
                                            .on_click(cx.listener(|pane, _, _, cx| {
                                                pane.replace_all(cx);
                                            })),
                                    );
                                col.child(crate::ui::disclosure_body(
                                    ("md-search-replace-body", cx.entity_id().as_u64() as usize),
                                    replace_open,
                                    replace_sample,
                                    replace_row,
                                    window,
                                    cx,
                                ))
                            });

                        div()
                            .absolute()
                            .top_2p5()
                            .right(right_offset)
                            .child(crate::ui::popover_enter(
                                search_card,
                                "md-search-bar-enter",
                                crate::ui::PopoverDirection::Down,
                            ))
                            .into_any_element()
    }
}
