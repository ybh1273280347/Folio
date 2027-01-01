use super::MarkdownPane;
use gpui_kit::{Context, SharedString, Window};
use markdown_editor::SearchOptions;

#[derive(Default)]
pub(super) struct SearchState {
    open: bool,
    replace: bool,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    invalid_regex: bool,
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
    pub(super) fn regex(&self) -> bool {
        self.regex
    }
    pub(super) fn invalid_regex(&self) -> bool {
        self.invalid_regex
    }
    pub(super) fn has_matches(&self) -> bool {
        self.total > 0 && !self.invalid_regex
    }
    pub(super) fn options(&self) -> SearchOptions {
        SearchOptions {
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
        }
    }
    pub(super) fn status_label(&self, query: &str) -> Option<SharedString> {
        if query.is_empty() {
            return None;
        }
        if self.invalid_regex {
            return Some(crate::i18n::markdown::FIND_INVALID_REGEX.get().into());
        }
        Some(format!("{}/{}", self.matched_index, self.total).into())
    }
    pub(super) fn dismiss(&mut self) {
        self.open = false;
        self.replace = false;
        self.invalid_regex = false;
    }
    fn occurrence(&self) -> isize {
        self.matched_index.saturating_sub(1) as isize
    }
    fn set_matches(&mut self, index: usize, total: usize, invalid_regex: bool) {
        self.invalid_regex = invalid_regex;
        self.matched_index = if total == 0 || invalid_regex { 0 } else { index };
        self.total = if invalid_regex { 0 } else { total };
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

fn escape_selection_for_regex(selected: &str) -> String {
    let mut escaped = String::with_capacity(selected.len());
    for ch in selected.chars() {
        match ch {
            '\n' => escaped.push_str(r"\n"),
            '\r' => escaped.push_str(r"\r"),
            '\t' => escaped.push_str(r"\t"),
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped
}

impl MarkdownPane {
    pub(super) fn sync_source_search_metrics(&mut self, cx: &gpui_kit::App) {
        let Some(source) = &self.source_state else {
            self.search.set_matches(0, 0, false);
            return;
        };
        let editor = source.editor.read(cx);
        let session = editor.search_session();
        let matcher = &session.matcher;
        let invalid = matcher.is_invalid();
        let total = matcher.len();
        let matched = matcher.current().map_or(0, |ix| ix + 1);
        self.search.set_matches(matched, total, invalid);
    }

    pub(super) fn sync_active_search_to_source(&mut self, cx: &mut Context<Self>) {
        if !self.source || !self.search.is_open() {
            return;
        }
        let query = self.search_input.read(cx).value().to_string();
        self.run_source_search(&query, cx);
    }

    pub(super) fn close_source_search_highlights(&mut self, cx: &mut Context<Self>) {
        if let Some(source) = &self.source_state {
            source.editor.update(cx, |editor, cx| editor.close_search(cx));
        }
    }

    fn run_source_search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.search.query.clear();
        self.search.query.push_str(query);
        let Some(source) = self.source_state.as_ref().map(|s| s.editor.clone()) else {
            self.search.set_matches(0, 0, false);
            return;
        };
        let case_insensitive = !self.search.case_sensitive;
        let whole_word = self.search.whole_word;
        let regex = self.search.regex;
        source.update(cx, |editor, cx| {
            editor.set_search_whole_word(whole_word, cx);
            editor.set_search_regex(regex, cx);
            editor.set_search_query(query, case_insensitive, cx);
        });
        self.sync_source_search_metrics(cx);
    }

    pub(super) fn run_search(&mut self, query: &str, index: isize, cx: &mut Context<Self>) {
        if self.source {
            self.run_source_search(query, cx);
            return;
        }
        if query.is_empty() {
            self.search.query.clear();
            self.search.set_matches(0, 0, false);
            return;
        }
        let index = if self.search.query == query {
            index
        } else {
            self.search.begin_query(query)
        };
        let options = self.search.options();
        let outcome = self.visual_editor.update(cx, |editor, cx| {
            editor.search_occurrence_with_options(query, index, options, cx)
        });
        self.search
            .set_matches(outcome.matched_index, outcome.total, outcome.invalid_regex);
    }

    pub(super) fn step_search(&mut self, query: &str, delta: isize, cx: &mut Context<Self>) {
        if self.source {
            if query.is_empty() {
                self.run_source_search(query, cx);
                return;
            }
            if let Some(source) = self.source_state.as_ref().map(|s| s.editor.clone()) {
                source.update(cx, |editor, cx| {
                    if delta < 0 {
                        let _ = editor.previous_search_match(cx);
                    } else {
                        let _ = editor.next_search_match(cx);
                    }
                });
                self.sync_source_search_metrics(cx);
            }
            return;
        }
        if query.is_empty() {
            self.run_search(query, 0, cx);
            return;
        }
        let next = self.search.occurrence() + delta;
        self.run_search(query, next, cx);
    }

    fn current_selected_query(&self, cx: &gpui_kit::App) -> String {
        let raw = if self.source {
            self.source_state
                .as_ref()
                .map(|s| s.editor.read(cx).selected_text().to_string())
                .unwrap_or_default()
        } else {
            self.visual_editor
                .read(cx)
                .selected_plain_text()
                .unwrap_or_default()
        };
        if raw.is_empty() {
            raw
        } else if self.search.regex {
            escape_selection_for_regex(&raw)
        } else {
            raw
        }
    }

    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.current_selected_query(cx);
        self.search.open = true;
        self.search_selection_or_query(&selected, cx);
        let search_input = self.search_input.clone();
        window.defer(cx, move |window, cx| {
            search_input.update(cx, |input, cx| {
                if !selected.is_empty() {
                    input.set_value(selected, window, cx);
                }
                input.select_all(window, cx);
                input.focus(window, cx);
            });
        });
        cx.notify();
    }

    pub(super) fn open_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading {
            self.open_search(window, cx);
            return;
        }
        let selected = self.current_selected_query(cx);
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

    pub(super) fn toggle_search_regex(&mut self, cx: &mut Context<Self>) {
        self.search.regex = !self.search.regex;
        self.restart_search(cx);
    }

    fn restart_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        self.run_search(&query, 0, cx);
        cx.notify();
    }

    pub(super) fn toggle_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        self.search.replace = !self.search.replace;
        if self.search.replace {
            let replace_input = self.replace_input.clone();
            window.defer(cx, move |window, cx| {
                replace_input.update(cx, |input, cx| input.focus(window, cx));
            });
        }
        cx.notify();
    }

    pub(super) fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        let query = self.search_input.read(cx).value().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        if self.source {
            if let Some(source) = self.source_state.as_ref().map(|s| s.editor.clone()) {
                source.update(cx, |editor, cx| {
                    let _ = editor.replace_current_search_match(&replacement, window, cx);
                });
                self.sync_source_search_metrics(cx);
            }
            cx.notify();
            return;
        }
        let index = self.search.occurrence();
        let options = self.search.options();
        let outcome = self.visual_editor.update(cx, |editor, cx| {
            editor.replace_search_occurrence_with_options(&query, &replacement, index, options, cx)
        });
        self.search
            .set_matches(outcome.matched_index, outcome.total, outcome.invalid_regex);
        cx.notify();
    }

    pub(super) fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading {
            return;
        }
        let query = self.search_input.read(cx).value().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        if self.source {
            if let Some(source) = self.source_state.as_ref().map(|s| s.editor.clone()) {
                source.update(cx, |editor, cx| {
                    let _ = editor.replace_all_search_matches(&replacement, window, cx);
                });
                self.sync_source_search_metrics(cx);
            }
            cx.notify();
            return;
        }
        let options = self.search.options();
        let (_, invalid_regex) = self.visual_editor.update(cx, |editor, cx| {
            editor.replace_all_search_occurrences_with_options(&query, &replacement, options, cx)
        });
        if invalid_regex {
            self.search.set_matches(0, 0, true);
        } else {
            let outcome = self.visual_editor.update(cx, |editor, cx| {
                editor.search_occurrence_with_options(&query, 0, options, cx)
            });
            self.search
                .set_matches(outcome.matched_index, outcome.total, outcome.invalid_regex);
        }
        cx.notify();
    }

    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.dismiss();
        self.close_source_search_highlights(cx);
        if self.source {
            if let Some(source) = &self.source_state {
                let editor = source.editor.clone();
                window.defer(cx, move |window, cx| {
                    editor.update(cx, |editor, cx| editor.focus(window, cx));
                });
            }
        } else {
            self.defer_focus_visual(window, cx);
        }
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
        use crate::ui::{FindBar, FindBarReplace, FindBarToggle, find_bar_colors, floating_find_bar};

        let colors = find_bar_colors(crate::theme::palette());
        let query = self.search_input.read(cx).value().to_string();
        let status = self.search.status_label(&query);
        let entity_key = cx.entity_id().as_u64() as usize;
        let pane_for_close = cx.entity().downgrade();

        let replace = (!self.reading).then(|| FindBarReplace {
            open: self.search.replacing(),
            disclosure_id: ("md-search-replace", entity_key).into(),
            toggle_id: ("toggle-md-replace", entity_key).into(),
            toggle_tooltip: crate::i18n::markdown::FIND_TOGGLE_REPLACE.get().into(),
            on_toggle: Box::new(cx.listener(|pane, _, window, cx| {
                pane.toggle_replace(window, cx);
            })),
            input: self.replace_input.clone(),
            replace_one_id: ("replace-md-one", entity_key).into(),
            replace_one_tooltip: crate::i18n::markdown::REPLACE_ONE.get().into(),
            on_replace_one: Box::new(cx.listener(|pane, _, window, cx| {
                pane.replace_current(window, cx);
            })),
            replace_all_id: ("replace-md-all", entity_key).into(),
            replace_all_tooltip: crate::i18n::markdown::REPLACE_ALL.get().into(),
            on_replace_all: Box::new(cx.listener(|pane, _, window, cx| {
                pane.replace_all(window, cx);
            })),
        });

        let bar = FindBar::new(
            ("md-search-bar", entity_key),
            "md-search",
            colors,
            self.search_input.clone(),
            ("prev-md-search", entity_key),
            crate::i18n::markdown::FIND_PREV.get(),
            cx.listener(|pane, _, _, cx| {
                let q = pane.search_input.read(cx).value().to_string();
                pane.step_search(&q, -1, cx);
                cx.notify();
            }),
            ("next-md-search", entity_key),
            crate::i18n::markdown::FIND_NEXT.get(),
            cx.listener(|pane, _, _, cx| {
                let q = pane.search_input.read(cx).value().to_string();
                pane.step_search(&q, 1, cx);
                cx.notify();
            }),
            ("close-md-search", entity_key),
            crate::i18n::markdown::FIND_CLOSE.get(),
            move |window, cx| {
                let _ = pane_for_close.update(cx, |pane, cx| pane.close_search(window, cx));
            },
        )
        .toggle(FindBarToggle::new(
            ("toggle-md-case", entity_key),
            IconName::CaseSensitive,
            self.search.case_sensitive(),
            crate::i18n::markdown::FIND_CASE_SENSITIVE.get(),
            cx.listener(|pane, _, _, cx| pane.toggle_search_case(cx)),
        ))
        .toggle(FindBarToggle::new(
            ("toggle-md-word", entity_key),
            IconName::WholeWord,
            self.search.whole_word(),
            crate::i18n::markdown::FIND_WHOLE_WORD.get(),
            cx.listener(|pane, _, _, cx| pane.toggle_search_word(cx)),
        ))
        .toggle(FindBarToggle::new(
            ("toggle-md-regex", entity_key),
            IconName::Regex,
            self.search.regex(),
            crate::i18n::markdown::FIND_REGEX.get(),
            cx.listener(|pane, _, _, cx| pane.toggle_search_regex(cx)),
        ))
        .invalid(self.search.invalid_regex())
        .has_matches(self.search.has_matches())
        .status(status)
        .replace(replace)
        .animate_enter(("md-search-bar-enter", entity_key));

        let pane = cx.weak_entity();
        let markers = if self.source {
            let editor = &self.source_state.as_ref().unwrap().editor;
            crate::ui::find_markers::source(editor, move |cx| {
                let _ = pane.update(cx, |pane, cx| {
                    pane.sync_source_search_metrics(cx);
                    cx.notify();
                });
            }, window, cx)
        } else if self.search.has_matches() {
            crate::ui::find_markers::visual(
                &self.visual_editor, &query, self.search.options(), self.search.occurrence() as usize,
                self.scroll.max_offset().y + self.scroll.bounds().size.height,
                move |index, cx| {
                    let _ = pane.update(cx, |pane, cx| {
                        let query = pane.search_input.read(cx).value().to_string();
                        pane.run_search(&query, index as isize, cx);
                        cx.notify();
                    });
                }, window, cx,
            )
        } else {
            Empty.into_any_element()
        };
        div().absolute().inset_0().child(markers).child(floating_find_bar(bar)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AssetSource as _, assets::IconName};

    #[test]
    fn find_bar_icons_are_all_bundled_in_folio_assets() {
        for icon in [
            IconName::CaseSensitive,
            IconName::WholeWord,
            IconName::Regex,
            IconName::Replace,
            IconName::ReplaceAll,
            IconName::ChevronLeft,
            IconName::ChevronRight,
            IconName::Close,
        ] {
            let loaded = crate::ui::Assets
                .load(&icon.path())
                .unwrap_or_else(|err| panic!("failed to load {icon:?}: {err}"));
            assert!(
                loaded.as_deref().is_some_and(|bytes| !bytes.is_empty()),
                "missing SVG asset for {icon:?}"
            );
        }
    }

    #[test]
    fn search_state_status_label_handles_empty_invalid_and_matches() {
        let mut state = SearchState::default();
        assert_eq!(state.status_label(""), None);
        state.set_matches(0, 0, true);
        assert!(state.invalid_regex());
        assert!(!state.has_matches());
        assert_eq!(
            state.status_label("[unclosed").as_deref(),
            Some(crate::i18n::markdown::FIND_INVALID_REGEX.get())
        );
        state.set_matches(2, 5, false);
        assert!(state.has_matches());
        assert_eq!(state.status_label("foo").as_deref(), Some("2/5"));
    }

    #[test]
    fn escape_selection_for_regex_escapes_metachars_and_whitespace() {
        assert_eq!(
            escape_selection_for_regex("a.b+(c)?\n\t$1"),
            r"a\.b\+\(c\)\?\n\t\$1"
        );
    }
}
