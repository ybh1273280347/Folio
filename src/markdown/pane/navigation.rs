//! Outline synchronization, hover peek state machine, heading/anchor/KB/annotation/canvas navigation.

use super::*;

impl MarkdownPane {
    pub(super) fn set_outline_headings(&mut self, headings: Vec<OutlineHeading>) {
        // Window and split-pane resizing redraws the outline without changing its headings.
        self.outline_tree = outline::build_tree(&headings);
        self.outline_parents = outline::parent_indices(&self.outline_tree);
        self.headings = headings;
        self.wiki_menu_cache.get_mut().take();
    }

    pub(super) fn parse_outline(&mut self) {
        let headings = self.source_outline.take().unwrap_or_else(|| Self::outline_headings(self.text.as_str()));
        self.set_outline_headings(headings);
        self.clamp_outline_state();
    }

    /// Build outline headings directly from the visual editor's cached heading
    /// blocks without serializing Markdown or running `comrak::parse_document`.
    pub(super) fn sync_outline_from_visual(&mut self, cx: &App) {
        let editor = self.visual_editor.read(cx);
        self.last_visual_revision = (editor.revision(), editor.structure_revision());
        let summaries = editor.heading_summaries();
        let headings = summaries
            .into_iter()
            .map(|(level, title)| {
                let display_title = outline::clean_outline_title(&title);
                OutlineHeading {
                    range: 0..0,
                    line: 0,
                    level,
                    title,
                    display_title,
                }
            })
            .collect();
        self.set_outline_headings(headings);
        self.clamp_outline_state();
    }

    pub(super) fn clamp_outline_state(&mut self) {
        let len = self.headings.len();
        self.outline_collapsed.retain(|&ix| ix < len);
        if self.active_heading.is_some_and(|ix| ix >= len) {
            self.active_heading = (len > 0).then_some(0);
        } else if self.active_heading.is_none() && len > 0 {
            self.active_heading = Some(0);
        }
    }

    pub(super) fn ensure_source_outline(&mut self) {
        if !self.source && self.source_outline.is_none() {
            self.source_outline = Some(Self::outline_headings(self.text.as_str()));
        }
    }

    pub(super) fn reconcile_outline_state(&mut self, cx: &App) {
        let len = self.headings.len();
        self.outline_collapsed.retain(|&ix| ix < len);
        let trigger = self.outline_trigger_offset();
        self.active_heading = self
            .visual_editor
            .read(cx)
            .active_heading_index(trigger)
            .or((len > 0).then_some(0));
        let width = self.pane_outer_width.get();
        if !self.source
            && !self.outline_user_toggled
            && !self.headings.is_empty()
            && width >= outline::AUTO_OPEN_WIDTH
        {
            self.outline = true;
            self.outline_closing = false;
        }
    }

    pub(super) fn outline_headings(text: &str) -> Vec<OutlineHeading> {
        let body = markdown_editor::split_frontmatter(text).map_or(text, |header| header.body);
        let byte_offset = text.len() - body.len();
        let line_offset = text[..byte_offset].bytes().filter(|&b| b == b'\n').count();
        let arena = Arena::new();
        let root = parse_document(&arena, body, &Options::default());
        let lines: Vec<_> = std::iter::once(0)
            .chain(body.match_indices('\n').map(|(offset, _)| offset + 1))
            .collect();
        root.descendants()
            .filter_map(|node| {
                let data = node.data.borrow();
                let NodeValue::Heading(heading) = &data.value else {
                    return None;
                };
                let position = data.sourcepos;
                let start = byte_offset
                    + lines
                        .get(position.start.line.saturating_sub(1))
                        .copied()
                        .unwrap_or(0)
                    + position.start.column.saturating_sub(1);
                let end = (byte_offset
                    + lines
                        .get(position.end.line.saturating_sub(1))
                        .copied()
                        .unwrap_or(0)
                    + position.end.column)
                    .min(text.len());
                let title: String = node
                    .descendants()
                    .filter_map(|child| match &child.data.borrow().value {
                        NodeValue::Text(text) => Some(text.to_string()),
                        NodeValue::Code(code) => Some(code.literal.clone()),
                        NodeValue::SoftBreak => Some(" ".to_owned()),
                        _ => None,
                    })
                    .collect();
                let display_title = outline::clean_outline_title(&title);
                Some(OutlineHeading {
                    range: start..end,
                    line: line_offset + position.start.line.saturating_sub(1),
                    level: heading.level,
                    title,
                    display_title,
                })
            })
            .collect()
    }

    pub fn is_outline_open(&self) -> bool {
        self.outline && !self.outline_closing
    }

    pub fn outline_docked_width(&self) -> f32 {
        if self.is_outline_open() && !self.is_outline_overlay() {
            self.docked_outline_panel_width()
        } else {
            0.0
        }
    }

    pub(super) fn outline_panel_width(&self) -> f32 {
        self.outline_width
            .clamp(outline::MIN_WIDTH, outline::MAX_WIDTH)
    }

    pub(super) fn floating_outline_panel_width(&self) -> f32 {
        let width = self.outline_panel_width();
        let pane_w = self.pane_outer_width.get();
        if pane_w > 0.0 {
            width.min((pane_w - 24.0).max(outline::MIN_WIDTH))
        } else {
            width
        }
    }

    pub(super) fn docked_outline_panel_width(&self) -> f32 {
        self.outline_panel_width()
    }

    pub(super) fn is_outline_rendered(&self) -> bool {
        self.outline || self.outline_closing
    }

    pub(super) fn is_outline_overlay(&self) -> bool {
        let w = self.pane_outer_width.get();
        !self.source && w > 0.0 && w < outline::OVERLAY_WIDTH
    }

    pub(super) fn can_peek_outline(&self) -> bool {
        !self.is_outline_rendered()
    }

    pub(super) fn is_outline_peek_hovered(&self) -> bool {
        self.outline_peek_trigger_hovered
            || self.outline_peek_bridge_hovered
            || self.outline_peek_panel_hovered
    }

    pub fn dismiss_outline_peek(&mut self, cx: &mut Context<Self>) {
        let was_open = self.outline_peek_open;
        self.outline_peek_open = false;
        self.outline_peek_trigger_hovered = false;
        self.outline_peek_bridge_hovered = false;
        self.outline_peek_panel_hovered = false;
        self.outline_peek_timer = Task::ready(());
        if was_open {
            cx.notify();
        }
    }

    pub fn is_outline_peek_open(&self) -> bool {
        self.outline_peek_open && self.can_peek_outline()
    }

    pub fn on_outline_peek_trigger_hover(
        &mut self,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.outline_peek_trigger_hovered = hovered;
        if hovered {
            if !self.can_peek_outline() {
                return;
            }
            if self.outline_peek_open {
                self.outline_peek_timer = Task::ready(());
                crate::ui::hide_window_tooltip(window, cx);
                return;
            }
            if crate::ui::is_instant_hover_modifier(window.modifiers()) {
                self.outline_peek_timer = Task::ready(());
                self.outline_peek_open = true;
                self.sync_active_heading(cx);
                crate::ui::hide_window_tooltip(window, cx);
                cx.notify();
                return;
            }
            self.outline_peek_timer = cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(outline::PEEK_OPEN_DELAY_MS))
                    .await;
                let _ = this.update_in(cx, |pane, window, cx| {
                    if pane.outline_peek_trigger_hovered && pane.can_peek_outline() {
                        pane.outline_peek_open = true;
                        pane.sync_active_heading(cx);
                        crate::ui::hide_window_tooltip(window, cx);
                        cx.notify();
                    }
                });
            });
        } else if self.outline_peek_open {
            if !self.is_outline_peek_hovered() {
                self.schedule_outline_peek_close(cx);
            }
        } else {
            self.outline_peek_timer = Task::ready(());
        }
    }

    pub(super) fn flush_pending_outline_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.outline_peek_trigger_hovered && !self.outline_peek_open && self.can_peek_outline() {
            self.outline_peek_timer = Task::ready(());
            self.outline_peek_open = true;
            self.sync_active_heading(cx);
            crate::ui::hide_window_tooltip(window, cx);
            cx.notify();
        }
    }

    pub(super) fn on_outline_peek_bridge_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.outline_peek_bridge_hovered = hovered;
        if hovered {
            self.outline_peek_timer = Task::ready(());
        } else if self.outline_peek_open && !self.is_outline_peek_hovered() {
            self.schedule_outline_peek_close(cx);
        }
    }

    pub(super) fn on_outline_peek_panel_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.outline_peek_panel_hovered = hovered;
        if hovered {
            self.outline_peek_timer = Task::ready(());
        } else if self.outline_peek_open && !self.is_outline_peek_hovered() {
            self.schedule_outline_peek_close(cx);
        }
    }

    pub(super) fn schedule_outline_peek_close(&mut self, cx: &mut Context<Self>) {
        self.outline_peek_timer = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(outline::PEEK_CLOSE_DELAY_MS))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if !pane.outline_peek_open || pane.is_outline_peek_hovered() || pane.outline_drag.is_some() {
                    return;
                }
                pane.outline_peek_open = false;
                cx.notify();
            });
        });
    }

    pub fn toggle_outline(&mut self, cx: &mut Context<Self>) {
        self.outline_user_toggled = true;
        self.outline_initialized = true;
        self.dismiss_outline_peek(cx);
        if self.is_outline_open() {
            self.close_outline(cx);
        } else {
            self.outline = true;
            self.outline_closing = false;
            self.outline_closing_task = Task::ready(());
            self.outline_anim_gen = self.outline_anim_gen.wrapping_add(1);
            self.sync_active_heading(cx);
            cx.notify();
        }
    }

    pub(super) fn close_outline(&mut self, cx: &mut Context<Self>) {
        if !self.outline || self.outline_closing {
            return;
        }
        self.outline_closing = true;
        self.outline_anim_gen = self.outline_anim_gen.wrapping_add(1);
        self.outline_closing_task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(outline::ANIMATION_MS + 10))
                .await;
            let _ = this.update(cx, |pane, cx| {
                if pane.outline_closing {
                    pane.outline = false;
                    pane.outline_closing = false;
                    cx.notify();
                }
            });
        });
        cx.notify();
    }

    pub(super) fn handle_pane_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.source || width <= 0.0 {
            return;
        }
        let prev = self.pane_outer_width.replace(width);
        let mut changed = false;

        if !self.outline_initialized {
            self.outline_initialized = true;
            if !self.outline_user_toggled
                && !self.headings.is_empty()
                && width >= outline::AUTO_OPEN_WIDTH
            {
                self.outline = true;
                self.outline_closing = false;
                changed = true;
            }
        } else {
            let was_overlay = prev > 0.0 && prev < outline::OVERLAY_WIDTH;
            let is_overlay = width < outline::OVERLAY_WIDTH;
            if was_overlay != is_overlay {
                changed = true;
            }
            if !self.outline_user_toggled {
                if is_overlay && self.is_outline_open() {
                    self.outline = false;
                    self.outline_closing = false;
                    changed = true;
                } else if !self.is_outline_open()
                    && !self.headings.is_empty()
                    && width >= outline::AUTO_OPEN_WIDTH
                    && prev < outline::AUTO_OPEN_WIDTH
                {
                    self.outline = true;
                    self.outline_closing = false;
                    self.outline_anim_gen = self.outline_anim_gen.wrapping_add(1);
                    changed = true;
                }
            }
        }

        if changed {
            cx.notify();
        }
    }

    pub(super) fn outline_trigger_offset_for(viewport_height: Pixels) -> Pixels {
        if viewport_height > px(0.) {
            viewport_height * 0.25 + px(12.)
        } else {
            px(96.)
        }
    }

    pub(super) fn outline_trigger_offset(&self) -> Pixels {
        Self::outline_trigger_offset_for(self.scroll.bounds().size.height)
    }

    pub(super) fn sync_active_heading(&mut self, cx: &mut Context<Self>) {
        if self.source || self.headings.is_empty() {
            return;
        }
        let editor = self.visual_editor.read(cx);
        if editor.is_navigating()
            || self
                .heading_click_lock_until
                .is_some_and(|until| std::time::Instant::now() < until)
        {
            return;
        }
        let next = editor.active_heading_index(self.outline_trigger_offset());
        if next != self.active_heading {
            self.active_heading = next;
            cx.notify();
        }
    }

    pub(super) fn on_outline_heading_click(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_heading = Some(index);
        self.heading_click_lock_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(480));
        self.navigate_heading(index, window, cx);
        if self.is_outline_overlay() {
            self.close_outline(cx);
        }
    }

    pub(super) fn handle_link_click(&mut self, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = raw.trim();
        if url.is_empty() {
            return;
        }
        if url.starts_with("#folio-footnote:") || url.starts_with("#folio-footnote-ref:") {
            return;
        }
        if let Some(fragment) = url.strip_prefix('#') {
            self.navigate_to_anchor(fragment, window, cx);
            return;
        }
        cx.emit(MarkdownEvent::OpenLink(url.to_owned()));
    }

    pub fn navigate_to_anchor(&mut self, anchor: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading.is_some() {
            self.pending_visual_jump = Some(PendingVisualJump::Heading(anchor.to_owned()));
            return;
        }
        self.reveal_anchor(anchor, Some(window), cx);
    }

    pub(crate) fn jump_to_kb_hit(&mut self, hit: &SearchHit, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_source_outline();
        if self.source {
            if self
                .source_state
                .as_ref()
                .is_some_and(|s| s.editor.read(cx).is_loading_wrapped_value())
            {
                self.pending_source_jump = Some(PendingSourceJump::KbHit(hit.clone()));
                return;
            }
            self.pending_source_jump = None;
            if let Some(range) = hit.source_keyword(self.text.as_str()) {
                self.reveal_source_hit(range, window, cx);
                return;
            }
        } else {
            if self.loading.is_some() && hit.keyword.is_some() && hit.line_start.is_some() {
                // The first-paint model can omit the hit and is replaced after the full parse.
                self.pending_visual_jump = Some(PendingVisualJump::KbHit(hit.clone()));
                return;
            }
            if self.select_kb_keyword(hit, cx) {
                return;
            }
        }

        let heading = crate::rag::pipeline::clean_heading_text(
            hit.heading.rsplit(" > ").next().unwrap(),
        );
        let snippet = (hit.keyword.is_none() || hit.line_start.is_none()).then_some(hit.snippet.as_str());
        self.jump_to_search_hit(hit.line_start, Some(&heading), snippet, window, cx);
    }

    fn select_kb_keyword(&mut self, hit: &SearchHit, cx: &mut Context<Self>) -> bool {
        let text_str = self.text.as_str();
        let Some(range) = hit.source_keyword(text_str) else {
            return false;
        };
        let source_headings = self.source_outline.as_ref().expect("visual search has source positions");
        let section = source_headings.partition_point(|heading| heading.range.start <= range.start);
        let start_heading = section.checked_sub(1);
        // Raw HTML can hide a header from the source parser while the visual
        // model imports it inside a fold. Use whole-document context in that case.
        let aligned = source_headings.len() == self.headings.len()
            && [start_heading, Some(section)].into_iter().flatten().all(|index| {
                source_headings.get(index).is_none_or(|source| {
                    let visual = &self.headings[index];
                    source.level == visual.level && source.display_title == visual.display_title
                })
            });
        let start_heading = start_heading.filter(|_| aligned);
        let start = start_heading.map_or(0, |index| source_headings[index].range.start);
        let keyword = text_str[range.clone()].to_ascii_lowercase();
        let occurrence = text_str[start..range.start]
            .to_ascii_lowercase()
            .matches(&keyword)
            .count();
        self.visual_editor.update(cx, |editor, cx| {
            let start_block = start_heading.and_then(|index| editor.heading_block_at(index));
            let end_block = aligned.then(|| editor.heading_block_at(section)).flatten();
            // A snippet can include text from several leaves. Compare the context on each
            // side of the token and use its section-local ordinal when contexts tie.
            let selection = editor.model().document().leaves()
                .skip_while(|block| start_block.is_some_and(|start| block.id() != start))
                .take_while(|block| end_block != Some(block.id()))
                .filter_map(|block| Some((block.id(), block.text()?)))
                .flat_map(|(block, text)| {
                    hit.keyword_occurrences(text)
                        .into_iter()
                        .map(move |(range, score)| (block, range, score))
                })
                .enumerate()
                .max_by_key(|(index, (_, _, score))| (*score, Reverse(index.abs_diff(occurrence))))
                .map(|(_, (block, range, _))| BlockSelection::Text {
                    anchor: BlockPosition::new(block, range.start),
                    head: BlockPosition::new(block, range.end),
                });
            selection.is_some_and(|selection| editor.navigate_to_selection(selection, cx).is_ok())
        })
    }

    pub(super) fn reveal_source_hit(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = &self.source_state else {
            return;
        };
        source.editor.update(cx, |editor, cx| {
            let point = editor.text().offset_to_point(range.start);
            editor.set_cursor_position(editor.text().offset_to_position(range.start), window, cx);
            if let Some(line_height) = editor.line_height() {
                let row = editor
                    .display_map()
                    .buffer_pos_to_display_pos(BufferPoint::new(point.row, point.column))
                    .row;
                let mut offset = editor.scroll_offset();
                offset.y = editor.input_bounds().size.height * 0.25 - line_height * row;
                editor.set_scroll_offset(offset, cx);
            }
        });
        source.heading_highlight.set(
            vec![RangeDecoration::new(range)
                .with_style(RangeDecorationStyle::Fill)
                .with_color(gpui_kit::base::Theme::global(cx).tokens.colors.selection)],
            cx,
        );
        self.source_heading_highlight_timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1400)).await;
            let _ = this.update(cx, |pane, cx| {
                if let Some(source) = &pane.source_state {
                    source.heading_highlight.clear(cx);
                }
            });
        });
        cx.notify();
    }

    pub fn jump_to_search_hit(
        &mut self,
        line_1based: Option<usize>,
        heading_title: Option<&str>,
        snippet_phrase: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.source {
            if let Some(line_num) = line_1based
                && self
                    .source_state
                    .as_ref()
                    .is_some_and(|s| !s.editor.read(cx).is_loading_wrapped_value())
            {
                if let Some(range) = line_byte_range(self.text.as_str(), line_num.saturating_sub(1)) {
                    self.reveal_source_hit(range, window, cx);
                }
                return;
            }
            if let Some(heading) = heading_title
                && let Some(idx) = self.find_heading_index(heading)
            {
                self.navigate_heading(idx, window, cx);
            }
            return;
        }

        if self.loading.is_none()
            && let Some(phrase) = snippet_phrase
                .map(|s| s.trim_matches('…').trim())
                .filter(|s| !s.is_empty())
        {
            let probe: String = phrase.chars().take(24).collect();
            let matched = self.visual_editor.update(cx, |editor, cx| {
                if editor.select_quote_occurrence(&probe, 0, cx) {
                    editor.focus(window, cx);
                    true
                } else {
                    false
                }
            });
            if matched {
                cx.notify();
                return;
            }
        }
        if let Some(heading) = heading_title {
            self.navigate_to_anchor(heading, window, cx);
        }
    }

    fn reveal_anchor(&mut self, anchor: &str, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(index) = self.find_heading_index(anchor) else {
            return;
        };
        if let Some(window) = window {
            self.navigate_heading(index, window, cx);
        } else {
            self.select_visual_heading(index, None, cx);
            cx.notify();
        }
    }

    pub(super) fn reveal_annotation(&mut self, id: u64, cx: &mut Context<Self>) {
        // The preview is replaced by the full model, including its selection.
        if self.loading.is_some() {
            self.pending_visual_jump = Some(PendingVisualJump::Annotation(id));
        } else if let Some(item) = self.annotations.iter().find(|item| item.id == id) {
            self.visual_editor.update(cx, |editor, cx| {
                editor.select_quote_occurrence(&item.quote, item.occurrence, cx);
            });
        }
    }

    pub(super) fn apply_pending_visual_jump(&mut self, cx: &mut Context<Self>) {
        match self.pending_visual_jump.take() {
            Some(PendingVisualJump::Heading(anchor)) => self.reveal_anchor(&anchor, None, cx),
            Some(PendingVisualJump::Annotation(id)) => self.reveal_annotation(id, cx),
            Some(PendingVisualJump::KbHit(hit)) => {
                if !self.select_kb_keyword(&hit, cx) {
                    let heading = crate::rag::pipeline::clean_heading_text(
                        hit.heading.rsplit(" > ").next().unwrap(),
                    );
                    self.reveal_anchor(&heading, None, cx);
                }
            }
            Some(PendingVisualJump::Quote {
                quote,
                occurrence,
                fallback_heading,
            }) => {
                let matched = self
                    .visual_editor
                    .update(cx, |editor, cx| editor.select_quote_occurrence(&quote, occurrence, cx));
                if !matched && let Some(heading) = fallback_heading {
                    self.reveal_anchor(&heading, None, cx);
                }
            }
            None => {}
        }
    }

    pub fn set_canvas_backlinks(
        &mut self,
        mut links: Vec<crate::canvas::CanvasBacklink>,
        cx: &mut Context<Self>,
    ) {
        links.retain(|link| link.anchor_ref.starts_with("md_quote_at:"));
        if self.canvas_backlinks == links {
            return;
        }
        self.canvas_backlinks = links;
        self.canvas_highlight_ends = None;
        cx.notify();
    }

    pub fn jump_to_canvas_quote(
        &mut self,
        quote: &str,
        occurrence: usize,
        fallback_heading: Option<&str>,
        line_hint: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.source {
            self.jump_to_search_hit(line_hint, fallback_heading, Some(quote), window, cx);
            return true;
        }
        if self.loading.is_some() {
            self.pending_visual_jump = Some(PendingVisualJump::Quote {
                quote: quote.to_owned(),
                occurrence,
                fallback_heading: fallback_heading.map(str::to_owned),
            });
            return true;
        }
        let matched = self.visual_editor.update(cx, |editor, cx| {
            if editor.select_quote_occurrence(quote, occurrence, cx) {
                editor.focus(window, cx);
                true
            } else {
                false
            }
        });
        if matched {
            cx.notify();
            return true;
        }
        if let Some(heading) = fallback_heading {
            self.navigate_to_anchor(heading, window, cx);
        }
        false
    }

    pub(super) fn active_heading_context(&mut self) -> (Vec<String>, Option<usize>) {
        self.ensure_source_outline();
        let Some(active_ix) = self.active_heading.filter(|ix| *ix < self.headings.len()) else {
            return (Vec::new(), None);
        };
        let active = &self.headings[active_ix];
        let line_hint = if let Some(source) = &self.source_outline {
            source.get(active_ix)
                .filter(|heading| source.len() == self.headings.len()
                    && heading.level == active.level && heading.display_title == active.display_title)
                .map(|heading| heading.line + 1)
        } else {
            Some(active.line + 1)
        };
        let mut chain = Vec::new();
        let mut current_level = self.headings[active_ix].level;
        chain.push(self.headings[active_ix].display_title.clone());
        for heading in self.headings[..active_ix].iter().rev() {
            if heading.level < current_level {
                chain.push(heading.display_title.clone());
                current_level = heading.level;
            }
        }
        chain.reverse();
        (chain, line_hint)
    }

    pub(super) fn find_heading_index(&self, anchor: &str) -> Option<usize> {
        match_heading_index(&self.headings, anchor)
    }

    pub(super) fn navigate_heading(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.source {
            let Some(source) = &self.source_state else {
                return;
            };
            if source.editor.read(cx).is_loading_wrapped_value() {
                self.pending_source_jump = Some(PendingSourceJump::Heading(index));
                return;
            }
            let Some(heading) = self.headings.get(index) else {
                return;
            };
            let range = heading.range.clone();
            let line = heading.line;
            source.editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(line as u32, 0), window, cx);
                if let Some(line_height) = editor.line_height() {
                    // Display rows account for wrapping before the target line.
                    let row = editor.display_map().buffer_line_to_display_row(line);
                    let mut offset = editor.scroll_offset();
                    offset.y = editor.input_bounds().size.height * 0.25 - line_height * row;
                    editor.set_scroll_offset(offset, cx);
                }
            });
            source.heading_highlight.set(vec![RangeDecoration::new(range)
                .with_style(RangeDecorationStyle::Fill)
                .with_color(gpui_kit::base::Theme::global(cx).tokens.colors.selection)], cx);
            self.source_heading_highlight_timer = cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1200))
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    if let Some(source) = &pane.source_state {
                        source.heading_highlight.clear(cx);
                    }
                });
            });
        } else {
            self.select_visual_heading(index, Some(window), cx);
        }
        cx.notify();
    }

    pub(super) fn select_visual_heading(
        &mut self,
        index: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(block) = self.visual_editor.read(cx).heading_block_at(index) else {
            return;
        };
        let visual_editor = self.visual_editor.clone();
        if let Some(window) = window {
            window.defer(cx, move |window, cx| {
                visual_editor.update(cx, |editor, cx| {
                    if editor.navigate_to_heading(block, cx).is_ok() {
                        editor.focus(window, cx);
                    }
                });
            });
        } else {
            visual_editor.update(cx, |editor, cx| {
                let _ = editor.navigate_to_heading(block, cx);
            });
        }
    }
}

pub(super) fn match_heading_index(headings: &[OutlineHeading], anchor: &str) -> Option<usize> {
    let decoded = crate::files::percent_decode(anchor);
    let target = decoded.trim();
    if target.is_empty() {
        return None;
    }
    if let Some(index) = headings
        .iter()
        .position(|heading| heading.title.trim().eq_ignore_ascii_case(target))
    {
        return Some(index);
    }
    let target_slug = heading_slug(target);
    if !target_slug.is_empty()
        && let Some(index) = headings
            .iter()
            .position(|heading| heading_slug(&heading.title) == target_slug)
    {
        return Some(index);
    }
    let collapsed = collapse_hyphens(&target_slug);
    if !collapsed.is_empty() {
        return headings
            .iter()
            .position(|heading| collapse_hyphens(&heading_slug(&heading.title)) == collapsed);
    }
    None
}

fn heading_slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter_map(|ch| {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                Some(ch)
            } else if ch.is_whitespace() {
                Some('-')
            } else {
                None
            }
        })
        .collect()
}

fn collapse_hyphens(slug: &str) -> String {
    let mut out = String::with_capacity(slug.len());
    let mut prev_hyphen = true;
    for ch in slug.chars() {
        if ch == '-' {
            if !prev_hyphen {
                out.push('-');
                prev_hyphen = true;
            }
        } else {
            out.push(ch);
            prev_hyphen = false;
        }
    }
    if out.ends_with('-') {
        out.pop();
    }
    out
}