use super::MarkdownPane;
use gpui_kit::{Context, Window};

impl MarkdownPane {
    pub(super) fn run_search(&mut self, query: &str, index: isize, cx: &mut Context<Self>) {
        if query.is_empty() {
            self.search_occurrence = 0;
            self.search_match_index = 0;
            self.search_match_total = 0;
            return;
        }
        let case_sensitive = self.search_case_sensitive;
        let whole_word = self.search_whole_word;
        let (matched_index, total) = self.visual_editor.update(cx, |editor, cx| {
            editor.search_occurrence_with(query, index, case_sensitive, whole_word, cx)
        });
        self.search_match_index = matched_index;
        self.search_match_total = total;
        self.search_occurrence = matched_index.saturating_sub(1);
    }

    pub(super) fn step_search(&mut self, query: &str, delta: isize, cx: &mut Context<Self>) {
        if query.is_empty() {
            self.run_search(query, 0, cx);
            return;
        }
        let next = self.search_occurrence as isize + delta;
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
        self.search_open = true;
        if !selected.is_empty() {
            self.run_search(&selected, 0, cx);
        } else {
            let existing = self.search_input.read(cx).value().to_string();
            self.run_search(&existing, self.search_occurrence as isize, cx);
        }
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
        self.search_open = true;
        self.search_replace_open = true;
        if !selected.is_empty() {
            self.run_search(&selected, 0, cx);
        } else {
            let existing = self.search_input.read(cx).value().to_string();
            self.run_search(&existing, self.search_occurrence as isize, cx);
        }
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

    pub(super) fn toggle_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_replace_open = !self.search_replace_open;
        if self.search_replace_open {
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
        let index = self.search_occurrence as isize;
        let case_sensitive = self.search_case_sensitive;
        let whole_word = self.search_whole_word;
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
        self.search_match_index = matched_index;
        self.search_match_total = total;
        self.search_occurrence = matched_index.saturating_sub(1);
        cx.notify();
    }

    pub(super) fn replace_all(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        let case_sensitive = self.search_case_sensitive;
        let whole_word = self.search_whole_word;
        self.visual_editor.update(cx, |editor, cx| {
            editor.replace_all_search_occurrences(
                &query,
                &replacement,
                case_sensitive,
                whole_word,
                cx,
            )
        });
        self.search_occurrence = 0;
        self.search_match_index = 0;
        self.search_match_total = 0;
        cx.notify();
    }

    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.search_replace_open = false;
        self.defer_focus_visual(window, cx);
        cx.notify();
    }
}
