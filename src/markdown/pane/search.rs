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
