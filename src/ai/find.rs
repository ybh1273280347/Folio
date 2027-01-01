use super::*;
use crate::i18n::markdown::{FIND_CLOSE, FIND_NEXT, FIND_PREV};
use crate::ui::{FindBar, find_bar_colors};
use regex::RegexBuilder;

type Part = (usize, usize);

struct Body {
    state: Entity<TextViewState>,
    source: SharedString,
    matches: Vec<Range<usize>>,
    waiting: Option<Subscription>,
    painted: Option<usize>,
    dirty: bool,
}

pub(super) struct TranscriptFind {
    pub(super) pane_focus: FocusHandle,
    pub(super) open: bool,
    input: Entity<InputState>,
    _events: Subscription,
    query: String,
    pattern: Option<regex::Regex>,
    bodies: BTreeMap<Part, Body>,
    current: Option<(Part, usize)>,
    pending: Cell<bool>,
    total: usize,
    index: usize,
}

impl TranscriptFind {
    pub(super) fn new(window: &mut Window, cx: &mut Context<ChatPane>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::ai::FIND_TRANSCRIPT.get())
        });
        let events =
            cx.subscribe_in(
                &input,
                window,
                |pane, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { shift, .. } => pane.step_find(*shift, cx),
                    _ => {}
                },
            );
        Self {
            pane_focus: cx.focus_handle(),
            open: false,
            input,
            _events: events,
            query: String::new(),
            pattern: None,
            bodies: BTreeMap::new(),
            current: None,
            pending: Cell::new(false),
            total: 0,
            index: 0,
        }
    }

    pub(super) fn reset(&mut self) {
        self.bodies.clear();
        self.current = None;
        self.pending.set(false);
        self.total = 0;
        self.index = 0;
    }

    pub(super) fn current_message(&self) -> Option<usize> {
        self.current.map(|((msg, _), _)| msg)
    }

    pub(super) fn matching_messages(&self) -> impl Iterator<Item = usize> + '_ {
        self.bodies
            .iter()
            .filter(|(_, body)| !body.matches.is_empty())
            .map(|(&(msg, _), _)| msg)
    }

    pub(super) fn in_process(&self, run: Range<usize>, answer: Option<Part>) -> bool {
        self.current
            .is_some_and(|(part, _)| run.contains(&part.0) && Some(part) != answer)
    }

    pub(super) fn state(
        &self,
        part: Part,
        source: &str,
        cx: &mut Context<ChatPane>,
    ) -> Entity<TextViewState> {
        self.bodies
            .get(&part)
            .map(|body| body.state.clone())
            .unwrap_or_else(|| cx.new(|cx| TextViewState::markdown(source, cx).hit_testable(true)))
    }

    pub(super) fn user_view(
        &self,
        message: usize,
        markdown: &SharedString,
        cx: &Context<ChatPane>,
    ) -> TextView {
        if let Some(body) = self.bodies.get(&(message, 0)) {
            self.view((message, 0), &body.state, cx)
        } else {
            TextView::markdown(
                SharedString::from(format!("ai-user-md-{message}")),
                markdown.clone(),
            )
        }
    }

    pub(super) fn view(
        &self,
        part: Part,
        state: &Entity<TextViewState>,
        cx: &Context<ChatPane>,
    ) -> TextView {
        let view = TextView::new(state);
        if self.current.map(|hit| hit.0) != Some(part) {
            return view;
        }
        self.pending.set(false);
        let chat = cx.weak_entity();
        view.on_reveal(move |line, _, cx| {
            let _ = chat.update(cx, |pane, cx| {
                if pane.find.current.map(|hit| hit.0) != Some(part) {
                    return;
                }
                let scroll = &pane.scroll;
                let mut offset = scroll.offset();
                offset.y = (offset.y + scroll.bounds().center().y - line.center().y)
                    .clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(offset);
                cx.notify();
            });
        })
    }

    pub(super) fn paint(
        &self,
        part: Part,
        state: &Entity<TextViewState>,
        quotes: &[Range<usize>],
        cx: &mut App,
    ) {
        state.update(cx, |state, cx| {
            let text = state.rendered_text();
            let mut highlights = quotes
                .iter()
                .filter_map(|range| text.range_for_source(range.clone()))
                .map(|range| RangeHighlight::new(range, gpui::hsla(0.58, 0.9, 0.55, 0.26)))
                .collect::<Vec<_>>();
            if let Some(body) = self.bodies.get(&part) {
                for (i, range) in body.matches.iter().enumerate() {
                    let active = self.current == Some((part, i));
                    highlights.push(RangeHighlight::new(
                        range.clone(),
                        gpui::hsla(
                            if active { 0.08 } else { 0.14 },
                            0.98,
                            0.54,
                            if active { 0.68 } else { 0.34 },
                        ),
                    ));
                }
            }
            state
                .set_range_highlights(highlights, cx)
                .expect("ranges belong to this rendered body");
        });
    }
}

impl ChatPane {
    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay_open {
            return;
        }
        let selection = self
            .find
            .pane_focus
            .contains_focused(window, cx)
            .then(|| TextSelection::selected_text(window, cx));
        self.find.open = true;
        self.find.input.update(cx, |input, cx| {
            if let Some(text) = selection.filter(|s| !s.is_empty() && !s.contains('\n')) {
                input.set_value(text, window, cx);
            }
            input.select_all(window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.reset();
        self.clear_find_marks(cx);
        self.focus(window, cx);
        cx.notify();
    }

    fn clear_find_marks(&self, cx: &mut App) {
        for (&part, view) in self.answer_views.borrow().iter() {
            self.find.paint(part, &view.state, &view.ranges, cx);
        }
    }

    fn step_find(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let find = &mut self.find;
        if find.total == 0 {
            return;
        }
        let target = if backwards {
            find.index + find.total - 1
        } else {
            find.index + 1
        } % find.total;
        find.current = find
            .bodies
            .iter()
            .flat_map(|(&part, body)| (0..body.matches.len()).map(move |i| (part, i)))
            .nth(target);
        find.pending.set(true);
        cx.notify();
    }

    pub(super) fn refresh_find(&mut self, cx: &mut Context<Self>) {
        let query = self.find.input.read(cx).value().to_string();
        if self.find.query != query {
            self.find.query = query;
            self.find.current = None;
            self.find.pattern = RegexBuilder::new(&regex::escape(&self.find.query))
                .case_insensitive(true)
                .build()
                .ok();
            for body in self.find.bodies.values_mut() {
                body.dirty = true;
            }
        }
        if self.find.query.is_empty() || self.find.pattern.is_none() {
            if !self.find.bodies.is_empty() {
                self.find.reset();
                self.clear_find_marks(cx);
            }
            return;
        }
        let find = &mut self.find;
        let session = self.session.borrow();
        let views = self.answer_views.borrow();
        let mut live = HashSet::new();
        let mut visit = |part: Part, source: SharedString| {
            live.insert(part);
            let body = find.bodies.entry(part).or_insert_with(|| {
                let state = views
                    .get(&part)
                    .map(|v| v.state.clone())
                    .unwrap_or_else(|| {
                        cx.new(|cx| TextViewState::markdown(&source, cx).hit_testable(true))
                    });
                Body {
                    state,
                    source: source.clone(),
                    matches: Vec::new(),
                    waiting: None,
                    painted: None,
                    dirty: true,
                }
            });
            if body.source.as_ptr() != source.as_ptr() || body.source.len() != source.len() {
                body.source = source;
                body.dirty = true;
            }
            if !body.dirty && body.waiting.is_none() {
                return;
            }
            if body.dirty {
                body.state
                    .update(cx, |state, cx| state.set_text(&body.source, cx));
            }
            let text = body.state.read(cx).rendered_text();
            if text.source() != body.source.as_ref() {
                if body.waiting.is_none() {
                    body.waiting = Some(cx.observe(&body.state, |_, _, cx| cx.notify()));
                }
                if !body.dirty {
                    return;
                }
            } else {
                body.waiting = None;
            }
            let had_matches = !body.matches.is_empty();
            body.matches = find
                .pattern
                .as_ref()
                .unwrap()
                .find_iter(text.as_str())
                .map(|m| m.range())
                .collect();
            body.dirty = had_matches || !body.matches.is_empty();
        };
        for (m, message) in session.messages.iter().enumerate() {
            match message {
                ChatMessage::User { body, .. } if !body.input.text().is_empty() => {
                    visit((m, 0), body.markdown.clone())
                }
                ChatMessage::Assistant { parts, .. } => {
                    for (p, part) in parts.iter().enumerate() {
                        if let AssistantPart::Text(text) = part {
                            let source = self
                                .stream_pacers
                                .get(&StreamPartKey::Text(m, p))
                                .filter(|p| !p.is_settled())
                                .map_or_else(|| text.normalized(), |p| p.normalized_markdown());
                            visit((m, p), source);
                        }
                    }
                }
                _ => {}
            }
        }
        find.bodies.retain(|part, _| live.contains(part));
        let previous = find.current;
        find.current = previous
            .filter(|(part, i)| find.bodies.get(part).is_some_and(|b| *i < b.matches.len()))
            .or_else(|| {
                find.bodies
                    .iter()
                    .find(|(_, b)| !b.matches.is_empty())
                    .map(|(&part, _)| (part, 0))
            });
        if find.current != previous {
            find.pending.set(find.current.is_some());
        }
        find.total = 0;
        let mut repaint = Vec::new();
        for (&part, body) in &mut find.bodies {
            let active = find.current.filter(|hit| hit.0 == part).map(|hit| hit.1);
            if let Some(i) = active {
                find.index = find.total + i;
                if find.pending.get() {
                    body.state.update(cx, |state, cx| {
                        state
                            .reveal_range(body.matches[i].clone(), cx)
                            .expect("current match")
                    });
                }
            }
            find.total += body.matches.len();
            if body.painted != active || body.dirty {
                body.painted = active;
                body.dirty = false;
                repaint.push(part);
            }
        }
        for part in repaint {
            let quotes = views.get(&part).map_or(&[][..], |v| v.ranges.as_slice());
            find.paint(part, &find.bodies[&part].state, quotes, cx);
        }
        drop(views);
        drop(session);
        if self.find.pending.get() {
            self.stick_to_bottom = false;
            self.cancel_scroll_glide();
        }
    }

    pub(super) fn find_bar(&self, palette: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let chat = cx.weak_entity();
        let find = &self.find;
        let status = (!find.query.is_empty()).then(|| {
            format!(
                "{}/{}",
                if find.total == 0 { 0 } else { find.index + 1 },
                find.total
            )
        });
        let bar = FindBar::new(
            "chat-find",
            "chat-find",
            find_bar_colors(palette),
            find.input.clone(),
            "chat-find-prev",
            FIND_PREV.get(),
            cx.listener(|pane, _, _, cx| pane.step_find(true, cx)),
            "chat-find-next",
            FIND_NEXT.get(),
            cx.listener(|pane, _, _, cx| pane.step_find(false, cx)),
            "chat-find-close",
            FIND_CLOSE.get(),
            move |window, cx| {
                let _ = chat.update(cx, |pane, cx| pane.close_find(window, cx));
            },
        )
        .has_matches(find.total > 0)
        .status(status);
        div()
            .flex()
            .justify_end()
            .px(SPACING.inline)
            .py(SPACING.stack_tight)
            .flex_shrink_0()
            .child(bar)
    }
}
