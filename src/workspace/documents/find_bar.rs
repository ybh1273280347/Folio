//! Floating find/replace controller for workspace source/code editors (`EditorState`).

use gpui_kit::{
    assets::IconName,
    component::input::{EditorState, InputEvent, InputState},
    *,
};

use crate::ui::{FindBar, FindBarReplace, FindBarToggle, find_bar_colors};

pub(super) struct CodeEditorFindBar {
    editor: WeakEntity<EditorState>,
    search_input: Entity<InputState>,
    replace_input: Entity<InputState>,
    open: bool,
    replace: bool,
    case_sensitive: bool,
    whole_word: bool,
    regex: bool,
    _subscriptions: Vec<Subscription>,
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

impl CodeEditorFindBar {
    pub(super) fn new(
        editor: Entity<EditorState>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::markdown::SEARCH_DOC_PLACEHOLDER.get())
        });
        let replace_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::i18n::markdown::REPLACE_WITH_PLACEHOLDER.get())
        });

        cx.new(|cx| {
            let subs = vec![
                cx.subscribe_in(
                    &search_input,
                    window,
                    |this: &mut Self, _, ev: &InputEvent, _, cx| match ev {
                        InputEvent::Change => this.sync_query(cx),
                        InputEvent::PressEnter { shift, .. } => {
                            if *shift {
                                this.prev(cx);
                            } else {
                                this.next(cx);
                            }
                        }
                        _ => {}
                    },
                ),
                cx.subscribe_in(
                    &replace_input,
                    window,
                    |this: &mut Self, _, ev: &InputEvent, window, cx| {
                        if let InputEvent::PressEnter { .. } = ev {
                            this.replace_current(window, cx);
                        }
                    },
                ),
                cx.observe(&editor, |this: &mut Self, _, cx| {
                    if this.open {
                        cx.notify();
                    }
                }),
            ];

            Self {
                editor: editor.downgrade(),
                search_input,
                replace_input,
                open: false,
                replace: false,
                case_sensitive: false,
                whole_word: false,
                regex: false,
                _subscriptions: subs,
            }
        })
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_input.update(cx, |input, cx| {
            input.set_placeholder(crate::i18n::markdown::SEARCH_DOC_PLACEHOLDER.get(), window, cx);
        });
        self.replace_input.update(cx, |input, cx| {
            input.set_placeholder(
                crate::i18n::markdown::REPLACE_WITH_PLACEHOLDER.get(),
                window,
                cx,
            );
        });
        cx.notify();
    }

    pub(super) fn open(&mut self, replace_mode: bool, window: &mut Window, cx: &mut Context<Self>) {
        let replaceable = self.is_replaceable(cx);
        let raw_selected = self
            .editor
            .read_with(cx, |editor, _| editor.selected_text().to_string())
            .unwrap_or_default();
        let selected = if raw_selected.is_empty() {
            raw_selected
        } else if self.regex {
            escape_selection_for_regex(&raw_selected)
        } else {
            raw_selected
        };

        self.open = true;
        if replace_mode && replaceable {
            self.replace = true;
        }

        let effective_query = if selected.is_empty() {
            self.search_input.read(cx).value().to_string()
        } else {
            selected.clone()
        };
        let has_query = !effective_query.is_empty();
        self.apply_query(&effective_query, cx);

        let search_input = self.search_input.clone();
        let replace_input = self.replace_input.clone();
        let focus_replace = replace_mode && replaceable && has_query;
        window.defer(cx, move |window, cx| {
            if !selected.is_empty() {
                search_input.update(cx, |input, cx| input.set_value(selected, window, cx));
            }
            if focus_replace {
                replace_input.update(cx, |input, cx| input.focus(window, cx));
            } else {
                search_input.update(cx, |input, cx| {
                    input.select_all(window, cx);
                    input.focus(window, cx);
                });
            }
        });
        cx.notify();
    }

    pub(super) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.replace = false;
        let editor = self.editor.clone();
        let _ = editor.update(cx, |state, cx| {
            state.close_search(cx);
            state.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn dismiss_silently(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.replace = false;
        let _ = self.editor.update(cx, |state, cx| state.close_search(cx));
    }

    fn is_replaceable(&self, cx: &App) -> bool {
        self.editor
            .read_with(cx, |editor, _| editor.is_replaceable())
            .unwrap_or(false)
    }

    fn sync_query(&mut self, cx: &mut Context<Self>) {
        let query = self.search_input.read(cx).value().to_string();
        self.apply_query(&query, cx);
        cx.notify();
    }

    fn apply_query(&mut self, query: &str, cx: &mut Context<Self>) {
        let case_insensitive = !self.case_sensitive;
        let whole_word = self.whole_word;
        let regex = self.regex;
        let _ = self.editor.update(cx, |editor, cx| {
            editor.set_search_whole_word(whole_word, cx);
            editor.set_search_regex(regex, cx);
            editor.set_search_query(query, case_insensitive, cx);
        });
    }

    fn prev(&mut self, cx: &mut Context<Self>) {
        let _ = self.editor.update(cx, |editor, cx| {
            let _ = editor.previous_search_match(cx);
        });
        cx.notify();
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        let _ = self.editor.update(cx, |editor, cx| {
            let _ = editor.next_search_match(cx);
        });
        cx.notify();
    }

    fn toggle_case(&mut self, cx: &mut Context<Self>) {
        self.case_sensitive = !self.case_sensitive;
        self.sync_query(cx);
    }

    fn toggle_word(&mut self, cx: &mut Context<Self>) {
        self.whole_word = !self.whole_word;
        self.sync_query(cx);
    }

    fn toggle_regex(&mut self, cx: &mut Context<Self>) {
        self.regex = !self.regex;
        self.sync_query(cx);
    }

    fn toggle_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_replaceable(cx) {
            return;
        }
        self.replace = !self.replace;
        if self.replace {
            let replace_input = self.replace_input.clone();
            window.defer(cx, move |window, cx| {
                replace_input.update(cx, |input, cx| input.focus(window, cx));
            });
        }
        cx.notify();
    }

    fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_replaceable(cx) {
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        let _ = self.editor.update(cx, |editor, cx| {
            let _ = editor.replace_current_search_match(&replacement, window, cx);
        });
        cx.notify();
    }

    fn replace_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_replaceable(cx) {
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        let _ = self.editor.update(cx, |editor, cx| {
            let _ = editor.replace_all_search_matches(&replacement, window, cx);
        });
        cx.notify();
    }
}

impl Render for CodeEditorFindBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return Empty.into_any_element();
        }

        let colors = find_bar_colors(crate::theme::palette());
        let query = self.search_input.read(cx).value().to_string();
        let (invalid, total, current_one_based, replaceable) = self
            .editor
            .read_with(cx, |editor, _| {
                let matcher = &editor.search_session().matcher;
                (
                    matcher.is_invalid(),
                    matcher.len(),
                    matcher.current().map_or(0, |ix| ix + 1),
                    editor.is_replaceable(),
                )
            })
            .unwrap_or((false, 0, 0, false));
        if !replaceable {
            self.replace = false;
        }

        let has_matches = total > 0 && !invalid;
        let status: Option<SharedString> = if query.is_empty() {
            None
        } else if invalid {
            Some(crate::i18n::markdown::FIND_INVALID_REGEX.get().into())
        } else {
            Some(format!("{current_one_based}/{total}").into())
        };

        let entity_key = cx.entity_id().as_u64() as usize;
        let this_for_close = cx.entity().downgrade();

        let replace = replaceable.then(|| FindBarReplace {
            open: self.replace,
            disclosure_id: ("code-search-replace", entity_key).into(),
            toggle_id: ("toggle-code-replace", entity_key).into(),
            toggle_tooltip: crate::i18n::markdown::FIND_TOGGLE_REPLACE.get().into(),
            on_toggle: Box::new(cx.listener(|this, _, window, cx| {
                this.toggle_replace(window, cx);
            })),
            input: self.replace_input.clone(),
            replace_one_id: ("replace-code-one", entity_key).into(),
            replace_one_tooltip: crate::i18n::markdown::REPLACE_ONE.get().into(),
            on_replace_one: Box::new(cx.listener(|this, _, window, cx| {
                this.replace_current(window, cx);
            })),
            replace_all_id: ("replace-code-all", entity_key).into(),
            replace_all_tooltip: crate::i18n::markdown::REPLACE_ALL.get().into(),
            on_replace_all: Box::new(cx.listener(|this, _, window, cx| {
                this.replace_all(window, cx);
            })),
        });

        let bar = FindBar::new(
            ("code-search-bar", entity_key),
            "code-search",
            colors,
            self.search_input.clone(),
            ("prev-code-search", entity_key),
            crate::i18n::markdown::FIND_PREV.get(),
            cx.listener(|this, _, _, cx| this.prev(cx)),
            ("next-code-search", entity_key),
            crate::i18n::markdown::FIND_NEXT.get(),
            cx.listener(|this, _, _, cx| this.next(cx)),
            ("close-code-search", entity_key),
            crate::i18n::markdown::FIND_CLOSE.get(),
            move |window, cx| {
                let _ = this_for_close.update(cx, |this, cx| this.close(window, cx));
            },
        )
        .toggle(FindBarToggle::new(
            ("toggle-code-case", entity_key),
            IconName::CaseSensitive,
            self.case_sensitive,
            crate::i18n::markdown::FIND_CASE_SENSITIVE.get(),
            cx.listener(|this, _, _, cx| this.toggle_case(cx)),
        ))
        .toggle(FindBarToggle::new(
            ("toggle-code-word", entity_key),
            IconName::WholeWord,
            self.whole_word,
            crate::i18n::markdown::FIND_WHOLE_WORD.get(),
            cx.listener(|this, _, _, cx| this.toggle_word(cx)),
        ))
        .toggle(FindBarToggle::new(
            ("toggle-code-regex", entity_key),
            IconName::Regex,
            self.regex,
            crate::i18n::markdown::FIND_REGEX.get(),
            cx.listener(|this, _, _, cx| this.toggle_regex(cx)),
        ))
        .invalid(invalid)
        .has_matches(has_matches)
        .status(status)
        .replace(replace)
        .animate_enter(("code-search-bar-enter", entity_key));

        let markers = self.editor.upgrade().map(|editor| {
            crate::ui::find_markers::source(&editor, |_| {}, window, cx)
        });
        div().absolute().inset_0().children(markers)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.modifiers.alt && ev.keystroke.key.eq_ignore_ascii_case("r") {
                    this.toggle_regex(cx);
                    cx.stop_propagation();
                }
            }))
            .child(crate::ui::floating_find_bar(bar))
            .into_any_element()
    }
}
